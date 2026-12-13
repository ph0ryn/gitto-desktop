//! Background reads: comparisons, changes, trees, file contents, history and
//! search.
//!
//! Git runs off the UI thread (`docs/architecture.md:45`). Two workers split the
//! work: the primary lane serves the view and the selected file, so selecting a
//! file never waits behind a history page or a search on the auxiliary lane.
//! Every request carries the tab and the generation it was made for; the app
//! drops answers that no longer match (`docs/architecture.md:51`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};

use gitto_core::browse::read_state::RegistrationId;
use gitto_core::{
    ChangeList, ChangeRow, ChangeStatus, Comparison, ComparisonKey, ContentState, DiffOptions,
    DiffOutcome, DiffSide, Endpoint, FileChange, FileVersions, FileView, HistoryPage,
    HistoryRequest, NonTextReason, ReadKey, ReadLimits, ReadOptions, ReadSession, ReadStamp,
    RepoPath, Repository, SearchRequest, SearchResults, SideContent, ViewRequest, line_diff,
};

use crate::persist::StoredRead;
use crate::session::{ChangeId, ConflictSide, Generation, Ticket, worktree_matches_index};
use rune_kit::diff::{DiffOptions as RuneDiffOptions, FileDiff, FileStatus};

/// What the user selected in the tree or the change list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// A change row identified by its comparison and paths, not its position.
    Change(ChangeId),
    /// A path from the file tree, search results, or a breadcrumb.
    Path(RepoPath),
}

/// Which changes a change list row compares, as a read-state key.
///
/// A working-tree row is narrower than the whole view: a staged row compares
/// HEAD to the index, an unstaged row the index to the disk, and an untracked
/// row the empty tree to the disk (`docs/spec.md:42-44`). Keeping one key for
/// both rows would make reading one mark the other.
pub fn change_comparison(comparison: &Comparison, change: &FileChange) -> ComparisonKey {
    if comparison.kind == gitto_core::ComparisonKind::WorkingTree {
        match change.row {
            ChangeRow::Staged => ComparisonKey::Staged,
            ChangeRow::Unstaged => ComparisonKey::Unstaged,
            ChangeRow::Single if change.status == ChangeStatus::Untracked => {
                ComparisonKey::Untracked
            }
            ChangeRow::Single => comparison.key(),
        }
    } else {
        comparison.key()
    }
}

/// The stable identity of one change row.
pub fn change_id(comparison: &Comparison, change: &FileChange) -> ChangeId {
    ChangeId {
        comparison: change_comparison(comparison, change),
        old_path: change.old_path.clone(),
        new_path: change.new_path.clone(),
    }
}

/// The index of the change a selection names, if it still exists.
pub fn change_index(comparison: &Comparison, changes: &ChangeList, id: &ChangeId) -> Option<usize> {
    changes
        .changes
        .iter()
        .position(|change| change_id(comparison, change) == *id)
}

/// One view of a tab.
type LoadedFiles = Vec<(usize, LoadedFile)>;
type FileFailures = Vec<(usize, String)>;

/// The comparison and change list of one read, shared by the whole view and the
/// selected file so both use the same snapshot.
struct ReadSnapshot<'a> {
    repo: &'a Repository,
    registration: u64,
    worktree: &'a Path,
    comparison: &'a Comparison,
    changes: &'a ChangeList,
}

impl ReadSnapshot<'_> {
    fn row_key(&self, change: &FileChange) -> ReadKey {
        row_key(self.registration, self.worktree, self.comparison, change)
    }
}

#[derive(Clone, Debug)]
pub struct LoadedView {
    pub branch: Option<String>,
    pub comparison: Comparison,
    pub changes: Arc<ChangeList>,
    pub tree: Arc<gitto_core::browse::tree::TreeSnapshot>,
    pub file: Option<LoadedFile>,
    /// Why the selected file could not be read. Distinguished from no selection
    /// and from an empty file (`docs/spec.md:59`).
    pub file_error: Option<String>,
    /// Loaded prefix in change-list order, read when no file is selected so
    /// the Content pane can scroll one diff of the whole comparison
    /// (`docs/spec.md:57`). Empty when a single file is selected.
    pub files: LoadedFiles,
    pub(crate) prepared: Vec<FileDiff>,
    /// Changes whose file could not be read, with the reason.
    pub file_failures: FileFailures,
    /// Which change rows were read before and still match their content.
    pub read_rows: Vec<bool>,
    /// Read records confirmed against the current content.
    pub records: Vec<(ReadKey, ReadStamp)>,
}

/// One file with its versions, contents and diff.
#[derive(Clone, Debug)]
pub struct LoadedFile {
    pub versions: FileVersions,
    pub view: FileView,
    pub diff: DiffOutcome,
    pub stamp: ReadStamp,
    pub key: ReadKey,
}

/// The result of one background request.
pub enum Outcome {
    DiffPage {
        ticket: Ticket,
        offset: usize,
        result: Result<DiffPage, String>,
    },
    View {
        ticket: Ticket,
        result: Result<Box<LoadedView>, String>,
    },
    /// One file of a view that the app already holds, read on its own.
    File {
        ticket: Ticket,
        selection: Selection,
        result: Result<Box<LoadedFile>, String>,
    },
    History {
        ticket: Ticket,
        request: HistoryRequest,
        result: Result<HistoryPage, String>,
    },
    Search {
        ticket: Ticket,
        request: SearchRequest,
        result: Result<SearchResults, String>,
    },
    /// Read marks produced by opening a whole working file.
    FullTextReads {
        ticket: Ticket,
        result: Result<Vec<(ReadKey, ReadStamp)>, String>,
    },
}

/// The two read lanes.
///
/// The primary lane serves the view and the selected file; the auxiliary lane
/// serves history, search and whole-file reads. A long `git log` or `git grep`
/// therefore never blocks a file selection (`docs/architecture.md:45`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Lane {
    Primary,
    Aux,
}

/// What one request reads, used to tell which waiting or running request a new
/// one replaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    DiffPage,
    View,
    File,
    FullText,
    History,
    Search,
}

enum Job {
    DiffPage {
        ticket: Ticket,
        registration: u64,
        worktree: PathBuf,
        changes: Arc<ChangeList>,
        range: std::ops::Range<usize>,
        limits: ReadLimits,
        cancel: gitto_core::CancelToken,
    },
    View {
        ticket: Ticket,
        registration: u64,
        worktree: PathBuf,
        request: ViewRequest,
        selection: Option<Selection>,
        anchor: Option<RepoPath>,
        stored: Vec<StoredRead>,
        limits: ReadLimits,
        conflict: Option<ConflictSide>,
        cancel: gitto_core::CancelToken,
    },
    /// One file of a comparison the app already read, without relisting the
    /// view it belongs to.
    File {
        ticket: Ticket,
        registration: u64,
        worktree: PathBuf,
        comparison: Comparison,
        change: Option<FileChange>,
        has_conflicts: bool,
        selection: Selection,
        limits: ReadLimits,
        conflict: Option<ConflictSide>,
        compute_diff: bool,
        cancel: gitto_core::CancelToken,
    },
    FullText {
        ticket: Ticket,
        registration: u64,
        worktree: PathBuf,
        path: RepoPath,
        limits: ReadLimits,
        cancel: gitto_core::CancelToken,
    },
    History {
        ticket: Ticket,
        worktree: PathBuf,
        from: Endpoint,
        path: Option<RepoPath>,
        offset: usize,
        limit: usize,
        limits: ReadLimits,
        cancel: gitto_core::CancelToken,
    },
    Search {
        ticket: Ticket,
        worktree: PathBuf,
        request: SearchRequest,
        limits: ReadLimits,
        cancel: gitto_core::CancelToken,
    },
}

impl Job {
    fn tab(&self) -> u64 {
        match self {
            Job::DiffPage { ticket, .. }
            | Job::View { ticket, .. }
            | Job::File { ticket, .. }
            | Job::FullText { ticket, .. }
            | Job::History { ticket, .. }
            | Job::Search { ticket, .. } => ticket.tab,
        }
    }

    fn cancel_token(&self) -> &gitto_core::CancelToken {
        match self {
            Job::DiffPage { cancel, .. }
            | Job::View { cancel, .. }
            | Job::File { cancel, .. }
            | Job::FullText { cancel, .. }
            | Job::History { cancel, .. }
            | Job::Search { cancel, .. } => cancel,
        }
    }

    fn generation(&self) -> Generation {
        match self {
            Job::DiffPage { ticket, .. }
            | Job::View { ticket, .. }
            | Job::File { ticket, .. }
            | Job::FullText { ticket, .. }
            | Job::History { ticket, .. }
            | Job::Search { ticket, .. } => ticket.generation,
        }
    }

    fn lane(&self) -> Lane {
        match self {
            Job::DiffPage { .. } | Job::View { .. } | Job::File { .. } => Lane::Primary,
            Job::FullText { .. } | Job::History { .. } | Job::Search { .. } => Lane::Aux,
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Job::DiffPage { .. } => Kind::DiffPage,
            Job::View { .. } => Kind::View,
            Job::File { .. } => Kind::File,
            Job::FullText { .. } => Kind::FullText,
            Job::History { .. } => Kind::History,
            Job::Search { .. } => Kind::Search,
        }
    }

    /// Whether this request makes the waiting `queued` one unnecessary
    /// (`docs/architecture.md:51`).
    ///
    /// A newer generation always wins. Within one generation only a repeated
    /// request of the same kind replaces its predecessor: the last of a burst of
    /// file selections is the only one worth reading, and a new search makes
    /// the waiting query obsolete.
    fn supersedes(&self, queued: &Job) -> bool {
        if queued.tab() != self.tab() {
            return false;
        }
        if queued.generation() < self.generation() {
            return true;
        }
        if queued.generation() > self.generation() {
            return false;
        }
        match (self.kind(), queued.kind()) {
            (Kind::History, Kind::History) => self.starts_history(),
            (kind, waiting) => kind == waiting,
        }
    }

    /// Whether this request opens a history list at its first page.
    fn starts_history(&self) -> bool {
        match self {
            Job::History { offset, .. } => *offset == 0,
            _ => false,
        }
    }

    /// Whether this request makes the job already running pointless.
    ///
    /// A primary read supersedes an older read of its own kind or a
    /// pending diff page. Selecting a file must leave the initial view
    /// that the tab is waiting for intact.
    fn cancels(&self, running: &Running) -> bool {
        self.lane() == Lane::Primary
            && (running.kind == self.kind() || running.kind == Kind::DiffPage)
            && running.generation <= self.generation()
    }
}

/// The job a lane runs right now.
struct Running {
    kind: Kind,
    generation: Generation,
    cancel: gitto_core::CancelToken,
}

/// The requests waiting for the read workers.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// The tab whose requests run first; every other tab's waiting job is
    /// discarded (`docs/architecture.md:51`).
    active: Option<u64>,
    /// Cancellation handles of the jobs now running, by lane and tab. The two
    /// lanes run at the same time, so a tab can have one job on each.
    running: HashMap<(Lane, u64), Running>,
}

impl Queue {
    /// Takes `job` unless its tab is asleep, dropping everything it replaces.
    fn accept(&mut self, job: Job) {
        if self.active.is_some() && self.active != Some(job.tab()) {
            job.cancel_token().cancel();
            return;
        }
        self.jobs.retain(|queued| {
            let superseded = job.supersedes(queued);
            if superseded {
                queued.cancel_token().cancel();
            }
            !superseded
        });
        if let Some(running) = self.running.get(&(job.lane(), job.tab()))
            && job.cancels(running)
        {
            // The worker drops the answer of a cancelled read.
            running.cancel.cancel();
        }
        self.jobs.push_back(job);
    }
}

#[derive(Default)]
struct SharedQueue {
    state: Mutex<Queue>,
    wake: Condvar,
}

/// A worker thread reading repositories for the window.
pub struct Backend {
    queue: Arc<SharedQueue>,
    rx: Receiver<Outcome>,
    waker: Arc<Mutex<Option<rune::Waker>>>,
}

impl Backend {
    pub fn new() -> Backend {
        let (out_tx, out_rx) = mpsc::channel::<Outcome>();
        let waker: Arc<Mutex<Option<rune::Waker>>> = Arc::new(Mutex::new(None));
        let queue = Arc::new(SharedQueue::default());
        for (name, lane) in [
            ("gitto-reads-primary", Lane::Primary),
            ("gitto-reads-aux", Lane::Aux),
        ] {
            let worker_queue = Arc::clone(&queue);
            let worker_waker = Arc::clone(&waker);
            let worker_out = out_tx.clone();
            std::thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || work(&worker_queue, &worker_waker, &worker_out, lane))
                .expect("spawn a read worker");
        }
        Backend {
            queue,
            rx: out_rx,
            waker,
        }
    }

    /// Gives the worker a way to wake the UI thread when an answer is ready.
    pub fn set_waker(&self, waker: rune::Waker) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(waker);
        }
    }

    /// Answers that arrived since the last poll.
    pub fn take(&self) -> Vec<Outcome> {
        self.rx.try_iter().collect()
    }

    /// Makes `tab` the only tab whose reads run. Waiting jobs of other tabs are
    /// discarded and their running reads are cancelled.
    pub fn set_active_tab(&self, tab: Option<u64>) {
        if let Ok(mut state) = self.queue.state.lock() {
            state.active = tab;
            state.jobs.retain(|job| {
                let keep = Some(job.tab()) == tab;
                if !keep {
                    job.cancel_token().cancel();
                }
                keep
            });
            // Every running read belongs to an older generation once the
            // selection or the point changes, on either lane.
            for running in state.running.values() {
                running.cancel.cancel();
            }
        }
        self.queue.wake.notify_all();
    }

    fn enqueue(&self, job: Job) {
        if let Ok(mut state) = self.queue.state.lock() {
            state.accept(job);
        }
        self.queue.wake.notify_all();
    }

    pub(crate) fn request_diff_page(
        &self,
        ticket: Ticket,
        registration: u64,
        worktree: &Path,
        changes: Arc<ChangeList>,
        range: std::ops::Range<usize>,
        limits: ReadLimits,
    ) {
        self.enqueue(Job::DiffPage {
            ticket,
            registration,
            worktree: worktree.to_owned(),
            changes,
            range,
            limits,
            cancel: gitto_core::CancelToken::new(),
        });
    }

    pub fn request_view(
        &self,
        ticket: Ticket,
        registration: u64,
        worktree: &Path,
        request: ViewRequest,
        selection: Option<Selection>,
        context: ReadContext,
    ) {
        self.enqueue(Job::View {
            ticket,
            registration,
            worktree: worktree.to_path_buf(),
            request,
            selection,
            anchor: context.anchor,
            stored: context.stored,
            limits: context.limits,
            conflict: context.conflict,
            cancel: context.cancel,
        });
    }

    pub fn request_full_text_reads(
        &self,
        ticket: Ticket,
        registration: u64,
        worktree: &Path,
        path: RepoPath,
        limits: ReadLimits,
    ) {
        self.enqueue(Job::FullText {
            ticket,
            registration,
            worktree: worktree.to_path_buf(),
            path,
            limits,
            cancel: gitto_core::CancelToken::new(),
        });
    }

    /// Reads one file of a comparison the app already shows, without reloading
    /// the whole view.
    ///
    /// `change` is the row of a change selection; `has_conflicts` comes from the
    /// change list, so a conflict-free path needs no `git ls-files` lookup.
    /// `compute_diff` lets a file-only read skip the line alignment it does not
    /// display.
    #[allow(clippy::too_many_arguments)]
    pub fn request_file(
        &self,
        ticket: Ticket,
        registration: u64,
        worktree: &Path,
        comparison: Comparison,
        change: Option<FileChange>,
        has_conflicts: bool,
        selection: Selection,
        limits: ReadLimits,
        conflict: Option<ConflictSide>,
        compute_diff: bool,
        cancel: gitto_core::CancelToken,
    ) {
        self.enqueue(Job::File {
            ticket,
            registration,
            worktree: worktree.to_path_buf(),
            comparison,
            change,
            has_conflicts,
            selection,
            limits,
            conflict,
            compute_diff,
            cancel,
        });
    }

    pub fn request_history(
        &self,
        ticket: Ticket,
        worktree: &Path,
        request: HistoryRequest,
        limits: ReadLimits,
    ) {
        self.enqueue(Job::History {
            ticket,
            worktree: worktree.to_path_buf(),
            from: request.from,
            path: request.path,
            offset: request.offset,
            limit: request.limit,
            limits,
            cancel: gitto_core::CancelToken::new(),
        });
    }

    pub fn request_search(
        &self,
        ticket: Ticket,
        worktree: &Path,
        request: SearchRequest,
        limits: ReadLimits,
    ) {
        self.enqueue(Job::Search {
            ticket,
            worktree: worktree.to_path_buf(),
            request,
            limits,
            cancel: gitto_core::CancelToken::new(),
        });
    }
}

impl Default for Backend {
    fn default() -> Self {
        Self::new()
    }
}

/// Removes and returns the next job of `lane` the active tab asked for,
/// dropping every waiting job of another tab (`docs/architecture.md:51`).
fn take_next(shared: &SharedQueue, lane: Lane) -> Option<Job> {
    let Ok(mut state) = shared.state.lock() else {
        return None;
    };
    loop {
        if let Some(active) = state.active {
            state.jobs.retain(|job| {
                let keep = job.tab() == active;
                if !keep {
                    job.cancel_token().cancel();
                }
                keep
            });
        }
        if let Some(pos) = state.jobs.iter().position(|job| {
            job.lane() == lane && (state.active.is_none() || state.active == Some(job.tab()))
        }) {
            return state.jobs.remove(pos);
        }
        state = shared.wake.wait(state).ok()?;
    }
}

/// Read settings, the saved records and the chosen conflict version of one tab.
#[derive(Clone, Default)]
pub struct ReadContext {
    pub anchor: Option<RepoPath>,
    pub limits: ReadLimits,
    pub stored: Vec<StoredRead>,
    pub conflict: Option<ConflictSide>,
    pub cancel: gitto_core::CancelToken,
}

/// Serves one lane until the window is gone.
fn work(
    queue: &SharedQueue,
    waker: &Mutex<Option<rune::Waker>>,
    out: &mpsc::Sender<Outcome>,
    lane: Lane,
) {
    loop {
        let Some(job) = take_next(queue, lane) else {
            continue;
        };
        if job.cancel_token().is_cancelled() {
            continue;
        }
        let tab = job.tab();
        let running = Running {
            kind: job.kind(),
            generation: job.generation(),
            cancel: job.cancel_token().clone(),
        };
        if let Ok(mut state) = queue.state.lock() {
            state.running.insert((lane, tab), running);
        }
        let outcome = run(job);
        if let Ok(mut state) = queue.state.lock() {
            state.running.remove(&(lane, tab));
        }
        if let Some(outcome) = outcome {
            let _ = out.send(outcome);
            if let Some(waker) = waker.lock().ok().and_then(|slot| slot.clone()) {
                waker();
            }
        }
    }
}

fn run(job: Job) -> Option<Outcome> {
    if job.cancel_token().is_cancelled() {
        return None;
    }
    let outcome = match job {
        Job::DiffPage {
            ticket,
            registration,
            worktree,
            changes,
            range,
            limits,
            cancel,
        } => {
            let options = ReadOptions::new(limits).with_cancel(cancel.clone());
            let result = with_repository(&worktree, |repo, session| {
                let snapshot = ReadSnapshot {
                    repo,
                    registration,
                    worktree: &worktree,
                    comparison: &changes.comparison,
                    changes: &changes,
                };
                Ok(load_page(
                    &snapshot,
                    session,
                    &options,
                    range.start,
                    range.end,
                ))
            });
            if cancel.is_cancelled() {
                return None;
            }
            Outcome::DiffPage {
                ticket,
                offset: range.start,
                result,
            }
        }
        Job::View {
            ticket,
            registration,
            worktree,
            request,
            selection,
            anchor,
            stored,
            limits,
            conflict,
            cancel,
        } => {
            let options = ReadOptions::new(limits).with_cancel(cancel.clone());
            let result = load_view(
                registration,
                worktree,
                request,
                selection,
                ReadContext {
                    anchor,
                    limits: options.limits.clone(),
                    stored,
                    conflict,
                    cancel: cancel.clone(),
                },
            );
            if cancel.is_cancelled() {
                return None;
            }
            Outcome::View {
                ticket,
                result: result.map(Box::new),
            }
        }
        Job::File {
            ticket,
            registration,
            worktree,
            comparison,
            change,
            has_conflicts,
            selection,
            limits,
            conflict,
            compute_diff,
            cancel,
        } => {
            let result = load_file_only(
                registration,
                &worktree,
                &comparison,
                change,
                has_conflicts,
                selection.clone(),
                &limits,
                conflict,
                compute_diff,
            );
            if cancel.is_cancelled() {
                return None;
            }
            Outcome::File {
                ticket,
                selection,
                result: result.map(Box::new),
            }
        }
        Job::FullText {
            ticket,
            registration,
            worktree,
            path,
            limits,
            cancel,
        } => {
            let result = full_text_reads(registration, &worktree, &path, &limits);
            if cancel.is_cancelled() {
                return None;
            }
            Outcome::FullTextReads { ticket, result }
        }
        Job::History {
            ticket,
            worktree,
            from,
            path,
            offset,
            limit,
            limits,
            cancel,
        } => {
            let request = HistoryRequest {
                from,
                path,
                offset,
                limit,
            };
            let result = with_repository_only(&worktree, |repo| {
                let options = ReadOptions::new(limits).with_cancel(cancel.clone());
                HISTORY
                    .with_borrow_mut(|pager| pager.page(repo, &request, &options))
                    .map_err(describe)
            });
            if cancel.is_cancelled() {
                return None;
            }
            Outcome::History {
                ticket,
                request,
                result,
            }
        }
        Job::Search {
            ticket,
            worktree,
            request,
            limits,
            cancel,
        } => {
            let result = with_repository_only(&worktree, |repo| {
                repo.search(
                    &request,
                    &ReadOptions::new(limits).with_cancel(cancel.clone()),
                )
                .map_err(describe)
            });
            if cancel.is_cancelled() {
                return None;
            }
            Outcome::Search {
                ticket,
                request,
                result,
            }
        }
    };
    Some(outcome)
}

fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Worktrees whose repository one worker keeps open.
///
/// Only the active tab reads, so keeping one entry drops the previous
/// worktree's `cat-file --batch` child and commit-tree cache on tab switch.
const MAX_CACHED_REPOS: usize = 1;

thread_local! {
    static HISTORY: RefCell<gitto_core::browse::history::HistoryPager> = RefCell::default();
    /// The repositories this worker thread has open. Each lane runs on its own
    /// thread, so the lanes cache separately and never share a read session.
    static REPOS: RefCell<WorkerCache> = RefCell::new(WorkerCache::default());
}

/// A repository and the optional reader that serves it.
struct CachedRepo {
    repo: Repository,
    session: Option<ReadSession>,
}

impl CachedRepo {
    /// Whether the cache entry can still serve reads: the worktree still holds
    /// its `.git` entry and the Git directory it resolved still exists.
    fn still_present(&self) -> bool {
        let worktree = self.repo.worktree();
        worktree.join(".git").exists() && self.repo.git_dir().exists()
    }
}

/// The repositories of one worker thread, by worktree.
#[derive(Default)]
struct WorkerCache {
    repos: HashMap<PathBuf, CachedRepo>,
}

impl WorkerCache {
    /// The repository of `worktree`, discovered on first use and reused after
    /// that.
    fn entry(&mut self, worktree: &Path) -> Result<&mut CachedRepo, String> {
        // A deleted or re-cloned worktree has no usable entry.
        if self
            .repos
            .get(worktree)
            .is_some_and(|entry| !entry.still_present())
        {
            self.repos.remove(worktree);
        }
        if !self.repos.contains_key(worktree) {
            if self.repos.len() >= MAX_CACHED_REPOS {
                self.repos.clear();
            }
            let repo = Repository::discover(worktree).map_err(describe)?;
            self.repos.insert(
                worktree.to_path_buf(),
                CachedRepo {
                    repo,
                    session: None,
                },
            );
        }
        Ok(self
            .repos
            .get_mut(worktree)
            .expect("the worktree entry was cached above"))
    }
}

/// Runs `read` with the repository of `worktree` without starting a resident
/// `ReadSession` (`cat-file --batch` child).
fn with_repository_only<T>(
    worktree: &Path,
    read: impl FnOnce(&Repository) -> Result<T, String>,
) -> Result<T, String> {
    REPOS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let (result, gone) = {
            let entry = cache.entry(worktree)?;
            let result = read(&entry.repo);
            let gone = result.is_err() && !entry.still_present();
            (result, gone)
        };
        if gone {
            cache.repos.remove(worktree);
        }
        result
    })
}

/// Runs `read` with the repository and read session of `worktree`.
///
/// Reusing both skips the `git rev-parse` group of discovery and keeps the
/// resident `cat-file --batch` child and the commit tree cache alive between
/// jobs. A read that failed after its repository went away drops the entry, so
/// the next job discovers the worktree again instead of failing forever.
fn with_repository<T>(
    worktree: &Path,
    read: impl FnOnce(&Repository, &mut ReadSession) -> Result<T, String>,
) -> Result<T, String> {
    REPOS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let (result, gone) = {
            let entry = cache.entry(worktree)?;
            let session = entry
                .session
                .get_or_insert_with(|| entry.repo.read_session());
            let result = read(&entry.repo, session);
            let gone = result.is_err() && !entry.still_present();
            (result, gone)
        };
        if gone {
            cache.repos.remove(worktree);
        }
        result
    })
}

/// Reads a whole view: comparison, changes, tree, and the selected file.
pub fn load_view(
    registration: u64,
    worktree: PathBuf,
    request: ViewRequest,
    selection: Option<Selection>,
    context: ReadContext,
) -> Result<LoadedView, String> {
    with_repository(&worktree, |repo, session| {
        read_view(
            repo,
            session,
            registration,
            &worktree,
            request,
            selection,
            context,
        )
    })
}

/// Reads a whole view through an open repository and its read session.
fn read_view(
    repo: &Repository,
    session: &mut ReadSession,
    registration: u64,
    worktree: &Path,
    request: ViewRequest,
    selection: Option<Selection>,
    context: ReadContext,
) -> Result<LoadedView, String> {
    let options = ReadOptions::new(context.limits.clone()).with_cancel(context.cancel.clone());
    let comparison = repo.open_view(&request).map_err(describe)?;
    // Listing the target files does not depend on status or diff statistics.
    let (changes, entries) = std::thread::scope(|scope| {
        let listing = scope.spawn(|| repo.all_files(comparison.new));
        let changes = repo.changes(&comparison, &options);
        (
            changes,
            listing.join().expect("file listing thread panicked"),
        )
    });
    let changes = changes.map_err(describe)?;
    if options.is_cancelled() {
        return Err("the read was cancelled".to_owned());
    }
    let tree = session.refresh_tree(entries.map_err(describe)?, &changes);
    if options.is_cancelled() {
        return Err("the read was cancelled".to_owned());
    }

    let snapshot = ReadSnapshot {
        repo,
        registration,
        worktree,
        comparison: &comparison,
        changes: &changes,
    };
    let (file, file_error, page) = match selection {
        Some(selection) => {
            match load_file(
                &snapshot,
                session,
                &selection,
                &context.limits,
                context.conflict,
            ) {
                Ok(file) => (Some(file), None, DiffPage::default()),
                Err(error) => (None, Some(error), DiffPage::default()),
            }
        }
        None => {
            let anchor = context
                .anchor
                .as_ref()
                .and_then(|path| {
                    changes.changes.iter().position(|change| {
                        change.new_path.as_ref() == Some(path)
                            || change.old_path.as_ref() == Some(path)
                    })
                })
                .unwrap_or(0);
            (
                None,
                None,
                load_page(&snapshot, session, &options, 0, anchor + FIRST_PAGE),
            )
        }
    };

    let DiffPage {
        files,
        failures: file_failures,
        prepared,
    } = page;
    // Files just read for display already carry their stamps, so confirming
    // the stored records costs no second read of those sides.
    let mut loaded_stamps: HashMap<ReadKey, ReadStamp> = HashMap::new();
    if let Some(file) = &file {
        loaded_stamps.insert(file.key.clone(), file.stamp.clone());
    }
    for (_, loaded) in &files {
        loaded_stamps.insert(loaded.key.clone(), loaded.stamp.clone());
    }
    let records = confirmed_records(
        &snapshot,
        session,
        &context.stored,
        &context.limits,
        &options,
        &loaded_stamps,
    );
    let known: HashSet<ReadKey> = records.iter().map(|(key, _)| key.clone()).collect();
    let read_rows = changes
        .changes
        .iter()
        .map(|change| known.contains(&snapshot.row_key(change)))
        .collect();
    Ok(LoadedView {
        branch: repo.current_branch().map_err(describe)?,
        comparison,
        changes: Arc::new(changes),
        prepared,
        tree,
        file,
        file_error,
        files,
        file_failures,
        read_rows,
        records,
    })
}

/// One file of the Kit diff, from core's resolved versions and contents.
///
/// Only display rows come from the Kit diff function; which files and which
/// sides are compared stays with `gitto-core` (`docs/architecture.md`).
pub(crate) fn diff_file(change: Option<&FileChange>, loaded: &LoadedFile) -> FileDiff {
    let old = side_text(&loaded.view.old).unwrap_or("");
    let new = side_text(&loaded.view.new).unwrap_or("");
    let mut file = FileDiff::between_with(
        loaded.versions.old_path.as_ref().map(RepoPath::display),
        loaded.versions.new_path.as_ref().map(RepoPath::display),
        old,
        new,
        RuneDiffOptions::new(),
    );
    if let Some(change) = change {
        file.status = match change.status {
            gitto_core::ChangeStatus::Added | gitto_core::ChangeStatus::Untracked => {
                FileStatus::Added
            }
            gitto_core::ChangeStatus::Deleted => FileStatus::Deleted,
            gitto_core::ChangeStatus::Renamed => FileStatus::Renamed,
            gitto_core::ChangeStatus::Copied => FileStatus::Copied,
            _ => FileStatus::Modified,
        };
        if change.is_binary {
            file.binary = true;
        }
    }
    if matches!(loaded.diff, gitto_core::DiffOutcome::NotText { .. }) {
        file.binary = true;
    }
    file
}

/// Drops the raw file bytes stored inside a whole-comparison [`LoadedFile`]
/// after its [`FileDiff`] has been built for the UI, keeping read keys, stamps,
/// versions and non-text classification intact.
fn release_loaded_bytes(loaded: &mut LoadedFile) {
    release_side_bytes(&mut loaded.view.old.state);
    release_side_bytes(&mut loaded.view.new.state);
}

fn release_side_bytes(state: &mut gitto_core::ContentState) {
    use gitto_core::ContentState;
    match state {
        ContentState::Text { bytes } => {
            *bytes = Vec::new();
        }
        ContentState::Binary { head, full, .. } => {
            *head = Vec::new();
            *full = None;
        }
        ContentState::Symlink { target } => {
            *target = Vec::new();
        }
        ContentState::Submodule { .. }
        | ContentState::Absent
        | ContentState::TooLarge { .. }
        | ContentState::Unreadable { .. } => {}
    }
}

const FIRST_PAGE: usize = 16;
pub(crate) const PAGE_SIZE: usize = 64;

#[derive(Default)]
pub struct DiffPage {
    pub(crate) files: LoadedFiles,
    pub(crate) failures: FileFailures,
    pub(crate) prepared: Vec<FileDiff>,
}

fn load_page(
    snapshot: &ReadSnapshot<'_>,
    session: &mut ReadSession,
    options: &ReadOptions,
    start: usize,
    end: usize,
) -> DiffPage {
    let mut page = DiffPage::default();
    let mut resolved = Vec::new();
    for (index, change) in snapshot
        .changes
        .changes
        .iter()
        .enumerate()
        .take(end)
        .skip(start)
    {
        if options.is_cancelled() {
            return page;
        }
        match snapshot.repo.change_versions(snapshot.comparison, change) {
            Ok(versions) => resolved.push((index, versions, snapshot.row_key(change))),
            Err(error) => page.failures.push((index, describe(error))),
        }
    }
    let pairs: Vec<_> = resolved.iter().map(|(_, v, _)| v.pair.clone()).collect();
    let views = session.iter_file_views(&pairs, &options.limits);
    let prepare = |(index, mut file): (usize, LoadedFile)| {
        let diff = diff_file(snapshot.changes.changes.get(index), &file);
        release_loaded_bytes(&mut file);
        (index, file, diff)
    };
    // Rendezvous rather than queueing raw file pairs. The reader can also
    // align a file when the other CPU is busy. Never start a thread per file.
    let ready = std::thread::scope(|scope| {
        let (send, receive) = mpsc::sync_channel(0);
        let parallel =
            pairs.len() > 1 && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1);
        let worker = parallel
            .then(|| scope.spawn(move || receive.into_iter().map(prepare).collect::<Vec<_>>()));
        let mut ready = Vec::new();
        for ((index, versions, key), view) in resolved.into_iter().zip(views) {
            if options.is_cancelled() {
                break;
            }
            let result = view
                .map_err(describe)
                .and_then(|view| finish_loaded_file(snapshot.repo, versions, key, view, true));
            match result {
                Ok(file) => {
                    if let Err(
                        mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job),
                    ) = send.try_send((index, file))
                    {
                        ready.push(prepare(job));
                    }
                }
                Err(error) => page.failures.push((index, error)),
            }
        }
        drop(send);
        if let Some(worker) = worker {
            ready.extend(worker.join().expect("diff worker panicked"));
            ready.sort_unstable_by_key(|entry| entry.0);
        }
        ready
    });
    for (index, file, diff) in ready {
        page.files.push((index, file));
        page.prepared.push(diff);
    }
    page
}

fn row_key(
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    change: &FileChange,
) -> ReadKey {
    change_read_key(registration, worktree, comparison, change)
}

/// The read identity of one change row of a comparison.
pub fn change_read_key(
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    change: &FileChange,
) -> ReadKey {
    ReadKey::new(
        RegistrationId(registration),
        worktree.to_path_buf(),
        change_comparison(comparison, change),
        change.old_path.clone(),
        change.new_path.clone(),
    )
}

/// Re-checks the stored read records of one comparison against today's content.
///
/// Only rows the user read before are checked; every other row stays unread
/// without running Git for it. Rows just loaded for display reuse their
/// stamps, and the rest are stamped in one batch that shares its tree and
/// index listings instead of re-reading both sides of every row.
fn confirmed_records(
    snapshot: &ReadSnapshot<'_>,
    session: &mut ReadSession,
    stored: &[StoredRead],
    limits: &ReadLimits,
    options: &ReadOptions,
    loaded_stamps: &HashMap<ReadKey, ReadStamp>,
) -> Vec<(ReadKey, ReadStamp)> {
    let mut stored_by_key: HashMap<ReadKey, &StoredRead> = HashMap::new();
    for record in stored {
        if let Some(key) = record.key() {
            stored_by_key.entry(key).or_insert(record);
        }
    }
    // One outcome slot per change, in list order; pending rows are stamped
    // together after the rows already on screen are settled.
    let mut outcomes: Vec<Option<(ReadKey, ReadStamp)>> =
        vec![None; snapshot.changes.changes.len()];
    let mut pending: Vec<(usize, ReadKey, gitto_core::VersionPair)> = Vec::new();
    for (index, change) in snapshot.changes.changes.iter().enumerate() {
        if options.is_cancelled() {
            break;
        }
        let key = snapshot.row_key(change);
        let Some(record) = stored_by_key.get(&key) else {
            continue;
        };
        if let Some(stamp) = loaded_stamps.get(&key) {
            if record.matches(stamp) {
                outcomes[index] = Some((key, stamp.clone()));
            }
            continue;
        }
        let Ok(versions) = snapshot.repo.change_versions(snapshot.comparison, change) else {
            continue;
        };
        pending.push((index, key, versions.pair));
    }
    if !options.is_cancelled() && !pending.is_empty() {
        let pairs: Vec<gitto_core::VersionPair> =
            pending.iter().map(|(_, _, pair)| pair.clone()).collect();
        let stamps = session.read_stamps(&pairs, limits);
        for ((index, key, _), stamp) in pending.iter().zip(stamps) {
            let Ok(stamp) = stamp else {
                continue;
            };
            if stored_by_key
                .get(key)
                .is_some_and(|record| record.matches(&stamp))
            {
                outcomes[*index] = Some((key.clone(), stamp));
            }
        }
    }
    outcomes.into_iter().flatten().collect()
}

/// Reads the selected file of a view from the change list the view already
/// read.
fn load_file(
    snapshot: &ReadSnapshot<'_>,
    session: &mut ReadSession,
    selection: &Selection,
    limits: &ReadLimits,
    conflict: Option<ConflictSide>,
) -> Result<LoadedFile, String> {
    let change = match selection {
        Selection::Change(id) => {
            let index = change_index(snapshot.comparison, snapshot.changes, id)
                .ok_or_else(|| "the change no longer exists".to_owned())?;
            snapshot.changes.changes.get(index).cloned()
        }
        Selection::Path(path) => snapshot
            .changes
            .changes
            .iter()
            .find(|change| {
                change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
            })
            .cloned(),
    };
    read_file(
        snapshot.repo,
        session,
        FileTarget {
            registration: snapshot.registration,
            worktree: snapshot.worktree,
            comparison: snapshot.comparison,
            change,
            has_conflicts: snapshot.changes.has_conflicts,
            selection,
            limits,
            conflict,
            compute_diff: true,
        },
    )
}

/// What one file read resolves: the selection, the change row that identifies
/// it and the limits to read it under.
struct FileTarget<'a> {
    registration: u64,
    worktree: &'a Path,
    comparison: &'a Comparison,
    /// The change row of the selection, when the caller already knows it.
    change: Option<FileChange>,
    /// Whether the change list has a conflict at all, so a conflict-free path
    /// needs no `git ls-files` lookup.
    has_conflicts: bool,
    selection: &'a Selection,
    limits: &'a ReadLimits,
    conflict: Option<ConflictSide>,
    compute_diff: bool,
}

/// Reads one file of a comparison into content, diff and stamp.
fn read_file(
    repo: &Repository,
    session: &mut ReadSession,
    target: FileTarget<'_>,
) -> Result<LoadedFile, String> {
    let (mut versions, key) = match target.selection {
        Selection::Change(_) => {
            let change = target
                .change
                .as_ref()
                .ok_or_else(|| "the change no longer exists".to_owned())?;
            (
                repo.change_versions(target.comparison, change)
                    .map_err(describe)?,
                row_key(
                    target.registration,
                    target.worktree,
                    target.comparison,
                    change,
                ),
            )
        }
        Selection::Path(path) => {
            let versions = repo
                .path_versions_with_conflicts(target.comparison, path, target.has_conflicts)
                .map_err(describe)?;
            let key = target
                .change
                .as_ref()
                .map(|change| {
                    row_key(
                        target.registration,
                        target.worktree,
                        target.comparison,
                        change,
                    )
                })
                .unwrap_or_else(|| {
                    ReadKey::new(
                        RegistrationId(target.registration),
                        target.worktree.to_path_buf(),
                        target.comparison.key(),
                        Some(path.clone()),
                        Some(path.clone()),
                    )
                });
            (versions, key)
        }
    };
    choose_conflict_version(&mut versions, target.conflict);
    load_versions(
        repo,
        session,
        versions,
        key,
        target.limits,
        target.compute_diff,
    )
}

/// Reads one file of a comparison without reloading the whole view.
///
/// The caller already holds the view that carries the comparison, so this reads
/// one file instead of listing every change and file of the view again
/// (`docs/architecture.md:45`).
#[allow(clippy::too_many_arguments)]
pub fn load_file_only(
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    change: Option<FileChange>,
    has_conflicts: bool,
    selection: Selection,
    limits: &ReadLimits,
    conflict: Option<ConflictSide>,
    compute_diff: bool,
) -> Result<LoadedFile, String> {
    with_repository(worktree, |repo, session| {
        read_file(
            repo,
            session,
            FileTarget {
                registration,
                worktree,
                comparison,
                change,
                has_conflicts,
                selection: &selection,
                limits,
                conflict,
                compute_diff,
            },
        )
    })
}

/// Points the old side of a conflicted pair at the version the user chose
/// (`docs/spec.md:47`).
fn choose_conflict_version(versions: &mut FileVersions, conflict: Option<ConflictSide>) {
    let (Some(choice), Some(conflicts)) = (conflict, versions.conflicts.as_ref()) else {
        return;
    };
    let chosen = match choice {
        ConflictSide::Base => conflicts.base.clone(),
        ConflictSide::Ours => conflicts.ours.clone(),
        ConflictSide::Theirs => conflicts.theirs.clone(),
        ConflictSide::Worktree => conflicts.worktree.clone(),
    };
    if let Some(chosen) = chosen {
        versions.pair.old = chosen;
    }
}

/// Reads the content, diff and read identity of one resolved pair of versions.
fn load_versions(
    repo: &Repository,
    session: &mut ReadSession,
    versions: FileVersions,
    key: ReadKey,
    limits: &ReadLimits,
    compute_diff: bool,
) -> Result<LoadedFile, String> {
    let view = session
        .file_view(&versions.pair, limits)
        .map_err(describe)?;
    finish_loaded_file(repo, versions, key, view, compute_diff)
}

/// Builds the diff outcome and read identity of an already-read pair of versions.
///
/// The display diff is built directly from `view` (`FileDiff::between_with`),
/// so storing a second full `LineDiff` here would duplicate every text line and
/// hunk in memory. `fast_diff_outcome` preserves the text / non-text /
/// unavailable classification in constant time (`docs/spec.md:63`).
fn finish_loaded_file(
    repo: &Repository,
    versions: FileVersions,
    key: ReadKey,
    view: FileView,
    _compute_diff: bool,
) -> Result<LoadedFile, String> {
    let diff = fast_diff_outcome(&view);
    let stamp = ReadStamp {
        old: repo.side_stamp(&view.old),
        new: repo.side_stamp(&view.new),
    };
    Ok(LoadedFile {
        versions,
        view,
        diff,
        stamp,
        key,
    })
}

/// The diff of a read that was not asked to align any lines.
fn fast_diff_outcome(view: &FileView) -> DiffOutcome {
    if let Some(outcome) = side_outcome(&view.old, DiffSide::Old) {
        return outcome;
    }
    if let Some(outcome) = side_outcome(&view.new, DiffSide::New) {
        return outcome;
    }
    empty_diff(view)
}

/// The outcome for a side that cannot be shown as lines, without diffing.
fn side_outcome(side: &SideContent, which: DiffSide) -> Option<DiffOutcome> {
    match &side.state {
        ContentState::Unreadable { failure } => Some(DiffOutcome::Unavailable {
            side: which,
            failure: failure.clone(),
        }),
        ContentState::Binary { .. } => Some(DiffOutcome::NotText {
            reason: NonTextReason::Binary { side: which },
        }),
        ContentState::TooLarge { size, .. } => Some(DiffOutcome::NotText {
            reason: NonTextReason::TooLarge {
                side: which,
                size: *size,
            },
        }),
        _ => None,
    }
}

/// An empty diff that keeps the paths of both versions.
///
/// A [`gitto_core::LineDiff`] can only be built inside the core crate, so the
/// empty diff is the diff of two absent sides carrying the real versions'
/// paths: no lines, no hunks and no counts to align. A pane showing a read that
/// skipped the diff has to render the content, or ask for a read that computes
/// it.
fn empty_diff(view: &FileView) -> DiffOutcome {
    let absent = |side: &SideContent| SideContent {
        version: side.version.clone(),
        mode: side.mode,
        state: ContentState::Absent,
    };
    line_diff(
        &absent(&view.old),
        &absent(&view.new),
        DiffOptions::default(),
    )
}

/// Marks produced by showing a whole working file: the unstaged comparison, and
/// the staged one when the index matches the file on disk (`docs/spec.md:68`).
pub fn full_text_reads(
    registration: u64,
    worktree: &Path,
    path: &RepoPath,
    limits: &ReadLimits,
) -> Result<Vec<(ReadKey, ReadStamp)>, String> {
    with_repository_only(worktree, |repo| {
        // Use a short-lived session so the auxiliary lane never keeps a
        // resident `cat-file --batch` child process alive after the read.
        let mut session = repo.read_session();
        let mut marks = Vec::new();
        let unstaged = repo.open_unstaged().map_err(describe)?;
        let versions = repo.path_versions(&unstaged, path).map_err(describe)?;
        let view = session
            .file_view(&versions.pair, limits)
            .map_err(describe)?;
        let stamp = ReadStamp {
            old: repo.side_stamp(&view.old),
            new: repo.side_stamp(&view.new),
        };
        let index_matches_file = worktree_matches_index(&stamp);
        marks.push((
            ReadKey::new(
                RegistrationId(registration),
                worktree.to_path_buf(),
                unstaged.key(),
                versions.old_path.clone(),
                versions.new_path.clone(),
            ),
            stamp,
        ));
        if index_matches_file {
            let staged = repo.open_staged().map_err(describe)?;
            let versions = repo.path_versions(&staged, path).map_err(describe)?;
            let view = session
                .file_view(&versions.pair, limits)
                .map_err(describe)?;
            marks.push((
                ReadKey::new(
                    RegistrationId(registration),
                    worktree.to_path_buf(),
                    staged.key(),
                    versions.old_path.clone(),
                    versions.new_path.clone(),
                ),
                ReadStamp {
                    old: repo.side_stamp(&view.old),
                    new: repo.side_stamp(&view.new),
                },
            ));
        }
        Ok(marks)
    })
}

/// Text of one side, for display.
pub fn side_text(side: &SideContent) -> Option<&str> {
    match &side.state {
        ContentState::Text { bytes } => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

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

    fn repo_with_changes() -> tempfile::TempDir {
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

    fn load(
        dir: &Path,
        request: ViewRequest,
        selection: Option<Selection>,
        stored: Vec<StoredRead>,
    ) -> LoadedView {
        load_view(
            1,
            dir.to_path_buf(),
            request,
            selection,
            ReadContext {
                stored,
                ..ReadContext::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn a_view_reads_changes_tree_and_the_selected_file() {
        let dir = repo_with_changes();
        let view = load(
            dir.path(),
            ViewRequest::WorkingTree,
            Some(Selection::Path(RepoPath::parse(b"a.txt").unwrap())),
            Vec::new(),
        );
        assert_eq!(view.changes.changes.len(), 2);
        let file = view.file.expect("the selected file");
        assert!(matches!(file.diff, DiffOutcome::Text(_)));
        assert_eq!(side_text(&file.view.new), Some("one\ntwo\nthree\n"));
        assert!(view.tree.file_count >= 2);
        assert!(!view.read_rows.iter().any(|read| *read));
    }

    #[test]
    fn a_selected_change_resolves_to_its_own_comparison() {
        let dir = repo_with_changes();
        let whole = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        let id = change_id(&whole.comparison, &whole.changes.changes[0]);
        let view = load(
            dir.path(),
            ViewRequest::WorkingTree,
            Some(Selection::Change(id)),
            Vec::new(),
        );
        assert!(view.file.is_some());
    }

    #[test]
    fn a_view_without_a_selection_reads_every_changed_file() {
        let dir = repo_with_changes();
        let view = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        assert!(view.file.is_none());
        assert_eq!(view.files.len(), view.changes.changes.len());
        assert_eq!(view.files[0].0, 0, "change indices keep the list order");
        assert!(view.files.iter().any(|(_, file)| {
            file.versions
                .new_path
                .as_ref()
                .is_some_and(|path| path.display() == "b.txt")
        }));
    }

    #[test]
    fn reading_a_whole_file_marks_the_working_change() {
        let dir = repo_with_changes();
        let marks = full_text_reads(
            1,
            dir.path(),
            &RepoPath::parse(b"a.txt").unwrap(),
            &ReadLimits::default(),
        )
        .unwrap();
        use gitto_core::ComparisonKey;
        assert!(
            marks
                .iter()
                .any(|(key, _)| matches!(key.comparison, ComparisonKey::Unstaged)),
            "the working-file change is read"
        );
    }

    #[test]
    fn stored_reads_are_confirmed_only_while_the_content_is_unchanged() {
        let dir = repo_with_changes();
        let repo = Repository::discover(dir.path()).unwrap();
        let mut session = repo.read_session();
        let comparison = repo.open_working_tree().unwrap();
        let changes = repo.changes(&comparison, &ReadOptions::default()).unwrap();
        let change = &changes.changes[0];
        let key = row_key(1, dir.path(), &comparison, change);
        let versions = repo.change_versions(&comparison, change).unwrap();
        let stamp = repo
            .read_stamp(&versions.pair, &ReadLimits::default())
            .unwrap();
        let record = crate::persist::stored_read(&key, &stamp);
        let snapshot = ReadSnapshot {
            repo: &repo,
            registration: 1,
            worktree: dir.path(),
            comparison: &comparison,
            changes: &changes,
        };
        let confirmed = confirmed_records(
            &snapshot,
            &mut session,
            std::slice::from_ref(&record),
            &ReadLimits::default(),
            &ReadOptions::default(),
            &HashMap::new(),
        );
        assert_eq!(confirmed.len(), 1);
        std::fs::write(dir.path().join("a.txt"), "changed again\n").unwrap();
        let confirmed = confirmed_records(
            &snapshot,
            &mut session,
            &[record],
            &ReadLimits::default(),
            &ReadOptions::default(),
            &HashMap::new(),
        );
        assert!(confirmed.is_empty(), "new content is unread again");
    }

    /// A file staged, then edited again, so Working Tree has a Staged row and an
    /// Unstaged row for the same path (`docs/spec.md:63`).
    fn partially_staged_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "base\n").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "-qm", "first"]);
        std::fs::write(root.join("a.txt"), "staged\n").unwrap();
        git(root, &["add", "a.txt"]);
        std::fs::write(root.join("a.txt"), "disk\n").unwrap();
        dir
    }

    #[test]
    fn staged_and_unstaged_rows_keep_separate_read_keys() {
        let dir = partially_staged_repo();
        let whole = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        assert_eq!(whole.changes.changes.len(), 2);
        let staged = &whole.changes.changes[0];
        let unstaged = &whole.changes.changes[1];
        assert_eq!(staged.row, ChangeRow::Staged);
        assert_eq!(unstaged.row, ChangeRow::Unstaged);
        let staged_key = row_key(1, dir.path(), &whole.comparison, staged);
        let unstaged_key = row_key(1, dir.path(), &whole.comparison, unstaged);
        assert_eq!(staged_key.comparison, ComparisonKey::Staged);
        assert_eq!(unstaged_key.comparison, ComparisonKey::Unstaged);

        // Reading only the staged row leaves the unstaged row unread.
        let id = change_id(&whole.comparison, staged);
        let read = load(
            dir.path(),
            ViewRequest::WorkingTree,
            Some(Selection::Change(id)),
            Vec::new(),
        );
        let file = read.file.expect("the staged file");
        let stored = vec![crate::persist::stored_read(&file.key, &file.stamp)];
        let view = load(dir.path(), ViewRequest::WorkingTree, None, stored);
        assert_eq!(view.read_rows, vec![true, false]);

        // Reading the whole working file marks the unstaged row; the index still
        // differs from the disk, so the staged row stays unread (`docs/spec.md:68`).
        let marks = full_text_reads(
            1,
            dir.path(),
            &RepoPath::parse(b"a.txt").unwrap(),
            &ReadLimits::default(),
        )
        .unwrap();
        let stored: Vec<StoredRead> = marks
            .iter()
            .map(|(key, stamp)| crate::persist::stored_read(key, stamp))
            .collect();
        let view = load(dir.path(), ViewRequest::WorkingTree, None, stored);
        assert_eq!(view.read_rows, vec![false, true]);
    }

    #[test]
    fn a_vanished_change_is_reported_not_shown_as_no_selection() {
        let dir = repo_with_changes();
        let id = crate::session::ChangeId {
            comparison: ComparisonKey::Unstaged,
            old_path: None,
            new_path: Some(RepoPath::parse(b"gone.txt").unwrap()),
        };
        let view = load(
            dir.path(),
            ViewRequest::WorkingTree,
            Some(Selection::Change(id)),
            Vec::new(),
        );
        assert!(view.file.is_none());
        assert_eq!(
            view.file_error.as_deref(),
            Some("the change no longer exists")
        );
    }

    fn ticket(tab: u64, generation: u64) -> Ticket {
        Ticket {
            tab,
            generation: Generation(generation),
        }
    }

    fn history_job(tab: u64, generation: u64, offset: usize) -> Job {
        Job::History {
            ticket: ticket(tab, generation),
            worktree: PathBuf::from("/nonexistent"),
            from: Endpoint::Head,
            path: None,
            offset,
            limit: 1,
            limits: ReadLimits::default(),
            cancel: gitto_core::CancelToken::new(),
        }
    }

    fn search_job(tab: u64, generation: u64) -> Job {
        Job::Search {
            ticket: ticket(tab, generation),
            worktree: PathBuf::from("/nonexistent"),
            request: SearchRequest {
                scope: gitto_core::SearchScope::Worktree,
                pattern: gitto_core::SearchPattern::Literal("needle".to_owned()),
                case_sensitive: true,
                limit: 1,
            },
            limits: ReadLimits::default(),
            cancel: gitto_core::CancelToken::new(),
        }
    }

    fn file_job(tab: u64, generation: u64) -> Job {
        Job::File {
            ticket: ticket(tab, generation),
            registration: 1,
            worktree: PathBuf::from("/nonexistent"),
            comparison: Comparison {
                kind: gitto_core::ComparisonKind::WorkingTree,
                old: gitto_core::ResolvedEnd::Index,
                new: gitto_core::ResolvedEnd::Worktree,
                merge_base: None,
            },
            change: None,
            has_conflicts: false,
            selection: Selection::Path(RepoPath::parse(b"a.txt").unwrap()),
            limits: ReadLimits::default(),
            conflict: None,
            compute_diff: false,
            cancel: gitto_core::CancelToken::new(),
        }
    }

    /// Records `kind` as the job the lane is running, and returns its token.
    fn start_running(
        shared: &SharedQueue,
        lane: Lane,
        tab: u64,
        kind: Kind,
        generation: u64,
    ) -> gitto_core::CancelToken {
        let cancel = gitto_core::CancelToken::new();
        shared.state.lock().unwrap().running.insert(
            (lane, tab),
            Running {
                kind,
                generation: Generation(generation),
                cancel: cancel.clone(),
            },
        );
        cancel
    }

    #[test]
    fn the_active_tabs_request_runs_first_and_sleeping_ones_are_dropped() {
        let shared = SharedQueue::default();
        let sleeping_file = file_job(1, 0);
        let sleeping_file_cancel = sleeping_file.cancel_token().clone();
        let sleeping_search = search_job(1, 0);
        let sleeping_search_cancel = sleeping_search.cancel_token().clone();
        {
            let mut state = shared.state.lock().unwrap();
            state.active = Some(2);
            state.jobs.push_back(sleeping_file);
            state.jobs.push_back(sleeping_search);
            state.jobs.push_back(file_job(2, 0));
            state.jobs.push_back(search_job(2, 0));
        }
        let file = take_next(&shared, Lane::Primary).expect("the active tab's file");
        assert_eq!(file.tab(), 2);
        let search = take_next(&shared, Lane::Aux).expect("the active tab's search");
        assert_eq!(search.tab(), 2);
        assert!(
            sleeping_file_cancel.is_cancelled(),
            "the sleeping tab's file read was discarded"
        );
        assert!(
            sleeping_search_cancel.is_cancelled(),
            "the sleeping tab's search was discarded"
        );
        let state = shared.state.lock().unwrap();
        assert!(state.jobs.is_empty());
    }

    #[test]
    fn a_burst_of_file_selections_keeps_only_the_last() {
        let shared = SharedQueue::default();
        let first = file_job(1, 3);
        let first_cancel = first.cancel_token().clone();
        {
            let mut state = shared.state.lock().unwrap();
            state.accept(first);
            state.accept(file_job(1, 3));
            state.accept(file_job(1, 4));
        }
        let state = shared.state.lock().unwrap();
        assert_eq!(state.jobs.len(), 1, "only the newest selection waits");
        assert_eq!(state.jobs[0].generation(), Generation(4));
        assert!(first_cancel.is_cancelled());
    }

    #[test]
    fn a_repeated_file_selection_cancels_the_running_one() {
        let shared = SharedQueue::default();
        let running = start_running(&shared, Lane::Primary, 1, Kind::File, 3);
        shared.state.lock().unwrap().accept(file_job(1, 3));
        assert!(running.is_cancelled(), "the older file read is wasted work");
    }

    #[test]
    fn a_file_selection_leaves_the_running_view_alone() {
        let shared = SharedQueue::default();
        let running = start_running(&shared, Lane::Primary, 1, Kind::View, 3);
        shared.state.lock().unwrap().accept(file_job(1, 3));
        assert!(
            !running.is_cancelled(),
            "the tab still waits for the view it asked for"
        );
    }

    #[test]
    fn a_new_search_replaces_the_waiting_one() {
        let shared = SharedQueue::default();
        let first = search_job(1, 3);
        let first_cancel = first.cancel_token().clone();
        shared.state.lock().unwrap().accept(first);
        shared.state.lock().unwrap().accept(search_job(1, 3));
        let state = shared.state.lock().unwrap();
        assert_eq!(state.jobs.len(), 1);
        assert!(first_cancel.is_cancelled());
    }

    #[test]
    fn a_first_history_page_replaces_the_waiting_pages() {
        let shared = SharedQueue::default();
        let page = history_job(1, 3, 100);
        let page_cancel = page.cancel_token().clone();
        shared.state.lock().unwrap().accept(page);
        shared.state.lock().unwrap().accept(history_job(1, 3, 0));
        let state = shared.state.lock().unwrap();
        assert_eq!(state.jobs.len(), 1);
        assert!(state.jobs[0].starts_history());
        assert!(page_cancel.is_cancelled());
    }

    #[test]
    fn a_later_history_page_leaves_the_waiting_pages_alone() {
        let shared = SharedQueue::default();
        shared.state.lock().unwrap().accept(history_job(1, 3, 0));
        shared.state.lock().unwrap().accept(history_job(1, 3, 100));
        assert_eq!(shared.state.lock().unwrap().jobs.len(), 2);
    }

    #[test]
    fn a_cancelled_read_is_not_reported_as_a_view() {
        let dir = repo_with_changes();
        let cancel = gitto_core::CancelToken::new();
        cancel.cancel();
        let result = load_view(
            1,
            dir.path().to_path_buf(),
            ViewRequest::WorkingTree,
            None,
            ReadContext {
                cancel,
                ..ReadContext::default()
            },
        );
        assert!(result.is_err(), "a cancelled read has no view");
    }

    #[test]
    fn a_file_only_read_matches_the_view_it_was_taken_from() {
        let dir = repo_with_changes();
        let whole = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        let path = RepoPath::parse(b"a.txt").unwrap();
        let change = whole
            .changes
            .changes
            .iter()
            .find(|change| change.new_path.as_ref() == Some(&path))
            .cloned();
        let file = load_file_only(
            1,
            dir.path(),
            &whole.comparison,
            change,
            whole.changes.has_conflicts,
            Selection::Path(path.clone()),
            &ReadLimits::default(),
            None,
            true,
        )
        .unwrap();
        let from_view = load(
            dir.path(),
            ViewRequest::WorkingTree,
            Some(Selection::Path(path)),
            Vec::new(),
        )
        .file
        .expect("the selected file");
        assert_eq!(file.key, from_view.key, "both reads name the same row");
        assert_eq!(file.stamp, from_view.stamp, "the stamps agree");
        assert_eq!(file.versions, from_view.versions);
        assert_eq!(side_text(&file.view.old), side_text(&from_view.view.old));
        assert_eq!(side_text(&file.view.new), side_text(&from_view.view.new));
    }

    #[test]
    fn a_file_only_read_of_a_change_matches_the_view() {
        let dir = repo_with_changes();
        let whole = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        let change = whole.changes.changes[0].clone();
        let id = change_id(&whole.comparison, &change);
        let file = load_file_only(
            1,
            dir.path(),
            &whole.comparison,
            Some(change),
            whole.changes.has_conflicts,
            Selection::Change(id.clone()),
            &ReadLimits::default(),
            None,
            true,
        )
        .unwrap();
        let from_view = load(
            dir.path(),
            ViewRequest::WorkingTree,
            Some(Selection::Change(id)),
            Vec::new(),
        )
        .file
        .expect("the selected change");
        assert_eq!(file.key, from_view.key);
        assert_eq!(file.stamp, from_view.stamp);
        assert_eq!(side_text(&file.view.new), side_text(&from_view.view.new));
    }

    #[test]
    fn a_file_only_read_of_a_vanished_change_is_reported() {
        let dir = repo_with_changes();
        let whole = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        let error = load_file_only(
            1,
            dir.path(),
            &whole.comparison,
            None,
            false,
            Selection::Change(ChangeId {
                comparison: ComparisonKey::Unstaged,
                old_path: None,
                new_path: Some(RepoPath::parse(b"gone.txt").unwrap()),
            }),
            &ReadLimits::default(),
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(error, "the change no longer exists");
    }

    /// A path whose working version is binary, so its diff cannot be text.
    fn repo_with_binary_change() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("data.bin"), b"before\n").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", "data.bin"]);
        git(root, &["commit", "-qm", "first"]);
        std::fs::write(root.join("data.bin"), b"after\0bytes\n").unwrap();
        dir
    }

    #[test]
    fn a_file_only_read_without_a_diff_still_tells_text_from_binary() {
        let dir = repo_with_changes();
        let whole = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        let path = RepoPath::parse(b"a.txt").unwrap();
        let text = load_file_only(
            1,
            dir.path(),
            &whole.comparison,
            None,
            false,
            Selection::Path(path.clone()),
            &ReadLimits::default(),
            None,
            false,
        )
        .unwrap();
        match &text.diff {
            DiffOutcome::Text(diff) => {
                assert!(diff.hunks.is_empty(), "no lines were aligned");
                assert_eq!(diff.additions, 0);
            }
            other => panic!("a text file reads as text: {other:?}"),
        }
        let from_view = load(
            dir.path(),
            ViewRequest::WorkingTree,
            Some(Selection::Path(path)),
            Vec::new(),
        )
        .file
        .expect("the selected file");
        assert_eq!(
            text.stamp, from_view.stamp,
            "skipping the diff keeps the stamp"
        );

        let dir = repo_with_binary_change();
        let whole = load(dir.path(), ViewRequest::WorkingTree, None, Vec::new());
        let binary = load_file_only(
            1,
            dir.path(),
            &whole.comparison,
            None,
            false,
            Selection::Path(RepoPath::parse(b"data.bin").unwrap()),
            &ReadLimits::default(),
            None,
            false,
        )
        .unwrap();
        assert_eq!(
            binary.diff,
            DiffOutcome::NotText {
                reason: NonTextReason::Binary {
                    side: DiffSide::New
                }
            }
        );
        assert!(matches!(binary.view.new.state, ContentState::Binary { .. }));
    }
}
