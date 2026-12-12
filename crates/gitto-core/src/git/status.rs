//! Parsing of `git status --porcelain=v2 -z -uall`.

use crate::browse::content::FileMode;
use crate::path::RepoPath;

use super::repo::Oid;
use super::{GitError, GitRunner, nul_records};

/// Which family of status record this entry came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatusKind {
    /// `1` records: a tracked path with staged and/or unstaged changes.
    Changed,
    /// `2` records: a rename or copy, with the original path.
    Renamed,
    Copied,
    /// `u` records: an unmerged path with up to three index stages.
    Unmerged,
    /// `?` records: an untracked path.
    Untracked,
    /// `!` records: an ignored path (only with `--ignored`).
    Ignored,
}

/// Conflict stages reported by `u` records and by `ls-files -s`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConflictStages {
    pub base: Option<(FileMode, Oid)>,
    pub ours: Option<(FileMode, Oid)>,
    pub theirs: Option<(FileMode, Oid)>,
    pub worktree_mode: Option<FileMode>,
}

/// One record of `status --porcelain=v2 -z`.
#[derive(Clone, Debug)]
pub(crate) struct StatusEntry {
    pub kind: StatusKind,
    pub path: RepoPath,
    pub orig_path: Option<RepoPath>,
    /// `X`: HEAD to index. `.` means unchanged.
    pub index_status: u8,
    /// `Y`: index to working tree. `.` means unchanged.
    pub worktree_status: u8,
    pub head_mode: Option<FileMode>,
    pub index_mode: Option<FileMode>,
    pub worktree_mode: Option<FileMode>,
    pub stages: Option<ConflictStages>,
}

/// Reads the full working status in one Git invocation.
pub(crate) fn read_status(runner: &GitRunner) -> Result<Vec<StatusEntry>, GitError> {
    let stdout = runner.run_ok(&["status", "--porcelain=v2", "-z", "-uall"])?;
    parse_status(&stdout)
}

pub(crate) fn parse_status(stdout: &[u8]) -> Result<Vec<StatusEntry>, GitError> {
    let records = nul_records(stdout);
    let mut entries = Vec::new();
    let mut index = 0;
    while index < records.len() {
        let record = records[index];
        match record.first().copied() {
            Some(b'1') => entries.push(parse_changed(record)?),
            Some(b'2') => {
                let orig = records
                    .get(index + 1)
                    .copied()
                    .ok_or_else(|| GitError::parse("status rename record without original path"))?;
                entries.push(parse_renamed(record, orig)?);
                index += 1;
            }
            Some(b'u') => entries.push(parse_unmerged(record)?),
            Some(b'?') => entries.push(parse_plain(record, StatusKind::Untracked)?),
            Some(b'!') => entries.push(parse_plain(record, StatusKind::Ignored)?),
            Some(other) => {
                return Err(GitError::parse(format!(
                    "unknown status record: {}",
                    other as char
                )));
            }
            None => return Err(GitError::parse("empty status record")),
        }
        index += 1;
    }
    Ok(entries)
}

fn parse_changed(record: &[u8]) -> Result<StatusEntry, GitError> {
    // 1 XY sub mH mI mW hH hI path
    let (fields, path) = split_fields(record, 8)?;
    let xy = fields[1];
    let path = RepoPath::parse(path)
        .map_err(|error| GitError::parse(format!("invalid path in status: {error}")))?;
    Ok(StatusEntry {
        kind: StatusKind::Changed,
        path,
        orig_path: None,
        index_status: xy.first().copied().unwrap_or(b'.'),
        worktree_status: xy.get(1).copied().unwrap_or(b'.'),
        head_mode: parse_mode(fields[3])?,
        index_mode: parse_mode(fields[4])?,
        worktree_mode: parse_mode(fields[5])?,
        stages: None,
    })
}

fn parse_renamed(record: &[u8], orig: &[u8]) -> Result<StatusEntry, GitError> {
    // 2 XY sub mH mI mW hH hI Xscore path
    let (fields, path) = split_fields(record, 9)?;
    let xy = fields[1];
    let path = RepoPath::parse(path)
        .map_err(|error| GitError::parse(format!("invalid path in status: {error}")))?;
    let orig_path = RepoPath::parse(orig)
        .map_err(|error| GitError::parse(format!("invalid original path in status: {error}")))?;
    let kind = if xy.first() == Some(&b'C') || xy.get(1) == Some(&b'C') {
        StatusKind::Copied
    } else {
        StatusKind::Renamed
    };
    Ok(StatusEntry {
        kind,
        path,
        orig_path: Some(orig_path),
        index_status: xy.first().copied().unwrap_or(b'.'),
        worktree_status: xy.get(1).copied().unwrap_or(b'.'),
        head_mode: parse_mode(fields[3])?,
        index_mode: parse_mode(fields[4])?,
        worktree_mode: parse_mode(fields[5])?,
        stages: None,
    })
}

fn parse_unmerged(record: &[u8]) -> Result<StatusEntry, GitError> {
    // u XY sub m1 m2 m3 mW h1 h2 h3 path
    let (fields, path) = split_fields(record, 10)?;
    let xy = fields[1];
    let path = RepoPath::parse(path)
        .map_err(|error| GitError::parse(format!("invalid path in status: {error}")))?;
    let mut stages = ConflictStages::default();
    let base_mode = parse_mode(fields[3])?;
    let ours_mode = parse_mode(fields[4])?;
    let theirs_mode = parse_mode(fields[5])?;
    let base_oid = parse_oid(fields[7])?;
    let ours_oid = parse_oid(fields[8])?;
    let theirs_oid = parse_oid(fields[9])?;
    if let (Some(mode), Some(oid)) = (base_mode, base_oid) {
        stages.base = Some((mode, oid));
    }
    if let (Some(mode), Some(oid)) = (ours_mode, ours_oid) {
        stages.ours = Some((mode, oid));
    }
    if let (Some(mode), Some(oid)) = (theirs_mode, theirs_oid) {
        stages.theirs = Some((mode, oid));
    }
    stages.worktree_mode = parse_mode(fields[6])?;
    Ok(StatusEntry {
        kind: StatusKind::Unmerged,
        path,
        orig_path: None,
        index_status: xy.first().copied().unwrap_or(b'.'),
        worktree_status: xy.get(1).copied().unwrap_or(b'.'),
        head_mode: None,
        index_mode: ours_mode,
        worktree_mode: stages.worktree_mode,
        stages: Some(stages),
    })
}

fn parse_plain(record: &[u8], kind: StatusKind) -> Result<StatusEntry, GitError> {
    // ? path  /  ! path
    let path = record
        .strip_prefix(b"? ")
        .or_else(|| record.strip_prefix(b"! "))
        .ok_or_else(|| GitError::parse("malformed untracked status record"))?;
    let path = RepoPath::parse(path)
        .map_err(|error| GitError::parse(format!("invalid path in status: {error}")))?;
    Ok(StatusEntry {
        kind,
        path,
        orig_path: None,
        index_status: b'?',
        worktree_status: b'?',
        head_mode: None,
        index_mode: None,
        worktree_mode: None,
        stages: None,
    })
}

fn split_fields(record: &[u8], count: usize) -> Result<(Vec<&[u8]>, &[u8]), GitError> {
    let mut fields = Vec::with_capacity(count);
    let mut rest = record;
    for _ in 0..count {
        let space = rest
            .iter()
            .position(|byte| *byte == b' ')
            .ok_or_else(|| GitError::parse("status record has too few fields"))?;
        fields.push(&rest[..space]);
        rest = &rest[space + 1..];
    }
    Ok((fields, rest))
}

fn parse_mode(field: &[u8]) -> Result<Option<FileMode>, GitError> {
    let text =
        std::str::from_utf8(field).map_err(|_| GitError::parse("mode field is not valid text"))?;
    if text == "000000" {
        return Ok(None);
    }
    FileMode::from_octal(text)
        .map(Some)
        .ok_or_else(|| GitError::parse(format!("unknown file mode in status: {text}")))
}

fn parse_oid(field: &[u8]) -> Result<Option<Oid>, GitError> {
    if field.iter().all(|byte| *byte == b'0') {
        return Ok(None);
    }
    Oid::from_hex_bytes(field)
        .map(Some)
        .map_err(|error| GitError::parse(format!("invalid object name in status: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_partially_staged_record() {
        let raw = b"1 MM N... 100644 100644 100755 1111111111111111111111111111111111111111 2222222222222222222222222222222222222222 dir/a b.txt\0";
        let entries = parse_status(raw).unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.kind, StatusKind::Changed);
        assert_eq!(entry.index_status, b'M');
        assert_eq!(entry.worktree_status, b'M');
        assert_eq!(entry.path.display(), "dir/a b.txt");
        assert_eq!(entry.index_mode, Some(FileMode::Regular));
        assert_eq!(entry.worktree_mode, Some(FileMode::Executable));
    }

    #[test]
    fn parses_rename_with_original_path() {
        let raw = b"2 R. N... 100644 100644 100644 1111111111111111111111111111111111111111 2222222222222222222222222222222222222222 R100 new.txt\0old.txt\0";
        let entries = parse_status(raw).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, StatusKind::Renamed);
        assert_eq!(entries[0].path.display(), "new.txt");
        assert_eq!(
            entries[0].orig_path.as_ref().map(RepoPath::display),
            Some("old.txt".to_owned())
        );
    }
}
