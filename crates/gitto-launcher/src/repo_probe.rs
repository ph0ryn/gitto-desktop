//! Filesystem-only probe for "is this directory inside a Git repository".
//!
//! The check is deliberately shallow: it walks the ancestors and looks for a
//! `.git` entry, which may be a directory (ordinary repository) or a file
//! (worktree, submodule, `--separate-git-dir`). It does not call Git, does not
//! read the file, and does not consider `GIT_DIR` / `GIT_WORK_TREE`, so the
//! answer only depends on the file system. The GUI repeats the same probe on
//! the received path; resolving the repository root remains `gitto-core`'s job.

use std::path::Path;

/// Returns whether `dir` or one of its ancestors contains `.git`.
pub fn has_git_ancestor(dir: &Path) -> bool {
    dir.ancestors()
        .any(|ancestor| ancestor.join(".git").symlink_metadata().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "gitto-launcher-probe-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch directory");
        path
    }

    #[test]
    fn a_git_directory_marks_the_ancestors() {
        let root = scratch("dir");
        fs::create_dir_all(root.join(".git")).expect("create .git");
        fs::create_dir_all(root.join("a/b")).expect("create nested directory");
        assert!(has_git_ancestor(&root));
        assert!(has_git_ancestor(&root.join("a")));
        assert!(has_git_ancestor(&root.join("a/b")));
    }

    #[test]
    fn a_git_file_marks_a_worktree() {
        let root = scratch("file");
        fs::write(root.join(".git"), b"gitdir: /elsewhere\n").expect("write .git file");
        fs::create_dir_all(root.join("sub")).expect("create subdirectory");
        assert!(has_git_ancestor(&root.join("sub")));
    }

    #[test]
    fn a_directory_without_git_is_not_a_repository() {
        let root = scratch("none");
        assert!(!has_git_ancestor(&root));
    }

    #[test]
    fn the_probe_does_not_accept_a_sibling_git() {
        let root = scratch("sibling");
        fs::create_dir_all(root.join("other/.git")).expect("create .git");
        fs::create_dir_all(root.join("plain")).expect("create plain directory");
        assert!(!has_git_ancestor(&root.join("plain")));
    }
}
