//! The change list of a comparison.

use std::collections::HashMap;

use crate::browse::content::{ContentError, ContentState, FileMode};
use crate::browse::version::{ResolvedEnd, VersionRef};
use crate::error::ReadOptions;
use crate::git::GitError;
use crate::git::diffstat::{self, DiffRange, NumStatEntry};
use crate::git::repo::Repository;
use crate::git::status::{self, StatusEntry, StatusKind};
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
        let staged_stats = if want_staged && tracked().any(|entry| entry.index_status != b'.') {
            index_by_path(diffstat::numstat(
                &runner,
                DiffRange::Worktree { staged: true },
            )?)
        } else {
            HashMap::new()
        };
        let unstaged_stats =
            if want_unstaged && tracked().any(|entry| entry.worktree_status != b'.') {
                index_by_path(diffstat::numstat(
                    &runner,
                    DiffRange::Worktree { staged: false },
                )?)
            } else {
                HashMap::new()
            };

        let mut changes = Vec::new();
        let mut has_conflicts = false;
        for entry in &entries {
            if options.is_cancelled() {
                break;
            }
            match entry.kind {
                StatusKind::Untracked => {
                    if want_untracked {
                        changes.push(self.untracked_change(entry, options)?);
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
        entry: &StatusEntry,
        options: &ReadOptions,
    ) -> Result<FileChange, ChangesError> {
        let side = self.read_side(
            &VersionRef::Worktree {
                path: entry.path.clone(),
            },
            &options.limits,
        )?;
        let (additions, is_binary) = match &side.state {
            ContentState::Text { bytes } => (count_lines(bytes), false),
            ContentState::Binary { .. } => (0, true),
            _ => (0, false),
        };
        Ok(FileChange {
            old_path: None,
            new_path: Some(entry.path.clone()),
            status: ChangeStatus::Untracked,
            row: ChangeRow::Single,
            additions,
            deletions: 0,
            is_binary,
            stage_check: Some(false),
            old_mode: None,
            new_mode: Some(side.mode),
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
        let (raw, stats) = match (comparison.old, comparison.new) {
            (Commit(old), Commit(new)) => {
                let range = DiffRange::Commits {
                    old: Some(old),
                    new,
                };
                (
                    diffstat::raw(&runner, range)?,
                    diffstat::numstat(&runner, range)?,
                )
            }
            (Empty, Commit(new)) => {
                let range = DiffRange::Commits { old: None, new };
                (
                    diffstat::raw(&runner, range)?,
                    diffstat::numstat(&runner, range)?,
                )
            }
            (Commit(commit), Empty) => {
                let range = DiffRange::Commits {
                    old: None,
                    new: commit,
                };
                (
                    diffstat::reverse_raw(diffstat::raw(&runner, range)?),
                    diffstat::reverse_numstat(diffstat::numstat(&runner, range)?),
                )
            }
            (Commit(commit), Index) => {
                let range = DiffRange::CommitToIndex { commit };
                (
                    diffstat::raw(&runner, range)?,
                    diffstat::numstat(&runner, range)?,
                )
            }
            (Index, Commit(commit)) => {
                let range = DiffRange::CommitToIndex { commit };
                (
                    diffstat::reverse_raw(diffstat::raw(&runner, range)?),
                    diffstat::reverse_numstat(diffstat::numstat(&runner, range)?),
                )
            }
            (Commit(commit), Worktree) => {
                let range = DiffRange::CommitToWorktree { commit };
                (
                    diffstat::raw(&runner, range)?,
                    diffstat::numstat(&runner, range)?,
                )
            }
            (Worktree, Commit(commit)) => {
                let range = DiffRange::CommitToWorktree { commit };
                (
                    diffstat::reverse_raw(diffstat::raw(&runner, range)?),
                    diffstat::reverse_numstat(diffstat::numstat(&runner, range)?),
                )
            }
            (Index, Worktree) => {
                let range = DiffRange::Worktree { staged: false };
                (
                    diffstat::raw(&runner, range)?,
                    diffstat::numstat(&runner, range)?,
                )
            }
            (Worktree, Index) => {
                let range = DiffRange::Worktree { staged: false };
                (
                    diffstat::reverse_raw(diffstat::raw(&runner, range)?),
                    diffstat::reverse_numstat(diffstat::numstat(&runner, range)?),
                )
            }
            (Index, Index) | (Worktree, Worktree) | (Empty, Empty) => (Vec::new(), Vec::new()),
            (Empty, Index) => return self.whole_side_changes(comparison, Index, true, options),
            (Index, Empty) => return self.whole_side_changes(comparison, Index, false, options),
            (Empty, Worktree) => {
                return self.whole_side_changes(comparison, Worktree, true, options);
            }
            (Worktree, Empty) => {
                return self.whole_side_changes(comparison, Worktree, false, options);
            }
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
        let entries = status::read_status(&self.runner())?;
        for entry in entries {
            if entry.kind != StatusKind::Untracked || options.is_cancelled() {
                continue;
            }
            let side = self.read_side(
                &VersionRef::Worktree {
                    path: entry.path.clone(),
                },
                &options.limits,
            )?;
            let (lines, is_binary) = match &side.state {
                ContentState::Text { bytes } => (count_lines(bytes), false),
                ContentState::Binary { .. } => (0, true),
                _ => (0, false),
            };
            list.changes.push(if added {
                FileChange {
                    old_path: None,
                    new_path: Some(entry.path),
                    status: ChangeStatus::Untracked,
                    row: ChangeRow::Single,
                    additions: lines,
                    deletions: 0,
                    is_binary,
                    stage_check: None,
                    old_mode: None,
                    new_mode: Some(side.mode),
                }
            } else {
                FileChange {
                    old_path: Some(entry.path),
                    new_path: None,
                    status: ChangeStatus::Deleted,
                    row: ChangeRow::Single,
                    additions: 0,
                    deletions: lines,
                    is_binary,
                    stage_check: None,
                    old_mode: Some(side.mode),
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
        for entry in entries {
            if options.is_cancelled() {
                break;
            }
            let version = match end {
                ResolvedEnd::Index => VersionRef::Index {
                    stage: crate::browse::version::IndexStage::Merged,
                    path: entry.path.clone(),
                },
                ResolvedEnd::Worktree => VersionRef::Worktree {
                    path: entry.path.clone(),
                },
                _ => VersionRef::Empty {
                    path: entry.path.clone(),
                },
            };
            let side = self.read_side(&version, &options.limits)?;
            let (lines, is_binary) = match &side.state {
                ContentState::Text { bytes } => (count_lines(bytes), false),
                ContentState::Binary { .. } => (0, true),
                _ => (0, false),
            };
            changes.push(if added {
                FileChange {
                    old_path: None,
                    new_path: Some(entry.path.clone()),
                    status: ChangeStatus::Added,
                    row: ChangeRow::Single,
                    additions: lines,
                    deletions: 0,
                    is_binary,
                    stage_check: None,
                    old_mode: None,
                    new_mode: Some(side.mode),
                }
            } else {
                FileChange {
                    old_path: Some(entry.path.clone()),
                    new_path: None,
                    status: ChangeStatus::Deleted,
                    row: ChangeRow::Single,
                    additions: 0,
                    deletions: lines,
                    is_binary,
                    stage_check: None,
                    old_mode: Some(side.mode),
                    new_mode: None,
                }
            });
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
