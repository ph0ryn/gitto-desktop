mod support;

use gitto_core::{DiscoverError, InvalidPathReason, ObjectFormat, Repository};
use support::TestRepo;

#[test]
fn subdirectories_resolve_to_the_nearest_repository() {
    let repo = TestRepo::new();
    repo.write("nested/deep/file.txt", "content\n");
    repo.commit_all("initial");
    let canonical_root = std::fs::canonicalize(repo.path()).unwrap();

    let repository = Repository::discover(repo.path().join("nested/deep")).unwrap();
    assert_eq!(repository.worktree(), canonical_root);
    assert_eq!(repository.object_format(), ObjectFormat::Sha1);
    assert_eq!(
        repository.id().as_path(),
        std::fs::canonicalize(repo.path().join(".git")).unwrap()
    );
    assert_eq!(
        repository.git_dir(),
        std::fs::canonicalize(repo.path().join(".git")).unwrap()
    );
}

#[test]
fn linked_worktrees_share_an_id_but_not_a_worktree() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");

    let worktrees = tempfile::tempdir().unwrap();
    let linked = worktrees.path().join("linked");
    repo.run(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "linked-branch",
        linked.to_str().unwrap(),
    ]);

    let main = repo.open();
    let linked_repository = Repository::discover(&linked).unwrap();

    assert_eq!(main.id(), linked_repository.id());
    assert_ne!(main.worktree(), linked_repository.worktree());
    assert_ne!(main.git_dir(), linked_repository.git_dir());
    assert!(
        linked_repository
            .git_dir()
            .to_string_lossy()
            .contains("worktrees"),
        "a linked worktree has its own git directory: {:?}",
        linked_repository.git_dir()
    );
    assert_eq!(linked_repository.object_format(), ObjectFormat::Sha1);
}

#[test]
fn a_nested_repository_is_the_nearest_repository() {
    let outer = TestRepo::new();
    outer.write("outer.txt", "outer\n");
    outer.commit_all("outer");

    let inner = outer.path().join("inner");
    std::fs::create_dir(&inner).unwrap();
    support::git(&inner, &["init", "-q", "."]);
    support::git(&inner, &["config", "user.email", "test@example.com"]);
    support::git(&inner, &["config", "user.name", "Test User"]);
    std::fs::write(inner.join("inner.txt"), "inner\n").unwrap();
    support::git(&inner, &["add", "-A"]);
    support::git(&inner, &["commit", "-q", "-m", "inner"]);

    let outer_repository = outer.open();
    let inner_repository = Repository::discover(&inner).unwrap();
    assert_ne!(outer_repository.id(), inner_repository.id());
    assert_eq!(
        inner_repository.worktree(),
        std::fs::canonicalize(&inner).unwrap()
    );
}

#[test]
fn bare_repositories_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let bare = directory.path().join("bare.git");
    support::git(directory.path(), &["init", "-q", "--bare", "bare.git"]);

    let error = Repository::discover(&bare).unwrap_err();
    match error {
        DiscoverError::BareRepository { git_dir } => {
            assert_eq!(git_dir, std::fs::canonicalize(&bare).unwrap());
        }
        other => panic!("expected BareRepository, got {other:?}"),
    }
}

#[test]
fn git_directory_and_files_are_not_repositories() {
    let repo = TestRepo::new();
    repo.write("f.txt", "one\n");
    repo.commit_all("initial");

    let error = Repository::discover(repo.path().join(".git")).unwrap_err();
    assert!(
        matches!(error, DiscoverError::NotARepository { .. }),
        "got {error:?}"
    );

    let file = repo.path().join("f.txt");
    let error = Repository::discover(&file).unwrap_err();
    assert!(
        matches!(
            error,
            DiscoverError::InvalidPath {
                reason: InvalidPathReason::NotADirectory,
                ..
            }
        ),
        "got {error:?}"
    );
}

#[test]
fn invalid_and_non_repository_paths_are_typed_errors() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("does-not-exist");
    let error = Repository::discover(&missing).unwrap_err();
    assert!(
        matches!(
            error,
            DiscoverError::InvalidPath {
                reason: InvalidPathReason::NotFound,
                ..
            }
        ),
        "got {error:?}"
    );

    let plain = directory.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let error = Repository::discover(&plain).unwrap_err();
    assert!(
        matches!(error, DiscoverError::NotARepository { .. }),
        "got {error:?}"
    );
}
