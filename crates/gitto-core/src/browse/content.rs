//! File contents for one side of a comparison.
//!
//! A content value distinguishes a missing version, an empty file, a binary
//! file, a size-limited file and a read failure. None of those are collapsed
//! into an empty byte string (`docs/architecture.md:47`).

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::error::ReadFailure;
use crate::git::GitError;
use crate::git::blob;
use crate::git::repo::{Oid, Repository};
use crate::git::tree;
use crate::path::RepoPath;

use super::version::{IndexStage, VersionPair, VersionRef};

/// Default maximum number of bytes kept for text display (4 MiB).
pub const DEFAULT_MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
/// Default maximum number of raw bytes returned for images (16 MiB).
pub const DEFAULT_MAX_RAW_BYTES: u64 = 16 * 1024 * 1024;
/// Bytes inspected for a NUL when deciding whether a file is binary.
pub const DEFAULT_BINARY_PROBE: usize = 8000;

/// Kind of file as recorded by Git.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileMode {
    /// `100644`
    Regular,
    /// `100755`
    Executable,
    /// `120000`
    Symlink,
    /// `160000`
    Submodule,
}

impl FileMode {
    pub fn from_octal(text: &str) -> Option<Self> {
        match text {
            "100644" => Some(FileMode::Regular),
            "100755" => Some(FileMode::Executable),
            "120000" => Some(FileMode::Symlink),
            "160000" => Some(FileMode::Submodule),
            _ => None,
        }
    }

    pub fn to_octal(self) -> &'static str {
        match self {
            FileMode::Regular => "100644",
            FileMode::Executable => "100755",
            FileMode::Symlink => "120000",
            FileMode::Submodule => "160000",
        }
    }
}

/// Size limits applied while reading contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadLimits {
    /// Largest text file kept in memory in full.
    pub max_text_bytes: u64,
    /// Largest raw blob returned for image display.
    pub max_raw_bytes: u64,
    /// Bytes inspected for NUL when deciding binary or text.
    pub binary_probe: usize,
}

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            max_text_bytes: DEFAULT_MAX_TEXT_BYTES,
            max_raw_bytes: DEFAULT_MAX_RAW_BYTES,
            binary_probe: DEFAULT_BINARY_PROBE,
        }
    }
}

/// Application-visible read configuration.
///
/// The defaults are the published constants above; the GUI may raise or lower
/// them without changing the API.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub limits: ReadLimits,
}

impl Config {
    pub fn new(limits: ReadLimits) -> Self {
        Self { limits }
    }
}

/// The content of one version of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentState {
    /// Text bytes; an empty file is `Text` with zero bytes.
    Text { bytes: Vec<u8> },
    /// Binary content. `full` is present when it fits within `max_raw_bytes`.
    Binary {
        size: u64,
        head: Vec<u8>,
        full: Option<Vec<u8>>,
    },
    /// A symbolic link: its target string, never the target's contents.
    Symlink { target: Vec<u8> },
    /// A submodule entry: the recorded commit, never its contents.
    Submodule { commit: Oid },
    /// Omitted because of a size limit.
    TooLarge { size: u64, text: bool },
    /// The version does not contain this path.
    Absent,
    /// The version exists but could not be read.
    Unreadable { failure: ReadFailure },
}

impl ContentState {}

/// One side of a file comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideContent {
    pub version: VersionRef,
    pub mode: FileMode,
    pub state: ContentState,
}

/// Both sides of a file comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileView {
    pub old: SideContent,
    pub new: SideContent,
}

/// Whole-file read failures, as opposed to per-version [`ReadFailure`] values.
#[derive(Debug, thiserror::Error)]
pub enum ContentError {
    #[error("path is outside the work tree root")]
    OutsideRoot,
    #[error(transparent)]
    Git(#[from] GitError),
}

impl Repository {
    /// Reads one version of a file.
    pub fn read_side(
        &self,
        version: &VersionRef,
        limits: &ReadLimits,
    ) -> Result<SideContent, ContentError> {
        let (mode, state) = match version {
            VersionRef::Empty { .. } => (FileMode::Regular, ContentState::Absent),
            VersionRef::Worktree { path } => self.read_worktree(path, limits)?,
            VersionRef::Index { stage, path } => self.read_index(path, *stage, limits)?,
            VersionRef::Commit { commit, path } => self.read_commit(*commit, path, limits)?,
        };
        Ok(SideContent {
            version: version.clone(),
            mode,
            state,
        })
    }

    /// Reads both sides of a comparison.
    pub fn file_view(
        &self,
        pair: &VersionPair,
        limits: &ReadLimits,
    ) -> Result<FileView, ContentError> {
        Ok(FileView {
            old: self.read_side(&pair.old, limits)?,
            new: self.read_side(&pair.new, limits)?,
        })
    }

    /// Reads many comparisons, sharing one tree listing per commit, one
    /// index listing and one `cat-file --batch` child across all of them.
    ///
    /// The results are exactly what repeated [`Self::file_view`] calls would
    /// produce; one pair's failure does not discard the others. This is the
    /// whole-comparison read behind opening a commit, where per-file Git
    /// invocations would otherwise dominate (`docs/spec.md:57`).
    pub fn file_views(
        &self,
        pairs: &[VersionPair],
        limits: &ReadLimits,
    ) -> Vec<Result<FileView, ContentError>> {
        let mut batch = BatchSides {
            commits: HashMap::new(),
            index: None,
            blobs: blob::BlobBatch::new(self.runner()),
        };
        pairs
            .iter()
            .map(|pair| {
                Ok(FileView {
                    old: batch.side(self, &pair.old, limits)?,
                    new: batch.side(self, &pair.new, limits)?,
                })
            })
            .collect()
    }

    fn read_commit(
        &self,
        commit: Oid,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<(FileMode, ContentState), ContentError> {
        let runner = self.runner();
        let Some(entry) = tree::ls_tree_path(&runner, commit, path)? else {
            return Ok((FileMode::Regular, ContentState::Absent));
        };
        self.read_git_entry(&runner, entry.mode, entry.oid, limits)
    }

    fn read_index(
        &self,
        path: &RepoPath,
        stage: IndexStage,
        limits: &ReadLimits,
    ) -> Result<(FileMode, ContentState), ContentError> {
        let runner = self.runner();
        let Some(entry) = tree::ls_index_path(&runner, path, stage.number())? else {
            return Ok((FileMode::Regular, ContentState::Absent));
        };
        self.read_git_entry(&runner, entry.mode, entry.oid, limits)
    }

    fn read_git_entry(
        &self,
        runner: &crate::git::GitRunner,
        mode: FileMode,
        oid: Oid,
        limits: &ReadLimits,
    ) -> Result<(FileMode, ContentState), ContentError> {
        if mode == FileMode::Submodule {
            return Ok((mode, ContentState::Submodule { commit: oid }));
        }
        if mode == FileMode::Symlink {
            let target = blob::read_blob(runner, oid)?;
            let state = ContentState::Symlink { target };
            super::read_state::remember_blob_digest(oid, limits, &state);
            return Ok((mode, state));
        }
        let Some((_, size)) = blob::object_check(runner, oid)? else {
            return Ok((
                mode,
                ContentState::Unreadable {
                    failure: ReadFailure::ObjectMissing,
                },
            ));
        };
        let state = read_blob_state(runner, oid, size, limits)?;
        super::read_state::remember_blob_digest(oid, limits, &state);
        Ok((mode, state))
    }

    fn read_worktree(
        &self,
        path: &RepoPath,
        limits: &ReadLimits,
    ) -> Result<(FileMode, ContentState), ContentError> {
        let root = self.worktree();
        let full = root.join(path.to_path_buf());
        let Some(parent) = full.parent() else {
            return Err(ContentError::OutsideRoot);
        };
        let canonical_parent = match fs::canonicalize(parent) {
            Ok(parent) => parent,
            Err(error) => {
                if error.kind() == std::io::ErrorKind::NotFound {
                    return Ok((FileMode::Regular, ContentState::Absent));
                }
                return Ok((FileMode::Regular, worktree_failure(&error)));
            }
        };
        if !canonical_parent.starts_with(root) {
            return Err(ContentError::OutsideRoot);
        }
        let Some(name) = full.file_name() else {
            return Ok((FileMode::Regular, ContentState::Absent));
        };
        let full = canonical_parent.join(name);
        let metadata = match fs::symlink_metadata(&full) {
            Ok(metadata) => metadata,
            Err(error) => {
                if error.kind() == std::io::ErrorKind::NotFound {
                    // The working tree simply does not contain this path; the
                    // version is absent rather than a read failure.
                    return Ok((FileMode::Regular, ContentState::Absent));
                }
                return Ok((FileMode::Regular, worktree_failure(&error)));
            }
        };
        if metadata.file_type().is_symlink() {
            return match fs::read_link(&full) {
                Ok(target) => Ok((
                    FileMode::Symlink,
                    ContentState::Symlink {
                        target: path_bytes(&target),
                    },
                )),
                Err(error) => Ok((FileMode::Symlink, worktree_failure(&error))),
            };
        }
        if metadata.is_dir() {
            if let Some(commit) = submodule_head(&full) {
                return Ok((FileMode::Submodule, ContentState::Submodule { commit }));
            }
            return Ok((
                FileMode::Regular,
                ContentState::Unreadable {
                    failure: ReadFailure::NotRegular,
                },
            ));
        }
        if !metadata.is_file() {
            return Ok((
                FileMode::Regular,
                ContentState::Unreadable {
                    failure: ReadFailure::NotRegular,
                },
            ));
        }
        let mode = worktree_mode(&metadata);
        let state = read_file_state(&full, limits)?;
        Ok((mode, state))
    }
}

/// Listings and blob child shared by one [`Repository::file_views`] call.
struct BatchSides {
    commits: HashMap<Oid, HashMap<RepoPath, (FileMode, Oid)>>,
    index: Option<HashMap<(RepoPath, u8), (FileMode, Oid)>>,
    blobs: blob::BlobBatch,
}

impl BatchSides {
    fn side(
        &mut self,
        repository: &Repository,
        version: &VersionRef,
        limits: &ReadLimits,
    ) -> Result<SideContent, ContentError> {
        let (mode, state) = match version {
            VersionRef::Empty { .. } => (FileMode::Regular, ContentState::Absent),
            VersionRef::Worktree { path } => repository.read_worktree(path, limits)?,
            VersionRef::Commit { commit, path } => {
                match self.commit_entry(repository, *commit, path)? {
                    None => (FileMode::Regular, ContentState::Absent),
                    Some((mode, oid)) => self.git_entry(mode, oid, limits)?,
                }
            }
            VersionRef::Index { stage, path } => {
                match self.index_entry(repository, *stage, path)? {
                    None => (FileMode::Regular, ContentState::Absent),
                    Some((mode, oid)) => self.git_entry(mode, oid, limits)?,
                }
            }
        };
        Ok(SideContent {
            version: version.clone(),
            mode,
            state,
        })
    }

    fn commit_entry(
        &mut self,
        repository: &Repository,
        commit: Oid,
        path: &RepoPath,
    ) -> Result<Option<(FileMode, Oid)>, ContentError> {
        let entries = match self.commits.entry(commit) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let listed = tree::ls_tree(&repository.runner(), commit)?;
                entry.insert(
                    listed
                        .into_iter()
                        .map(|entry| (entry.path, (entry.mode, entry.oid)))
                        .collect(),
                )
            }
        };
        Ok(entries.get(path).copied())
    }

    fn index_entry(
        &mut self,
        repository: &Repository,
        stage: IndexStage,
        path: &RepoPath,
    ) -> Result<Option<(FileMode, Oid)>, ContentError> {
        if self.index.is_none() {
            let listed = tree::ls_index(&repository.runner())?;
            self.index = Some(
                listed
                    .into_iter()
                    .map(|entry| ((entry.path, entry.stage), (entry.mode, entry.oid)))
                    .collect(),
            );
        }
        Ok(self
            .index
            .as_ref()
            .and_then(|entries| entries.get(&(path.clone(), stage.number())).copied()))
    }

    /// The `read_git_entry` counterpart reading through the batch child;
    /// classification follows `read_blob_state` band by band.
    fn git_entry(
        &mut self,
        mode: FileMode,
        oid: Oid,
        limits: &ReadLimits,
    ) -> Result<(FileMode, ContentState), ContentError> {
        if mode == FileMode::Submodule {
            return Ok((mode, ContentState::Submodule { commit: oid }));
        }
        if mode == FileMode::Symlink {
            let Some(size) = self.blobs.begin(oid)? else {
                return Err(missing_object(oid).into());
            };
            let target = self.blobs.take(size as usize)?;
            self.blobs.end()?;
            let state = ContentState::Symlink { target };
            super::read_state::remember_blob_digest(oid, limits, &state);
            return Ok((mode, state));
        }
        let Some(size) = self.blobs.begin(oid)? else {
            return Ok((
                mode,
                ContentState::Unreadable {
                    failure: ReadFailure::ObjectMissing,
                },
            ));
        };
        let state = if size <= limits.max_text_bytes {
            let bytes = self.blobs.take(size as usize)?;
            self.blobs.end()?;
            classify_bytes(bytes, size, limits)
        } else if size <= limits.max_raw_bytes {
            let bytes = self.blobs.take(size as usize)?;
            self.blobs.end()?;
            let probe_len = bytes.len().min(limits.binary_probe);
            if bytes[..probe_len].contains(&0) {
                let head = bytes.iter().take(limits.binary_probe).copied().collect();
                ContentState::Binary {
                    size,
                    head,
                    full: Some(bytes),
                }
            } else {
                ContentState::TooLarge { size, text: true }
            }
        } else {
            let probe = limits.binary_probe.min(size as usize);
            let head = self.blobs.take(probe)?;
            let binary = head.contains(&0);
            self.blobs.end()?;
            if binary {
                ContentState::Binary {
                    size,
                    head,
                    full: None,
                }
            } else {
                ContentState::TooLarge { size, text: true }
            }
        };
        super::read_state::remember_blob_digest(oid, limits, &state);
        Ok((mode, state))
    }
}

fn missing_object(oid: Oid) -> GitError {
    GitError::Failed {
        status: 128,
        stderr: format!("git cat-file: {}: bad file", oid.to_hex()),
    }
}

fn read_blob_state(
    runner: &crate::git::GitRunner,
    oid: Oid,
    size: u64,
    limits: &ReadLimits,
) -> Result<ContentState, ContentError> {
    if size > limits.max_text_bytes {
        let head = blob::read_blob_limited(runner, oid, limits.binary_probe)?;
        if !head.contains(&0) {
            return Ok(ContentState::TooLarge { size, text: true });
        }
        if size <= limits.max_raw_bytes {
            let full = blob::read_blob(runner, oid)?;
            let head = full.iter().take(limits.binary_probe).copied().collect();
            return Ok(ContentState::Binary {
                size,
                head,
                full: Some(full),
            });
        }
        return Ok(ContentState::Binary {
            size,
            head,
            full: None,
        });
    }
    let bytes = blob::read_blob(runner, oid)?;
    Ok(classify_bytes(bytes, size, limits))
}

fn classify_bytes(bytes: Vec<u8>, size: u64, limits: &ReadLimits) -> ContentState {
    let probe_len = bytes.len().min(limits.binary_probe);
    if bytes[..probe_len].contains(&0) {
        let head = bytes[..probe_len].to_vec();
        let full = if size <= limits.max_raw_bytes {
            Some(bytes)
        } else {
            None
        };
        return ContentState::Binary { size, head, full };
    }
    ContentState::Text { bytes }
}

fn read_file_state(path: &Path, limits: &ReadLimits) -> Result<ContentState, ContentError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return Ok(worktree_failure(&error)),
    };
    let size = metadata.len();
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) => return Ok(worktree_failure(&error)),
    };

    if size <= limits.max_text_bytes {
        let mut bytes = Vec::with_capacity(size as usize);
        if let Err(error) = file.read_to_end(&mut bytes) {
            return Ok(worktree_failure(&error));
        }
        return Ok(classify_bytes(bytes, size, limits));
    }

    let probe_len = limits.binary_probe.min(size as usize);
    let mut head = vec![0u8; probe_len];
    if let Err(error) = file.read_exact(&mut head)
        && error.kind() != std::io::ErrorKind::UnexpectedEof
    {
        return Ok(worktree_failure(&error));
    }
    if !head.contains(&0) {
        return Ok(ContentState::TooLarge { size, text: true });
    }
    if size > limits.max_raw_bytes {
        return Ok(ContentState::Binary {
            size,
            head,
            full: None,
        });
    }
    if let Err(error) = file.seek(SeekFrom::Start(0)) {
        return Ok(worktree_failure(&error));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    if let Err(error) = file.read_to_end(&mut bytes) {
        return Ok(worktree_failure(&error));
    }
    let head = bytes.iter().take(limits.binary_probe).copied().collect();
    Ok(ContentState::Binary {
        size,
        head,
        full: Some(bytes),
    })
}

fn worktree_failure(error: &std::io::Error) -> ContentState {
    ContentState::Unreadable {
        failure: match error.kind() {
            std::io::ErrorKind::NotFound => ReadFailure::NotFound,
            std::io::ErrorKind::PermissionDenied => ReadFailure::PermissionDenied,
            _ => ReadFailure::Io(error.to_string()),
        },
    }
}

fn worktree_mode(metadata: &fs::Metadata) -> FileMode {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 != 0 {
            return FileMode::Executable;
        }
    }
    let _ = metadata;
    FileMode::Regular
}

fn submodule_head(directory: &Path) -> Option<Oid> {
    let runner = crate::git::GitRunner::new(directory);
    let output = runner
        .run(&["rev-parse", "--verify", "--quiet", "HEAD"])
        .ok()?;
    if !output.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Oid::from_hex(text.trim()).ok()
}

fn path_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().as_bytes().to_vec()
    }
}
