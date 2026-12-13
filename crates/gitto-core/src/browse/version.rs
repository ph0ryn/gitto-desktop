use std::fs;

use crate::git::GitError;
use crate::git::repo::{Oid, Repository};
use crate::git::tree;
use crate::path::RepoPath;

use super::changes::{ChangeRow, ChangeStatus, FileChange};
use super::compare::{Comparison, ComparisonKind, ResolveError};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Endpoint {
    Head,
    Branch(String),
    Tag(String),
    Commit(Oid),
    Index,
    Worktree,
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResolvedEnd {
    Commit(Oid),
    Index,
    Worktree,
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IndexStage {
    Merged,
    Base,
    Ours,
    Theirs,
}

impl IndexStage {
    pub fn number(self) -> u8 {
        match self {
            IndexStage::Merged => 0,
            IndexStage::Base => 1,
            IndexStage::Ours => 2,
            IndexStage::Theirs => 3,
        }
    }

    pub fn from_number(number: u8) -> Option<Self> {
        match number {
            0 => Some(IndexStage::Merged),
            1 => Some(IndexStage::Base),
            2 => Some(IndexStage::Ours),
            3 => Some(IndexStage::Theirs),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VersionRef {
    Commit { commit: Oid, path: RepoPath },
    Index { stage: IndexStage, path: RepoPath },
    Worktree { path: RepoPath },
    Empty { path: RepoPath },
}

impl VersionRef {
    pub fn path(&self) -> &RepoPath {
        match self {
            VersionRef::Commit { path, .. }
            | VersionRef::Index { path, .. }
            | VersionRef::Worktree { path }
            | VersionRef::Empty { path } => path,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionPair {
    pub old: VersionRef,
    pub new: VersionRef,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConflictVersions {
    pub base: Option<VersionRef>,
    pub ours: Option<VersionRef>,
    pub theirs: Option<VersionRef>,
    pub worktree: Option<VersionRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersions {
    pub pair: VersionPair,
    pub conflicts: Option<ConflictVersions>,
    pub old_path: Option<RepoPath>,
    pub new_path: Option<RepoPath>,
}

#[derive(Debug, thiserror::Error)]
pub enum VersionError {
    #[error("path is outside the work tree root")]
    OutsideRoot,
    #[error("version is not present: {0:?}")]
    Absent(VersionRef),
    #[error(transparent)]
    Resolve(#[from] ResolveError),
    #[error(transparent)]
    Git(#[from] GitError),
}

impl Repository {
    pub fn change_versions(
        &self,
        comparison: &Comparison,
        change: &FileChange,
    ) -> Result<FileVersions, VersionError> {
        let old_path = change
            .old_path
            .clone()
            .or_else(|| change.new_path.clone())
            .ok_or(VersionError::OutsideRoot)?;
        let new_path = change
            .new_path
            .clone()
            .or_else(|| change.old_path.clone())
            .ok_or(VersionError::OutsideRoot)?;

        if change.status == ChangeStatus::Conflicted {
            return self.conflict_versions(comparison, &old_path, &new_path);
        }

        let (old_end, new_end) = row_ends(comparison, change);
        let pair = VersionPair {
            old: version_for(old_end, &old_path),
            new: version_for(new_end, &new_path),
        };
        Ok(FileVersions {
            pair,
            conflicts: None,
            old_path: change.old_path.clone(),
            new_path: change.new_path.clone(),
        })
    }

    pub fn path_versions(
        &self,
        comparison: &Comparison,
        path: &RepoPath,
    ) -> Result<FileVersions, VersionError> {
        self.path_versions_with_conflicts(comparison, path, true)
    }

    pub fn path_versions_with_conflicts(
        &self,
        comparison: &Comparison,
        path: &RepoPath,
        has_conflicts: bool,
    ) -> Result<FileVersions, VersionError> {
        let touches_working_state =
            matches!(comparison.old, ResolvedEnd::Index | ResolvedEnd::Worktree)
                || matches!(comparison.new, ResolvedEnd::Index | ResolvedEnd::Worktree);
        if has_conflicts
            && touches_working_state
            && let Some(conflicts) = self.index_conflicts(path)?
        {
            let pair = default_conflict_pair(path, &conflicts);
            return Ok(FileVersions {
                pair,
                conflicts: Some(conflicts),
                old_path: Some(path.clone()),
                new_path: Some(path.clone()),
            });
        }
        let pair = VersionPair {
            old: version_for(comparison.old, path),
            new: version_for(comparison.new, path),
        };
        Ok(FileVersions {
            pair,
            conflicts: None,
            old_path: Some(path.clone()),
            new_path: Some(path.clone()),
        })
    }

    fn conflict_versions(
        &self,
        comparison: &Comparison,
        old_path: &RepoPath,
        new_path: &RepoPath,
    ) -> Result<FileVersions, VersionError> {
        let conflicts = match self.index_conflicts(old_path)? {
            Some(conflicts) => Some(conflicts),
            None if old_path == new_path => None,
            None => self.index_conflicts(new_path).ok().flatten(),
        };
        let pair = match &conflicts {
            Some(conflicts) => default_conflict_pair(new_path, conflicts),
            None => VersionPair {
                old: version_for(comparison.old, old_path),
                new: version_for(comparison.new, new_path),
            },
        };
        Ok(FileVersions {
            pair,
            conflicts,
            old_path: Some(old_path.clone()),
            new_path: Some(new_path.clone()),
        })
    }

    fn index_conflicts(&self, path: &RepoPath) -> Result<Option<ConflictVersions>, GitError> {
        let runner = self.runner();
        let entries = tree::ls_index_entries_path(&runner, path)?;
        let mut base = None;
        let mut ours = None;
        let mut theirs = None;
        for entry in entries {
            let Some(stage) = IndexStage::from_number(entry.stage) else {
                continue;
            };
            let version = VersionRef::Index {
                stage,
                path: path.clone(),
            };
            match stage {
                IndexStage::Base => base = Some(version),
                IndexStage::Ours => ours = Some(version),
                IndexStage::Theirs => theirs = Some(version),
                IndexStage::Merged => {}
            }
        }
        if base.is_none() && ours.is_none() && theirs.is_none() {
            return Ok(None);
        }
        let worktree = worktree_exists(self, path);
        Ok(Some(ConflictVersions {
            base,
            ours,
            theirs,
            worktree,
        }))
    }
}

fn worktree_exists(repository: &Repository, path: &RepoPath) -> Option<VersionRef> {
    let metadata = fs::symlink_metadata(repository.worktree().join(path.to_path_buf()));
    metadata
        .ok()
        .map(|_| VersionRef::Worktree { path: path.clone() })
}

fn default_conflict_pair(path: &RepoPath, conflicts: &ConflictVersions) -> VersionPair {
    let old = conflicts
        .ours
        .clone()
        .or_else(|| conflicts.base.clone())
        .unwrap_or_else(|| VersionRef::Empty { path: path.clone() });
    let new = conflicts
        .worktree
        .clone()
        .unwrap_or_else(|| VersionRef::Empty { path: path.clone() });
    VersionPair { old, new }
}

fn version_for(end: ResolvedEnd, path: &RepoPath) -> VersionRef {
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

fn row_ends(comparison: &Comparison, change: &FileChange) -> (ResolvedEnd, ResolvedEnd) {
    if comparison.kind == ComparisonKind::WorkingTree {
        match change.row {
            ChangeRow::Staged => (comparison.old, ResolvedEnd::Index),
            ChangeRow::Unstaged => (ResolvedEnd::Index, ResolvedEnd::Worktree),
            ChangeRow::Single if change.status == ChangeStatus::Untracked => {
                (ResolvedEnd::Empty, ResolvedEnd::Worktree)
            }
            ChangeRow::Single => (comparison.old, comparison.new),
        }
    } else {
        (comparison.old, comparison.new)
    }
}
