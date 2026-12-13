//! The change list of a comparison.

use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;

use crate::browse::content::{ContentError, ContentState, FileMode, ReadLimits};
use crate::browse::version::{IndexStage, ResolvedEnd, VersionPair, VersionRef};
use crate::error::ReadOptions;
use crate::git::GitError;
use crate::git::diffstat::{self, DiffRange, NumStatEntry};
use crate::git::repo::Repository;
use crate::git::status::{self, StatusEntry, StatusKind};
use crate::git::tree;
use crate::path::RepoPath;

use super::compare::{Comparison, ComparisonKind};

/// How a path changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

/// Which comparison row a change belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeRow {
    /// HEAD to index; shown with a check mark (`docs/spec.md:42`).
    Staged,
    /// Index to disk; shown without a check mark (`docs/spec.md:43`).
    Unstaged,
    /// Not split into staged and unstaged rows: conflicted, commit and
    /// Compare changes, and untracked files (whose empty check the pane
    /// still draws; see `stage_check`).
    Single,
}

/// One line of the Changes pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub old_path: Option<RepoPath>,
    pub new_path: Option<RepoPath>,
    pub status: ChangeStatus,
    pub row: ChangeRow,
    pub additions: u32,
    pub deletions: u32,
    pub is_binary: bool,
    /// `Some(true)` staged, `Some(false)` unstaged or untracked (not in
    /// the index), `None` no check column.
    pub stage_check: Option<bool>,
    pub old_mode: Option<FileMode>,
    pub new_mode: Option<FileMode>,
}

/// All changes of one comparison, with totals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeList {
    pub comparison: Comparison,
    pub changes: Vec<FileChange>,
    pub total_additions: u32,
    pub total_deletions: u32,
    pub has_conflicts: bool,
    pub truncated: bool,
}

/// Failure reading a change list.
#[derive(Debug, thiserror::Error)]
pub enum ChangesError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Content(#[from] ContentError),
    #[error("could not list files: {0}")]
    Listing(String),
}

impl Repository {
    /// Builds the change list for a resolved comparison.
    pub fn changes(
        &self,
        comparison: &Comparison,
        options: &ReadOptions,
    ) -> Result<ChangeList, ChangesError> {
        match &comparison.kind {
            ComparisonKind::WorkingTree
            | ComparisonKind::Staged
            | ComparisonKind::Unstaged
            | ComparisonKind::Untracked => self.working_changes(comparison, options),
            ComparisonKind::Commit { .. } | ComparisonKind::Compare { .. } => {
                self.resolved_changes(comparison, options)
            }
        }
    }

    fn working_changes(
        &self,
        comparison: &Comparison,
        options: &ReadOptions,
    ) -> Result<ChangeList, ChangesError> {
        let runner = self.runner();
        let entries = status::read_status(&runner)?;
        let kind = &comparison.kind;
        let want_staged = matches!(kind, ComparisonKind::WorkingTree | ComparisonKind::Staged);
        let want_unstaged = matches!(kind, ComparisonKind::WorkingTree | ComparisonKind::Unstaged);
        let want_untracked = matches!(
            kind,
            ComparisonKind::WorkingTree | ComparisonKind::Untracked
        );
        let want_conflicts = matches!(kind, ComparisonKind::WorkingTree);

        // Only tracked rows with a change on this side consume numstat.
        let tracked = || {
            entries.iter().filter(|entry| {
                matches!(
                    entry.kind,
                    StatusKind::Changed | StatusKind::Renamed | StatusKind::Copied
                )
            })
        };
        let want_staged_stats = want_staged && tracked().any(|entry| entry.index_status != b'.');
        let want_unstaged_stats =
            want_unstaged && tracked().any(|entry| entry.worktree_status != b'.');
        // The two diffs are independent reads of the same repository, so a
        // view that shows both rows (the Working Tree view) runs them
        // together instead of one after the other.
        let (staged_stats, unstaged_stats) = if want_staged_stats && want_unstaged_stats {
            std::thread::scope(|scope| {
                let staged = scope
                    .spawn(|| diffstat::numstat(&runner, DiffRange::Worktree { staged: true }));
                let unstaged = scope
                    .spawn(|| diffstat::numstat(&runner, DiffRange::Worktree { staged: false }));
                (join_scoped(staged), join_scoped(unstaged))
            })
        } else {
            (
                if want_staged_stats {
                    diffstat::numstat(&runner, DiffRange::Worktree { staged: true })
                } else {
                    Ok(Vec::new())
                },
                if want_unstaged_stats {
                    diffstat::numstat(&runner, DiffRange::Worktree { staged: false })
                } else {
                    Ok(Vec::new())
                },
            )
        };
        let staged_stats = index_by_path(staged_stats?);
        let unstaged_stats = index_by_path(unstaged_stats?);

        let mut changes = Vec::new();
        let mut has_conflicts = false;
        for entry in &entries {
            if options.is_cancelled() {
                break;
            }
            match entry.kind {
                StatusKind::Untracked => {
                    if want_untracked {
                        changes.push(self.untracked_change(&entry.path, options)?);
                    }
                }
                StatusKind::Unmerged => {
                    has_conflicts = true;
                    if want_conflicts {
                        changes.push(unmerged_change(entry));
                    }
                }
                StatusKind::Ignored => {}
                StatusKind::Changed | StatusKind::Renamed | StatusKind::Copied => {
                    if want_staged && entry.index_status != b'.' {
                        changes.push(staged_change(entry, staged_stats.get(&entry.path)));
                    }
                    if want_unstaged && entry.worktree_status != b'.' {
                        changes.push(unstaged_change(entry, unstaged_stats.get(&entry.path)));
                    }
                }
            }
        }
        let (total_additions, total_deletions) = totals(&changes);
        Ok(ChangeList {
            comparison: comparison.clone(),
            changes,
            total_additions,
            total_deletions,
            has_conflicts,
            truncated: false,
        })
    }

    fn untracked_change(
        &self,
        path: &RepoPath,
        options: &ReadOptions,
    ) -> Result<FileChange, ChangesError> {
        let (mode, additions, is_binary) = self.worktree_summary(path, &options.limits)?;
        Ok(FileChange {
            old_path: None,
            new_path: Some(path.clone()),
            status: ChangeStatus::Untracked,
            row: ChangeRow::Single,
            additions,
            deletions: 0,
            is_binary,
            stage_check: Some(false),
            old_mode: None,
            new_mode: Some(mode),
        })
    }

    /// Changes between two resolved ends. Compare may mix commits with the
    /// index or the working tree (`docs/spec.md:49`).
    fn resolved_changes(
        &self,
        comparison: &Comparison,
        options: &ReadOptions,
    ) -> Result<ChangeList, ChangesError> {
        let runner = self.runner();
        use ResolvedEnd::{Commit, Empty, Index, Worktree};
        // `git diff` writes the change records and the line counts of one
        // diff together, so one invocation fills both vectors.
        let (range, reversed) = match (comparison.old, comparison.new) {
            (Commit(old), Commit(new)) => (
                DiffRange::Commits {
                    old: Some(old),
                    new,
                },
                false,
            ),
            (Empty, Commit(new)) => (DiffRange::Commits { old: None, new }, false),
            (Commit(commit), Empty) => (
                DiffRange::Commits {
                    old: None,
                    new: commit,
                },
                true,
            ),
            (Commit(commit), Index) => (DiffRange::CommitToIndex { commit }, false),
            (Index, Commit(commit)) => (DiffRange::CommitToIndex { commit }, true),
            (Commit(commit), Worktree) => (DiffRange::CommitToWorktree { commit }, false),
            (Worktree, Commit(commit)) => (DiffRange::CommitToWorktree { commit }, true),
            (Index, Worktree) => (DiffRange::Worktree { staged: false }, false),
            (Worktree, Index) => (DiffRange::Worktree { staged: false }, true),
            (Index, Index) | (Worktree, Worktree) | (Empty, Empty) => {
                return Ok(self.changes_from_raw(comparison, Vec::new(), Vec::new()));
            }
            (Empty, Index) => return self.whole_side_changes(comparison, Index, true, options),
            (Index, Empty) => return self.whole_side_changes(comparison, Index, false, options),
            (Empty, Worktree) => {
                return self.whole_side_changes(comparison, Worktree, true, options);
            }
            (Worktree, Empty) => {
                return self.whole_side_changes(comparison, Worktree, false, options);
            }
        };
        let (raw, stats) = diffstat::raw_and_numstat(&runner, range)?;
        let (raw, stats) = if reversed {
            (diffstat::reverse_raw(raw), diffstat::reverse_numstat(stats))
        } else {
            (raw, stats)
        };
        let mut list = self.changes_from_raw(comparison, raw, stats);
        match (comparison.old, comparison.new) {
            (ResolvedEnd::Commit(_), ResolvedEnd::Worktree) => {
                self.append_untracked(&mut list, true, options)?;
            }
            (ResolvedEnd::Worktree, ResolvedEnd::Commit(_)) => {
                self.append_untracked(&mut list, false, options)?;
            }
            _ => {}
        }
        Ok(list)
    }

    /// Adds untracked working-tree files to a commit-to-worktree comparison so
    /// it matches the Working Tree view (`docs/spec.md:41,44`).
    fn append_untracked(
        &self,
        list: &mut ChangeList,
        added: bool,
        options: &ReadOptions,
    ) -> Result<(), ChangesError> {
        for path in tree::list_untracked_paths(&self.runner())? {
            if options.is_cancelled() {
                break;
            }
            let (mode, lines, is_binary) = self.worktree_summary(&path, &options.limits)?;
            list.changes.push(if added {
                FileChange {
                    old_path: None,
                    new_path: Some(path),
                    status: ChangeStatus::Untracked,
                    row: ChangeRow::Single,
                    additions: lines,
                    deletions: 0,
                    is_binary,
                    stage_check: None,
                    old_mode: None,
                    new_mode: Some(mode),
                }
            } else {
                FileChange {
                    old_path: Some(path),
                    new_path: None,
                    status: ChangeStatus::Deleted,
                    row: ChangeRow::Single,
                    additions: 0,
                    deletions: lines,
                    is_binary,
                    stage_check: None,
                    old_mode: Some(mode),
                    new_mode: None,
                }
            });
        }
        let (total_additions, total_deletions) = totals(&list.changes);
        list.total_additions = total_additions;
        list.total_deletions = total_deletions;
        Ok(())
    }

    /// Every path of one side, as added or deleted. Used when Compare includes
    /// the empty end.
    fn whole_side_changes(
        &self,
        comparison: &Comparison,
        end: ResolvedEnd,
        added: bool,
        options: &ReadOptions,
    ) -> Result<ChangeList, ChangesError> {
        let entries = self
            .all_files(end)
            .map_err(|error| ChangesError::Listing(error.to_string()))?;
        let mut changes = Vec::with_capacity(entries.len());
        if end == ResolvedEnd::Worktree {
            for entry in entries {
                if options.is_cancelled() {
                    break;
                }
                let (mode, lines, is_binary) =
                    self.worktree_summary(&entry.path, &options.limits)?;
                changes.push(whole_side_change(entry.path, mode, lines, is_binary, added));
            }
        } else {
            // One batched read of the side: a shared index listing and one
            // `cat-file --batch` child instead of a read per file.
            let pairs: Vec<VersionPair> = entries
                .iter()
                .map(|entry| VersionPair {
                    old: VersionRef::Empty {
                        path: entry.path.clone(),
                    },
                    new: side_version(end, &entry.path),
                })
                .collect();
            for (entry, view) in entries
                .into_iter()
                .zip(self.file_views(&pairs, &options.limits))
            {
                if options.is_cancelled() {
                    break;
                }
                let view = view?;
                let (lines, is_binary) = match &view.new.state {
                    ContentState::Text { bytes } => (count_lines(bytes), false),
                    ContentState::Binary { .. } => (0, true),
                    _ => (0, false),
                };
                changes.push(whole_side_change(
                    entry.path,
                    view.new.mode,
                    lines,
                    is_binary,
                    added,
                ));
            }
        }
        let (total_additions, total_deletions) = totals(&changes);
        Ok(ChangeList {
            comparison: comparison.clone(),
            changes,
            total_additions,
            total_deletions,
            has_conflicts: false,
            truncated: false,
        })
    }

    fn changes_from_raw(
        &self,
        comparison: &Comparison,
        raw: Vec<crate::git::diffstat::RawEntry>,
        stats: Vec<NumStatEntry>,
    ) -> ChangeList {
        let stats = index_by_path(stats);
        let mut changes = Vec::with_capacity(raw.len());
        for entry in raw {
            let stat = stats.get(&entry.path);
            let status = match_entry_status(entry.status);
            let old_path = match status {
                ChangeStatus::Added => None,
                _ => Some(entry.old_path.clone().unwrap_or_else(|| entry.path.clone())),
            };
            let new_path = match status {
                ChangeStatus::Deleted => None,
                _ => Some(entry.path.clone()),
            };
            let (additions, deletions, is_binary) = counts(stat);
            changes.push(FileChange {
                old_path,
                new_path,
                status,
                row: ChangeRow::Single,
                additions,
                deletions,
                is_binary,
                stage_check: None,
                old_mode: entry.old_mode,
                new_mode: entry.new_mode,
            });
        }
        let (total_additions, total_deletions) = totals(&changes);
        ChangeList {
            comparison: comparison.clone(),
            changes,
            total_additions,
            total_deletions,
            has_conflicts: false,
            truncated: false,
        }
    }

    /// Mode, line count and binary flag of one working-tree file.
    ///
    /// The change list only needs those three facts, so the file is not read
    /// into memory: the binary probe stops at the first NUL and text is
    /// counted in fixed-size chunks. The result matches what a full read of
    /// the same file produces, including the empty counts of a missing or
    /// too-large file.
    fn worktree_summary(
        &self,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<(FileMode, u32, bool), ChangesError> {
        let root = self.worktree();
        let full = root.join(path.to_path_buf());
        let Some(parent) = full.parent() else {
            return Err(ContentError::OutsideRoot.into());
        };
        let canonical_parent = match fs::canonicalize(parent) {
            Ok(parent) if parent.starts_with(root) => parent,
            Ok(_) => return Err(ContentError::OutsideRoot.into()),
            // A directory that cannot be resolved contains nothing to count.
            Err(_) => return Ok((FileMode::Regular, 0, false)),
        };
        let Some(name) = full.file_name() else {
            return Ok((FileMode::Regular, 0, false));
        };
        let full = canonical_parent.join(name);
        let metadata = match fs::symlink_metadata(&full) {
            Ok(metadata) => metadata,
            Err(_) => return Ok((FileMode::Regular, 0, false)),
        };
        if metadata.file_type().is_symlink() {
            return Ok((FileMode::Symlink, 0, false));
        }
        if metadata.is_dir() {
            // Untracked directories reach the change list only as submodules;
            // a plain directory has no lines of its own.
            let mode = if full.join(".git").exists() {
                FileMode::Submodule
            } else {
                FileMode::Regular
            };
            return Ok((mode, 0, false));
        }
        if !metadata.is_file() {
            return Ok((FileMode::Regular, 0, false));
        }
        let mode = worktree_mode(&metadata);
        let size = metadata.len();
        if size > limits.max_text_bytes {
            return Ok((mode, 0, false));
        }
        let (lines, is_binary) = stream_file_summary(&full, size, limits).unwrap_or((0, false));
        Ok((mode, lines, is_binary))
    }
}

/// Runs one half of a scoped pair of reads without hiding a panic.
fn join_scoped<T>(handle: std::thread::ScopedJoinHandle<'_, T>) -> T {
    match handle.join() {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

fn side_version(end: ResolvedEnd, path: &RepoPath) -> VersionRef {
    match end {
        ResolvedEnd::Commit(commit) => VersionRef::Commit {
            commit,
            path: path.clone(),
        },
        ResolvedEnd::Index => VersionRef::Index {
            stage: IndexStage::Merged,
            path: path.clone(),
        },
        ResolvedEnd::Worktree => VersionRef::Worktree { path: path.clone() },
        ResolvedEnd::Empty => VersionRef::Empty { path: path.clone() },
    }
}

/// One row of a whole-side comparison, which shows every path as added or
/// deleted.
fn whole_side_change(
    path: RepoPath,
    mode: FileMode,
    lines: u32,
    is_binary: bool,
    added: bool,
) -> FileChange {
    if added {
        FileChange {
            old_path: None,
            new_path: Some(path),
            status: ChangeStatus::Added,
            row: ChangeRow::Single,
            additions: lines,
            deletions: 0,
            is_binary,
            stage_check: None,
            old_mode: None,
            new_mode: Some(mode),
        }
    } else {
        FileChange {
            old_path: Some(path),
            new_path: None,
            status: ChangeStatus::Deleted,
            row: ChangeRow::Single,
            additions: 0,
            deletions: lines,
            is_binary,
            stage_check: None,
            old_mode: Some(mode),
            new_mode: None,
        }
    }
}

/// Mode of a working-tree file, using the same executable-bit rule as a full
/// read of the same file.
fn worktree_mode(metadata: &fs::Metadata) -> FileMode {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 != 0 {
            return FileMode::Executable;
        }
    }
    let _ = metadata;
    FileMode::Regular
}

/// Counts lines and probes for binary content by streaming `path`.
///
/// `None` means the file could not be read; the caller then keeps the empty
/// counts a failed full read produced.
fn stream_file_summary(path: &Path, size: u64, limits: &ReadLimits) -> Option<(u32, bool)> {
    let mut file = fs::File::open(path).ok()?;
    let probe_len = limits.binary_probe.min(size as usize);
    let mut head = vec![0u8; probe_len];
    let mut filled = 0;
    while filled < probe_len {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    head.truncate(filled);
    if head.contains(&0) {
        return Some((0, true));
    }

    let mut newlines = head.iter().filter(|byte| **byte == b'\n').count();
    let mut last = head.last().copied();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                let chunk = &buffer[..read];
                newlines += chunk.iter().filter(|byte| **byte == b'\n').count();
                last = chunk.last().copied();
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    let lines = match last {
        None => 0,
        Some(b'\n') => newlines as u32,
        Some(_) => (newlines as u32).saturating_add(1),
    };
    Some((lines, false))
}

fn index_by_path(entries: Vec<NumStatEntry>) -> HashMap<RepoPath, NumStatEntry> {
    entries
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect()
}

fn staged_change(entry: &StatusEntry, stat: Option<&NumStatEntry>) -> FileChange {
    let status = status_from_char(entry.index_status);
    let (old_path, new_path) = paths_for(entry, status, ChangeRow::Staged);
    let (additions, deletions, is_binary) = counts(stat);
    FileChange {
        old_path,
        new_path,
        status,
        row: ChangeRow::Staged,
        additions,
        deletions,
        is_binary,
        stage_check: Some(true),
        old_mode: entry.head_mode,
        new_mode: entry.index_mode,
    }
}

fn unstaged_change(entry: &StatusEntry, stat: Option<&NumStatEntry>) -> FileChange {
    let status = status_from_char(entry.worktree_status);
    let (additions, deletions, is_binary) = counts(stat);
    FileChange {
        old_path: Some(entry.path.clone()),
        new_path: Some(entry.path.clone()),
        status,
        row: ChangeRow::Unstaged,
        additions,
        deletions,
        is_binary,
        stage_check: Some(false),
        old_mode: entry.index_mode,
        new_mode: entry.worktree_mode,
    }
}

fn unmerged_change(entry: &StatusEntry) -> FileChange {
    FileChange {
        old_path: Some(entry.path.clone()),
        new_path: Some(entry.path.clone()),
        status: ChangeStatus::Conflicted,
        row: ChangeRow::Single,
        additions: 0,
        deletions: 0,
        is_binary: false,
        stage_check: None,
        old_mode: entry
            .stages
            .and_then(|stages| stages.base.map(|(mode, _)| mode)),
        new_mode: entry.worktree_mode,
    }
}

fn paths_for(
    entry: &StatusEntry,
    status: ChangeStatus,
    _row: ChangeRow,
) -> (Option<RepoPath>, Option<RepoPath>) {
    let old_path = match status {
        ChangeStatus::Added => None,
        _ => Some(
            entry
                .orig_path
                .clone()
                .unwrap_or_else(|| entry.path.clone()),
        ),
    };
    let new_path = match status {
        ChangeStatus::Deleted => None,
        _ => Some(entry.path.clone()),
    };
    (old_path, new_path)
}

fn status_from_char(value: u8) -> ChangeStatus {
    match value {
        b'A' => ChangeStatus::Added,
        b'D' => ChangeStatus::Deleted,
        b'R' => ChangeStatus::Renamed,
        b'C' => ChangeStatus::Copied,
        b'T' => ChangeStatus::TypeChanged,
        b'?' => ChangeStatus::Untracked,
        _ => ChangeStatus::Modified,
    }
}

fn match_entry_status(value: u8) -> ChangeStatus {
    status_from_char(value)
}

fn counts(stat: Option<&NumStatEntry>) -> (u32, u32, bool) {
    match stat {
        None => (0, 0, false),
        Some(entry) if entry.is_binary() => (0, 0, true),
        Some(entry) => (
            entry.additions.unwrap_or(0),
            entry.deletions.unwrap_or(0),
            false,
        ),
    }
}

fn totals(changes: &[FileChange]) -> (u32, u32) {
    changes.iter().fold((0, 0), |(added, deleted), change| {
        (
            added.saturating_add(change.additions),
            deleted.saturating_add(change.deletions),
        )
    })
}

/// Number of lines Git would count for a newly added file.
fn count_lines(bytes: &[u8]) -> u32 {
    if bytes.is_empty() {
        return 0;
    }
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count() as u32;
    if bytes.ends_with(b"\n") {
        newlines
    } else {
        newlines.saturating_add(1)
    }
}
