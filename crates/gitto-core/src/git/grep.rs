//! Content search via `git grep`.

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

pub(crate) fn grep(
    runner: &GitRunner,
    request: &GrepRequest<'_>,
) -> Result<Vec<GrepHit>, GitError> {
    let revision_text;
    let mut args = vec!["grep", "-n", "-I", "-z", "--no-color"];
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

    let output = runner.run(&args)?;
    if output.status == 1 {
        // `git grep` exits 1 when nothing matched.
        return Ok(Vec::new());
    }
    if !output.success() {
        return Err(GitError::Failed {
            status: output.status,
            stderr: output.stderr.trim().to_owned(),
        });
    }
    parse_grep(&output.stdout, strip_prefix)
}

/// Parses `path\0line\0text\n` records.
fn parse_grep(stdout: &[u8], strip_prefix: bool) -> Result<Vec<GrepHit>, GitError> {
    let mut hits = Vec::new();
    let mut position = 0;
    while position < stdout.len() {
        let path_end = stdout[position..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|offset| position + offset)
            .ok_or_else(|| GitError::parse("grep output without a path terminator"))?;
        let path = &stdout[position..path_end];
        position = path_end + 1;

        let line_end = stdout[position..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|offset| position + offset)
            .ok_or_else(|| GitError::parse("grep output without a line terminator"))?;
        let line = &stdout[position..line_end];
        position = line_end + 1;

        let text_end = stdout[position..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|offset| position + offset)
            .unwrap_or(stdout.len());
        let text = stdout[position..text_end].to_vec();
        position = (text_end + 1).min(stdout.len());

        let path = if strip_prefix {
            strip_revision_prefix(path)
        } else {
            path
        };
        let path = RepoPath::parse(path)
            .map_err(|error| GitError::parse(format!("invalid path in grep output: {error}")))?;
        let line = std::str::from_utf8(line)
            .ok()
            .and_then(|text| text.parse::<u32>().ok())
            .ok_or_else(|| GitError::parse("invalid line number in grep output"))?;
        hits.push(GrepHit { path, line, text });
    }
    Ok(hits)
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

    #[test]
    fn parses_multiple_matches() {
        let raw = b"a.txt\x002\0one\nb c.txt\x0010\0two\n";
        let hits = parse_grep(raw, false).unwrap();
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
        let hits = parse_grep(raw, true).unwrap();
        assert_eq!(hits[0].path.display(), "dir/a.txt");
    }
}
