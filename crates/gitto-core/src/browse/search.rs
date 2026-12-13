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
        options: &ReadOptions,
    ) -> Result<SearchResults, SearchError> {
        let (pattern, kind) = match &request.pattern {
            SearchPattern::Literal(text) => (text.as_str(), PatternKind::Literal),
            SearchPattern::Regex(text) => (text.as_str(), PatternKind::ExtendedRegex),
        };
        let scope = match request.scope {
            SearchScope::Worktree => GrepScope::Worktree,
            SearchScope::Revision(commit) => GrepScope::Revision(commit),
        };
        // One more hit than the limit is enough to report truncation, so the
        // search stops reading Git's output at that point.
        let mut hits = grep::grep(
            &self.runner(),
            &GrepRequest {
                scope,
                pattern,
                kind,
                case_sensitive: request.case_sensitive,
            },
            request.limit.saturating_add(1),
            options.cancel.as_ref(),
        )?;
        let truncated = hits.len() > request.limit;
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
            .filter(|file| name_matches(&file.path, query, true))
            .collect()
    } else {
        let folded = query.to_lowercase();
        files
            .iter()
            .filter(|file| name_matches(&file.path, &folded, false))
            .collect()
    }
}

/// Whether the display form of `path` contains `needle`.
///
/// With `case_sensitive` false, `needle` is already lowercased. Valid UTF-8
/// paths are matched as borrowed text; when both sides are ASCII the
/// comparison skips the `to_lowercase` allocation without changing how
/// non-ASCII text folds.
fn name_matches(path: &RepoPath, needle: &str, case_sensitive: bool) -> bool {
    let Ok(text) = std::str::from_utf8(path.as_bytes()) else {
        // Not valid UTF-8: match the same lossy text the display form shows.
        let display = path.display();
        return if case_sensitive {
            display.contains(needle)
        } else {
            display.to_lowercase().contains(needle)
        };
    };
    if case_sensitive {
        return text.contains(needle);
    }
    if text.is_ascii() && needle.is_ascii() {
        return ascii_contains_ignore_case(text.as_bytes(), needle.as_bytes());
    }
    text.to_lowercase().contains(needle)
}

/// ASCII-only case-insensitive substring test; `needle` is already lowercase.
fn ascii_contains_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}
