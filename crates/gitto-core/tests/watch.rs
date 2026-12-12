mod support;

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use gitto_core::{ChangeSignal, WatchEvent, WatchOptions};
use support::TestRepo;

fn wait_for(
    receiver: &Receiver<WatchEvent>,
    predicate: impl Fn(ChangeSignal) -> bool,
    timeout: Duration,
) -> ChangeSignal {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(remaining) {
            Ok(event) if predicate(event.signal) => return event.signal,
            Ok(_) => continue,
            Err(error) => panic!("no matching watch event within {timeout:?}: {error}"),
        }
    }
}

#[test]
fn saving_a_file_signals_the_worktree() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let (watcher, events) = repository
        .watch(WatchOptions {
            debounce: Duration::from_millis(80),
            watch_git_metadata: true,
        })
        .unwrap();

    // Give the platform watcher a moment to start before changing files.
    std::thread::sleep(Duration::from_millis(300));
    repo.write("f.txt", "one\ntwo\n");

    let signal = wait_for(&events, |signal| signal.worktree, Duration::from_secs(15));
    assert!(signal.worktree);
    watcher.stop();
}

#[test]
fn an_external_commit_signals_git_metadata() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");
    repo.write("f.txt", "one\ntwo\n");

    let repository = repo.open();
    let (watcher, events) = repository
        .watch(WatchOptions {
            debounce: Duration::from_millis(80),
            watch_git_metadata: true,
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));

    repo.run(&["add", "f.txt"]);
    repo.run(&["commit", "-q", "-m", "external"]);

    let signal = wait_for(
        &events,
        |signal| signal.git_metadata,
        Duration::from_secs(15),
    );
    assert!(signal.git_metadata);
    watcher.stop();
}

#[test]
fn a_stopped_watcher_stays_quiet() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let (watcher, events) = repository.watch(WatchOptions::default()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    watcher.stop();

    repo.write("f.txt", "changed after stop\n");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        events.recv_timeout(Duration::from_millis(500)).is_err(),
        "no event is delivered after stop"
    );
}

#[test]
fn default_options_debounce_and_watch_metadata() {
    let options = WatchOptions::default();
    assert_eq!(options.debounce, Duration::from_millis(200));
    assert!(options.watch_git_metadata);
    assert_eq!(
        ChangeSignal::default(),
        ChangeSignal {
            worktree: false,
            git_metadata: false
        }
    );
}
