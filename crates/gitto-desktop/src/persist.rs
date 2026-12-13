//! Persisted session, registrations and read records.
//!
//! Everything is kept in the app's own `Prefs` store. Only positions, choices
//! and content digests are saved; source text is never written
//! (`docs/architecture.md:61`). Restoring a tab does not run Git: the view is
//! re-read when the tab becomes active.

use std::path::PathBuf;

use gitto_core::browse::read_state::{ContentDigest, Presence, ReadKey, ReadStamp, SideStamp};
use gitto_core::{
    CompareMode, CompareSpec, ComparisonKey, Endpoint, FileMode, Oid, RepoPath, ResolvedEnd,
    ViewRequest,
};
use rune::prefs::{Prefs, PrefsError};
use serde::{Deserialize, Serialize};

use crate::session::{SourceMode, VersionSide};
use crate::settings::PaneLayout;

/// Preference key of the session snapshot.
pub const SESSION_KEY: &str = "session";
/// Preference key of the registrations.
pub const REGISTRY_KEY: &str = "registrations";
/// Preference key of the read records.
pub const READS_KEY: &str = "reads";

/// A view request in a serializable form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredView {
    WorkingTree,
    Staged,
    Unstaged,
    Untracked,
    Revision(StoredEndpoint),
    Commit {
        oid: String,
    },
    Compare {
        from: StoredEndpoint,
        to: StoredEndpoint,
        mode: StoredCompareMode,
    },
}

/// An endpoint in a serializable form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredEndpoint {
    Head,
    Branch(String),
    Tag(String),
    Commit(String),
    Index,
    Worktree,
    Empty,
}

/// Compare mode in a serializable form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredCompareMode {
    Direct,
    FromMergeBase,
}

impl StoredCompareMode {
    fn from_core(mode: CompareMode) -> Self {
        match mode {
            CompareMode::Direct => StoredCompareMode::Direct,
            CompareMode::FromMergeBase => StoredCompareMode::FromMergeBase,
        }
    }

    fn to_core(self) -> CompareMode {
        match self {
            StoredCompareMode::Direct => CompareMode::Direct,
            StoredCompareMode::FromMergeBase => CompareMode::FromMergeBase,
        }
    }
}

impl StoredEndpoint {
    fn from_core(endpoint: &Endpoint) -> Self {
        match endpoint {
            Endpoint::Head => StoredEndpoint::Head,
            Endpoint::Branch(name) => StoredEndpoint::Branch(name.clone()),
            Endpoint::Tag(name) => StoredEndpoint::Tag(name.clone()),
            Endpoint::Commit(oid) => StoredEndpoint::Commit(oid.to_hex()),
            Endpoint::Index => StoredEndpoint::Index,
            Endpoint::Worktree => StoredEndpoint::Worktree,
            Endpoint::Empty => StoredEndpoint::Empty,
        }
    }

    fn to_core(&self) -> Option<Endpoint> {
        Some(match self {
            StoredEndpoint::Head => Endpoint::Head,
            StoredEndpoint::Branch(name) => Endpoint::Branch(name.clone()),
            StoredEndpoint::Tag(name) => Endpoint::Tag(name.clone()),
            StoredEndpoint::Commit(oid) => Endpoint::Commit(Oid::from_hex(oid).ok()?),
            StoredEndpoint::Index => Endpoint::Index,
            StoredEndpoint::Worktree => Endpoint::Worktree,
            StoredEndpoint::Empty => Endpoint::Empty,
        })
    }
}

impl StoredView {
    pub fn from_core(request: &ViewRequest) -> Self {
        match request {
            ViewRequest::WorkingTree => StoredView::WorkingTree,
            ViewRequest::Staged => StoredView::Staged,
            ViewRequest::Unstaged => StoredView::Unstaged,
            ViewRequest::Untracked => StoredView::Untracked,
            ViewRequest::Revision(end) => StoredView::Revision(StoredEndpoint::from_core(end)),
            ViewRequest::Commit(oid) => StoredView::Commit { oid: oid.to_hex() },
            ViewRequest::Compare(spec) => StoredView::Compare {
                from: StoredEndpoint::from_core(&spec.from),
                to: StoredEndpoint::from_core(&spec.to),
                mode: StoredCompareMode::from_core(spec.mode),
            },
        }
    }

    pub fn to_core(&self) -> Option<ViewRequest> {
        Some(match self {
            StoredView::WorkingTree => ViewRequest::WorkingTree,
            StoredView::Staged => ViewRequest::Staged,
            StoredView::Unstaged => ViewRequest::Unstaged,
            StoredView::Untracked => ViewRequest::Untracked,
            StoredView::Revision(end) => ViewRequest::Revision(end.to_core()?),
            StoredView::Commit { oid } => ViewRequest::Commit(Oid::from_hex(oid).ok()?),
            StoredView::Compare { from, to, mode } => ViewRequest::Compare(CompareSpec {
                from: from.to_core()?,
                to: to.to_core()?,
                mode: mode.to_core(),
            }),
        })
    }
}

/// One tab to restore.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredTab {
    pub registration: u64,
    pub worktree: PathBuf,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    /// Position in the tab strip.
    #[serde(default)]
    pub order: u32,
    pub view: StoredView,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub mode: Option<SourceMode>,
    #[serde(default)]
    pub side: VersionSide,
    #[serde(default)]
    pub line: u32,
    /// The file a whole-comparison line belongs to, when `line` is a diff row.
    #[serde(default)]
    pub line_file: Option<String>,
}

/// The last point of a closed tab, kept so reopening restores it
/// (`docs/spec.md:12`, `docs/spec.md:84`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredClosedTab {
    pub registration: u64,
    pub worktree: PathBuf,
    pub view: StoredView,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub mode: Option<SourceMode>,
    #[serde(default)]
    pub side: VersionSide,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub line_file: Option<String>,
}

/// The saved window: tab order, points, layout and appearance.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    #[serde(default)]
    pub tabs: Vec<StoredTab>,
    /// Points of tabs the user closed. The registrations stay, so opening one
    /// again returns to where it was.
    #[serde(default)]
    pub closed: Vec<StoredClosedTab>,
    #[serde(default)]
    pub active: Option<u64>,
    #[serde(default)]
    pub layout: PaneLayout,
}

impl SessionSnapshot {
    pub fn load(prefs: &Prefs) -> SessionSnapshot {
        prefs.get(SESSION_KEY).unwrap_or_default()
    }

    pub fn save(&self, prefs: &mut Prefs) -> Result<(), PrefsError> {
        prefs.set(SESSION_KEY, self)
    }
}

/// One persisted read record, with the digests of what was on screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRead {
    pub registration: u64,
    pub worktree: PathBuf,
    pub comparison: StoredComparison,
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub old: StoredSide,
    pub new: StoredSide,
}

/// Comparison identity in a serializable form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredComparison {
    WorkingTree,
    Staged,
    Unstaged,
    Untracked,
    Commit {
        commit: String,
    },
    Compare {
        from: StoredResolved,
        to: StoredResolved,
        merge_base: Option<String>,
    },
}

/// A resolved end in a serializable form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoredResolved {
    Commit(String),
    Index,
    Worktree,
    Empty,
}

/// One side of a read stamp.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSide {
    pub present: bool,
    pub mode: Option<String>,
    /// Lower-case hex of the BLAKE3 digest of the displayed bytes.
    pub digest: Option<String>,
}

fn stored_side(stamp: &SideStamp) -> StoredSide {
    StoredSide {
        present: stamp.presence == Presence::Present,
        mode: stamp.mode.map(|mode| mode.to_octal().to_owned()),
        digest: stamp.digest.map(|digest| hex(digest.as_bytes())),
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(DIGITS[(byte >> 4) as usize] as char);
        text.push(DIGITS[(byte & 0xf) as usize] as char);
    }
    text
}

/// The record of one read comparison, keyed by what identifies it.
pub fn stored_read(key: &ReadKey, stamp: &ReadStamp) -> StoredRead {
    StoredRead {
        registration: key.registration.0,
        worktree: key.worktree.clone(),
        comparison: stored_comparison(&key.comparison),
        old_path: key.old_path.as_ref().map(RepoPath::display),
        new_path: key.new_path.as_ref().map(RepoPath::display),
        old: stored_side(&stamp.old),
        new: stored_side(&stamp.new),
    }
}

fn stored_comparison(key: &ComparisonKey) -> StoredComparison {
    match key {
        ComparisonKey::WorkingTree => StoredComparison::WorkingTree,
        ComparisonKey::Staged => StoredComparison::Staged,
        ComparisonKey::Unstaged => StoredComparison::Unstaged,
        ComparisonKey::Untracked => StoredComparison::Untracked,
        ComparisonKey::Commit { commit } => StoredComparison::Commit {
            commit: commit.to_hex(),
        },
        ComparisonKey::Compare {
            from,
            to,
            merge_base,
        } => StoredComparison::Compare {
            from: stored_resolved(*from),
            to: stored_resolved(*to),
            merge_base: merge_base.map(|oid| oid.to_hex()),
        },
    }
}

fn stored_resolved(end: ResolvedEnd) -> StoredResolved {
    match end {
        ResolvedEnd::Commit(oid) => StoredResolved::Commit(oid.to_hex()),
        ResolvedEnd::Index => StoredResolved::Index,
        ResolvedEnd::Worktree => StoredResolved::Worktree,
        ResolvedEnd::Empty => StoredResolved::Empty,
    }
}

impl StoredRead {
    pub fn key(&self) -> Option<ReadKey> {
        Some(ReadKey::new(
            gitto_core::RegistrationId(self.registration),
            self.worktree.clone(),
            self.comparison.to_core()?,
            match &self.old_path {
                Some(path) => Some(RepoPath::parse(path.as_bytes()).ok()?),
                None => None,
            },
            match &self.new_path {
                Some(path) => Some(RepoPath::parse(path.as_bytes()).ok()?),
                None => None,
            },
        ))
    }

    /// The stamp recorded on screen, compared byte-for-byte with a fresh read.
    pub fn matches(&self, stamp: &ReadStamp) -> bool {
        side_matches(&self.old, &stamp.old) && side_matches(&self.new, &stamp.new)
    }
}

fn side_matches(stored: &StoredSide, stamp: &SideStamp) -> bool {
    let present = stamp.presence == Presence::Present;
    let mode_matches = match (stored.mode.as_deref(), stamp.mode) {
        (None, None) => true,
        (Some(text), Some(mode)) => text == mode.to_octal(),
        _ => false,
    };
    let digest_matches = match (stored.digest.as_deref(), stamp.digest) {
        (None, None) => true,
        (Some(text), Some(digest)) => digest_matches(text, digest.as_bytes()),
        _ => false,
    };
    stored.present == present && mode_matches && digest_matches
}

/// Compares lower-case hex text against the digest bytes without allocating.
fn digest_matches(stored: &str, digest: &[u8; 32]) -> bool {
    let text = stored.as_bytes();
    if text.len() != digest.len() * 2 {
        return false;
    }
    text.chunks(2).zip(digest).all(|(pair, byte)| {
        match (hex_nibble(pair[0]), hex_nibble(pair[1])) {
            (Some(high), Some(low)) => (high << 4 | low) == *byte,
            _ => false,
        }
    })
}

/// A lower-case hex digit, matching what `hex` writes.
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

impl StoredComparison {
    fn to_core(&self) -> Option<ComparisonKey> {
        Some(match self {
            StoredComparison::WorkingTree => ComparisonKey::WorkingTree,
            StoredComparison::Staged => ComparisonKey::Staged,
            StoredComparison::Unstaged => ComparisonKey::Unstaged,
            StoredComparison::Untracked => ComparisonKey::Untracked,
            StoredComparison::Commit { commit } => ComparisonKey::Commit {
                commit: Oid::from_hex(commit).ok()?,
            },
            StoredComparison::Compare {
                from,
                to,
                merge_base,
            } => ComparisonKey::Compare {
                from: from.to_core()?,
                to: to.to_core()?,
                merge_base: match merge_base {
                    Some(oid) => Some(Oid::from_hex(oid).ok()?),
                    None => None,
                },
            },
        })
    }
}

impl StoredResolved {
    fn to_core(&self) -> Option<ResolvedEnd> {
        Some(match self {
            StoredResolved::Commit(oid) => ResolvedEnd::Commit(Oid::from_hex(oid).ok()?),
            StoredResolved::Index => ResolvedEnd::Index,
            StoredResolved::Worktree => ResolvedEnd::Worktree,
            StoredResolved::Empty => ResolvedEnd::Empty,
        })
    }
}

/// Every persisted read record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredReads {
    #[serde(default)]
    pub records: Vec<StoredRead>,
}

impl StoredReads {
    pub fn load(prefs: &Prefs) -> StoredReads {
        prefs.get(READS_KEY).unwrap_or_default()
    }

    pub fn save(&self, prefs: &mut Prefs) -> Result<(), PrefsError> {
        prefs.set(READS_KEY, self)
    }

    /// The records that still exist after unregistering a repository.
    pub fn forget_registration(&mut self, registration: u64) {
        self.records
            .retain(|record| record.registration != registration);
    }
}

/// Mode text back to a mode, for tests and future schema migrations.
pub fn mode_from_octal(text: &str) -> Option<FileMode> {
    FileMode::from_octal(text)
}

/// Digest text back to bytes, if a caller needs the raw digest.
pub fn digest_bytes(digest: &ContentDigest) -> [u8; 32] {
    *digest.as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitto_core::browse::read_state::{ContentDigest, Presence, SideStamp};

    fn oid(hex: &str) -> Oid {
        Oid::from_hex(hex).unwrap()
    }

    #[test]
    fn view_requests_survive_a_round_trip() {
        let requests = [
            ViewRequest::WorkingTree,
            ViewRequest::Staged,
            ViewRequest::Unstaged,
            ViewRequest::Untracked,
            ViewRequest::Commit(oid("0123456789abcdef0123456789abcdef01234567")),
            ViewRequest::Compare(CompareSpec {
                from: Endpoint::Branch("main".into()),
                to: Endpoint::Tag("v1".into()),
                mode: CompareMode::FromMergeBase,
            }),
            ViewRequest::Compare(CompareSpec {
                from: Endpoint::Index,
                to: Endpoint::Worktree,
                mode: CompareMode::Direct,
            }),
        ];
        for request in requests {
            let stored = StoredView::from_core(&request);
            assert_eq!(stored.to_core(), Some(request));
        }
    }

    #[test]
    fn a_broken_stored_view_is_skipped_instead_of_guessed() {
        let stored = StoredView::Commit {
            oid: "not-an-oid".to_owned(),
        };
        assert_eq!(stored.to_core(), None);
    }

    #[test]
    fn read_records_round_trip_and_compare_by_content() {
        let key = ReadKey::new(
            gitto_core::RegistrationId(3),
            PathBuf::from("/work/gitto"),
            ComparisonKey::Unstaged,
            Some(RepoPath::parse(b"old.rs").unwrap()),
            Some(RepoPath::parse(b"new.rs").unwrap()),
        );
        let stamp = ReadStamp {
            old: SideStamp {
                presence: Presence::Present,
                mode: Some(FileMode::Regular),
                digest: Some(ContentDigest::of(b"old bytes")),
            },
            new: SideStamp {
                presence: Presence::Absent,
                mode: None,
                digest: None,
            },
        };
        let record = stored_read(&key, &stamp);
        assert_eq!(record.key(), Some(key));
        assert!(record.matches(&stamp));
        let mut changed = stamp.clone();
        changed.old.digest = Some(ContentDigest::of(b"new bytes"));
        assert!(!record.matches(&changed), "a changed side is unread again");
    }

    #[test]
    fn unregistering_forgets_only_that_repository() {
        let mut reads = StoredReads::default();
        let record = StoredRead {
            registration: 1,
            worktree: PathBuf::from("/w"),
            comparison: StoredComparison::WorkingTree,
            old_path: None,
            new_path: None,
            old: StoredSide {
                present: true,
                mode: None,
                digest: None,
            },
            new: StoredSide {
                present: true,
                mode: None,
                digest: None,
            },
        };
        let mut other = record.clone();
        other.registration = 2;
        reads.records = vec![record, other];
        reads.forget_registration(1);
        assert_eq!(reads.records.len(), 1);
        assert_eq!(reads.records[0].registration, 2);
    }

    #[test]
    fn hex_matches_the_per_byte_formatting() {
        assert_eq!(hex(b""), "");
        assert_eq!(hex(b"\x00\x0f\xff"), "000fff");
        assert_eq!(hex(b"gitto"), "676974746f");
        for byte in 0..=255u8 {
            assert_eq!(hex(&[byte]), format!("{byte:02x}"));
        }
    }

    fn side_stamp(
        presence: Presence,
        mode: Option<FileMode>,
        digest: Option<ContentDigest>,
    ) -> SideStamp {
        SideStamp {
            presence,
            mode,
            digest,
        }
    }

    #[test]
    fn side_matches_agrees_with_the_stamp_it_came_from() {
        let stamp = side_stamp(
            Presence::Present,
            Some(FileMode::Regular),
            Some(ContentDigest::of(b"content")),
        );
        assert!(side_matches(&stored_side(&stamp), &stamp));
    }

    #[test]
    fn side_matches_rejects_a_different_presence() {
        let stamp = side_stamp(Presence::Present, None, None);
        let stored = stored_side(&stamp);
        let absent = side_stamp(Presence::Absent, None, None);
        assert!(!side_matches(&stored, &absent));
    }

    #[test]
    fn side_matches_rejects_a_different_mode() {
        let stored = stored_side(&side_stamp(
            Presence::Present,
            Some(FileMode::Regular),
            None,
        ));
        let executable = side_stamp(Presence::Present, Some(FileMode::Executable), None);
        assert!(!side_matches(&stored, &executable));
    }

    #[test]
    fn side_matches_rejects_a_different_digest() {
        let stored = stored_side(&side_stamp(
            Presence::Present,
            None,
            Some(ContentDigest::of(b"before")),
        ));
        let changed = side_stamp(Presence::Present, None, Some(ContentDigest::of(b"after")));
        assert!(!side_matches(&stored, &changed));
    }

    #[test]
    fn side_matches_rejects_a_digest_text_of_the_wrong_length() {
        let digest = ContentDigest::of(b"content");
        let hex_text = hex(digest.as_bytes());
        let stored = StoredSide {
            present: true,
            mode: None,
            digest: Some(hex_text[..hex_text.len() - 2].to_owned()),
        };
        assert!(!side_matches(
            &stored,
            &side_stamp(Presence::Present, None, Some(digest))
        ));
    }

    #[test]
    fn side_matches_rejects_upper_case_and_non_hex_digest_text() {
        let digest = ContentDigest::of(b"content");
        let hex_text = hex(digest.as_bytes());
        let upper = StoredSide {
            present: true,
            mode: None,
            digest: Some(hex_text.to_uppercase()),
        };
        assert!(!side_matches(
            &upper,
            &side_stamp(Presence::Present, None, Some(digest))
        ));
        let non_hex = StoredSide {
            present: true,
            mode: None,
            digest: Some("zz".repeat(32)),
        };
        assert!(!side_matches(
            &non_hex,
            &side_stamp(Presence::Present, None, Some(digest))
        ));
    }
}
