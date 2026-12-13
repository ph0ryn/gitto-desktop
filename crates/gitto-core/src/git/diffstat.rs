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
    let (args, root_header) = diff_args(range, &["--numstat"]);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let stdout = runner.run_ok(&arg_refs)?;
    parse_numstat(&stdout, root_header)
}

/// Reads both change records and line counts in one Git invocation.
///
/// The two formats are independent outputs of the same diff, so asking for
/// both costs one subprocess instead of two. Git writes every `--raw` record
/// first and every `--numstat` record after it; a `--raw` record starts with
/// `:`, which no `--numstat` record can (its first field is a count or `-`).
pub(crate) fn raw_and_numstat(
    runner: &GitRunner,
    range: DiffRange,
) -> Result<(Vec<RawEntry>, Vec<NumStatEntry>), GitError> {
    let (args, root_header) = diff_args(range, &["--raw", "--numstat"]);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let stdout = runner.run_ok(&arg_refs)?;
    parse_raw_and_numstat(&stdout, root_header)
}

/// Arguments for one diff, plus the root commit whose header Git prepends.
fn diff_args(range: DiffRange, formats: &[&str]) -> (Vec<String>, Option<Oid>) {
    let (command, cached, revisions, root_header) = match range {
        DiffRange::Worktree { staged } => ("diff", staged, Vec::new(), None),
        DiffRange::Commits {
            old: Some(old),
            new,
        } => ("diff-tree", false, vec![old.to_hex(), new.to_hex()], None),
        DiffRange::Commits { old: None, new } => (
            "diff-tree",
            false,
            vec!["--root".to_owned(), new.to_hex()],
            Some(new),
        ),
        DiffRange::CommitToIndex { commit } => ("diff", true, vec![commit.to_hex()], None),
        DiffRange::CommitToWorktree { commit } => ("diff", false, vec![commit.to_hex()], None),
    };
    let mut args = vec![command.to_owned()];
    if command == "diff-tree" {
        args.push("-r".to_owned());
    }
    args.extend(formats.iter().copied().map(str::to_owned));
    args.extend(["-z", "-M", "--no-ext-diff", "--no-textconv"].map(str::to_owned));
    if cached {
        args.push("--cached".to_owned());
    }
    args.extend(revisions);
    (args, root_header)
}

pub(crate) fn parse_numstat(
    stdout: &[u8],
    root_header: Option<Oid>,
) -> Result<Vec<NumStatEntry>, GitError> {
    let records = nul_records(stdout);
    let mut entries = Vec::new();
    let mut index = skip_root_header(&records, root_header);
    while index < records.len() {
        entries.push(parse_numstat_record(&records, &mut index)?);
    }
    Ok(entries)
}

/// Parses `--raw` records followed by `--numstat` records.
pub(crate) fn parse_raw_and_numstat(
    stdout: &[u8],
    root_header: Option<Oid>,
) -> Result<(Vec<RawEntry>, Vec<NumStatEntry>), GitError> {
    let records = nul_records(stdout);
    let mut index = skip_root_header(&records, root_header);
    let mut entries = Vec::new();
    while records
        .get(index)
        .is_some_and(|record| record.starts_with(b":"))
    {
        entries.push(parse_raw_record(&records, &mut index)?);
    }
    let mut stats = Vec::new();
    while index < records.len() {
        stats.push(parse_numstat_record(&records, &mut index)?);
    }
    Ok((entries, stats))
}

fn skip_root_header(records: &[&[u8]], root_header: Option<Oid>) -> usize {
    match root_header {
        Some(root)
            if records
                .first()
                .is_some_and(|record| Oid::from_hex_bytes(record).is_ok_and(|oid| oid == root)) =>
        {
            1
        }
        _ => 0,
    }
}

/// Parses one `--numstat` record and advances `index` past its NUL records.
fn parse_numstat_record(records: &[&[u8]], index: &mut usize) -> Result<NumStatEntry, GitError> {
    let record = records[*index];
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
            .get(*index + 1)
            .ok_or_else(|| GitError::parse("numstat rename without an original path"))?;
        let new = records
            .get(*index + 2)
            .ok_or_else(|| GitError::parse("numstat rename without a new path"))?;
        (
            Some(RepoPath::parse(old).map_err(|error| {
                GitError::parse(format!("invalid original path in numstat: {error}"))
            })?),
            RepoPath::parse(new)
                .map_err(|error| GitError::parse(format!("invalid path in numstat: {error}")))?,
            3,
        )
    } else {
        (
            None,
            RepoPath::parse(rest)
                .map_err(|error| GitError::parse(format!("invalid path in numstat: {error}")))?,
            1,
        )
    };
    *index += consumed;
    Ok(NumStatEntry {
        old_path,
        path,
        additions,
        deletions,
    })
}

/// Parses one `--raw` record and advances `index` past its NUL records.
fn parse_raw_record(records: &[&[u8]], index: &mut usize) -> Result<RawEntry, GitError> {
    let record = records[*index];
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
            .get(*index + 1)
            .ok_or_else(|| GitError::parse("raw rename without an original path"))?;
        let new = records
            .get(*index + 2)
            .ok_or_else(|| GitError::parse("raw rename without a new path"))?;
        (
            Some(RepoPath::parse(old).map_err(|error| {
                GitError::parse(format!("invalid original path in raw diff: {error}"))
            })?),
            RepoPath::parse(new)
                .map_err(|error| GitError::parse(format!("invalid path in raw diff: {error}")))?,
            3,
        )
    } else {
        let path = records
            .get(*index + 1)
            .ok_or_else(|| GitError::parse("raw diff record without a path"))?;
        (
            None,
            RepoPath::parse(path)
                .map_err(|error| GitError::parse(format!("invalid path in raw diff: {error}")))?,
            2,
        )
    };
    *index += consumed;
    Ok(RawEntry {
        old_mode,
        new_mode,
        old_oid,
        new_oid,
        status,
        old_path,
        path,
    })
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
        let (entries, stats) = parse_raw_and_numstat(raw, None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].status, b'A');
        assert_eq!(entries[0].path.display(), "a.txt");
        assert_eq!(entries[0].old_mode, None);
        assert_eq!(entries[0].new_mode, Some(FileMode::Regular));
        assert!(stats.is_empty());
    }

    #[test]
    fn skips_root_commit_header() {
        let commit = Oid::from_hex("1111111111111111111111111111111111111111").unwrap();
        let raw = b"1111111111111111111111111111111111111111\0-\t-\tbin.dat\0";
        let entries = parse_numstat(raw, Some(commit)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path.display(), "bin.dat");
    }

    #[test]
    fn splits_raw_and_numstat_records_in_one_output() {
        // Git writes every `--raw` record (with renames as three NUL records)
        // before the `--numstat` records of the same diff.
        let raw = b"\
:000000 100644 0000000000000000000000000000000000000000 1111111111111111111111111111111111111111 A\0added.txt\0\
:100644 100644 2222222222222222222222222222222222222222 3333333333333333333333333333333333333333 M\0mod.txt\0\
:100644 100644 4444444444444444444444444444444444444444 4444444444444444444444444444444444444444 R100\0old.txt\0new.txt\0\
2\t0\tadded.txt\0\
1\t1\tmod.txt\0\
0\t0\t\0old.txt\0new.txt\0";
        let (entries, stats) = parse_raw_and_numstat(raw, None).unwrap();

        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].status, b'A');
        assert_eq!(entries[0].path.display(), "added.txt");
        assert_eq!(entries[1].status, b'M');
        assert_eq!(entries[2].status, b'R');
        assert_eq!(
            entries[2].old_path.as_ref().map(RepoPath::display),
            Some("old.txt".to_owned())
        );
        assert_eq!(entries[2].path.display(), "new.txt");

        assert_eq!(stats.len(), 3);
        assert_eq!((stats[0].additions, stats[0].deletions), (Some(2), Some(0)));
        assert_eq!((stats[1].additions, stats[1].deletions), (Some(1), Some(1)));
        assert_eq!(
            stats[2].old_path.as_ref().map(RepoPath::display),
            Some("old.txt".to_owned())
        );
        assert_eq!(stats[2].path.display(), "new.txt");
    }

    #[test]
    fn skips_root_header_before_both_sections() {
        let commit = Oid::from_hex("1111111111111111111111111111111111111111").unwrap();
        let raw = b"\
1111111111111111111111111111111111111111\0\
:000000 100644 0000000000000000000000000000000000000000 2222222222222222222222222222222222222222 A\0a.txt\0\
-\t-\ta.txt\0";
        let (entries, stats) = parse_raw_and_numstat(raw, Some(commit)).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path.display(), "a.txt");
        assert_eq!(stats.len(), 1);
        assert!(stats[0].is_binary());
    }

    #[test]
    fn raw_and_numstat_accept_empty_output() {
        let (entries, stats) = parse_raw_and_numstat(b"", None).unwrap();
        assert!(entries.is_empty());
        assert!(stats.is_empty());
    }

    #[test]
    fn combined_output_without_numstat_keeps_every_raw_record() {
        // A path may itself start with `:`; only record boundaries decide
        // where the raw section ends.
        let raw = b":100644 100644 0000000000000000000000000000000000000000 2222222222222222222222222222222222222222 A\0:odd.txt\0";
        let (entries, stats) = parse_raw_and_numstat(raw, None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path.display(), ":odd.txt");
        assert!(stats.is_empty());
    }
}
