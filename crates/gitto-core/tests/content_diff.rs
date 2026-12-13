mod support;

use std::path::Path;

use gitto_core::browse::content::{ContentState, FileMode, SideContent};
use gitto_core::browse::diff::{DiffOptions, DiffOutcome, LineKind, NonTextReason, line_diff};
use gitto_core::browse::version::VersionRef;
use gitto_core::{
    Config, DEFAULT_BINARY_PROBE, DEFAULT_MAX_RAW_BYTES, DEFAULT_MAX_TEXT_BYTES, DiffSide,
    ReadFailure, ReadLimits, ResolvedEnd, TreeOptions,
};
use support::TestRepo;

fn worktree_side(path: &str, bytes: &[u8]) -> SideContent {
    SideContent {
        version: VersionRef::Worktree {
            path: gitto_core::RepoPath::parse(path.as_bytes()).unwrap(),
        },
        mode: FileMode::Regular,
        state: ContentState::Text {
            bytes: bytes.to_vec(),
        },
    }
}

fn text_diff(old: &SideContent, new: &SideContent) -> gitto_core::LineDiff {
    match line_diff(old, new, DiffOptions::default()) {
        DiffOutcome::Text(diff) => diff,
        other => panic!("expected a text diff, got {other:?}"),
    }
}

#[test]
fn deleted_lines_map_to_the_old_side_and_added_lines_to_the_new_side() {
    let repo = TestRepo::new();
    repo.write("f.txt", "a\nb\nc\nd\n");
    repo.commit_all("initial");
    repo.write("f.txt", "a\nB\nc\nd\ne\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let path = gitto_core::RepoPath::parse(b"f.txt").unwrap();
    let versions = repository.path_versions(&comparison, &path).unwrap();
    let view = repository
        .file_view(&versions.pair, &ReadLimits::default())
        .unwrap();
    let diff = text_diff(&view.old, &view.new);

    let deleted: Vec<_> = diff
        .lines()
        .iter()
        .filter(|line| line.kind == LineKind::Deleted)
        .collect();
    let added: Vec<_> = diff
        .lines()
        .iter()
        .filter(|line| line.kind == LineKind::Added)
        .collect();
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].old_line, Some(2));
    assert_eq!(deleted[0].new_line, None);
    assert_eq!(deleted[0].text, b"b");
    assert_eq!(added.len(), 2);
    assert_eq!(added[0].new_line, Some(2));
    assert_eq!(added[0].old_line, None);
    assert_eq!(added[0].text, b"B");
    assert_eq!(added[1].new_line, Some(5));
    assert_eq!(added[1].text, b"e");

    // Counts agree with the system Git numbers for the same working change.
    let numstat = repo.run(&["diff", "--numstat"]);
    let mut fields = numstat.split_whitespace();
    assert_eq!(
        diff.additions,
        fields.next().unwrap().parse::<u32>().unwrap()
    );
    assert_eq!(
        diff.deletions,
        fields.next().unwrap().parse::<u32>().unwrap()
    );
    assert_eq!(
        diff.old_path.as_ref().map(|p| p.display()),
        Some("f.txt".to_owned())
    );
    assert_eq!(
        diff.new_path.as_ref().map(|p| p.display()),
        Some("f.txt".to_owned())
    );
}

#[test]
fn rename_uses_each_versions_path() {
    let repo = TestRepo::new();
    repo.write("old.txt", "a\nb\nc\n");
    repo.commit_all("initial");
    repo.run(&["mv", "old.txt", "new.txt"]);
    repo.write("new.txt", "a\nB\nc\n");
    repo.commit_all("renamed");
    let head = repo.oid("HEAD");

    let repository = repo.open();
    let comparison = repository.open_commit(head).unwrap();
    let list = repository
        .changes(&comparison, &Default::default())
        .unwrap();
    let renamed = list
        .changes
        .iter()
        .find(|change| change.status == gitto_core::ChangeStatus::Renamed)
        .expect("rename row");
    let versions = repository.change_versions(&comparison, renamed).unwrap();
    assert!(matches!(
        versions.pair.old,
        VersionRef::Commit { ref path, .. } if path.display() == "old.txt"
    ));
    assert!(matches!(
        versions.pair.new,
        VersionRef::Commit { ref path, .. } if path.display() == "new.txt"
    ));

    let view = repository
        .file_view(&versions.pair, &ReadLimits::default())
        .unwrap();
    let diff = text_diff(&view.old, &view.new);
    assert_eq!(
        diff.old_path.as_ref().map(|p| p.display()),
        Some("old.txt".to_owned())
    );
    assert_eq!(
        diff.new_path.as_ref().map(|p| p.display()),
        Some("new.txt".to_owned())
    );
    assert_eq!(diff.deletions, 1);
    assert_eq!(diff.additions, 1);
}

#[test]
fn missing_final_newline_is_a_change() {
    let repo = TestRepo::new();
    repo.write("f.txt", "a\nb");
    repo.commit_all("initial");
    repo.write("f.txt", "a\nb\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let path = gitto_core::RepoPath::parse(b"f.txt").unwrap();
    let versions = repository.path_versions(&comparison, &path).unwrap();
    let view = repository
        .file_view(&versions.pair, &ReadLimits::default())
        .unwrap();
    let diff = text_diff(&view.old, &view.new);
    assert_eq!(diff.deletions, 1);
    assert_eq!(diff.additions, 1);
    let deleted = diff
        .lines()
        .iter()
        .find(|line| line.kind == LineKind::Deleted)
        .expect("deleted line");
    assert!(deleted.no_trailing_newline);
    let added = diff
        .lines()
        .iter()
        .find(|line| line.kind == LineKind::Added)
        .expect("added line");
    assert!(!added.no_trailing_newline);
}

#[test]
fn crlf_content_keeps_carriage_returns() {
    let repo = TestRepo::new();
    repo.write("f.txt", b"a\r\nb\r\nc\r\n");
    repo.commit_all("initial");
    repo.write("f.txt", b"a\r\nB\r\nc\r\n");

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let path = gitto_core::RepoPath::parse(b"f.txt").unwrap();
    let versions = repository.path_versions(&comparison, &path).unwrap();
    let view = repository
        .file_view(&versions.pair, &ReadLimits::default())
        .unwrap();
    let diff = text_diff(&view.old, &view.new);
    let deleted = diff
        .lines()
        .iter()
        .find(|line| line.kind == LineKind::Deleted)
        .unwrap();
    assert_eq!(deleted.text, b"b\r");
    assert_eq!(diff.additions, 1);
    assert_eq!(diff.deletions, 1);
}

#[test]
fn size_limits_binary_and_unreadable_are_distinguished() {
    let repo = TestRepo::new();
    repo.write("big.txt", "0123456789\n");
    repo.write("image.bin", [0u8, 1, 2, 3, 4, 5]);
    repo.write("empty.txt", "");
    repo.commit_all("initial");

    let repository = repo.open();
    let limits = ReadLimits {
        max_text_bytes: 4,
        max_raw_bytes: 16,
        binary_probe: 8000,
    };
    let big = repository
        .read_side(
            &VersionRef::Worktree {
                path: gitto_core::RepoPath::parse(b"big.txt").unwrap(),
            },
            &limits,
        )
        .unwrap();
    assert!(matches!(
        big.state,
        ContentState::TooLarge { text: true, .. }
    ));

    let image = repository
        .read_side(
            &VersionRef::Worktree {
                path: gitto_core::RepoPath::parse(b"image.bin").unwrap(),
            },
            &limits,
        )
        .unwrap();
    match &image.state {
        ContentState::Binary { size, head, full } => {
            assert_eq!(*size, 6);
            assert_eq!(head, &[0u8, 1, 2, 3, 4, 5]);
            assert_eq!(full.as_deref(), Some(&[0u8, 1, 2, 3, 4, 5][..]));
        }
        other => panic!("expected binary, got {other:?}"),
    }

    let empty = repository
        .read_side(
            &VersionRef::Worktree {
                path: gitto_core::RepoPath::parse(b"empty.txt").unwrap(),
            },
            &limits,
        )
        .unwrap();
    assert_eq!(empty.state, ContentState::Text { bytes: Vec::new() });

    // A missing object is a failure, never an empty file.
    let blob = repo.run(&["rev-parse", "HEAD:image.bin"]).trim().to_owned();
    let object_path = Path::new(repo.path())
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    std::fs::remove_file(&object_path).expect("remove loose object");
    let missing = repository
        .read_side(
            &VersionRef::Commit {
                commit: repo.oid("HEAD"),
                path: gitto_core::RepoPath::parse(b"image.bin").unwrap(),
            },
            &limits,
        )
        .unwrap();
    assert!(matches!(
        missing.state,
        ContentState::Unreadable {
            failure: ReadFailure::ObjectMissing
        }
    ));

    let outcome = line_diff(
        &worktree_side("a.txt", b"x\n"),
        &big,
        DiffOptions::default(),
    );
    assert!(matches!(
        outcome,
        DiffOutcome::NotText {
            reason: NonTextReason::TooLarge {
                side: DiffSide::New,
                ..
            }
        }
    ));
    let outcome = line_diff(
        &image,
        &worktree_side("a.txt", b"x\n"),
        DiffOptions::default(),
    );
    assert!(matches!(
        outcome,
        DiffOutcome::NotText {
            reason: NonTextReason::Binary {
                side: DiffSide::Old
            }
        }
    ));
    let outcome = line_diff(
        &missing,
        &worktree_side("a.txt", b"x\n"),
        DiffOptions::default(),
    );
    assert!(matches!(
        outcome,
        DiffOutcome::Unavailable {
            side: DiffSide::Old,
            failure: ReadFailure::ObjectMissing
        }
    ));
}

#[test]
fn image_bytes_are_returned_for_display() {
    let repo = TestRepo::new();
    let png = [
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52,
    ];
    repo.write("pixel.png", png);
    repo.commit_all("png");

    let repository = repo.open();
    let side = repository
        .read_side(
            &VersionRef::Commit {
                commit: repo.oid("HEAD"),
                path: gitto_core::RepoPath::parse(b"pixel.png").unwrap(),
            },
            &Config::default().limits,
        )
        .unwrap();
    match side.state {
        ContentState::Binary { full, .. } => assert_eq!(full.as_deref(), Some(&png[..])),
        other => panic!("expected binary image bytes, got {other:?}"),
    }
}

#[test]
fn symlinks_and_submodules_are_not_followed() {
    let repo = TestRepo::new();
    repo.write("target.txt", "target contents\n");
    repo.commit_all("target");
    #[cfg(unix)]
    {
        repo.symlink("link.txt", Path::new("target.txt"));
        repo.run(&["add", "link.txt"]);
        repo.commit_all("symlink");
    }

    let sub = TestRepo::new();
    sub.write("in-sub.txt", "sub\n");
    sub.commit_all("sub");
    let sub_commit = sub.oid("HEAD");
    repo.run(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{},sub", sub_commit.to_hex()),
    ]);
    repo.run(&["commit", "-q", "-m", "gitlink"]);
    let head = repo.oid("HEAD");

    let repository = repo.open();
    let limits = ReadLimits::default();
    #[cfg(unix)]
    {
        let link = repository
            .read_side(
                &VersionRef::Commit {
                    commit: head,
                    path: gitto_core::RepoPath::parse(b"link.txt").unwrap(),
                },
                &limits,
            )
            .unwrap();
        assert_eq!(link.mode, FileMode::Symlink);
        assert_eq!(
            link.state,
            ContentState::Symlink {
                target: b"target.txt".to_vec()
            }
        );
    }

    let gitlink = repository
        .read_side(
            &VersionRef::Commit {
                commit: head,
                path: gitto_core::RepoPath::parse(b"sub").unwrap(),
            },
            &limits,
        )
        .unwrap();
    assert_eq!(gitlink.mode, FileMode::Submodule);
    assert_eq!(
        gitlink.state,
        ContentState::Submodule { commit: sub_commit }
    );

    let tree = repository
        .tree(
            &repository.open_commit(head).unwrap(),
            &Default::default(),
            TreeOptions::default(),
        )
        .unwrap();
    let nodes = flatten(&tree.roots);
    let sub_node = nodes
        .iter()
        .find(|node| node.path.display() == "sub")
        .expect("submodule node");
    assert_eq!(sub_node.kind, gitto_core::NodeKind::Submodule);
}

fn flatten(nodes: &[gitto_core::TreeNode]) -> Vec<gitto_core::TreeNode> {
    let mut result = Vec::new();
    for node in nodes {
        result.push(node.clone());
        result.extend(flatten(&node.children));
    }
    result
}

#[test]
fn context_expansion_rebuilds_hunks_without_reading_again() {
    let old: String = (1..=20).map(|line| format!("line {line}\n")).collect();
    let mut new = old.clone();
    new = new.replace("line 2\n", "LINE 2\n");
    new = new.replace("line 18\n", "LINE 18\n");

    let diff = text_diff(
        &worktree_side("f.txt", old.as_bytes()),
        &worktree_side("f.txt", new.as_bytes()),
    );
    let small = diff.with_context(0);
    assert_eq!(small.hunks.len(), 2);
    let large = diff.with_context(10);
    assert_eq!(large.hunks.len(), 1);
    assert_eq!(large.additions, 2);
    assert_eq!(large.deletions, 2);
    assert_eq!(diff.old_line_count, 20);
    assert_eq!(diff.new_line_count, 20);
}

#[test]
fn split_rows_pair_deleted_and_added_lines() {
    let diff = text_diff(
        &worktree_side("f.txt", b"a\nb\nc\n"),
        &worktree_side("f.txt", b"a\nX\nc\n"),
    );
    let rows: Vec<_> = diff.rows().collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].old.as_ref().unwrap().text, b"b");
    assert_eq!(rows[1].new.as_ref().unwrap().text, b"X");
    assert!(rows[0].old.is_some() && rows[0].new.is_some());
}

#[test]
fn diff_counts_match_git_numstat_for_representative_cases() {
    let repo = TestRepo::new();
    let cases: Vec<(&str, &[u8], &[u8])> = vec![
        ("modify.txt", b"a\nb\nc\n", b"a\nB\nc\n"),
        ("insert.txt", b"a\nb\n", b"a\nx\ny\nb\n"),
        ("delete.txt", b"a\nb\nc\n", b"a\nc\n"),
        (
            "mixed.txt",
            b"one\ntwo\nthree\nfour\n",
            b"ONE\ntwo\nfour\nfive\nsix\n",
        ),
        ("no-eol-old.txt", b"a\nb", b"a\nb\n"),
        ("crlf.txt", b"a\r\nb\r\n", b"a\r\nB\r\n"),
        (
            "japanese.txt",
            "一\n二\n三\n".as_bytes(),
            "一\n二\n三\n四\n".as_bytes(),
        ),
    ];
    for (name, old, _) in &cases {
        repo.write(name, old);
    }
    repo.commit_all("initial");
    for (name, _, new) in &cases {
        repo.write(name, new);
    }

    let repository = repo.open();
    let comparison = repository.open_working_tree().unwrap();
    let expected = repo.run(&["diff", "--numstat"]);
    let mut expected_map = std::collections::BTreeMap::new();
    for line in expected.lines() {
        let mut fields = line.split('\t');
        let additions = fields.next().unwrap().parse::<u32>().unwrap();
        let deletions = fields.next().unwrap().parse::<u32>().unwrap();
        let path = fields.next().unwrap().to_owned();
        expected_map.insert(path, (additions, deletions));
    }

    for (name, _, _) in &cases {
        let path = gitto_core::RepoPath::parse(name.as_bytes()).unwrap();
        let versions = repository.path_versions(&comparison, &path).unwrap();
        let view = repository
            .file_view(&versions.pair, &ReadLimits::default())
            .unwrap();
        let diff = text_diff(&view.old, &view.new);
        let expected = expected_map.get(*name).copied().unwrap();
        assert_eq!(
            (diff.additions, diff.deletions),
            expected,
            "diff counts differ from git numstat for {name}"
        );
    }
}

#[cfg(unix)]
#[test]
fn worktree_reads_stay_inside_the_root() {
    let outside = support::outside_dir();
    std::fs::write(outside.path().join("secret.txt"), "outside secret\n").unwrap();
    let repo = TestRepo::new();
    repo.write("inside.txt", "inside\n");
    repo.commit_all("initial");
    repo.symlink("escape", outside.path());

    let repository = repo.open();
    let error = repository
        .read_side(
            &VersionRef::Worktree {
                path: gitto_core::RepoPath::parse(b"escape/secret.txt").unwrap(),
            },
            &ReadLimits::default(),
        )
        .unwrap_err();
    assert!(
        matches!(error, gitto_core::ContentError::OutsideRoot),
        "got {error:?}"
    );

    let escape = repository
        .read_side(
            &VersionRef::Worktree {
                path: gitto_core::RepoPath::parse(b"escape").unwrap(),
            },
            &ReadLimits::default(),
        )
        .unwrap();
    assert_eq!(escape.mode, FileMode::Symlink);
    assert_eq!(
        escape.state,
        ContentState::Symlink {
            target: outside.path().as_os_str().as_encoded_bytes().to_vec()
        }
    );
}

#[test]
fn empty_and_absent_are_distinct() {
    let repo = TestRepo::new();
    repo.write("empty.txt", "");
    repo.commit_all("initial");
    let head = repo.oid("HEAD");
    let repository = repo.open();
    let limits = ReadLimits::default();

    let empty = repository
        .read_side(
            &VersionRef::Commit {
                commit: head,
                path: gitto_core::RepoPath::parse(b"empty.txt").unwrap(),
            },
            &limits,
        )
        .unwrap();
    assert_eq!(empty.state, ContentState::Text { bytes: Vec::new() });

    let absent = repository
        .read_side(
            &VersionRef::Commit {
                commit: head,
                path: gitto_core::RepoPath::parse(b"missing.txt").unwrap(),
            },
            &limits,
        )
        .unwrap();
    assert_eq!(absent.state, ContentState::Absent);

    let empty_commit = ResolvedEnd::Commit(head);
    let files = repository.all_files(empty_commit).unwrap();
    assert_eq!(files.len(), 1);
}

#[test]
fn batched_views_match_single_views_across_kinds_and_limit_bands() {
    let repo = TestRepo::new();
    repo.write("text.txt", "one\ntwo\n");
    repo.write("bin.dat", [0u8, 1, 2, 3]);
    repo.write("bigtext.txt", "0123456789abcdef");
    repo.write("bigbin.dat", [0u8; 30]);
    repo.commit_all("initial");
    repo.write("text.txt", "one\nTWO\n");
    repo.write("bin.dat", [0u8, 9, 9]);
    #[cfg(unix)]
    repo.symlink("link", Path::new("text.txt"));
    repo.commit_all("second");

    let repository = repo.open();
    let paths = ["text.txt", "bin.dat", "bigtext.txt", "bigbin.dat"];
    let mut pairs: Vec<gitto_core::VersionPair> = paths
        .iter()
        .map(|path| gitto_core::VersionPair {
            old: VersionRef::Commit {
                commit: repo.oid("HEAD^"),
                path: gitto_core::RepoPath::parse(path.as_bytes()).unwrap(),
            },
            new: VersionRef::Commit {
                commit: repo.oid("HEAD"),
                path: gitto_core::RepoPath::parse(path.as_bytes()).unwrap(),
            },
        })
        .collect();
    pairs.push(gitto_core::VersionPair {
        old: VersionRef::Commit {
            commit: repo.oid("HEAD^"),
            path: gitto_core::RepoPath::parse(b"text.txt").unwrap(),
        },
        new: VersionRef::Worktree {
            path: gitto_core::RepoPath::parse(b"text.txt").unwrap(),
        },
    });
    pairs.push(gitto_core::VersionPair {
        old: VersionRef::Empty {
            path: gitto_core::RepoPath::parse(b"absent.txt").unwrap(),
        },
        new: VersionRef::Commit {
            commit: repo.oid("HEAD"),
            path: gitto_core::RepoPath::parse(b"absent.txt").unwrap(),
        },
    });
    #[cfg(unix)]
    pairs.push(gitto_core::VersionPair {
        old: VersionRef::Empty {
            path: gitto_core::RepoPath::parse(b"link").unwrap(),
        },
        new: VersionRef::Commit {
            commit: repo.oid("HEAD"),
            path: gitto_core::RepoPath::parse(b"link").unwrap(),
        },
    });
    // Default limits and a tight limit set forcing every size band.
    for limits in [
        ReadLimits::default(),
        ReadLimits {
            max_text_bytes: 10,
            max_raw_bytes: 20,
            binary_probe: 4,
        },
    ] {
        let singles: Vec<_> = pairs
            .iter()
            .map(|pair| repository.file_view(pair, &limits).unwrap())
            .collect();
        let batched: Vec<_> = repository
            .file_views(&pairs, &limits)
            .into_iter()
            .map(|view| view.unwrap())
            .collect();
        assert_eq!(batched, singles, "batched views equal per-pair views");
        // A second pass reuses a fresh batch child over the same pairs.
        let again: Vec<_> = repository
            .file_views(&pairs, &limits)
            .into_iter()
            .map(|view| view.unwrap())
            .collect();
        assert_eq!(again, singles);
    }

    // A locally missing object is unreadable in batch reads too.
    let blob = repo.run(&["rev-parse", "HEAD:text.txt"]).trim().to_owned();
    let object_path = Path::new(repo.path())
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    std::fs::remove_file(&object_path).expect("remove loose object");
    let limits = ReadLimits::default();
    let pair = &pairs[0];
    let single = repository.file_view(pair, &limits).unwrap();
    let batched = repository.file_views(std::slice::from_ref(pair), &limits);
    let batched = batched.into_iter().next().unwrap().unwrap();
    assert_eq!(batched, single);
    assert!(matches!(
        batched.new.state,
        ContentState::Unreadable {
            failure: ReadFailure::ObjectMissing
        }
    ));
}

#[test]
fn default_limits_are_published() {
    assert_eq!(DEFAULT_MAX_TEXT_BYTES, 4 * 1024 * 1024);
    assert_eq!(DEFAULT_MAX_RAW_BYTES, 16 * 1024 * 1024);
    assert_eq!(DEFAULT_BINARY_PROBE, 8000);
    let limits = Config::default().limits;
    assert_eq!(limits.max_text_bytes, DEFAULT_MAX_TEXT_BYTES);
    assert_eq!(limits.max_raw_bytes, DEFAULT_MAX_RAW_BYTES);
    assert_eq!(limits.binary_probe, DEFAULT_BINARY_PROBE);
}

#[test]
fn repeated_blob_reads_respect_limits_and_local_availability() {
    let repo = TestRepo::new();
    repo.write("a", "some text");
    repo.commit_all("original");
    let first = repo.oid("HEAD");
    repo.run(&["mv", "a", "b"]);
    repo.commit_all("rename");
    let mut session = repo.open().read_session();
    let version = |commit, path| VersionRef::Commit {
        commit,
        path: gitto_core::RepoPath::parse(path).unwrap(),
    };
    let before = version(first, b"a");
    let after = version(repo.oid("HEAD"), b"b");
    let limits = ReadLimits::default();
    let old = session.read_side(&before, &limits).unwrap();
    assert_eq!(session.read_side(&after, &limits).unwrap().state, old.state);
    let small = ReadLimits {
        max_text_bytes: 2,
        ..limits.clone()
    };
    assert!(matches!(
        session.read_side(&after, &small).unwrap().state,
        ContentState::TooLarge { .. }
    ));
    let blob = repo.oid("HEAD:b").to_hex();
    std::fs::remove_file(
        repo.path()
            .join(".git/objects")
            .join(&blob[..2])
            .join(&blob[2..]),
    )
    .unwrap();
    assert!(matches!(
        session.read_side(&before, &limits).unwrap().state,
        ContentState::Unreadable {
            failure: ReadFailure::ObjectMissing
        }
    ));
}
