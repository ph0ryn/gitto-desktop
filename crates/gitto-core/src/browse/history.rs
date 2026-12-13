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
    /// Exact number of commits matching the endpoint and path, on every
    /// page, regardless of `limit` and `offset`.
    pub total: usize,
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
    /// None when HEAD is detached.
    pub fn current_branch(&self) -> Result<Option<String>, GitError> {
        let output = self.runner().run_ok(&["branch", "--show-current"])?;
        let name = std::str::from_utf8(&output)
            .map_err(|e| GitError::parse(e.to_string()))?
            .trim_end();
        Ok((!name.is_empty()).then(|| name.to_owned()))
    }

    /// Local branches and tags, with the checked-out branch marked.
    pub fn named_revisions(&self) -> Result<Vec<(Endpoint, bool)>, GitError> {
        let bytes = self.runner().run_ok(&[
            "for-each-ref",
            "--format=%(HEAD)%(refname)",
            "refs/heads/",
            "refs/tags/",
        ])?;
        let refs = std::str::from_utf8(&bytes).map_err(|e| GitError::parse(e.to_string()))?;
        refs.lines()
            .map(|line| {
                if let Some(name) = line.strip_prefix("*refs/heads/") {
                    Ok((Endpoint::Branch(name.into()), true))
                } else if let Some(name) = line.strip_prefix(" refs/heads/") {
                    Ok((Endpoint::Branch(name.into()), false))
                } else if let Some(name) = line.strip_prefix(" refs/tags/") {
                    Ok((Endpoint::Tag(name.into()), false))
                } else {
                    Err(GitError::parse(format!("Unexpected reference: {line}")))
                }
            })
            .collect()
    }

    /// Reads one page in Git's default `git log` order.
    pub fn history(
        &self,
        request: &HistoryRequest,
        options: &ReadOptions,
    ) -> Result<HistoryPage, HistoryError> {
        HistoryPager::default().page(self, request, options)
    }
}

/// One continuation per history worker. No commit messages or child processes
/// are retained between pages.
#[derive(Default)]
pub struct HistoryPager {
    next: Option<Continuation>,
}

struct Continuation {
    repo: crate::RepositoryId,
    tip: Oid,
    path: Option<RepoPath>,
    offset: usize,
    total: usize,
    linear_start: Option<Oid>,
}

impl HistoryPager {
    pub fn page(
        &mut self,
        repo: &Repository,
        request: &HistoryRequest,
        options: &ReadOptions,
    ) -> Result<HistoryPage, HistoryError> {
        let previous = self.next.take();
        if options.is_cancelled() {
            return Ok(HistoryPage {
                commits: Vec::new(),
                next_offset: None,
                total: 0,
            });
        }
        let end = match &request.from {
            Endpoint::Head => rev::resolve_head(&repo.runner())?.map(ResolvedEnd::Commit),
            Endpoint::Branch(name) => {
                rev::resolve_ref(&repo.runner(), &format!("refs/heads/{name}"))?
                    .map(ResolvedEnd::Commit)
            }
            Endpoint::Tag(name) => rev::resolve_ref(&repo.runner(), &format!("refs/tags/{name}"))?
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
                total: 0,
            });
        };
        if request.limit == 0 {
            let total = log::count(&repo.runner(), &commit.to_hex(), request.path.as_ref())?;
            return Ok(HistoryPage {
                commits: Vec::new(),
                next_offset: None,
                total,
            });
        }
        let previous = previous.filter(|page| {
            &page.repo == repo.id()
                && page.tip == commit
                && page.path == request.path
                && page.offset == request.offset
        });
        // A linear prefix leaves exactly one pending commit. After a merge
        // or path simplification Git must reconstruct its own traversal queue.
        let linear = previous.as_ref().and_then(|page| page.linear_start);
        let (start, skip) = linear.map_or((commit, request.offset), |id| (id, 0));
        let mut commits = log::log(
            &repo.runner(),
            &start.to_hex(),
            request.path.as_ref(),
            skip,
            request.limit.saturating_add(1),
        )?;
        let has_more = commits.len() > request.limit;
        let next = commits.get(request.limit).map(|entry| entry.id);
        commits.truncate(request.limit);
        // A first page that ended before the limit already contains every
        // commit, so counting them again would only repeat `git log`'s answer.
        let total = if let Some(page) = previous {
            page.total
        } else if request.offset == 0 && !has_more {
            commits.len()
        } else {
            log::count(&repo.runner(), &commit.to_hex(), request.path.as_ref())?
        };
        if let Some(next) = next {
            let linear_prefix = request.path.is_none()
                && skip == 0
                && commits.iter().all(|entry| entry.parents.len() == 1);
            self.next = Some(Continuation {
                repo: repo.id().clone(),
                tip: commit,
                path: request.path.clone(),
                offset: request.offset + request.limit,
                total,
                linear_start: linear_prefix.then_some(next),
            });
        }
        Ok(HistoryPage {
            commits,
            next_offset: has_more.then_some(request.offset + request.limit),
            total,
        })
    }
}
