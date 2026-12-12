//! Argument parsing and the cheap pre-checks the launcher performs before it
//! hands a directory to the GUI.
//!
//! The launcher accepts zero arguments (the current directory) or one
//! directory. It canonicalizes the path and verifies only that the directory
//! exists, is a directory, and has a `.git` in one of its ancestors. Resolving
//! the repository root is the GUI's job; the launcher never links Git.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::{LauncherError, MAX_PATH_BYTES, codec, repo_probe};

/// Reads and validates the single optional directory argument.
///
/// A path that is already absolute is used as given, a relative path is
/// resolved against the caller's current directory. The result is the
/// canonical absolute path handed to the GUI.
pub fn target(args: &[OsString]) -> Result<PathBuf, LauncherError> {
    let arg = parse(args)?;
    let (candidate, shown) = match arg {
        None => (current_dir()?, None),
        Some(arg) => {
            let path = PathBuf::from(&arg);
            let candidate = if path.is_absolute() {
                path
            } else {
                current_dir()?.join(path)
            };
            (candidate, Some(arg))
        }
    };

    inspect(candidate, shown.as_deref())
}

/// Checks the argument list without touching the file system.
///
/// Returns the directory argument, or `None` when the caller's current
/// directory is the target.
pub fn parse(args: &[OsString]) -> Result<Option<OsString>, LauncherError> {
    if args.len() > 1 {
        return Err(LauncherError::Usage(format!(
            "expected at most one directory argument (got {})",
            args.len()
        )));
    }
    let Some(arg) = args.first() else {
        return Ok(None);
    };
    let text = arg.to_string_lossy();
    if text.starts_with('-') {
        let name = text.trim_start_matches('-');
        return Err(LauncherError::Usage(format!(
            "unknown option '{text}' (use './{name}' for a directory)"
        )));
    }
    Ok(Some(arg.clone()))
}

fn current_dir() -> Result<PathBuf, LauncherError> {
    std::env::current_dir().map_err(|error| {
        LauncherError::Runtime(format!("cannot determine the current directory: {error}"))
    })
}

fn inspect(candidate: PathBuf, shown: Option<&OsStr>) -> Result<PathBuf, LauncherError> {
    let shown = match shown {
        Some(arg) => arg.to_string_lossy().into_owned(),
        None => candidate.display().to_string(),
    };
    let canonical = fs::canonicalize(&candidate).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => LauncherError::Runtime(format!("no such directory: {shown}")),
        io::ErrorKind::NotADirectory => LauncherError::Runtime(format!("not a directory: {shown}")),
        _ => LauncherError::Runtime(format!("cannot read {shown}: {error}")),
    })?;

    let metadata = fs::metadata(&canonical).map_err(|error| {
        LauncherError::Runtime(format!("cannot read {}: {error}", canonical.display()))
    })?;
    if !metadata.is_dir() {
        return Err(LauncherError::Runtime(format!(
            "not a directory: {}",
            canonical.display()
        )));
    }

    if codec::path_bytes(&canonical).len() > MAX_PATH_BYTES {
        return Err(LauncherError::Runtime("path is too long".to_owned()));
    }

    if !repo_probe::has_git_ancestor(&canonical) {
        return Err(LauncherError::Runtime(format!(
            "not inside a Git repository: {}",
            canonical.display()
        )));
    }

    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    /// Creates a unique temporary directory for one test.
    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("gitto-launcher-cli-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch directory");
        path
    }

    fn repository(name: &str) -> PathBuf {
        let root = scratch(name);
        fs::create_dir_all(root.join("nested/dir")).expect("create nested directory");
        fs::create_dir_all(root.join(".git")).expect("create .git directory");
        root
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn no_arguments_means_the_current_directory() {
        let root = repository("no-args");
        let resolved = inspect(root.clone(), None).expect("current directory is accepted");
        assert_eq!(resolved, fs::canonicalize(&root).unwrap());
    }

    #[test]
    fn one_argument_may_be_relative() {
        let root = repository("relative");
        let target = inspect(root.join("nested/dir"), None).expect("nested directory accepted");
        assert_eq!(target, fs::canonicalize(root.join("nested/dir")).unwrap());
    }

    #[test]
    fn dot_is_accepted_as_a_relative_target() {
        let root = repository("dot");
        assert_eq!(parse(&args(&["."])).unwrap(), Some(OsString::from(".")));
        let target = inspect(root.join("."), Some(&OsString::from(".")))
            .expect("dot resolves to the current directory");
        assert_eq!(target, fs::canonicalize(&root).unwrap());
    }

    #[test]
    fn two_arguments_are_a_usage_error() {
        let error = parse(&args(&["a", "b"])).expect_err("two arguments are rejected");
        assert_eq!(error.exit_code(), 2);
        assert_eq!(
            error.message(),
            "expected at most one directory argument (got 2)"
        );
    }

    #[test]
    fn options_are_usage_errors() {
        for option in ["-x", "--help", "-"] {
            let error = parse(&args(&[option])).expect_err("options are rejected");
            assert_eq!(error.exit_code(), 2, "{option}");
            assert!(error.message().starts_with("unknown option"), "{option}");
        }
        assert_eq!(
            parse(&args(&["-x"])).unwrap_err().message(),
            "unknown option '-x' (use './x' for a directory)"
        );
    }

    #[test]
    fn a_missing_directory_is_a_runtime_error() {
        let root = repository("missing");
        let error = inspect(root.join("absent"), None).expect_err("missing directory rejected");
        assert_eq!(error.exit_code(), 1);
        assert!(error.message().starts_with("no such directory"));
    }

    #[test]
    fn a_file_is_not_a_directory() {
        let root = repository("file");
        let file = root.join("file.txt");
        fs::write(&file, b"x").expect("write file");
        let error = inspect(file, None).expect_err("file rejected");
        assert_eq!(error.exit_code(), 1);
        assert!(error.message().starts_with("not a directory"));
    }

    #[test]
    fn a_directory_outside_a_repository_is_rejected() {
        let root = scratch("outside");
        let error = inspect(root, None).expect_err("directory without .git rejected");
        assert_eq!(error.exit_code(), 1);
        assert!(error.message().starts_with("not inside a Git repository"));
    }

    #[test]
    fn a_repository_root_is_accepted() {
        let root = repository("root");
        assert!(inspect(root, None).is_ok());
    }

    #[test]
    fn error_messages_use_the_argument_for_missing_paths() {
        let error = inspect(
            Path::new("/definitely/absent/gitto-target").to_path_buf(),
            Some(&OsString::from("absent")),
        )
        .expect_err("missing path rejected");
        assert_eq!(error.message(), "no such directory: absent");
    }
}
