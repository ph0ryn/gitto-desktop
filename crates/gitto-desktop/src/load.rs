//! Background reads: comparisons, changes, trees, file contents, history and
//! search.
//!
//! Git runs off the UI thread (`docs/architecture.md:45`). Every request carries
//! the tab and the generation it was made for; the app drops answers that no
//! longer match (`docs/architecture.md:51`).

use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};

use gitto_core::browse::read_state::RegistrationId;
use gitto_core::{
    ChangeList, ChangeRow, ChangeStatus, Comparison, ComparisonKey, ContentState, DiffOptions,
    DiffOutcome, Endpoint, FileChange, FileTree, FileVersions, FileView, HistoryPage,
    HistoryRequest, ReadKey, ReadLimits, ReadOptions, ReadStamp, RepoPath, Repository,
    SearchRequest, SearchResults, SideContent, TreeOptions, ViewRequest, line_diff,
};

use crate::persist::StoredRead;
use crate::session::{ChangeId, ConflictSide, Ticket, worktree_matches_index};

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
    pub changes: ChangeList,
    pub tree: FileTree,
    pub file: Option<LoadedFile>,
    /// Why the selected file could not be read. Distinguished from no selection
    /// and from an empty file (`docs/spec.md:59`).
    pub file_error: Option<String>,
    /// Every change's file in change-list order, read when no file is selected so
    /// the Content pane can scroll one diff of the whole comparison
    /// (`docs/spec.md:57`). Empty when a single file is selected.
    pub files: LoadedFiles,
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
    View {
        ticket: Ticket,
        result: Result<Box<LoadedView>, String>,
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

enum Job {
    View {
        ticket: Ticket,
        registration: u64,
        worktree: PathBuf,
        request: ViewRequest,
        selection: Option<Selection>,
        stored: Vec<StoredRead>,
        limits: ReadLimits,
        conflict: Option<ConflictSide>,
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
            Job::View { ticket, .. }
            | Job::FullText { ticket, .. }
            | Job::History { ticket, .. }
            | Job::Search { ticket, .. } => ticket.tab,
        }
    }

    fn cancel_token(&self) -> &gitto_core::CancelToken {
        match self {
            Job::View { cancel, .. }
            | Job::FullText { cancel, .. }
            | Job::History { cancel, .. }
            | Job::Search { cancel, .. } => cancel,
        }
    }

    fn generation(&self) -> crate::session::Generation {
        match self {
            Job::View { ticket, .. }
            | Job::FullText { ticket, .. }
            | Job::History { ticket, .. }
            | Job::Search { ticket, .. } => ticket.generation,
        }
    }
}

/// The requests waiting for the one read worker.
#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// The tab whose requests run first; every other tab's waiting job is
    /// discarded (`docs/architecture.md:51`).
    active: Option<u64>,
    /// Cancellation handles of the jobs now running, by tab.
    running: std::collections::HashMap<u64, gitto_core::CancelToken>,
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
        let worker_queue = Arc::clone(&queue);
        let worker_waker = Arc::clone(&waker);
        std::thread::Builder::new()
            .name("gitto-reads".to_owned())
            .spawn(move || {
                let worker_queue = worker_queue;
                loop {
                    let Some(job) = take_next(&worker_queue) else {
                        continue;
                    };
                    if job.cancel_token().is_cancelled() {
                        continue;
                    }
                    let tab = job.tab();
                    if let Ok(mut state) = worker_queue.state.lock() {
                        state.running.insert(tab, job.cancel_token().clone());
                    }
                    let outcome = run(job);
                    if let Ok(mut state) = worker_queue.state.lock() {
                        state.running.remove(&tab);
                    }
                    if let Some(outcome) = outcome {
                        let _ = out_tx.send(outcome);
                        if let Some(waker) = worker_waker.lock().ok().and_then(|slot| slot.clone())
                        {
                            waker();
                        }
                    }
                }
            })
            .expect("spawn the read worker");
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
            // selection or the point changes.
            for cancel in state.running.values() {
                cancel.cancel();
            }
        }
        self.queue.wake.notify_all();
    }

    fn enqueue(&self, job: Job) {
        if let Ok(mut state) = self.queue.state.lock() {
            if state.active.is_some() && state.active != Some(job.tab()) {
                job.cancel_token().cancel();
            } else {
                // Requests of an older generation never need to run.
                state.jobs.retain(|queued| {
                    let stale = queued.tab() == job.tab() && queued.generation() < job.generation();
                    if stale {
                        queued.cancel_token().cancel();
                    }
                    !stale
                });
                state.jobs.push_back(job);
            }
        }
        self.queue.wake.notify_all();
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

/// Removes and returns the next job the active tab asked for, dropping every
/// waiting job of another tab (`docs/architecture.md:51`).
fn take_next(shared: &SharedQueue) -> Option<Job> {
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
        if let Some(pos) = state
            .jobs
            .iter()
            .position(|job| state.active.is_none() || state.active == Some(job.tab()))
        {
            return state.jobs.remove(pos);
        }
        state = shared.wake.wait(state).ok()?;
    }
}

/// Read settings, the saved records and the chosen conflict version of one tab.
#[derive(Clone, Default)]
pub struct ReadContext {
    pub limits: ReadLimits,
    pub stored: Vec<StoredRead>,
    pub conflict: Option<ConflictSide>,
    pub cancel: gitto_core::CancelToken,
}

fn run(job: Job) -> Option<Outcome> {
    if job.cancel_token().is_cancelled() {
        return None;
    }
    let outcome = match job {
        Job::View {
            ticket,
            registration,
            worktree,
            request,
            selection,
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
            let result = (|| {
                let repo = Repository::discover(&worktree).map_err(describe)?;
                repo.history(
                    &request,
                    &ReadOptions::new(limits).with_cancel(cancel.clone()),
                )
                .map_err(describe)
            })();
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
            let result = (|| {
                let repo = Repository::discover(&worktree).map_err(describe)?;
                repo.search(
                    &request,
                    &ReadOptions::new(limits).with_cancel(cancel.clone()),
                )
                .map_err(describe)
            })();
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

/// Reads a whole view: comparison, changes, tree, and the selected file.
pub fn load_view(
    registration: u64,
    worktree: PathBuf,
    request: ViewRequest,
    selection: Option<Selection>,
    context: ReadContext,
) -> Result<LoadedView, String> {
    let repo = Repository::discover(&worktree).map_err(describe)?;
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
    let tree = FileTree::from_entries(entries.map_err(describe)?, &changes, TreeOptions::default());
    if options.is_cancelled() {
        return Err("the read was cancelled".to_owned());
    }

    let snapshot = ReadSnapshot {
        repo: &repo,
        registration,
        worktree: &worktree,
        comparison: &comparison,
        changes: &changes,
    };
    let (file, file_error, files, file_failures) = match selection {
        Some(selection) => {
            match load_file(&snapshot, &selection, &context.limits, context.conflict) {
                Ok(file) => (Some(file), None, Vec::new(), Vec::new()),
                Err(error) => (None, Some(error), Vec::new(), Vec::new()),
            }
        }
        None => {
            let (files, failures) = load_all_files(&snapshot, &options);
            (None, None, files, failures)
        }
    };

    // Files just read for display already carry their stamps, so confirming
    // the stored records costs no second read of those sides.
    let mut loaded_stamps: std::collections::HashMap<ReadKey, ReadStamp> =
        std::collections::HashMap::new();
    if let Some(file) = &file {
        loaded_stamps.insert(file.key.clone(), file.stamp.clone());
    }
    for (_, loaded) in &files {
        loaded_stamps.insert(loaded.key.clone(), loaded.stamp.clone());
    }
    let records = confirmed_records(
        &snapshot,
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
        changes,
        tree,
        file,
        file_error,
        files,
        file_failures,
        read_rows,
        records,
    })
}

/// Reads every changed file of a comparison for the whole-diff view.
///
/// A file that cannot be read is left out of the diff but its reason is kept, so
/// the pane can tell a failure from an empty file (`docs/spec.md:59`).
fn load_all_files(
    snapshot: &ReadSnapshot<'_>,
    options: &ReadOptions,
) -> (LoadedFiles, FileFailures) {
    let mut failures = Vec::new();
    // Resolve every pair first so the contents can be read in one batch
    // instead of one Git process group per file.
    let mut resolved: Vec<(usize, FileVersions, ReadKey)> = Vec::new();
    for (index, change) in snapshot.changes.changes.iter().enumerate() {
        if options.is_cancelled() {
            break;
        }
        match snapshot.repo.change_versions(snapshot.comparison, change) {
            Ok(versions) => {
                let key = snapshot.row_key(change);
                resolved.push((index, versions, key));
            }
            Err(error) => failures.push((index, describe(error))),
        }
    }
    let mut files = Vec::new();
    if !options.is_cancelled() && !resolved.is_empty() {
        let pairs: Vec<gitto_core::VersionPair> = resolved
            .iter()
            .map(|(_, versions, _)| versions.pair.clone())
            .collect();
        let views = snapshot.repo.file_views(&pairs, &options.limits);
        for ((index, versions, key), view) in resolved.into_iter().zip(views) {
            match view {
                Ok(view) => match finish_loaded_file(snapshot.repo, versions, key, view) {
                    Ok(file) => files.push((index, file)),
                    Err(error) => failures.push((index, error)),
                },
                Err(error) => failures.push((index, describe(error))),
            }
        }
    }
    (files, failures)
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
    stored: &[StoredRead],
    limits: &ReadLimits,
    options: &ReadOptions,
    loaded_stamps: &std::collections::HashMap<ReadKey, ReadStamp>,
) -> Vec<(ReadKey, ReadStamp)> {
    let mut stored_by_key: std::collections::HashMap<ReadKey, &StoredRead> =
        std::collections::HashMap::new();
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
        let stamps = snapshot.repo.read_stamps(&pairs, limits);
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

/// Reads one file of a comparison into content, diff and stamp.
fn load_file(
    snapshot: &ReadSnapshot<'_>,
    selection: &Selection,
    limits: &ReadLimits,
    conflict: Option<ConflictSide>,
) -> Result<LoadedFile, String> {
    let (mut versions, key) = match selection {
        Selection::Change(id) => {
            let index = change_index(snapshot.comparison, snapshot.changes, id)
                .ok_or_else(|| "the change no longer exists".to_owned())?;
            let change = &snapshot.changes.changes[index];
            (
                snapshot
                    .repo
                    .change_versions(snapshot.comparison, change)
                    .map_err(describe)?,
                snapshot.row_key(change),
            )
        }
        Selection::Path(path) => {
            let key = snapshot
                .changes
                .changes
                .iter()
                .find(|change| {
                    change.new_path.as_ref() == Some(path) || change.old_path.as_ref() == Some(path)
                })
                .map(|change| snapshot.row_key(change))
                .unwrap_or_else(|| {
                    ReadKey::new(
                        RegistrationId(snapshot.registration),
                        snapshot.worktree.to_path_buf(),
                        snapshot.comparison.key(),
                        Some(path.clone()),
                        Some(path.clone()),
                    )
                });
            (
                snapshot
                    .repo
                    .path_versions(snapshot.comparison, path)
                    .map_err(describe)?,
                key,
            )
        }
    };
    choose_conflict_version(&mut versions, conflict);
    load_versions(snapshot.repo, versions, key, limits)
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
    versions: FileVersions,
    key: ReadKey,
    limits: &ReadLimits,
) -> Result<LoadedFile, String> {
    let view = repo.file_view(&versions.pair, limits).map_err(describe)?;
    finish_loaded_file(repo, versions, key, view)
}

/// Builds the diff and read identity of an already-read pair of versions.
fn finish_loaded_file(
    repo: &Repository,
    versions: FileVersions,
    key: ReadKey,
    view: FileView,
) -> Result<LoadedFile, String> {
    let diff = line_diff(&view.old, &view.new, DiffOptions::default());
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

/// Marks produced by showing a whole working file: the unstaged comparison, and
/// the staged one when the index matches the file on disk (`docs/spec.md:68`).
pub fn full_text_reads(
    registration: u64,
    worktree: &Path,
    path: &RepoPath,
    limits: &ReadLimits,
) -> Result<Vec<(ReadKey, ReadStamp)>, String> {
    let repo = Repository::discover(worktree).map_err(describe)?;
    let mut marks = Vec::new();
    let unstaged = repo.open_unstaged().map_err(describe)?;
    let versions = repo.path_versions(&unstaged, path).map_err(describe)?;
    let view = repo.file_view(&versions.pair, limits).map_err(describe)?;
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
        let view = repo.file_view(&versions.pair, limits).map_err(describe)?;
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
            std::slice::from_ref(&record),
            &ReadLimits::default(),
            &ReadOptions::default(),
            &std::collections::HashMap::new(),
        );
        assert_eq!(confirmed.len(), 1);
        std::fs::write(dir.path().join("a.txt"), "changed again\n").unwrap();
        let confirmed = confirmed_records(
            &snapshot,
            &[record],
            &ReadLimits::default(),
            &ReadOptions::default(),
            &std::collections::HashMap::new(),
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

    fn test_job(tab: u64) -> Job {
        Job::History {
            ticket: Ticket {
                tab,
                generation: crate::session::Generation::default(),
            },
            worktree: PathBuf::from("/nonexistent"),
            from: Endpoint::Head,
            path: None,
            offset: 0,
            limit: 1,
            limits: ReadLimits::default(),
            cancel: gitto_core::CancelToken::new(),
        }
    }

    #[test]
    fn the_active_tabs_request_runs_first_and_sleeping_ones_are_dropped() {
        let shared = SharedQueue::default();
        {
            let mut state = shared.state.lock().unwrap();
            state.active = Some(2);
            state.jobs.push_back(test_job(1));
            state.jobs.push_back(test_job(2));
        }
        let next = take_next(&shared).expect("the active tab's request");
        assert_eq!(next.tab(), 2);
        let state = shared.state.lock().unwrap();
        assert!(
            state.jobs.is_empty(),
            "the sleeping tab's waiting request was discarded"
        );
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
}
