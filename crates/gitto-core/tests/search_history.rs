mod support;

use gitto_core::{
    Endpoint, HistoryRequest, ReadOptions, RepoPath, SearchPattern, SearchRequest, SearchScope,
};
use support::TestRepo;

fn request(scope: SearchScope, pattern: SearchPattern) -> SearchRequest {
    SearchRequest {
        scope,
        pattern,
        case_sensitive: true,
        limit: 100,
    }
}

#[test]
fn worktree_search_includes_tracked_and_non_ignored_untracked_files() {
    let repo = TestRepo::new();
    repo.write("tracked.txt", "needle\n");
    repo.write(".gitignore", "ignored/\n");
    repo.commit_all("initial");
    repo.write("untracked.txt", "needle\n");
    repo.write("ignored/secret.txt", "needle\n");

    let repository = repo.open();
    let options = ReadOptions::default();
    let worktree = repository
        .search(
            &request(
                SearchScope::Worktree,
                SearchPattern::Literal("needle".to_owned()),
            ),
            &options,
        )
        .unwrap();
    let paths: Vec<String> = worktree.hits.iter().map(|hit| hit.path.display()).collect();
    assert!(paths.contains(&"tracked.txt".to_owned()));
    assert!(paths.contains(&"untracked.txt".to_owned()));
    assert!(!paths.contains(&"ignored/secret.txt".to_owned()));
    assert!(!worktree.truncated);

    let head = repository.resolve_endpoint(&Endpoint::Head).unwrap();
    let gitto_core::ResolvedEnd::Commit(commit) = head else {
        panic!("HEAD should resolve to a commit");
    };
    let revision = repository
        .search(
            &request(
                SearchScope::Revision(commit),
                SearchPattern::Literal("needle".to_owned()),
            ),
            &options,
        )
        .unwrap();
    let paths: Vec<String> = revision.hits.iter().map(|hit| hit.path.display()).collect();
    assert_eq!(paths, vec!["tracked.txt".to_owned()]);
}

#[test]
fn japanese_body_and_line_numbers_match_git() {
    let repo = TestRepo::new();
    repo.write("jp.txt", "一行目\n本文はここ\n三行目\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let results = repository
        .search(
            &request(
                SearchScope::Worktree,
                SearchPattern::Literal("本文".to_owned()),
            ),
            &ReadOptions::default(),
        )
        .unwrap();
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].path.display(), "jp.txt");
    assert_eq!(results.hits[0].line, 2);
    assert_eq!(results.hits[0].text, "本文はここ".as_bytes());

    let git_grep = repo.run(&["grep", "-n", "-I", "--untracked", "-F", "-e", "本文"]);
    assert_eq!(git_grep.trim(), "jp.txt:2:本文はここ");
}

#[test]
fn literal_and_regex_patterns_differ() {
    let repo = TestRepo::new();
    repo.write("dots.txt", "a.b\naxb\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let options = ReadOptions::default();
    let literal = repository
        .search(
            &request(
                SearchScope::Worktree,
                SearchPattern::Literal("a.b".to_owned()),
            ),
            &options,
        )
        .unwrap();
    assert_eq!(literal.hits.len(), 1);
    assert_eq!(literal.hits[0].text, b"a.b");

    let regex = repository
        .search(
            &request(
                SearchScope::Worktree,
                SearchPattern::Regex("a.b".to_owned()),
            ),
            &options,
        )
        .unwrap();
    assert_eq!(regex.hits.len(), 2);
}

#[test]
fn case_sensitivity_is_the_default() {
    let repo = TestRepo::new();
    repo.write("case.txt", "Needle\nneedle\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let options = ReadOptions::default();
    let sensitive = repository
        .search(
            &request(
                SearchScope::Worktree,
                SearchPattern::Literal("needle".to_owned()),
            ),
            &options,
        )
        .unwrap();
    assert_eq!(sensitive.hits.len(), 1);

    let mut insensitive_request = request(
        SearchScope::Worktree,
        SearchPattern::Literal("needle".to_owned()),
    );
    insensitive_request.case_sensitive = false;
    let insensitive = repository.search(&insensitive_request, &options).unwrap();
    assert_eq!(insensitive.hits.len(), 2);
}

#[test]
fn limit_truncates_results() {
    let repo = TestRepo::new();
    repo.write("many.txt", "match\nmatch\nmatch\nmatch\nmatch\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let mut search = request(
        SearchScope::Worktree,
        SearchPattern::Literal("match".to_owned()),
    );
    search.limit = 2;
    let results = repository.search(&search, &ReadOptions::default()).unwrap();
    assert_eq!(results.hits.len(), 2);
    assert!(results.truncated);
}

#[test]
fn binary_files_are_skipped() {
    let repo = TestRepo::new();
    repo.write(
        "binary.bin",
        [0u8, b'n', b'e', b'e', b'd', b'l', b'e', b'\n'],
    );
    repo.commit_all("initial");

    let repository = repo.open();
    let results = repository
        .search(
            &request(
                SearchScope::Worktree,
                SearchPattern::Literal("needle".to_owned()),
            ),
            &ReadOptions::default(),
        )
        .unwrap();
    assert!(results.hits.is_empty());
}

#[test]
fn history_pages_in_git_log_order() {
    let repo = TestRepo::new();
    for index in 0..5 {
        repo.write("f.txt", format!("line {index}\n"));
        repo.commit_all(&format!("commit {index}"));
    }

    let repository = repo.open();
    let expected: Vec<String> = repo
        .run(&["log", "--format=%H"])
        .lines()
        .map(str::to_owned)
        .collect();

    let options = ReadOptions::default();
    let first = repository
        .history(
            &HistoryRequest {
                limit: 2,
                offset: 0,
                ..HistoryRequest::default()
            },
            &options,
        )
        .unwrap();
    assert_eq!(first.commits.len(), 2);
    assert_eq!(first.total, 5, "total is the full count, not the page size");
    assert_eq!(first.commits[0].id.to_hex(), expected[0]);
    assert_eq!(first.commits[1].id.to_hex(), expected[1]);
    assert_eq!(first.next_offset, Some(2));
    assert_eq!(first.commits[0].summary, "commit 4");
    assert_eq!(first.commits[0].author_name, "Test User");

    let second = repository
        .history(
            &HistoryRequest {
                limit: 2,
                offset: 2,
                ..HistoryRequest::default()
            },
            &options,
        )
        .unwrap();
    assert_eq!(second.commits.len(), 2);
    assert_eq!(second.total, 5);
    assert_eq!(second.next_offset, Some(4));
    assert_eq!(second.commits[0].id.to_hex(), expected[2]);

    let last = repository
        .history(
            &HistoryRequest {
                limit: 2,
                offset: 4,
                ..HistoryRequest::default()
            },
            &options,
        )
        .unwrap();
    assert_eq!(last.commits.len(), 1);
    assert_eq!(last.total, 5);
    assert_eq!(last.next_offset, None);

    let all = repository
        .history(
            &HistoryRequest {
                limit: 100,
                offset: 0,
                ..HistoryRequest::default()
            },
            &options,
        )
        .unwrap();
    assert_eq!(all.commits.len(), 5);
    assert_eq!(all.total, 5);
    assert_eq!(all.next_offset, None);
}

#[test]
fn history_can_be_filtered_by_path() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit_all("a1");
    repo.write("b.txt", "b\n");
    repo.commit_all("b1");
    repo.write("a.txt", "a\nmore\n");
    repo.commit_all("a2");
    repo.write("b.txt", "b\nmore\n");
    repo.commit_all("b2");

    let repository = repo.open();
    let path = RepoPath::parse(b"a.txt").unwrap();
    let page = repository
        .history(
            &HistoryRequest {
                path: Some(path),
                ..HistoryRequest::default()
            },
            &ReadOptions::default(),
        )
        .unwrap();
    let expected: Vec<String> = repo
        .run(&["log", "--format=%H", "--", "a.txt"])
        .lines()
        .map(str::to_owned)
        .collect();
    let actual: Vec<String> = page
        .commits
        .iter()
        .map(|commit| commit.id.to_hex())
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(actual.len(), 2);
    assert_eq!(page.total, 2, "total follows the path restriction");
}

#[test]
fn history_pages_past_one_hundred_cover_the_total_without_gaps() {
    let repo = TestRepo::new();
    for index in 0..150 {
        repo.run(&["commit", "--allow-empty", "-q", "-m", &format!("c{index}")]);
    }

    let repository = repo.open();
    let options = ReadOptions::default();
    let expected: Vec<String> = repo
        .run(&["log", "--format=%H"])
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(expected.len(), 150);

    let first = repository
        .history(
            &HistoryRequest {
                limit: 100,
                offset: 0,
                ..HistoryRequest::default()
            },
            &options,
        )
        .unwrap();
    assert_eq!(first.commits.len(), 100);
    assert_eq!(first.total, 150);
    assert_eq!(first.next_offset, Some(100));

    let second = repository
        .history(
            &HistoryRequest {
                limit: 100,
                offset: first.next_offset.unwrap(),
                ..HistoryRequest::default()
            },
            &options,
        )
        .unwrap();
    assert_eq!(second.commits.len(), 50);
    assert_eq!(second.total, 150);
    assert_eq!(second.next_offset, None);

    let concatenated: Vec<String> = first
        .commits
        .iter()
        .chain(second.commits.iter())
        .map(|commit| commit.id.to_hex())
        .collect();
    assert_eq!(
        concatenated, expected,
        "pages join with no gap or duplicate"
    );
}

#[test]
fn commit_info_matches_git_log() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("first subject");

    let repository = repo.open();
    let page = repository
        .history(
            &HistoryRequest {
                limit: 1,
                ..HistoryRequest::default()
            },
            &ReadOptions::default(),
        )
        .unwrap();
    let commit = &page.commits[0];
    assert_eq!(commit.id.to_hex(), repo.run(&["rev-parse", "HEAD"]).trim());
    assert_eq!(
        commit.summary,
        repo.run(&["log", "-1", "--format=%s"]).trim()
    );
    assert_eq!(
        commit.authored_at,
        repo.run(&["log", "-1", "--format=%at"])
            .trim()
            .parse::<i64>()
            .unwrap()
    );
    assert!(commit.parents.is_empty());
    assert_eq!(commit.first_parent, None);
}

#[test]
fn file_name_filter_is_pure_and_case_aware() {
    let repo = TestRepo::new();
    repo.write("Src/Main.rs", "x\n");
    repo.write("src/lib.rs", "y\n");
    repo.commit_all("initial");

    let repository = repo.open();
    let files = repository
        .all_files(gitto_core::ResolvedEnd::Worktree)
        .unwrap();

    let sensitive = gitto_core::filter_file_names(&files, "Main.rs", true);
    assert_eq!(sensitive.len(), 1);
    assert_eq!(sensitive[0].path.display(), "Src/Main.rs");

    let insensitive = gitto_core::filter_file_names(&files, "main.rs", false);
    assert_eq!(insensitive.len(), 1);

    let all_rs = gitto_core::filter_file_names(&files, ".rs", true);
    assert_eq!(all_rs.len(), 2);

    let none = gitto_core::filter_file_names(&files, "zzz", true);
    assert!(none.is_empty());
}

#[test]
fn sequential_history_matches_git_across_merges_filters_and_new_heads() {
    let repo = TestRepo::new();
    repo.write("a", "root");
    repo.commit_all("root");
    let original = repo.run(&["branch", "--show-current"]);
    repo.run(&["checkout", "-qb", "side"]);
    repo.write("b", "side");
    repo.commit_all("side");
    repo.run(&["checkout", "-q", original.trim()]);
    repo.write("a", "main");
    repo.commit_all("main");
    repo.run(&["merge", "--no-ff", "-qm", "merge", "side"]);
    for i in 0..4 {
        repo.write("a", format!("change {i}"));
        repo.commit_all("change");
    }
    let repository = repo.open();
    let mut pager = gitto_core::browse::history::HistoryPager::default();
    for path in [None, Some(gitto_core::RepoPath::parse(b"a").unwrap()), None] {
        let mut request = HistoryRequest {
            path,
            limit: 2,
            ..Default::default()
        };
        for offset in [0, 2, 4, 6, 1, 3] {
            request.offset = offset;
            let options = ReadOptions::default();
            assert_eq!(
                pager.page(&repository, &request, &options).unwrap(),
                repository.history(&request, &options).unwrap()
            );
        }
        repo.write("a", repo.head());
        repo.commit_all("advance");
        request.offset = 5;
        assert_eq!(
            pager
                .page(&repository, &request, &ReadOptions::default())
                .unwrap(),
            repository
                .history(&request, &ReadOptions::default())
                .unwrap()
        );
    }
}
