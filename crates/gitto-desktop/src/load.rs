//! Background reads: comparisons, changes, trees, file contents, history and
//! search.
//!
//! Git runs off the UI thread (`docs/architecture.md:45`). Every request carries
//! the tab and the generation it was made for; the app drops answers that no
//! longer match (`docs/architecture.md:51`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use gitto_core::browse::read_state::RegistrationId;
use gitto_core::{
    ChangeList, Comparison, ContentState, DiffOptions, DiffOutcome, Endpoint, FileChange, FileTree,
    FileVersions, FileView, HistoryPage, HistoryRequest, ReadKey, ReadLimits, ReadOptions,
    ReadStamp, RepoPath, Repository, SearchRequest, SearchResults, SideContent, TreeOptions,
    ViewRequest, line_diff,
};

use crate::persist::StoredRead;
use crate::session::{Ticket, worktree_matches_index};

/// What the user selected in the tree or the change list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// Index into the change list.
    Change(usize),
    /// A path from the file tree, search results, or a breadcrumb.
    Path(RepoPath),
}

/// One view of a tab.
#[derive(Clone, Debug)]
pub struct LoadedView {
    pub comparison: Comparison,
    pub changes: ChangeList,
    pub tree: FileTree,
    pub file: Option<LoadedFile>,
    /// Every change's file in change-list order, read when no file is selected so
    /// the Content pane can scroll one diff of the whole comparison
    /// (`docs/spec.md:57`). Empty when a single file is selected.
    pub files: Vec<(usize, LoadedFile)>,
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
        result: Result<HistoryPage, String>,
    },
    Search {
        ticket: Ticket,
        result: Result<SearchResults, String>,
    },
    /// Read marks produced by opening a whole working file.
    FullTextReads {
        ticket: Ticket,
        records: Vec<(ReadKey, ReadStamp)>,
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
    },
    FullText {
        ticket: Ticket,
        registration: u64,
        worktree: PathBuf,
        path: RepoPath,
        limits: ReadLimits,
    },
    History {
        ticket: Ticket,
        worktree: PathBuf,
        from: Endpoint,
        path: Option<RepoPath>,
        offset: usize,
        limit: usize,
        limits: ReadLimits,
    },
    Search {
        ticket: Ticket,
        worktree: PathBuf,
        request: SearchRequest,
        limits: ReadLimits,
    },
}

/// A worker thread reading repositories for the window.
pub struct Backend {
    tx: Sender<Job>,
    rx: Receiver<Outcome>,
    waker: Arc<Mutex<Option<rune::Waker>>>,
}

impl Backend {
    pub fn new() -> Backend {
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (out_tx, out_rx) = mpsc::channel::<Outcome>();
        let waker: Arc<Mutex<Option<rune::Waker>>> = Arc::new(Mutex::new(None));
        let worker_waker = Arc::clone(&waker);
        std::thread::Builder::new()
            .name("gitto-reads".to_owned())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let outcome = run(job);
                    let _ = out_tx.send(outcome);
                    if let Some(waker) = worker_waker.lock().ok().and_then(|slot| slot.clone()) {
                        waker();
                    }
                }
            })
            .expect("spawn the read worker");
        Backend {
            tx: job_tx,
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

    pub fn request_view(
        &self,
        ticket: Ticket,
        registration: u64,
        worktree: &Path,
        request: ViewRequest,
        selection: Option<Selection>,
        context: ReadContext,
    ) {
        let _ = self.tx.send(Job::View {
            ticket,
            registration,
            worktree: worktree.to_path_buf(),
            request,
            selection,
            stored: context.stored,
            limits: context.limits,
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
        let _ = self.tx.send(Job::FullText {
            ticket,
            registration,
            worktree: worktree.to_path_buf(),
            path,
            limits,
        });
    }

    pub fn request_history(
        &self,
        ticket: Ticket,
        worktree: &Path,
        request: HistoryRequest,
        limits: ReadLimits,
    ) {
        let _ = self.tx.send(Job::History {
            ticket,
            worktree: worktree.to_path_buf(),
            from: request.from,
            path: request.path,
            offset: request.offset,
            limit: request.limit,
            limits,
        });
    }

    pub fn request_search(
        &self,
        ticket: Ticket,
        worktree: &Path,
        request: SearchRequest,
        limits: ReadLimits,
    ) {
        let _ = self.tx.send(Job::Search {
            ticket,
            worktree: worktree.to_path_buf(),
            request,
            limits,
        });
    }
}

impl Default for Backend {
    fn default() -> Self {
        Self::new()
    }
}

/// Read settings and the saved records of one tab.
pub struct ReadContext {
    pub limits: ReadLimits,
    pub stored: Vec<StoredRead>,
}

fn run(job: Job) -> Outcome {
    match job {
        Job::View {
            ticket,
            registration,
            worktree,
            request,
            selection,
            stored,
            limits,
        } => Outcome::View {
            ticket,
            result: load_view(registration, worktree, request, selection, stored, limits)
                .map(Box::new),
        },
        Job::FullText {
            ticket,
            registration,
            worktree,
            path,
            limits,
        } => Outcome::FullTextReads {
            ticket,
            records: full_text_reads(registration, &worktree, &path, &limits).unwrap_or_default(),
        },
        Job::History {
            ticket,
            worktree,
            from,
            path,
            offset,
            limit,
            limits,
        } => Outcome::History {
            ticket,
            result: (|| {
                let repo = Repository::discover(&worktree).map_err(describe)?;
                repo.history(
                    &HistoryRequest {
                        from,
                        path,
                        limit,
                        offset,
                    },
                    &ReadOptions::new(limits),
                )
                .map_err(describe)
            })(),
        },
        Job::Search {
            ticket,
            worktree,
            request,
            limits,
        } => Outcome::Search {
            ticket,
            result: (|| {
                let repo = Repository::discover(&worktree).map_err(describe)?;
                repo.search(&request, &ReadOptions::new(limits))
                    .map_err(describe)
            })(),
        },
    }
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
    stored: Vec<StoredRead>,
    limits: ReadLimits,
) -> Result<LoadedView, String> {
    let repo = Repository::discover(&worktree).map_err(describe)?;
    let options = ReadOptions::new(limits.clone());
    let comparison = repo.open_view(&request).map_err(describe)?;
    let changes = repo.changes(&comparison, &options).map_err(describe)?;
    let tree = repo
        .tree(
            &comparison,
            &options,
            TreeOptions {
                include_unmodified: true,
            },
        )
        .map_err(describe)?;

    let records = confirmed_records(
        &repo,
        registration,
        &worktree,
        &comparison,
        &changes,
        &stored,
        &limits,
    );
    let known: HashSet<ReadKey> = records.iter().map(|(key, _)| key.clone()).collect();
    let read_rows = changes
        .changes
        .iter()
        .map(|change| {
            row_key(&repo, registration, &worktree, &comparison, change)
                .ok()
                .flatten()
                .is_some_and(|key| known.contains(&key))
        })
        .collect();

    let (file, files) = match selection {
        Some(selection) => (
            load_file(
                &repo,
                registration,
                &worktree,
                &comparison,
                &selection,
                &limits,
            )
            .ok(),
            Vec::new(),
        ),
        None => (
            None,
            load_all_files(
                &repo,
                registration,
                &worktree,
                &comparison,
                &changes,
                &limits,
            ),
        ),
    };
    Ok(LoadedView {
        comparison,
        changes,
        tree,
        file,
        files,
        read_rows,
        records,
    })
}

/// Reads every changed file of a comparison for the whole-diff view.
///
/// A file that cannot be read is left out; the change list and its counts still
/// describe it.
fn load_all_files(
    repo: &Repository,
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    changes: &ChangeList,
    limits: &ReadLimits,
) -> Vec<(usize, LoadedFile)> {
    let mut files = Vec::new();
    for (index, change) in changes.changes.iter().enumerate() {
        let Ok(versions) = repo.change_versions(comparison, change) else {
            continue;
        };
        let Ok(file) = load_versions(repo, registration, worktree, comparison, versions, limits)
        else {
            continue;
        };
        files.push((index, file));
    }
    files
}

fn row_key(
    repo: &Repository,
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    change: &FileChange,
) -> Result<Option<ReadKey>, String> {
    let versions = repo.change_versions(comparison, change).map_err(describe)?;
    Ok(Some(ReadKey::new(
        RegistrationId(registration),
        worktree.to_path_buf(),
        comparison.key(),
        versions.old_path.clone(),
        versions.new_path.clone(),
    )))
}

/// Re-checks the stored read records of one comparison against today's content.
///
/// Only rows the user read before are read again; every other row stays unread
/// without running Git for it.
fn confirmed_records(
    repo: &Repository,
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    changes: &ChangeList,
    stored: &[StoredRead],
    limits: &ReadLimits,
) -> Vec<(ReadKey, ReadStamp)> {
    let mut confirmed = Vec::new();
    for change in &changes.changes {
        let Ok(Some(key)) = row_key(repo, registration, worktree, comparison, change) else {
            continue;
        };
        let Some(record) = stored
            .iter()
            .find(|record| record.key().as_ref() == Some(&key))
        else {
            continue;
        };
        let Ok(versions) = repo.change_versions(comparison, change) else {
            continue;
        };
        let Ok(stamp) = repo.read_stamp(&versions.pair, limits) else {
            continue;
        };
        if record.matches(&stamp) {
            confirmed.push((key, stamp));
        }
    }
    confirmed
}

/// Reads one file of a comparison into content, diff and stamp.
pub fn load_file(
    repo: &Repository,
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    selection: &Selection,
    limits: &ReadLimits,
) -> Result<LoadedFile, String> {
    let versions = match selection {
        Selection::Change(index) => {
            let changes = repo
                .changes(comparison, &ReadOptions::new(limits.clone()))
                .map_err(describe)?;
            let change = changes
                .changes
                .get(*index)
                .ok_or_else(|| "the change no longer exists".to_owned())?;
            repo.change_versions(comparison, change).map_err(describe)?
        }
        Selection::Path(path) => repo.path_versions(comparison, path).map_err(describe)?,
    };
    load_versions(repo, registration, worktree, comparison, versions, limits)
}

/// Reads the content, diff and read identity of one resolved pair of versions.
fn load_versions(
    repo: &Repository,
    registration: u64,
    worktree: &Path,
    comparison: &Comparison,
    versions: FileVersions,
    limits: &ReadLimits,
) -> Result<LoadedFile, String> {
    let view = repo.file_view(&versions.pair, limits).map_err(describe)?;
    let diff = line_diff(&view.old, &view.new, DiffOptions::default());
    let stamp = ReadStamp {
        old: repo.side_stamp(&view.old),
        new: repo.side_stamp(&view.new),
    };
    let key = ReadKey::new(
        RegistrationId(registration),
        worktree.to_path_buf(),
        comparison.key(),
        versions.old_path.clone(),
        versions.new_path.clone(),
    );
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

    #[test]
    fn a_view_reads_changes_tree_and_the_selected_file() {
        let dir = repo_with_changes();
        let view = load_view(
            1,
            dir.path().to_path_buf(),
            ViewRequest::WorkingTree,
            Some(Selection::Path(RepoPath::parse(b"a.txt").unwrap())),
            Vec::new(),
            ReadLimits::default(),
        )
        .unwrap();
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
        let view = load_view(
            1,
            dir.path().to_path_buf(),
            ViewRequest::WorkingTree,
            Some(Selection::Change(0)),
            Vec::new(),
            ReadLimits::default(),
        )
        .unwrap();
        assert!(view.file.is_some());
    }

    #[test]
    fn a_view_without_a_selection_reads_every_changed_file() {
        let dir = repo_with_changes();
        let view = load_view(
            1,
            dir.path().to_path_buf(),
            ViewRequest::WorkingTree,
            None,
            Vec::new(),
            ReadLimits::default(),
        )
        .unwrap();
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
        let key = row_key(&repo, 1, dir.path(), &comparison, change)
            .unwrap()
            .unwrap();
        let versions = repo.change_versions(&comparison, change).unwrap();
        let stamp = repo
            .read_stamp(&versions.pair, &ReadLimits::default())
            .unwrap();
        let record = crate::persist::stored_read(&key, &stamp);
        let confirmed = confirmed_records(
            &repo,
            1,
            dir.path(),
            &comparison,
            &changes,
            std::slice::from_ref(&record),
            &ReadLimits::default(),
        );
        assert_eq!(confirmed.len(), 1);
        std::fs::write(dir.path().join("a.txt"), "changed again\n").unwrap();
        let confirmed = confirmed_records(
            &repo,
            1,
            dir.path(),
            &comparison,
            &changes,
            &[record],
            &ReadLimits::default(),
        );
        assert!(confirmed.is_empty(), "new content is unread again");
    }
}
