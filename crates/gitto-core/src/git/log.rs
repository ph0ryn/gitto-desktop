//! Commit history via `git log`.

use crate::browse::history::CommitInfo;
use crate::path::RepoPath;

use std::ffi::{OsStr, OsString};

use super::repo::Oid;
use super::{GitError, GitRunner};

/// Reads one page of history.
pub(crate) fn log(
    runner: &GitRunner,
    revision: &str,
    path: Option<&RepoPath>,
    offset: usize,
    limit: usize,
) -> Result<Vec<CommitInfo>, GitError> {
    let format = "--format=%H%x00%P%x00%an%x00%at%x00%s";
    let skip = format!("--skip={offset}");
    let max = format!("--max-count={limit}");
    let mut args: Vec<OsString> = vec![
        OsString::from("log"),
        OsString::from("-z"),
        OsString::from("--no-color"),
        OsString::from(format),
        OsString::from(skip),
        OsString::from(max),
        OsString::from(revision),
    ];
    if let Some(path) = path {
        args.push(OsString::from("--"));
        // `RepoPath` keeps raw bytes; `--literal-pathspecs` keeps the value
        // from being interpreted as a glob.
        args.push(path.to_os_string());
    }
    let arg_refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let stdout = runner.run_os(&arg_refs)?;
    if !stdout.success() {
        return Err(GitError::Failed {
            status: stdout.status,
            stderr: stdout.stderr.trim().to_owned(),
        });
    }
    parse_log(&stdout.stdout)
}

/// Counts the commits `log` would list for the same revision and path,
/// including Git's history simplification for a pathspec.
pub(crate) fn count(
    runner: &GitRunner,
    revision: &str,
    path: Option<&RepoPath>,
) -> Result<usize, GitError> {
    let mut args: Vec<OsString> = vec![
        OsString::from("rev-list"),
        OsString::from("--count"),
        OsString::from(revision),
    ];
    if let Some(path) = path {
        args.push(OsString::from("--"));
        args.push(path.to_os_string());
    }
    let arg_refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let stdout = runner.run_os(&arg_refs)?;
    if !stdout.success() {
        return Err(GitError::Failed {
            status: stdout.status,
            stderr: stdout.stderr.trim().to_owned(),
        });
    }
    let text = std::str::from_utf8(&stdout.stdout)
        .map_err(|error| GitError::parse(format!("invalid rev-list count: {error}")))?;
    text.trim()
        .parse()
        .map_err(|_| GitError::parse("invalid rev-list count"))
}

fn parse_log(stdout: &[u8]) -> Result<Vec<CommitInfo>, GitError> {
    let mut fields = stdout.split(|byte| *byte == 0).peekable();
    let mut commits = Vec::new();
    // `-z` terminates each record with NUL, so every commit contributes its
    // five formatted fields and the terminator separates records.
    while fields.peek().is_some() {
        let id = match fields.next() {
            Some(field) if !field.is_empty() => field,
            _ => break,
        };
        let parents = fields
            .next()
            .ok_or_else(|| GitError::parse("log record without parents"))?;
        let author = fields
            .next()
            .ok_or_else(|| GitError::parse("log record without an author"))?;
        let authored_at = fields
            .next()
            .ok_or_else(|| GitError::parse("log record without a timestamp"))?;
        let summary = fields
            .next()
            .ok_or_else(|| GitError::parse("log record without a summary"))?;

        let id = Oid::from_hex_bytes(id)
            .map_err(|error| GitError::parse(format!("invalid commit id in log: {error}")))?;
        let parents = if parents.is_empty() {
            Vec::new()
        } else {
            let mut parsed = Vec::new();
            for parent in parents.split(|byte| *byte == b' ') {
                parsed.push(Oid::from_hex_bytes(parent).map_err(|error| {
                    GitError::parse(format!("invalid parent id in log: {error}"))
                })?);
            }
            parsed
        };
        let authored_at = std::str::from_utf8(authored_at)
            .ok()
            .and_then(|text| text.parse::<i64>().ok())
            .ok_or_else(|| GitError::parse("invalid timestamp in log"))?;
        commits.push(CommitInfo {
            id,
            first_parent: parents.first().copied(),
            parents,
            author_name: String::from_utf8_lossy(author).into_owned(),
            authored_at,
            summary: String::from_utf8_lossy(summary).into_owned(),
        });
    }
    Ok(commits)
}
