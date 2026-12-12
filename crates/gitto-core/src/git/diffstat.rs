//! Parsing of `diff --raw` and `diff --numstat` output.

use crate::browse::content::FileMode;
use crate::path::RepoPath;

use super::repo::Oid;
use super::{GitError, GitRunner, nul_records};

/// Which two states are being compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiffRange {
    /// `staged` selects HEAD..index; otherwise index..working tree.
    Worktree { staged: bool },
    /// `old` is `None` for the root commit (compare against the empty tree).
    Commits { old: Option<Oid>, new: Oid },
    /// A commit against the index (`git diff --cached <commit>`).
    CommitToIndex { commit: Oid },
    /// A commit against the working tree (`git diff <commit>`).
    CommitToWorktree { commit: Oid },
}

/// One `--numstat` entry. `None` counts mean Git treated the file as binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NumStatEntry {
    pub old_path: Option<RepoPath>,
    pub path: RepoPath,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
}

impl NumStatEntry {
    pub(crate) fn is_binary(&self) -> bool {
        self.additions.is_none() || self.deletions.is_none()
    }
}

/// One `--raw` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawEntry {
    pub old_mode: Option<FileMode>,
    pub new_mode: Option<FileMode>,
    pub old_oid: Option<Oid>,
    pub new_oid: Option<Oid>,
    /// Single-letter status: `A`, `D`, `M`, `R`, `C` or `T`.
    pub status: u8,
    pub old_path: Option<RepoPath>,
    pub path: RepoPath,
}

pub(crate) fn numstat(runner: &GitRunner, range: DiffRange) -> Result<Vec<NumStatEntry>, GitError> {
    let mut args: Vec<String> = match range {
        DiffRange::Worktree { staged: true } => vec![
            "diff",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--cached",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::Worktree { staged: false } => vec![
            "diff",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::Commits { .. } => vec![
            "diff-tree",
            "-r",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::CommitToIndex { .. } => vec![
            "diff",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--cached",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::CommitToWorktree { .. } => vec![
            "diff",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    };
    let root_header = match range {
        DiffRange::Commits {
            old: Some(old),
            new,
        } => {
            args.push(old.to_hex());
            args.push(new.to_hex());
            None
        }
        DiffRange::Commits { old: None, new } => {
            args.push("--root".to_owned());
            args.push(new.to_hex());
            Some(new)
        }
        DiffRange::CommitToIndex { commit } | DiffRange::CommitToWorktree { commit } => {
            args.push(commit.to_hex());
            None
        }
        DiffRange::Worktree { .. } => None,
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let stdout = runner.run_ok(&arg_refs)?;
    parse_numstat(&stdout, root_header)
}

pub(crate) fn raw(runner: &GitRunner, range: DiffRange) -> Result<Vec<RawEntry>, GitError> {
    let mut args: Vec<String> = match range {
        DiffRange::Worktree { staged: true } => vec![
            "diff",
            "--raw",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--cached",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::Worktree { staged: false } => vec![
            "diff",
            "--raw",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::Commits { .. } => vec![
            "diff-tree",
            "-r",
            "--raw",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::CommitToIndex { .. } => vec![
            "diff",
            "--raw",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--cached",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        DiffRange::CommitToWorktree { .. } => vec![
            "diff",
            "--raw",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    };
    let root_header = match range {
        DiffRange::Commits {
            old: Some(old),
            new,
        } => {
            args.push(old.to_hex());
            args.push(new.to_hex());
            None
        }
        DiffRange::Commits { old: None, new } => {
            args.push("--root".to_owned());
            args.push(new.to_hex());
            Some(new)
        }
        DiffRange::CommitToIndex { commit } | DiffRange::CommitToWorktree { commit } => {
            args.push(commit.to_hex());
            None
        }
        DiffRange::Worktree { .. } => None,
    };
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let stdout = runner.run_ok(&arg_refs)?;
    parse_raw(&stdout, root_header)
}

pub(crate) fn parse_numstat(
    stdout: &[u8],
    root_header: Option<Oid>,
) -> Result<Vec<NumStatEntry>, GitError> {
    let records = nul_records(stdout);
    let mut entries = Vec::new();
    let mut index = 0;
    if let Some(root) = root_header
        && records
            .first()
            .is_some_and(|record| Oid::from_hex_bytes(record).is_ok_and(|oid| oid == root))
    {
        index = 1;
    }
    while index < records.len() {
        let record = records[index];
        let first_tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| GitError::parse("numstat record without a tab"))?;
        let second_tab = record[first_tab + 1..]
            .iter()
            .position(|byte| *byte == b'\t')
            .map(|offset| first_tab + 1 + offset)
            .ok_or_else(|| GitError::parse("numstat record without a second tab"))?;
        let additions = parse_count(&record[..first_tab])?;
        let deletions = parse_count(&record[first_tab + 1..second_tab])?;
        let rest = &record[second_tab + 1..];
        let (old_path, path, consumed) = if rest.is_empty() {
            let old = records
                .get(index + 1)
                .ok_or_else(|| GitError::parse("numstat rename without an original path"))?;
            let new = records
                .get(index + 2)
                .ok_or_else(|| GitError::parse("numstat rename without a new path"))?;
            (
                Some(RepoPath::parse(old).map_err(|error| {
                    GitError::parse(format!("invalid original path in numstat: {error}"))
                })?),
                RepoPath::parse(new).map_err(|error| {
                    GitError::parse(format!("invalid path in numstat: {error}"))
                })?,
                3,
            )
        } else {
            (
                None,
                RepoPath::parse(rest).map_err(|error| {
                    GitError::parse(format!("invalid path in numstat: {error}"))
                })?,
                1,
            )
        };
        entries.push(NumStatEntry {
            old_path,
            path,
            additions,
            deletions,
        });
        index += consumed;
    }
    Ok(entries)
}

pub(crate) fn parse_raw(
    stdout: &[u8],
    root_header: Option<Oid>,
) -> Result<Vec<RawEntry>, GitError> {
    let records = nul_records(stdout);
    let mut entries = Vec::new();
    let mut index = 0;
    if let Some(root) = root_header
        && records
            .first()
            .is_some_and(|record| Oid::from_hex_bytes(record).is_ok_and(|oid| oid == root))
    {
        index = 1;
    }
    while index < records.len() {
        let record = records[index];
        let meta = record
            .strip_prefix(b":")
            .ok_or_else(|| GitError::parse("raw diff record does not start with ':'"))?;
        let mut fields = meta.split(|byte| *byte == b' ');
        let old_mode = parse_mode(
            fields
                .next()
                .ok_or_else(|| GitError::parse("raw diff record without an old mode"))?,
        )?;
        let new_mode = parse_mode(
            fields
                .next()
                .ok_or_else(|| GitError::parse("raw diff record without a new mode"))?,
        )?;
        let old_oid = parse_oid(
            fields
                .next()
                .ok_or_else(|| GitError::parse("raw diff record without an old object"))?,
        )?;
        let new_oid = parse_oid(
            fields
                .next()
                .ok_or_else(|| GitError::parse("raw diff record without a new object"))?,
        )?;
        let status_field = fields
            .next()
            .ok_or_else(|| GitError::parse("raw diff record without a status"))?;
        let status = *status_field
            .first()
            .ok_or_else(|| GitError::parse("empty status in raw diff record"))?;
        let (old_path, path, consumed) = if status == b'R' || status == b'C' {
            let old = records
                .get(index + 1)
                .ok_or_else(|| GitError::parse("raw rename without an original path"))?;
            let new = records
                .get(index + 2)
                .ok_or_else(|| GitError::parse("raw rename without a new path"))?;
            (
                Some(RepoPath::parse(old).map_err(|error| {
                    GitError::parse(format!("invalid original path in raw diff: {error}"))
                })?),
                RepoPath::parse(new).map_err(|error| {
                    GitError::parse(format!("invalid path in raw diff: {error}"))
                })?,
                3,
            )
        } else {
            let path = records
                .get(index + 1)
                .ok_or_else(|| GitError::parse("raw diff record without a path"))?;
            (
                None,
                RepoPath::parse(path).map_err(|error| {
                    GitError::parse(format!("invalid path in raw diff: {error}"))
                })?,
                2,
            )
        };
        entries.push(RawEntry {
            old_mode,
            new_mode,
            old_oid,
            new_oid,
            status,
            old_path,
            path,
        });
        index += consumed;
    }
    Ok(entries)
}

/// Reverses the direction of `--numstat` entries.
pub(crate) fn reverse_numstat(entries: Vec<NumStatEntry>) -> Vec<NumStatEntry> {
    entries
        .into_iter()
        .map(|entry| {
            let old_path = if entry.old_path.is_some() {
                Some(entry.path.clone())
            } else {
                None
            };
            let path = entry.old_path.unwrap_or_else(|| entry.path.clone());
            NumStatEntry {
                old_path,
                path,
                additions: entry.deletions,
                deletions: entry.additions,
            }
        })
        .collect()
}

/// Reverses the direction of `--raw` entries.
pub(crate) fn reverse_raw(entries: Vec<RawEntry>) -> Vec<RawEntry> {
    entries
        .into_iter()
        .map(|entry| {
            let old_path = if entry.old_path.is_some() {
                Some(entry.path.clone())
            } else {
                None
            };
            let path = entry.old_path.unwrap_or_else(|| entry.path.clone());
            RawEntry {
                old_mode: entry.new_mode,
                new_mode: entry.old_mode,
                old_oid: entry.new_oid,
                new_oid: entry.old_oid,
                status: match entry.status {
                    b'A' => b'D',
                    b'D' => b'A',
                    other => other,
                },
                old_path,
                path,
            }
        })
        .collect()
}

fn parse_count(field: &[u8]) -> Result<Option<u32>, GitError> {
    if field == b"-" {
        return Ok(None);
    }
    let text = std::str::from_utf8(field)
        .map_err(|_| GitError::parse("numstat count is not valid text"))?;
    text.parse::<u32>()
        .map(Some)
        .map_err(|_| GitError::parse("invalid numstat count"))
}

fn parse_mode(field: &[u8]) -> Result<Option<FileMode>, GitError> {
    let text =
        std::str::from_utf8(field).map_err(|_| GitError::parse("mode field is not valid text"))?;
    if text == "000000" {
        return Ok(None);
    }
    FileMode::from_octal(text)
        .map(Some)
        .ok_or_else(|| GitError::parse(format!("unknown file mode in raw diff: {text}")))
}

fn parse_oid(field: &[u8]) -> Result<Option<Oid>, GitError> {
    if field.iter().all(|byte| *byte == b'0') {
        return Ok(None);
    }
    Oid::from_hex_bytes(field)
        .map(Some)
        .map_err(|error| GitError::parse(format!("invalid object name in raw diff: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numstat_rename() {
        let raw = b"-\t-\t\0old.dat\0new.dat\0";
        let entries = parse_numstat(raw, None).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_binary());
        assert_eq!(entries[0].path.display(), "new.dat");
        assert_eq!(
            entries[0].old_path.as_ref().map(RepoPath::display),
            Some("old.dat".to_owned())
        );
    }

    #[test]
    fn parses_raw_add() {
        let raw = b":000000 100644 0000000000000000000000000000000000000000 1111111111111111111111111111111111111111 A\0a.txt\0";
        let entries = parse_raw(raw, None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, b'A');
        assert_eq!(entries[0].path.display(), "a.txt");
        assert_eq!(entries[0].old_mode, None);
        assert_eq!(entries[0].new_mode, Some(FileMode::Regular));
    }

    #[test]
    fn skips_root_commit_header() {
        let commit = Oid::from_hex("1111111111111111111111111111111111111111").unwrap();
        let raw = b"1111111111111111111111111111111111111111\0-\t-\tbin.dat\0";
        let entries = parse_numstat(raw, Some(commit)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path.display(), "bin.dat");
    }
}
