use crate::browse::content::FileMode;
use crate::path::RepoPath;

use super::repo::Oid;
use super::{GitError, GitRunner, nul_records};
use std::ffi::OsStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeEntry {
    pub path: RepoPath,
    pub mode: FileMode,
    pub oid: Oid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexEntry {
    pub path: RepoPath,
    pub mode: FileMode,
    pub oid: Oid,
    pub stage: u8,
}

pub(crate) fn ls_tree(runner: &GitRunner, commit: Oid) -> Result<Vec<TreeEntry>, GitError> {
    let stdout = runner.run_ok(&["ls-tree", "-r", "-z", &commit.to_hex()])?;
    parse_tree_entries(&stdout)
}

pub(crate) fn ls_tree_path(
    runner: &GitRunner,
    commit: Oid,
    path: &RepoPath,
) -> Result<Option<TreeEntry>, GitError> {
    let commit_text = commit.to_hex();
    let path_text = path.to_os_string();
    let stdout = runner.run_os(&[
        OsStr::new("ls-tree"),
        OsStr::new("-z"),
        OsStr::new("--full-tree"),
        OsStr::new(&commit_text),
        OsStr::new("--"),
        OsStr::new(&path_text),
    ])?;
    if !stdout.success() {
        return Err(GitError::Failed {
            status: stdout.status,
            stderr: stdout.stderr.trim().to_owned(),
        });
    }
    let entries = parse_tree_entries(&stdout.stdout)?;
    Ok(entries.into_iter().next())
}

pub(crate) fn ls_index(runner: &GitRunner) -> Result<Vec<IndexEntry>, GitError> {
    let stdout = runner.run_ok(&["ls-files", "-s", "-z"])?;
    parse_index_entries(&stdout)
}

pub(crate) fn ls_index_path(
    runner: &GitRunner,
    path: &RepoPath,
    stage: u8,
) -> Result<Option<IndexEntry>, GitError> {
    let entries = ls_index_entries_path(runner, path)?;
    Ok(entries.into_iter().find(|entry| entry.stage == stage))
}

pub(crate) fn ls_index_entries_path(
    runner: &GitRunner,
    path: &RepoPath,
) -> Result<Vec<IndexEntry>, GitError> {
    let path_text = path.to_os_string();
    let stdout = runner.run_os(&[
        OsStr::new("ls-files"),
        OsStr::new("-s"),
        OsStr::new("-z"),
        OsStr::new("--"),
        OsStr::new(&path_text),
    ])?;
    if !stdout.success() {
        return Err(GitError::Failed {
            status: stdout.status,
            stderr: stdout.stderr.trim().to_owned(),
        });
    }
    Ok(parse_index_entries(&stdout.stdout)?
        .into_iter()
        .filter(|entry| entry.path == *path)
        .collect())
}

fn parse_tree_entries(stdout: &[u8]) -> Result<Vec<TreeEntry>, GitError> {
    let mut entries = Vec::new();
    for record in nul_records(stdout) {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| GitError::parse("ls-tree record without a path"))?;
        let (meta, path) = record.split_at(tab);
        let path = &path[1..];
        let mut fields = meta.split(|byte| *byte == b' ');
        let mode_text = fields
            .next()
            .ok_or_else(|| GitError::parse("ls-tree record without a mode"))?;
        let kind = fields
            .next()
            .ok_or_else(|| GitError::parse("ls-tree record without a type"))?;
        let oid_text = fields
            .next()
            .ok_or_else(|| GitError::parse("ls-tree record without an object name"))?;
        if kind != b"blob" && kind != b"commit" {
            continue;
        }
        let path = RepoPath::parse(path)
            .map_err(|error| GitError::parse(format!("invalid path in ls-tree: {error}")))?;
        let oid = Oid::from_hex_bytes(oid_text)
            .map_err(|error| GitError::parse(format!("invalid object name in ls-tree: {error}")))?;
        entries.push(TreeEntry {
            path,
            mode: parse_mode(mode_text)?,
            oid,
        });
    }
    Ok(entries)
}

fn parse_index_entries(stdout: &[u8]) -> Result<Vec<IndexEntry>, GitError> {
    let mut entries = Vec::new();
    for record in nul_records(stdout) {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| GitError::parse("ls-files record without a path"))?;
        let (meta, path) = record.split_at(tab);
        let path = &path[1..];
        let mut fields = meta.split(|byte| *byte == b' ');
        let mode_text = fields
            .next()
            .ok_or_else(|| GitError::parse("ls-files record without a mode"))?;
        let oid_text = fields
            .next()
            .ok_or_else(|| GitError::parse("ls-files record without an object name"))?;
        let stage_text = fields
            .next()
            .ok_or_else(|| GitError::parse("ls-files record without a stage"))?;
        let stage = std::str::from_utf8(stage_text)
            .ok()
            .and_then(|text| text.parse::<u8>().ok())
            .ok_or_else(|| GitError::parse("invalid stage in ls-files record"))?;
        let path = RepoPath::parse(path)
            .map_err(|error| GitError::parse(format!("invalid path in ls-files: {error}")))?;
        let oid = Oid::from_hex_bytes(oid_text).map_err(|error| {
            GitError::parse(format!("invalid object name in ls-files: {error}"))
        })?;
        entries.push(IndexEntry {
            path,
            mode: parse_mode(mode_text)?,
            oid,
            stage,
        });
    }
    Ok(entries)
}

pub(crate) fn list_worktree_paths(runner: &GitRunner) -> Result<Vec<RepoPath>, GitError> {
    let stdout = runner.run_ok(&["ls-files", "-z", "-co", "--exclude-standard"])?;
    parse_paths(&stdout)
}

pub(crate) fn list_untracked_paths(runner: &GitRunner) -> Result<Vec<RepoPath>, GitError> {
    let stdout = runner.run_ok(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    parse_paths(&stdout)
}

fn parse_paths(stdout: &[u8]) -> Result<Vec<RepoPath>, GitError> {
    let mut paths = Vec::new();
    for record in nul_records(stdout) {
        paths.push(
            RepoPath::parse(record)
                .map_err(|error| GitError::parse(format!("invalid path in ls-files: {error}")))?,
        );
    }
    Ok(paths)
}

fn parse_mode(field: &[u8]) -> Result<FileMode, GitError> {
    let text =
        std::str::from_utf8(field).map_err(|_| GitError::parse("mode field is not valid text"))?;
    FileMode::from_octal(text).ok_or_else(|| GitError::parse(format!("unknown file mode: {text}")))
}
