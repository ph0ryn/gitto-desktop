//! Content search via `git grep`.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use crate::error::CancelToken;
use crate::path::RepoPath;

use super::repo::Oid;
use super::{GitError, GitRunner};

/// One matching line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GrepHit {
    pub path: RepoPath,
    pub line: u32,
    pub text: Vec<u8>,
}

/// How the pattern is interpreted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PatternKind {
    Literal,
    ExtendedRegex,
}

/// Which tree is searched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrepScope {
    Worktree,
    Revision(Oid),
}

pub(crate) struct GrepRequest<'a> {
    pub scope: GrepScope,
    pub pattern: &'a str,
    pub kind: PatternKind,
    pub case_sensitive: bool,
}

/// Runs `git grep`, reading and parsing its output as it arrives.
///
/// The child is killed as soon as `max_hits` hits have been read or `cancel`
/// fires, so a search that only needs one page never scans the whole tree and
/// never buffers the full output.
pub(crate) fn grep(
    runner: &GitRunner,
    request: &GrepRequest<'_>,
    max_hits: usize,
    cancel: Option<&CancelToken>,
) -> Result<Vec<GrepHit>, GitError> {
    let revision_text;
    let mut args: Vec<&str> = vec!["grep", "-n", "-I", "-z", "--no-color"];
    if request.case_sensitive {
        // Git is case-sensitive by default.
    } else {
        args.push("-i");
    }
    match request.kind {
        PatternKind::Literal => args.push("-F"),
        PatternKind::ExtendedRegex => args.push("-E"),
    }
    if matches!(request.scope, GrepScope::Worktree) {
        args.push("--untracked");
    }
    args.push("-e");
    args.push(request.pattern);
    let strip_prefix = match request.scope {
        GrepScope::Worktree => false,
        GrepScope::Revision(oid) => {
            revision_text = oid.to_hex();
            args.push(&revision_text);
            true
        }
    };

    let arg_refs: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    run_grep(
        &mut runner.build_command(&arg_refs),
        strip_prefix,
        max_hits,
        cancel,
    )
}

fn run_grep(
    command: &mut std::process::Command,
    strip_prefix: bool,
    max_hits: usize,
    cancel: Option<&CancelToken>,
) -> Result<Vec<GrepHit>, GitError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| GitError::Unavailable(error.to_string()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| GitError::Unavailable("git grep didn't provide stdout".to_owned()))?;
    let mut stderr = child.stderr.take().expect("stderr was piped");
    // A full diagnostics pipe can block Git before it writes any matches.
    let diagnostics = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });

    // A no-match search can block in read_until for the entire scan. Keep
    // the child accessible while the reader waits for its first byte.
    let parsed = std::thread::scope(|scope| {
        let (done, waiting) = mpsc::channel::<()>();
        if let Some(token) = cancel {
            let child = &mut child;
            scope.spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    waiting.recv_timeout(Duration::from_millis(20))
                {
                    if token.is_cancelled() {
                        let _ = child.kill();
                        break;
                    }
                }
            });
        }
        let parsed = read_hits(&mut BufReader::new(stdout), strip_prefix, max_hits, cancel);
        drop(done); // Wake the watcher immediately on normal completion.
        parsed
    });
    if !matches!(parsed, Ok((_, false))) {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| GitError::Unavailable(error.to_string()))?;
    let stderr = diagnostics
        .join()
        .expect("stderr reader panicked")
        .map_err(|error| GitError::Unavailable(error.to_string()))?;
    // Killing Git can leave a partial record in the pipe.
    if cancel.is_some_and(CancelToken::is_cancelled) {
        return Ok(Vec::new());
    }
    let (hits, truncated) = parsed?;
    if truncated {
        return Ok(hits);
    }
    let status = status.code().unwrap_or(-1);
    if status == 1 {
        // `git grep` exits 1 when nothing matched.
        return Ok(Vec::new());
    }
    if status != 0 {
        return Err(GitError::Failed {
            status,
            stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
        });
    }
    Ok(hits)
}

/// Parses `path\0line\0text\n` records until the stream ends, `max_hits` is
/// reached or `cancel` fires.
///
/// The flag is true when the read stopped early; the caller then kills Git and
/// ignores its exit status.
fn read_hits(
    reader: &mut impl BufRead,
    strip_prefix: bool,
    max_hits: usize,
    cancel: Option<&CancelToken>,
) -> Result<(Vec<GrepHit>, bool), GitError> {
    let mut hits = Vec::new();
    loop {
        if hits.len() >= max_hits || cancel.is_some_and(CancelToken::is_cancelled) {
            return Ok((hits, true));
        }
        let Some(path) = read_field(reader, 0)? else {
            return Ok((hits, false));
        };
        let line = read_field(reader, 0)?
            .ok_or_else(|| GitError::parse("grep output without a line number"))?;
        // A record whose text is missing because the stream ended is the same
        // empty line the in-memory parser accepted.
        let text = read_field(reader, b'\n')?.unwrap_or_default();
        let path = if strip_prefix {
            strip_revision_prefix(&path)
        } else {
            path.as_slice()
        };
        let path = RepoPath::parse(path)
            .map_err(|error| GitError::parse(format!("invalid path in grep output: {error}")))?;
        let line = std::str::from_utf8(&line)
            .ok()
            .and_then(|text| text.parse::<u32>().ok())
            .ok_or_else(|| GitError::parse("invalid line number in grep output"))?;
        hits.push(GrepHit { path, line, text });
    }
}

/// Reads one field up to and including `delimiter`.
///
/// `None` means the stream ended before the field began; a field that runs to
/// the end of the stream is returned without its delimiter.
fn read_field(reader: &mut impl BufRead, delimiter: u8) -> Result<Option<Vec<u8>>, GitError> {
    let mut field = Vec::new();
    let read = reader
        .read_until(delimiter, &mut field)
        .map_err(|error| GitError::Unavailable(error.to_string()))?;
    if read == 0 {
        return Ok(None);
    }
    if field.last() == Some(&delimiter) {
        field.pop();
    }
    Ok(Some(field))
}

/// `git grep <rev>` prefixes paths with `<rev>:`.
fn strip_revision_prefix(path: &[u8]) -> &[u8] {
    match path.iter().position(|byte| *byte == b':') {
        Some(colon) => &path[colon + 1..],
        None => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(raw: &[u8], strip_prefix: bool, max_hits: usize) -> (Vec<GrepHit>, bool) {
        read_hits(&mut BufReader::new(raw), strip_prefix, max_hits, None).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_interrupts_a_silent_search() {
        use std::time::{Duration, Instant};
        let token = CancelToken::new();
        let mut command = std::process::Command::new("sleep");
        command.arg("3");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                token.cancel();
            });
            let start = Instant::now();
            let hits = run_grep(&mut command, false, 10, Some(&token)).unwrap();
            assert!(hits.is_empty());
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "{:?}",
                start.elapsed()
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn drains_large_diagnostics_before_the_first_match() {
        let mut command = std::process::Command::new("sh");
        command.args([
            "-c",
            "dd if=/dev/zero bs=1024 count=1024 >&2; echo failed >&2; exit 2",
        ]);
        let error = run_grep(&mut command, false, 10, None).unwrap_err();
        assert!(
            matches!(error, GitError::Failed { status: 2, stderr } if stderr.ends_with("failed"))
        );
    }

    #[test]
    fn parses_multiple_matches() {
        let raw = b"a.txt\x002\0one\nb c.txt\x0010\0two\n";
        let (hits, truncated) = read(raw, false, usize::MAX);
        assert!(!truncated);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path.display(), "a.txt");
        assert_eq!(hits[0].line, 2);
        assert_eq!(hits[0].text, b"one");
        assert_eq!(hits[1].path.display(), "b c.txt");
        assert_eq!(hits[1].line, 10);
    }

    #[test]
    fn strips_revision_prefix() {
        let raw = b"HEAD:dir/a.txt\x001\0x\n";
        let (hits, _) = read(raw, true, usize::MAX);
        assert_eq!(hits[0].path.display(), "dir/a.txt");
    }

    #[test]
    fn stops_reading_at_the_hit_limit() {
        let raw = b"a.txt\x001\0one\nb.txt\x002\0two\nc.txt\x003\0three\n";
        let (hits, truncated) = read(raw, false, 2);
        assert!(truncated);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].path.display(), "b.txt");
    }

    #[test]
    fn a_page_that_ends_inside_the_limit_is_not_truncated() {
        let raw = b"a.txt\x001\0one\n";
        let (hits, truncated) = read(raw, false, 2);
        assert!(!truncated);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn an_empty_output_has_no_hits() {
        let (hits, truncated) = read(b"", false, 10);
        assert!(!truncated);
        assert!(hits.is_empty());
    }
}
