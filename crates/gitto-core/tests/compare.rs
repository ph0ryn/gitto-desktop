mod support;

use std::collections::HashSet;

use gitto_core::{
    CompareMode, CompareSpec, ComparisonKind, Endpoint, Oid, Repository, ResolveError, ResolvedEnd,
};
use support::TestRepo;

fn compare(
    repository: &Repository,
    spec: CompareSpec,
) -> Result<gitto_core::Comparison, ResolveError> {
    repository.open_compare(&spec)
}

#[test]
fn direct_comparison_shows_both_sides_and_merge_base_shows_only_the_target() {
    let repo = TestRepo::new();
    repo.write("file.txt", "base\n");
    repo.commit_all("base");
    let base = repo.oid("HEAD");

    repo.run(&["checkout", "-q", "-b", "feature"]);
    repo.write("file.txt", "feature\n");
    repo.write("feature.txt", "feature\n");
    repo.commit_all("feature");
    let feature = repo.oid("HEAD");

    repo.run(&["checkout", "-q", "feature"]);
    repo.run(&["checkout", "-q", "-B", "mainline", &base.to_hex()]);
    repo.write("file.txt", "mainline\n");
    repo.write("mainline.txt", "mainline\n");
    repo.commit_all("mainline");
    let mainline = repo.oid("HEAD");

    let repository = repo.open();

    let direct = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Commit(feature),
            to: Endpoint::Commit(mainline),
            mode: CompareMode::Direct,
        },
    )
    .unwrap();
    assert_eq!(direct.old, ResolvedEnd::Commit(feature));
    assert_eq!(direct.new, ResolvedEnd::Commit(mainline));
    assert_eq!(direct.merge_base, None);
    let direct_changes = repository.changes(&direct, &Default::default()).unwrap();
    let direct_paths: Vec<String> = direct_changes
        .changes
        .iter()
        .map(|change| {
            change
                .new_path
                .as_ref()
                .or(change.old_path.as_ref())
                .unwrap()
                .display()
        })
        .collect();
    assert!(direct_paths.contains(&"feature.txt".to_owned()));
    assert!(direct_paths.contains(&"mainline.txt".to_owned()));

    let merged = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Commit(feature),
            to: Endpoint::Commit(mainline),
            mode: CompareMode::FromMergeBase,
        },
    )
    .unwrap();
    // The only merge base is the first commit.
    assert_eq!(merged.old, ResolvedEnd::Commit(base));
    assert_eq!(merged.merge_base, Some(base));
    assert_eq!(merged.new, ResolvedEnd::Commit(mainline));

    let merged_changes = repository.changes(&merged, &Default::default()).unwrap();
    let merged_paths: Vec<String> = merged_changes
        .changes
        .iter()
        .map(|change| {
            change
                .new_path
                .as_ref()
                .or(change.old_path.as_ref())
                .unwrap()
                .display()
        })
        .collect();
    assert!(
        !merged_paths.contains(&"feature.txt".to_owned()),
        "the other side's change is not part of the common-ancestor comparison"
    );
    assert!(merged_paths.contains(&"mainline.txt".to_owned()));
}

#[test]
fn criss_cross_merge_base_is_ambiguous() {
    let repo = TestRepo::new();
    repo.write("a.txt", "base\n");
    repo.commit_all("base");
    let base = repo.oid("HEAD");

    repo.run(&["checkout", "-q", "-b", "a"]);
    repo.write("a.txt", "a\n");
    repo.commit_all("a1");
    let a1 = repo.oid("HEAD");

    repo.run(&["checkout", "-q", &base.to_hex(), "--detach"]);
    repo.run(&["checkout", "-q", "-b", "b"]);
    repo.write("b.txt", "b\n");
    repo.commit_all("b1");

    repo.run(&["checkout", "-q", "a"]);
    repo.run(&["merge", "-q", "--no-ff", "-m", "merge b into a", "b"]);
    let m1 = repo.oid("HEAD");

    repo.run(&["checkout", "-q", "b"]);
    repo.run(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "merge a into b",
        &a1.to_hex(),
    ]);
    let m2 = repo.oid("HEAD");

    let system: HashSet<Oid> = repo
        .run(&["merge-base", "--all", &m1.to_hex(), &m2.to_hex()])
        .lines()
        .map(|line| Oid::from_hex(line.trim()).unwrap())
        .collect();
    assert_eq!(
        system.len(),
        2,
        "the fixture must produce a criss-cross merge"
    );

    let repository = repo.open();
    let error = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Commit(m1),
            to: Endpoint::Commit(m2),
            mode: CompareMode::FromMergeBase,
        },
    )
    .unwrap_err();
    match error {
        ResolveError::AmbiguousMergeBase { candidates } => {
            let candidates: HashSet<Oid> = candidates.into_iter().collect();
            assert_eq!(candidates, system);
        }
        other => panic!("expected AmbiguousMergeBase, got {other:?}"),
    }
}

#[test]
fn unrelated_histories_have_no_merge_base() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit_all("base");
    let original = repo.oid("HEAD");

    repo.run(&["checkout", "-q", "--orphan", "orphan"]);
    repo.run(&["rm", "-q", "-rf", "."]);
    repo.write("other.txt", "other\n");
    repo.run(&["add", "-A"]);
    repo.run(&["commit", "-q", "-m", "orphan"]);
    let orphan = repo.oid("HEAD");

    let repository = repo.open();
    let error = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Commit(orphan),
            to: Endpoint::Commit(original),
            mode: CompareMode::FromMergeBase,
        },
    )
    .unwrap_err();
    assert!(matches!(error, ResolveError::NoMergeBase), "got {error:?}");
}

#[test]
fn merge_base_mode_requires_two_commits() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit_all("base");

    let repository = repo.open();
    let error = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Worktree,
            to: Endpoint::Head,
            mode: CompareMode::FromMergeBase,
        },
    )
    .unwrap_err();
    assert!(matches!(error, ResolveError::MergeBaseRequiresCommits));
}

#[test]
fn branches_and_tags_follow_their_references() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit_all("one");
    let first = repo.oid("HEAD");
    repo.run(&["tag", "v1", &first.to_hex()]);
    repo.write("a.txt", "two\n");
    repo.commit_all("two");
    let second = repo.oid("HEAD");

    let repository = repo.open();
    let from_tag = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Tag("v1".to_owned()),
            to: Endpoint::Head,
            mode: CompareMode::Direct,
        },
    )
    .unwrap();
    assert_eq!(from_tag.old, ResolvedEnd::Commit(first));
    assert_eq!(from_tag.new, ResolvedEnd::Commit(second));

    let branch_name = repo
        .run(&["rev-parse", "--abbrev-ref", "HEAD"])
        .trim()
        .to_owned();
    let from_branch = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Branch(branch_name),
            to: Endpoint::Index,
            mode: CompareMode::Direct,
        },
    )
    .unwrap();
    assert_eq!(from_branch.old, ResolvedEnd::Commit(second));
    assert_eq!(from_branch.new, ResolvedEnd::Index);

    // Same commit behind two comparison kinds keeps distinct keys.
    let working_key = repository.open_working_tree().unwrap().key();
    let commit_key = repository.open_commit(second).unwrap().key();
    assert_ne!(working_key, commit_key);
}

#[test]
fn unknown_refs_and_objects_are_typed_errors() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit_all("one");

    let repository = repo.open();
    let missing_ref = compare(
        &repository,
        CompareSpec {
            from: Endpoint::Branch("no-such-branch".to_owned()),
            to: Endpoint::Head,
            mode: CompareMode::Direct,
        },
    )
    .unwrap_err();
    assert!(matches!(missing_ref, ResolveError::RefNotFound { .. }));

    let oid = Oid::from_hex(&"0".repeat(40)).unwrap();
    let error = repository.open_commit(oid).unwrap_err();
    assert!(
        matches!(
            error,
            ResolveError::MissingObject { .. } | ResolveError::NotACommit { .. }
        ),
        "got {error:?}"
    );
}

#[test]
fn comparison_kinds_carry_their_request() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit_all("one");
    let repository = repo.open();

    let spec = CompareSpec {
        from: Endpoint::Head,
        to: Endpoint::Index,
        mode: CompareMode::Direct,
    };
    let comparison = repository.open_compare(&spec).unwrap();
    assert_eq!(
        comparison.kind,
        ComparisonKind::Compare {
            from: Endpoint::Head,
            to: Endpoint::Index,
            mode: CompareMode::Direct,
        }
    );
}

fn direct(repository: &Repository, from: Endpoint, to: Endpoint) -> gitto_core::ChangeList {
    let comparison = repository
        .open_compare(&CompareSpec {
            from,
            to,
            mode: CompareMode::Direct,
        })
        .unwrap();
    repository
        .changes(&comparison, &Default::default())
        .unwrap()
}

#[test]
fn compare_can_mix_the_worktree_index_and_commits() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");
    let head = repo.oid("HEAD");
    repo.write("f.txt", "one\ntwo\n");
    repo.run(&["add", "f.txt"]);
    repo.write("f.txt", "one\ntwo\nthree\n");

    let repository = repo.open();

    // Commit to index: only the staged line.
    let staged = direct(&repository, Endpoint::Commit(head), Endpoint::Index);
    assert_eq!(staged.changes.len(), 1);
    assert_eq!(staged.changes[0].status, gitto_core::ChangeStatus::Modified);
    assert_eq!(
        (staged.changes[0].additions, staged.changes[0].deletions),
        git_numstat(&repository, &["diff", "--cached", "--numstat", "HEAD"])
    );

    // Commit to worktree: both edits plus untracked files, like the Working
    // Tree view.
    repo.write("untracked.txt", "new file\n");
    let working = direct(&repository, Endpoint::Commit(head), Endpoint::Worktree);
    let untracked = working
        .changes
        .iter()
        .find(|change| change.status == gitto_core::ChangeStatus::Untracked)
        .expect("untracked working file is part of the comparison");
    assert_eq!(
        untracked.new_path.as_ref().map(|path| path.display()),
        Some("untracked.txt".to_owned())
    );
    assert_eq!(untracked.additions, 1);
    // A Compare row, so no check column — unlike the Working Tree view,
    // where an untracked row draws the empty check (`docs/spec.md:67`).
    assert_eq!(untracked.stage_check, None);
    // `git diff` does not include untracked files, so compare the tracked part.
    assert_eq!(
        (
            working.total_additions - untracked.additions,
            working.total_deletions
        ),
        git_numstat(&repository, &["diff", "--numstat", "HEAD"])
    );

    let reversed_working = direct(&repository, Endpoint::Worktree, Endpoint::Commit(head));
    let deleted_untracked = reversed_working
        .changes
        .iter()
        .find(|change| {
            change.status == gitto_core::ChangeStatus::Deleted
                && change.old_path.as_ref().map(|path| path.display())
                    == Some("untracked.txt".to_owned())
        })
        .expect("reversed comparison deletes the untracked file");
    assert_eq!(deleted_untracked.deletions, 1);
    repo.remove("untracked.txt");

    // Index to worktree: only the unstaged line.
    let unstaged = direct(&repository, Endpoint::Index, Endpoint::Worktree);
    assert_eq!(
        (unstaged.changes[0].additions, unstaged.changes[0].deletions),
        git_numstat(&repository, &["diff", "--numstat"])
    );

    // Reversed directions swap the sides and the counts.
    let reversed_unstaged = direct(&repository, Endpoint::Worktree, Endpoint::Index);
    assert_eq!(
        (
            reversed_unstaged.changes[0].additions,
            reversed_unstaged.changes[0].deletions
        ),
        (unstaged.changes[0].deletions, unstaged.changes[0].additions)
    );
    let reversed_commit = direct(&repository, Endpoint::Index, Endpoint::Commit(head));
    assert_eq!(
        (
            reversed_commit.changes[0].additions,
            reversed_commit.changes[0].deletions
        ),
        (staged.changes[0].deletions, staged.changes[0].additions)
    );
    assert_eq!(
        reversed_commit.changes[0]
            .old_path
            .as_ref()
            .map(|path| path.display()),
        Some("f.txt".to_owned())
    );
}

#[test]
fn compare_reversing_a_commit_range_flips_arrows() {
    let repo = TestRepo::new();
    repo.write("keep.txt", "keep\n");
    repo.commit_all("base");
    let base = repo.oid("HEAD");
    repo.write("added.txt", "one\ntwo\nthree\n");
    repo.commit_all("add file");
    let tip = repo.oid("HEAD");

    let repository = repo.open();
    let forward = direct(&repository, Endpoint::Commit(base), Endpoint::Commit(tip));
    assert_eq!(forward.changes.len(), 1);
    assert_eq!(forward.changes[0].status, gitto_core::ChangeStatus::Added);
    assert_eq!(forward.changes[0].additions, 3);

    let backward = direct(&repository, Endpoint::Commit(tip), Endpoint::Commit(base));
    assert_eq!(backward.changes.len(), 1);
    assert_eq!(
        backward.changes[0].status,
        gitto_core::ChangeStatus::Deleted
    );
    assert_eq!(backward.changes[0].deletions, 3);
    assert_eq!(
        backward.changes[0]
            .old_path
            .as_ref()
            .map(|path| path.display()),
        Some("added.txt".to_owned())
    );
    assert_eq!(backward.changes[0].new_path, None);
}

#[test]
fn compare_from_empty_lists_every_file() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n");
    repo.write("b.txt", "three\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let all = direct(&repository, Endpoint::Empty, Endpoint::Worktree);
    assert_eq!(all.changes.len(), 2);
    assert!(
        all.changes
            .iter()
            .all(|change| change.status == gitto_core::ChangeStatus::Added)
    );
    assert_eq!(all.total_additions, 3);
    assert_eq!(all.total_deletions, 0);
    assert_eq!(
        all.changes.len(),
        repository.all_files(ResolvedEnd::Worktree).unwrap().len()
    );
}

fn git_numstat(repository: &Repository, args: &[&str]) -> (u32, u32) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repository.worktree())
        .args(args)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?} failed");
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().fold((0, 0), |(added, deleted), line| {
        let mut fields = line.split('\t');
        let a = fields.next().unwrap_or("0").parse::<u32>().unwrap_or(0);
        let d = fields.next().unwrap_or("0").parse::<u32>().unwrap_or(0);
        (added + a, deleted + d)
    })
}
