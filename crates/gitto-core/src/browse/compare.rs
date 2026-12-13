//! Comparison resolution for the five working-state views and Compare.

use crate::git::GitError;
use crate::git::blob;
use crate::git::repo::{Oid, Repository};
use crate::git::rev;

use super::read_state::ComparisonKey;
use super::version::{Endpoint, ResolvedEnd};

/// What kind of view produced a [`Comparison`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ComparisonKind {
    /// HEAD to disk (`docs/spec.md:41`).
    WorkingTree,
    /// HEAD to index (`docs/spec.md:42`).
    Staged,
    /// Index to disk (`docs/spec.md:43`).
    Unstaged,
    /// Empty to disk; only untracked paths are listed (`docs/spec.md:44`).
    Untracked,
    /// First parent to the selected commit (`docs/spec.md:45`).
    Commit { commit: Oid },
    /// Two endpoints chosen in Compare (`docs/spec.md:49`).
    Compare {
        from: Endpoint,
        to: Endpoint,
        mode: CompareMode,
    },
}

/// How the two endpoints of Compare are related.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompareMode {
    /// Compare the two endpoints directly.
    Direct,
    /// Compare from the common ancestor to the second endpoint.
    FromMergeBase,
}

/// A Compare request before resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareSpec {
    pub from: Endpoint,
    pub to: Endpoint,
    pub mode: CompareMode,
}

/// A view request as stored by a tab when it is restored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewRequest {
    WorkingTree,
    Staged,
    Unstaged,
    Untracked,
    Commit(Oid),
    Revision(Endpoint),
    Compare(CompareSpec),
}

/// The two ends of a view, resolved once per update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub kind: ComparisonKind,
    pub old: ResolvedEnd,
    pub new: ResolvedEnd,
    /// Set only for [`CompareMode::FromMergeBase`].
    pub merge_base: Option<Oid>,
}

/// Why a comparison could not be resolved.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("ref not found: {name}")]
    RefNotFound { name: String },
    #[error("object is not available locally: {oid}")]
    MissingObject { oid: Oid },
    #[error("object is not a commit: {oid}")]
    NotACommit { oid: Oid },
    /// The parent is recorded but cannot be read locally: shallow, corrupt or
    /// a forbidden lazy fetch (`docs/spec.md:47`).
    #[error("parent {parent} of {commit} is not available")]
    ParentUnavailable { commit: Oid, parent: Oid },
    #[error("merge base is ambiguous: {candidates:?}")]
    AmbiguousMergeBase { candidates: Vec<Oid> },
    #[error("no common ancestor")]
    NoMergeBase,
    #[error("the common ancestor mode needs two commits")]
    MergeBaseRequiresCommits,
    #[error("git failed with status {status}: {stderr}")]
    Git { status: i32, stderr: String },
}

impl From<GitError> for ResolveError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::Failed { status, stderr } => ResolveError::Git { status, stderr },
            other => ResolveError::Git {
                status: -1,
                stderr: other.to_string(),
            },
        }
    }
}

impl Repository {
    /// Resolves a view request.
    pub fn open_view(&self, request: &ViewRequest) -> Result<Comparison, ResolveError> {
        match request {
            ViewRequest::WorkingTree => self.open_working_tree(),
            ViewRequest::Staged => self.open_staged(),
            ViewRequest::Unstaged => self.open_unstaged(),
            ViewRequest::Untracked => self.open_untracked(),
            ViewRequest::Commit(commit) => self.open_commit(*commit),
            ViewRequest::Revision(endpoint) => {
                // Resolve once so a moving branch cannot introduce changes.
                let tip = self.resolve_endpoint(endpoint)?;
                Ok(Comparison {
                    kind: ComparisonKind::Compare {
                        from: endpoint.clone(),
                        to: endpoint.clone(),
                        mode: CompareMode::Direct,
                    },
                    old: tip,
                    new: tip,
                    merge_base: None,
                })
            }
            ViewRequest::Compare(spec) => self.open_compare(spec),
        }
    }

    /// HEAD to disk; HEAD is empty before the first commit.
    pub fn open_working_tree(&self) -> Result<Comparison, ResolveError> {
        Ok(Comparison {
            kind: ComparisonKind::WorkingTree,
            old: self.resolve_endpoint(&Endpoint::Head)?,
            new: ResolvedEnd::Worktree,
            merge_base: None,
        })
    }

    pub fn open_staged(&self) -> Result<Comparison, ResolveError> {
        Ok(Comparison {
            kind: ComparisonKind::Staged,
            old: self.resolve_endpoint(&Endpoint::Head)?,
            new: ResolvedEnd::Index,
            merge_base: None,
        })
    }

    pub fn open_unstaged(&self) -> Result<Comparison, ResolveError> {
        Ok(Comparison {
            kind: ComparisonKind::Unstaged,
            old: ResolvedEnd::Index,
            new: ResolvedEnd::Worktree,
            merge_base: None,
        })
    }

    pub fn open_untracked(&self) -> Result<Comparison, ResolveError> {
        Ok(Comparison {
            kind: ComparisonKind::Untracked,
            old: ResolvedEnd::Empty,
            new: ResolvedEnd::Worktree,
            merge_base: None,
        })
    }

    /// First parent to the selected commit; a root commit compares from empty.
    pub fn open_commit(&self, commit: Oid) -> Result<Comparison, ResolveError> {
        let runner = self.runner();
        // One `cat-file commit` proves the object is a readable commit and
        // yields its parents at the same time. Only a failure needs the object
        // lookup that tells a missing object from a non-commit.
        let parents = match rev::commit_parents(&runner, commit) {
            Ok(parents) => parents,
            Err(error) => {
                self.ensure_commit(commit)?;
                return Err(error.into());
            }
        };
        let old = match parents.first() {
            None => ResolvedEnd::Empty,
            Some(parent) => {
                if blob::object_check(&runner, *parent)?.is_none() {
                    return Err(ResolveError::ParentUnavailable {
                        commit,
                        parent: *parent,
                    });
                }
                ResolvedEnd::Commit(*parent)
            }
        };
        Ok(Comparison {
            kind: ComparisonKind::Commit { commit },
            old,
            new: ResolvedEnd::Commit(commit),
            merge_base: None,
        })
    }

    /// Direct comparison or common-ancestor comparison between two endpoints.
    pub fn open_compare(&self, spec: &CompareSpec) -> Result<Comparison, ResolveError> {
        let from = self.resolve_endpoint(&spec.from)?;
        // Comparing an endpoint with itself resolves it once, so a moving
        // branch cannot land on two different commits within one comparison.
        let to = if spec.to == spec.from {
            from
        } else {
            self.resolve_endpoint(&spec.to)?
        };
        let kind = ComparisonKind::Compare {
            from: spec.from.clone(),
            to: spec.to.clone(),
            mode: spec.mode,
        };
        match spec.mode {
            CompareMode::Direct => Ok(Comparison {
                kind,
                old: from,
                new: to,
                merge_base: None,
            }),
            CompareMode::FromMergeBase => {
                let (ResolvedEnd::Commit(left), ResolvedEnd::Commit(right)) = (from, to) else {
                    return Err(ResolveError::MergeBaseRequiresCommits);
                };
                let runner = self.runner();
                let bases = rev::merge_bases(&runner, left, right)?;
                match bases.as_slice() {
                    [] => Err(ResolveError::NoMergeBase),
                    [base] => Ok(Comparison {
                        kind,
                        old: ResolvedEnd::Commit(*base),
                        new: ResolvedEnd::Commit(right),
                        merge_base: Some(*base),
                    }),
                    candidates => Err(ResolveError::AmbiguousMergeBase {
                        candidates: candidates.to_vec(),
                    }),
                }
            }
        }
    }

    /// Resolves one endpoint to a fixed value.
    pub fn resolve_endpoint(&self, endpoint: &Endpoint) -> Result<ResolvedEnd, ResolveError> {
        let runner = self.runner();
        match endpoint {
            Endpoint::Head => Ok(match rev::resolve_head(&runner)? {
                Some(commit) => ResolvedEnd::Commit(commit),
                None => ResolvedEnd::Empty,
            }),
            Endpoint::Branch(name) => resolve_ref(&runner, &format!("refs/heads/{name}"), name),
            Endpoint::Tag(name) => resolve_ref(&runner, &format!("refs/tags/{name}"), name),
            Endpoint::Commit(oid) => {
                self.ensure_commit(*oid)?;
                Ok(ResolvedEnd::Commit(*oid))
            }
            Endpoint::Index => Ok(ResolvedEnd::Index),
            Endpoint::Worktree => Ok(ResolvedEnd::Worktree),
            Endpoint::Empty => Ok(ResolvedEnd::Empty),
        }
    }

    fn ensure_commit(&self, oid: Oid) -> Result<(), ResolveError> {
        let runner = self.runner();
        match blob::object_check(&runner, oid)? {
            None => Err(ResolveError::MissingObject { oid }),
            Some((kind, _)) if kind != "commit" => Err(ResolveError::NotACommit { oid }),
            Some(_) => Ok(()),
        }
    }
}

fn resolve_ref(
    runner: &crate::git::GitRunner,
    reference: &str,
    display_name: &str,
) -> Result<ResolvedEnd, ResolveError> {
    match rev::resolve_ref(runner, reference)? {
        Some(commit) => Ok(ResolvedEnd::Commit(commit)),
        None => Err(ResolveError::RefNotFound {
            name: display_name.to_owned(),
        }),
    }
}

impl Comparison {
    /// Key used for read-state records. Resolved commit ids make the key
    /// stable even when a branch moves.
    pub fn key(&self) -> ComparisonKey {
        match &self.kind {
            ComparisonKind::WorkingTree => ComparisonKey::WorkingTree,
            ComparisonKind::Staged => ComparisonKey::Staged,
            ComparisonKind::Unstaged => ComparisonKey::Unstaged,
            ComparisonKind::Untracked => ComparisonKey::Untracked,
            ComparisonKind::Commit { commit } => ComparisonKey::Commit { commit: *commit },
            ComparisonKind::Compare { .. } => ComparisonKey::Compare {
                from: self.old,
                to: self.new,
                merge_base: self.merge_base,
            },
        }
    }
}
