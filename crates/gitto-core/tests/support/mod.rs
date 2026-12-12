//! Shared test fixtures: temporary repositories built with the system `git`.
//!
//! Expectations are always derived from Git's own output for the same
//! repository, never from hand-written constants (`docs/verification.md:7`).

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gitto_core::Repository;
use tempfile::TempDir;

/// A temporary repository with a configured identity.
pub struct TestRepo {
    dir: TempDir,
}

impl TestRepo {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary directory");
        let root = dir.path();
        git(root, &["init", "-q", "."]);
        git(root, &["config", "user.email", "test@example.com"]);
        git(root, &["config", "user.name", "Test User"]);
        git(root, &["config", "core.autocrlf", "false"]);
        Self { dir }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn write(&self, relative: &str, contents: impl AsRef<[u8]>) {
        let path = self.path().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent directory");
        }
        fs::write(path, contents).expect("write test file");
    }

    pub fn remove(&self, relative: &str) {
        let path = self.path().join(relative);
        if path.is_dir() {
            fs::remove_dir_all(path).expect("remove test directory");
        } else {
            fs::remove_file(path).expect("remove test file");
        }
    }

    pub fn symlink(&self, relative: &str, target: &Path) {
        let path = self.path().join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent directory");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, path).expect("create symlink");
        #[cfg(not(unix))]
        panic!("symlinks are only used on unix in these tests");
    }

    /// Runs Git and returns stdout.
    pub fn run(&self, args: &[&str]) -> String {
        git(self.path(), args)
    }

    /// Runs Git, returning success and both output streams.
    pub fn try_run(&self, args: &[&str]) -> (bool, String, String) {
        run_raw(self.path(), args)
    }

    pub fn commit_all(&self, message: &str) {
        self.run(&["add", "-A"]);
        self.run(&["commit", "-q", "-m", message]);
    }

    pub fn open(&self) -> Repository {
        Repository::discover(self.path()).expect("discover repository")
    }

    pub fn head(&self) -> String {
        self.run(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    pub fn oid(&self, revision: &str) -> gitto_core::Oid {
        gitto_core::Oid::from_hex(self.run(&["rev-parse", revision]).trim())
            .expect("valid object name")
    }

    /// Snapshot of the metadata a read must not modify.
    pub fn snapshot(&self) -> BTreeMap<String, Vec<u8>> {
        metadata_snapshot(self.path())
    }

    pub fn config(&self, key: &str, value: &str) {
        self.run(&["config", key, value]);
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let (success, stdout, stderr) = run_raw(dir, args);
    assert!(
        success,
        "git {:?} failed\nstdout: {stdout}\nstderr: {stderr}",
        args
    );
    stdout
}

pub fn run_raw(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Content hash snapshot of `.git/index`, refs, HEAD and packed-refs.
pub fn metadata_snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let git_dir = root.join(".git");
    let mut snapshot = BTreeMap::new();
    for entry in ["index", "HEAD", "packed-refs", "shallow"] {
        let path = git_dir.join(entry);
        if let Ok(bytes) = fs::read(&path) {
            snapshot.insert(entry.to_owned(), bytes);
        }
    }
    collect_files(&git_dir.join("refs"), &git_dir, &mut snapshot);
    snapshot
}

fn collect_files(directory: &Path, base: &Path, snapshot: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, base, snapshot);
        } else if let Ok(bytes) = fs::read(&path) {
            let relative = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            snapshot.insert(relative, bytes);
        }
    }
}

/// Lines of one side of `git diff --numstat` keyed by path.
pub fn numstat(root: &Path, args: &[&str]) -> BTreeMap<String, (u32, u32)> {
    let mut command = vec!["diff", "--numstat", "-M"];
    command.extend_from_slice(args);
    let output = git(root, &command);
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

/// Bytes of a file as Git sees it in one revision.
pub fn show(root: &Path, revision: &str, path: &str) -> Vec<u8> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", &format!("{revision}:{path}")])
        .output()
        .expect("run git show");
    assert!(
        output.status.success(),
        "git show {revision}:{path} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

pub fn temp_path(name: &str) -> PathBuf {
    let dir = tempfile::tempdir().expect("temporary directory");
    dir.keep().join(name)
}

/// Creates a scratch directory outside a repository.
pub fn outside_dir() -> TempDir {
    tempfile::tempdir().expect("temporary directory")
}
