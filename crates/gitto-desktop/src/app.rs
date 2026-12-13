//! Window state: registrations, tabs, panes, settings, overlays and the
//! background reads that feed them.
//!
//! The view only draws this state. Commands are applied here, after which the
//! view runs again; Git and file reading happen on the worker
//! (`docs/architecture.md:34-53`).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gitto_core::browse::search::{SearchRequest, SearchResults, SearchScope};
use gitto_core::browse::tree::{NodeKind, TreeNode};
use gitto_core::{
    ChangeMark, ChangeStatus, CompareMode, CompareSpec, ComparisonKind, Endpoint, FileChange,
    HistoryPage, ReadKey, ReadLimits, ReadStamp, RepoPath, Repository, ViewRequest, WatchEvent,
    WatchOptions, Watcher,
};
use rune::prefs::Prefs;
use rune::{KeyEvent, TextEdit, Tx, Waker};
use rune_kit::code_editor::{CodeLayoutHandle, SourceAnchor};
use rune_kit::diff::{DiffMode, DiffState, FileDiff, LineRange, LineRef, Side};

use crate::ipc::{self, Request, Server};
use crate::load::{
    Backend, LoadedFile, LoadedView, Outcome, ReadContext, Selection, change_id, change_index,
    change_read_key, diff_file,
};
use crate::persist::{
    SessionSnapshot, StoredClosedTab, StoredRead, StoredReads, StoredTab, StoredView, stored_read,
};
use crate::registry::{OpenPlan, Registry, plan_open};
use crate::session::{ConflictSide, Navigation, SourceMode, Tabs, Ticket, VersionSide, ViewPoint};
use crate::settings::{DiffLayout, PaneLayout, Settings};

/// Requests the IPC server queued for the window, and how to wake it.
#[derive(Default)]
pub struct Shared {
    pub requests: Mutex<VecDeque<Request>>,
    pub waker: Mutex<Option<Waker>>,
}

impl Shared {
    pub fn push(&self, request: Request) {
        if let Ok(mut queue) = self.requests.lock() {
            queue.push_back(request);
        }
        if let Some(waker) = self.waker.lock().ok().and_then(|slot| slot.clone()) {
            waker();
        }
    }

    fn drain(&self) -> Vec<Request> {
        self.requests
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
    }
}

type RevisionList = Result<(usize, Vec<(Endpoint, bool)>), String>;

pub struct RevisionPicker {
    pub query: TextEdit,
    pub filter: Option<CompareKind>,
    pub choices: Vec<(Endpoint, bool)>,
    pub hash_len: Option<usize>,
    tab: u64,
    pending: Option<std::sync::mpsc::Receiver<RevisionList>>,
}

impl RevisionPicker {
    pub fn matches(&self) -> impl Iterator<Item = &(Endpoint, bool)> {
        let query = self.query.text.to_lowercase();
        self.choices.iter().filter(move |(end, _)| {
            let kind = if matches!(end, Endpoint::Branch(_)) {
                CompareKind::Branch
            } else {
                CompareKind::Tag
            };
            self.filter.is_none_or(|f| f == kind)
                && endpoint_label(end).to_lowercase().contains(&query)
        })
    }
}

/// The overlay above the panes.
#[derive(Default)]
pub enum Overlay {
    #[default]
    None,
    NewTab {
        query: Box<TextEdit>,
    },
    Revisions(Box<RevisionPicker>),
    Settings,
    /// Two endpoints chosen by hand (`docs/spec.md:49`).
    Compare {
        draft: Box<CompareDraft>,
    },
    /// Search the browsed version's whole content (`docs/spec.md:63`).
    Search,
    /// A repository is open at another working directory (`docs/spec.md:14`).
    ConfirmWorktree {
        tab: u64,
        registration: u64,
        current: PathBuf,
        candidate: PathBuf,
    },
    /// A registered repository could not be found (`docs/spec.md:15`).
    MissingRepository {
        registration: u64,
    },
}

/// Which control chose one endpoint of Compare.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CompareKind {
    #[default]
    Head,
    Branch,
    Tag,
    Commit,
    Index,
    Worktree,
    Empty,
}

/// One side of the Compare overlay.
pub struct CompareSide {
    pub kind: CompareKind,
    /// Branch or tag name, when the kind needs one.
    pub name: TextEdit,
    pub commit: Option<gitto_core::Oid>,
}

impl Default for CompareSide {
    fn default() -> Self {
        Self {
            kind: CompareKind::Head,
            name: TextEdit::default(),
            commit: None,
        }
    }
}

impl From<&Endpoint> for CompareSide {
    fn from(end: &Endpoint) -> Self {
        let mut side = Self::default();
        side.kind = match end {
            Endpoint::Head => CompareKind::Head,
            Endpoint::Branch(name) => {
                side.name.text = name.clone();
                CompareKind::Branch
            }
            Endpoint::Tag(name) => {
                side.name.text = name.clone();
                CompareKind::Tag
            }
            Endpoint::Commit(id) => {
                side.commit = Some(*id);
                CompareKind::Commit
            }
            Endpoint::Index => CompareKind::Index,
            Endpoint::Worktree => CompareKind::Worktree,
            Endpoint::Empty => CompareKind::Empty,
        };
        side
    }
}

impl CompareSide {
    pub(crate) fn endpoint(&self) -> Option<Endpoint> {
        let name = self.name.text.trim().to_owned();
        Some(match self.kind {
            CompareKind::Head => Endpoint::Head,
            CompareKind::Branch if !name.is_empty() => Endpoint::Branch(name),
            CompareKind::Tag if !name.is_empty() => Endpoint::Tag(name),
            CompareKind::Commit => Endpoint::Commit(self.commit?),
            CompareKind::Index => Endpoint::Index,
            CompareKind::Worktree => Endpoint::Worktree,
            CompareKind::Empty => Endpoint::Empty,
            CompareKind::Branch | CompareKind::Tag => return None,
        })
    }

    /// Why this side cannot be used yet, in the user's terms.
    pub fn reason(&self) -> Option<String> {
        match self.kind {
            CompareKind::Branch if self.name.text.trim().is_empty() => {
                Some("Type a branch name".to_owned())
            }
            CompareKind::Tag if self.name.text.trim().is_empty() => {
                Some("Type a tag name".to_owned())
            }
            CompareKind::Commit if self.commit.is_none() => {
                Some("Choose a commit from the list".to_owned())
            }
            _ => None,
        }
    }

    /// Whether the endpoint will resolve to a commit, which the common-ancestor
    /// mode needs (`CompareMode::FromMergeBase`).
    pub fn is_commitish(&self) -> bool {
        matches!(
            self.kind,
            CompareKind::Head | CompareKind::Branch | CompareKind::Tag | CompareKind::Commit
        )
    }

    pub fn label(&self) -> String {
        let name = self.name.text.trim();
        match self.kind {
            CompareKind::Head => "HEAD".to_owned(),
            CompareKind::Branch => format!("Branch {name}"),
            CompareKind::Tag => format!("Tag {name}"),
            CompareKind::Commit => match self.commit {
                Some(oid) => oid.to_hex().chars().take(8).collect(),
                None => "Commit".to_owned(),
            },
            CompareKind::Index => "Index".to_owned(),
            CompareKind::Worktree => "Working Tree".to_owned(),
            CompareKind::Empty => "Empty".to_owned(),
        }
    }
}

/// The Compare overlay's choices before they become a request.
pub struct CompareDraft {
    pub from: CompareSide,
    pub to: CompareSide,
    pub mode: CompareMode,
    pub picker: Option<(bool, RevisionPicker)>,
}

impl Default for CompareDraft {
    fn default() -> Self {
        Self {
            from: CompareSide {
                kind: CompareKind::Head,
                ..CompareSide::default()
            },
            to: CompareSide {
                kind: CompareKind::Worktree,
                ..CompareSide::default()
            },
            picker: None,
            mode: CompareMode::Direct,
        }
    }
}

impl CompareDraft {
    /// The request this draft makes, or the reason it cannot be made.
    pub fn request(&self) -> Result<CompareSpec, String> {
        let from = self
            .from
            .endpoint()
            .ok_or_else(|| self.from.reason().unwrap_or_default())?;
        let to = self
            .to
            .endpoint()
            .ok_or_else(|| self.to.reason().unwrap_or_default())?;
        if self.mode == CompareMode::FromMergeBase
            && !(self.from.is_commitish() && self.to.is_commitish())
        {
            return Err(gitto_core::ResolveError::MergeBaseRequiresCommits.to_string());
        }
        Ok(CompareSpec {
            from,
            to,
            mode: self.mode,
        })
    }
}

/// Seconds an info toast stays up before it dismisses itself.
pub const INFO_TOAST_SECS: f64 = 4.0;
/// Seconds an error toast stays up before it dismisses itself. Errors get
/// longer so they stay readable; they still auto-dismiss.
pub const ERROR_TOAST_SECS: f64 = 8.0;

/// How a toast is styled: errors in the deletion colour, infos neutral.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastSeverity {
    Info,
    Error,
}

/// One transient message shown as a toast. `expires_at` is on the frame
/// clock (`poll`'s seconds since start); the toast leaves when the clock
/// passes it, or earlier when dismissed by its close button.
pub struct Toast {
    pub id: u64,
    pub severity: ToastSeverity,
    pub text: String,
    pub expires_at: f64,
}

/// One match of the Content pane's find bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindMatch {
    /// Index in the diff model; 0 in the File view.
    pub file: usize,
    pub line: u32,
    /// The match sits on the removed side of the diff.
    pub old_side: bool,
}

/// The in-content find bar (`docs/spec.md:63`, `ui.md`: FindBar はヘッダー下).
#[derive(Default)]
pub struct FindBar {
    pub open: bool,
    pub query: TextEdit,
    pub matches: Vec<FindMatch>,
    pub current: usize,
}

/// The whole-version search and its last results.
#[derive(Default)]
pub struct SearchState {
    pub query: TextEdit,
    pub request: Option<SearchRequest>,
    pub results: Option<SearchResults>,
    pub failure: Option<String>,
}

/// One window command reachable from the keyboard (`ui.md`, "Settings").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    NewTab,
    CloseTab,
    Settings,
    Find,
    Search,
    Back,
    Forward,
    NextChange,
    PreviousChange,
    ToggleDiff,
    Focus,
    NextTab,
    PreviousTab,
    Compare,
    Dismiss,
}

/// One binding and how Settings lists it.
pub struct ShortcutBinding {
    pub shortcut: Shortcut,
    pub chord: rune::Chord,
    /// The chord written for the user, with the platform's modifier names.
    pub keys: &'static str,
    pub label: &'static str,
}

/// The window's keyboard bindings.
///
/// Parts that handle their own keys (the diff's cursor, text fields) see them
/// first, so these never compete with typing.
pub fn shortcut_bindings() -> Vec<ShortcutBinding> {
    [
        (Shortcut::NewTab, "mod+t", "New tab"),
        (Shortcut::CloseTab, "mod+w", "Close tab"),
        (Shortcut::Settings, "mod+comma", "Settings"),
        (Shortcut::Find, "mod+f", "Find in the open content"),
        (
            Shortcut::Search,
            "mod+shift+f",
            "Search the browsed version",
        ),
        (Shortcut::Back, "mod+bracketleft", "Back"),
        (Shortcut::Back, "mod+left", "Back"),
        (Shortcut::Forward, "mod+bracketright", "Forward"),
        (Shortcut::Forward, "mod+right", "Forward"),
        (Shortcut::NextChange, "mod+down", "Next change"),
        (Shortcut::PreviousChange, "mod+up", "Previous change"),
        (Shortcut::ToggleDiff, "mod+d", "Switch Diff and File"),
        (Shortcut::Focus, "mod+shift+m", "Focus mode"),
        (Shortcut::NextTab, "mod+shift+bracketright", "Next tab"),
        (
            Shortcut::PreviousTab,
            "mod+shift+bracketleft",
            "Previous tab",
        ),
        (Shortcut::Compare, "mod+shift+c", "Compare…"),
        (Shortcut::Dismiss, "escape", "Close the overlay or find bar"),
    ]
    .into_iter()
    .filter_map(|(shortcut, keys, label)| {
        rune::Chord::parse(keys).ok().map(|chord| ShortcutBinding {
            shortcut,
            chord,
            keys,
            label,
        })
    })
    .collect()
}

/// One side of an image comparison, as far as it can be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageState {
    /// The version does not contain the path.
    Missing,
    /// A text file with no bytes.
    Empty,
    /// Omitted by a read limit.
    TooLarge { size: u64 },
    /// The version exists but could not be read.
    Unreadable(String),
    /// Binary content in a format the app does not preview.
    Unsupported,
    /// Not a binary image (text shown as a diff instead).
    NotAnImage,
    /// A supported image ready for preview; the decoded handle lives on [`ImagePair`].
    Image,
}

/// Both sides of the image shown in Content.
pub struct ImagePair {
    /// The stamp of the content this pair was decoded from.
    pub stamp: ReadStamp,
    pub old: ImageState,
    pub new: ImageState,
    pub old_image: Option<rune::Image>,
    pub new_image: Option<rune::Image>,
}

/// One tab's loaded data.
#[derive(Default)]
pub struct TabData {
    pub view: Option<LoadedView>,
    pub loading: bool,
    /// This tab's Content pane model, built from its own view (`docs/architecture.md:34`).
    pub diff: DiffState,
    /// Which change each diff file came from, for the Changes follow row.
    pub diff_changes: Vec<usize>,
    /// What this tab's diff was built from.
    pub diff_signature: Option<DiffSignature>,
    /// The conflict version the user chose for this tab (`docs/spec.md:47`).
    pub conflict: Option<ConflictSide>,
    /// A history page after the first is being read.
    pub history_loading: bool,
    diff_loading: bool,
}

impl TabData {
    /// A tab whose first read has already finished.
    pub fn loaded(view: LoadedView) -> TabData {
        TabData {
            view: Some(view),
            ..TabData::default()
        }
    }
}

/// The whole window.
pub struct State {
    pub registry: Registry,
    pub tabs: Tabs,
    pub layout: PaneLayout,
    pub settings: Settings,
    pub reads: StoredReads,
    pub views: HashMap<u64, TabData>,
    pub history: HashMap<u64, HistoryPage>,
    pub selection: HashMap<u64, Selection>,
    pub folded_changes: BTreeSet<(u64, &'static str, RepoPath)>,
    pub stack_ratio: f32,
    pub expanded: HashMap<u64, BTreeSet<RepoPath>>,
    pub tree_filter: TextEdit,
    pub commit_filter: TextEdit,
    pub commit_for_file: bool,
    /// Transient notices and errors, shown as toasts above the footer.
    pub toasts: Vec<Toast>,
    next_toast: u64,
    /// The frame clock: seconds since start, as last reported by `poll`.
    clock: f64,
    waker: Option<Waker>,
    pub overlay: Overlay,
    pub settings_category: usize,
    /// The model used while no tab is open.
    empty_diff: DiffState,
    /// The change row the visible diff file maps to, per tab.
    pub visible_change: HashMap<u64, usize>,
    /// The Changes list should scroll to the visible diff's row.
    follow_change: bool,
    /// The File view's layout handle, for restoring a line after a load or wrap toggle.
    pub code_layout: CodeLayoutHandle,
    /// The Content pane's find bar.
    pub find: FindBar,
    find_query: String,
    /// The whole-version search, kept per tab (`docs/architecture.md:34`).
    pub searches: HashMap<u64, SearchState>,
    empty_search: SearchState,
    /// Decoded before/after images of the selected file.
    pub images: HashMap<u64, ImagePair>,
    pub image_cache: Option<rune::ImageCache>,
    /// The Content pane must be laid out again on the next poll: a settings
    /// change (wrap, diff layout) or a mode switch rebuilds it with the new
    /// mode and puts the reading position back.
    pending_restore: bool,
    /// The File view's anchor captured before a wrap toggle, restored once the
    /// new layout settles (`docs/spec.md:84`).
    pending_anchor: Option<SourceAnchor>,
    anchor_wait: u8,
    /// Where the last rebuild intended to put the reading position.
    pub(crate) restore_target: Option<RestoreTarget>,
    /// The File view was asked for a whole comparison before its view loaded.
    pending_file_selection: bool,
    /// The rebuilt diff's first visible rows have not been marked read yet.
    mark_visible_now: bool,
    /// The displayed view came from an explicit selection or open, so rows on
    /// screen may be marked read (`docs/spec.md:67-70`). A watcher refresh or a
    /// tab-return recheck clears it until the user selects again.
    pub(crate) mark_reads: bool,
    /// The next loaded view marks the rows it shows.
    mark_on_load: bool,
    /// The window's keyboard bindings, also listed in Settings.
    pub shortcuts: Vec<ShortcutBinding>,
    pub drag: rune_kit::shell::TabDragState,
    pub tab_context: Option<(u64, rune::PointerPress)>,
    /// The File Tree row the context menu is open for, with the worktree root
    /// captured when it opened, so the absolute copy does not depend on the
    /// tab still being active when an item is chosen.
    pub tree_context: Option<(RepoPath, PathBuf, rune::PointerPress)>,
    /// The Commits row the context menu is open for, carrying its full OID
    /// hex captured when it opened (never the truncated display form).
    pub commit_context: Option<(String, rune::PointerPress)>,
    pub window_width: f32,
    pub want_folder_pick: bool,
    pub relocate: Option<u64>,
    pub shared: Arc<Shared>,
    pub server: Option<Server>,
    pub watcher: Option<(Watcher, std::sync::mpsc::Receiver<WatchEvent>)>,
    pub watch_registration: Option<u64>,
    /// The working directory the running watcher watches.
    pub watch_worktree: Option<PathBuf>,
    /// The last point of every closed tab, restored on reopen (`docs/spec.md:12`).
    pub closed_points: HashMap<u64, StoredClosedTab>,
    pub backend: Backend,
    prefs: Prefs,
    limits: ReadLimits,
    dropped_frames: u64,
    /// When the session was first marked as needing a save. Positions move
    /// every frame while the user reads, so the write is deferred.
    session_dirty: Option<Instant>,
    /// When the read records were first marked as needing a save.
    reads_dirty: Option<Instant>,
    /// The pane rows the last frame built, with the state they came from.
    derived: RefCell<DerivedRows>,
    /// The window's one toast timer, started by the first toast.
    toast_timer: Option<std::sync::mpsc::Sender<Instant>>,
}

impl State {
    /// Loads settings, the registry and the session. `server` is the running
    /// IPC endpoint, if this instance owns it.
    pub fn new(prefs: Prefs, shared: Arc<Shared>, server: Option<Server>) -> State {
        let settings = Settings::load(&prefs);
        let registry: Registry = prefs.get(crate::persist::REGISTRY_KEY).unwrap_or_default();
        let reads = StoredReads::load(&prefs);
        let snapshot = SessionSnapshot::load(&prefs);
        let mut layout = snapshot.layout;
        if layout.files <= 0.0 && layout.changes <= 0.0 {
            layout = PaneLayout::default();
        }
        let mut state = State {
            registry,
            tabs: Tabs::default(),
            layout,
            settings,
            reads,
            views: HashMap::new(),
            history: HashMap::new(),
            selection: HashMap::new(),
            expanded: HashMap::new(),
            folded_changes: BTreeSet::new(),
            stack_ratio: 0.5,
            tree_filter: TextEdit::default(),
            commit_filter: TextEdit::default(),
            commit_for_file: false,
            toasts: Vec::new(),
            next_toast: 1,
            clock: 0.0,
            waker: None,
            overlay: Overlay::None,
            settings_category: 0,
            empty_diff: DiffState::default(),
            visible_change: HashMap::new(),
            follow_change: false,
            code_layout: CodeLayoutHandle::new(),
            find: FindBar::default(),
            find_query: String::new(),
            searches: HashMap::new(),
            empty_search: SearchState::default(),
            images: HashMap::new(),
            image_cache: None,
            pending_restore: false,
            pending_anchor: None,
            anchor_wait: 0,
            restore_target: None,
            pending_file_selection: false,
            mark_visible_now: false,
            mark_reads: false,
            mark_on_load: false,
            shortcuts: shortcut_bindings(),
            drag: Default::default(),
            tab_context: None,
            tree_context: None,
            commit_context: None,
            window_width: 1470.0,
            want_folder_pick: false,
            relocate: None,
            shared,
            server,
            watcher: None,
            watch_registration: None,
            watch_worktree: None,
            closed_points: HashMap::new(),
            backend: Backend::new(),
            prefs,
            limits: ReadLimits::default(),
            dropped_frames: 0,
            session_dirty: None,
            reads_dirty: None,
            derived: RefCell::new(DerivedRows::default()),
            toast_timer: None,
        };
        state.closed_points = snapshot
            .closed
            .iter()
            .map(|closed| (closed.registration, closed.clone()))
            .collect();
        state.restore(snapshot);
        state
    }

    /// Gives the background readers and the IPC queue a waker.
    pub fn setup(&mut self, waker: Waker) {
        self.waker = Some(waker.clone());
        self.backend.set_waker(waker.clone());
        self.image_cache = Some(rune::ImageCache::new(waker.clone()));
        if let Ok(mut slot) = self.shared.waker.lock() {
            *slot = Some(waker);
        }
    }

    // ----- toasts ---------------------------------------------------------------

    /// Shows an info notice as a toast.
    pub fn notify_info(&mut self, text: impl Into<String>) {
        self.push_toast(ToastSeverity::Info, text.into());
    }

    /// Shows an error as a toast.
    pub fn notify_error(&mut self, text: impl Into<String>) {
        self.push_toast(ToastSeverity::Error, text.into());
    }

    fn push_toast(&mut self, severity: ToastSeverity, text: String) {
        let secs = match severity {
            ToastSeverity::Info => INFO_TOAST_SECS,
            ToastSeverity::Error => ERROR_TOAST_SECS,
        };
        // The footer held one message, so the same notice repeated (a
        // watcher reload failing the same way) must not stack copies:
        // refresh the live one's deadline instead.
        if let Some(existing) = self
            .toasts
            .iter_mut()
            .find(|toast| toast.severity == severity && toast.text == text)
        {
            existing.expires_at = self.clock + secs;
        } else {
            let id = self.next_toast;
            self.next_toast += 1;
            self.toasts.push(Toast {
                id,
                severity,
                text,
                expires_at: self.clock + secs,
            });
        }
        self.schedule_toast_wake();
    }

    /// Removes one toast (its close button); expiry is handled by `poll`.
    pub fn dismiss_toast(&mut self, id: u64) {
        self.toasts.retain(|toast| toast.id != id);
        // The timer fired for the earliest notice: the rest need it again.
        self.schedule_toast_wake();
    }

    /// Drops every toast whose deadline the frame clock has passed.
    fn expire_toasts(&mut self) -> bool {
        let before = self.toasts.len();
        let clock = self.clock;
        self.toasts.retain(|toast| toast.expires_at > clock);
        self.toasts.len() != before
    }

    /// Wakes the window when the earliest toast expires, so an idle window
    /// still dismisses it on time; `poll` then removes it.
    ///
    /// One timer thread serves the window and is re-armed by every notice, so
    /// a burst of toasts no longer spawns a sleeping thread each.
    fn schedule_toast_wake(&mut self) {
        let Some(waker) = self.waker.clone() else {
            return;
        };
        let Some(wait) = self
            .toasts
            .iter()
            .map(|toast| toast.expires_at - self.clock)
            .reduce(f64::min)
        else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs_f64(wait.max(0.0));
        if let Some(timer) = self.toast_timer.take()
            && timer.send(deadline).is_ok()
        {
            self.toast_timer = Some(timer);
            return;
        }
        // No timer yet (or its thread is gone): start one.
        let timer = start_toast_timer(waker);
        let _ = timer.send(deadline);
        self.toast_timer = Some(timer);
    }

    /// Applies background answers and queued requests before input routes.
    pub fn poll(&mut self, seconds: f64, tx: &mut Tx) -> bool {
        self.clock = seconds;
        self.flush_persistence();
        let mut changed = false;
        if self.expire_toasts() {
            changed = true;
            // The timer fired for the notice that just went; the rest need it
            // armed again.
            self.schedule_toast_wake();
        }
        for request in self.shared.drain() {
            match request {
                // A fresh activation clears stale info notices, as the
                // footer message slot was cleared; errors stay until expiry.
                Request::Activate => {
                    self.toasts
                        .retain(|toast| toast.severity != ToastSeverity::Info);
                    self.schedule_toast_wake();
                }
                Request::Open(path) => {
                    self.open_path(&path);
                    changed = true;
                }
            }
        }
        let picker = match &mut self.overlay {
            Overlay::Revisions(picker) => Some(picker.as_mut()),
            Overlay::Compare { draft } => draft.picker.as_mut().map(|(_, picker)| picker),
            _ => None,
        };
        if let Some(picker) = picker {
            if Some(picker.tab) != self.tabs.active() {
                self.close_overlay();
                changed = true;
            } else if let Some(rx) = &picker.pending {
                use std::sync::mpsc::TryRecvError;
                match rx.try_recv() {
                    Ok(Ok((len, choices))) => {
                        picker.hash_len = Some(len);
                        picker.choices = choices;
                        picker.pending = None;
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => {}
                    result => {
                        let message = match result {
                            Ok(Err(e)) => e,
                            _ => "Revision reader disconnected".into(),
                        };
                        self.close_overlay();
                        self.notify_error(message);
                        changed = true;
                    }
                }
            }
        }
        if self.want_folder_pick {
            self.want_folder_pick = false;
            self.pick_folder(tx);
            changed = true;
        }
        for outcome in self.backend.take() {
            if self.apply(outcome, tx) {
                changed = true;
            }
        }
        if let Some((_, rx)) = &self.watcher {
            let events: Vec<WatchEvent> = rx.try_iter().collect();
            if !events.is_empty()
                && let Some(tab) = self.tabs.active_tab()
                && events
                    .iter()
                    .any(|event| watch_matters(event, &tab.point().request))
            {
                let id = tab.id;
                self.reload(id);
                changed = true;
            }
        }
        if self.find.open && self.find.query.text != self.find_query {
            self.find_query = self.find.query.text.clone();
            self.recompute_find();
            changed = true;
        }
        if self.pending_restore {
            self.pending_restore = false;
            if let Some(tab) = self.tabs.active() {
                self.rebuild_content(tab, Some(tx));
            }
        }
        if self.mark_visible_now {
            let range = self.active_diff().visible_rows();
            if range.start < range.end {
                self.mark_visible_now = false;
                changed |= self.mark_visible_diff(range);
            }
        }
        if self.pending_file_selection {
            let tab_id = self.tabs.active();
            if let Some(tab_id) = tab_id
                && self.tabs.get(tab_id).map(|tab| tab.point().mode) == Some(SourceMode::File)
            {
                let target = self.active_view().and_then(|view| {
                    let change = self
                        .visible_change
                        .get(&tab_id)
                        .copied()
                        .unwrap_or(0)
                        .min(view.changes.changes.len().saturating_sub(1));
                    view.changes.changes.get(change).and_then(|change| {
                        let path = change
                            .new_path
                            .clone()
                            .or_else(|| change.old_path.clone())?;
                        Some((change_id(&view.comparison, change), path))
                    })
                });
                self.pending_file_selection = false;
                if let Some((change, path)) = target {
                    self.selection.insert(tab_id, Selection::Change(change));
                    if let Some(tab) = self.tabs.get_mut(tab_id) {
                        let mut next = tab.point().clone();
                        next.file = Some(path);
                        tab.navigation.update_current(next);
                    }
                    self.reload_explicit(tab_id);
                    changed = true;
                }
            } else if tab_id.is_none() {
                self.pending_file_selection = false;
            }
        }
        if self.pending_anchor.is_some() {
            if let Some(mode) = self.tabs.active_tab().map(|tab| tab.point().mode)
                && mode == SourceMode::File
            {
                if self.anchor_wait > 0 {
                    self.anchor_wait -= 1;
                } else if let Some(anchor) = self.pending_anchor
                    && self.code_layout.snapshot().is_some()
                {
                    self.code_layout.scroll_to_anchor(tx, "file-body", anchor);
                    self.pending_anchor = None;
                }
            } else {
                self.pending_anchor = None;
            }
        }
        if self.follow_change {
            self.follow_change = false;
            if let Some(id) = self.tabs.active()
                && let Some(change) = self.visible_change.get(&id).copied()
                && let Some(row) = self.change_items().iter().position(
                    |item| matches!(item, ChangeItem::Change { index, .. } if *index == change),
                )
            {
                // Keep the Changes current row in view without touching history.
                tx.scroll_to_instant("changes-list", 0.0, row as f32 * 30.0);
            }
        }
        if let Some(mode) = self.tabs.active_tab().map(|tab| tab.point().mode)
            && mode == SourceMode::File
            && let Some(anchor) = self.code_layout.read_anchor()
        {
            self.note_line(anchor.line as u32 + 1);
        }
        if changed {
            tx.request_poll();
        }
        changed
    }

    fn apply(&mut self, outcome: Outcome, tx: &mut Tx) -> bool {
        match outcome {
            Outcome::DiffPage {
                ticket,
                offset,
                result,
            } => {
                if self.tabs.active() != Some(ticket.tab)
                    || self
                        .tabs
                        .get(ticket.tab)
                        .is_none_or(|tab| tab.generation != ticket.generation)
                    || self.selection.contains_key(&ticket.tab)
                {
                    return false;
                }
                let Some(data) = self.views.get_mut(&ticket.tab) else {
                    return false;
                };
                let Some(view) = data.view.as_mut() else {
                    return false;
                };
                if !data.diff_loading || view.files.len() + view.file_failures.len() != offset {
                    return false;
                }
                data.diff_loading = false;
                let page = match result {
                    Ok(page) => page,
                    Err(error) => {
                        self.notify_error(error);
                        return true;
                    }
                };
                // A working file can change between the initial stamp check
                // and the user scrolling to this page.
                let tab = self.tabs.get(ticket.tab).unwrap();
                for (index, file) in &page.files {
                    view.read_rows[*index] = tab.reads.is_read(&file.key, &file.stamp);
                }
                for (index, _) in &page.failures {
                    view.read_rows[*index] = false;
                }
                let empty = page.files.is_empty();
                data.diff_changes
                    .extend(page.files.iter().map(|(index, _)| *index));
                view.files.extend(page.files);
                view.file_failures.extend(page.failures);
                if !empty {
                    append_diffs(&mut data.diff, page.prepared);
                } else {
                    self.request_more_diff();
                }
                if self.find.open {
                    self.recompute_find();
                }
                true
            }
            Outcome::View { ticket, result } => {
                let Some(tab) = self.tabs.get(ticket.tab) else {
                    return false;
                };
                if tab.generation != ticket.generation || self.tabs.active() != Some(ticket.tab) {
                    // An answer for an older request or a sleeping tab: drop it.
                    self.dropped_frames += 1;
                    return false;
                }
                let data = self.views.entry(ticket.tab).or_default();
                data.loading = false;
                match result {
                    Ok(view) => {
                        let view = *view;
                        for (key, stamp) in &view.records {
                            if let Some(tab) = self.tabs.get_mut(ticket.tab) {
                                tab.reads.mark(key.clone(), stamp.clone());
                            }
                        }
                        data.diff_loading = false;
                        data.view = Some(view);
                        if let Some(tab) = self.tabs.get_mut(ticket.tab) {
                            tab.failure = None;
                        }
                        let mode = self
                            .tabs
                            .get(ticket.tab)
                            .map(|tab| tab.point().mode)
                            .unwrap_or(SourceMode::File);
                        if mode == SourceMode::File && self.mark_reads {
                            self.request_full_text_reads(ticket.tab);
                        }
                        self.rebuild_content(ticket.tab, Some(tx));
                        if self.active_diff().files().is_empty() {
                            self.request_more_diff();
                        }
                        self.load_images(ticket.tab);
                        self.mark_reads_dirty();
                    }
                    Err(error) => {
                        if let Some(tab) = self.tabs.get_mut(ticket.tab) {
                            tab.failure = Some(error.clone());
                        }
                        // A failed read never marks what it could not show
                        // (`docs/spec.md:67-70`).
                        self.mark_reads = false;
                        self.mark_on_load = false;
                        self.notify_error(error);
                    }
                }
                true
            }
            Outcome::File {
                ticket,
                selection,
                result,
            } => {
                let Some(tab) = self.tabs.get(ticket.tab) else {
                    return false;
                };
                if tab.generation != ticket.generation || self.tabs.active() != Some(ticket.tab) {
                    // An answer for an older selection or a sleeping tab
                    // (`docs/architecture.md:51`).
                    self.dropped_frames += 1;
                    return false;
                }
                let mode = tab.point().mode;
                // Only a selection the user made may turn rows read
                // (`docs/spec.md:67-70`).
                let explicit = self.mark_reads;
                match result {
                    Ok(file) => {
                        let file = *file;
                        let key = file.key.clone();
                        let stamp = file.stamp.clone();
                        let index = self.change_index_of(ticket.tab, &selection);
                        let Some(view) = self
                            .views
                            .get_mut(&ticket.tab)
                            .and_then(|data| data.view.as_mut())
                        else {
                            return false;
                        };
                        view.file = Some(file);
                        view.file_error = None;
                        // The view now shows one file: the whole comparison's
                        // copies belong to the previous selection.
                        view.files.clear();
                        view.file_failures.clear();
                        if explicit
                            && mode == SourceMode::Diff
                            && let Some(read) =
                                index.and_then(|index| view.read_rows.get_mut(index))
                        {
                            *read = true;
                        }
                        if explicit && mode == SourceMode::Diff {
                            if let Some(tab) = self.tabs.get_mut(ticket.tab) {
                                tab.reads.mark(key, stamp);
                            }
                            self.persist_reads();
                        } else if explicit && mode == SourceMode::File {
                            // Showing a working file whole marks the version on
                            // disk read (`docs/spec.md:68`).
                            self.request_full_text_reads(ticket.tab);
                        }
                        self.rebuild_content(ticket.tab, Some(tx));
                        self.load_images(ticket.tab);
                    }
                    Err(error) => {
                        if let Some(view) = self
                            .views
                            .get_mut(&ticket.tab)
                            .and_then(|data| data.view.as_mut())
                        {
                            view.file = None;
                            view.file_error = Some(error.clone());
                            view.files.clear();
                            view.file_failures.clear();
                        }
                        // A failed read never marks what it could not show
                        // (`docs/spec.md:67-70`).
                        self.mark_reads = false;
                        self.mark_on_load = false;
                        self.notify_error(error);
                    }
                }
                true
            }
            Outcome::History {
                ticket,
                request,
                result,
            } => {
                let Some(tab) = self.tabs.get(ticket.tab) else {
                    return false;
                };
                if tab.generation != ticket.generation || self.tabs.active() != Some(ticket.tab) {
                    return false;
                }
                self.apply_history(ticket.tab, &request, result);
                true
            }
            Outcome::Search {
                ticket,
                request,
                result,
            } => self.apply_search(ticket, request, result),
            Outcome::FullTextReads { ticket, result } => {
                if self.tabs.active() != Some(ticket.tab) {
                    return false;
                }
                let Some(tab) = self.tabs.get(ticket.tab) else {
                    return false;
                };
                if tab.generation != ticket.generation {
                    return false;
                }
                let registration = tab.registration;
                let worktree = tab.worktree.clone();
                let mut failure = None;
                let mut keys = HashSet::new();
                match result {
                    Ok(records) => {
                        keys.extend(records.iter().map(|(key, _)| key.clone()));
                        let Some(tab) = self.tabs.get_mut(ticket.tab) else {
                            return false;
                        };
                        for (key, stamp) in records {
                            tab.reads.mark(key, stamp);
                        }
                    }
                    Err(error) => {
                        // A failed read never marks what it could not show
                        // (`docs/spec.md:67-70`).
                        failure = Some(error);
                    }
                }
                if let Some(error) = failure {
                    self.notify_error(error);
                }
                if let Some(view) = self
                    .views
                    .get_mut(&ticket.tab)
                    .and_then(|data| data.view.as_mut())
                {
                    for (index, change) in view.changes.changes.iter().enumerate() {
                        let key =
                            change_read_key(registration, &worktree, &view.comparison, change);
                        if keys.contains(&key)
                            && let Some(read) = view.read_rows.get_mut(index)
                        {
                            *read = true;
                        }
                    }
                }
                self.mark_reads_dirty();
                true
            }
        }
    }

    /// Keeps a finished search only when it still belongs to the selected tab
    /// and to the request that tab is waiting for (`docs/architecture.md:51`).
    fn apply_search(
        &mut self,
        ticket: Ticket,
        request: SearchRequest,
        result: Result<SearchResults, String>,
    ) -> bool {
        let Some(tab) = self.tabs.get(ticket.tab) else {
            return false;
        };
        if tab.generation != ticket.generation || self.tabs.active() != Some(ticket.tab) {
            return false;
        }
        if self
            .searches
            .get(&ticket.tab)
            .and_then(|search| search.request.as_ref())
            != Some(&request)
        {
            return false;
        }
        // Landing the outcome ends the pending state, so the Searching…
        // indicator leaves with this commit, superseded by its toast.
        let (text, is_error) = match &result {
            Ok(results) => (format!("{} matches", results.hits.len()), false),
            Err(error) => (error.clone(), true),
        };
        {
            let Some(search) = self.searches.get_mut(&ticket.tab) else {
                return false;
            };
            match result {
                Ok(results) => {
                    search.results = Some(results);
                    search.failure = None;
                }
                Err(error) => {
                    search.failure = Some(error);
                }
            }
        }
        if is_error {
            self.notify_error(text);
        } else {
            self.notify_info(text);
        }
        true
    }

    /// Replaces the history of offset 0 and appends later pages
    /// (`docs/spec.md:74`).
    fn apply_history(
        &mut self,
        tab: u64,
        request: &gitto_core::HistoryRequest,
        result: Result<HistoryPage, String>,
    ) {
        if let Some(data) = self.views.get_mut(&tab) {
            data.history_loading = false;
        }
        match result {
            Ok(page) if request.offset == 0 => {
                self.history.insert(tab, page);
            }
            Ok(page) => {
                let entry = self.history.entry(tab).or_insert(HistoryPage {
                    commits: Vec::new(),
                    next_offset: None,
                    total: 0,
                });
                entry.commits.extend(page.commits);
                entry.next_offset = page.next_offset;
                entry.total = page.total;
            }
            Err(error) => {
                self.notify_error(error);
            }
        }
    }

    // ----- images ---------------------------------------------------------------

    /// Decodes the selected file's binary sides for the image comparison
    /// (`docs/spec.md:59`).
    pub(crate) fn load_images(&mut self, tab_id: u64) {
        let Some(file) = self
            .views
            .get(&tab_id)
            .and_then(|data| data.view.as_ref())
            .and_then(|view| view.file.as_ref())
        else {
            self.images.remove(&tab_id);
            return;
        };
        // The stamp decides a cache hit before anything is cloned out of the
        // loaded file: a frame that shows the same sides does no work at all.
        let stamp = file.stamp.clone();
        if self
            .images
            .get(&tab_id)
            .is_some_and(|pair| pair.stamp == stamp)
        {
            return;
        }
        let old_path = file.view.old.version.path().display();
        let new_path = file.view.new.version.path().display();
        let old = image_state(&old_path, &file.view.old.state);
        let new = image_state(&new_path, &file.view.new.state);
        let mut pair = ImagePair {
            stamp,
            old,
            new,
            old_image: None,
            new_image: None,
        };
        if let Some(cache) = &self.image_cache {
            if matches!(pair.old, ImageState::Image)
                && let gitto_core::ContentState::Binary {
                    full: Some(bytes), ..
                } = &file.view.old.state
            {
                pair.old_image = Some(cache.load(bytes.clone()));
            }
            if matches!(pair.new, ImageState::Image)
                && let gitto_core::ContentState::Binary {
                    full: Some(bytes), ..
                } = &file.view.new.state
            {
                pair.new_image = Some(cache.load(bytes.clone()));
            }
        }
        self.images.insert(tab_id, pair);
    }

    /// The images of the active tab's selected file, if it was read.
    pub fn active_image_pair(&self) -> Option<&ImagePair> {
        self.images.get(&self.tabs.active()?)
    }

    // ----- opening repositories -------------------------------------------------

    /// Opens a directory: the closest repository containing it.
    pub fn open_path(&mut self, path: &Path) {
        match Repository::discover(path) {
            Ok(repo) => {
                let open_tab =
                    self.registry
                        .find_repository(repo.id().as_path())
                        .and_then(|entry| {
                            self.tabs
                                .tab_of_registration(entry.id)
                                .map(|tab| (tab.id, tab.worktree.clone()))
                        });
                let plan = plan_open(
                    &self.registry,
                    open_tab,
                    repo.id().as_path(),
                    repo.worktree(),
                );
                self.apply_plan(plan);
            }
            Err(error) => {
                // A registration that pointed here keeps its place with a way out.
                if let Some(entry) = self
                    .registry
                    .entries()
                    .iter()
                    .find(|entry| path.starts_with(&entry.worktree) || entry.worktree == path)
                    .map(|entry| entry.id)
                {
                    self.overlay = Overlay::MissingRepository {
                        registration: entry,
                    };
                } else {
                    self.notify_error(error.to_string());
                }
            }
        }
    }

    fn apply_plan(&mut self, plan: OpenPlan) {
        let now = now_seconds();
        match plan {
            OpenPlan::Create {
                repository,
                worktree,
            } => {
                let (registration, _) = self.registry.register(&repository, &worktree, now);
                self.open_tab(registration, worktree, None);
                self.persist_all();
            }
            OpenPlan::Reopen {
                registration,
                worktree,
            } => {
                self.registry.set_worktree(registration, &worktree, now);
                let restored = self.stored_tab(registration, &worktree);
                self.open_tab(registration, worktree, restored);
                self.persist_all();
            }
            OpenPlan::Focus { tab } => self.activate_tab(tab),
            OpenPlan::SwitchWorktree {
                tab,
                registration,
                current,
                candidate,
            } => {
                self.overlay = Overlay::ConfirmWorktree {
                    tab,
                    registration,
                    current,
                    candidate,
                };
            }
        }
    }

    /// The point a closed tab left behind, when it was closed at this working
    /// directory (`docs/spec.md:12`).
    fn stored_tab(&self, registration: u64, worktree: &Path) -> Option<StoredTab> {
        let closed = self.closed_points.get(&registration)?;
        if closed.worktree != worktree {
            return None;
        }
        Some(StoredTab {
            registration,
            worktree: closed.worktree.clone(),
            title: String::new(),
            pinned: false,
            order: 0,
            view: closed.view.clone(),
            file: closed.file.clone(),
            mode: closed.mode,
            side: closed.side,
            line: closed.line,
            line_file: closed.line_file.clone(),
        })
    }

    fn open_tab(&mut self, registration: u64, worktree: PathBuf, restored: Option<StoredTab>) {
        let name = self
            .registry
            .get(registration)
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| "repository".to_owned());
        let point = match restored {
            Some(stored) => {
                let request = stored.view.to_core().unwrap_or(ViewRequest::WorkingTree);
                let file = stored
                    .file
                    .and_then(|path| RepoPath::parse(path.as_bytes()).ok());
                ViewPoint {
                    request,
                    file,
                    mode: stored.mode.unwrap_or(SourceMode::File),
                    side: stored.side,
                    line: stored.line.max(1),
                    line_file: stored
                        .line_file
                        .and_then(|path| RepoPath::parse(path.as_bytes()).ok()),
                }
            }
            None => ViewPoint::file(ViewRequest::WorkingTree),
        };
        let id = self.tabs.open(registration, worktree, name, point.clone());
        self.closed_points.remove(&registration);
        self.tabs.activate(id);
        self.evict_dormant_tabs();
        self.backend.set_active_tab(Some(id));
        if let Some(file) = point.file.clone() {
            self.selection.insert(id, Selection::Path(file));
        }
        self.start_watch(registration);
        self.reload_explicit(id);
    }

    /// Re-reads a tab's current point. Bumps the generation so older answers
    /// are dropped.
    pub fn reload(&mut self, tab_id: u64) {
        self.reload_for(tab_id, false);
    }

    /// Re-reads after the user explicitly chose what to show: the rows it
    /// displays may become read.
    pub(crate) fn reload_explicit(&mut self, tab_id: u64) {
        self.reload_for(tab_id, true);
    }

    fn reload_for(&mut self, tab_id: u64, mark_reads: bool) {
        // A sleeping tab keeps what it shows; only the selected tab reads.
        if self.tabs.active() != Some(tab_id) {
            return;
        }
        self.mark_reads = mark_reads;
        self.mark_on_load = mark_reads;
        let Some(tab) = self.tabs.get_mut(tab_id) else {
            return;
        };
        let generation = tab.begin_read();
        let worktree = tab.worktree.clone();
        let registration = tab.registration;
        let point = tab.point().clone();
        match &point.request {
            ViewRequest::Revision(end) => tab.history_from = end.clone(),
            ViewRequest::WorkingTree => tab.history_from = Endpoint::Head,
            _ => {}
        }
        let selection = self.selection.get(&tab_id).cloned();
        let stored = self.stored_records(registration);
        let conflict = self.views.get(&tab_id).and_then(|data| data.conflict);
        self.views.entry(tab_id).or_default().loading = true;
        self.backend.set_active_tab(Some(tab_id));
        self.backend.request_view(
            Ticket {
                tab: tab_id,
                generation,
            },
            registration,
            &worktree,
            point.request.clone(),
            selection,
            ReadContext {
                anchor: point.line_file.clone(),
                limits: self.limits.clone(),
                stored,
                conflict,
                cancel: gitto_core::CancelToken::new(),
            },
        );
        // A search this tab already ran is re-checked against its own version.
        // The resolved scope is recomputed so an old revision from another
        // working directory is never searched again (`docs/spec.md:63`).
        let request = self.searches.get(&tab_id).and_then(|search| {
            search.request.as_ref().map(|old| SearchRequest {
                scope: self.search_scope_for(tab_id),
                pattern: old.pattern.clone(),
                case_sensitive: old.case_sensitive,
                limit: old.limit,
            })
        });
        if let Some(request) = request {
            if let Some(search) = self.searches.get_mut(&tab_id) {
                search.request = Some(request.clone());
                if search.results.is_some() || search.failure.is_some() {
                    search.results = None;
                    search.failure = None;
                }
            }
            self.backend.request_search(
                Ticket {
                    tab: tab_id,
                    generation,
                },
                &worktree,
                request,
                self.limits.clone(),
            );
        }
        self.request_history(tab_id);
    }

    /// Reads only the selected file of the view a tab already shows.
    ///
    /// Selecting a file used to list every change, rebuild the file tree,
    /// re-walk the read records and re-request the history, although none of
    /// that depends on which file is selected. When the tab already holds the
    /// comparison it is on, a selection reads its own file and leaves the rest
    /// of the view alone (`docs/architecture.md:45`).
    ///
    /// Returns false when there is nothing to keep, so the caller falls back to
    /// a whole-view read.
    fn reload_file_only(&mut self, tab_id: u64, explicit: bool) -> bool {
        if self.tabs.active() != Some(tab_id) {
            return false;
        }
        let Some(selection) = self.selection.get(&tab_id).cloned() else {
            // No selection is the whole comparison: that view must be read.
            return false;
        };
        let Some(tab) = self.tabs.get(tab_id) else {
            return false;
        };
        let point = tab.point().clone();
        let registration = tab.registration;
        let worktree = tab.worktree.clone();
        let Some(data) = self.views.get(&tab_id) else {
            return false;
        };
        let Some(view) = data.view.as_ref() else {
            return false;
        };
        if !comparison_matches(view, &point.request) {
            // The shown view belongs to another comparison: read that one.
            return false;
        }
        let comparison = view.comparison.clone();
        let has_conflicts = view.changes.has_conflicts;
        let change = match &selection {
            Selection::Change(id) => match change_index(&comparison, &view.changes, id) {
                Some(index) => view.changes.changes.get(index).cloned(),
                // The change the selection names is gone; the whole view has
                // to say so.
                None => return false,
            },
            Selection::Path(path) => view
                .changes
                .changes
                .iter()
                .find(|change| {
                    change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
                })
                .cloned(),
        };
        let conflict = data.conflict;
        self.mark_reads = explicit;
        self.mark_on_load = explicit;
        let Some(tab) = self.tabs.get_mut(tab_id) else {
            return false;
        };
        let generation = tab.begin_read();
        self.backend.set_active_tab(Some(tab_id));
        self.backend.request_file(
            Ticket {
                tab: tab_id,
                generation,
            },
            registration,
            &worktree,
            comparison,
            change,
            has_conflicts,
            selection,
            self.limits.clone(),
            conflict,
            // The Content pane builds its diff from the contents
            // (`rune_kit::diff::FileDiff::between_with`), so aligning the lines
            // here would be work nobody reads.
            false,
            gitto_core::CancelToken::new(),
        );
        // A per-file history is the only list a file selection changes; the
        // whole-version list and a running search stay as they are
        // (`docs/spec.md:74`).
        if self.commit_for_file {
            self.request_history(tab_id);
        }
        true
    }

    fn request_history(&mut self, tab_id: u64) {
        self.request_history_page(tab_id, 0);
    }

    /// Reads one page of a tab's history. `offset` 0 is the first page; later
    /// pages append (`docs/spec.md:74`).
    fn request_history_page(&mut self, tab_id: u64, offset: usize) {
        let Some(tab) = self.tabs.get_mut(tab_id) else {
            return;
        };
        let generation = tab.generation;
        let worktree = tab.worktree.clone();
        let id = tab.id;
        let path = if self.commit_for_file {
            self.selection
                .get(&id)
                .and_then(|selection| match selection {
                    Selection::Path(path) => Some(path.clone()),
                    Selection::Change(change) => {
                        change.new_path.clone().or_else(|| change.old_path.clone())
                    }
                })
        } else {
            None
        };
        // The list keeps the anchor it was opened with; selecting a commit does
        // not re-root it (`docs/spec.md:74`).
        let from = tab.history_from.clone();
        self.backend.request_history(
            Ticket {
                tab: tab_id,
                generation,
            },
            &worktree,
            gitto_core::HistoryRequest {
                from,
                path,
                limit: 100,
                offset,
            },
            self.limits.clone(),
        );
    }

    /// Appends the next hundred commits when the list reached its end
    /// (`docs/spec.md:74`).
    pub fn load_more_history(&mut self) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        let Some(next) = self.history.get(&id).and_then(|page| page.next_offset) else {
            return;
        };
        let Some(data) = self.views.get(&id) else {
            return;
        };
        if data.history_loading {
            return;
        }
        if let Some(data) = self.views.get_mut(&id) {
            data.history_loading = true;
        }
        self.request_history_page(id, next);
    }

    // ----- commands -------------------------------------------------------------

    /// Selects a change row from the Changes pane.
    pub fn select_change(&mut self, index: usize) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let Some((change, path)) = self.active_view().and_then(|view| {
            let change = view.changes.changes.get(index)?;
            let path = change
                .new_path
                .clone()
                .or_else(|| change.old_path.clone())?;
            Some((change_id(&view.comparison, change), path))
        }) else {
            return;
        };
        self.tree_filter = TextEdit::default();
        self.reveal(tab, &path);
        self.selection.insert(tab, Selection::Change(change));
        if let Some(tab) = self.tabs.get_mut(tab) {
            let mut next = ViewPoint::diff(tab.point().request.clone());
            next.file = Some(path);
            if tab.point() != &next {
                tab.navigation.record(next);
            }
        }
        if !self.reload_file_only(tab, true) {
            self.reload_explicit(tab);
        }
        self.persist_session();
    }

    /// Selects a path from the tree or a breadcrumb.
    pub fn select_path(&mut self, path: RepoPath) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        self.selection.insert(tab, Selection::Path(path.clone()));
        self.reveal(tab, &path);
        if let Some(point) = self.tabs.get_mut(tab) {
            let mut next = point.point().clone();
            next.file = Some(path);
            next.mode = SourceMode::File;
            next.side = VersionSide::New;
            next.line_file = None;
            next.line = 1;
            let current = point.point().clone();
            if next != current {
                point.navigation.record(next);
            }
        }
        if !self.reload_file_only(tab, true) {
            self.reload_explicit(tab);
        }
        self.persist_session();
    }

    /// Switches the Content pane between Diff and File.
    pub fn set_mode(&mut self, mode: SourceMode) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        if self.tabs.get(id).map(|tab| tab.point().mode) == Some(mode) {
            return;
        }
        // A deleted line keeps the version it came from (`docs/spec.md:57`).
        let cursor = self.active_diff().cursor();
        let from_old_side = cursor.is_some_and(|cursor| cursor.at.side == Side::Old);
        if let Some(tab) = self.tabs.get_mut(id) {
            let mut next = tab.point().clone();
            next.mode = mode;
            if mode == SourceMode::File {
                next.side = if from_old_side {
                    VersionSide::Old
                } else {
                    VersionSide::New
                };
                if let Some(cursor) = cursor {
                    next.line = cursor.at.line.max(1);
                    next.line_file = None;
                }
            }
            tab.navigation.record(next);
        }
        let tab = self.tabs.active().unwrap();
        // Whether the File view now has a file to show.
        let mut selected = false;
        if mode == SourceMode::File {
            match self.file_target(tab, from_old_side) {
                Some((selection, path, side)) => {
                    self.selection.insert(tab, selection);
                    if let Some(tab_state) = self.tabs.get_mut(tab) {
                        let mut next = tab_state.point().clone();
                        next.file = Some(path.clone());
                        next.side = side;
                        if let Some(cursor) = cursor {
                            next.line = cursor.at.line.max(1);
                            next.line_file = None;
                        }
                        tab_state.navigation.update_current(next.clone());
                    }
                    selected = true;
                }
                None => {
                    if !self.selection.contains_key(&tab) {
                        // The whole view has not loaded yet; pick a file once it has.
                        self.pending_file_selection = true;
                    }
                }
            }
        }
        if self.file_is_loaded(tab) {
            // Everything the pane needs is already read, so the switch is
            // local and waits on no Git call (`docs/architecture.md:45`).
            match mode {
                SourceMode::Diff => {
                    // The retained model still matches its signature, so the
                    // rebuild has to be asked for: the pane scrolls back to the
                    // line it was reading (`docs/spec.md:57`).
                    if let Some(data) = self.views.get_mut(&tab) {
                        data.diff_signature = None;
                    }
                    self.pending_restore = true;
                }
                SourceMode::File => {
                    // Showing a working file whole marks the version on disk
                    // read (`docs/spec.md:68`).
                    if selected {
                        self.request_full_text_reads(tab);
                    }
                    // The model is built when the pane shows it; only where the
                    // File view reads from is restored (`docs/spec.md:57`).
                    self.pending_restore = true;
                }
            }
        } else if !self.reload_file_only(tab, true) {
            self.reload_explicit(tab);
        }
        self.persist_session();
    }

    /// Whether the shown view already holds the file the tab's selection names.
    fn file_is_loaded(&self, tab_id: u64) -> bool {
        let Some(tab) = self.tabs.get(tab_id) else {
            return false;
        };
        let Some(selection) = self.selection.get(&tab_id) else {
            return false;
        };
        let Some(view) = self.views.get(&tab_id).and_then(|data| data.view.as_ref()) else {
            return false;
        };
        if !comparison_matches(view, &tab.point().request) {
            return false;
        }
        let Some(file) = view.file.as_ref() else {
            return false;
        };
        let (old_path, new_path) = match selection {
            Selection::Change(id) => {
                let Some(index) = change_index(&view.comparison, &view.changes, id) else {
                    return false;
                };
                let Some(change) = view.changes.changes.get(index) else {
                    return false;
                };
                (change.old_path.as_ref(), change.new_path.as_ref())
            }
            Selection::Path(path) => match view.changes.changes.iter().find(|change| {
                change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
            }) {
                Some(change) => (change.old_path.as_ref(), change.new_path.as_ref()),
                // A path the comparison does not change is read as both sides.
                None => (Some(path), Some(path)),
            },
        };
        file.key.old_path.as_ref() == old_path && file.key.new_path.as_ref() == new_path
    }

    /// The file and version the File view should show: the diff cursor's line
    /// when it sits on one, else the selected file (`docs/spec.md:57`).
    fn file_target(
        &self,
        tab: u64,
        from_old_side: bool,
    ) -> Option<(Selection, RepoPath, VersionSide)> {
        let view = self.active_view()?;
        if let Some(cursor) = self.active_diff().cursor() {
            let index = if self.active_diff().only().is_some() {
                self.selected_change_index()
            } else {
                self.diff_changes().get(cursor.file).copied()
            };
            if let Some(change) = index.and_then(|index| view.changes.changes.get(index)) {
                let (path, side) = if from_old_side {
                    match change.old_path.clone() {
                        Some(path) => (path, VersionSide::Old),
                        None => (change.new_path.clone()?, VersionSide::New),
                    }
                } else {
                    match change.new_path.clone() {
                        Some(path) => (path, VersionSide::New),
                        None => (change.old_path.clone()?, VersionSide::Old),
                    }
                };
                return Some((
                    Selection::Change(change_id(&view.comparison, change)),
                    path,
                    side,
                ));
            }
        }
        match self.selection.get(&tab) {
            Some(Selection::Path(path)) => Some((
                Selection::Path(path.clone()),
                path.clone(),
                VersionSide::New,
            )),
            Some(Selection::Change(id)) => {
                let index = change_index(&view.comparison, &view.changes, id)?;
                let change = view.changes.changes.get(index)?;
                let (path, side) = match change.new_path.clone() {
                    Some(path) => (path, VersionSide::New),
                    None => (change.old_path.clone()?, VersionSide::Old),
                };
                Some((Selection::Change(id.clone()), path, side))
            }
            None => {
                let index = self
                    .visible_change
                    .get(&tab)
                    .copied()
                    .unwrap_or(0)
                    .min(view.changes.changes.len().saturating_sub(1));
                let change = view.changes.changes.get(index)?;
                let (path, side) = match change.new_path.clone() {
                    Some(path) => (path, VersionSide::New),
                    None => (change.old_path.clone()?, VersionSide::Old),
                };
                Some((
                    Selection::Change(change_id(&view.comparison, change)),
                    path,
                    side,
                ))
            }
        }
    }

    /// Navigates to another comparison in the active tab.
    pub fn navigate(&mut self, request: ViewRequest) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(id) {
            if tab.point().request == request && tab.point().file.is_none() {
                return;
            }
            let mut next = ViewPoint::diff(request.clone());
            if let Some(selection) = self.selection.get(&id) {
                next.file = match selection {
                    Selection::Path(path) => Some(path.clone()),
                    Selection::Change(_) => None,
                };
            }
            if tab.point().mode == SourceMode::File || matches!(request, ViewRequest::Revision(_)) {
                next.mode = SourceMode::File;
            }
            tab.navigation.record(next);
        }
        self.selection.remove(&id);
        // A comparison that cannot be resolved must say so, not keep showing the
        // previous view under the new range.
        if matches!(request, ViewRequest::Compare(_) | ViewRequest::Revision(_)) {
            self.views.remove(&id);
            self.images.remove(&id);
        }
        self.reload_explicit(id);
        self.persist_session();
    }

    pub fn back(&mut self) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        let point = self
            .tabs
            .get_mut(id)
            .and_then(|tab| tab.navigation.back().cloned());
        if let Some(point) = point {
            self.apply_point(id, point);
        }
    }

    pub fn forward(&mut self) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        let point = self
            .tabs
            .get_mut(id)
            .and_then(|tab| tab.navigation.forward().cloned());
        if let Some(point) = point {
            self.apply_point(id, point);
        }
    }

    fn apply_point(&mut self, id: u64, point: ViewPoint) {
        match &point.file {
            Some(path) => {
                self.selection.insert(id, Selection::Path(path.clone()));
                self.reveal(id, path);
            }
            None => {
                self.selection.remove(&id);
            }
        }
        self.reload_explicit(id);
        self.persist_session();
    }

    /// Records the visible line of the Content pane without adding history.
    pub fn note_line(&mut self, line: u32) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(id) else {
            return;
        };
        if tab.point().line == line {
            // A frame that did not move the position writes nothing.
            return;
        }
        let mut next = tab.point().clone();
        next.line = line;
        tab.navigation.update_current(next);
        self.mark_session_dirty();
    }

    /// Closes a tab. The registration stays (`docs/spec.md:19`).
    pub fn close_tab(&mut self, id: u64) {
        if let Some(tab) = self.tabs.get(id) {
            let closed = StoredClosedTab {
                registration: tab.registration,
                worktree: tab.worktree.clone(),
                view: StoredView::from_core(&tab.point().request),
                file: tab.point().file.as_ref().map(RepoPath::display),
                mode: Some(tab.point().mode),
                side: tab.point().side,
                line: tab.point().line,
                line_file: tab.point().line_file.as_ref().map(RepoPath::display),
            };
            self.closed_points.insert(tab.registration, closed);
        }
        self.tabs.close(id);
        self.views.remove(&id);
        self.history.remove(&id);
        self.searches.remove(&id);
        self.selection.remove(&id);
        self.expanded.remove(&id);
        self.folded_changes.retain(|(tab, _, _)| *tab != id);
        self.visible_change.remove(&id);
        self.images.remove(&id);
        self.persist_all();
        if let Some(active) = self.tabs.active() {
            let registration = self.tabs.get(active).map(|tab| tab.registration);
            if let Some(registration) = registration {
                self.start_watch(registration);
            }
            self.backend.set_active_tab(Some(active));
            self.rebuild_content(active, None);
            self.reload(active);
        } else {
            self.stop_watch();
            self.backend.set_active_tab(None);
        }
    }

    pub fn activate_tab(&mut self, id: u64) {
        if self.tabs.active() == Some(id) {
            // Already on screen: no watcher to restart and no read to redo. A
            // tab that is picked again still marks no row read until the user
            // selects (`docs/spec.md:69`).
            self.mark_reads = false;
            self.mark_on_load = false;
            return;
        }
        if !self.tabs.activate(id) {
            return;
        }
        self.evict_dormant_tabs();
        self.backend.set_active_tab(Some(id));
        let registration = self.tabs.get(id).map(|tab| tab.registration);
        if let Some(registration) = registration {
            self.start_watch(registration);
        }
        self.rebuild_content(id, None);
        if self.tabs.active() == Some(id) {
            self.reload(id);
        }
        self.persist_session();
    }

    /// Releases re-fetchable display data for every non-active tab.
    ///
    /// Reading positions, navigation history, selections, expanded folders,
    /// folded change groups, conflict side choices, and search queries stay
    /// intact so returning to a tab restores its exact place on reload.
    fn evict_dormant_tabs(&mut self) {
        let active = self.tabs.active();
        self.views.retain(|id, data| {
            if Some(*id) == active {
                return true;
            }
            data.view = None;
            data.loading = false;
            data.diff = DiffState::default();
            data.diff_changes = Vec::new();
            data.diff_signature = None;
            data.history_loading = false;
            data.conflict.is_some()
        });
        self.history.retain(|id, _| Some(*id) == active);
        self.images.retain(|id, _| Some(*id) == active);
        self.visible_change.retain(|id, _| Some(*id) == active);
        self.searches.retain(|id, search| {
            if Some(*id) == active {
                return true;
            }
            search.request = None;
            search.results = None;
            search.failure = None;
            !search.query.text.is_empty()
        });
    }

    /// Selects the tab of a registration, as the tab strip's string keys address it.
    pub fn activate_registration(&mut self, registration: u64) {
        if let Some(tab) = self.tabs.tab_of_registration(registration) {
            let id = tab.id;
            self.activate_tab(id);
        }
    }

    /// Closes the tab of a registration, from the tab strip.
    pub fn close_registration(&mut self, registration: u64) {
        if let Some(tab) = self.tabs.tab_of_registration(registration) {
            let id = tab.id;
            self.close_tab(id);
        }
    }

    /// Applies a drag reorder from the tab strip and saves the new order
    /// (`docs/spec.md:38`, `docs/spec.md:84`).
    pub fn reorder_tab(&mut self, registration: &str, from: usize, to: usize) {
        let Ok(registration) = registration.parse::<u64>() else {
            return;
        };
        let Some(at) = self
            .tabs
            .entries()
            .iter()
            .position(|tab| tab.registration == registration)
        else {
            return;
        };
        if at != from || !self.tabs.reorder(from, to) {
            return;
        }
        self.persist_session();
    }

    /// Unregisters a repository: its tab and browsing records go, the
    /// repository on disk stays (`docs/spec.md:19`).
    pub fn unregister(&mut self, registration: u64) {
        let active_before = self.tabs.active();
        let tabs: Vec<u64> = self
            .tabs
            .entries()
            .iter()
            .filter(|tab| tab.registration == registration)
            .map(|tab| tab.id)
            .collect();
        for tab in tabs {
            self.tabs.close(tab);
            self.views.remove(&tab);
            self.history.remove(&tab);
            self.searches.remove(&tab);
            self.selection.remove(&tab);
            self.expanded.remove(&tab);
            self.images.remove(&tab);
        }
        self.registry.remove(registration);
        self.reads.forget_registration(registration);
        for tab in self.tabs.entries_mut() {
            tab.reads.forget_registration(registration);
        }
        if self.watch_registration == Some(registration) {
            self.stop_watch();
        }
        self.closed_points.remove(&registration);
        self.backend.set_active_tab(self.tabs.active());
        if self.tabs.active() != active_before {
            match self.tabs.active() {
                Some(active) => {
                    if let Some(registration) = self.tabs.get(active).map(|tab| tab.registration) {
                        self.start_watch(registration);
                    }
                    self.rebuild_content(active, None);
                    self.reload(active);
                }
                None => self.stop_watch(),
            }
        }
        self.persist_all();
    }

    pub fn toggle_pin(&mut self, registration: u64) {
        if let Some(entry) = self.registry.get(registration) {
            let pinned = !entry.pinned;
            self.registry.set_pinned(registration, pinned);
        }
        self.persist_all();
    }

    /// Confirms switching a tab to another working directory.
    pub fn confirm_worktree(&mut self) {
        if let Overlay::ConfirmWorktree {
            tab,
            registration,
            candidate,
            ..
        } = std::mem::take(&mut self.overlay)
        {
            self.registry
                .set_worktree(registration, &candidate, now_seconds());
            if let Some(tab) = self.tabs.get_mut(tab) {
                tab.worktree = candidate.clone();
                tab.navigation = Navigation::new(ViewPoint::file(ViewRequest::WorkingTree));
                tab.reads = Default::default();
            }
            self.selection.remove(&tab);
            self.views.remove(&tab);
            self.images.remove(&tab);
            self.start_watch(registration);
            self.reload_explicit(tab);
            self.persist_all();
        }
    }

    /// Shows the folder picker and opens the chosen directory.
    pub fn pick_folder(&mut self, tx: &mut Tx) {
        tx.open_folder(
            rune::FileDialogOptions {
                title: "Open Repository".to_owned(),
                ..Default::default()
            },
            |state: &mut State, result, tx| match result {
                Ok(Some(path)) => {
                    if state.relocate.is_some() {
                        state.finish_relocate(&path);
                    } else {
                        state.open_path(&path);
                    }
                    tx.request_poll();
                }
                Ok(None) => {}
                Err(error) => state.notify_error(error.to_string()),
            },
        );
    }

    fn start_watch(&mut self, registration: u64) {
        let Some(entry) = self.registry.get(registration) else {
            return;
        };
        let worktree = entry.worktree.clone();
        // The registration id survives a working-directory switch, so the
        // watcher is restarted when the directory it watches changes
        // (`docs/spec.md:17`).
        if self.watch_registration == Some(registration)
            && self.watch_worktree.as_deref() == Some(worktree.as_path())
        {
            return;
        }
        // Stopping the old watcher joins its debounce thread, which may be
        // waiting out a window: a tab switch must not wait for it.
        self.stop_watch();
        let Ok(repo) = Repository::discover(&worktree) else {
            return;
        };
        // The watcher wakes the window itself, so a change lands on the frame
        // it is reported instead of on the next poll.
        let waker = self.waker.clone().map(|waker| {
            let wake = move || waker();
            Box::new(wake) as Box<dyn Fn() + Send + 'static>
        });
        match repo.watch_with_waker(WatchOptions::default(), waker) {
            Ok((watcher, rx)) => {
                self.watcher = Some((watcher, rx));
                self.watch_registration = Some(registration);
                self.watch_worktree = Some(worktree);
            }
            Err(error) => {
                self.notify_error(error.to_string());
            }
        }
    }

    /// Stops the running watcher without waiting for its debounce thread.
    fn stop_watch(&mut self) {
        if let Some((watcher, _)) = self.watcher.take() {
            discard_watcher(watcher);
        }
        self.watch_registration = None;
        self.watch_worktree = None;
    }

    /// Asks the worker for the read marks a whole working file produces.
    fn request_full_text_reads(&mut self, tab_id: u64) {
        // Showing an old version is not reading the file on disk
        // (`docs/spec.md:68`).
        if self
            .tabs
            .get(tab_id)
            .is_some_and(|tab| tab.point().side == VersionSide::Old)
        {
            return;
        }
        let path = self
            .views
            .get(&tab_id)
            .and_then(|data| data.view.as_ref())
            .and_then(|view| view.file.as_ref())
            .and_then(|file| {
                file.versions
                    .new_path
                    .clone()
                    .or_else(|| file.versions.old_path.clone())
            });
        let Some(path) = path else {
            return;
        };
        let Some(tab) = self.tabs.get(tab_id) else {
            return;
        };
        let generation = tab.generation;
        let registration = tab.registration;
        let worktree = tab.worktree.clone();
        self.backend.request_full_text_reads(
            Ticket {
                tab: tab_id,
                generation,
            },
            registration,
            &worktree,
            path,
            self.limits.clone(),
        );
    }

    /// The read records of one registration, memory first, then the saved ones.
    fn stored_records(&self, registration: u64) -> Vec<StoredRead> {
        // A read is identified by its key, so the saved list is filtered
        // against the tabs' own records in one pass instead of comparing every
        // pair of records.
        let mut keys: HashSet<ReadKey> = HashSet::new();
        let mut records: Vec<StoredRead> = Vec::new();
        for tab in self.tabs.entries() {
            if tab.registration != registration {
                continue;
            }
            for (key, stamp) in tab.reads.records() {
                if keys.insert(key.clone()) {
                    records.push(stored_read(key, stamp));
                }
            }
        }
        for record in &self.reads.records {
            if record.registration != registration {
                continue;
            }
            match record.key() {
                Some(key) => {
                    if keys.insert(key) {
                        records.push(record.clone());
                    }
                }
                None => records.push(record.clone()),
            }
        }
        records
    }

    fn persist_reads(&mut self) {
        self.reads_dirty = None;
        let mut records: Vec<StoredRead> = Vec::new();
        // Identity includes both paths: a deletion has only its old path, and
        // two reads of the same new path from different old paths are
        // different records.
        let mut seen: HashSet<ReadKey> = HashSet::new();
        for tab in self.tabs.entries() {
            for (key, stamp) in tab.reads.records() {
                if seen.insert(key.clone()) {
                    records.push(stored_read(key, stamp));
                }
            }
        }
        for record in self.reads.records.drain(..) {
            match record.key() {
                Some(key) => {
                    if seen.insert(key) {
                        records.push(record);
                    }
                }
                None => records.push(record),
            }
        }
        self.reads.records = records;
        let _ = self.reads.save(&mut self.prefs);
    }

    // ----- persistence ----------------------------------------------------------

    pub fn persist_session(&mut self) {
        self.session_dirty = None;
        let snapshot = SessionSnapshot {
            tabs: self
                .tabs
                .entries()
                .iter()
                .enumerate()
                .map(|(order, tab)| StoredTab {
                    registration: tab.registration,
                    worktree: tab.worktree.clone(),
                    title: tab.title.clone(),
                    pinned: self
                        .registry
                        .get(tab.registration)
                        .is_some_and(|entry| entry.pinned),
                    order: order as u32,
                    view: StoredView::from_core(&tab.point().request),
                    file: tab.point().file.as_ref().map(RepoPath::display),
                    mode: Some(tab.point().mode),
                    side: tab.point().side,
                    line: tab.point().line,
                    line_file: tab.point().line_file.as_ref().map(RepoPath::display),
                })
                .collect(),
            closed: self.closed_points.values().cloned().collect(),
            active: self.tabs.active_tab().map(|tab| tab.registration),
            layout: self.layout,
        };
        if let Err(error) = snapshot.save(&mut self.prefs) {
            self.notify_error(error.to_string());
        }
    }

    /// Notes that the session changed; `poll` writes it once the debounce
    /// passes.
    ///
    /// The reading position moves every frame while the user reads, and a
    /// session snapshot costs more than the move itself, so a steady scroll
    /// must not write one per frame.
    fn mark_session_dirty(&mut self) {
        self.session_dirty.get_or_insert_with(Instant::now);
    }

    /// Notes that the read records changed; `poll` writes them once the
    /// debounce passes.
    fn mark_reads_dirty(&mut self) {
        self.reads_dirty.get_or_insert_with(Instant::now);
    }

    /// Writes the saves the debounce deferred and that are now due.
    fn flush_persistence(&mut self) {
        if self.session_dirty.is_some_and(persist_due) {
            self.persist_session();
        }
        if self.reads_dirty.is_some_and(persist_due) {
            self.persist_reads();
        }
    }

    pub fn move_pin(&mut self, from: usize, to: usize) {
        self.registry.move_pin(from, to);
        self.persist_all();
    }

    fn persist_all(&mut self) {
        let _ = self.prefs.set(crate::persist::REGISTRY_KEY, &self.registry);
        let _ = self.settings.save(&mut self.prefs);
        self.persist_reads();
        self.persist_session();
    }

    /// Saves appearance changes and applies them immediately.
    pub fn save_settings(&mut self) {
        let _ = self.settings.save(&mut self.prefs);
        self.pending_restore = true;
        self.persist_session();
    }

    /// Turns wrapping on or off, keeping the File view's anchored line in place.
    pub fn toggle_wrap(&mut self) {
        if self.tabs.active_tab().map(|tab| tab.point().mode) == Some(SourceMode::File) {
            self.pending_anchor = self.code_layout.read_anchor();
            self.anchor_wait = 2;
        }
        self.settings.wrap = !self.settings.wrap;
        self.save_settings();
    }

    pub fn restore(&mut self, snapshot: SessionSnapshot) {
        self.layout = snapshot.layout;
        let mut tabs: Vec<StoredTab> = snapshot.tabs;
        tabs.sort_by_key(|tab| tab.order);
        for stored in tabs {
            if self.registry.get(stored.registration).is_none() {
                continue;
            }
            let entry_worktree = self
                .registry
                .get(stored.registration)
                .map(|entry| entry.worktree.clone())
                .unwrap_or_else(|| stored.worktree.clone());
            let point = ViewPoint {
                request: stored.view.to_core().unwrap_or(ViewRequest::WorkingTree),
                file: stored
                    .file
                    .as_deref()
                    .and_then(|path| RepoPath::parse(path.as_bytes()).ok()),
                mode: stored.mode.unwrap_or(SourceMode::File),
                side: stored.side,
                line: stored.line.max(1),
                line_file: stored
                    .line_file
                    .as_deref()
                    .and_then(|path| RepoPath::parse(path.as_bytes()).ok()),
            };
            let id = self.tabs.open(
                stored.registration,
                entry_worktree,
                stored.title,
                point.clone(),
            );
            if stored.pinned {
                self.registry.set_pinned(stored.registration, true);
            }
            if let Some(file) = point.file {
                self.selection.insert(id, Selection::Path(file.clone()));
                self.reveal(id, &file);
            }
        }
        if let Some(active) = snapshot.active
            && let Some(tab) = self.tabs.tab_of_registration(active)
        {
            let id = tab.id;
            self.tabs.activate(id);
        }
        // Only the selected tab reads; the others restore when they are picked.
        if let Some(active) = self.tabs.active() {
            let registration = self.tabs.get(active).map(|tab| tab.registration);
            if let Some(registration) = registration {
                self.start_watch(registration);
            }
            self.backend.set_active_tab(Some(active));
            self.rebuild_diff(active, None);
            self.reload(active);
        }
    }

    // ----- helpers for the view -------------------------------------------------

    pub fn tab_data(&self, id: u64) -> Option<&TabData> {
        self.views.get(&id)
    }

    pub fn tab_data_mut(&mut self, id: u64) -> Option<&mut TabData> {
        self.views.get_mut(&id)
    }

    /// The selected tab's own diff model.
    pub fn active_diff(&self) -> &DiffState {
        self.tabs
            .active()
            .and_then(|id| self.views.get(&id))
            .map(|data| &data.diff)
            .unwrap_or(&self.empty_diff)
    }

    pub fn active_diff_mut(&mut self) -> &mut DiffState {
        let Some(id) = self.tabs.active() else {
            return &mut self.empty_diff;
        };
        &mut self.views.entry(id).or_default().diff
    }

    /// Which change each diff file of the selected tab came from.
    pub fn diff_changes(&self) -> &[usize] {
        self.tabs
            .active()
            .and_then(|id| self.views.get(&id))
            .map(|data| data.diff_changes.as_slice())
            .unwrap_or_default()
    }

    /// The selected tab's search state.
    pub fn search(&self) -> &SearchState {
        self.tabs
            .active()
            .and_then(|id| self.searches.get(&id))
            .unwrap_or(&self.empty_search)
    }

    pub fn search_mut(&mut self) -> &mut SearchState {
        let Some(id) = self.tabs.active() else {
            return &mut self.empty_search;
        };
        self.searches.entry(id).or_default()
    }

    /// Whether the selected tab's search is still running: a request is in
    /// flight and no outcome has landed for it yet. Shown as a state-bound
    /// toast (never a timer): present exactly while pending, and the
    /// outcome removes it by landing results or a failure.
    pub fn searching(&self) -> bool {
        let search = self.search();
        search.request.is_some() && search.results.is_none() && search.failure.is_none()
    }

    /// The change row the selection names in the selected tab's current view.
    pub fn selected_change_index(&self) -> Option<usize> {
        let id = self.tabs.active()?;
        let view = self.active_view()?;
        match self.selection.get(&id)? {
            Selection::Change(change) => change_index(&view.comparison, &view.changes, change),
            Selection::Path(path) => view.changes.changes.iter().position(|change| {
                change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
            }),
        }
    }

    /// The index of the change a selection names in one tab's view.
    fn change_index_of(&self, tab_id: u64, selection: &Selection) -> Option<usize> {
        let view = self.views.get(&tab_id)?.view.as_ref()?;
        match selection {
            Selection::Change(id) => change_index(&view.comparison, &view.changes, id),
            Selection::Path(path) => view.changes.changes.iter().position(|change| {
                change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
            }),
        }
    }

    pub fn active_view(&self) -> Option<&LoadedView> {
        self.tabs
            .active()
            .and_then(|id| self.views.get(&id))
            .and_then(|data| data.view.as_ref())
    }

    /// Byte size of the single file the Content pane shows, if any.
    ///
    /// Mirrors the File view's side choice (`file_side` with `New`): the new
    /// side, or the old side of a deletion. `None` when no single file is
    /// displayed (whole-comparison diff, before load, a failure), when the
    /// displayed side is absent, or when it has no byte size (a submodule).
    pub fn active_file_size(&self) -> Option<u64> {
        let file = self.active_view()?.file.as_ref()?;
        content_size(&file_side(file, VersionSide::New).state)
    }

    pub fn active_selection(&self) -> Option<&Selection> {
        self.tabs.active().and_then(|id| self.selection.get(&id))
    }

    pub fn is_row_read(&self, index: usize) -> bool {
        self.active_view()
            .and_then(|view| view.read_rows.get(index).copied())
            .unwrap_or(false)
    }

    /// Whether a tree row is unread: a changed path with no read change row.
    pub fn tree_unread(&self, path: &RepoPath) -> bool {
        let Some(view) = self.active_view() else {
            return false;
        };
        for (index, change) in view.changes.changes.iter().enumerate() {
            let touched = change.new_path.as_ref().is_some_and(|new| new == path)
                || change.old_path.as_ref().is_some_and(|old| old == path);
            if touched && !self.is_row_read(index) {
                return true;
            }
        }
        false
    }

    /// The flattened rows of the file tree, respecting expansion.
    pub fn tree_rows(&self) -> Vec<TreeRow> {
        let Some(tab) = self.tabs.active() else {
            return Vec::new();
        };
        let Some(view) = self.active_view() else {
            return Vec::new();
        };
        let query = self.tree_filter.text.trim().to_lowercase();
        let generation = self.tabs.get(tab).map_or(0, |tab| tab.generation.0);
        let empty = BTreeSet::new();
        let expanded = self.expanded.get(&tab).unwrap_or(&empty);
        {
            let cache = self.derived.borrow();
            if let Some((inputs, rows)) = &cache.tree
                && inputs.matches(tab, generation, &query, expanded, &view.read_rows)
            {
                return rows.clone();
            }
        }
        let rows = build_tree_rows(view, expanded, &query);
        let inputs = TreeInputs {
            tab,
            generation,
            query,
            expanded: expanded.clone(),
            read_rows: view.read_rows.clone(),
        };
        let mut cache = self.derived.borrow_mut();
        cache.tree = Some((inputs, rows));
        cache
            .tree
            .as_ref()
            .map(|(_, rows)| rows.clone())
            .unwrap_or_default()
    }

    /// Expands the folders above a path so the File Tree shows it.
    fn reveal(&mut self, tab: u64, path: &RepoPath) {
        let mut parent = path.parent();
        let expanded = self.expanded.entry(tab).or_default();
        while let Some(folder) = parent {
            expanded.insert(folder.clone());
            parent = folder.parent();
        }
    }

    pub fn toggle_expanded(&mut self, path: &RepoPath) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let set = self.expanded.entry(tab).or_default();
        if !set.remove(path) {
            set.insert(path.clone());
        }
    }

    pub fn is_expanded(&self, path: &RepoPath) -> bool {
        let Some(tab) = self.tabs.active() else {
            return false;
        };
        self.expanded
            .get(&tab)
            .map(|set| set.contains(path))
            .unwrap_or(false)
    }

    pub fn roots(&self) -> Vec<String> {
        self.active_view()
            .map(|view| view.tree.roots().map(|node| node.name.clone()).collect())
            .unwrap_or_default()
    }

    /// The selected tab's loaded history, newest first.
    pub fn commits(&self) -> &[gitto_core::CommitInfo] {
        self.tabs
            .active()
            .and_then(|id| self.history.get(&id))
            .map(|page| page.commits.as_slice())
            .unwrap_or_default()
    }

    /// Exact commit total for the active tab's endpoint and path, even
    /// when only the first pages are loaded.
    pub fn commit_count(&self) -> usize {
        self.history_for_active().map_or(0, |page| page.total)
    }

    pub fn file_changed_list(&self) -> Vec<FileChange> {
        self.active_view()
            .map(|view| view.changes.changes.clone())
            .unwrap_or_default()
    }

    /// The Changes list with its group headers (`docs/spec.md:63`).
    pub fn change_items(&self) -> Vec<ChangeItem> {
        let Some(view) = self.active_view() else {
            return Vec::new();
        };
        let Some(tab) = self.tabs.active() else {
            return Vec::new();
        };
        let request = self.tabs.active_tab().map(|tab| &tab.point().request);
        let commit_view = matches!(request, Some(ViewRequest::Commit(_)));
        let compare_view = matches!(request, Some(ViewRequest::Compare(_)));
        let generation = self.tabs.get(tab).map_or(0, |tab| tab.generation.0);
        {
            let cache = self.derived.borrow();
            if let Some((inputs, items)) = &cache.changes
                && inputs.matches(
                    tab,
                    generation,
                    commit_view,
                    compare_view,
                    &view.read_rows,
                    &self.folded_changes,
                )
            {
                return items.clone();
            }
        }
        let items = build_change_items(view, tab, commit_view, compare_view, &self.folded_changes);
        let inputs = ChangeInputs {
            tab,
            generation,
            commit_view,
            compare_view,
            read_rows: view.read_rows.clone(),
            folded: self.folded_changes.clone(),
        };
        let mut cache = self.derived.borrow_mut();
        cache.changes = Some((inputs, items));
        cache
            .changes
            .as_ref()
            .map(|(_, items)| items.clone())
            .unwrap_or_default()
    }

    pub fn set_commit_for_file(&mut self, on: bool) {
        self.commit_for_file = on;
        if let Some(active) = self.tabs.active() {
            self.request_history(active);
        }
    }

    /// The comparison's human name for the status bar.
    pub fn comparison_label(&self) -> String {
        let Some(tab) = self.tabs.active_tab() else {
            return String::new();
        };
        match &tab.point().request {
            ViewRequest::WorkingTree => "Working Tree".to_owned(),
            ViewRequest::Staged => "Staged".to_owned(),
            ViewRequest::Unstaged => "Unstaged".to_owned(),
            ViewRequest::Untracked => "Untracked".to_owned(),
            ViewRequest::Revision(end) => endpoint_label(end),
            ViewRequest::Commit(oid) => oid.to_hex().chars().take(8).collect(),
            ViewRequest::Compare(spec) => {
                let mode = match spec.mode {
                    CompareMode::Direct => "direct",
                    CompareMode::FromMergeBase => "from common ancestor",
                };
                format!(
                    "{} → {} ({mode})",
                    endpoint_label(&spec.from),
                    endpoint_label(&spec.to)
                )
            }
        }
    }

    pub fn select_commit(&mut self, oid: Option<gitto_core::Oid>) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        let request = match oid {
            Some(oid) => ViewRequest::Commit(oid),
            None => ViewRequest::WorkingTree,
        };
        self.navigate(request);
        let _ = id;
    }

    pub fn filter_files(&self, files: &[RepoPath], query: &str) -> Vec<usize> {
        let query = query.to_lowercase();
        files
            .iter()
            .enumerate()
            .filter(|(_, path)| query.is_empty() || path.display().to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    /// Installs the `gitto` launcher next to the app (`docs/spec.md:23`).
    pub fn install_launcher(&mut self) {
        let Ok(executable) = std::env::current_exe() else {
            self.notify_error("could not find the running app");
            return;
        };
        let Some(directory) = executable.parent() else {
            self.notify_error("could not find the app's directory");
            return;
        };
        let launcher = directory.join("gitto");
        if !launcher.is_file() {
            self.notify_error(format!(
                "gitto was not found next to the app: {}",
                launcher.display()
            ));
            return;
        }
        let Some(home) = std::env::var_os("HOME") else {
            self.notify_error("HOME is not set");
            return;
        };
        let bin = PathBuf::from(home).join(".local").join("bin");
        match install_launcher_link(&launcher, &bin) {
            Ok(link) => self.notify_info(format!("Installed {}", link.display())),
            Err(error) => self.notify_error(error),
        }
    }

    // ----- commands used by the view -------------------------------------------

    pub fn open_revisions(&mut self) {
        if let Some(picker) = self.revision_picker() {
            self.overlay = Overlay::Revisions(Box::new(picker));
        }
    }

    fn revision_picker(&self) -> Option<RevisionPicker> {
        let tab = self.tabs.active_tab()?;
        let worktree = tab.worktree.clone();
        let waker = self.waker.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let picker = RevisionPicker {
            tab: tab.id,
            query: TextEdit::default(),
            filter: None,
            choices: Vec::new(),
            hash_len: None,
            pending: Some(rx),
        };
        std::thread::spawn(move || {
            let result = Repository::discover(worktree)
                .map_err(|e| e.to_string())
                .and_then(|repo| {
                    repo.named_revisions()
                        .map(|choices| (repo.object_format().hex_len(), choices))
                        .map_err(|e| e.to_string())
                });
            if tx.send(result).is_ok()
                && let Some(wake) = waker
            {
                wake();
            }
        });
        Some(picker)
    }

    pub fn submit_revision(&mut self) {
        let Overlay::Revisions(picker) = &self.overlay else {
            return;
        };
        let q = picker.query.text.trim();
        if Some(q.len()) == picker.hash_len
            && let Ok(oid) = gitto_core::Oid::from_hex(q)
        {
            if let Some(tab) = self.tabs.active().and_then(|id| self.tabs.get_mut(id)) {
                tab.history_from = Endpoint::Commit(oid);
            }
            self.close_overlay();
            self.select_commit(Some(oid));
            return;
        }
        let mut choices = picker.matches().filter(|(end, _)| endpoint_label(end) == q);
        let first = choices.next().cloned();
        let ambiguous = choices.next().is_some();
        drop(choices);
        if !ambiguous && let Some((end, current)) = first {
            self.choose_revision(end, current);
        }
    }

    pub fn choose_revision(&mut self, end: Endpoint, current: bool) {
        self.close_overlay();
        if current {
            self.select_commit(None);
        } else {
            self.navigate(ViewRequest::Revision(end));
        }
    }

    pub fn open_new_tab_overlay(&mut self) {
        self.overlay = Overlay::NewTab {
            query: Box::new(TextEdit::default()),
        };
    }

    pub fn open_settings(&mut self) {
        self.overlay = Overlay::Settings;
    }

    pub fn open_compare(&mut self) {
        let mut draft = CompareDraft::default();
        if let Some(tab) = self.tabs.active_tab()
            && let ViewRequest::Compare(spec) = &tab.point().request
        {
            draft.from = (&spec.from).into();
            draft.to = (&spec.to).into();
            draft.mode = spec.mode;
        }
        self.overlay = Overlay::Compare {
            draft: Box::new(draft),
        };
    }

    pub fn pick_compare_side(&mut self, from: bool) {
        if self.compare_draft().is_none() {
            self.open_compare();
        }
        if let Some(draft) = self.compare_draft_mut()
            && let Some((active, picker)) = &mut draft.picker
        {
            if *active == from {
                draft.picker = None;
            } else {
                *active = from;
                picker.query = TextEdit::default();
            }
            return;
        }
        let picker = self.revision_picker();
        if let Some(draft) = self.compare_draft_mut() {
            draft.picker = picker.map(|picker| (from, picker));
        }
    }

    pub fn choose_compare_endpoint(&mut self, end: &Endpoint) {
        if let Some(draft) = self.compare_draft_mut()
            && let Some((from, _)) = draft.picker.take()
        {
            let side = if from { &mut draft.from } else { &mut draft.to };
            *side = end.into();
            if !side.is_commitish() {
                draft.mode = CompareMode::Direct;
            }
        }
    }

    pub fn compare_draft(&self) -> Option<&CompareDraft> {
        match &self.overlay {
            Overlay::Compare { draft } => Some(draft),
            _ => None,
        }
    }

    pub fn compare_draft_mut(&mut self) -> Option<&mut CompareDraft> {
        match &mut self.overlay {
            Overlay::Compare { draft } => Some(draft),
            _ => None,
        }
    }

    /// The name field of one side, for the text input's edit handler.
    pub fn compare_name_mut(&mut self, from: bool) -> &mut TextEdit {
        let Overlay::Compare { draft } = &mut self.overlay else {
            unreachable!("the Compare name field is only edited in its overlay");
        };
        if from {
            &mut draft.from.name
        } else {
            &mut draft.to.name
        }
    }

    pub fn compare_set_kind(&mut self, from: bool, kind: CompareKind) {
        if let Some(draft) = self.compare_draft_mut() {
            if from {
                draft.from.kind = kind;
            } else {
                draft.to.kind = kind;
            }
        }
    }

    pub fn compare_set_mode(&mut self, mode: CompareMode) {
        if let Some(draft) = self.compare_draft_mut() {
            draft.mode = mode;
        }
    }

    pub fn compare_set_commit(&mut self, from: bool, oid: gitto_core::Oid) {
        if let Some(draft) = self.compare_draft_mut() {
            let side = if from { &mut draft.from } else { &mut draft.to };
            side.kind = CompareKind::Commit;
            side.commit = Some(oid);
        }
    }

    /// Swaps the two sides, keeping their names and commits with them.
    pub fn compare_swap(&mut self) {
        if let Some(draft) = self.compare_draft_mut() {
            draft.picker = None;
            std::mem::swap(&mut draft.from, &mut draft.to);
        }
    }

    /// Opens the comparison the draft describes; the core resolves it and its
    /// error is shown when it cannot be resolved (`docs/spec.md:49`).
    pub fn compare_submit(&mut self) {
        let Some(draft) = self.compare_draft() else {
            return;
        };
        let request = match draft.request() {
            Ok(spec) => ViewRequest::Compare(spec),
            Err(reason) => {
                self.notify_error(reason);
                return;
            }
        };
        self.close_overlay();
        self.navigate(request);
    }

    pub fn close_overlay(&mut self) {
        self.overlay = Overlay::None;
    }

    // ----- find in the open content -------------------------------------------

    /// Opens the find bar for the open content and searches what is loaded.
    pub fn open_find(&mut self) {
        self.find.open = true;
        self.find.current = 0;
        let text = self.find.query.text.clone();
        self.find_query = text;
        self.recompute_find();
    }

    pub fn close_find(&mut self) {
        self.find.open = false;
        self.find.matches.clear();
        self.find.current = 0;
        self.active_diff_mut().set_selection(None);
    }

    /// The current match's line, for the File view's line highlight.
    pub fn find_current_line(&self) -> Option<u32> {
        if !self.find.open {
            return None;
        }
        self.find.matches.get(self.find.current).map(|m| m.line)
    }

    // With no selection the pane shows a diff even if the next selected
    // file will open in File mode.
    fn find_mode(&self) -> Option<SourceMode> {
        let tab = self.tabs.active_tab()?;
        Some(if self.selection.contains_key(&tab.id) {
            tab.point().mode
        } else {
            SourceMode::Diff
        })
    }

    /// Re-finds in the content now loaded; called on every query or content change
    /// (`docs/spec.md:63`: content changes re-check the matches).
    pub fn recompute_find(&mut self) {
        let query = self.find.query.text.to_lowercase();
        let mut matches = Vec::new();
        let mode = self.find_mode();
        if !query.is_empty()
            && let Some(mode) = mode
        {
            if mode == SourceMode::File {
                if let Some(text) = self
                    .active_view()
                    .and_then(|view| view.file.as_ref())
                    .and_then(|file| {
                        file_side_text(
                            file,
                            self.tabs
                                .active_tab()
                                .map(|tab| tab.point().side)
                                .unwrap_or_default(),
                        )
                    })
                {
                    for (index, line) in text.lines().enumerate() {
                        if line.to_lowercase().contains(&query) {
                            matches.push(FindMatch {
                                file: 0,
                                line: index as u32 + 1,
                                old_side: false,
                            });
                        }
                    }
                }
            } else {
                for (file, diff) in self.active_diff().files().iter().enumerate() {
                    for hunk in &diff.hunks {
                        for line in &hunk.lines {
                            if !line.text.to_lowercase().contains(&query) {
                                continue;
                            }
                            let (line_no, old_side) = match (line.new, line.old) {
                                (Some(new), _) => (new, false),
                                (None, Some(old)) => (old, true),
                                (None, None) => continue,
                            };
                            let duplicate = matches.last().is_some_and(|last: &FindMatch| {
                                last.file == file
                                    && last.line == line_no
                                    && last.old_side == old_side
                            });
                            if !duplicate {
                                matches.push(FindMatch {
                                    file,
                                    line: line_no,
                                    old_side,
                                });
                            }
                        }
                    }
                }
            }
        }
        if !query.is_empty() && self.find.open {
            self.request_more_diff();
        }
        self.find.matches = matches;
        if self.find.current >= self.find.matches.len() {
            self.find.current = 0;
        }
        if mode == Some(SourceMode::Diff)
            && let Some(found) = self.find.matches.get(self.find.current).cloned()
        {
            // Highlight the current match's line until the user moves to another.
            let side = if found.old_side { Side::Old } else { Side::New };
            self.active_diff_mut().set_selection(Some(LineRange::line(
                found.file,
                LineRef::new(side, found.line),
            )));
        }
    }

    /// Moves to the next or previous match, wrapping around.
    pub fn find_next(&mut self, forward: bool, tx: &mut Tx) {
        let len = self.find.matches.len();
        if len == 0 {
            return;
        }
        self.find.current = if forward {
            (self.find.current + 1) % len
        } else {
            (self.find.current + len - 1) % len
        };
        let Some(found) = self.find.matches.get(self.find.current).cloned() else {
            return;
        };
        let side = if found.old_side { Side::Old } else { Side::New };
        if self.find_mode() == Some(SourceMode::File) {
            let anchor = SourceAnchor::at_line(found.line.saturating_sub(1) as usize);
            if self.code_layout.snapshot().is_some() {
                self.code_layout.scroll_to_anchor(tx, "file-body", anchor);
            } else {
                let line_h = self.settings.font_size * self.settings.line_height;
                tx.scroll_to_y("file-body", found.line.saturating_sub(1) as f32 * line_h);
            }
        } else {
            self.active_diff_mut()
                .scroll_to_line(found.file, LineRef::new(side, found.line), tx);
            self.active_diff_mut().set_selection(Some(LineRange::line(
                found.file,
                LineRef::new(side, found.line),
            )));
        }
    }

    // ----- whole-version search ------------------------------------------------

    pub fn open_search(&mut self) {
        self.overlay = Overlay::Search;
    }

    /// The conflict versions that exist for the open file (`docs/spec.md:47`).
    pub fn conflict_sides(&self) -> Vec<(ConflictSide, &'static str, bool)> {
        let Some(conflicts) = self
            .active_view()
            .and_then(|view| view.file.as_ref())
            .and_then(|file| file.versions.conflicts.as_ref())
        else {
            return Vec::new();
        };
        let selected = self
            .tabs
            .active()
            .and_then(|id| self.views.get(&id))
            .and_then(|data| data.conflict);
        let side = |present: bool, choice: ConflictSide, label| {
            if present {
                Some((choice, label, selected == Some(choice)))
            } else {
                None
            }
        };
        [
            side(conflicts.base.is_some(), ConflictSide::Base, "Base"),
            side(conflicts.ours.is_some(), ConflictSide::Ours, "Ours"),
            side(conflicts.theirs.is_some(), ConflictSide::Theirs, "Theirs"),
            side(
                conflicts.worktree.is_some(),
                ConflictSide::Worktree,
                "Working file",
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Reads one side of a conflicted file (`docs/spec.md:47`).
    pub fn set_conflict_side(&mut self, side: ConflictSide) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        if let Some(data) = self.views.get_mut(&id) {
            data.conflict = Some(side);
        }
        if let Some(tab) = self.tabs.get_mut(id) {
            let mut next = tab.point().clone();
            next.mode = SourceMode::File;
            next.side = if side == ConflictSide::Worktree {
                VersionSide::New
            } else {
                VersionSide::Old
            };
            next.line = 1;
            tab.navigation.record(next);
        }
        self.reload_explicit(id);
    }

    /// The command a key event makes, if any.
    pub fn shortcut_for(&self, event: &KeyEvent) -> Option<Shortcut> {
        self.shortcuts
            .iter()
            .find(|binding| binding.chord.matches(event))
            .map(|binding| binding.shortcut)
    }

    /// Selects the next or previous tab, wrapping.
    pub fn cycle_tab(&mut self, forward: bool) {
        let Some(active) = self.tabs.active() else {
            return;
        };
        let entries = self.tabs.entries();
        let Some(index) = entries.iter().position(|tab| tab.id == active) else {
            return;
        };
        if entries.len() < 2 {
            return;
        }
        let next = if forward {
            (index + 1) % entries.len()
        } else {
            (index + entries.len() - 1) % entries.len()
        };
        let id = entries[next].id;
        self.activate_tab(id);
    }

    /// Which version one tab's search runs against.
    fn search_scope_for(&self, tab_id: u64) -> SearchScope {
        match self.tabs.get(tab_id).map(|tab| tab.point().request.clone()) {
            Some(ViewRequest::Commit(oid)) => SearchScope::Revision(oid),
            Some(ViewRequest::Compare(_) | ViewRequest::Revision(_)) => {
                match self
                    .views
                    .get(&tab_id)
                    .and_then(|data| data.view.as_ref())
                    .map(|view| view.comparison.new)
                {
                    Some(gitto_core::ResolvedEnd::Commit(oid)) => SearchScope::Revision(oid),
                    _ => SearchScope::Worktree,
                }
            }
            _ => SearchScope::Worktree,
        }
    }

    /// Runs the search over the browsed version and keeps the request so a
    /// content change can re-check it.
    pub fn run_search(&mut self) {
        let query = self.search().query.text.trim().to_owned();
        if query.is_empty() {
            let search = self.search_mut();
            search.request = None;
            search.results = None;
            search.failure = None;
            return;
        }
        let Some(tab_id) = self.tabs.active() else {
            return;
        };
        let Some(tab) = self.tabs.get(tab_id) else {
            return;
        };
        let request = SearchRequest {
            scope: self.search_scope_for(tab_id),
            pattern: gitto_core::SearchPattern::Literal(query),
            case_sensitive: true,
            limit: 200,
        };
        {
            let search = self.searches.entry(tab_id).or_default();
            search.request = Some(request.clone());
            search.results = None;
            search.failure = None;
        }
        let generation = tab.generation;
        let worktree = tab.worktree.clone();
        let ticket = Ticket {
            tab: tab_id,
            generation,
        };
        self.backend
            .request_search(ticket, &worktree, request, self.limits.clone());
    }

    /// A match can be outside the diff, so open the full file.
    pub fn open_search_hit(&mut self, path: RepoPath, line: u32) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        self.tree_filter = TextEdit::default();
        self.selection.insert(id, Selection::Path(path.clone()));
        self.reveal(id, &path);
        if let Some(tab) = self.tabs.get_mut(id) {
            let mut next = tab.point().clone();
            next.file = Some(path.clone());
            next.mode = SourceMode::File;
            next.line = line.max(1);
            next.line_file = Some(path);
            if *tab.point() != next {
                tab.navigation.record(next);
            }
        }
        self.close_overlay();
        self.reload_explicit(id);
    }

    pub fn toggle_pane(&mut self, pane: crate::settings::Pane) {
        use crate::settings::Pane;
        let shown = self.layout.shown();
        self.layout.focus = false;
        match pane {
            Pane::Files => self.layout.visibility.files = !shown.files,
            Pane::Changes => self.layout.visibility.changes = !shown.changes,
            Pane::Commits => self.layout.visibility.commits = !shown.commits,
        }
        self.persist_session();
    }

    /// [`Self::toggle_pane`] for a UI handler: a fold that flips the stacked
    /// breakpoint remounts the right subtree (its split axis changes), so
    /// that one transition lands at once instead of crossfading.
    pub fn toggle_pane_committed(&mut self, pane: crate::settings::Pane, tx: &mut Tx) {
        let stacked_before = self.viewer_layout().1;
        self.toggle_pane(pane);
        if stacked_before != self.viewer_layout().1 {
            tx.instant();
        }
    }

    pub fn viewer_layout(&self) -> (crate::settings::PaneWidths, bool) {
        let mut layout = self.layout;
        let shown = layout.shown();
        let stacked = shown.changes && shown.commits && self.window_width < 1150.;
        if stacked {
            layout.visibility.commits = false;
        }
        // Folded panes take no space; the footer icons reopen them.
        let widths = layout.widths(self.window_width);
        (widths, stacked)
    }

    pub fn toggle_focus(&mut self) {
        self.layout.focus = !self.layout.focus;
        self.persist_session();
    }

    pub fn collapse_all(&mut self) {
        if let Some(tab) = self.tabs.active() {
            self.expanded.remove(&tab);
        }
    }

    /// Expands every folder in the active tree. This mirrors
    /// [`Self::collapse_all`]'s scope: both rewrite the tab's whole
    /// expanded set, so neither is limited to the rows a filter shows.
    /// Under an active filter the visible rows barely change (matching
    /// folders auto-open either way); the difference surfaces when the
    /// filter clears.
    pub fn expand_all(&mut self) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let Some(view) = self.active_view() else {
            return;
        };
        fn collect(node: &TreeNode, folders: &mut BTreeSet<RepoPath>) {
            if node.kind == NodeKind::Directory {
                folders.insert(node.path.clone());
            }
            for child in &node.children {
                collect(child, folders);
            }
        }
        let mut folders = BTreeSet::new();
        for root in view.tree.roots() {
            collect(root, &mut folders);
        }
        self.expanded.entry(tab).or_default().extend(folders);
    }

    pub fn focus_tree_filter(&mut self) {
        // The filter field is always visible; clearing it restores the whole tree.
        self.tree_filter = TextEdit::default();
    }

    /// Divider drags convert a ratio back into the points the user chose.
    pub fn set_files_ratio(&mut self, ratio: f32) {
        if self.layout.focus || !self.layout.visibility.files {
            return;
        }
        self.layout.files = (ratio * self.window_width).clamp(crate::settings::FILES_MIN, 520.0);
        self.mark_session_dirty();
    }

    pub fn reset_files_width(&mut self) {
        self.layout.files = crate::settings::FILES_WIDTH;
        self.persist_session();
    }

    pub fn set_changes_ratio(&mut self, ratio: f32) {
        if self.layout.focus || !self.layout.visibility.changes || !self.layout.visibility.commits {
            return;
        }
        let total = (self.layout.changes + self.layout.commits).max(1.0);
        self.layout.changes = (ratio * total).clamp(
            crate::settings::CHANGES_MIN,
            total - crate::settings::COMMITS_MIN,
        );
        self.layout.commits = (total - self.layout.changes).max(crate::settings::COMMITS_MIN);
        self.mark_session_dirty();
    }

    pub fn reset_changes_width(&mut self) {
        self.layout.changes = crate::settings::CHANGES_WIDTH;
        self.layout.commits = crate::settings::COMMITS_WIDTH;
        self.persist_session();
    }

    pub fn set_content_ratio(&mut self, ratio: f32) {
        if self.layout.focus || (!self.layout.visibility.changes && !self.layout.visibility.commits)
        {
            return;
        }
        let (widths, stacked) = self.viewer_layout();
        let side = (self.window_width - widths.files).max(1.);
        let right = side * (1. - ratio);
        if stacked || !self.layout.visibility.commits || !self.layout.visibility.changes {
            let pane = if self.layout.visibility.changes {
                crate::settings::Pane::Changes
            } else {
                crate::settings::Pane::Commits
            };
            *self.layout.width_mut(pane) =
                right.clamp(PaneLayout::min_width(pane), PaneLayout::max_width(pane));
            self.mark_session_dirty();
            return;
        }
        let right = right.max(crate::settings::CHANGES_MIN + crate::settings::COMMITS_MIN);
        let weight = (self.layout.changes + self.layout.commits).max(1.0);
        self.layout.changes =
            (right * self.layout.changes / weight).clamp(crate::settings::CHANGES_MIN, 560.0);
        self.layout.commits = (right - self.layout.changes).max(crate::settings::COMMITS_MIN);
        self.mark_session_dirty();
    }

    pub fn reset_content_width(&mut self) {
        self.layout.changes = crate::settings::CHANGES_WIDTH;
        self.layout.commits = crate::settings::COMMITS_WIDTH;
        self.persist_session();
    }

    // ----- diff model -----------------------------------------------------------

    /// Settles the Content pane after a read.
    ///
    /// A pane showing a file never draws the diff model, so building it would
    /// be work nobody reads: only the File view's reading position is settled
    /// here, and the model is built when the pane switches to Diff.
    fn rebuild_content(&mut self, tab_id: u64, tx: Option<&mut Tx>) {
        let mode = self.tabs.get(tab_id).map(|tab| tab.point().mode);
        if mode == Some(SourceMode::File) && self.selection.contains_key(&tab_id) {
            // A File pane's read marks come from opening the whole file
            // (`docs/spec.md:68`), never from the rows a rebuild would show.
            self.mark_on_load = false;
            let point = self.tabs.get(tab_id).map(|tab| tab.point().clone());
            if let Some(point) = point {
                self.restore_position(true, None, point.line, SourceMode::File, tx);
            }
            return;
        }
        self.rebuild_diff(tab_id, tx);
    }

    /// Builds the Content pane's diff from the loaded view: every file of the
    /// whole comparison in one scroll, or the selected file alone
    /// (`ui.md`, "Content"; `docs/spec.md:57`).
    pub fn rebuild_diff(&mut self, tab_id: u64, tx: Option<&mut Tx>) {
        let Some(tab) = self.tabs.get(tab_id) else {
            return;
        };
        let single = self.selection.contains_key(&tab_id);
        let signature = DiffSignature {
            tab: tab_id,
            generation: tab.generation.0,
            mode: tab.point().mode,
            single,
            layout: self.settings.diff_layout,
            wrap: self.settings.wrap,
        };
        let prev_signature = self.views.get(&tab_id).and_then(|data| data.diff_signature);
        if prev_signature == Some(signature) {
            return;
        }
        let point = tab.point().clone();
        let line_file = self
            .views
            .get(&tab_id)
            .and_then(|data| data.view.as_ref())
            .and_then(|view| {
                point.line_file.as_ref().and_then(|path| {
                    view.files.iter().position(|(index, _)| {
                        view.changes.changes.get(*index).is_some_and(|change| {
                            change.new_path.as_ref() == Some(path)
                                || change.old_path.as_ref() == Some(path)
                        })
                    })
                })
            });
        let same_source = prev_signature.is_some_and(|prev| prev.same_source(&signature));
        if same_source {
            let data = self.views.entry(tab_id).or_default();
            data.diff.set_mode(match self.settings.diff_layout {
                DiffLayout::Unified => DiffMode::Unified,
                DiffLayout::Split => DiffMode::Split,
            });
            data.diff.set_wrap(self.settings.wrap);
            data.diff_signature = Some(signature);
        } else {
            let data = self.views.entry(tab_id).or_default();
            let Some(view) = data.view.as_mut() else {
                return;
            };
            if let Some(file) = view.file.as_ref() {
                let change = change_for_selection(view, self.selection.get(&tab_id));
                data.diff.set_files(vec![diff_file(change, file)]);
                data.diff_changes.clear();
            } else if !view.prepared.is_empty() || view.files.is_empty() {
                data.diff.set_files(std::mem::take(&mut view.prepared));
                data.diff_changes = view.files.iter().map(|(index, _)| *index).collect();
            }
            data.diff.set_mode(match self.settings.diff_layout {
                DiffLayout::Unified => DiffMode::Unified,
                DiffLayout::Split => DiffMode::Split,
            });
            data.diff.set_wrap(self.settings.wrap);
            data.diff.show_only(if single { Some(0) } else { None });
            data.diff_signature = Some(signature);
        }
        // Only a load the user asked for may turn the rows it shows read; a
        // watcher refresh leaves them unread until the next selection
        // (`docs/spec.md:69`).
        self.mark_visible_now = self.mark_on_load;
        self.mark_on_load = false;
        if self.tabs.active() == Some(tab_id) {
            self.restore_position(single, line_file, point.line, point.mode, tx);
            if self.find.open {
                self.recompute_find();
            }
        }
    }

    /// Returns to the saved line after a load, a tab switch or a wrap toggle
    /// (`docs/spec.md:84`).
    fn restore_position(
        &mut self,
        single: bool,
        line_file: Option<usize>,
        line: u32,
        mode: SourceMode,
        tx: Option<&mut Tx>,
    ) {
        self.restore_target = if line <= 1 {
            None
        } else {
            Some(match mode {
                SourceMode::Diff => RestoreTarget::Diff {
                    file: if single { 0 } else { line_file.unwrap_or(0) },
                    line,
                },
                SourceMode::File => RestoreTarget::File { line },
            })
        };
        if line <= 1 {
            return;
        }
        let Some(tx) = tx else {
            return;
        };
        match mode {
            SourceMode::Diff => {
                let file = if single { 0 } else { line_file.unwrap_or(0) };
                if file < self.active_diff().files().len() {
                    self.active_diff_mut()
                        .scroll_to_line(file, LineRef::new(Side::New, line), tx);
                }
            }
            SourceMode::File => {
                let anchor = SourceAnchor::at_line(line.saturating_sub(1) as usize);
                if self.code_layout.snapshot().is_some() {
                    self.code_layout.scroll_to_anchor(tx, "file-body", anchor);
                } else {
                    let line_h = self.settings.font_size * self.settings.line_height;
                    tx.scroll_to_y("file-body", line.saturating_sub(1) as f32 * line_h);
                }
            }
        }
    }

    /// Which diff file shows `path`'s change, for the saved diff position.
    pub fn diff_file_for_path(&self, path: Option<&RepoPath>) -> Option<usize> {
        let path = path?;
        let view = self.active_view()?;
        view.files.iter().position(|(index, _)| {
            view.changes.changes.get(*index).is_some_and(|change| {
                change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
            })
        })
    }

    /// Records which change row the diff's visible file maps to, without adding
    /// history or moving focus (`ui.md`, "ペイン間の同期").
    pub fn note_visible_file(&mut self, file: usize) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        if self.active_diff().only().is_some() {
            return;
        }
        if let Some(change) = self.diff_changes().get(file).copied()
            && self.visible_change.get(&id) != Some(&change)
        {
            self.visible_change.insert(id, change);
            self.follow_change = true;
        }
    }

    /// The line the visible diff starts at, kept for the session position.
    fn note_diff_position(&mut self, change: usize, line: u32) -> bool {
        let Some(id) = self.tabs.active() else {
            return false;
        };
        let path = self
            .active_view()
            .and_then(|view| view.changes.changes.get(change))
            .and_then(|change| change.new_path.clone().or_else(|| change.old_path.clone()));
        let changed = if let Some(tab) = self.tabs.get_mut(id) {
            let current = tab.point().clone();
            if current.line != line || current.line_file != path {
                let mut next = current;
                next.line = line;
                next.line_file = path;
                tab.navigation.update_current(next);
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            self.mark_session_dirty();
        }
        changed
    }

    fn request_more_diff(&mut self) {
        let Some(tab) = self.tabs.active_tab() else {
            return;
        };
        let Some(data) = self.views.get_mut(&tab.id) else {
            return;
        };
        let Some(view) = data.view.as_ref() else {
            return;
        };
        let offset = view.files.len() + view.file_failures.len();
        if data.diff_loading
            || data.loading
            || self.selection.contains_key(&tab.id)
            || offset >= view.changes.changes.len()
            || data
                .diff_signature
                .is_none_or(|sig| sig.generation != tab.generation.0 || sig.single)
        {
            return;
        }
        // Find needs the entire comparison. One streamed pass avoids
        // repeatedly rebuilding and searching the same prefix.
        let end = if self.find.open && !self.find.query.text.is_empty() {
            view.changes.changes.len()
        } else {
            offset + crate::load::PAGE_SIZE
        };
        data.diff_loading = true;
        self.backend.request_diff_page(
            Ticket {
                tab: tab.id,
                generation: tab.generation,
            },
            tab.registration,
            &tab.worktree,
            view.changes.clone(),
            offset..end,
            self.limits.clone(),
        );
    }

    /// Marks the files whose diff rows are on screen read, and follows the
    /// current file in Changes (`docs/spec.md:63`, `docs/spec.md:67`).
    pub fn mark_visible_diff(&mut self, range: std::ops::Range<usize>) -> bool {
        if !range.is_empty()
            && range.end.saturating_add(range.len()) >= self.active_diff().row_count()
        {
            self.request_more_diff();
        }
        let Some(tab_id) = self.tabs.active() else {
            return false;
        };
        if self.tabs.get(tab_id).map(|tab| tab.point().mode) != Some(SourceMode::Diff) {
            return false;
        }
        if range.start >= range.end {
            return false;
        }
        let single = self.active_diff().only().is_some();
        let single_change = if single {
            self.selected_change_index()
        } else {
            None
        };
        let mut visible: Vec<usize> = Vec::new();
        let mut first: Option<(usize, u32)> = None;
        for row in range {
            let Some(meta) = self.active_diff().row_meta(row) else {
                continue;
            };
            let change = if single {
                single_change
            } else {
                self.diff_changes().get(meta.file).copied()
            };
            let Some(change) = change else {
                continue;
            };
            if !visible.contains(&change) {
                visible.push(change);
            }
            if first.is_none()
                && let Some(line) = meta.new_line.or(meta.old_line)
            {
                first = Some((change, line));
            }
        }
        let mut changed = false;
        if let Some((change, line)) = first {
            changed |= self.note_diff_position(change, line);
        }
        if !single
            && let Some(change) = visible.first().copied()
            && self.visible_change.get(&tab_id) != Some(&change)
        {
            self.visible_change.insert(tab_id, change);
            self.follow_change = true;
            changed = true;
        }
        if !self.mark_reads {
            // The view was refreshed by the watcher or on tab return; showing it
            // again is not reading it (`docs/spec.md:69`).
            return changed;
        }
        let mut marks: Vec<(gitto_core::ReadKey, gitto_core::ReadStamp, usize)> = Vec::new();
        {
            let Some(view) = self.views.get(&tab_id).and_then(|data| data.view.as_ref()) else {
                return changed;
            };
            for change in &visible {
                let loaded = if single {
                    view.file.as_ref()
                } else {
                    view.files
                        .iter()
                        .find(|(index, _)| index == change)
                        .map(|(_, file)| file)
                };
                let Some(loaded) = loaded else {
                    continue;
                };
                let read = self
                    .tabs
                    .get(tab_id)
                    .is_some_and(|tab| tab.reads.is_read(&loaded.key, &loaded.stamp));
                if !read {
                    marks.push((loaded.key.clone(), loaded.stamp.clone(), *change));
                }
            }
        }
        if marks.is_empty() {
            return changed;
        }
        if let Some(tab) = self.tabs.get_mut(tab_id) {
            for (key, stamp, _) in &marks {
                tab.reads.mark(key.clone(), stamp.clone());
            }
        }
        let marked: Vec<usize> = marks.iter().map(|(_, _, change)| *change).collect();
        if let Some(view) = self
            .views
            .get_mut(&tab_id)
            .and_then(|data| data.view.as_mut())
        {
            for change in marked {
                if let Some(read) = view.read_rows.get_mut(change) {
                    *read = true;
                }
            }
        }
        self.persist_reads();
        true
    }

    pub fn select_commit_index(&mut self, oid: Option<&str>) {
        let oid = oid.and_then(|text| gitto_core::Oid::from_hex(text).ok());
        self.select_commit(oid);
    }

    pub fn open_registration(&mut self, registration: u64) {
        let Some(entry) = self.registry.get(registration) else {
            return;
        };
        let worktree = entry.worktree.clone();
        if let Some(tab) = self.tabs.tab_of_registration(registration) {
            let id = tab.id;
            self.close_overlay();
            self.activate_tab(id);
            return;
        }
        self.close_overlay();
        if Repository::discover(&worktree).is_err() {
            self.overlay = Overlay::MissingRepository { registration };
            return;
        }
        self.registry.touch(registration, now_seconds());
        let restored = self.stored_tab(registration, &worktree);
        self.open_tab(registration, worktree, restored);
        self.persist_all();
    }

    pub fn relocate_registration(&mut self, registration: u64, pick: bool) {
        let _ = pick;
        self.relocate = Some(registration);
        self.want_folder_pick = true;
        self.close_overlay();
    }

    /// Sets up a pending relocate target after the folder picker answered.
    fn finish_relocate(&mut self, path: &Path) {
        let Some(registration) = self.relocate.take() else {
            return;
        };
        match Repository::discover(path) {
            Ok(repo) => {
                self.registry
                    .set_worktree(registration, repo.worktree(), now_seconds());
                for tab in self.tabs.entries_mut() {
                    if tab.registration == registration {
                        tab.worktree = repo.worktree().to_path_buf();
                        tab.navigation = Navigation::new(ViewPoint::file(ViewRequest::WorkingTree));
                        tab.reads = Default::default();
                    }
                }
                self.persist_all();
                self.reload_active();
            }
            Err(error) => self.notify_error(error.to_string()),
        }
    }

    fn reload_active(&mut self) {
        if let Some(active) = self.tabs.active() {
            self.start_watch(
                self.tabs
                    .get(active)
                    .map(|tab| tab.registration)
                    .unwrap_or_default(),
            );
            self.reload_explicit(active);
        }
    }

    pub fn history_for_active(&self) -> Option<&HistoryPage> {
        self.tabs.active().and_then(|id| self.history.get(&id))
    }

    pub fn limits(&self) -> &ReadLimits {
        &self.limits
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // The window is going away: write what the debounce still holds, so a
        // position moved just before closing is not lost.
        if self.session_dirty.is_some() {
            self.persist_session();
        }
        if self.reads_dirty.is_some() {
            self.persist_reads();
        }
    }
}

/// What a diff was built from; the model is rebuilt only when one of these changes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DiffSignature {
    tab: u64,
    generation: u64,
    mode: SourceMode,
    single: bool,
    layout: DiffLayout,
    wrap: bool,
}

impl DiffSignature {
    /// Whether two signatures describe the same underlying diff files, differing
    /// only in display options (`layout`, `wrap`).
    fn same_source(&self, other: &DiffSignature) -> bool {
        self.tab == other.tab
            && self.generation == other.generation
            && self.mode == other.mode
            && self.single == other.single
    }
}

/// Preserve interaction with the existing prefix when Rune reindexes rows.
fn append_diffs(diff: &mut DiffState, page: Vec<FileDiff>) {
    let cursor = diff.cursor();
    let selection = diff.selection();
    let collapsed: Vec<_> = (0..diff.files().len())
        .filter(|&file| diff.collapsed(file))
        .collect();
    // Rune resets gap folds when installing a new file vector. Save only
    // explicitly revealed ranges, including which end was opened.
    use rune_kit::diff::{EXPAND_STEP, Expand};
    let mut reveals = Vec::new();
    for (i, file) in diff.files().iter().enumerate() {
        if file.hunks.is_empty() {
            continue;
        }
        let mut start = 1;
        for gap in 0..=file.hunks.len() {
            let end = file
                .hunks
                .get(gap)
                .map_or_else(|| file.old_len().unwrap_or(0) + 1, |h| h.first(Side::Old));
            let len = end.saturating_sub(start);
            if let Some(hidden) = diff.hidden(i, gap)
                && hidden < len
            {
                if hidden == 0 {
                    reveals.push((i, gap, Expand::All));
                } else {
                    let mut top = start;
                    for _ in 0..(len - hidden) / EXPAND_STEP {
                        let how = if diff.row_of_line(i, Side::Old, top).is_some() {
                            top += EXPAND_STEP;
                            Expand::Down
                        } else {
                            Expand::Up
                        };
                        reveals.push((i, gap, how));
                    }
                }
            }
            if let Some(h) = file.hunks.get(gap) {
                start = h.first(Side::Old) + h.old_count;
            }
        }
    }
    let mut files = diff.take_files();
    files.extend(page);
    diff.set_files(files);
    for (file, gap, how) in reveals {
        diff.expand(file, gap, how);
    }
    for file in collapsed {
        diff.set_collapsed(file, true);
    }
    diff.set_cursor(cursor);
    diff.set_selection(selection);
}

/// Where a rebuilt Content pane should scroll to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreTarget {
    Diff { file: usize, line: u32 },
    File { line: u32 },
}

/// The change a selection points at, for the diff header and read rows.
fn change_for_selection<'a>(
    view: &'a LoadedView,
    selection: Option<&Selection>,
) -> Option<&'a FileChange> {
    match selection? {
        Selection::Change(id) => {
            let index = change_index(&view.comparison, &view.changes, id)?;
            view.changes.changes.get(index)
        }
        Selection::Path(path) => view.changes.changes.iter().find(|change| {
            change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
        }),
    }
}

/// The version of a file the Content pane shows as text: the new side, or the
/// old side of a deletion.
pub(crate) fn file_side(file: &LoadedFile, side: VersionSide) -> &gitto_core::SideContent {
    match side {
        VersionSide::Old => &file.view.old,
        VersionSide::New if matches!(file.view.new.state, gitto_core::ContentState::Absent) => {
            &file.view.old
        }
        VersionSide::New => &file.view.new,
    }
}

fn file_side_text(file: &LoadedFile, side: VersionSide) -> Option<&str> {
    crate::load::side_text(file_side(file, side))
}

/// Byte size of one loaded version, as shown in the footer.
///
/// Text, binary and too-large versions carry their true size
/// (`ContentState::Binary`/`TooLarge` record it even when the bytes were
/// not kept); a symlink's size is its target string. An absent or
/// unreadable version, and a submodule (a commit, not bytes), have none.
pub(crate) fn content_size(state: &gitto_core::ContentState) -> Option<u64> {
    use gitto_core::ContentState;
    match state {
        ContentState::Text { bytes } => Some(bytes.len() as u64),
        ContentState::Binary { size, .. } | ContentState::TooLarge { size, .. } => Some(*size),
        ContentState::Symlink { target } => Some(target.len() as u64),
        ContentState::Submodule { .. } | ContentState::Absent | ContentState::Unreadable { .. } => {
            None
        }
    }
}

/// Classifies one side of an image comparison without decoding it
/// (`docs/spec.md:59`: 空・サイズ超過・バイナリ・失敗を区別する).
pub fn image_state(path: &str, content: &gitto_core::ContentState) -> ImageState {
    use gitto_core::ContentState;
    match content {
        ContentState::Absent => ImageState::Missing,
        ContentState::TooLarge { size, .. } => ImageState::TooLarge { size: *size },
        ContentState::Unreadable { failure } => ImageState::Unreadable(failure.to_string()),
        ContentState::Text { bytes } if bytes.is_empty() => ImageState::Empty,
        ContentState::Text { .. } => ImageState::NotAnImage,
        ContentState::Binary { size, full, .. } => match full {
            None => ImageState::TooLarge { size: *size },
            Some(bytes) if is_image(path, bytes) => ImageState::Image,
            Some(_) => ImageState::Unsupported,
        },
        ContentState::Symlink { .. } | ContentState::Submodule { .. } => ImageState::Unsupported,
    }
}

/// Why an image side is not drawn, in the user's terms.
pub fn image_state_label(state: &ImageState) -> Option<String> {
    match state {
        ImageState::Missing => Some("This side has no file.".to_owned()),
        ImageState::Empty => Some("Empty file.".to_owned()),
        ImageState::TooLarge { size } => Some(format!(
            "Too large to show: {} MiB is over the limit.",
            size / (1024 * 1024)
        )),
        ImageState::Unreadable(failure) => Some(format!("The file could not be read: {failure}")),
        ImageState::Unsupported => Some("Binary file in a format with no preview.".to_owned()),
        ImageState::NotAnImage => Some("Not an image.".to_owned()),
        ImageState::Image => None,
    }
}

/// Extensions the image viewer can try, matching the decoders Rune ships.
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "avif", "heic", "heif",
    "jxl", "exr", "svg", "svgz", "ktx2",
];

/// Whether the path names an image and the bytes look like one.
///
/// The extension decides, with a magic-number fallback so a renamed image still
/// previews while arbitrary binaries stay "no preview".
fn is_image(path: &str, bytes: &[u8]) -> bool {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase());
    if let Some(extension) = &extension
        && IMAGE_EXTENSIONS.contains(&extension.as_str())
    {
        return true;
    }
    image_magic(bytes)
}

fn image_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
        || bytes.starts_with(b"BM")
        || {
            let head = String::from_utf8_lossy(&bytes[..bytes.len().min(64)]).to_lowercase();
            head.trim_start().starts_with("<svg") || head.contains("<svg ")
        }
}

/// One endpoint as the status bar and the Compare overlay name it.
pub fn endpoint_label(endpoint: &Endpoint) -> String {
    match endpoint {
        Endpoint::Head => "HEAD".to_owned(),
        Endpoint::Branch(name) => name.clone(),
        Endpoint::Tag(name) => name.clone(),
        Endpoint::Commit(oid) => oid.to_hex().chars().take(8).collect(),
        Endpoint::Index => "Index".to_owned(),
        Endpoint::Worktree => "Working Tree".to_owned(),
        Endpoint::Empty => "Empty".to_owned(),
    }
}

/// One row of the Changes pane.
#[derive(Clone)]
pub enum ChangeItem {
    Folder {
        key: (u64, &'static str, RepoPath),
        folded: bool,
        unread: bool,
        depth: usize,
    },
    Group {
        label: &'static str,
        additions: u32,
        deletions: u32,
    },
    Change {
        index: usize,
        depth: usize,
    },
}

/// One directory of the Changes tree: the folders and files directly under
/// it, with `unread` propagated from every descendant file.
struct ChangeFolder {
    path: RepoPath,
    folders: BTreeMap<RepoPath, ChangeFolder>,
    files: Vec<usize>,
    unread: bool,
}

fn insert_change(
    folders: &mut BTreeMap<RepoPath, ChangeFolder>,
    root_files: &mut Vec<usize>,
    path: &RepoPath,
    index: usize,
    unread: bool,
) {
    let folder_paths: Vec<RepoPath> = path
        .as_bytes()
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'/')
        .map(|(slash, _)| {
            RepoPath::parse(&path.as_bytes()[..slash])
                .expect("a prefix of a valid RepoPath is a valid RepoPath")
        })
        .collect();
    insert_change_into(folders, root_files, &folder_paths, index, unread);
}

fn insert_change_into(
    folders: &mut BTreeMap<RepoPath, ChangeFolder>,
    files: &mut Vec<usize>,
    folder_paths: &[RepoPath],
    index: usize,
    unread: bool,
) {
    let Some((first, rest)) = folder_paths.split_first() else {
        files.push(index);
        return;
    };
    let folder = folders
        .entry(first.clone())
        .or_insert_with(|| ChangeFolder {
            path: first.clone(),
            folders: BTreeMap::new(),
            files: Vec::new(),
            unread: false,
        });
    if unread {
        folder.unread = true;
    }
    insert_change_into(&mut folder.folders, &mut folder.files, rest, index, unread);
}

fn push_change_folder(
    items: &mut Vec<ChangeItem>,
    folder: &ChangeFolder,
    depth: usize,
    tab: u64,
    label: &'static str,
    folded_changes: &BTreeSet<(u64, &'static str, RepoPath)>,
) {
    let key = (tab, label, folder.path.clone());
    let folded = folded_changes.contains(&key);
    items.push(ChangeItem::Folder {
        key,
        folded,
        unread: folder.unread,
        depth,
    });
    if folded {
        return;
    }
    for child in folder.folders.values() {
        push_change_folder(items, child, depth + 1, tab, label, folded_changes);
    }
    items.extend(folder.files.iter().map(|&index| ChangeItem::Change {
        index,
        depth: depth + 1,
    }));
}

/// One visible row of the file tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub path: RepoPath,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    /// The change kind the row's status dot takes its colour from, if the
    /// path changed at all. See `mark_status` for how a mark that carries
    /// several kinds (staged and unstaged, or a whole folder) reduces to one.
    pub status: Option<ChangeStatus>,
    pub unread: bool,
}

/// The one status a tree row's dot shows for a node's mark.
///
/// A mark can hold a staged and an unstaged status at once (a file staged
/// then edited again), and a folder's mark merges its descendants'
/// (`gitto-core` keeps the first status seen in each slot). The dot shows,
/// in order: a conflict, then the unstaged status — index against disk, the
/// side the tree itself displays — then the staged one. `None` exactly when
/// the mark is not changed, so who shows a dot is unchanged.
fn mark_status(mark: Option<&ChangeMark>) -> Option<ChangeStatus> {
    let mark = mark?;
    if mark.conflicted {
        Some(ChangeStatus::Conflicted)
    } else {
        mark.unstaged.or(mark.staged)
    }
}

fn folders_first<'a>(
    nodes: impl Iterator<Item = &'a TreeNode> + Clone,
) -> impl Iterator<Item = &'a TreeNode> {
    nodes
        .clone()
        .filter(|n| n.kind == NodeKind::Directory)
        .chain(nodes.filter(|n| n.kind != NodeKind::Directory))
}

/// What one pass over the tree collects for the row builder.
///
/// The rows used to walk every subtree for every folder row and scan the whole
/// change list for every file row; these sets are filled by one visit per node
/// and one visit per changed path instead.
#[derive(Default)]
struct TreeWalk<'a> {
    /// Changed paths whose change row is not read.
    unread_paths: HashSet<&'a RepoPath>,
    /// Folders with an unread descendant.
    unread_folders: HashSet<&'a RepoPath>,
    /// Folders whose own path or a descendant matches the filter.
    matched_folders: HashSet<&'a RepoPath>,
    /// Files whose path matches the filter.
    matched_files: HashSet<&'a RepoPath>,
}

/// Fills `walk` bottom-up: every node is visited once.
///
/// Returns whether the subtree holds an unread change and whether the filter
/// matches the node or one of its descendants.
fn widen_tree<'a>(node: &'a TreeNode, query: &str, walk: &mut TreeWalk<'a>) -> (bool, bool) {
    let is_dir = node.kind == NodeKind::Directory;
    // Only a filter needs the lowercase paths; an empty one matches everything.
    let mut matches = !query.is_empty() && node.path.display().to_lowercase().contains(query);
    let mut unread = !is_dir && walk.unread_paths.contains(&node.path);
    if is_dir {
        for child in &node.children {
            let (child_unread, child_matches) = widen_tree(child, query, walk);
            unread |= child_unread;
            matches |= child_matches;
        }
        if unread {
            walk.unread_folders.insert(&node.path);
        }
        if matches {
            walk.matched_folders.insert(&node.path);
        }
    } else if matches {
        walk.matched_files.insert(&node.path);
    }
    (unread, matches)
}

/// Pushes the rows of one node and, when it is open, of its children.
fn push_tree_rows<'a>(
    rows: &mut Vec<TreeRow>,
    node: &'a TreeNode,
    depth: usize,
    expanded: &BTreeSet<RepoPath>,
    query: &str,
    walk: &TreeWalk<'a>,
) {
    let is_dir = node.kind == NodeKind::Directory;
    let filtered = !query.is_empty();
    if is_dir {
        let matched = walk.matched_folders.contains(&node.path);
        if filtered && !matched {
            return;
        }
        rows.push(TreeRow {
            path: node.path.clone(),
            name: node.name.clone(),
            depth,
            is_dir,
            status: mark_status(node.mark.as_ref()),
            unread: walk.unread_folders.contains(&node.path),
        });
        // A filter opens the folders that lead to a match.
        if expanded.contains(&node.path) || (filtered && matched) {
            for child in folders_first(node.children.iter()) {
                push_tree_rows(rows, child, depth + 1, expanded, query, walk);
            }
        }
    } else {
        if filtered && !walk.matched_files.contains(&node.path) {
            return;
        }
        rows.push(TreeRow {
            path: node.path.clone(),
            name: node.name.clone(),
            depth,
            is_dir,
            status: mark_status(node.mark.as_ref()),
            unread: walk.unread_paths.contains(&node.path),
        });
    }
}

/// The flattened rows of a loaded view, respecting expansion.
fn build_tree_rows(view: &LoadedView, expanded: &BTreeSet<RepoPath>, query: &str) -> Vec<TreeRow> {
    let mut walk = TreeWalk::default();
    for (index, change) in view.changes.changes.iter().enumerate() {
        if view.read_rows.get(index).copied().unwrap_or(false) {
            continue;
        }
        if let Some(path) = &change.new_path {
            walk.unread_paths.insert(path);
        }
        if let Some(path) = &change.old_path {
            walk.unread_paths.insert(path);
        }
    }
    for node in view.tree.roots() {
        widen_tree(node, query, &mut walk);
    }
    let mut rows = Vec::new();
    for node in folders_first(view.tree.roots()) {
        push_tree_rows(&mut rows, node, 0, expanded, query, &walk);
    }
    rows
}

/// The Changes list of a loaded view with its group headers
/// (`docs/spec.md:63`).
fn build_change_items(
    view: &LoadedView,
    tab: u64,
    commit_view: bool,
    compare_view: bool,
    folded_changes: &BTreeSet<(u64, &'static str, RepoPath)>,
) -> Vec<ChangeItem> {
    let mut items: Vec<ChangeItem> = Vec::new();
    let group_of = |change: &FileChange, has_conflicts: bool| -> &'static str {
        if has_conflicts && change.status == gitto_core::ChangeStatus::Conflicted {
            return "Conflicts";
        }
        match change.row {
            gitto_core::ChangeRow::Staged | gitto_core::ChangeRow::Unstaged => "Tracked",
            gitto_core::ChangeRow::Single => {
                if change.status == gitto_core::ChangeStatus::Untracked {
                    "Untracked"
                } else if commit_view {
                    "Commit"
                } else if compare_view {
                    "Compare"
                } else {
                    "Tracked"
                }
            }
        }
    };
    for (label, _) in [
        ("Conflicts", 0),
        ("Tracked", 1),
        ("Untracked", 2),
        ("Commit", 3),
        ("Compare", 4),
    ] {
        let group: Vec<usize> = view
            .changes
            .changes
            .iter()
            .enumerate()
            .filter(|(_, change)| group_of(change, view.changes.has_conflicts) == label)
            .map(|(index, _)| index)
            .collect();
        if group.is_empty() {
            continue;
        }
        let additions = group
            .iter()
            .filter_map(|index| view.changes.changes.get(*index))
            .map(|change| change.additions)
            .sum();
        let deletions = group
            .iter()
            .filter_map(|index| view.changes.changes.get(*index))
            .map(|change| change.deletions)
            .sum();
        items.push(ChangeItem::Group {
            label,
            additions,
            deletions,
        });
        let mut folders = BTreeMap::<RepoPath, ChangeFolder>::new();
        let mut root_files = Vec::new();
        for index in group {
            let change = &view.changes.changes[index];
            let unread = !view.read_rows.get(index).copied().unwrap_or(false);
            match change.new_path.as_ref().or(change.old_path.as_ref()) {
                Some(path) => insert_change(&mut folders, &mut root_files, path, index, unread),
                None => root_files.push(index),
            }
        }
        for folder in folders.values() {
            push_change_folder(&mut items, folder, 0, tab, label, folded_changes);
        }
        items.extend(
            root_files
                .into_iter()
                .map(|index| ChangeItem::Change { index, depth: 0 }),
        );
    }
    items
}

/// What a tree row list was built from; an unchanged frame reuses the rows.
struct TreeInputs {
    tab: u64,
    generation: u64,
    query: String,
    expanded: BTreeSet<RepoPath>,
    read_rows: Vec<bool>,
}

impl TreeInputs {
    fn matches(
        &self,
        tab: u64,
        generation: u64,
        query: &str,
        expanded: &BTreeSet<RepoPath>,
        read_rows: &[bool],
    ) -> bool {
        self.tab == tab
            && self.generation == generation
            && self.query == query
            && self.expanded == *expanded
            && self.read_rows.as_slice() == read_rows
    }
}

/// What a Changes list was built from; an unchanged frame reuses the rows.
struct ChangeInputs {
    tab: u64,
    generation: u64,
    commit_view: bool,
    compare_view: bool,
    read_rows: Vec<bool>,
    folded: BTreeSet<(u64, &'static str, RepoPath)>,
}

impl ChangeInputs {
    fn matches(
        &self,
        tab: u64,
        generation: u64,
        commit_view: bool,
        compare_view: bool,
        read_rows: &[bool],
        folded: &BTreeSet<(u64, &'static str, RepoPath)>,
    ) -> bool {
        self.tab == tab
            && self.generation == generation
            && self.commit_view == commit_view
            && self.compare_view == compare_view
            && self.read_rows.as_slice() == read_rows
            && self.folded == *folded
    }
}

/// The pane rows the last frame built, with the state they were built from.
#[derive(Default)]
struct DerivedRows {
    tree: Option<(TreeInputs, Vec<TreeRow>)>,
    changes: Option<(ChangeInputs, Vec<ChangeItem>)>,
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// How long a high-frequency change (a reading position, a pane divider) waits
/// before the session is written.
const PERSIST_DEBOUNCE: Duration = Duration::from_millis(500);

/// Whether a save requested at `at` has waited out [`PERSIST_DEBOUNCE`].
fn persist_due(at: Instant) -> bool {
    at.elapsed() >= PERSIST_DEBOUNCE
}

/// Whether a watched change can alter what the tab shows.
///
/// A fixed commit is read from the object database, so a file changing under
/// the working directory leaves it exactly as it was; only HEAD, the index and
/// the refs around it can change what it resolves to (`docs/spec.md:45`).
fn watch_matters(event: &WatchEvent, request: &ViewRequest) -> bool {
    !(matches!(request, ViewRequest::Commit(_))
        && event.signal.worktree
        && !event.signal.git_metadata)
}

/// Whether a loaded view was read for the comparison the tab is on.
///
/// A revision is resolved into a comparison of its endpoint with itself, so it
/// is the same comparison a direct Compare of that endpoint with itself reads.
fn comparison_matches(view: &LoadedView, request: &ViewRequest) -> bool {
    match request {
        ViewRequest::WorkingTree => view.comparison.kind == ComparisonKind::WorkingTree,
        ViewRequest::Staged => view.comparison.kind == ComparisonKind::Staged,
        ViewRequest::Unstaged => view.comparison.kind == ComparisonKind::Unstaged,
        ViewRequest::Untracked => view.comparison.kind == ComparisonKind::Untracked,
        ViewRequest::Commit(oid) => {
            matches!(&view.comparison.kind, ComparisonKind::Commit { commit } if commit == oid)
        }
        ViewRequest::Compare(spec) => matches!(
            &view.comparison.kind,
            ComparisonKind::Compare { from, to, mode }
                if from == &spec.from && to == &spec.to && mode == &spec.mode
        ),
        ViewRequest::Revision(endpoint) => matches!(
            &view.comparison.kind,
            ComparisonKind::Compare { from, to, mode }
                if from == endpoint && to == endpoint && *mode == CompareMode::Direct
        ),
    }
}

/// Drops a watcher off the UI thread: its `Drop` stops the file events and
/// joins the debounce thread, which may be waiting out a window.
fn discard_watcher(watcher: Watcher) {
    let _ = std::thread::Builder::new()
        .name("gitto-watch-stop".to_owned())
        .spawn(move || drop(watcher));
}

/// Starts the window's one toast timer and returns the handle that re-arms it.
///
/// The thread waits for the next deadline, wakes the window once it passes and
/// waits again; it ends when the window drops the handle.
fn start_toast_timer(waker: Waker) -> std::sync::mpsc::Sender<Instant> {
    use std::sync::mpsc::RecvTimeoutError;
    let (deadline_tx, deadline_rx) = std::sync::mpsc::channel::<Instant>();
    let _ = std::thread::Builder::new()
        .name("gitto-toast-timer".to_owned())
        .spawn(move || {
            while let Ok(mut deadline) = deadline_rx.recv() {
                loop {
                    // A newer notice pushes the deadline; the latest one wins.
                    while let Ok(next) = deadline_rx.try_recv() {
                        deadline = next;
                    }
                    let now = Instant::now();
                    if deadline <= now {
                        waker();
                        break;
                    }
                    match deadline_rx.recv_timeout(deadline - now) {
                        Ok(next) => deadline = next,
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        });
    deadline_tx
}

/// Links `bin/gitto` to this app's launcher without ever replacing a file the
/// user put there (`docs/spec.md:23`).
///
/// Only a symbolic link to the same launcher (the previous install) may be
/// replaced. The new link is created beside the destination and renamed over it,
/// so a failed install leaves the old entry in place.
#[cfg(unix)]
fn install_launcher_link(launcher: &Path, bin: &Path) -> Result<PathBuf, String> {
    if !launcher.is_file() {
        return Err(format!("gitto was not found: {}", launcher.display()));
    }
    std::fs::create_dir_all(bin).map_err(|error| error.to_string())?;
    let link = bin.join("gitto");
    match std::fs::symlink_metadata(&link) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let target = std::fs::read_link(&link).map_err(|error| error.to_string())?;
            let same = target == launcher
                || match (
                    std::fs::canonicalize(&target),
                    std::fs::canonicalize(launcher),
                ) {
                    (Ok(target), Ok(launcher)) => target == launcher,
                    _ => false,
                };
            if !same {
                return Err(format!(
                    "{} already exists and is not this app's gitto launcher. It was left unchanged.",
                    link.display()
                ));
            }
        }
        Ok(_) => {
            return Err(format!(
                "{} already exists and is not this app's gitto launcher. It was left unchanged.",
                link.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let temporary = bin.join(format!(".gitto-install-{}", std::process::id()));
    let _ = std::fs::remove_file(&temporary);
    if let Err(error) = std::os::unix::fs::symlink(launcher, &temporary) {
        return Err(error.to_string());
    }
    if let Err(error) = std::fs::rename(&temporary, &link) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!(
            "could not install {}: {error}. The existing entry was left unchanged.",
            link.display()
        ));
    }
    Ok(link)
}

#[cfg(not(unix))]
fn install_launcher_link(_launcher: &Path, _bin: &Path) -> Result<PathBuf, String> {
    Err("installing the gitto launcher is only supported on Unix".to_string())
}

/// A commit time as a UTC calendar date, without a date crate.
pub fn format_time(at: i64) -> String {
    let days = at.div_euclid(86_400);
    let seconds = at.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60
    )
}

/// The window's keyboard handling: keys the focused part left unhandled
/// (`crates/rune/README.md`, "Key routing").
pub fn handle_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(shortcut) = state.shortcut_for(event) else {
        return false;
    };
    match shortcut {
        Shortcut::Dismiss => {
            if !matches!(state.overlay, Overlay::None) {
                state.close_overlay();
                true
            } else if state.find.open {
                state.close_find();
                true
            } else {
                false
            }
        }
        Shortcut::NewTab => {
            state.open_new_tab_overlay();
            true
        }
        Shortcut::CloseTab => {
            if let Some(id) = state.tabs.active() {
                state.close_tab(id);
                true
            } else {
                false
            }
        }
        Shortcut::Settings => {
            state.open_settings();
            true
        }
        Shortcut::Find => {
            if state.find.open {
                state.close_find();
            } else {
                state.open_find();
            }
            true
        }
        Shortcut::Search => {
            state.open_search();
            true
        }
        Shortcut::Back => {
            state.back();
            true
        }
        Shortcut::Forward => {
            state.forward();
            true
        }
        Shortcut::NextChange => state.active_diff_mut().next_hunk(true, tx),
        Shortcut::PreviousChange => state.active_diff_mut().next_hunk(false, tx),
        Shortcut::ToggleDiff => {
            let next = match state.tabs.active_tab().map(|tab| tab.point().mode) {
                Some(SourceMode::Diff) => SourceMode::File,
                _ => SourceMode::Diff,
            };
            state.set_mode(next);
            true
        }
        Shortcut::Focus => {
            state.toggle_focus();
            true
        }
        Shortcut::NextTab => {
            state.cycle_tab(true);
            true
        }
        Shortcut::PreviousTab => {
            state.cycle_tab(false);
            true
        }
        Shortcut::Compare => {
            state.open_compare();
            true
        }
    }
}

/// Runs the IPC server for this process, or reports that another instance owns
/// the endpoint. `Ok(None)` means a window without IPC (headless tooling).
pub fn start_server(
    shared: Arc<Shared>,
    headless: bool,
) -> Result<Option<Server>, ipc::ServerError> {
    if headless {
        return Ok(None);
    }
    let handler = move |request| {
        shared.push(request);
        Ok(())
    };
    Server::start(handler).map(Some)
}

/// Forwards `activate` to a running window and returns whether it was accepted.
pub fn forward_activate() -> bool {
    let Ok(endpoint) = ipc::endpoint() else {
        return false;
    };
    matches!(
        ipc::send(&endpoint, &ipc::activate_request()),
        Ok(ipc::Reply::Ok)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn state() -> State {
        State::new(Prefs::memory(), Arc::new(Shared::default()), None)
    }

    #[test]
    fn toasts_expire_on_their_own_timers_and_dedup() {
        let mut state = state();
        state.clock = 10.0;
        state.notify_info("note");
        state.notify_error("boom");
        state.notify_error("boom");
        assert_eq!(
            state.toasts.len(),
            2,
            "a repeated toast refreshes, not stacks"
        );
        assert!(!state.expire_toasts(), "nothing is due at push time");

        state.clock = 10.0 + INFO_TOAST_SECS + 0.1;
        assert!(state.expire_toasts());
        assert_eq!(state.toasts.len(), 1);
        assert_eq!(state.toasts[0].severity, ToastSeverity::Error);

        state.clock = 10.0 + ERROR_TOAST_SECS + 0.1;
        assert!(state.expire_toasts());
        assert!(state.toasts.is_empty(), "errors auto-dismiss too");
    }

    #[test]
    fn a_toast_can_be_dismissed_early_and_searching_ends_with_its_outcome() {
        let (mut state, id, _dir) = state_with_file_view(false);
        state.open_search();
        state.search_mut().query.text = "three".into();
        state.run_search();
        assert!(state.searching(), "pending while the search runs");
        assert!(state.toasts.is_empty(), "Searching… is no timed toast");

        let request = state.search().request.clone().expect("the search request");
        let ticket = Ticket {
            tab: id,
            generation: state.tabs.get(id).unwrap().generation,
        };
        let path = RepoPath::parse(b"a.txt").unwrap();
        assert!(state.apply_search(
            ticket,
            request,
            Ok(gitto_core::SearchResults {
                hits: vec![gitto_core::SearchHit {
                    path,
                    line: 3,
                    text: b"three".to_vec(),
                }],
                truncated: false,
            }),
        ));
        assert!(!state.searching(), "the outcome ends Searching… at once");
        assert_eq!(state.toasts.len(), 1, "the result toast supersedes it");
        assert_eq!(state.toasts[0].text, "1 matches");
        assert_eq!(state.toasts[0].severity, ToastSeverity::Info);

        let id = state.toasts[0].id;
        state.dismiss_toast(id);
        assert!(state.toasts.is_empty());
    }

    fn git(repo: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn revision_choices_include_local_branches_and_tags() {
        let dir = diff_fixture();
        git(dir.path(), &["branch", "feature/a"]);
        git(dir.path(), &["tag", "feature/a"]);
        let repo = Repository::discover(dir.path()).unwrap();
        let choices = repo.named_revisions().unwrap();
        let branch = repo.current_branch().unwrap().unwrap();
        assert!(choices.contains(&(Endpoint::Branch(branch), true)));
        git(dir.path(), &["switch", "--detach", "-q"]);
        assert_eq!(repo.current_branch().unwrap(), None);
        assert_eq!(choices.iter().filter(|(_, current)| *current).count(), 1);
        for endpoint in [
            Endpoint::Branch("feature/a".into()),
            Endpoint::Tag("feature/a".into()),
        ] {
            let loaded = crate::load::load_view(
                1,
                dir.path().to_owned(),
                ViewRequest::Revision(endpoint),
                Some(Selection::Path(RepoPath::parse(b"a.txt").unwrap())),
                ReadContext::default(),
            )
            .unwrap();
            assert!(loaded.changes.changes.is_empty());
            assert!(loaded.file.is_some());
            let snapshot = loaded.comparison;
            assert_eq!(snapshot.old, snapshot.new);
            assert!(matches!(snapshot.new, gitto_core::ResolvedEnd::Commit(_)));
        }
        assert!(choices.contains(&(Endpoint::Branch("feature/a".into()), false)));
        assert!(choices.contains(&(Endpoint::Tag("feature/a".into()), false)));
    }

    #[test]
    fn revision_query_filters_shared_names_and_requires_full_hashes() {
        let (mut state, id, _dir) = state_with_file_view(false);
        for len in [40, 64] {
            let mut picker = RevisionPicker {
                tab: id,
                query: TextEdit::default(),
                filter: None,
                hash_len: Some(len),
                pending: None,
                choices: vec![
                    (Endpoint::Branch("release".into()), false),
                    (Endpoint::Tag("release".into()), false),
                ],
            };
            picker.query.text = "Rel".into();
            assert_eq!(picker.matches().count(), 2);
            picker.filter = Some(CompareKind::Tag);
            assert_eq!(
                picker.matches().collect::<Vec<_>>(),
                vec![&picker.choices[1]]
            );
            picker.query.text = "a".repeat(len - 1);
            state.overlay = Overlay::Revisions(Box::new(picker));
            state.submit_revision();
            let Overlay::Revisions(r) = &mut state.overlay else {
                panic!("short ID opened")
            };
            r.query.text.push('a');
            let oid = gitto_core::Oid::from_hex(&r.query.text).unwrap();
            state.submit_revision();
            assert_eq!(
                state.tabs.get(id).unwrap().point().request,
                ViewRequest::Commit(oid)
            );
            assert!(matches!(state.overlay, Overlay::None));
        }
    }

    fn diff_fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "-qm", "first"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(root.join("b.txt"), "new\n").unwrap();
        dir
    }

    fn state_with_file_view(single: bool) -> (State, u64, tempfile::TempDir) {
        let dir = diff_fixture();
        let whole = crate::load::load_view(
            1,
            dir.path().to_path_buf(),
            ViewRequest::WorkingTree,
            None,
            ReadContext::default(),
        )
        .unwrap();
        let selection = single
            .then(|| {
                whole
                    .changes
                    .changes
                    .first()
                    .map(|change| Selection::Change(change_id(&whole.comparison, change)))
            })
            .flatten();
        let view = match &selection {
            Some(selection) => crate::load::load_view(
                1,
                dir.path().to_path_buf(),
                ViewRequest::WorkingTree,
                Some(selection.clone()),
                ReadContext::default(),
            )
            .unwrap(),
            None => whole,
        };
        let mut state = state();
        let id = state.tabs.open(
            1,
            dir.path().to_path_buf(),
            "repo".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        if let Some(selection) = selection {
            state.selection.insert(id, selection);
        }
        state.views.insert(id, TabData::loaded(view));
        state.rebuild_diff(id, None);
        (state, id, dir)
    }

    #[test]
    fn folds_are_restored_from_the_session_without_a_second_layout_record() {
        let mut s = state();
        s.toggle_pane(crate::settings::Pane::Files);
        assert!(
            !crate::persist::SessionSnapshot::load(&s.prefs)
                .layout
                .visibility
                .files
        );
        assert!(
            s.prefs
                .get::<crate::settings::PaneLayout>("layout")
                .is_none()
        );
    }

    #[test]
    fn an_empty_session_starts_with_no_tabs() {
        let state = state();
        assert!(state.tabs.is_empty());
        assert_eq!(state.layout.files, crate::settings::FILES_WIDTH);
    }

    #[test]
    fn a_session_snapshot_restores_order_points_and_selection() {
        let mut prefs = Prefs::memory();
        let mut registry = Registry::default();
        let (registration, _) = registry.register(Path::new("/r/.git"), Path::new("/w/one"), 1);
        prefs.set(crate::persist::REGISTRY_KEY, &registry).unwrap();
        let snapshot = SessionSnapshot {
            tabs: vec![StoredTab {
                registration,
                worktree: PathBuf::from("/w/one"),
                title: "one".into(),
                pinned: false,
                order: 0,
                view: StoredView::Staged,
                file: Some("src/main.rs".into()),
                mode: Some(SourceMode::File),
                side: VersionSide::New,
                line: 12,
                line_file: None,
            }],
            closed: Vec::new(),
            active: Some(registration),
            layout: PaneLayout::default(),
        };
        snapshot.save(&mut prefs).unwrap();
        let state = State::new(prefs, Arc::new(Shared::default()), None);
        let tab = state.tabs.active_tab().expect("the restored tab");
        assert_eq!(tab.point().request, ViewRequest::Staged);
        assert_eq!(tab.point().mode, SourceMode::File);
        assert_eq!(tab.point().line, 12);
        assert_eq!(tab.point().file.as_ref().unwrap().display(), "src/main.rs");
    }

    #[test]
    fn a_session_restores_the_whole_diff_file_and_line() {
        let mut prefs = Prefs::memory();
        let mut registry = Registry::default();
        let (registration, _) = registry.register(Path::new("/r/.git"), Path::new("/w/one"), 1);
        prefs.set(crate::persist::REGISTRY_KEY, &registry).unwrap();
        let snapshot = SessionSnapshot {
            tabs: vec![StoredTab {
                registration,
                worktree: PathBuf::from("/w/one"),
                title: "one".into(),
                pinned: false,
                order: 0,
                view: StoredView::WorkingTree,
                file: None,
                mode: Some(SourceMode::Diff),
                side: VersionSide::New,
                line: 5,
                line_file: Some("src/main.rs".into()),
            }],
            closed: Vec::new(),
            active: Some(registration),
            layout: PaneLayout::default(),
        };
        snapshot.save(&mut prefs).unwrap();
        let state = State::new(prefs, Arc::new(Shared::default()), None);
        let point = state.tabs.active_tab().unwrap().point();
        assert_eq!(point.line, 5);
        assert_eq!(
            point.line_file.as_ref().map(RepoPath::display),
            Some("src/main.rs".to_owned())
        );
        // The next save writes the same position back.
        let mut state = state;
        state.persist_session();
        let saved = SessionSnapshot::load(&state.prefs);
        assert_eq!(saved.tabs[0].line, 5);
        assert_eq!(saved.tabs[0].line_file.as_deref(), Some("src/main.rs"));
    }

    #[test]
    fn unregistering_removes_its_tabs_and_reads_but_keeps_the_repository() {
        let mut prefs = Prefs::memory();
        let mut registry = Registry::default();
        let (registration, _) = registry.register(Path::new("/r/.git"), Path::new("/w/one"), 1);
        prefs.set(crate::persist::REGISTRY_KEY, &registry).unwrap();
        let mut state = State::new(prefs, Arc::new(Shared::default()), None);
        state.tabs.open(
            registration,
            PathBuf::from("/w/one"),
            "one".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        let tab_id = state.tabs.entries()[0].id;
        state.tabs.get_mut(tab_id).unwrap().reads.mark(
            gitto_core::ReadKey::new(
                gitto_core::RegistrationId(registration),
                PathBuf::from("/w/one"),
                gitto_core::ComparisonKey::WorkingTree,
                None,
                Some(RepoPath::parse(b"a").unwrap()),
            ),
            gitto_core::ReadStamp {
                old: gitto_core::SideStamp {
                    presence: gitto_core::Presence::Present,
                    mode: None,
                    digest: None,
                },
                new: gitto_core::SideStamp {
                    presence: gitto_core::Presence::Present,
                    mode: None,
                    digest: None,
                },
            },
        );
        state.unregister(registration);
        assert!(state.tabs.is_empty());
        assert!(state.registry.get(registration).is_none());
        assert!(
            !state
                .reads
                .records
                .iter()
                .any(|record| record.registration == registration)
        );
    }

    #[test]
    fn opening_the_same_worktree_again_focuses_the_open_tab() {
        let mut state = state();
        let mut registry = Registry::default();
        let (registration, _) = registry.register(Path::new("/r/.git"), Path::new("/w/one"), 1);
        state.registry = registry;
        let id = state.tabs.open(
            registration,
            PathBuf::from("/w/one"),
            "one".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        let other = state.tabs.open(
            registration,
            PathBuf::from("/w/one"),
            "one".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        state.tabs.activate(other);
        state.tabs.activate(id);
        assert_eq!(state.tabs.active(), Some(id));
    }

    #[test]
    fn a_tab_strip_reorder_is_saved_as_the_tab_order() {
        let mut state = State::new(Prefs::memory(), Arc::new(Shared::default()), None);
        let mut registrations = Vec::new();
        for worktree in ["/w/one", "/w/two", "/w/three"] {
            let (registration, _) = state.registry.register(
                Path::new(&format!("/r/{worktree}/.git")),
                Path::new(worktree),
                1,
            );
            registrations.push(registration);
            state.tabs.open(
                registration,
                PathBuf::from(worktree),
                worktree.to_owned(),
                ViewPoint::diff(ViewRequest::WorkingTree),
            );
        }
        let before: Vec<u64> = state
            .tabs
            .entries()
            .iter()
            .map(|tab| tab.registration)
            .collect();
        state.persist_session();
        state.reorder_tab(&before[0].to_string(), 0, 2);
        let order: Vec<u64> = state
            .tabs
            .entries()
            .iter()
            .map(|tab| tab.registration)
            .collect();
        assert_eq!(order, vec![before[1], before[2], before[0]]);
        let saved = SessionSnapshot::load(&state.prefs);
        let mut saved: Vec<(u32, u64)> = saved
            .tabs
            .iter()
            .map(|tab| (tab.order, tab.registration))
            .collect();
        saved.sort();
        assert_eq!(
            saved
                .iter()
                .map(|(_, registration)| *registration)
                .collect::<Vec<_>>(),
            order
        );
        assert!(saved.iter().map(|(order, _)| *order).eq(0..3));
        // A reorder naming a tab that is not at `from` is ignored.
        state.reorder_tab(&before[2].to_string(), 0, 2);
        assert_eq!(
            state
                .tabs
                .entries()
                .iter()
                .map(|tab| tab.registration)
                .collect::<Vec<_>>(),
            order
        );
    }

    #[test]
    fn changes_are_nested_by_path_with_folder_depth_and_unread() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let paths = [
            "src/ui.rs",
            "src/ui/chrome.rs",
            "src/ui/panes/changes.rs",
            "src/ui/panes/mod.rs",
            "top.rs",
        ];
        for path in paths {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "one\n").unwrap();
        }
        git(root, &["init", "-q"]);
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "first"]);
        for path in paths {
            std::fs::write(root.join(path), "one\ntwo\n").unwrap();
        }
        let view = crate::load::load_view(
            1,
            root.to_path_buf(),
            ViewRequest::WorkingTree,
            None,
            ReadContext::default(),
        )
        .unwrap();
        let mut state = state();
        let id = state.tabs.open(
            1,
            root.to_path_buf(),
            "repo".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        state.views.insert(id, TabData::loaded(view));
        let outline = |state: &State| -> Vec<String> {
            state
                .change_items()
                .iter()
                .map(|item| match item {
                    ChangeItem::Group { label, .. } => format!("G:{label}"),
                    ChangeItem::Folder {
                        key, unread, depth, ..
                    } => format!(
                        "F{depth}:{}:{}",
                        key.2.display(),
                        if *unread { "unread" } else { "read" }
                    ),
                    ChangeItem::Change { index, depth } => {
                        let change = &state.active_view().unwrap().changes.changes[*index];
                        let path = change
                            .new_path
                            .as_ref()
                            .or(change.old_path.as_ref())
                            .unwrap()
                            .display();
                        format!("C{depth}:{path}")
                    }
                })
                .collect()
        };
        assert_eq!(
            outline(&state),
            [
                "G:Tracked",
                "F0:src:unread",
                "F1:src/ui:unread",
                "F2:src/ui/panes:unread",
                "C3:src/ui/panes/changes.rs",
                "C3:src/ui/panes/mod.rs",
                "C2:src/ui/chrome.rs",
                "C1:src/ui.rs",
                "C0:top.rs",
            ]
        );
        // Every ancestor folder stays unread while one descendant is unread,
        // and returns to read once the last unread descendant is read.
        let deep = {
            let view = state.views.get_mut(&id).unwrap().view.as_mut().unwrap();
            view.read_rows.fill(true);
            let deep = view
                .changes
                .changes
                .iter()
                .position(|change| {
                    change
                        .new_path
                        .as_ref()
                        .is_some_and(|path| path.display() == "src/ui/panes/changes.rs")
                })
                .unwrap();
            view.read_rows[deep] = false;
            deep
        };
        assert_eq!(
            outline(&state)[1..4],
            [
                "F0:src:unread",
                "F1:src/ui:unread",
                "F2:src/ui/panes:unread"
            ]
        );
        state
            .views
            .get_mut(&id)
            .unwrap()
            .view
            .as_mut()
            .unwrap()
            .read_rows[deep] = true;
        assert_eq!(
            outline(&state)[1..4],
            ["F0:src:read", "F1:src/ui:read", "F2:src/ui/panes:read"]
        );
        // Folding a folder folds its whole subtree, not just its direct files.
        state
            .folded_changes
            .insert((id, "Tracked", RepoPath::parse(b"src/ui").unwrap()));
        assert_eq!(
            outline(&state),
            [
                "G:Tracked",
                "F0:src:read",
                "F1:src/ui:read",
                "C1:src/ui.rs",
                "C0:top.rs"
            ]
        );
    }

    #[test]
    fn a_whole_comparison_builds_one_diff_and_follows_the_visible_file() {
        let (mut state, id, _dir) = state_with_file_view(false);
        let changes = state.active_view().unwrap().changes.changes.len();
        assert_eq!(
            state.active_diff().only(),
            None,
            "every file is in the same diff"
        );
        assert_eq!(state.active_diff().files().len(), changes);
        assert_eq!(state.active_diff().mode(), DiffMode::Unified);
        // The view was opened by the user, so its visible rows may be marked read.
        state.mark_reads = true;
        assert!(state.mark_visible_diff(0..2));
        assert_eq!(state.visible_change.get(&id), Some(&0));
        assert!(
            state.active_view().unwrap().read_rows[0],
            "the visible file is marked read"
        );
        state.note_visible_file(1);
        assert_eq!(state.visible_change.get(&id), Some(&1));
    }

    #[test]
    fn the_split_setting_reaches_the_diff_model() {
        let (mut state, id, _dir) = state_with_file_view(false);
        state.settings.diff_layout = DiffLayout::Split;
        state.rebuild_diff(id, None);
        assert_eq!(state.active_diff().mode(), DiffMode::Split);
        state.settings.diff_layout = DiffLayout::Unified;
        state.rebuild_diff(id, None);
        assert_eq!(state.active_diff().mode(), DiffMode::Unified);
    }

    #[test]
    fn a_selected_change_shows_only_its_file_and_keeps_the_saved_line() {
        let (state, _, _dir) = state_with_file_view(true);
        assert_eq!(state.active_diff().only(), Some(0));
        assert_eq!(state.active_diff().files().len(), 1);
        let path = RepoPath::parse(b"a.txt").unwrap();
        assert_eq!(state.diff_file_for_path(Some(&path)), None);
        let (mut state, id, _dir) = state_with_file_view(false);
        let path = RepoPath::parse(b"b.txt").unwrap();
        assert_eq!(state.diff_file_for_path(Some(&path)), Some(1));
        let path = RepoPath::parse(b"a.txt").unwrap();
        assert_eq!(state.diff_file_for_path(Some(&path)), Some(0));
        // The saved position names the file and line in the whole diff.
        let mut point = state.tabs.get(id).unwrap().point().clone();
        point.line = 2;
        point.line_file = Some(RepoPath::parse(b"b.txt").unwrap());
        state
            .tabs
            .get_mut(id)
            .unwrap()
            .navigation
            .update_current(point.clone());
        state.tab_data_mut(id).unwrap().diff_signature = None;
        state.rebuild_diff(id, None);
        assert_eq!(
            state.tabs.get(id).unwrap().point().line_file,
            point.line_file
        );
        assert_eq!(
            state.restore_target,
            Some(RestoreTarget::Diff { file: 1, line: 2 }),
            "the whole diff scrolls back to the saved file and line"
        );
    }

    #[test]
    fn a_binary_change_becomes_a_note_in_the_diff() {
        let dir = diff_fixture();
        std::fs::write(dir.path().join("blob.bin"), [0u8, 1, 2, 0]).unwrap();
        let view = crate::load::load_view(
            1,
            dir.path().to_path_buf(),
            ViewRequest::WorkingTree,
            None,
            ReadContext::default(),
        )
        .unwrap();
        let binary = view
            .files
            .iter()
            .find(|(index, _)| {
                view.changes.changes[*index]
                    .new_path
                    .as_ref()
                    .is_some_and(|path| path.display() == "blob.bin")
            })
            .map(|(index, file)| diff_file(Some(&view.changes.changes[*index]), file));
        let binary = binary.expect("the binary change is read");
        assert!(binary.binary);
        assert!(binary.hunks.is_empty());
    }

    #[test]
    fn the_file_view_restores_its_saved_line() {
        let (mut state, id, _dir) = state_with_file_view(true);
        let mut point = state.tabs.get(id).unwrap().point().clone();
        point.mode = SourceMode::File;
        point.line = 2;
        state
            .tabs
            .get_mut(id)
            .unwrap()
            .navigation
            .update_current(point);
        state.tab_data_mut(id).unwrap().diff_signature = None;
        state.rebuild_diff(id, None);
        assert_eq!(state.restore_target, Some(RestoreTarget::File { line: 2 }));
    }

    /// Reads the active tab's current view again, as a finished background read
    /// would, and rebuilds the diff.
    fn load_into_state(state: &mut State, id: u64) {
        let registration = state.tabs.get(id).unwrap().registration;
        let worktree = state.tabs.get(id).unwrap().worktree.clone();
        let request = state.tabs.get(id).unwrap().point().request.clone();
        let selection = state.selection.get(&id).cloned();
        let stored = state.stored_records(registration);
        let view = crate::load::load_view(
            registration,
            worktree,
            request,
            selection,
            ReadContext {
                stored,
                ..ReadContext::default()
            },
        )
        .unwrap();
        state.views.insert(id, TabData::loaded(view));
        state.rebuild_diff(id, None);
    }

    fn change_index(state: &State, path: &str) -> usize {
        state
            .active_view()
            .unwrap()
            .changes
            .changes
            .iter()
            .position(|change| {
                change
                    .new_path
                    .as_ref()
                    .is_some_and(|candidate| candidate.display() == path)
                    || change
                        .old_path
                        .as_ref()
                        .is_some_and(|candidate| candidate.display() == path)
            })
            .unwrap_or_else(|| panic!("no change for {path}"))
    }

    #[test]
    fn a_watcher_refresh_marks_no_rows_and_keeps_unchanged_ones_read() {
        let (mut state, id, dir) = state_with_file_view(false);
        // An explicit selection marks what the diff shows.
        state.reload_explicit(id);
        load_into_state(&mut state, id);
        let rows = state.active_diff().row_count();
        assert!(rows > 0);
        state.mark_visible_diff(0..rows);
        let a = change_index(&state, "a.txt");
        assert!(state.active_view().unwrap().read_rows[a]);

        // Returning to the tab re-checks it (`docs/verification.md` 既読 3);
        // unchanged content keeps its stored stamp.
        state.activate_tab(id);
        assert!(!state.mark_reads);
        load_into_state(&mut state, id);
        assert!(
            state.active_view().unwrap().read_rows[a],
            "a tab return keeps an unchanged comparison read"
        );

        // A watcher refresh with unchanged content keeps the stored stamp, so
        // the row stays read even though the refresh may not mark.
        state.reload(id);
        assert!(!state.mark_reads);
        load_into_state(&mut state, id);
        assert!(state.active_view().unwrap().read_rows[a]);
        state.mark_visible_diff(0..state.active_diff().row_count());
        assert!(!state.mark_reads);
        assert!(state.active_view().unwrap().read_rows[a]);

        // Changed content loses its stamp: the watcher refresh leaves it unread,
        // and showing it again marks nothing (`docs/spec.md:69`).
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        state.reload(id);
        load_into_state(&mut state, id);
        let b = change_index(&state, "b.txt");
        assert!(
            state.active_view().unwrap().read_rows[b],
            "an unchanged comparison stays read"
        );
        assert!(
            !state.active_view().unwrap().read_rows[a],
            "a changed comparison is unread"
        );
        state.mark_visible_diff(0..state.active_diff().row_count());
        assert!(
            !state.active_view().unwrap().read_rows[a],
            "an automatic refresh does not mark its rows"
        );

        // Selecting again marks it read.
        state.reload_explicit(id);
        load_into_state(&mut state, id);
        state.mark_visible_diff(0..state.active_diff().row_count());
        assert!(
            state.active_view().unwrap().read_rows[a],
            "re-reading the change marks it"
        );
    }

    #[test]
    fn only_an_explicit_selection_allows_read_marking() {
        let (mut state, id, _dir) = state_with_file_view(false);
        state.reload(id);
        assert!(!state.mark_reads && !state.mark_on_load);
        state.reload_explicit(id);
        assert!(state.mark_reads && state.mark_on_load);
        // Returning to a tab re-checks it, without marking anything.
        state.activate_tab(id);
        assert!(!state.mark_reads && !state.mark_on_load);
    }

    #[test]
    fn switching_to_the_file_view_records_the_mode_and_keeps_the_line() {
        let (mut state, id, _dir) = state_with_file_view(true);
        state.set_mode(SourceMode::File);
        let point = state.tabs.get(id).unwrap().point();
        assert_eq!(point.mode, SourceMode::File);
        state.set_mode(SourceMode::Diff);
        assert_eq!(state.tabs.get(id).unwrap().point().mode, SourceMode::Diff);
    }

    #[test]
    fn compare_endpoints_become_a_request_or_a_reason() {
        use gitto_core::Oid;

        let mut draft = CompareDraft::default();
        assert_eq!(
            draft.request(),
            Ok(CompareSpec {
                from: Endpoint::Head,
                to: Endpoint::Worktree,
                mode: CompareMode::Direct,
            })
        );
        draft.from.kind = CompareKind::Branch;
        draft.from.name.text = " main ".into();
        draft.to.kind = CompareKind::Tag;
        draft.to.name.text = "v1".into();
        draft.mode = CompareMode::FromMergeBase;
        assert_eq!(
            draft.request(),
            Ok(CompareSpec {
                from: Endpoint::Branch("main".into()),
                to: Endpoint::Tag("v1".into()),
                mode: CompareMode::FromMergeBase,
            })
        );
        draft.to.kind = CompareKind::Worktree;
        assert_eq!(
            draft.request(),
            Err("the common ancestor mode needs two commits".to_owned())
        );
        draft.mode = CompareMode::Direct;
        assert!(draft.request().is_ok());
        draft.from.name.text.clear();
        assert_eq!(
            draft.request(),
            Err("Type a branch name".to_owned()),
            "an incomplete side explains itself"
        );
        draft.from.kind = CompareKind::Commit;
        assert_eq!(
            draft.request(),
            Err("Choose a commit from the list".to_owned())
        );
        draft.from.commit =
            Some(Oid::from_hex("0123456789abcdef0123456789abcdef01234567").unwrap());
        assert_eq!(
            draft.request().unwrap().from,
            Endpoint::Commit(Oid::from_hex("0123456789abcdef0123456789abcdef01234567").unwrap())
        );
    }

    #[test]
    fn comparing_navigates_to_a_compare_view_and_swap_moves_both_sides() {
        let mut state = state();
        let id = state.tabs.open(
            1,
            PathBuf::from("/work/compare"),
            "compare".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        state.open_compare();
        state.compare_set_kind(true, CompareKind::Index);
        state.compare_set_kind(false, CompareKind::Empty);
        state.compare_swap();
        let draft = state.compare_draft().unwrap();
        assert_eq!(draft.from.kind, CompareKind::Empty);
        assert_eq!(draft.to.kind, CompareKind::Index);
        state.compare_submit();
        assert!(matches!(state.overlay, Overlay::None));
        assert_eq!(
            state.tabs.get(id).unwrap().point().request,
            ViewRequest::Compare(CompareSpec {
                from: Endpoint::Empty,
                to: Endpoint::Index,
                mode: CompareMode::Direct,
            })
        );
    }

    #[test]
    fn editing_a_comparison_keeps_the_other_side_and_compatible_mode() {
        let (mut state, _, _dir) = state_with_file_view(false);
        let spec = CompareSpec {
            from: Endpoint::Branch("release".into()),
            to: Endpoint::Tag("release".into()),
            mode: CompareMode::FromMergeBase,
        };
        state.navigate(ViewRequest::Compare(spec.clone()));
        state.pick_compare_side(false);
        assert_eq!(state.compare_draft().unwrap().request(), Ok(spec.clone()));
        state.choose_compare_endpoint(&Endpoint::Head);
        assert_eq!(
            state.compare_draft().unwrap().request(),
            Ok(CompareSpec {
                to: Endpoint::Head,
                ..spec.clone()
            })
        );
        state.pick_compare_side(false);
        state.choose_compare_endpoint(&Endpoint::Index);
        assert_eq!(
            state.compare_draft().unwrap().request(),
            Ok(CompareSpec {
                to: Endpoint::Index,
                mode: CompareMode::Direct,
                ..spec.clone()
            })
        );
        state.close_overlay();
        assert_eq!(
            state.tabs.active_tab().unwrap().point().request,
            ViewRequest::Compare(spec)
        );
    }

    #[test]
    fn the_find_bar_finds_the_open_content_and_follows_its_line() {
        let (mut state, id, _dir) = state_with_file_view(true);
        state.find.open = true;
        state.find.query.text = "three".into();
        state.recompute_find();
        assert_eq!(state.find.matches.len(), 1);
        assert_eq!(state.find_current_line(), Some(3));
        state.find.query.text = "absent".into();
        state.recompute_find();
        assert!(state.find.matches.is_empty());
        assert_eq!(state.find_current_line(), None);
        // The File view searches the text it shows, not the diff rows.
        let mut point = state.tabs.get(id).unwrap().point().clone();
        point.mode = SourceMode::File;
        state
            .tabs
            .get_mut(id)
            .unwrap()
            .navigation
            .update_current(point);
        state.find.query.text = "two".into();
        state.recompute_find();
        assert_eq!(state.find_current_line(), Some(2));
    }

    #[test]
    fn search_targets_the_browsed_revision_and_a_hit_opens_its_line() {
        use gitto_core::Oid;

        let (mut state, id, _dir) = state_with_file_view(false);
        assert_eq!(state.search_scope_for(id), SearchScope::Worktree);
        let oid = Oid::from_hex("0123456789abcdef0123456789abcdef01234567").unwrap();
        let mut point = state.tabs.get(id).unwrap().point().clone();
        point.request = ViewRequest::Commit(oid);
        state
            .tabs
            .get_mut(id)
            .unwrap()
            .navigation
            .update_current(point);
        assert_eq!(state.search_scope_for(id), SearchScope::Revision(oid));

        state.open_search();
        state.search_mut().query.text = "three".into();
        state.run_search();
        let request = state.search().request.clone().expect("the search request");
        let ticket = Ticket {
            tab: id,
            generation: state.tabs.get(id).unwrap().generation,
        };
        let path = RepoPath::parse(b"a.txt").unwrap();
        assert!(state.apply_search(
            ticket,
            request,
            Ok(gitto_core::SearchResults {
                hits: vec![gitto_core::SearchHit {
                    path: path.clone(),
                    line: 3,
                    text: b"three".to_vec(),
                }],
                truncated: false,
            }),
        ));
        assert_eq!(state.search().results.as_ref().unwrap().hits.len(), 1);
        state.open_search_hit(path.clone(), 3);
        assert!(matches!(state.overlay, Overlay::None));
        let point = state.tabs.get(id).unwrap().point();
        assert_eq!(point.file.as_ref(), Some(&path));
        assert_eq!(point.line, 3);
        assert_eq!(point.line_file.as_ref(), Some(&path));
    }

    #[test]
    fn image_sides_are_told_apart() {
        use gitto_core::ContentState;

        let png = b"\x89PNG\r\n\x1a\n\x00\x00".to_vec();
        assert_eq!(
            image_state("a.png", &ContentState::Text { bytes: Vec::new() }),
            ImageState::Empty
        );
        assert_eq!(
            image_state(
                "a.png",
                &ContentState::Text {
                    bytes: b"text".to_vec()
                }
            ),
            ImageState::NotAnImage
        );
        assert_eq!(
            image_state("a.png", &ContentState::Absent),
            ImageState::Missing
        );
        assert_eq!(
            image_state(
                "a.png",
                &ContentState::TooLarge {
                    size: 20 * 1024 * 1024,
                    text: false
                }
            ),
            ImageState::TooLarge {
                size: 20 * 1024 * 1024
            }
        );
        assert_eq!(
            image_state(
                "a.png",
                &ContentState::Binary {
                    size: 40 * 1024 * 1024,
                    head: Vec::new(),
                    full: None
                }
            ),
            ImageState::TooLarge {
                size: 40 * 1024 * 1024
            }
        );
        assert_eq!(
            image_state(
                "blob.bin",
                &ContentState::Binary {
                    size: 4,
                    head: vec![0, 1, 2, 3],
                    full: Some(vec![0, 1, 2, 3])
                }
            ),
            ImageState::Unsupported
        );
        assert_eq!(
            image_state(
                "a.png",
                &ContentState::Binary {
                    size: png.len() as u64,
                    head: png.clone(),
                    full: Some(png.clone())
                }
            ),
            ImageState::Image
        );
        assert_eq!(
            image_state(
                "no-extension",
                &ContentState::Binary {
                    size: png.len() as u64,
                    head: png.clone(),
                    full: Some(png)
                }
            ),
            ImageState::Image,
            "a magic number still previews"
        );
        assert_eq!(
            image_state(
                "a.png",
                &ContentState::Unreadable {
                    failure: gitto_core::ReadFailure::NotFound
                }
            ),
            ImageState::Unreadable("not found".to_owned())
        );
        assert!(
            image_state_label(&ImageState::Image).is_none(),
            "a decodable side needs no reason"
        );
        assert!(image_state_label(&ImageState::Unsupported).is_some());
    }

    #[test]
    fn content_sizes_follow_the_loaded_state() {
        use gitto_core::ContentState;

        assert_eq!(
            content_size(&ContentState::Text {
                bytes: b"one\n".to_vec()
            }),
            Some(4)
        );
        assert_eq!(
            content_size(&ContentState::Binary {
                size: 99,
                head: Vec::new(),
                full: None
            }),
            Some(99)
        );
        assert_eq!(
            content_size(&ContentState::TooLarge {
                size: 123,
                text: true
            }),
            Some(123)
        );
        assert_eq!(
            content_size(&ContentState::Symlink {
                target: b"a/b".to_vec()
            }),
            Some(3)
        );
        assert_eq!(content_size(&ContentState::Absent), None);
        assert_eq!(
            content_size(&ContentState::Unreadable {
                failure: gitto_core::ReadFailure::NotFound
            }),
            None
        );
        assert_eq!(
            content_size(&ContentState::Submodule {
                commit: gitto_core::Oid::from_hex("0".repeat(40).as_str()).unwrap()
            }),
            None
        );
    }

    #[test]
    fn the_keyboard_map_matches_the_platform_modifier() {
        use rune::{Key, Mods};

        let state = state();
        let primary = if cfg!(target_os = "macos") {
            Mods::CMD
        } else {
            Mods::CTRL
        };
        let event = KeyEvent {
            key: Key::Text("t".into()),
            mods: primary,
        };
        assert_eq!(state.shortcut_for(&event), Some(Shortcut::NewTab));
        let event = KeyEvent {
            key: Key::Text("f".into()),
            mods: Mods {
                shift: true,
                ..primary
            },
        };
        assert_eq!(state.shortcut_for(&event), Some(Shortcut::Search));
        let event = KeyEvent {
            key: Key::Escape,
            mods: Mods::NONE,
        };
        assert_eq!(state.shortcut_for(&event), Some(Shortcut::Dismiss));
        let event = KeyEvent {
            key: Key::Text("t".into()),
            mods: Mods::NONE,
        };
        assert_eq!(state.shortcut_for(&event), None, "typing stays typing");
        for (key, want) in [
            (Key::Text("[".into()), Shortcut::Back),
            (Key::Text("]".into()), Shortcut::Forward),
            (Key::Left, Shortcut::Back),
            (Key::Right, Shortcut::Forward),
        ] {
            let event = KeyEvent { key, mods: primary };
            assert_eq!(state.shortcut_for(&event), Some(want));
        }
        let event = KeyEvent {
            key: Key::Left,
            mods: Mods::NONE,
        };
        assert_eq!(
            state.shortcut_for(&event),
            None,
            "plain arrows stay caret keys"
        );
        let event = KeyEvent {
            key: Key::Right,
            mods: Mods::NONE,
        };
        assert_eq!(
            state.shortcut_for(&event),
            None,
            "plain arrows stay caret keys"
        );
    }

    #[test]
    fn commit_times_read_as_utc_dates() {
        assert_eq!(format_time(0), "1970-01-01 00:00");
        assert_eq!(format_time(1_704_067_200), "2024-01-01 00:00");
        assert_eq!(format_time(1_704_067_200 + 3_661), "2024-01-01 01:01");
    }

    #[test]
    fn a_mark_reduces_to_one_dot_status_by_precedence() {
        let mark = |staged, unstaged, conflicted| ChangeMark {
            staged,
            unstaged,
            conflicted,
        };
        // No mark, or an empty one, is exactly "not changed".
        assert_eq!(mark_status(None), None);
        assert_eq!(mark_status(Some(&mark(None, None, false))), None);
        // Conflict outranks both slots; unstaged outranks staged.
        assert_eq!(
            mark_status(Some(&mark(
                Some(ChangeStatus::Added),
                Some(ChangeStatus::Modified),
                true
            ))),
            Some(ChangeStatus::Conflicted)
        );
        assert_eq!(
            mark_status(Some(&mark(
                Some(ChangeStatus::Added),
                Some(ChangeStatus::Deleted),
                false
            ))),
            Some(ChangeStatus::Deleted)
        );
        assert_eq!(
            mark_status(Some(&mark(Some(ChangeStatus::Added), None, false))),
            Some(ChangeStatus::Added)
        );
        assert_eq!(
            mark_status(Some(&mark(None, Some(ChangeStatus::Untracked), false))),
            Some(ChangeStatus::Untracked)
        );
        // The reduction must not change who counts as changed.
        let kinds = [
            None,
            Some(ChangeStatus::Added),
            Some(ChangeStatus::Deleted),
            Some(ChangeStatus::Modified),
        ];
        for staged in kinds {
            for unstaged in kinds {
                for conflicted in [false, true] {
                    let m = mark(staged, unstaged, conflicted);
                    assert_eq!(
                        mark_status(Some(&m)).is_some(),
                        m.is_changed(),
                        "mark {m:?} changed who shows a dot"
                    );
                }
            }
        }
    }

    fn repo_named(name: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(name), "one\ntwo\n").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", name]);
        git(root, &["commit", "-qm", "first"]);
        std::fs::write(root.join(name), "one\ntwo\nthree\n").unwrap();
        dir
    }

    fn load_active_into_state(state: &mut State) {
        let id = state.tabs.active().expect("an open tab");
        load_into_state(state, id);
    }

    #[test]
    fn a_change_selection_stays_on_its_file_when_a_file_is_added_above_it() {
        let dir = diff_fixture();
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().expect("the opened tab");
        let registration = state.tabs.get(id).unwrap().registration;
        let worktree = dir.path().to_path_buf();
        let view = crate::load::load_view(
            registration,
            worktree.clone(),
            ViewRequest::WorkingTree,
            None,
            ReadContext::default(),
        )
        .unwrap();
        state.views.insert(id, TabData::loaded(view));
        state.rebuild_diff(id, None);
        let b_index = change_index_on(&state, "b.txt");
        state.select_change(b_index);
        let selected = match state.active_selection() {
            Some(Selection::Change(id)) => id.clone(),
            other => panic!("the selection is a change id: {other:?}"),
        };
        assert_eq!(
            selected.new_path.as_ref().map(RepoPath::display),
            Some("b.txt".to_owned())
        );

        // A new file sorts before the selected one, shifting every index.
        std::fs::write(dir.path().join("0.txt"), "first\n").unwrap();
        let view = crate::load::load_view(
            registration,
            worktree,
            ViewRequest::WorkingTree,
            Some(Selection::Change(selected)),
            ReadContext::default(),
        )
        .unwrap();
        state.views.insert(id, TabData::loaded(view));
        state.rebuild_diff(id, None);

        let index = state.selected_change_index().expect("the change is found");
        let view = state.active_view().unwrap();
        let shifted = change_index_on(&state, "b.txt");
        assert!(shifted > b_index, "the new file shifted the list");
        assert_eq!(index, shifted, "the selection followed the file");
        assert_eq!(
            view.changes.changes[index]
                .new_path
                .as_ref()
                .map(RepoPath::display),
            Some("b.txt".to_owned())
        );
        assert_eq!(state.active_diff().files().len(), 1);
        assert_eq!(
            state.active_diff().files()[0].new_path.as_deref(),
            Some("b.txt")
        );
    }

    fn change_index_on(state: &State, path: &str) -> usize {
        state
            .active_view()
            .unwrap()
            .changes
            .changes
            .iter()
            .position(|change| {
                change
                    .new_path
                    .as_ref()
                    .is_some_and(|candidate| candidate.display() == path)
            })
            .unwrap_or_else(|| panic!("no change for {path}"))
    }

    #[test]
    fn opening_a_tab_again_goes_through_activate_and_watches_the_shown_worktree() {
        let first = repo_named("a.txt");
        let second = repo_named("b.txt");
        let mut state = state();
        state.open_path(first.path());
        let first_registration = state.tabs.active_tab().unwrap().registration;
        state.open_path(second.path());
        let second_registration = state.tabs.active_tab().unwrap().registration;
        assert_ne!(first_registration, second_registration);
        state.open_path(first.path());
        let tab = state.tabs.active_tab().expect("the first tab is active");
        assert_eq!(tab.registration, first_registration);
        assert_eq!(
            std::fs::canonicalize(&tab.worktree).unwrap(),
            std::fs::canonicalize(first.path()).unwrap()
        );
        assert_eq!(state.watch_registration, Some(first_registration));
        assert_eq!(
            state
                .watch_worktree
                .as_ref()
                .and_then(|path| { std::fs::canonicalize(path).ok() }),
            Some(std::fs::canonicalize(first.path()).unwrap()),
            "the watcher follows the tab on screen"
        );
    }

    #[test]
    fn a_closed_tab_reopens_at_its_file_and_line() {
        let dir = diff_fixture();
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().unwrap();
        load_active_into_state(&mut state);
        state.select_path(RepoPath::parse(b"a.txt").unwrap());
        state.note_line(7);
        state.close_tab(id);
        assert!(state.tabs.is_empty());
        let saved = SessionSnapshot::load(&state.prefs);
        assert_eq!(saved.closed.len(), 1);
        assert_eq!(saved.closed[0].line, 7);
        assert_eq!(saved.closed[0].file.as_deref(), Some("a.txt"));

        state.open_path(dir.path());
        let tab = state.tabs.active_tab().expect("the tab reopens");
        assert_eq!(tab.point().mode, SourceMode::File);
        assert_eq!(tab.point().line, 7);
        assert_eq!(
            tab.point().file.as_ref().map(RepoPath::display),
            Some("a.txt".to_owned())
        );
    }

    #[test]
    fn a_new_tab_defaults_to_file_and_a_change_selection_opens_the_diff() {
        let dir = diff_fixture();
        let mut state = state();
        state.open_path(dir.path());
        assert_eq!(
            state.tabs.active_tab().unwrap().point().mode,
            SourceMode::File,
            "a fresh tab starts in the File view"
        );
        load_active_into_state(&mut state);
        let index = change_index_on(&state, "a.txt");
        state.select_change(index);
        assert_eq!(
            state.tabs.active_tab().unwrap().point().mode,
            SourceMode::Diff,
            "selecting from Changes opens the diff"
        );
        state.select_path(RepoPath::parse(b"a.txt").unwrap());
        assert_eq!(
            state.tabs.active_tab().unwrap().point().mode,
            SourceMode::File,
            "selecting from the tree opens the file"
        );
    }

    #[test]
    fn switching_tabs_evicts_dormant_display_data_and_keeps_reading_state() {
        let first = repo_named("only-a.txt");
        let second = repo_named("only-b.txt");
        let mut state = state();
        state.open_path(first.path());
        let first_id = state.tabs.active().unwrap();
        load_into_state(&mut state, first_id);
        state.history.insert(
            first_id,
            HistoryPage {
                commits: Vec::new(),
                total: 0,
                next_offset: None,
            },
        );
        state.searches.entry(first_id).or_default().query.text = "needle".into();
        state.searches.entry(first_id).or_default().results = Some(gitto_core::SearchResults {
            hits: Vec::new(),
            truncated: false,
        });
        assert_eq!(
            state.active_diff().files()[0].new_path.as_deref(),
            Some("only-a.txt")
        );

        state.open_path(second.path());
        let second_id = state.tabs.active().unwrap();
        assert!(
            !state.views.contains_key(&first_id),
            "opening another tab evicts the dormant tab's view and diff"
        );
        assert!(!state.history.contains_key(&first_id));
        assert!(!state.images.contains_key(&first_id));
        assert!(
            state
                .searches
                .get(&first_id)
                .is_some_and(|s| s.results.is_none() && s.query.text == "needle"),
            "search results are evicted while the typed query stays"
        );

        load_into_state(&mut state, second_id);
        assert_eq!(
            state.active_diff().files()[0].new_path.as_deref(),
            Some("only-b.txt")
        );

        // Switching back evicts the second tab and never borrows its rows.
        state.activate_tab(first_id);
        assert!(!state.views.contains_key(&second_id));
        assert!(state.active_diff().files().is_empty());

        // Reloading restores the first tab's own diff.
        load_into_state(&mut state, first_id);
        assert_eq!(
            state.active_diff().files()[0].new_path.as_deref(),
            Some("only-a.txt")
        );
    }

    #[test]
    fn whole_comparison_releases_raw_bytes_and_keeps_layout_toggles_working() {
        let dir = repo_named("whole.txt");
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().unwrap();
        load_into_state(&mut state, id);

        let view = state.active_view().expect("whole comparison loaded");
        assert!(view.file.is_none());
        assert!(!view.files.is_empty());
        for (_, loaded) in &view.files {
            if let gitto_core::ContentState::Text { bytes } = &loaded.view.old.state {
                assert!(bytes.is_empty(), "old raw bytes should be released");
            }
            if let gitto_core::ContentState::Text { bytes } = &loaded.view.new.state {
                assert!(bytes.is_empty(), "new raw bytes should be released");
            }
        }
        assert_eq!(
            state.active_diff().files()[0].new_path.as_deref(),
            Some("whole.txt")
        );
        assert!(!state.active_diff().files()[0].hunks.is_empty());

        // Toggling diff layout and wrap reuses the built DiffState without
        // needing raw bytes back in `view.files`.
        state.settings.diff_layout = DiffLayout::Split;
        state.rebuild_diff(id, None);
        assert_eq!(state.active_diff().mode(), DiffMode::Split);
        assert!(!state.active_diff().files()[0].hunks.is_empty());

        state.settings.wrap = !state.settings.wrap;
        let expected_wrap = state.settings.wrap;
        state.rebuild_diff(id, None);
        assert_eq!(state.active_diff().wrap(), expected_wrap);
        assert!(!state.active_diff().files()[0].hunks.is_empty());
    }

    #[test]
    fn a_search_answer_requires_its_tab_generation_and_request() {
        let (mut state, tab, _dir) = state_with_file_view(false);
        let other = state.tabs.open(
            99,
            PathBuf::from("/work/other"),
            "other".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        state.tabs.activate(tab);
        state.search_mut().query.text = "one".into();
        state.run_search();
        let request = state.search().request.clone().expect("the request");
        let ticket = Ticket {
            tab,
            generation: state.tabs.get(tab).unwrap().generation,
        };
        state.tabs.activate(other);
        assert!(
            state.search().results.is_none(),
            "another tab has its own search"
        );
        let results = || {
            Ok(gitto_core::SearchResults {
                hits: Vec::new(),
                truncated: false,
            })
        };
        assert!(
            !state.apply_search(ticket, request.clone(), results()),
            "a sleeping tab does not take the answer"
        );
        state.tabs.activate(tab);
        assert!(state.apply_search(ticket, request.clone(), results()));
        let mut stale = ticket;
        stale.generation = ticket.generation.next();
        assert!(!state.apply_search(stale, request.clone(), results()));
        let mut other_request = request.clone();
        other_request.pattern = gitto_core::SearchPattern::Literal("two".into());
        assert!(!state.apply_search(ticket, other_request, results()));
    }

    #[test]
    fn reloading_rebuilds_a_search_for_the_tab_version_instead_of_reusing_it() {
        use gitto_core::Oid;

        let (mut state, tab, _dir) = state_with_file_view(false);
        state.search_mut().query.text = "one".into();
        state.run_search();
        assert_eq!(
            state
                .searches
                .get(&tab)
                .unwrap()
                .request
                .as_ref()
                .unwrap()
                .scope,
            SearchScope::Worktree
        );
        let oid = Oid::from_hex("0123456789abcdef0123456789abcdef01234567").unwrap();
        let mut point = state.tabs.get(tab).unwrap().point().clone();
        point.request = ViewRequest::Commit(oid);
        state
            .tabs
            .get_mut(tab)
            .unwrap()
            .navigation
            .update_current(point);
        state.reload(tab);
        let search = state.searches.get(&tab).unwrap();
        assert_eq!(
            search.request.as_ref().unwrap().scope,
            SearchScope::Revision(oid),
            "the old worktree request is not reused for a commit"
        );
        assert!(search.results.is_none());
    }

    #[test]
    fn the_history_anchor_does_not_move_when_a_commit_is_selected() {
        let dir = diff_fixture();
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().unwrap();
        assert_eq!(state.tabs.get(id).unwrap().history_from, Endpoint::Head);
        let oid = Repository::discover(dir.path())
            .unwrap()
            .history(
                &gitto_core::HistoryRequest {
                    from: Endpoint::Head,
                    ..gitto_core::HistoryRequest::default()
                },
                &gitto_core::ReadOptions::default(),
            )
            .unwrap()
            .commits[0]
            .id;
        state.select_commit(Some(oid));
        assert_eq!(state.tabs.get(id).unwrap().history_from, Endpoint::Head);
        assert_eq!(
            state.tabs.get(id).unwrap().point().request,
            ViewRequest::Commit(oid)
        );
    }

    #[test]
    fn a_later_history_page_is_appended() {
        let dir = diff_fixture();
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().unwrap();
        let oid = Repository::discover(dir.path())
            .unwrap()
            .history(
                &gitto_core::HistoryRequest::default(),
                &gitto_core::ReadOptions::default(),
            )
            .unwrap()
            .commits[0]
            .clone();
        state.history.insert(
            id,
            HistoryPage {
                commits: vec![oid.clone()],
                next_offset: Some(1),
                total: 2,
            },
        );
        assert_eq!(state.commits().len(), 1);
        assert_eq!(
            state.commit_count(),
            2,
            "the count is the total, not the loaded rows"
        );
        state.apply_history(
            id,
            &gitto_core::HistoryRequest {
                offset: 1,
                ..gitto_core::HistoryRequest::default()
            },
            Ok(HistoryPage {
                commits: vec![oid.clone()],
                next_offset: None,
                total: 2,
            }),
        );
        let page = &state.history[&id];
        assert_eq!(page.commits.len(), 2);
        assert_eq!(page.next_offset, None);
        assert_eq!(page.total, 2);
        assert_eq!(state.commit_count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn installing_the_launcher_never_replaces_a_foreign_file() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("gitto-app");
        std::fs::write(&launcher, b"launcher").unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let link = bin.join("gitto");

        std::fs::write(&link, b"user script").unwrap();
        assert!(install_launcher_link(&launcher, &bin).is_err());
        assert_eq!(std::fs::read(&link).unwrap(), b"user script");

        std::fs::remove_file(&link).unwrap();
        let other = dir.path().join("other");
        std::fs::write(&other, b"other").unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(install_launcher_link(&launcher, &bin).is_err());
        assert_eq!(std::fs::read_link(&link).unwrap(), other);

        std::fs::remove_file(&link).unwrap();
        assert_eq!(install_launcher_link(&launcher, &bin).unwrap(), link);
        assert_eq!(std::fs::read_link(&link).unwrap(), launcher);
        // A second install replaces only its own link.
        assert_eq!(install_launcher_link(&launcher, &bin).unwrap(), link);
        assert_eq!(std::fs::read_link(&link).unwrap(), launcher);
    }

    #[test]
    fn a_deleted_line_opens_the_old_version_in_the_file_view() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "-qm", "first"]);
        std::fs::write(root.join("a.txt"), "one\nthree\n").unwrap();

        let mut state = state();
        state.open_path(root);
        let id = state.tabs.active().unwrap();
        load_into_state(&mut state, id);
        state.select_change(change_index_on(&state, "a.txt"));
        load_into_state(&mut state, id);
        state.rebuild_diff(id, None);
        state
            .active_diff_mut()
            .set_cursor(Some(rune_kit::diff::DiffLine {
                file: 0,
                at: rune_kit::diff::LineRef::new(Side::Old, 2),
            }));
        state.set_mode(SourceMode::File);
        let tab = state.tabs.get(id).unwrap();
        assert_eq!(tab.point().side, VersionSide::Old);
        assert_eq!(tab.point().line, 2, "the removed line keeps its place");
        let file = state.active_view().unwrap().file.as_ref().unwrap();
        assert_eq!(
            file_side_text(file, tab.point().side),
            Some("one\ntwo\nthree\n"),
            "the removed line comes from the old version"
        );
        assert_eq!(tab.point().file.as_ref().unwrap().display(), "a.txt");
    }

    #[test]
    fn switching_the_worktree_restarts_the_watcher() {
        let first = repo_named("a.txt");
        let second = repo_named("b.txt");
        let mut state = state();
        let (registration, _) = state.registry.register(
            Repository::discover(first.path()).unwrap().id().as_path(),
            first.path(),
            1,
        );
        state.start_watch(registration);
        assert_eq!(state.watch_worktree.as_deref(), Some(first.path()));
        state.registry.set_worktree(registration, second.path(), 2);
        state.start_watch(registration);
        assert_eq!(
            state.watch_registration,
            Some(registration),
            "the registration id is unchanged"
        );
        assert_eq!(
            state.watch_worktree.as_deref(),
            Some(second.path()),
            "the watcher restarted on the new working directory"
        );
    }

    fn conflicted_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "base\n").unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "-qm", "base"]);
        git(root, &["checkout", "-q", "-b", "other"]);
        std::fs::write(root.join("a.txt"), "theirs\n").unwrap();
        git(root, &["commit", "-qam", "theirs"]);
        git(root, &["checkout", "-q", "main"]);
        std::fs::write(root.join("a.txt"), "ours\n").unwrap();
        git(root, &["commit", "-qam", "ours"]);
        let status = Command::new("git")
            .args(["merge", "other"])
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("run git merge");
        assert!(!status.success(), "the merge must conflict");
        dir
    }

    #[test]
    fn a_conflict_version_can_be_chosen_and_read() {
        use gitto_core::{IndexStage, VersionRef};

        let dir = conflicted_repo();
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().unwrap();
        let registration = state.tabs.get(id).unwrap().registration;
        let worktree = dir.path().to_path_buf();
        let whole = crate::load::load_view(
            registration,
            worktree.clone(),
            ViewRequest::WorkingTree,
            None,
            ReadContext::default(),
        )
        .unwrap();
        let change = whole
            .changes
            .changes
            .iter()
            .find(|change| change.status == gitto_core::ChangeStatus::Conflicted)
            .expect("the conflicted row");
        let selection = Selection::Change(change_id(&whole.comparison, change));
        let default = crate::load::load_view(
            registration,
            worktree.clone(),
            ViewRequest::WorkingTree,
            Some(selection.clone()),
            ReadContext::default(),
        )
        .unwrap();
        assert!(default.file.as_ref().unwrap().versions.conflicts.is_some());
        let theirs = crate::load::load_view(
            registration,
            worktree,
            ViewRequest::WorkingTree,
            Some(selection.clone()),
            ReadContext {
                conflict: Some(ConflictSide::Theirs),
                ..ReadContext::default()
            },
        )
        .unwrap();
        let file = theirs.file.unwrap();
        assert_eq!(
            file.versions.pair.old,
            VersionRef::Index {
                stage: IndexStage::Theirs,
                path: RepoPath::parse(b"a.txt").unwrap(),
            }
        );
        assert_eq!(crate::load::side_text(&file.view.old), Some("theirs\n"));

        let selected = crate::load::load_view(
            registration,
            dir.path().to_path_buf(),
            ViewRequest::WorkingTree,
            Some(selection),
            ReadContext::default(),
        )
        .unwrap();
        state.views.insert(id, TabData::loaded(selected));
        state.rebuild_diff(id, None);
        assert!(!state.conflict_sides().is_empty());
        state.set_conflict_side(ConflictSide::Theirs);
        assert_eq!(
            state.views.get(&id).unwrap().conflict,
            Some(ConflictSide::Theirs)
        );
        assert_eq!(state.tabs.get(id).unwrap().point().side, VersionSide::Old);
    }

    /// Applies background answers until `done` holds, as `poll` would.
    fn settle_reads(state: &mut State, done: impl Fn(&State) -> bool) -> bool {
        let mut tx = rune::Tx::default();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            for outcome in state.backend.take() {
                state.apply(outcome, &mut tx);
            }
            if done(state) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn find_on_a_new_tab_searches_the_visible_overview() {
        let dir = diff_fixture();
        let mut state = state();
        let id = state.tabs.open(
            1,
            dir.path().to_owned(),
            "repo".into(),
            ViewPoint::file(ViewRequest::WorkingTree),
        );
        load_into_state(&mut state, id);
        state.find.open = true;
        state.find.query.text = "three".into();
        state.recompute_find();
        assert_eq!(state.find.matches.len(), 1);
        state.find_next(true, &mut Tx::default());
        assert_eq!(state.active_diff().selection().unwrap().file, 0);
    }

    #[test]
    fn appending_a_page_keeps_expanded_context_and_collapsed_files() {
        let old = (0..200).map(|i| format!("line {i}\n")).collect::<String>();
        let new = old
            .replace("line 10\n", "new\n")
            .replace("line 150\n", "other\n");
        let file = FileDiff::from_texts("a", &old, &new);
        let mut diff = DiffState::new(vec![file.clone(), file.clone()]);
        diff.expand(0, 1, rune_kit::diff::Expand::Up);
        diff.expand(0, 2, rune_kit::diff::Expand::All);
        diff.set_collapsed(1, true);
        let rows = (0..diff.row_count())
            .map(|i| diff.row_meta(i))
            .collect::<Vec<_>>();
        append_diffs(&mut diff, vec![file]);
        assert!(diff.collapsed(1));
        for (i, row) in rows.into_iter().enumerate() {
            assert_eq!(diff.row_meta(i), row);
        }
    }

    #[test]
    fn whole_diff_loads_ordered_pages_on_demand_without_marking_prefetch_read() {
        let dir = diff_fixture();
        for i in 0..100 {
            std::fs::write(dir.path().join(format!("z{i:03}")), format!("unique {i}\n")).unwrap();
        }
        let mut state = state();
        let id = state.tabs.open(
            1,
            dir.path().to_owned(),
            "repo".into(),
            ViewPoint::diff(ViewRequest::WorkingTree),
        );
        load_into_state(&mut state, id);
        let first = state.active_diff().files().len();
        assert!(first > 0 && first < 102);
        state.mark_reads = true;
        let end = state.active_diff().row_count();
        state.mark_visible_diff(end - 1..end);
        assert!(settle_reads(&mut state, |s| s.active_diff().files().len() > first));
        assert!(!state.active_view().unwrap().read_rows[first]);
        state.find.open = true;
        state.find.query.text = "unique 99".into();
        state.recompute_find();
        assert!(settle_reads(&mut state, |s| !s.find.matches.is_empty()));
        assert_eq!(state.find.matches[0].file, 101);
        assert!(state.diff_changes().iter().copied().eq(0..102));
        for (i, file) in state.active_diff().files().iter().enumerate().skip(2) {
            assert_eq!(
                file.new_path.as_deref(),
                Some(format!("z{:03}", i - 2).as_str())
            );
            assert_eq!(
                file.hunks[0].lines[0].text.trim(),
                format!("unique {}", i - 2)
            );
        }
    }

    #[test]
    fn selecting_a_change_reads_only_its_file() {
        let dir = diff_fixture();
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().unwrap();
        assert!(
            settle_reads(&mut state, |s| s.active_view().is_some()),
            "the whole comparison lands"
        );
        let whole = state.active_view().unwrap();
        assert!(whole.file.is_none() && !whole.files.is_empty());
        let files = whole.files.len();
        let generation = state.tabs.get(id).unwrap().generation;
        state.select_change(change_index_on(&state, "a.txt"));
        assert_eq!(
            state.tabs.get(id).unwrap().generation,
            generation.next(),
            "the file read is its own generation"
        );
        assert_eq!(state.tabs.get(id).unwrap().point().mode, SourceMode::Diff);
        assert_eq!(
            state.active_view().unwrap().files.len(),
            files,
            "the whole comparison stays until the file lands"
        );
        assert!(
            settle_reads(&mut state, |s| s
                .active_view()
                .is_some_and(|view| view.file.is_some())),
            "the single file lands"
        );
        assert!(
            state.active_view().unwrap().files.is_empty(),
            "the whole comparison's copies go"
        );
        assert_eq!(state.active_diff().files().len(), 1);
        let index = state.selected_change_index().unwrap();
        assert!(
            state.active_view().unwrap().read_rows[index],
            "an explicit selection marks its change row read"
        );
        // The mode switch needs no read: the file is already held.
        let generation = state.tabs.get(id).unwrap().generation;
        state.set_mode(SourceMode::File);
        assert_eq!(state.tabs.get(id).unwrap().point().mode, SourceMode::File);
        assert_eq!(
            state.tabs.get(id).unwrap().generation,
            generation,
            "a mode switch reads nothing"
        );
        assert!(
            state.file_is_loaded(id),
            "the File view shows the file it holds"
        );
        state.set_mode(SourceMode::Diff);
        assert_eq!(state.tabs.get(id).unwrap().point().mode, SourceMode::Diff);
        assert!(
            state.pending_restore,
            "the diff is rebuilt on the next poll"
        );
    }

    #[test]
    fn a_fixed_commit_ignores_worktree_only_changes() {
        let signal = |worktree: bool, git_metadata: bool| WatchEvent {
            signal: gitto_core::ChangeSignal {
                worktree,
                git_metadata,
            },
        };
        let oid = gitto_core::Oid::from_hex("0123456789abcdef0123456789abcdef01234567").unwrap();
        let commit = ViewRequest::Commit(oid);
        assert!(
            !watch_matters(&signal(true, false), &commit),
            "a fixed commit does not read the working directory"
        );
        assert!(watch_matters(&signal(false, true), &commit));
        assert!(watch_matters(&signal(true, true), &commit));
        assert!(
            watch_matters(&signal(true, false), &ViewRequest::WorkingTree),
            "the working tree does read the working directory"
        );
    }

    #[test]
    fn a_reading_position_is_written_once_its_debounce_passes() {
        let dir = diff_fixture();
        let mut state = state();
        state.open_path(dir.path());
        let id = state.tabs.active().unwrap();
        assert!(settle_reads(&mut state, |s| s.active_view().is_some()));
        state
            .tabs
            .get_mut(id)
            .unwrap()
            .navigation
            .update_current(ViewPoint::file(ViewRequest::WorkingTree));
        state.note_line(1);
        assert!(
            state.session_dirty.is_none(),
            "an unchanged line writes nothing"
        );
        state.note_line(9);
        assert!(
            state.session_dirty.is_some(),
            "a moved line is deferred, not written per frame"
        );
        assert_eq!(
            SessionSnapshot::load(&state.prefs).tabs[0].line,
            1,
            "nothing is written yet"
        );
        // Before the debounce elapses the save is still deferred.
        state.flush_persistence();
        assert!(state.session_dirty.is_some());
        std::thread::sleep(PERSIST_DEBOUNCE + Duration::from_millis(100));
        state.flush_persistence();
        assert!(state.session_dirty.is_none(), "the debounce wrote it");
        assert_eq!(SessionSnapshot::load(&state.prefs).tabs[0].line, 9);
    }
}
