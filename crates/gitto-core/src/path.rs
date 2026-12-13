//! Repository-relative paths.
//!
//! Git reports paths as raw bytes (`-z` output), and the work tree may contain
//! names that are not valid UTF-8. A [`RepoPath`] keeps those bytes and only
//! permits values that stay inside the work tree root.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

/// Reason a byte string is not a valid repository-relative path.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("path is empty")]
    Empty,
    #[error("path is absolute")]
    Absolute,
    #[error("path contains a NUL byte")]
    Nul,
    #[error("path contains an empty, '.' or '..' component")]
    InvalidComponent,
}

/// A normalized, root-relative path using `/` separators.
///
/// The bytes are exactly the bytes Git reported, so non-UTF-8 and unusual file
/// names survive a round trip.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoPath(Vec<u8>);

impl RepoPath {
    /// Validates raw bytes coming from Git (`-z` output) or from the tree.
    pub fn parse(raw: &[u8]) -> Result<Self, PathError> {
        if raw.is_empty() {
            return Err(PathError::Empty);
        }
        if raw[0] == b'/' {
            return Err(PathError::Absolute);
        }
        if raw.contains(&0) {
            return Err(PathError::Nul);
        }
        for component in raw.split(|byte| *byte == b'/') {
            if component.is_empty() || component == b"." || component == b".." {
                return Err(PathError::InvalidComponent);
            }
        }
        Ok(Self(raw.to_vec()))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Lossy text for display only. Never use this to build file system paths.
    pub fn display(&self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }

    pub fn to_path_buf(&self) -> PathBuf {
        #[cfg(unix)]
        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            PathBuf::from(OsStr::from_bytes(&self.0))
        }
        #[cfg(not(unix))]
        {
            PathBuf::from(String::from_utf8_lossy(&self.0).into_owned())
        }
    }

    /// Owned OS string carrying the same bytes, for use as a Git argument.
    pub fn to_os_string(&self) -> OsString {
        #[cfg(unix)]
        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            OsStr::from_bytes(&self.0).to_os_string()
        }
        #[cfg(not(unix))]
        {
            OsString::from(String::from_utf8_lossy(&self.0).into_owned())
        }
    }

    /// Parent directory path, or `None` for a path at the root.
    ///
    /// The prefix before the last `/` satisfies the same invariants as the
    /// full path, so it is returned without re-validating.
    pub fn parent(&self) -> Option<RepoPath> {
        let slash = self.0.iter().rposition(|byte| *byte == b'/')?;
        Some(RepoPath(self.0[..slash].to_vec()))
    }

    /// Last path component.
    pub fn name(&self) -> &[u8] {
        match self.0.iter().rposition(|byte| *byte == b'/') {
            Some(slash) => &self.0[slash + 1..],
            None => &self.0,
        }
    }

    /// Name for display.
    pub fn name_display(&self) -> String {
        String::from_utf8_lossy(self.name()).into_owned()
    }

    /// Depth of the path: `a` is 1, `a/b` is 2.
    pub fn depth(&self) -> usize {
        self.0.iter().filter(|byte| **byte == b'/').count() + 1
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_outside_the_root() {
        assert_eq!(RepoPath::parse(b""), Err(PathError::Empty));
        assert_eq!(RepoPath::parse(b"/etc/passwd"), Err(PathError::Absolute));
        assert_eq!(
            RepoPath::parse(b"a/../../b"),
            Err(PathError::InvalidComponent)
        );
        assert_eq!(RepoPath::parse(b"a//b"), Err(PathError::InvalidComponent));
        assert_eq!(RepoPath::parse(b"a\0b"), Err(PathError::Nul));
    }

    #[test]
    fn keeps_non_utf8_bytes() {
        let path = RepoPath::parse(b"dir/\xff.txt").unwrap();
        assert_eq!(path.name(), b"\xff.txt");
        assert_eq!(path.parent(), Some(RepoPath::parse(b"dir").unwrap()));
        assert_eq!(path.depth(), 2);
    }
}
