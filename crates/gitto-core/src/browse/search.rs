use crate::error::ReadOptions;
use crate::git::GitError;
use crate::git::grep::{self, GrepRequest, GrepScope, PatternKind};
use crate::git::repo::{Oid, Repository};
use crate::path::RepoPath;

use super::tree::FileEntry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchScope {
    Worktree,
    Revision(Oid),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchPattern {
    Literal(String),
    Regex(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchRequest {
    pub scope: SearchScope,
    pub pattern: SearchPattern,
    pub case_sensitive: bool,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub path: RepoPath,
    pub line: u32,
    pub text: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResults {
    pub hits: Vec<SearchHit>,
    pub truncated: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error(transparent)]
    Git(#[from] GitError),
}

impl Repository {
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

pub fn filter_file_names<'a>(
    files: &'a [FileEntry],
    query: &str,
    case_sensitive: bool,
) -> Vec<&'a FileEntry> {
    files
        .iter()
        .filter(|file| name_matches(&file.path, query, case_sensitive))
        .collect()
}

fn name_matches(path: &RepoPath, needle: &str, case_sensitive: bool) -> bool {
    let Ok(text) = std::str::from_utf8(path.as_bytes()) else {
        let display = path.display();
        return if case_sensitive {
            display.contains(needle)
        } else {
            display.to_lowercase().contains(&needle.to_lowercase())
        };
    };
    if case_sensitive {
        return text.contains(needle);
    }
    if text.is_ascii() && needle.is_ascii() {
        return ascii_contains_ignore_case(text.as_bytes(), needle.as_bytes());
    }
    text.to_lowercase().contains(&needle.to_lowercase())
}

fn ascii_contains_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}
