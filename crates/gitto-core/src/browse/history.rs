//! Commit history.

use crate::error::ReadOptions;
use crate::git::GitError;
use crate::git::log;
use crate::git::repo::{Oid, Repository};
use crate::git::rev;
use crate::path::RepoPath;

use super::version::{Endpoint, ResolvedEnd};

/// One commit as shown in the Commits pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitInfo {
    pub id: Oid,
    /// Parents as Git reports them for this commit.
    pub parents: Vec<Oid>,
    /// First parent, the side a commit comparison uses (`docs/spec.md:45`).
    pub first_parent: Option<Oid>,
    pub author_name: String,
    pub authored_at: i64,
    pub summary: String,
}

/// One page request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRequest {
    pub from: Endpoint,
    /// Restricts history to one path (`--follow` is not used).
    pub path: Option<RepoPath>,
    pub limit: usize,
    pub offset: usize,
}

impl Default for HistoryRequest {
    fn default() -> Self {
        Self {
            from: Endpoint::Head,
            path: None,
            limit: 100,
            offset: 0,
        }
    }
}

impl HistoryRequest {
    pub fn new(from: Endpoint) -> Self {
        Self {
            from,
            ..Self::default()
        }
    }
}

/// One page of history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPage {
    pub commits: Vec<CommitInfo>,
    /// Offset for the next page, `None` when this is the last page.
    pub next_offset: Option<usize>,
}

/// Failure reading history.
#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("history is not available for this endpoint")]
    UnsupportedEndpoint,
}

impl Repository {
    /// Reads one page in Git's default `git log` order.
    pub fn history(
        &self,
        request: &HistoryRequest,
        _options: &ReadOptions,
    ) -> Result<HistoryPage, HistoryError> {
        let end = match &request.from {
            Endpoint::Head => rev::resolve_head(&self.runner())?.map(ResolvedEnd::Commit),
            Endpoint::Branch(name) => {
                rev::resolve_ref(&self.runner(), &format!("refs/heads/{name}"))?
                    .map(ResolvedEnd::Commit)
            }
            Endpoint::Tag(name) => rev::resolve_ref(&self.runner(), &format!("refs/tags/{name}"))?
                .map(ResolvedEnd::Commit),
            Endpoint::Commit(commit) => Some(ResolvedEnd::Commit(*commit)),
            Endpoint::Empty => None,
            Endpoint::Index | Endpoint::Worktree => {
                return Err(HistoryError::UnsupportedEndpoint);
            }
        };
        let Some(ResolvedEnd::Commit(commit)) = end else {
            return Ok(HistoryPage {
                commits: Vec::new(),
                next_offset: None,
            });
        };
        if request.limit == 0 {
            return Ok(HistoryPage {
                commits: Vec::new(),
                next_offset: None,
            });
        }
        let mut commits = log::log(
            &self.runner(),
            &commit.to_hex(),
            request.path.as_ref(),
            request.offset,
            request.limit.saturating_add(1),
        )?;
        let has_more = commits.len() > request.limit;
        commits.truncate(request.limit);
        Ok(HistoryPage {
            commits,
            next_offset: has_more.then_some(request.offset + request.limit),
        })
    }
}
