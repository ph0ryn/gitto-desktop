//! Repository discovery and identity.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use super::{GitError, GitRunner};

/// Object hash format of a repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

impl ObjectFormat {
    /// Number of characters in the hexadecimal form.
    pub fn hex_len(self) -> usize {
        match self {
            ObjectFormat::Sha1 => 40,
            ObjectFormat::Sha256 => 64,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "sha1" => Some(ObjectFormat::Sha1),
            "sha256" => Some(ObjectFormat::Sha256),
            _ => None,
        }
    }
}

/// An object name (commit, tree, blob) in either hash format.
///
/// Stored inline so resolved versions stay `Copy` and cheap to compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Oid {
    bytes: [u8; 32],
    len: u8,
}

/// Failure to parse an object name.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OidError {
    #[error("object name has an unsupported length: {0}")]
    Length(usize),
    #[error("object name is not hexadecimal")]
    NotHex,
}

impl Oid {
    pub fn from_hex(hex: &str) -> Result<Self, OidError> {
        let len = match hex.len() {
            40 => 20,
            64 => 32,
            other => return Err(OidError::Length(other)),
        };
        let mut bytes = [0u8; 32];
        let raw = hex.as_bytes();
        for index in 0..len {
            let high = hex_value(raw[index * 2]).ok_or(OidError::NotHex)?;
            let low = hex_value(raw[index * 2 + 1]).ok_or(OidError::NotHex)?;
            bytes[index] = (high << 4) | low;
        }
        Ok(Self {
            bytes,
            len: len as u8,
        })
    }

    /// Parses raw hexadecimal bytes, as produced by Git's `-z` output.
    pub(crate) fn from_hex_bytes(hex: &[u8]) -> Result<Self, OidError> {
        let text = std::str::from_utf8(hex).map_err(|_| OidError::NotHex)?;
        Self::from_hex(text)
    }

    pub fn to_hex(&self) -> String {
        let mut text = String::with_capacity(self.len as usize * 2);
        for byte in self.as_bytes() {
            text.push(hex_digit(byte >> 4));
            text.push(hex_digit(byte & 0x0f));
        }
        text
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

impl fmt::Display for Oid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hex_digit(value: u8) -> char {
    match value {
        0..=9 => (b'0' + value) as char,
        _ => (b'a' + value - 10) as char,
    }
}

/// Canonical identity of a repository: the shared Git directory.
///
/// Linked worktrees of the same repository share this id while having
/// different worktrees and Git directories (`docs/architecture.md:27`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepositoryId(PathBuf);

impl RepositoryId {
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

/// Why a path could not be opened as a repository.
#[derive(Debug, thiserror::Error)]
pub enum DiscoverError {
    #[error("invalid path: {path} ({reason})")]
    InvalidPath {
        path: PathBuf,
        reason: InvalidPathReason,
    },
    #[error("not a git repository: {start}")]
    NotARepository { start: PathBuf },
    #[error("bare repository is not supported: {git_dir}")]
    BareRepository { git_dir: PathBuf },
    #[error("unsupported object format: {format}")]
    UnsupportedObjectFormat { format: String },
    #[error("git executable could not be started: {0}")]
    GitUnavailable(String),
    #[error("git failed with status {status}: {stderr}")]
    GitFailed { status: i32, stderr: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidPathReason {
    NotFound,
    NotADirectory,
    PermissionDenied,
}

impl fmt::Display for InvalidPathReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InvalidPathReason::NotFound => f.write_str("not found"),
            InvalidPathReason::NotADirectory => f.write_str("not a directory"),
            InvalidPathReason::PermissionDenied => f.write_str("permission denied"),
        }
    }
}

/// A repository rooted at one working directory.
///
/// The repository is the boundary for all reads: paths handed to it are
/// relative to [`Repository::worktree`] and never leave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    worktree: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    object_format: ObjectFormat,
    id: RepositoryId,
}

impl Repository {
    /// Resolves the closest repository containing `start`.
    ///
    /// Subdirectories open the repository they belong to (`docs/spec.md:5`).
    /// Bare repositories and `.git` directories are rejected because browsing
    /// is defined in terms of a working directory (`docs/spec.md:47`).
    pub fn discover(start: impl AsRef<Path>) -> Result<Self, DiscoverError> {
        let requested = start.as_ref();
        let metadata =
            fs::symlink_metadata(requested).map_err(|error| DiscoverError::InvalidPath {
                path: requested.to_path_buf(),
                reason: match error.kind() {
                    std::io::ErrorKind::NotFound => InvalidPathReason::NotFound,
                    std::io::ErrorKind::PermissionDenied => InvalidPathReason::PermissionDenied,
                    _ => InvalidPathReason::NotFound,
                },
            })?;
        if !metadata.is_dir() {
            return Err(DiscoverError::InvalidPath {
                path: requested.to_path_buf(),
                reason: InvalidPathReason::NotADirectory,
            });
        }
        let canonical =
            fs::canonicalize(requested).map_err(|error| DiscoverError::InvalidPath {
                path: requested.to_path_buf(),
                reason: match error.kind() {
                    std::io::ErrorKind::NotFound => InvalidPathReason::NotFound,
                    std::io::ErrorKind::PermissionDenied => InvalidPathReason::PermissionDenied,
                    _ => InvalidPathReason::NotFound,
                },
            })?;

        let runner = GitRunner::new(&canonical);
        let output = runner
            .run(&[
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
                "--is-inside-work-tree",
                "--is-bare-repository",
                "--show-object-format",
            ])
            .map_err(|error| match error {
                GitError::Unavailable(message) => DiscoverError::GitUnavailable(message),
                other => DiscoverError::GitUnavailable(other.to_string()),
            })?;
        if !output.success() {
            if output.stderr.contains("not a git repository") {
                return Err(DiscoverError::NotARepository { start: canonical });
            }
            return Err(DiscoverError::GitFailed {
                status: output.status,
                stderr: output.stderr.trim().to_owned(),
            });
        }

        let mut lines = output
            .stdout
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty());
        let mut next = |what: &str| -> Result<String, DiscoverError> {
            lines
                .next()
                .map(|line| String::from_utf8_lossy(line).trim().to_owned())
                .ok_or_else(|| DiscoverError::GitFailed {
                    status: output.status,
                    stderr: format!("git rev-parse did not report {what}"),
                })
        };

        let git_dir = PathBuf::from(next("the git directory")?);
        let common_dir = PathBuf::from(next("the common directory")?);
        let inside_work_tree = next("whether the path is in a work tree")? == "true";
        let is_bare = next("whether the repository is bare")? == "true";
        let object_format_text = next("the object format")?;

        if is_bare {
            return Err(DiscoverError::BareRepository { git_dir });
        }
        if !inside_work_tree {
            return Err(DiscoverError::NotARepository { start: canonical });
        }

        let object_format = ObjectFormat::parse(&object_format_text).ok_or_else(|| {
            DiscoverError::UnsupportedObjectFormat {
                format: object_format_text.clone(),
            }
        })?;

        let toplevel = runner
            .run(&["rev-parse", "--path-format=absolute", "--show-toplevel"])
            .map_err(|error| DiscoverError::GitUnavailable(error.to_string()))?;
        if !toplevel.success() {
            return Err(DiscoverError::GitFailed {
                status: toplevel.status,
                stderr: toplevel.stderr.trim().to_owned(),
            });
        }
        let worktree = PathBuf::from(String::from_utf8_lossy(&toplevel.stdout).trim().to_owned());
        let worktree = fs::canonicalize(&worktree).unwrap_or(worktree);

        let common_dir = fs::canonicalize(&common_dir).unwrap_or(common_dir);
        let id = RepositoryId(common_dir.clone());

        Ok(Self {
            worktree,
            git_dir,
            common_dir,
            object_format,
            id,
        })
    }

    /// Normalized absolute working directory.
    pub fn worktree(&self) -> &Path {
        &self.worktree
    }

    /// Git directory of this worktree (`<common>/worktrees/<name>` when linked).
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// Shared Git directory of the repository.
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    pub fn id(&self) -> &RepositoryId {
        &self.id
    }

    pub fn object_format(&self) -> ObjectFormat {
        self.object_format
    }

    /// Runner bound to this repository's working directory.
    pub(crate) fn runner(&self) -> GitRunner {
        GitRunner::new(&self.worktree)
    }
}
