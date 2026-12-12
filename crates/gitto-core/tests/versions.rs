mod support;

use gitto_core::browse::content::ContentState;
use gitto_core::{
    ChangeStatus, ComparisonKind, Endpoint, ReadLimits, Repository, ResolveError, ResolvedEnd,
    ViewRequest,
};
use support::{TestRepo, git, show};

#[test]
fn resolves_the_five_views() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n");
    repo.commit_all("initial");
    repo.write("a.txt", "one\nTWO\nthree\n");
    repo.write("c.txt", "new\n");
    repo.run(&["add", "a.txt"]);
    repo.write("a.txt", "one\nTWO\nthree\nfour\n");

    let repository = repo.open();
    let head = ResolvedEnd::Commit(repo.oid("HEAD"));

    let working = repository.open_working_tree().unwrap();
    assert_eq!(working.kind, ComparisonKind::WorkingTree);
    assert_eq!(working.old, head);
    assert_eq!(working.new, ResolvedEnd::Worktree);

    let staged = repository.open_staged().unwrap();
    assert_eq!(staged.kind, ComparisonKind::Staged);
    assert_eq!(staged.old, head);
    assert_eq!(staged.new, ResolvedEnd::Index);

    let unstaged = repository.open_unstaged().unwrap();
    assert_eq!(unstaged.kind, ComparisonKind::Unstaged);
    assert_eq!(unstaged.old, ResolvedEnd::Index);
    assert_eq!(unstaged.new, ResolvedEnd::Worktree);

    let untracked = repository.open_untracked().unwrap();
    assert_eq!(untracked.kind, ComparisonKind::Untracked);
    assert_eq!(untracked.old, ResolvedEnd::Empty);
    assert_eq!(untracked.new, ResolvedEnd::Worktree);

    let commit = repository.open_commit(repo.oid("HEAD")).unwrap();
    assert_eq!(commit.old, ResolvedEnd::Empty);
    assert_eq!(commit.new, head);

    let request = ViewRequest::Compare(gitto_core::CompareSpec {
        from: Endpoint::Commit(repo.oid("HEAD")),
        to: Endpoint::Worktree,
        mode: gitto_core::CompareMode::Direct,
    });
    let compare = repository.open_view(&request).unwrap();
    assert_eq!(
        compare.kind,
        ComparisonKind::Compare {
            from: Endpoint::Commit(repo.oid("HEAD")),
            to: Endpoint::Worktree,
            mode: gitto_core::CompareMode::Direct,
        }
    );
    assert_eq!(compare.old, head);
    assert_eq!(compare.new, ResolvedEnd::Worktree);
}

#[test]
fn unborn_head_resolves_to_empty() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.run(&["add", "a.txt"]);

    let repository = repo.open();
    assert_eq!(
        repository.open_working_tree().unwrap().old,
        ResolvedEnd::Empty
    );
    assert_eq!(repository.open_staged().unwrap().old, ResolvedEnd::Empty);
    let changes = repository
        .changes(
            &repository.open_working_tree().unwrap(),
            &Default::default(),
        )
        .unwrap();
    let added = changes
        .changes
        .iter()
        .find(|change| change.new_path.as_ref().map(|p| p.display()) == Some("a.txt".to_owned()))
        .expect("staged addition is listed");
    assert_eq!(added.status, ChangeStatus::Added);
    assert_eq!(added.additions, 1);
    assert_eq!(added.stage_check, Some(true));
}

#[test]
fn root_commit_compares_from_empty() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n");
    repo.commit_all("root");

    let repository = repo.open();
    let comparison = repository.open_commit(repo.oid("HEAD")).unwrap();
    assert_eq!(comparison.old, ResolvedEnd::Empty);
    let changes = repository
        .changes(&comparison, &Default::default())
        .unwrap();
    assert_eq!(changes.changes.len(), 1);
    assert_eq!(changes.changes[0].status, ChangeStatus::Added);
    assert_eq!(changes.changes[0].additions, 2);
}

#[test]
fn merge_commit_compares_against_first_parent() {
    let repo = TestRepo::new();
    repo.write("base.txt", "base\n");
    repo.commit_all("base");
    let initial_branch = repo
        .run(&["rev-parse", "--abbrev-ref", "HEAD"])
        .trim()
        .to_owned();

    repo.run(&["checkout", "-q", "-b", "feature"]);
    repo.write("feature.txt", "feature\n");
    repo.commit_all("feature");
    let feature_commit = repo.oid("HEAD");

    repo.run(&["checkout", "-q", &initial_branch]);
    repo.write("main.txt", "main\n");
    repo.commit_all("main");
    let main_commit = repo.oid("HEAD");
    repo.run(&["merge", "-q", "--no-ff", "-m", "merge feature", "feature"]);
    let merge_commit = repo.oid("HEAD");

    let repository = repo.open();
    let comparison = repository.open_commit(merge_commit).unwrap();
    assert_eq!(comparison.old, ResolvedEnd::Commit(main_commit));
    assert_eq!(comparison.new, ResolvedEnd::Commit(merge_commit));
    assert_ne!(comparison.old, ResolvedEnd::Commit(feature_commit));

    // The comparison matches `git diff-tree -r --raw first-parent merge`.
    let changes = repository
        .changes(&comparison, &Default::default())
        .unwrap();
    let expected = repo.run(&[
        "diff-tree",
        "-r",
        "--name-only",
        &main_commit.to_hex(),
        &merge_commit.to_hex(),
    ]);
    let expected: Vec<&str> = expected.lines().collect();
    let actual: Vec<String> = changes
        .changes
        .iter()
        .map(|change| change.new_path.as_ref().unwrap().display())
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn shallow_clone_makes_the_parent_unavailable() {
    let source = TestRepo::new();
    source.write("a.txt", "one\n");
    source.commit_all("first");
    source.write("a.txt", "two\n");
    source.commit_all("second");

    let destination = tempfile::tempdir().unwrap();
    let clone_path = destination.path().join("shallow");
    git(
        destination.path(),
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            &format!("file://{}", source.path().display()),
            clone_path.to_str().unwrap(),
        ],
    );

    let repository = Repository::discover(&clone_path).unwrap();
    let head = repository.resolve_endpoint(&Endpoint::Head).unwrap();
    let ResolvedEnd::Commit(head_commit) = head else {
        panic!("HEAD should resolve to a commit");
    };
    let error = repository.open_commit(head_commit).unwrap_err();
    match error {
        ResolveError::ParentUnavailable { commit, parent } => {
            assert_eq!(commit, head_commit);
            assert!(
                !repo_has_object(&clone_path, parent),
                "the parent must be missing locally"
            );
        }
        other => panic!("expected ParentUnavailable, got {other:?}"),
    }
}

fn repo_has_object(root: &std::path::Path, oid: gitto_core::Oid) -> bool {
    let (success, _, _) = support::run_raw(root, &["cat-file", "-e", &oid.to_hex()]);
    success
}

#[test]
fn conflicted_file_exposes_all_versions() {
    let repo = TestRepo::new();
    repo.write("f.txt", "base\n");
    repo.commit_all("base");
    let initial_branch = repo
        .run(&["rev-parse", "--abbrev-ref", "HEAD"])
        .trim()
        .to_owned();

    repo.run(&["checkout", "-q", "-b", "other"]);
    repo.write("f.txt", "theirs\n");
    repo.commit_all("theirs");

    repo.run(&["checkout", "-q", &initial_branch]);
    repo.write("f.txt", "ours\n");
    repo.commit_all("ours");
    let (merged, _, _) = repo.try_run(&["merge", "other"]);
    assert!(!merged, "merge should conflict");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let changes = repository
        .changes(&comparison, &Default::default())
        .unwrap();
    assert!(changes.has_conflicts);
    let conflict = changes
        .changes
        .iter()
        .find(|change| change.status == ChangeStatus::Conflicted)
        .expect("conflicted row");
    assert_eq!(conflict.stage_check, None);

    let versions = repository
        .change_versions(&comparison, conflict)
        .expect("conflict versions");
    let conflicts = versions.conflicts.expect("all versions are reported");
    assert!(conflicts.base.is_some());
    assert!(conflicts.ours.is_some());
    assert!(conflicts.theirs.is_some());
    assert!(conflicts.worktree.is_some());

    // The default pair is ours against the working file.
    let limits = ReadLimits::default();
    let base = repository
        .read_side(conflicts.base.as_ref().unwrap(), &limits)
        .unwrap();
    let ours = repository
        .read_side(conflicts.ours.as_ref().unwrap(), &limits)
        .unwrap();
    let theirs = repository
        .read_side(conflicts.theirs.as_ref().unwrap(), &limits)
        .unwrap();
    assert_eq!(text(&base.state), show(repo.path(), ":1", "f.txt"));
    assert_eq!(text(&ours.state), show(repo.path(), ":2", "f.txt"));
    assert_eq!(text(&theirs.state), show(repo.path(), ":3", "f.txt"));
    assert_eq!(
        versions.pair.old,
        conflicts.ours.clone().unwrap(),
        "default comparison starts from ours"
    );
    assert_eq!(
        versions.pair.new,
        conflicts.worktree.clone().unwrap(),
        "default comparison ends at the working file"
    );
    let worktree = repository
        .read_side(conflicts.worktree.as_ref().unwrap(), &limits)
        .unwrap();
    assert!(
        text(&worktree.state)
            .windows(7)
            .any(|window| window == b"<<<<<<<"),
        "the working file still holds conflict markers"
    );

    // Path-only resolution reports the same conflict set.
    let path = gitto_core::RepoPath::parse(b"f.txt").unwrap();
    let by_path = repository.path_versions(&comparison, &path).unwrap();
    assert_eq!(by_path.conflicts, Some(conflicts));
}

fn text(state: &ContentState) -> Vec<u8> {
    match state {
        ContentState::Text { bytes } => bytes.clone(),
        other => panic!("expected text, got {other:?}"),
    }
}
