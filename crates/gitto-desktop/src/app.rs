//! Window state: registrations, tabs, panes, settings, overlays and the
//! background reads that feed them.
//!
//! The view only draws this state. Commands are applied here, after which the
//! view runs again; Git and file reading happen on the worker
//! (`docs/architecture.md:34-53`).

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use gitto_core::browse::tree::{NodeKind, TreeNode};
use gitto_core::{
    Endpoint, FileChange, HistoryPage, ReadLimits, RepoPath, Repository, ViewRequest, WatchEvent,
    WatchOptions, Watcher,
};
use rune::prefs::Prefs;
use rune::{TextEdit, Tx, Waker};
use rune_kit::shell::TabDragState;

use crate::ipc::{self, Request, Server};
use crate::load::{Backend, LoadedView, Outcome, Selection};
use crate::persist::{
    SessionSnapshot, StoredRead, StoredReads, StoredTab, StoredView, stored_read,
};
use crate::registry::{OpenPlan, Registry, plan_open};
use crate::session::{Navigation, SourceMode, Tabs, Ticket, ViewPoint};
use crate::settings::{PaneLayout, Settings};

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

/// The overlay above the panes.
#[derive(Default)]
pub enum Overlay {
    #[default]
    None,
    NewTab {
        query: Box<TextEdit>,
    },
    Settings,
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

/// The transient messages of the status bar.
#[derive(Default)]
pub struct Status {
    pub message: Option<String>,
    pub rechecking: bool,
    pub failure: Option<String>,
}

/// One tab's loaded data.
#[derive(Default)]
pub struct TabData {
    pub view: Option<LoadedView>,
    pub loading: bool,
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
    pub expanded: HashMap<u64, BTreeSet<RepoPath>>,
    pub tree_filter: TextEdit,
    pub commit_filter: TextEdit,
    pub commit_for_file: bool,
    pub status: Status,
    pub overlay: Overlay,
    pub settings_category: usize,
    /// The tab strip's drag gesture, shared by the horizontal and vertical strips.
    pub drag: TabDragState,
    pub window_width: f32,
    pub want_folder_pick: bool,
    pub relocate: Option<u64>,
    pub shared: Arc<Shared>,
    pub server: Option<Server>,
    pub watcher: Option<(Watcher, std::sync::mpsc::Receiver<WatchEvent>)>,
    pub watch_registration: Option<u64>,
    pub backend: Backend,
    prefs: Prefs,
    limits: ReadLimits,
    dropped_frames: u64,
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
            tree_filter: TextEdit::default(),
            commit_filter: TextEdit::default(),
            commit_for_file: false,
            status: Status::default(),
            overlay: Overlay::None,
            settings_category: 0,
            drag: TabDragState::default(),
            window_width: 1470.0,
            want_folder_pick: false,
            relocate: None,
            shared,
            server,
            watcher: None,
            watch_registration: None,
            backend: Backend::new(),
            prefs,
            limits: ReadLimits::default(),
            dropped_frames: 0,
        };
        state.restore(snapshot);
        state
    }

    /// Gives the background readers and the IPC queue a waker.
    pub fn setup(&mut self, waker: Waker) {
        self.backend.set_waker(waker.clone());
        if let Ok(mut slot) = self.shared.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Applies background answers and queued requests before input routes.
    pub fn poll(&mut self, _seconds: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        for request in self.shared.drain() {
            match request {
                Request::Activate => self.status.message = None,
                Request::Open(path) => {
                    self.open_path(&path);
                    changed = true;
                }
            }
        }
        if self.want_folder_pick {
            self.want_folder_pick = false;
            self.pick_folder(tx);
            changed = true;
        }
        for outcome in self.backend.take() {
            if self.apply(outcome) {
                changed = true;
            }
        }
        if let Some((_, rx)) = &self.watcher {
            let events: Vec<WatchEvent> = rx.try_iter().collect();
            if !events.is_empty()
                && let Some(tab) = self.tabs.active()
            {
                self.reload(tab);
                changed = true;
            }
        }
        if changed {
            tx.request_poll();
        }
        changed
    }

    fn apply(&mut self, outcome: Outcome) -> bool {
        match outcome {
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
                        data.view = Some(view);
                        if let Some(tab) = self.tabs.get_mut(ticket.tab) {
                            tab.rechecking = false;
                            tab.failure = None;
                        }
                        self.status.rechecking = false;
                        self.status.failure = None;
                        let mode = self
                            .tabs
                            .get(ticket.tab)
                            .map(|tab| tab.point().mode)
                            .unwrap_or(SourceMode::Diff);
                        if mode == SourceMode::File {
                            self.request_full_text_reads(ticket.tab);
                        }
                        self.persist_reads();
                    }
                    Err(error) => {
                        if let Some(tab) = self.tabs.get_mut(ticket.tab) {
                            tab.rechecking = false;
                            tab.failure = Some(error.clone());
                        }
                        self.status.rechecking = false;
                        self.status.failure = Some(error);
                    }
                }
                true
            }
            Outcome::History { ticket, result } => {
                let Some(tab) = self.tabs.get(ticket.tab) else {
                    return false;
                };
                if tab.generation != ticket.generation || self.tabs.active() != Some(ticket.tab) {
                    return false;
                }
                match result {
                    Ok(page) => {
                        self.history.insert(ticket.tab, page);
                        true
                    }
                    Err(error) => {
                        self.status.failure = Some(error);
                        true
                    }
                }
            }
            Outcome::Search { result, .. } => {
                match result {
                    Ok(results) => {
                        self.status.message = Some(format!("{} matches", results.hits.len()));
                    }
                    Err(error) => self.status.failure = Some(error),
                }
                true
            }
            Outcome::FullTextReads { ticket, records } => {
                let Some(tab) = self.tabs.get_mut(ticket.tab) else {
                    return false;
                };
                if tab.generation != ticket.generation {
                    return false;
                }
                for (key, stamp) in records {
                    tab.reads.mark(key, stamp);
                }
                self.persist_reads();
                true
            }
        }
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
                    self.status.failure = Some(error.to_string());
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
                let restored = self.stored_tab(registration);
                self.open_tab(registration, worktree, restored);
                self.persist_all();
            }
            OpenPlan::Focus { tab } => {
                self.tabs.activate(tab);
            }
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

    fn stored_tab(&self, registration: u64) -> Option<StoredTab> {
        let snapshot = SessionSnapshot::load(&self.prefs);
        snapshot
            .tabs
            .into_iter()
            .find(|tab| tab.registration == registration)
    }

    fn open_tab(&mut self, registration: u64, worktree: PathBuf, restored: Option<StoredTab>) {
        let name = self
            .registry
            .get(registration)
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| "repository".to_owned());
        let (point, pinned) = match restored {
            Some(stored) => {
                let request = stored.view.to_core().unwrap_or(ViewRequest::WorkingTree);
                let file = stored
                    .file
                    .and_then(|path| RepoPath::parse(path.as_bytes()).ok());
                (
                    ViewPoint {
                        request,
                        file,
                        mode: stored.mode.unwrap_or(SourceMode::Diff),
                        line: stored.line.max(1),
                    },
                    stored.pinned,
                )
            }
            None => (ViewPoint::diff(ViewRequest::WorkingTree), false),
        };
        let id = self.tabs.open(registration, worktree, name, point.clone());
        if pinned {
            self.tabs.set_pinned(id, true);
        }
        self.tabs.activate(id);
        if let Some(file) = point.file.clone() {
            self.selection.insert(id, Selection::Path(file));
        }
        self.start_watch(registration);
        self.reload(id);
    }

    /// Re-reads a tab's current point. Bumps the generation so older answers
    /// are dropped.
    pub fn reload(&mut self, tab_id: u64) {
        // A sleeping tab keeps what it shows; only the selected tab reads.
        if self.tabs.active() != Some(tab_id) {
            return;
        }
        let Some(tab) = self.tabs.get_mut(tab_id) else {
            return;
        };
        let generation = tab.begin_read();
        let worktree = tab.worktree.clone();
        let registration = tab.registration;
        let point = tab.point().clone();
        tab.rechecking = true;
        let selection = self.selection.get(&tab_id).cloned();
        let stored = self.stored_records(registration);
        self.views.entry(tab_id).or_default().loading = true;
        self.status.rechecking = true;
        self.backend.request_view(
            Ticket {
                tab: tab_id,
                generation,
            },
            registration,
            &worktree,
            point.request.clone(),
            selection,
            crate::load::ReadContext {
                limits: self.limits.clone(),
                stored,
            },
        );
        self.request_history(tab_id);
    }

    fn request_history(&mut self, tab_id: u64) {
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
                    Selection::Change(_) => None,
                })
        } else {
            None
        };
        let from = match &tab.point().request {
            ViewRequest::Commit(oid) => Endpoint::Commit(*oid),
            _ => Endpoint::Head,
        };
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
                offset: 0,
            },
            self.limits.clone(),
        );
    }

    // ----- commands -------------------------------------------------------------

    /// Selects a change row from the Changes pane.
    pub fn select_change(&mut self, index: usize) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        self.selection.insert(tab, Selection::Change(index));
        if let Some(tab) = self.tabs.get_mut(tab) {
            tab.rechecking = false;
        }
        self.reload(tab);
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
            next.line = 1;
            let current = point.point().clone();
            if next != current {
                point.navigation.record(next);
            }
        }
        self.reload(tab);
    }

    /// Switches the Content pane between Diff and File.
    pub fn set_mode(&mut self, mode: SourceMode) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(tab)
            && tab.point().mode != mode
        {
            let mut next = tab.point().clone();
            next.mode = mode;
            tab.navigation.record(next);
        }
        let tab = self.tabs.active().unwrap();
        if mode == SourceMode::File
            && let Some(selection) = self.selection.get(&tab).cloned()
        {
            let path = match &selection {
                Selection::Path(path) => Some(path.clone()),
                Selection::Change(index) => self
                    .views
                    .get(&tab)
                    .and_then(|data| data.view.as_ref())
                    .and_then(|view| view.changes.changes.get(*index))
                    .and_then(|change| change.new_path.clone().or_else(|| change.old_path.clone())),
            };
            if let Some(path) = path
                && let Some(tab_state) = self.tabs.get(tab)
            {
                let generation = tab_state.generation;
                let worktree = tab_state.worktree.clone();
                let registration = tab_state.registration;
                self.backend.request_full_text_reads(
                    Ticket { tab, generation },
                    registration,
                    &worktree,
                    path,
                    self.limits.clone(),
                );
            }
        }
        self.reload(tab);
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
            let mut next = ViewPoint::diff(request);
            if let Some(selection) = self.selection.get(&id) {
                next.file = match selection {
                    Selection::Path(path) => Some(path.clone()),
                    Selection::Change(_) => None,
                };
            }
            if tab.point().mode == SourceMode::File {
                next.mode = SourceMode::File;
            }
            tab.navigation.record(next);
        }
        self.selection.remove(&id);
        self.reload(id);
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
        self.reload(id);
    }

    /// Records the visible line of the Content pane without adding history.
    pub fn note_line(&mut self, line: u32) {
        let Some(id) = self.tabs.active() else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(id)
            && tab.point().line != line
        {
            let mut next = tab.point().clone();
            next.line = line;
            tab.navigation.update_current(next);
        }
    }

    /// Closes a tab. The registration stays (`docs/spec.md:19`).
    pub fn close_tab(&mut self, id: u64) {
        self.tabs.close(id);
        self.views.remove(&id);
        self.history.remove(&id);
        self.selection.remove(&id);
        self.expanded.remove(&id);
        self.persist_all();
        if let Some(active) = self.tabs.active() {
            let registration = self.tabs.get(active).map(|tab| tab.registration);
            if let Some(registration) = registration {
                self.start_watch(registration);
            }
            self.reload(active);
        } else {
            self.watcher = None;
            self.watch_registration = None;
        }
    }

    pub fn activate_tab(&mut self, id: u64) {
        if !self.tabs.activate(id) {
            return;
        }
        let registration = self.tabs.get(id).map(|tab| tab.registration);
        if let Some(registration) = registration {
            self.start_watch(registration);
            self.reload(id);
        }
        self.persist_session();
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
            self.selection.remove(&tab);
            self.expanded.remove(&tab);
        }
        self.registry.remove(registration);
        self.reads.forget_registration(registration);
        for tab in self.tabs.entries_mut() {
            tab.reads.forget_registration(registration);
        }
        if self.watch_registration == Some(registration) {
            self.watcher = None;
            self.watch_registration = None;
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
                tab.navigation = Navigation::new(ViewPoint::diff(ViewRequest::WorkingTree));
                tab.reads = Default::default();
            }
            self.selection.remove(&tab);
            self.views.remove(&tab);
            self.start_watch(registration);
            self.reload(tab);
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
                Err(error) => state.status.failure = Some(error.to_string()),
            },
        );
    }

    fn start_watch(&mut self, registration: u64) {
        if self.watch_registration == Some(registration) {
            return;
        }
        self.watcher = None;
        self.watch_registration = None;
        let Some(entry) = self.registry.get(registration) else {
            return;
        };
        let worktree = entry.worktree.clone();
        let Ok(repo) = Repository::discover(&worktree) else {
            return;
        };
        match repo.watch(WatchOptions::default()) {
            Ok((watcher, rx)) => {
                self.watcher = Some((watcher, rx));
                self.watch_registration = Some(registration);
            }
            Err(error) => {
                self.status.failure = Some(error.to_string());
            }
        }
    }

    /// Asks the worker for the read marks a whole working file produces.
    fn request_full_text_reads(&mut self, tab_id: u64) {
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
        let mut records: Vec<StoredRead> = self
            .tabs
            .entries()
            .iter()
            .filter(|tab| tab.registration == registration)
            .flat_map(|tab| {
                tab.reads
                    .records()
                    .map(|(key, stamp)| stored_read(key, stamp))
            })
            .collect();
        for record in &self.reads.records {
            if record.registration == registration
                && !records.iter().any(|existing| existing == record)
            {
                records.push(record.clone());
            }
        }
        records
    }

    fn persist_reads(&mut self) {
        let mut records: Vec<StoredRead> = Vec::new();
        let mut seen = BTreeSet::new();
        for tab in self.tabs.entries() {
            for (key, stamp) in tab.reads.records() {
                let record = stored_read(key, stamp);
                let id = format!(
                    "{:?}|{:?}|{:?}",
                    record.registration, record.comparison, record.new_path
                );
                if seen.insert(id) {
                    records.push(record);
                }
            }
        }
        for record in self.reads.records.drain(..) {
            let id = format!(
                "{:?}|{:?}|{:?}",
                record.registration, record.comparison, record.new_path
            );
            if seen.insert(id) {
                records.push(record);
            }
        }
        self.reads.records = records;
        let _ = self.reads.save(&mut self.prefs);
    }

    // ----- persistence ----------------------------------------------------------

    pub fn persist_session(&mut self) {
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
                    pinned: tab.pinned,
                    order: order as u32,
                    view: StoredView::from_core(&tab.point().request),
                    file: tab.point().file.as_ref().map(RepoPath::display),
                    mode: Some(tab.point().mode),
                    line: tab.point().line,
                })
                .collect(),
            active: self.tabs.active_tab().map(|tab| tab.registration),
            layout: self.layout,
        };
        let _ = snapshot.save(&mut self.prefs);
    }

    fn persist_all(&mut self) {
        let _ = self.prefs.set(crate::persist::REGISTRY_KEY, &self.registry);
        let _ = self.settings.save(&mut self.prefs);
        self.persist_reads();
        self.persist_session();
    }

    /// Saves appearance changes and applies them immediately.
    pub fn save_settings(&mut self) {
        self.sync_rail();
        let _ = self.settings.save(&mut self.prefs);
        self.persist_session();
    }

    /// The vertical rail is visible exactly when tabs sit on the left.
    pub fn sync_rail(&mut self) {
        self.layout.visibility.rail = self.settings.tab_placement
            == crate::settings::TabPlacement::Left
            && !self.settings.tabs_hidden;
    }

    pub fn set_layout(&mut self) {
        let _ = self.prefs.set("layout", &self.layout);
        self.persist_session();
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
                mode: stored.mode.unwrap_or(SourceMode::Diff),
                line: stored.line.max(1),
            };
            let id = self.tabs.open(
                stored.registration,
                entry_worktree,
                stored.title,
                point.clone(),
            );
            if stored.pinned {
                self.tabs.set_pinned(id, true);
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
        self.sync_rail();
        // Only the selected tab reads; the others restore when they are picked.
        if let Some(active) = self.tabs.active() {
            let registration = self.tabs.get(active).map(|tab| tab.registration);
            if let Some(registration) = registration {
                self.start_watch(registration);
            }
            self.reload(active);
        }
    }

    // ----- helpers for the view -------------------------------------------------

    pub fn active_view(&self) -> Option<&LoadedView> {
        self.tabs
            .active()
            .and_then(|id| self.views.get(&id))
            .and_then(|data| data.view.as_ref())
    }

    pub fn active_view_line(&self) -> u32 {
        self.tabs
            .active_tab()
            .map(|tab| tab.point().line)
            .unwrap_or(1)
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
        let expanded = self.expanded.get(&tab).cloned().unwrap_or_default();
        let mut rows = Vec::new();
        for node in &view.tree.roots {
            push_tree(&mut rows, node, 0, &expanded, &query, self);
        }
        rows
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
            .map(|view| {
                view.tree
                    .roots
                    .iter()
                    .map(|node| node.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn commits(&self) -> Vec<gitto_core::CommitInfo> {
        self.tabs
            .active()
            .and_then(|id| self.history.get(&id))
            .map(|page| page.commits.clone())
            .unwrap_or_default()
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
        let commit_view = matches!(
            self.tabs.active_tab().map(|tab| &tab.point().request),
            Some(ViewRequest::Commit(_))
        );
        let compare_view = matches!(
            self.tabs.active_tab().map(|tab| &tab.point().request),
            Some(ViewRequest::Compare(_))
        );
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
            items.extend(group.into_iter().map(ChangeItem::Change));
        }
        items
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
            ViewRequest::Commit(oid) => oid.to_hex().chars().take(8).collect(),
            ViewRequest::Compare(_) => "Compare".to_owned(),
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
            self.status.failure = Some("could not find the running app".to_owned());
            return;
        };
        let Some(directory) = executable.parent() else {
            self.status.failure = Some("could not find the app's directory".to_owned());
            return;
        };
        let launcher = directory.join("gitto");
        if !launcher.is_file() {
            self.status.failure = Some(format!(
                "gitto was not found next to the app: {}",
                launcher.display()
            ));
            return;
        }
        let Some(home) = std::env::var_os("HOME") else {
            self.status.failure = Some("HOME is not set".to_owned());
            return;
        };
        let bin = PathBuf::from(home).join(".local").join("bin");
        if let Err(error) = std::fs::create_dir_all(&bin) {
            self.status.failure = Some(error.to_string());
            return;
        }
        let link = bin.join("gitto");
        if (link.exists() || link.symlink_metadata().is_ok())
            && let Err(error) = std::fs::remove_file(&link)
        {
            self.status.failure = Some(error.to_string());
            return;
        }
        match std::os::unix::fs::symlink(&launcher, &link) {
            Ok(()) => self.status.message = Some(format!("Installed {}", link.display())),
            Err(error) => self.status.failure = Some(error.to_string()),
        }
    }

    // ----- commands used by the view -------------------------------------------

    pub fn open_new_tab_overlay(&mut self) {
        self.overlay = Overlay::NewTab {
            query: Box::new(TextEdit::default()),
        };
    }

    pub fn open_settings(&mut self) {
        self.overlay = Overlay::Settings;
    }

    pub fn close_overlay(&mut self) {
        self.overlay = Overlay::None;
    }

    pub fn toggle_tabs_hidden(&mut self) {
        self.settings.tabs_hidden = !self.settings.tabs_hidden;
        self.save_settings();
    }

    pub fn hide_pane(&mut self, pane: crate::settings::Pane) {
        use crate::settings::Pane;
        match pane {
            Pane::Rail => self.settings.tabs_hidden = true,
            Pane::Files => self.layout.visibility.files = false,
            Pane::Changes => self.layout.visibility.changes = false,
            Pane::Commits => self.layout.visibility.commits = false,
        }
        self.update_layout();
        if pane == Pane::Rail {
            self.save_settings();
        }
    }

    pub fn toggle_focus(&mut self) {
        self.layout.focus = !self.layout.focus;
        self.update_layout();
    }

    pub fn collapse_all(&mut self) {
        if let Some(tab) = self.tabs.active() {
            self.expanded.remove(&tab);
        }
    }

    pub fn focus_tree_filter(&mut self) {
        // The filter field is always visible; clearing it restores the whole tree.
        self.tree_filter = TextEdit::default();
    }

    pub fn update_layout(&mut self) {
        let _ = self.prefs.set("layout", &self.layout);
        self.persist_session();
    }

    /// Divider drags convert a ratio back into the points the user chose.
    pub fn set_files_ratio(&mut self, ratio: f32) {
        self.layout.files = (ratio * self.window_width).clamp(crate::settings::FILES_MIN, 520.0);
        self.update_layout();
    }

    pub fn reset_files_width(&mut self) {
        self.layout.files = crate::settings::FILES_WIDTH;
        self.update_layout();
    }

    pub fn set_rail_ratio(&mut self, ratio: f32) {
        self.layout.rail = (ratio * self.window_width).clamp(crate::settings::RAIL_MIN, 320.0);
        self.update_layout();
    }

    pub fn reset_rail(&mut self) {
        self.layout.rail = crate::settings::RAIL_WIDTH;
        self.update_layout();
    }

    pub fn set_changes_ratio(&mut self, ratio: f32) {
        let total = (self.layout.changes + self.layout.commits).max(1.0);
        self.layout.changes = (ratio * total).clamp(
            crate::settings::CHANGES_MIN,
            total - crate::settings::COMMITS_MIN,
        );
        self.layout.commits = (total - self.layout.changes).max(crate::settings::COMMITS_MIN);
        self.update_layout();
    }

    pub fn reset_changes_width(&mut self) {
        self.layout.changes = crate::settings::CHANGES_WIDTH;
        self.layout.commits = crate::settings::COMMITS_WIDTH;
        self.update_layout();
    }

    pub fn set_content_ratio(&mut self, ratio: f32) {
        let side = (self.window_width
            - if self.layout.visibility.rail {
                self.layout.rail
            } else {
                0.0
            }
            - if self.layout.visibility.files {
                self.layout.files
            } else {
                0.0
            })
        .max(1.0);
        let right = (side * (1.0 - ratio)).max(crate::settings::CHANGES_MIN * 2.0);
        let weight = (self.layout.changes + self.layout.commits).max(1.0);
        self.layout.changes =
            (right * self.layout.changes / weight).clamp(crate::settings::CHANGES_MIN, 560.0);
        self.layout.commits = (right - self.layout.changes).max(crate::settings::COMMITS_MIN);
        self.update_layout();
    }

    pub fn reset_content_width(&mut self) {
        self.layout.changes = crate::settings::CHANGES_WIDTH;
        self.layout.commits = crate::settings::COMMITS_WIDTH;
        self.update_layout();
    }

    /// Marks the displayed difference read, when the user can see it.
    pub fn mark_visible_read(&mut self) -> bool {
        let Some(id) = self.tabs.active() else {
            return false;
        };
        if self.tabs.get(id).map(|tab| tab.point().mode) != Some(SourceMode::Diff) {
            return false;
        }
        let Some(file) = self
            .active_view()
            .and_then(|view| view.file.as_ref())
            .map(|file| (file.key.clone(), file.stamp.clone()))
        else {
            return false;
        };
        let Some(tab) = self.tabs.get_mut(id) else {
            return false;
        };
        if tab.reads.is_read(&file.0, &file.1) {
            return false;
        }
        let old_path = file.0.old_path.clone();
        let new_path = file.0.new_path.clone();
        tab.reads.mark(file.0, file.1);
        if let Some(data) = self.views.get_mut(&id)
            && let Some(view) = data.view.as_mut()
        {
            for (index, change) in view.changes.changes.iter().enumerate() {
                let touched = matches_path(change.old_path.as_ref(), &old_path)
                    || matches_path(change.new_path.as_ref(), &new_path);
                if touched && let Some(read) = view.read_rows.get_mut(index) {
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
        let restored = self.stored_tab(registration);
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
                        tab.navigation = Navigation::new(ViewPoint::diff(ViewRequest::WorkingTree));
                        tab.reads = Default::default();
                    }
                }
                self.persist_all();
                self.reload_active();
            }
            Err(error) => self.status.failure = Some(error.to_string()),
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
            self.reload(active);
        }
    }

    pub fn history_for_active(&self) -> Option<&HistoryPage> {
        self.tabs.active().and_then(|id| self.history.get(&id))
    }

    pub fn limits(&self) -> &ReadLimits {
        &self.limits
    }
}

/// One row of the Changes pane.
pub enum ChangeItem {
    Group {
        label: &'static str,
        additions: u32,
        deletions: u32,
    },
    Change(usize),
}

/// One visible row of the file tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub path: RepoPath,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub changed: bool,
    pub unread: bool,
}

fn push_tree(
    rows: &mut Vec<TreeRow>,
    node: &TreeNode,
    depth: usize,
    expanded: &BTreeSet<RepoPath>,
    query: &str,
    state: &State,
) {
    let is_dir = node.kind == NodeKind::Directory;
    let matches = query.is_empty() || node.path.display().to_lowercase().contains(query);
    if is_dir {
        let children_match = subtree_matches(node, query);
        if !matches && !children_match && !query.is_empty() {
            return;
        }
        let open = expanded.contains(&node.path) || (!query.is_empty() && children_match);
        rows.push(TreeRow {
            path: node.path.clone(),
            name: node.name.clone(),
            depth,
            is_dir,
            changed: node.mark.as_ref().is_some_and(|mark| mark.is_changed()),
            unread: subtree_unread(node, state),
        });
        if open {
            for child in &node.children {
                push_tree(rows, child, depth + 1, expanded, query, state);
            }
        }
    } else {
        if !matches {
            return;
        }
        rows.push(TreeRow {
            path: node.path.clone(),
            name: node.name.clone(),
            depth,
            is_dir,
            changed: node.mark.as_ref().is_some_and(|mark| mark.is_changed()),
            unread: state.tree_unread(&node.path),
        });
    }
}

fn subtree_matches(node: &TreeNode, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if node.path.display().to_lowercase().contains(query) {
        return true;
    }
    node.children
        .iter()
        .any(|child| subtree_matches(child, query))
}

fn subtree_unread(node: &TreeNode, state: &State) -> bool {
    if node.kind != NodeKind::Directory {
        return state.tree_unread(&node.path);
    }
    node.children
        .iter()
        .any(|child| subtree_unread(child, state))
}

fn matches_path(candidate: Option<&RepoPath>, path: &Option<RepoPath>) -> bool {
    match (candidate, path) {
        (Some(candidate), Some(path)) => candidate == path,
        _ => false,
    }
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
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

    fn state() -> State {
        State::new(Prefs::memory(), Arc::new(Shared::default()), None)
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
                line: 12,
            }],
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
        let before: Vec<u64> = state.tabs.entries().iter().map(|tab| tab.registration).collect();
        state.persist_session();
        state.reorder_tab(&before[0].to_string(), 0, 2);
        let order: Vec<u64> = state.tabs.entries().iter().map(|tab| tab.registration).collect();
        assert_eq!(order, vec![before[1], before[2], before[0]]);
        let saved = SessionSnapshot::load(&state.prefs);
        let mut saved: Vec<(u32, u64)> = saved
            .tabs
            .iter()
            .map(|tab| (tab.order, tab.registration))
            .collect();
        saved.sort();
        assert_eq!(
            saved.iter().map(|(_, registration)| *registration).collect::<Vec<_>>(),
            order
        );
        assert!(saved.iter().map(|(order, _)| *order).eq(0..3));
        // A reorder naming a tab that is not at `from` is ignored.
        state.reorder_tab(&before[2].to_string(), 0, 2);
        assert_eq!(
            state.tabs.entries().iter().map(|tab| tab.registration).collect::<Vec<_>>(),
            order
        );
    }
}
