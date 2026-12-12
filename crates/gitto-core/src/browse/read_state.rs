//! Read stamps: what the user actually saw.
//!
//! A stamp records content digests and modes, never modification times or a
//! repository-wide generation, so re-saving identical bytes keeps a file read
//! and an unrelated change does not clear it (`docs/architecture.md:57`).

use std::path::PathBuf;

use crate::git::repo::{Oid, Repository};
use crate::path::RepoPath;

use super::content::{ContentError, ContentState, FileMode, ReadLimits, SideContent};
use super::version::ResolvedEnd;
use super::version::VersionPair;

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
    fn from_side(side: &SideContent) -> Self {
        let presence = match &side.state {
            ContentState::Absent => Presence::Absent,
            _ => Presence::Present,
        };
        let mode = match presence {
            Presence::Absent => None,
            Presence::Present => Some(side.mode),
        };
        let digest = digest_of(&side.state);
        Self {
            presence,
            mode,
            digest,
        }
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
        let old = self.read_side(&pair.old, limits)?;
        let new = self.read_side(&pair.new, limits)?;
        Ok(ReadStamp {
            old: SideStamp::from_side(&old),
            new: SideStamp::from_side(&new),
        })
    }

    /// Stamp for an already read side, for callers that displayed it.
    pub fn side_stamp(&self, side: &SideContent) -> SideStamp {
        SideStamp::from_side(side)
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
