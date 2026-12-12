mod support;

use std::fs;
use std::path::PathBuf;

use gitto_core::{ComparisonKey, ReadKey, ReadLimits, RegistrationId, Repository, ResolvedEnd};
use support::TestRepo;

fn stamp_for(
    repository: &Repository,
    comparison: &gitto_core::Comparison,
    path: &str,
) -> gitto_core::ReadStamp {
    let path = gitto_core::RepoPath::parse(path.as_bytes()).unwrap();
    let versions = repository.path_versions(comparison, &path).unwrap();
    repository
        .read_stamp(&versions.pair, &ReadLimits::default())
        .unwrap()
}

#[test]
fn resaving_identical_bytes_keeps_the_stamp() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");
    repo.write("f.txt", "one\ntwo\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let before = stamp_for(&repository, &comparison, "f.txt");

    // Save the same bytes again: mtime may change, content does not.
    repo.write("f.txt", "one\ntwo\n");
    let after = stamp_for(&repository, &comparison, "f.txt");
    assert_eq!(before, after);
    assert!(!before.differs(&after));
}

#[test]
fn changing_content_mode_or_presence_makes_the_stamp_differ() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");
    repo.write("f.txt", "one\ntwo\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let baseline = stamp_for(&repository, &comparison, "f.txt");

    repo.write("f.txt", "one\nthree\n");
    let changed = stamp_for(&repository, &comparison, "f.txt");
    assert!(baseline.differs(&changed));
    assert_eq!(baseline.old, changed.old, "the committed side is unchanged");
    assert_ne!(baseline.new, changed.new);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = repo.path().join("f.txt");
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
        let executable = stamp_for(&repository, &comparison, "f.txt");
        assert_ne!(changed.new.mode, executable.new.mode);
        assert!(changed.differs(&executable));
    }

    fs::remove_file(repo.path().join("f.txt")).unwrap();
    let absent = stamp_for(&repository, &comparison, "f.txt");
    assert_eq!(absent.new.presence, gitto_core::Presence::Absent);
    assert!(executable_or_changed_differs(&changed, &absent));
}

fn executable_or_changed_differs(
    changed: &gitto_core::ReadStamp,
    absent: &gitto_core::ReadStamp,
) -> bool {
    changed.differs(absent)
}

#[test]
fn staged_bytes_and_working_bytes_share_a_digest() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");
    repo.write("f.txt", "one\ntwo\n");
    repo.run(&["add", "f.txt"]);

    let repository = repo.open();
    let comparison = repository.open_unstaged().unwrap();
    let path = gitto_core::RepoPath::parse(b"f.txt").unwrap();
    let versions = repository.path_versions(&comparison, &path).unwrap();
    let stamp = repository
        .read_stamp(&versions.pair, &ReadLimits::default())
        .unwrap();
    assert_eq!(
        stamp.old.digest, stamp.new.digest,
        "identical bytes have the same digest across versions"
    );
    assert_eq!(stamp.old, stamp.new);

    // After another edit the working side differs, the index side does not.
    repo.write("f.txt", "one\ntwo\nthree\n");
    let edited = repository
        .read_stamp(&versions.pair, &ReadLimits::default())
        .unwrap();
    assert_eq!(stamp.old, edited.old);
    assert_ne!(stamp.new, edited.new);
}

#[test]
fn batched_stamps_match_single_stamps_and_track_worktree_edits() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.write("b.txt", "base\n");
    repo.commit_all("initial");
    repo.write("a.txt", "one\ntwo\n");
    repo.write("b.txt", "staged\n");
    repo.run(&["add", "b.txt"]);
    repo.write("b.txt", "staged\nmore\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let changes = repository
        .changes(&comparison, &gitto_core::ReadOptions::default())
        .unwrap();
    assert_eq!(
        changes.changes.len(),
        3,
        "staged, unstaged and modified rows"
    );
    let pairs: Vec<_> = changes
        .changes
        .iter()
        .map(|change| {
            repository
                .change_versions(&comparison, change)
                .unwrap()
                .pair
        })
        .collect();
    let limits = ReadLimits::default();
    let singles: Vec<_> = pairs
        .iter()
        .map(|pair| repository.read_stamp(pair, &limits).unwrap())
        .collect();
    let batched: Vec<_> = repository
        .read_stamps(&pairs, &limits)
        .into_iter()
        .map(|stamp| stamp.unwrap())
        .collect();
    assert_eq!(batched, singles, "batched stamps equal per-pair stamps");
    // A second pass runs with every blob digest already cached.
    let again: Vec<_> = repository
        .read_stamps(&pairs, &limits)
        .into_iter()
        .map(|stamp| stamp.unwrap())
        .collect();
    assert_eq!(again, singles);

    repo.write("a.txt", "one\ntwo\nthree\n");
    let edited: Vec<_> = repository
        .read_stamps(&pairs, &limits)
        .into_iter()
        .map(|stamp| stamp.unwrap())
        .collect();
    assert_ne!(edited[0], singles[0], "the edited working side differs");
    assert_eq!(edited[1], singles[1], "the staged side is untouched");
    assert_eq!(
        edited[2], singles[2],
        "the staged-then-edited rows are untouched"
    );
}

#[test]
fn read_key_identity_includes_registration_worktree_and_comparison() {
    let comparison = ComparisonKey::Commit {
        commit: gitto_core::Oid::from_hex("1111111111111111111111111111111111111111").unwrap(),
    };
    let path = gitto_core::RepoPath::parse(b"a.txt").unwrap();
    let first = ReadKey::new(
        RegistrationId(1),
        PathBuf::from("/repo"),
        comparison.clone(),
        Some(path.clone()),
        Some(path.clone()),
    );
    let same = ReadKey::new(
        RegistrationId(1),
        PathBuf::from("/repo"),
        comparison.clone(),
        Some(path.clone()),
        Some(path.clone()),
    );
    let other_registration = ReadKey::new(
        RegistrationId(2),
        PathBuf::from("/repo"),
        comparison,
        Some(path.clone()),
        Some(path),
    );
    assert_eq!(first, same);
    assert_ne!(first, other_registration);
}

#[test]
fn fixed_commit_and_working_tree_keys_stay_separate() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");
    let repository = repo.open();
    let head = match repository
        .resolve_endpoint(&gitto_core::Endpoint::Head)
        .unwrap()
    {
        ResolvedEnd::Commit(commit) => commit,
        other => panic!("HEAD should resolve to a commit: {other:?}"),
    };
    let working = repository.open_working_tree().unwrap();
    let fixed = repository.open_commit(head).unwrap();
    assert_eq!(working.key(), ComparisonKey::WorkingTree);
    assert_ne!(working.key(), fixed.key());
    assert_eq!(fixed.key(), ComparisonKey::Commit { commit: head });
}
