//! Change detection for the selected tab only.
//!
//! `notify` reports file system events; a debounce thread folds them into a
//! [`ChangeSignal`]. Paths are deliberately not reported: the caller re-reads
//! the view and decides what became unread (`docs/spec.md:69`).

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::{
    Config as NotifyConfig, Event, EventKind, RecommendedWatcher, RecursiveMode,
    Watcher as NotifyWatcher,
};

use crate::git::repo::Repository;

/// Which part of the repository changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeSignal {
    /// A file under the working directory changed.
    pub worktree: bool,
    /// HEAD, index, packed-refs or refs changed.
    pub git_metadata: bool,
}

/// Watcher options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchOptions {
    /// Quiet period before one signal is delivered.
    pub debounce: Duration,
    /// Also watch HEAD, the index and refs.
    pub watch_git_metadata: bool,
}

impl Default for WatchOptions {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(200),
            watch_git_metadata: true,
        }
    }
}

/// One debounced notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchEvent {
    pub signal: ChangeSignal,
}

/// A running watcher. Dropping it stops the watch.
pub struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    watcher: Option<RecommendedWatcher>,
}

impl Watcher {
    /// Stops watching and waits for the debounce thread.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Drop the notify watcher first so no further events are produced.
        self.watcher.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Failure setting up a watch.
#[derive(Debug, thiserror::Error)]
pub enum WatchError {
    #[error("could not watch the repository: {0}")]
    Notify(#[from] notify::Error),
    #[error("could not start the watcher thread")]
    Thread,
}

impl Repository {
    /// Starts watching this repository.
    ///
    /// Only the selected tab should hold a watcher; the GUI drops it when the
    /// tab is left (`docs/architecture.md:51`).
    pub fn watch(
        &self,
        options: WatchOptions,
    ) -> Result<(Watcher, Receiver<WatchEvent>), WatchError> {
        self.watch_with_waker(options, None)
    }

    /// Starts watching and calls `waker` after each debounced signal is
    /// queued, so an event loop can redraw without polling the channel.
    pub fn watch_with_waker(
        &self,
        options: WatchOptions,
        waker: Option<Box<dyn Fn() + Send + 'static>>,
    ) -> Result<(Watcher, Receiver<WatchEvent>), WatchError> {
        let (raw_tx, raw_rx) = mpsc::channel();
        let mut watcher = RecommendedWatcher::new(
            move |result: notify::Result<Event>| {
                let _ = raw_tx.send(result);
            },
            NotifyConfig::default(),
        )?;
        watcher.watch(self.worktree(), RecursiveMode::Recursive)?;
        if options.watch_git_metadata {
            // `git_dir` holds HEAD and the index; `common_dir` holds refs that
            // linked worktrees share.
            let worktree = self.worktree();
            // When the Git directory lives under the work tree (`.git/`), the
            // recursive work tree watch already covers it.
            if !self.git_dir().starts_with(worktree) {
                watcher.watch(self.git_dir(), RecursiveMode::Recursive)?;
            }
            if self.common_dir() != self.git_dir() && !self.common_dir().starts_with(worktree) {
                watcher.watch(self.common_dir(), RecursiveMode::Recursive)?;
            }
        }

        let (event_tx, event_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let worktree = self.worktree().to_path_buf();
        // Pack files churn while Git works but never change what is shown.
        let objects = self.common_dir().join("objects");
        let debounce = options.debounce;
        let thread = std::thread::Builder::new()
            .name("gitto-watch".to_owned())
            .spawn(move || {
                debounce_loop(
                    raw_rx,
                    event_tx,
                    stop_thread,
                    worktree,
                    objects,
                    debounce,
                    waker,
                );
            })
            .map_err(|_| WatchError::Thread)?;

        Ok((
            Watcher {
                stop,
                thread: Some(thread),
                watcher: Some(watcher),
            },
            event_rx,
        ))
    }
}

fn debounce_loop(
    raw_rx: Receiver<notify::Result<Event>>,
    event_tx: Sender<WatchEvent>,
    stop: Arc<AtomicBool>,
    worktree: PathBuf,
    objects: PathBuf,
    debounce: Duration,
    waker: Option<Box<dyn Fn() + Send + 'static>>,
) {
    // The receiver is polled in short slices so a pending `stop` is noticed
    // even in the middle of a debounce window.
    let step = Duration::from_millis(50);
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let first = match raw_rx.recv_timeout(step) {
            Ok(Ok(event)) => event,
            Ok(Err(_)) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        if !is_interesting(&first) {
            continue;
        }
        let mut signal = classify(&first, &worktree, &objects);
        if signal == ChangeSignal::default() {
            // Every path was filtered out; nothing to report.
            continue;
        }
        // Every event restarts the window, and the wait is sliced so a
        // pending `stop` is noticed even mid-window.
        let mut deadline = Instant::now() + debounce;
        while !stop.load(Ordering::SeqCst) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match raw_rx.recv_timeout(remaining.min(step)) {
                Ok(Ok(event)) => {
                    if is_interesting(&event) {
                        let next = classify(&event, &worktree, &objects);
                        signal.worktree |= next.worktree;
                        signal.git_metadata |= next.git_metadata;
                    }
                    deadline = Instant::now() + debounce;
                }
                Ok(Err(_)) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = event_tx.send(WatchEvent { signal });
                    if let Some(waker) = &waker {
                        waker();
                    }
                    return;
                }
            }
        }
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if event_tx.send(WatchEvent { signal }).is_err() {
            return;
        }
        if let Some(waker) = &waker {
            waker();
        }
    }
}

/// Access-only events carry no change and would otherwise loop forever.
fn is_interesting(event: &Event) -> bool {
    !matches!(event.kind, EventKind::Access(_))
}

fn classify(event: &Event, worktree: &Path, objects: &Path) -> ChangeSignal {
    let mut signal = ChangeSignal::default();
    for path in &event.paths {
        if path.starts_with(objects) {
            // Object database churn is invisible to the views.
            continue;
        }
        if let Ok(relative) = path.strip_prefix(worktree) {
            let first = relative.components().next();
            let is_git_dir = first.is_some_and(|component| component.as_os_str() == ".git");
            if is_git_dir {
                signal.git_metadata = true;
            } else {
                signal.worktree = true;
            }
        } else {
            signal.git_metadata = true;
        }
    }
    signal
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, Event, EventKind, ModifyKind};
    use std::path::PathBuf;

    fn modify(path: &str) -> Event {
        Event::new(EventKind::Modify(ModifyKind::Any)).add_path(PathBuf::from(path))
    }

    fn access(path: &str) -> Event {
        Event::new(EventKind::Access(AccessKind::Any)).add_path(PathBuf::from(path))
    }

    #[test]
    fn classify_separates_git_metadata() {
        let root = PathBuf::from("/repo");
        let objects = PathBuf::from("/repo/.git/objects");
        assert_eq!(
            classify(&modify("/repo/src/a.txt"), &root, &objects),
            ChangeSignal {
                worktree: true,
                git_metadata: false
            }
        );
        assert_eq!(
            classify(&modify("/repo/.git/index"), &root, &objects),
            ChangeSignal {
                worktree: false,
                git_metadata: true
            }
        );
        assert_eq!(
            classify(&modify("/elsewhere/refs/heads/main"), &root, &objects),
            ChangeSignal {
                worktree: false,
                git_metadata: true
            }
        );
    }

    #[test]
    fn git_object_files_are_ignored() {
        let root = PathBuf::from("/repo");
        let objects = PathBuf::from("/repo/.git/objects");
        assert_eq!(
            classify(&modify("/repo/.git/objects/ab/cdef"), &root, &objects),
            ChangeSignal::default()
        );
        // A mixed event keeps the signal of its real change.
        let mixed =
            modify("/repo/.git/objects/ab/cdef").add_path(PathBuf::from("/repo/.git/index"));
        assert_eq!(
            classify(&mixed, &root, &objects),
            ChangeSignal {
                worktree: false,
                git_metadata: true
            }
        );
    }

    #[test]
    fn debounce_coalesces_events_and_stops() {
        let (raw_tx, raw_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let handle = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                debounce_loop(
                    raw_rx,
                    event_tx,
                    stop,
                    PathBuf::from("/repo"),
                    PathBuf::from("/repo/.git/objects"),
                    Duration::from_millis(80),
                    None,
                );
            })
        };

        raw_tx.send(Ok(modify("/repo/a.txt"))).unwrap();
        raw_tx.send(Ok(modify("/repo/b.txt"))).unwrap();
        raw_tx.send(Ok(modify("/repo/c.txt"))).unwrap();
        let event = event_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(event.signal.worktree);
        assert!(!event.signal.git_metadata);
        assert!(
            event_rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "events within the debounce window are merged into one signal"
        );

        raw_tx.send(Ok(modify("/repo/.git/HEAD"))).unwrap();
        let event = event_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(event.signal.git_metadata);
        assert!(!event.signal.worktree);

        stop.store(true, Ordering::SeqCst);
        handle.join().unwrap();
    }

    #[test]
    fn access_events_are_ignored() {
        let (raw_tx, raw_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let handle = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                debounce_loop(
                    raw_rx,
                    event_tx,
                    stop,
                    PathBuf::from("/repo"),
                    PathBuf::from("/repo/.git/objects"),
                    Duration::from_millis(50),
                    None,
                );
            })
        };

        raw_tx.send(Ok(access("/repo/a.txt"))).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            event_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "access-only events do not produce a signal"
        );

        stop.store(true, Ordering::SeqCst);
        handle.join().unwrap();
    }
}
