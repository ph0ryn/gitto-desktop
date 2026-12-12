mod support;

use std::fs;
use std::path::{Path, PathBuf};

use gitto_core::browse::diff::{DiffOptions, line_diff};
use gitto_core::{
    ReadLimits, ReadOptions, Repository, ResolvedEnd, SearchPattern, SearchRequest, SearchScope,
    TreeOptions,
};
use support::TestRepo;

fn run_all_reads(repository: &Repository) {
    let options = ReadOptions::default();
    let limits = ReadLimits::default();

    let working = repository.open_working_tree().unwrap();
    let staged = repository.open_staged().unwrap();
    let unstaged = repository.open_unstaged().unwrap();
    let untracked = repository.open_untracked().unwrap();
    for comparison in [&working, &staged, &unstaged, &untracked] {
        let list = repository.changes(comparison, &options).unwrap();
        let _ = repository
            .tree(comparison, &options, TreeOptions::default())
            .unwrap();
        for change in &list.changes {
            let versions = repository.change_versions(comparison, change).unwrap();
            let view = repository.file_view(&versions.pair, &limits).unwrap();
            let _ = line_diff(&view.old, &view.new, DiffOptions::default());
            let _ = repository.read_stamp(&versions.pair, &limits).unwrap();
        }
        for end in [comparison.old, comparison.new] {
            let _ = repository.all_files(end).unwrap();
        }
    }

    let head = repository
        .resolve_endpoint(&gitto_core::Endpoint::Head)
        .unwrap();
    let ResolvedEnd::Commit(commit) = head else {
        panic!("HEAD should resolve to a commit");
    };
    let commit_comparison = repository.open_commit(commit).unwrap();
    let commit_changes = repository.changes(&commit_comparison, &options).unwrap();
    let _ = repository
        .tree(&commit_comparison, &options, TreeOptions::default())
        .unwrap();
    for change in &commit_changes.changes {
        let versions = repository
            .change_versions(&commit_comparison, change)
            .unwrap();
        let view = repository.file_view(&versions.pair, &limits).unwrap();
        let _ = line_diff(&view.old, &view.new, DiffOptions::default());
    }

    let _ = repository
        .search(
            &SearchRequest {
                scope: SearchScope::Worktree,
                pattern: SearchPattern::Literal("needle".to_owned()),
                case_sensitive: true,
                limit: 100,
            },
            &options,
        )
        .unwrap();
    let _ = repository
        .search(
            &SearchRequest {
                scope: SearchScope::Revision(commit),
                pattern: SearchPattern::Literal("needle".to_owned()),
                case_sensitive: true,
                limit: 100,
            },
            &options,
        )
        .unwrap();
    let _ = repository
        .history(&gitto_core::HistoryRequest::default(), &options)
        .unwrap();
}

fn write_script(directory: &Path, name: &str, marker: &Path) -> PathBuf {
    let script = directory.join(name);
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\ncat \"$@\" 2>/dev/null\nexit 0\n",
            marker.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

#[test]
fn reads_do_not_change_the_index_or_refs() {
    let repo = TestRepo::new();
    repo.write("tracked.txt", "one\ntwo\n");
    repo.write("delete-me.txt", "delete\n");
    repo.write("binary.bin", [0u8, 1, 2, 3]);
    repo.commit_all("initial");
    repo.write("tracked.txt", "one\ntwo\nthree\n");
    repo.run(&["add", "tracked.txt"]);
    repo.write("tracked.txt", "one\ntwo\nthree\nfour\n");
    repo.write("untracked.txt", "untracked\nneedle\n");

    let before = repo.snapshot();
    let repository = repo.open();
    run_all_reads(&repository);
    let after = repo.snapshot();
    assert_eq!(before, after, "reading must not touch index or refs");
}

#[test]
fn external_diff_textconv_and_fsmonitor_are_not_run() {
    let repo = TestRepo::new();
    repo.write("tracked.txt", "one\nneedle\n");
    repo.write("other.txt", "other\n");
    repo.commit_all("initial");
    repo.write("tracked.txt", "one\nneedle\nchanged\n");
    repo.run(&["add", "tracked.txt"]);
    repo.write("tracked.txt", "one\nneedle\nchanged\nagain\n");

    let scripts = tempfile::tempdir().unwrap();
    let diff_marker = scripts.path().join("diff-ran");
    let textconv_marker = scripts.path().join("textconv-ran");
    let fsmonitor_marker = scripts.path().join("fsmonitor-ran");
    let diff_script = write_script(scripts.path(), "external-diff.sh", &diff_marker);
    let textconv_script = write_script(scripts.path(), "textconv.sh", &textconv_marker);
    let fsmonitor_script = write_script(scripts.path(), "fsmonitor.sh", &fsmonitor_marker);

    repo.write(".gitattributes", "*.txt diff=texconv\n");
    repo.run(&["add", ".gitattributes"]);
    repo.run(&["commit", "-q", "-m", "attributes"]);

    // Configure the hooks after the fixture's own Git calls so the marker
    // files can only be produced by reads.
    repo.config("diff.external", diff_script.to_str().unwrap());
    repo.config("diff.texconv.textconv", textconv_script.to_str().unwrap());
    repo.config("core.fsmonitor", fsmonitor_script.to_str().unwrap());

    run_all_reads(&repo.open());

    assert!(!diff_marker.exists(), "external diff must not run");
    assert!(!textconv_marker.exists(), "textconv must not run");
    assert!(!fsmonitor_marker.exists(), "fsmonitor hook must not run");
}

#[test]
fn symlinks_never_expose_outside_contents() {
    let outside = support::outside_dir();
    fs::write(outside.path().join("secret.txt"), "outside needle secret\n").unwrap();
    fs::create_dir(outside.path().join("tree")).unwrap();
    fs::write(
        outside.path().join("tree/inner.txt"),
        "outside needle inner\n",
    )
    .unwrap();

    let repo = TestRepo::new();
    repo.write("inside.txt", "inside\n");
    repo.commit_all("initial");
    #[cfg(unix)]
    {
        repo.symlink("file-link.txt", &outside.path().join("secret.txt"));
        repo.symlink("dir-link", &outside.path().join("tree"));
    }
    repo.run(&["add", "-A"]);
    repo.run(&["commit", "-q", "-m", "links"]);

    let repository = repo.open();
    let results = repository
        .search(
            &SearchRequest {
                scope: SearchScope::Worktree,
                pattern: SearchPattern::Literal("needle".to_owned()),
                case_sensitive: true,
                limit: 100,
            },
            &ReadOptions::default(),
        )
        .unwrap();
    assert!(
        results.hits.is_empty(),
        "search must not follow links outside the root: {:?}",
        results.hits
    );

    let file_link = repository
        .read_side(
            &gitto_core::VersionRef::Worktree {
                path: gitto_core::RepoPath::parse(b"file-link.txt").unwrap(),
            },
            &ReadLimits::default(),
        )
        .unwrap();
    assert_eq!(file_link.mode, gitto_core::FileMode::Symlink);
    assert!(
        !matches!(&file_link.state, gitto_core::ContentState::Text { bytes } if bytes.windows(11).any(|w| w == b"outside nee")),
        "the link target is not read"
    );

    let error = repository
        .read_side(
            &gitto_core::VersionRef::Worktree {
                path: gitto_core::RepoPath::parse(b"dir-link/inner.txt").unwrap(),
            },
            &ReadLimits::default(),
        )
        .unwrap_err();
    assert!(matches!(error, gitto_core::ContentError::OutsideRoot));
}

#[test]
fn read_stamp_does_not_touch_the_worktree() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");
    repo.write("f.txt", "one\ntwo\n");

    let bytes = fs::read(repo.path().join("f.txt")).unwrap();
    let modified = fs::metadata(repo.path().join("f.txt"))
        .unwrap()
        .modified()
        .unwrap();

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let path = gitto_core::RepoPath::parse(b"f.txt").unwrap();
    let versions = repository.path_versions(&comparison, &path).unwrap();
    let _ = repository
        .read_stamp(&versions.pair, &ReadLimits::default())
        .unwrap();

    assert_eq!(fs::read(repo.path().join("f.txt")).unwrap(), bytes);
    assert_eq!(
        fs::metadata(repo.path().join("f.txt"))
            .unwrap()
            .modified()
            .unwrap(),
        modified
    );
}
