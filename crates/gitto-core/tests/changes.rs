mod support;

use std::collections::BTreeMap;

use gitto_core::{
    ChangeList, ChangeRow, ChangeStatus, NodeKind, ReadOptions, Repository, TreeOptions,
};
use support::TestRepo;

fn change<'a>(list: &'a ChangeList, path: &str, row: ChangeRow) -> &'a gitto_core::FileChange {
    list.changes
        .iter()
        .find(|change| {
            change.row == row
                && (change.new_path.as_ref().map(|p| p.display()) == Some(path.to_owned())
                    || change.old_path.as_ref().map(|p| p.display()) == Some(path.to_owned()))
        })
        .unwrap_or_else(|| panic!("no {row:?} change for {path}: {:?}", list.changes))
}

fn numstat(repository: &Repository, staged: bool) -> BTreeMap<String, (u32, u32)> {
    let mut args = vec!["diff", "--numstat", "-M"];
    if staged {
        args.push("--cached");
    }
    parse_numstat(&git_stdout(repository, &args))
}

fn git_stdout(repository: &Repository, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repository.worktree())
        .args(args)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn parse_numstat(output: &str) -> BTreeMap<String, (u32, u32)> {
    let mut result = BTreeMap::new();
    for line in output.lines() {
        let mut fields = line.split('\t');
        let added = fields.next().unwrap_or("0");
        let deleted = fields.next().unwrap_or("0");
        let path = fields.next().unwrap_or("");
        let parse = |text: &str| text.parse::<u32>().unwrap_or(0);
        result.insert(path.to_owned(), (parse(added), parse(deleted)));
    }
    result
}

fn range_numstat(repository: &Repository, old: &str, new: &str) -> (u32, u32) {
    let output = git_stdout(
        repository,
        &["diff-tree", "-r", "--numstat", "-M", old, new],
    );
    output.lines().fold((0, 0), |(added, deleted), line| {
        let mut fields = line.split('\t');
        let a = fields.next().unwrap_or("0").parse::<u32>().unwrap_or(0);
        let d = fields.next().unwrap_or("0").parse::<u32>().unwrap_or(0);
        (added + a, deleted + d)
    })
}

#[test]
fn partially_staged_file_yields_two_rows_with_independent_counts() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.commit_all("initial");

    repo.write("a.txt", "one\ntwo\nthree\nfour\nfive\n");
    repo.run(&["add", "a.txt"]);
    repo.write("a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let list = repository
        .changes(&comparison, &ReadOptions::default())
        .unwrap();

    let staged = change(&list, "a.txt", ChangeRow::Staged);
    let unstaged = change(&list, "a.txt", ChangeRow::Unstaged);
    assert_eq!(staged.stage_check, Some(true));
    assert_eq!(unstaged.stage_check, Some(false));

    let staged_expected = numstat(&repository, true);
    let unstaged_expected = numstat(&repository, false);
    let staged_counts = staged_expected.get("a.txt").copied().unwrap();
    let unstaged_counts = unstaged_expected.get("a.txt").copied().unwrap();
    assert_eq!((staged.additions, staged.deletions), staged_counts);
    assert_eq!((unstaged.additions, unstaged.deletions), unstaged_counts);
    assert_eq!(staged_counts, (2, 0));
    assert_eq!(unstaged_counts, (1, 0));
    assert_eq!(list.total_additions, staged_counts.0 + unstaged_counts.0);

    // The file tree keeps one node for the partially staged file with both marks.
    let tree = repository
        .tree(&comparison, &ReadOptions::default(), TreeOptions::default())
        .unwrap();
    let node = tree
        .roots
        .iter()
        .find(|node| node.path.display() == "a.txt")
        .expect("a.txt node");
    assert_eq!(node.kind, NodeKind::File);
    let mark = node.mark.clone().expect("change mark");
    assert!(mark.staged.is_some());
    assert!(mark.unstaged.is_some());
    assert!(mark.is_changed());
}

#[test]
fn staged_and_unstaged_views_only_show_their_own_rows() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit_all("initial");
    repo.write("a.txt", "one\ntwo\n");
    repo.run(&["add", "a.txt"]);
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.write("untracked.txt", "new\n");

    let repository = repo.open();

    let staged = repository
        .changes(&repository.open_staged().unwrap(), &Default::default())
        .unwrap();
    assert!(
        staged
            .changes
            .iter()
            .all(|change| change.row == ChangeRow::Staged)
    );

    let unstaged = repository
        .changes(&repository.open_unstaged().unwrap(), &Default::default())
        .unwrap();
    assert!(
        unstaged
            .changes
            .iter()
            .all(|change| change.row == ChangeRow::Unstaged)
    );

    let untracked = repository
        .changes(&repository.open_untracked().unwrap(), &Default::default())
        .unwrap();
    assert_eq!(untracked.changes.len(), 1);
    assert_eq!(untracked.changes[0].status, ChangeStatus::Untracked);
    // Not in the index, so the row draws the same empty check as an
    // unstaged row. The row itself stays `Single`: its comparison is
    // empty-to-disk, not index-to-disk.
    assert_eq!(untracked.changes[0].row, ChangeRow::Single);
    assert_eq!(untracked.changes[0].stage_check, Some(false));
    assert_eq!(untracked.changes[0].additions, 1);

    // The Working Tree view draws the untracked row in the same column.
    let working = repository
        .changes(
            &repository.open_working_tree().unwrap(),
            &Default::default(),
        )
        .unwrap();
    let untracked = change(&working, "untracked.txt", ChangeRow::Single);
    assert_eq!(untracked.status, ChangeStatus::Untracked);
    assert_eq!(untracked.stage_check, Some(false));
}

#[test]
fn untracked_line_counts_match_git_after_adding() {
    let repo = TestRepo::new();
    repo.write("keep.txt", "keep\n");
    repo.commit_all("initial");
    repo.write("untracked.txt", "a\nb\nc");
    repo.write("empty.txt", "");

    let repository = repo.open();
    let list = repository
        .changes(&repository.open_untracked().unwrap(), &Default::default())
        .unwrap();
    let untracked = change(&list, "untracked.txt", ChangeRow::Single);
    let empty = change(&list, "empty.txt", ChangeRow::Single);
    assert_eq!(untracked.additions, 3);
    assert_eq!(empty.additions, 0);

    // Git's own count once the files are staged.
    repo.run(&["add", "untracked.txt", "empty.txt"]);
    let expected = numstat(&repository, true);
    assert_eq!(
        (untracked.additions, untracked.deletions),
        expected.get("untracked.txt").copied().unwrap()
    );
    assert_eq!(
        (empty.additions, empty.deletions),
        expected.get("empty.txt").copied().unwrap_or((0, 0))
    );
}

#[test]
fn commit_comparison_reports_add_delete_rename_and_binary() {
    let repo = TestRepo::new();
    repo.write("keep.txt", "keep\n");
    repo.write("delete.txt", "a\nb\nc\n");
    repo.write("old.txt", "x\ny\nz\n");
    repo.commit_all("initial");
    let base = repo.head();

    repo.run(&["mv", "old.txt", "new.txt"]);
    repo.write("new.txt", "x\ny\nz\nw\n");
    repo.write("added.txt", "one\ntwo\n");
    repo.write("binary.bin", [0u8, 1, 2, 3]);
    repo.remove("delete.txt");
    repo.commit_all("changes");
    let tip = repo.head();

    let repository = repo.open();
    let comparison = repository.open_commit(repo.oid(&tip)).unwrap();
    let list = repository
        .changes(&comparison, &Default::default())
        .unwrap();

    let added = change(&list, "added.txt", ChangeRow::Single);
    assert_eq!(added.status, ChangeStatus::Added);
    assert_eq!(added.old_path, None);
    assert_eq!((added.additions, added.deletions), (2, 0));

    let deleted = change(&list, "delete.txt", ChangeRow::Single);
    assert_eq!(deleted.status, ChangeStatus::Deleted);
    assert_eq!(deleted.new_path, None);
    assert_eq!((deleted.additions, deleted.deletions), (0, 3));

    let renamed = change(&list, "new.txt", ChangeRow::Single);
    assert_eq!(renamed.status, ChangeStatus::Renamed);
    assert_eq!(
        renamed.old_path.as_ref().map(|path| path.display()),
        Some("old.txt".to_owned())
    );
    assert_eq!((renamed.additions, renamed.deletions), (1, 0));

    let binary = change(&list, "binary.bin", ChangeRow::Single);
    assert!(binary.is_binary);
    assert_eq!((binary.additions, binary.deletions), (0, 0));

    let (expected_additions, expected_deletions) = range_numstat(&repository, &base, &tip);
    assert_eq!(list.total_additions, expected_additions);
    assert_eq!(list.total_deletions, expected_deletions);
    assert!(!list.has_conflicts);
}

#[test]
fn working_rename_is_reported_with_original_path() {
    let repo = TestRepo::new();
    repo.write("old.txt", "a\nb\n");
    repo.commit_all("initial");
    repo.run(&["mv", "old.txt", "new.txt"]);

    let repository = repo.open();
    let list = repository
        .changes(
            &repository.open_working_tree().unwrap(),
            &Default::default(),
        )
        .unwrap();
    let renamed = list
        .changes
        .iter()
        .find(|change| change.status == ChangeStatus::Renamed)
        .expect("rename row");
    assert_eq!(
        renamed.old_path.as_ref().map(|p| p.display()),
        Some("old.txt".to_owned())
    );
    assert_eq!(
        renamed.new_path.as_ref().map(|p| p.display()),
        Some("new.txt".to_owned())
    );
    assert_eq!(renamed.stage_check, Some(true));
}

#[test]
fn tree_propagates_marks_and_includes_deleted_paths() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", "one\n");
    repo.write("src/deep/b.txt", "two\n");
    repo.write("docs/readme.md", "readme\n");
    repo.write(".gitignore", "ignored/\n");
    repo.commit_all("initial");

    repo.write("src/a.txt", "one\nchanged\n");
    repo.run(&["add", "src/a.txt"]);
    repo.write("src/deep/b.txt", "two\nchanged\n");
    repo.remove("docs/readme.md");
    repo.write("ignored/secret.txt", "secret\n");
    repo.write("src/new.txt", "new\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let list = repository
        .changes(&comparison, &Default::default())
        .unwrap();

    let tree = repository
        .tree(&comparison, &ReadOptions::default(), TreeOptions::default())
        .unwrap();
    assert!(
        tree.roots.iter().all(|node| node.name != "ignored"),
        "ignored files are excluded"
    );

    let src = tree
        .roots
        .iter()
        .find(|node| node.name == "src")
        .expect("src directory");
    assert_eq!(src.kind, NodeKind::Directory);
    let src_mark = src.mark.clone().expect("directory mark");
    assert!(src_mark.is_changed(), "marks propagate to parents");

    let docs = tree
        .roots
        .iter()
        .find(|node| node.name == "docs")
        .expect("docs directory");
    assert!(
        docs.mark.as_ref().is_some_and(|mark| mark.is_changed()),
        "a deleted file marks its parent"
    );
    let deleted = docs
        .children
        .iter()
        .find(|node| node.name == "readme.md")
        .expect("deleted file is completed in the tree");
    let deleted_mark = deleted.mark.as_ref().expect("deleted mark");
    assert_eq!(deleted_mark.unstaged, Some(ChangeStatus::Deleted));

    // Untracked but not ignored files are part of the working tree.
    let all = repository
        .all_files(gitto_core::ResolvedEnd::Worktree)
        .unwrap();
    let paths: Vec<String> = all.iter().map(|entry| entry.path.display()).collect();
    assert!(paths.contains(&"src/new.txt".to_owned()));
    assert!(!paths.contains(&"ignored/secret.txt".to_owned()));
    assert!(!paths.contains(&"docs/readme.md".to_owned()));

    // Changed-only trees hide unmodified files.
    let changed_only = repository
        .tree(
            &comparison,
            &ReadOptions::default(),
            TreeOptions {
                include_unmodified: false,
            },
        )
        .unwrap();
    assert!(changed_only.file_count < tree.file_count);
    assert!(!list.has_conflicts);
}

#[test]
fn refreshing_a_tree_reuses_only_unchanged_roots() {
    let repo = TestRepo::new();
    repo.write("src/deep/a", "one");
    repo.write("docs/b", "two");
    repo.commit_all("base");
    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let mut session = repository.read_session();
    let mut refresh = || {
        let changes = repository
            .changes(&comparison, &ReadOptions::default())
            .unwrap();
        let files = repository.all_files(comparison.new).unwrap();
        let expected =
            gitto_core::FileTree::from_entries(files.clone(), &changes, TreeOptions::default());
        let actual = session.refresh_tree(files, &changes);
        assert_eq!(actual.file_count, expected.file_count);
        assert!(actual.roots().eq(&expected.roots));
        actual
    };
    let initial = refresh();
    repo.write("src/deep/a", "changed");
    let changed = refresh();
    assert!(std::ptr::eq(
        initial.roots().next().unwrap(),
        changed.roots().next().unwrap()
    ));
    assert!(!std::ptr::eq(
        initial.roots().last().unwrap(),
        changed.roots().last().unwrap()
    ));
    repo.write("src/deep/a", "more\nlines");
    let saved = refresh();
    assert!(std::ptr::eq(
        changed.roots().last().unwrap(),
        saved.roots().last().unwrap()
    ));
    repo.remove("docs/b");
    repo.write("src/new", "new");
    repo.write("top", "new");
    refresh();
}
