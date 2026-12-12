//! Content search and file-name filtering.

use crate::error::ReadOptions;
use crate::git::GitError;
use crate::git::grep::{self, GrepRequest, GrepScope, PatternKind};
use crate::git::repo::{Oid, Repository};
use crate::path::RepoPath;

use super::tree::FileEntry;

/// Which version is searched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchScope {
    /// Tracked files plus untracked files that are not ignored.
    Worktree,
    /// One commit tree.
    Revision(Oid),
}

/// How the pattern is interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchPattern {
    /// Fixed string (`git grep -F`, the default).
    Literal(String),
    /// POSIX extended regular expression (`git grep -E`).
    Regex(String),
}

/// A search request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRequest {
    pub scope: SearchScope,
    pub pattern: SearchPattern,
    /// False makes the search case-insensitive. Matching is case-sensitive by
    /// default.
    pub case_sensitive: bool,
    pub limit: usize,
}

/// One matching line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub path: RepoPath,
    pub line: u32,
    /// Line text without its terminator.
    pub text: Vec<u8>,
}

/// Search results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub truncated: bool,
}

/// Failure running a search.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error(transparent)]
    Git(#[from] GitError),
}

impl Repository {
    /// Searches file contents.
    pub fn search(
        &self,
        request: &SearchRequest,
        _options: &ReadOptions,
    ) -> Result<SearchResults, SearchError> {
        let (pattern, kind) = match &request.pattern {
            SearchPattern::Literal(text) => (text.as_str(), PatternKind::Literal),
            SearchPattern::Regex(text) => (text.as_str(), PatternKind::ExtendedRegex),
        };
        let scope = match request.scope {
            SearchScope::Worktree => GrepScope::Worktree,
            SearchScope::Revision(commit) => GrepScope::Revision(commit),
        };
        let mut hits = grep::grep(
            &self.runner(),
            &GrepRequest {
                scope,
                pattern,
                kind,
                case_sensitive: request.case_sensitive,
            },
        )?;
        let truncated = if request.limit == 0 {
            !hits.is_empty()
        } else {
            hits.len() > request.limit
        };
        hits.truncate(request.limit);
        Ok(SearchResults {
            hits: hits
                .into_iter()
                .map(|hit| SearchHit {
                    path: hit.path,
                    line: hit.line,
                    text: hit.text,
                })
                .collect(),
            truncated,
        })
    }
}

/// Filters files of the browsed tree by name (`docs/spec.md:76`).
///
/// This is a pure in-memory filter; no Git command is run.
pub fn filter_file_names<'a>(
    files: &'a [FileEntry],
    query: &str,
    case_sensitive: bool,
) -> Vec<&'a FileEntry> {
    if case_sensitive {
        files
            .iter()
            .filter(|file| file.path.display().contains(query))
            .collect()
    } else {
        let query = query.to_lowercase();
        files
            .iter()
            .filter(|file| file.path.display().to_lowercase().contains(&query))
            .collect()
    }
}
