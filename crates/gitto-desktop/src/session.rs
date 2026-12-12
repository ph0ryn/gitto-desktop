//! Tab and read state: what each tab is showing, how far back it can go, and
//! which comparisons were actually displayed.
//!
//! Nothing here talks to Rune. The GUI turns input into these operations, and
//! the answers of background reads are applied only when the tab and the
//! generation still match (`docs/architecture.md:51`).

use std::collections::HashMap;
use std::path::PathBuf;

use gitto_core::browse::read_state::{ComparisonKey, ReadKey, ReadStamp};
use gitto_core::{Endpoint, RepoPath, ViewRequest};
use serde::{Deserialize, Serialize};

/// Which kind of source the Content pane shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceMode {
    /// The comparison of the selected file.
    Diff,
    /// One version of the selected file, without markers.
    File,
}

/// Which version the File view shows when both sides exist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VersionSide {
    /// The comparison target: the working file, index, or new commit.
    #[default]
    New,
    /// The comparison source: the old commit or index.
    Old,
}

/// One version of a conflicted path the user can read (`docs/spec.md:47`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConflictSide {
    /// Stage 1, the common ancestor.
    Base,
    /// Stage 2, our side.
    Ours,
    /// Stage 3, their side.
    Theirs,
    /// The working file.
    Worktree,
}

/// Stable identity of one change row.
///
/// A change list index shifts when a file is added or removed above it, so the
/// selection keeps the comparison kind and both paths instead (`docs/spec.md:80`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ChangeId {
    /// The comparison the row belongs to, narrowed for working-tree rows.
    pub comparison: ComparisonKey,
    pub old_path: Option<RepoPath>,
    pub new_path: Option<RepoPath>,
}

/// One place in a tab: the comparison, the file, the source mode and a line.
///
/// A history entry restores all four, which is what Back and Forward promise
/// (`docs/spec.md:80`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewPoint {
    pub request: ViewRequest,
    pub file: Option<RepoPath>,
    pub mode: SourceMode,
    /// Which version the File view shows (`docs/spec.md:57`: deleted lines keep
    /// the version they came from).
    pub side: VersionSide,
    /// First visible line of the file or diff row, one-based.
    pub line: u32,
    /// In a whole-comparison diff, the file whose line `line` is: restoring a
    /// tab scrolls back to it (`docs/spec.md:84`).
    pub line_file: Option<RepoPath>,
}

impl ViewPoint {
    pub fn diff(request: ViewRequest) -> Self {
        Self {
            request,
            file: None,
            mode: SourceMode::Diff,
            side: VersionSide::New,
            line: 1,
            line_file: None,
        }
    }

    /// A fresh point: the File view is the default (`docs/spec.md:57`).
    pub fn file(request: ViewRequest) -> Self {
        Self {
            request,
            file: None,
            mode: SourceMode::File,
            side: VersionSide::New,
            line: 1,
            line_file: None,
        }
    }
}

/// Back and forward entries of one tab (`docs/spec.md:80`).
///
/// Only an explicit navigation records a point; scrolling and automatic
/// refreshes call [`Self::update_current`] instead, so they never add history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Navigation {
    points: Vec<ViewPoint>,
    index: usize,
}

impl Navigation {
    pub fn new(point: ViewPoint) -> Self {
        Self {
            points: vec![point],
            index: 0,
        }
    }

    pub fn current(&self) -> &ViewPoint {
        &self.points[self.index]
    }

    pub fn can_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_forward(&self) -> bool {
        self.index + 1 < self.points.len()
    }

    pub fn back(&mut self) -> Option<&ViewPoint> {
        if !self.can_back() {
            return None;
        }
        self.index -= 1;
        Some(&self.points[self.index])
    }

    pub fn forward(&mut self) -> Option<&ViewPoint> {
        if !self.can_forward() {
            return None;
        }
        self.index += 1;
        Some(&self.points[self.index])
    }

    /// Records an explicit navigation. Returns false when the point equals the
    /// current one, in which case no history is added.
    pub fn record(&mut self, point: ViewPoint) -> bool {
        if *self.current() == point {
            return false;
        }
        self.points.truncate(self.index + 1);
        self.points.push(point);
        self.index += 1;
        true
    }

    /// Updates the current point without adding history (scroll, refresh).
    pub fn update_current(&mut self, point: ViewPoint) {
        self.points[self.index] = point;
    }

    pub fn depth(&self) -> usize {
        self.points.len()
    }
}

/// Comparison generations: a read carries the generation it was requested in,
/// and a result is dropped unless it still matches (`docs/architecture.md:51`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(pub u64);

impl Generation {
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// A ticket handed to a background read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub tab: u64,
    pub generation: Generation,
}

/// Remembered stamps of the comparisons the user actually saw.
///
/// A record is kept by [`ReadKey`] and holds the content digests and modes of
/// both sides, so re-saving identical bytes keeps a file read and any change to
/// either side clears it (`docs/architecture.md:57`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadTracker {
    stamps: HashMap<ReadKey, ReadStamp>,
}

impl ReadTracker {
    pub fn mark(&mut self, key: ReadKey, stamp: ReadStamp) {
        self.stamps.insert(key, stamp);
    }

    pub fn stamp(&self, key: &ReadKey) -> Option<&ReadStamp> {
        self.stamps.get(key)
    }

    /// Whether the comparison still shows exactly what was displayed.
    pub fn is_read(&self, key: &ReadKey, current: &ReadStamp) -> bool {
        match self.stamps.get(key) {
            Some(seen) => !seen.differs(current),
            None => false,
        }
    }

    /// Removes every record of a registration, used when it is unregistered.
    pub fn forget_registration(&mut self, registration: u64) {
        self.stamps
            .retain(|key, _| key.registration.0 != registration);
    }

    pub fn len(&self) -> usize {
        self.stamps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stamps.is_empty()
    }

    pub fn records(&self) -> impl Iterator<Item = (&ReadKey, &ReadStamp)> {
        self.stamps.iter()
    }

    pub fn replace(&mut self, records: impl IntoIterator<Item = (ReadKey, ReadStamp)>) {
        self.stamps = records.into_iter().collect();
    }
}

/// Whether the index bytes equal the working-file bytes.
///
/// For the conflict-free Unstaged comparison, `old` is the index version and
/// `new` the working file. When both digests are equal, showing the working
/// file also shows the staged version, so the Staged comparison becomes read
/// (`docs/spec.md:68`).
pub fn worktree_matches_index(unstaged: &ReadStamp) -> bool {
    unstaged.old.presence == unstaged.new.presence
        && unstaged.old.digest.is_some()
        && unstaged.old.digest == unstaged.new.digest
}

/// One open tab's browsing state.
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: u64,
    pub registration: u64,
    pub worktree: PathBuf,
    pub title: String,
    pub pinned: bool,
    pub navigation: Navigation,
    pub reads: ReadTracker,
    /// The commit the history list starts from. Selecting a commit changes the
    /// view, not this anchor (`docs/spec.md:74`).
    pub history_from: Endpoint,
    pub generation: Generation,
    /// The tab shows retained content while it re-checks the latest state.
    pub rechecking: bool,
    /// Last refresh failure, shown while the retained view stays visible.
    pub failure: Option<String>,
}

impl Tab {
    pub fn point(&self) -> &ViewPoint {
        self.navigation.current()
    }

    /// Starts a new read generation, invalidating answers still in flight.
    pub fn begin_read(&mut self) -> Generation {
        self.generation = self.generation.next();
        self.generation
    }
}

/// The open tabs and which one is selected.
#[derive(Clone, Debug, Default)]
pub struct Tabs {
    entries: Vec<Tab>,
    active: Option<u64>,
    next_id: u64,
}

impl Tabs {
    pub fn entries(&self) -> &[Tab] {
        &self.entries
    }

    pub fn entries_mut(&mut self) -> &mut [Tab] {
        &mut self.entries
    }

    pub fn get(&self, id: u64) -> Option<&Tab> {
        self.entries.iter().find(|tab| tab.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.entries.iter_mut().find(|tab| tab.id == id)
    }

    pub fn active(&self) -> Option<u64> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.get(id))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        let id = self.active?;
        self.get_mut(id)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The open tab of a registration, if any.
    pub fn tab_of_registration(&self, registration: u64) -> Option<&Tab> {
        self.entries
            .iter()
            .find(|tab| tab.registration == registration)
    }

    /// Opens a tab after the pinned ones and selects it. The caller decides the
    /// initial point, which is the restored one or Working Tree.
    pub fn open(
        &mut self,
        registration: u64,
        worktree: PathBuf,
        title: String,
        point: ViewPoint,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let at = self.entries.len();
        self.entries.insert(
            at,
            Tab {
                id,
                registration,
                worktree,
                title,
                pinned: false,
                navigation: Navigation::new(point),
                reads: ReadTracker::default(),
                history_from: Endpoint::Head,
                generation: Generation::default(),
                rechecking: false,
                failure: None,
            },
        );
        self.active = Some(id);
        id
    }

    /// Closes a tab; the registration stays. Returns the next selected tab.
    pub fn close(&mut self, id: u64) -> Option<u64> {
        let index = self.entries.iter().position(|tab| tab.id == id)?;
        self.entries.remove(index);
        if self.active == Some(id) {
            let next = self
                .entries
                .get(index.min(self.entries.len().saturating_sub(1)))
                .map(|tab| tab.id);
            self.active = next;
        }
        self.active
    }

    pub fn activate(&mut self, id: u64) -> bool {
        if self.get(id).is_some() {
            self.active = Some(id);
            true
        } else {
            false
        }
    }

    /// Pins or unpins a tab, keeping pinned tabs first.
    pub fn set_pinned(&mut self, id: u64, pinned: bool) -> bool {
        let Some(index) = self.entries.iter().position(|tab| tab.id == id) else {
            return false;
        };
        if self.entries[index].pinned == pinned {
            return false;
        }
        let mut tab = self.entries.remove(index);
        tab.pinned = pinned;
        let at = if pinned {
            self.entries.iter().take_while(|tab| tab.pinned).count()
        } else {
            self.entries.len()
        };
        self.entries.insert(at, tab);
        true
    }

    /// Moves a tab to `to` within its pinned or unpinned group.
    ///
    /// Pinned tabs only reorder among pinned tabs and unpinned among unpinned,
    /// matching the tab strip's rule.
    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        if from >= self.entries.len() || to >= self.entries.len() || from == to {
            return false;
        }
        let pinned_count = self.entries.iter().take_while(|tab| tab.pinned).count();
        let in_pinned = from < pinned_count;
        if in_pinned != (to < pinned_count) {
            return false;
        }
        let tab = self.entries.remove(from);
        self.entries.insert(to, tab);
        true
    }

    /// The tab order to persist: pinned first, then the rest.
    pub fn order(&self) -> Vec<u64> {
        self.entries.iter().map(|tab| tab.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitto_core::Oid;
    use gitto_core::browse::read_state::{ContentDigest, Presence, SideStamp};
    use std::path::Path;

    fn point() -> ViewPoint {
        ViewPoint::diff(ViewRequest::WorkingTree)
    }

    fn stamp(digest: u8) -> ReadStamp {
        let side = SideStamp {
            presence: Presence::Present,
            mode: None,
            digest: Some(ContentDigest::of(&[digest])),
        };
        ReadStamp {
            old: side.clone(),
            new: side,
        }
    }

    fn key() -> ReadKey {
        ReadKey::new(
            gitto_core::RegistrationId(1),
            PathBuf::from("/work/gitto"),
            gitto_core::ComparisonKey::WorkingTree,
            None,
            Some(RepoPath::parse(b"src/main.rs").unwrap()),
        )
    }

    #[test]
    fn back_and_forward_restore_the_whole_point() {
        let mut nav = Navigation::new(point());
        let mut file = point();
        file.file = Some(RepoPath::parse(b"src/main.rs").unwrap());
        file.mode = SourceMode::File;
        file.line = 42;
        assert!(nav.record(file.clone()));
        let mut commit = point();
        commit.request =
            ViewRequest::Commit(Oid::from_hex("0123456789abcdef0123456789abcdef01234567").unwrap());
        assert!(nav.record(commit.clone()));

        assert_eq!(nav.back(), Some(&file));
        assert_eq!(nav.back(), Some(&point()));
        assert_eq!(nav.back(), None);
        assert_eq!(nav.forward(), Some(&file));
        assert_eq!(nav.forward(), Some(&commit));
        assert!(!nav.can_forward());
    }

    #[test]
    fn recording_the_current_point_adds_no_history() {
        let mut nav = Navigation::new(point());
        let mut scrolled = point();
        scrolled.line = 99;
        nav.update_current(scrolled.clone());
        assert!(!nav.record(scrolled));
        assert_eq!(nav.depth(), 1);
    }

    #[test]
    fn a_new_navigation_after_back_drops_the_forward_entries() {
        let mut nav = Navigation::new(point());
        let mut second = point();
        second.file = Some(RepoPath::parse(b"a").unwrap());
        nav.record(second.clone());
        nav.back();
        let mut third = point();
        third.file = Some(RepoPath::parse(b"b").unwrap());
        assert!(nav.record(third));
        assert!(!nav.can_forward());
        assert_eq!(nav.depth(), 2);
    }

    #[test]
    fn read_state_compares_content_not_generation() {
        let mut reads = ReadTracker::default();
        let key = key();
        let seen = stamp(1);
        reads.mark(key.clone(), seen.clone());
        assert!(reads.is_read(&key, &seen));
        assert!(!reads.is_read(&key, &stamp(2)));
    }

    #[test]
    fn unregistering_drops_its_read_records_only() {
        let mut reads = ReadTracker::default();
        let mut other = key();
        other.registration = gitto_core::RegistrationId(2);
        reads.mark(key(), stamp(1));
        reads.mark(other, stamp(1));
        reads.forget_registration(1);
        assert_eq!(reads.len(), 1);
        assert!(reads.records().next().unwrap().0.registration.0 == 2);
    }

    #[test]
    fn identical_index_and_worktree_make_the_staged_side_read() {
        let mut unstaged = stamp(3);
        assert!(worktree_matches_index(&unstaged));
        unstaged.new = SideStamp {
            presence: Presence::Present,
            mode: None,
            digest: Some(ContentDigest::of(&[4])),
        };
        assert!(!worktree_matches_index(&unstaged));
        unstaged.old.digest = None;
        assert!(
            !worktree_matches_index(&unstaged),
            "an unknown side is never read"
        );
    }

    fn loaded_tabs() -> Tabs {
        let mut tabs = Tabs::default();
        tabs.open(10, PathBuf::from("/w/a"), "a".into(), point());
        tabs.open(11, PathBuf::from("/w/b"), "b".into(), point());
        tabs.open(12, PathBuf::from("/w/c"), "c".into(), point());
        tabs
    }

    #[test]
    fn opening_selects_the_new_tab_and_closing_keeps_the_registration() {
        let mut tabs = loaded_tabs();
        let first = tabs.entries()[0].id;
        tabs.activate(first);
        let closed = tabs.close(first);
        assert_eq!(closed, Some(tabs.entries()[0].id));
        assert_eq!(tabs.entries().len(), 2);
        assert!(tabs.entries().iter().all(|tab| tab.registration != 10));
    }

    #[test]
    fn pinned_tabs_keep_the_front_and_move_only_among_themselves() {
        let mut tabs = loaded_tabs();
        let ids: Vec<u64> = tabs.entries().iter().map(|tab| tab.id).collect();
        assert!(tabs.set_pinned(ids[2], true));
        assert_eq!(tabs.order(), vec![ids[2], ids[0], ids[1]]);
        assert!(
            !tabs.reorder(0, 2),
            "a pinned tab cannot leave the pinned group"
        );
        assert!(tabs.set_pinned(ids[2], false));
        assert_eq!(tabs.order(), vec![ids[0], ids[1], ids[2]]);
    }

    #[test]
    fn reordering_changes_the_saved_order() {
        let mut tabs = loaded_tabs();
        let ids = tabs.order();
        assert!(tabs.reorder(0, 2));
        assert_eq!(tabs.order(), vec![ids[1], ids[2], ids[0]]);
        assert!(!tabs.reorder(0, 99));
    }

    #[test]
    fn a_tab_starts_a_new_generation_for_each_read() {
        let mut tabs = loaded_tabs();
        let tab = tabs.active_tab_mut().unwrap();
        let first = tab.begin_read();
        let second = tab.begin_read();
        assert!(second > first);
    }

    #[test]
    fn a_point_keeps_the_file_and_line_of_a_visit() {
        let path =
            RepoPath::parse(Path::new("src/ui/viewer.rs").to_str().unwrap().as_bytes()).unwrap();
        let point = ViewPoint {
            request: ViewRequest::Unstaged,
            file: Some(path.clone()),
            mode: SourceMode::File,
            side: VersionSide::New,
            line: 7,
            line_file: None,
        };
        assert_eq!(point.file.as_ref(), Some(&path));
        assert_eq!(point.request, ViewRequest::Unstaged);
    }
}
