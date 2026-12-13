//! Read stamps: what the user actually saw.
//!
//! A stamp records content digests and modes, never modification times or a
//! repository-wide generation, so re-saving identical bytes keeps a file read
//! and an unrelated change does not clear it (`docs/architecture.md:57`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::git::blob;
use crate::git::repo::{Oid, Repository};
use crate::path::RepoPath;

use super::content::{ContentError, ContentState, FileMode, ReadLimits, SideContent};
use super::version::ResolvedEnd;
use super::version::VersionPair;
use super::version::VersionRef;

/// Opaque registration number assigned by the GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RegistrationId(pub u64);

/// The comparison part of a read key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ComparisonKey {
    WorkingTree,
    Staged,
    Unstaged,
    Untracked,
    Commit {
        commit: Oid,
    },
    Compare {
        from: ResolvedEnd,
        to: ResolvedEnd,
        merge_base: Option<Oid>,
    },
}

/// Identity of one read state record.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReadKey {
    pub registration: RegistrationId,
    pub worktree: PathBuf,
    pub comparison: ComparisonKey,
    pub old_path: Option<RepoPath>,
    pub new_path: Option<RepoPath>,
}

impl ReadKey {
    pub fn new(
        registration: RegistrationId,
        worktree: PathBuf,
        comparison: ComparisonKey,
        old_path: Option<RepoPath>,
        new_path: Option<RepoPath>,
    ) -> Self {
        Self {
            registration,
            worktree,
            comparison,
            old_path,
            new_path,
        }
    }
}

/// Whether a version exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Present,
    Absent,
}

/// BLAKE3 digest of the bytes that were displayed.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContentDigest([u8; 32]);

impl ContentDigest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    /// Digest binding the visible prefix to a known size, used when the full
    /// content is not retained.
    fn of_prefix(bytes: &[u8], size: u64) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(bytes);
        hasher.update(&size.to_le_bytes());
        Self(*hasher.finalize().as_bytes())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for ContentDigest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ContentDigest(")?;
        for byte in &self.0 {
            write!(f, "{byte:02x}")?;
        }
        f.write_str(")")
    }
}

/// Stamp of one side of a comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideStamp {
    pub presence: Presence,
    pub mode: Option<FileMode>,
    pub digest: Option<ContentDigest>,
}

impl SideStamp {
    fn from_state(mode: FileMode, state: &ContentState) -> Self {
        let presence = match state {
            ContentState::Absent => Presence::Absent,
            _ => Presence::Present,
        };
        let mode = match presence {
            Presence::Absent => None,
            Presence::Present => Some(mode),
        };
        Self {
            presence,
            mode,
            digest: digest_of(state),
        }
    }

    fn from_side(side: &SideContent) -> Self {
        Self::from_state(side.mode, &side.state)
    }
}

/// Stamp of both sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadStamp {
    pub old: SideStamp,
    pub new: SideStamp,
}

impl ReadStamp {
    /// True when content, mode or presence changed on either side.
    pub fn differs(&self, other: &ReadStamp) -> bool {
        self != other
    }
}

/// Failure building a stamp.
#[derive(Debug, thiserror::Error)]
pub enum ReadStateError {
    #[error(transparent)]
    Content(#[from] ContentError),
}

impl Repository {
    /// Builds a stamp from the same bytes content display would use.
    pub fn read_stamp(
        &self,
        pair: &VersionPair,
        limits: &ReadLimits,
    ) -> Result<ReadStamp, ReadStateError> {
        let mut stamps = self
            .read_session()
            .read_stamps(std::slice::from_ref(pair), limits);
        stamps.pop().expect("one pair yields one stamp")
    }

    /// Stamp for an already read side, for callers that displayed it.
    pub fn side_stamp(&self, side: &SideContent) -> SideStamp {
        SideStamp::from_side(side)
    }

    /// Stamps for many pairs, reusing one tree and index listing for all of
    /// them and the digest of every blob already read in this process.
    ///
    /// A commit or index side is content-addressed: once its blob has been
    /// read, later stamps need only the listing entry, never the blob again.
    /// A blob without a cached digest is read once through the batch child, so
    /// the stamps are exactly what [`Self::read_stamp`] would produce. One
    /// pair's failure does not discard the others.
    pub fn read_stamps(
        &self,
        pairs: &[VersionPair],
        limits: &ReadLimits,
    ) -> Vec<Result<ReadStamp, ReadStateError>> {
        self.read_session().read_stamps(pairs, limits)
    }
}

/// Digests of blobs already read, keyed by object id and the limits the
/// classification ran under (limits decide text, binary and oversized
/// digests). Object ids are content addresses, so a hit stays valid for the
/// life of the process without touching the repository. An oversized blob
/// records the absence of a digest, so a second stamp skips the read too.
type BlobDigestKey = (Oid, u64, u64, usize);

static BLOB_DIGESTS: OnceLock<Mutex<HashMap<BlobDigestKey, Option<ContentDigest>>>> =
    OnceLock::new();

fn blob_digests() -> &'static Mutex<HashMap<BlobDigestKey, Option<ContentDigest>>> {
    BLOB_DIGESTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn blob_digest_key(oid: Oid, limits: &ReadLimits) -> BlobDigestKey {
    (
        oid,
        limits.max_text_bytes,
        limits.max_raw_bytes,
        limits.binary_probe,
    )
}

/// Records the digest a blob produced under `limits` for later stamp checks.
///
/// The content is hashed only when this process has not seen the blob under
/// these limits yet, so reading a file twice costs one hash.
pub(crate) fn remember_blob_digest(oid: Oid, limits: &ReadLimits, state: &ContentState) {
    if recorded_blob_digest(oid, limits).is_some() {
        return;
    }
    let digest = digest_of(state);
    if let Ok(mut cache) = blob_digests().lock() {
        if cache.len() >= 8192 {
            cache.clear();
        }
        cache.insert(blob_digest_key(oid, limits), digest);
    }
}

/// What this process recorded for a blob, including the absence of a digest.
pub(crate) fn recorded_blob_digest(oid: Oid, limits: &ReadLimits) -> Option<Option<ContentDigest>> {
    let cache = blob_digests().lock().ok()?;
    cache.get(&blob_digest_key(oid, limits)).copied()
}

/// Stamps for many pairs, sharing the session's tree listings and blob child.
pub(crate) fn stamps(
    repository: &Repository,
    commits: &mut HashMap<Oid, HashMap<RepoPath, (FileMode, Oid)>>,
    blobs: &mut blob::BlobBatch,
    pairs: &[VersionPair],
    limits: &ReadLimits,
) -> Vec<Result<ReadStamp, ReadStateError>> {
    let mut batch = StampBatch {
        commits,
        index: None,
        blobs,
    };
    pairs
        .iter()
        .map(|pair| {
            let old = batch.side_stamp(repository, &pair.old, limits)?;
            let new = batch.side_stamp(repository, &pair.new, limits)?;
            Ok(ReadStamp { old, new })
        })
        .collect()
}

/// The tree listings, one index listing and the blob child of one stamp pass.
struct StampBatch<'a> {
    commits: &'a mut HashMap<Oid, HashMap<RepoPath, (FileMode, Oid)>>,
    index: Option<HashMap<(RepoPath, u8), (FileMode, Oid)>>,
    blobs: &'a mut blob::BlobBatch,
}

impl StampBatch<'_> {
    fn side_stamp(
        &mut self,
        repository: &Repository,
        version: &VersionRef,
        limits: &ReadLimits,
    ) -> Result<SideStamp, ReadStateError> {
        let absent = || SideStamp {
            presence: Presence::Absent,
            mode: None,
            digest: None,
        };
        let (mode, oid) = match version {
            VersionRef::Empty { .. } => return Ok(absent()),
            // Working files have no object id: reading them is the stamp.
            VersionRef::Worktree { path } => {
                let (mode, state) = repository.read_worktree(path, limits)?;
                return Ok(SideStamp::from_state(mode, &state));
            }
            VersionRef::Commit { commit, path } => {
                match super::content::commit_tree_entry(self.commits, repository, *commit, path)? {
                    Some(entry) => entry,
                    None => return Ok(absent()),
                }
            }
            VersionRef::Index { stage, path } => {
                match super::content::index_entry_from_listing(
                    &mut self.index,
                    repository,
                    *stage,
                    path,
                )? {
                    Some(entry) => entry,
                    None => return Ok(absent()),
                }
            }
        };
        if let Some(digest) = recorded_blob_digest(oid, limits) {
            return Ok(SideStamp {
                presence: Presence::Present,
                mode: Some(mode),
                digest,
            });
        }
        // Read the blob once through the batch child; the read records the
        // digest, so it is fetched back instead of hashed again.
        let (mode, _) = super::content::git_entry_state(&mut *self.blobs, mode, oid, limits)?;
        Ok(SideStamp {
            presence: Presence::Present,
            mode: Some(mode),
            digest: recorded_blob_digest(oid, limits).flatten(),
        })
    }
}

fn digest_of(state: &ContentState) -> Option<ContentDigest> {
    match state {
        ContentState::Absent | ContentState::Unreadable { .. } => None,
        // No bytes were displayed or retained; presence and mode carry the
        // comparison, so identical large files stay read.
        ContentState::TooLarge { .. } => None,
        ContentState::Text { bytes } => Some(ContentDigest::of(bytes)),
        ContentState::Symlink { target } => Some(ContentDigest::of(target)),
        ContentState::Submodule { commit } => Some(ContentDigest::of(commit.to_hex().as_bytes())),
        ContentState::Binary { size, head, full } => Some(match full {
            Some(bytes) => ContentDigest::of(bytes),
            None => ContentDigest::of_prefix(head, *size),
        }),
    }
}
