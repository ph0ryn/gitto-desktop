//! File contents for one side of a comparison.
//!
//! A content value distinguishes a missing version, an empty file, a binary
//! file, a size-limited file and a read failure. None of those are collapsed
//! into an empty byte string (`docs/architecture.md:47`).

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use crate::error::ReadFailure;
use crate::git::GitError;
use crate::git::blob;
use crate::git::repo::{Oid, Repository};
use crate::git::tree;
use crate::path::RepoPath;

use super::read_state::{ReadStamp, ReadStateError};
use super::version::{IndexStage, VersionPair, VersionRef};

/// Default maximum number of bytes kept for text display (4 MiB).
pub const DEFAULT_MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
/// Default maximum number of raw bytes returned for images (16 MiB).
pub const DEFAULT_MAX_RAW_BYTES: u64 = 16 * 1024 * 1024;
/// Bytes inspected for a NUL when deciding whether a file is binary.
pub const DEFAULT_BINARY_PROBE: usize = 8000;

/// Commit trees a [`ReadSession`] keeps before it starts over.
const MAX_CACHED_COMMITS: usize = 8;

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
    /// Starts a reader that serves many reads from one `cat-file --batch`
    /// child and one commit tree cache.
    ///
    /// Use a session when one update reads several files or needs both the
    /// contents and the stamps of the same versions; a single read can go
    /// through [`Self::read_side`] or [`Self::file_view`] instead.
    pub fn read_session(&self) -> ReadSession {
        ReadSession {
            repo: self.clone(),
            blobs: blob::BlobBatch::new(self.runner()),
            commits: HashMap::new(),
            text: TextCache::default(),
            tree: Default::default(),
        }
    }

    /// Reads one version of a file.
    pub fn read_side(
        &self,
        version: &VersionRef,
        limits: &ReadLimits,
    ) -> Result<SideContent, ContentError> {
        self.read_session().read_side(version, limits)
    }

    /// Reads both sides of a comparison.
    ///
    /// Both sides share one `cat-file --batch` child, so a commit to commit
    /// pair starts one Git process instead of one per side.
    pub fn file_view(
        &self,
        pair: &VersionPair,
        limits: &ReadLimits,
    ) -> Result<FileView, ContentError> {
        self.read_session().file_view(pair, limits)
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
        self.read_session().file_views(pairs, limits)
    }

    /// Reads one path of the working tree, never following links or
    /// submodules.
    pub(crate) fn read_worktree(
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
            // Only a directory that records itself as a checkout has a
            // submodule commit to report; a plain directory never needs Git.
            if is_submodule(&full)
                && let Some(commit) = submodule_head(&full)
            {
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
        let state = read_file_state(&full, metadata.len(), limits)?;
        Ok((mode, state))
    }
}

// Shared across paths, index stages and commit versions in one session.
// Bound both the payload and the overhead of many tiny objects.
const TEXT_CACHE_BYTES: usize = 2 * 1024 * 1024;
const TEXT_CACHE_ENTRIES: usize = 1024;

#[derive(Default)]
struct TextCache {
    entries: HashMap<Oid, Vec<u8>>,
    bytes: usize,
}

impl TextCache {
    fn insert(&mut self, id: Oid, bytes: &[u8]) {
        if bytes.len() > TEXT_CACHE_BYTES || self.entries.contains_key(&id) {
            return;
        }
        if self.bytes + bytes.len() > TEXT_CACHE_BYTES || self.entries.len() >= TEXT_CACHE_ENTRIES {
            self.entries.clear();
            self.bytes = 0;
        }
        self.entries.insert(id, bytes.to_vec());
        self.bytes += bytes.len();
    }
}

/// A reusable reader over one repository.
///
/// The session keeps one `cat-file --batch` child and the trees of the commits
/// it has read. Commits are immutable, so their listings stay valid for the
/// life of the session; the index and the working tree are not, so a session
/// only shares their listings inside a single call (`docs/architecture.md:57`).
pub struct ReadSession {
    pub(super) tree: std::sync::Weak<super::tree::TreeSnapshot>,
    text: TextCache,
    repo: Repository,
    /// Resident `cat-file --batch` child, started on the first blob read.
    blobs: blob::BlobBatch,
    /// Files of the commits this session already listed.
    commits: HashMap<Oid, HashMap<RepoPath, (FileMode, Oid)>>,
}

impl ReadSession {
    /// Reads one version of a file.
    pub fn read_side(
        &mut self,
        version: &VersionRef,
        limits: &ReadLimits,
    ) -> Result<SideContent, ContentError> {
        // A single read looks its entries up by path: caching the whole index
        // across calls would serve stale entries after an index write, and a
        // full tree listing would be wasted on one path.
        self.sides().side(version, limits, Lookup::Path)
    }

    /// Reads both sides of one comparison.
    ///
    /// Both sides share the session's `cat-file --batch` child, so two blob
    /// reads cost one Git process instead of one per side.
    pub fn file_view(
        &mut self,
        pair: &VersionPair,
        limits: &ReadLimits,
    ) -> Result<FileView, ContentError> {
        let mut sides = self.sides();
        Ok(FileView {
            // One file is not worth listing a whole tree or index.
            old: sides.side(&pair.old, limits, Lookup::Path)?,
            new: sides.side(&pair.new, limits, Lookup::Path)?,
        })
    }

    /// Reads many comparisons with the listings and the child shared by all
    /// of them. One pair's failure does not discard the others.
    pub fn file_views(
        &mut self,
        pairs: &[VersionPair],
        limits: &ReadLimits,
    ) -> Vec<Result<FileView, ContentError>> {
        self.iter_file_views(pairs, limits).collect()
    }

    /// Stream one comparison at a time while sharing the same index listing.
    pub fn iter_file_views<'a>(
        &'a mut self,
        pairs: &'a [VersionPair],
        limits: &'a ReadLimits,
    ) -> impl Iterator<Item = Result<FileView, ContentError>> + 'a {
        let mut sides = self.sides();
        pairs.iter().map(move |pair| {
            Ok(FileView {
                old: sides.side(&pair.old, limits, Lookup::Listing)?,
                new: sides.side(&pair.new, limits, Lookup::Listing)?,
            })
        })
    }

    /// Stamps many comparisons from the same bytes content display would use,
    /// reusing the digest of every blob already read.
    pub fn read_stamps(
        &mut self,
        pairs: &[VersionPair],
        limits: &ReadLimits,
    ) -> Vec<Result<ReadStamp, ReadStateError>> {
        super::read_state::stamps(
            &self.repo,
            &mut self.commits,
            &mut self.blobs,
            pairs,
            limits,
        )
    }

    fn sides(&mut self) -> SideBatch<'_> {
        SideBatch {
            repo: &self.repo,
            commits: &mut self.commits,
            index: None,
            blobs: &mut self.blobs,
            text: &mut self.text,
        }
    }
}

/// How one call looks up tree and index entries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lookup {
    /// One path-limited `ls-tree` or `ls-files` per side, for single reads.
    Path,
    /// One full listing per commit and for the index, shared by the call.
    Listing,
}

/// The trees, the index listing and the blob child behind one read call.
struct SideBatch<'a> {
    text: &'a mut TextCache,
    repo: &'a Repository,
    commits: &'a mut HashMap<Oid, HashMap<RepoPath, (FileMode, Oid)>>,
    index: Option<HashMap<(RepoPath, u8), (FileMode, Oid)>>,
    blobs: &'a mut blob::BlobBatch,
}

impl SideBatch<'_> {
    fn side(
        &mut self,
        version: &VersionRef,
        limits: &ReadLimits,
        lookup: Lookup,
    ) -> Result<SideContent, ContentError> {
        let (mode, state) = match version {
            VersionRef::Empty { .. } => (FileMode::Regular, ContentState::Absent),
            VersionRef::Worktree { path } => self.repo.read_worktree(path, limits)?,
            VersionRef::Commit { commit, path } => {
                match self.commit_entry(*commit, path, lookup)? {
                    None => (FileMode::Regular, ContentState::Absent),
                    Some((mode, oid)) => self.entry_state(mode, oid, limits)?,
                }
            }
            VersionRef::Index { stage, path } => match self.index_entry(*stage, path, lookup)? {
                None => (FileMode::Regular, ContentState::Absent),
                Some((mode, oid)) => self.entry_state(mode, oid, limits)?,
            },
        };
        Ok(SideContent {
            version: version.clone(),
            mode,
            state,
        })
    }

    fn entry_state(
        &mut self,
        mode: FileMode,
        oid: Oid,
        limits: &ReadLimits,
    ) -> Result<(FileMode, ContentState), ContentError> {
        if !blob::BlobBatch::can_query_info()
            || !matches!(mode, FileMode::Regular | FileMode::Executable)
        {
            return git_entry_state(self.blobs, mode, oid, limits);
        }
        // Never supply a deleted object from memory. Reclassify under the
        // current binary probe and byte limits, even on a hit.
        if let Some(bytes) = self.text.entries.get(&oid)
            && bytes.len() as u64 <= limits.max_text_bytes
            && self.blobs.blob_size(oid)? == Some(bytes.len() as u64)
        {
            let state = classify_bytes(bytes.clone(), bytes.len() as u64, limits);
            super::read_state::remember_blob_digest(oid, limits, &state);
            return Ok((mode, state));
        }
        let result = git_entry_state(self.blobs, mode, oid, limits)?;
        if let ContentState::Text { bytes } = &result.1 {
            self.text.insert(oid, bytes);
        }
        Ok(result)
    }

    fn commit_entry(
        &mut self,
        commit: Oid,
        path: &RepoPath,
        lookup: Lookup,
    ) -> Result<Option<(FileMode, Oid)>, ContentError> {
        // A single read lists only its one path unless an earlier call in this
        // session already cached the commit.
        if lookup == Lookup::Path && !self.commits.contains_key(&commit) {
            return Ok(tree::ls_tree_path(&self.repo.runner(), commit, path)?
                .map(|entry| (entry.mode, entry.oid)));
        }
        commit_tree_entry(self.commits, self.repo, commit, path)
    }

    fn index_entry(
        &mut self,
        stage: IndexStage,
        path: &RepoPath,
        lookup: Lookup,
    ) -> Result<Option<(FileMode, Oid)>, ContentError> {
        match lookup {
            Lookup::Path => index_entry_path(self.repo, stage, path),
            Lookup::Listing => index_entry_from_listing(&mut self.index, self.repo, stage, path),
        }
    }
}

/// Reads the blob of one listing entry through `blobs`, classifying it by the
/// size bands of `limits`.
pub(crate) fn git_entry_state(
    blobs: &mut blob::BlobBatch,
    mode: FileMode,
    oid: Oid,
    limits: &ReadLimits,
) -> Result<(FileMode, ContentState), ContentError> {
    if mode == FileMode::Submodule {
        return Ok((mode, ContentState::Submodule { commit: oid }));
    }
    if mode == FileMode::Symlink {
        let Some(size) = blobs.begin(oid)? else {
            return Err(missing_object(oid).into());
        };
        let target = blobs.take(size as usize)?;
        blobs.end()?;
        let state = ContentState::Symlink { target };
        super::read_state::remember_blob_digest(oid, limits, &state);
        return Ok((mode, state));
    }
    let Some(size) = blobs.begin(oid)? else {
        return Ok((
            mode,
            ContentState::Unreadable {
                failure: ReadFailure::ObjectMissing,
            },
        ));
    };
    let state = blob_state(blobs, size, limits)?;
    super::read_state::remember_blob_digest(oid, limits, &state);
    Ok((mode, state))
}

/// The one path of `commit`, listed as one tree per commit and session.
pub(crate) fn commit_tree_entry(
    commits: &mut HashMap<Oid, HashMap<RepoPath, (FileMode, Oid)>>,
    repository: &Repository,
    commit: Oid,
    path: &RepoPath,
) -> Result<Option<(FileMode, Oid)>, ContentError> {
    // Commits are immutable, so a listed commit answers every later path.
    if let Some(entries) = commits.get(&commit) {
        return Ok(entries.get(path).copied());
    }
    let listed = tree::ls_tree(&repository.runner(), commit)?;
    if commits.len() >= MAX_CACHED_COMMITS {
        commits.clear();
    }
    let entries: HashMap<RepoPath, (FileMode, Oid)> = listed
        .into_iter()
        .map(|entry| (entry.path, (entry.mode, entry.oid)))
        .collect();
    let found = entries.get(path).copied();
    commits.insert(commit, entries);
    Ok(found)
}

pub(crate) type IndexListing = HashMap<(RepoPath, u8), (FileMode, Oid)>;

/// The one path of the index, listed once per call.
pub(crate) fn index_entry_from_listing(
    index: &mut Option<IndexListing>,
    repository: &Repository,
    stage: IndexStage,
    path: &RepoPath,
) -> Result<Option<(FileMode, Oid)>, ContentError> {
    if index.is_none() {
        let listed = tree::ls_index(&repository.runner())?;
        *index = Some(
            listed
                .into_iter()
                .map(|entry| ((entry.path, entry.stage), (entry.mode, entry.oid)))
                .collect(),
        );
    }
    Ok(index
        .as_ref()
        .and_then(|entries| entries.get(&(path.clone(), stage.number())).copied()))
}

/// The one path of the index, without listing the whole index.
fn index_entry_path(
    repository: &Repository,
    stage: IndexStage,
    path: &RepoPath,
) -> Result<Option<(FileMode, Oid)>, ContentError> {
    Ok(
        tree::ls_index_path(&repository.runner(), path, stage.number())?
            .map(|entry| (entry.mode, entry.oid)),
    )
}

/// Classifies one blob of a known size, reading no more than the size bands
/// require.
fn blob_state(
    blobs: &mut blob::BlobBatch,
    size: u64,
    limits: &ReadLimits,
) -> Result<ContentState, ContentError> {
    if size <= limits.max_text_bytes {
        let bytes = blobs.take(size as usize)?;
        blobs.end()?;
        return Ok(classify_bytes(bytes, size, limits));
    }
    // Above the text limit the probe decides text from binary, so a large text
    // file costs `binary_probe` bytes rather than its whole size.
    let probe = limits.binary_probe.min(size as usize);
    let head = blobs.take(probe)?;
    if !head.contains(&0) {
        blobs.end()?;
        return Ok(ContentState::TooLarge { size, text: true });
    }
    if size <= limits.max_raw_bytes {
        // Binary that may be displayed whole: append the rest to the probe
        // instead of reading the same bytes a second time.
        let mut full = head;
        let rest = blobs.take((size as usize) - probe)?;
        full.extend_from_slice(&rest);
        blobs.end()?;
        let head = full.iter().take(limits.binary_probe).copied().collect();
        return Ok(ContentState::Binary {
            size,
            head,
            full: Some(full),
        });
    }
    blobs.end()?;
    Ok(ContentState::Binary {
        size,
        head,
        full: None,
    })
}

fn missing_object(oid: Oid) -> GitError {
    GitError::Failed {
        status: 128,
        stderr: format!("git cat-file: {}: bad file", oid.to_hex()),
    }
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

fn read_file_state(
    path: &Path,
    size: u64,
    limits: &ReadLimits,
) -> Result<ContentState, ContentError> {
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
    // The probe already holds the beginning of the file; append the rest in
    // the same pass instead of seeking back to the start.
    let mut full = head;
    if let Err(error) = file.read_to_end(&mut full) {
        return Ok(worktree_failure(&error));
    }
    let head = full.iter().take(limits.binary_probe).copied().collect();
    Ok(ContentState::Binary {
        size,
        head,
        full: Some(full),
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

/// Whether a directory records its own Git directory, as a submodule checkout
/// does with a `.git` file or directory.
fn is_submodule(directory: &Path) -> bool {
    fs::symlink_metadata(directory.join(".git")).is_ok()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_cache_bounds_payload_and_entry_count() {
        let mut cache = TextCache::default();
        let bytes = vec![1; 64 * 1024];
        for i in 0..1000 {
            let id = Oid::from_hex(&format!("{i:040x}")).unwrap();
            cache.insert(id, &bytes);
            assert_eq!(cache.entries[&id], bytes);
            assert!(cache.bytes <= TEXT_CACHE_BYTES);
        }
        for i in 0..5000 {
            let id = Oid::from_hex(&format!("{i:040x}")).unwrap();
            cache.insert(id, &[]);
            assert!(cache.entries.len() <= TEXT_CACHE_ENTRIES);
        }
    }
}
