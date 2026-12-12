//! Starting `gitto-desktop` when the endpoint is not answering.
//!
//! The GUI executable is looked up next to the launcher (after resolving
//! symlinks, so an installed symlink still finds the real directory). The
//! directory path is never passed on the command line: the path goes through
//! the endpoint after the GUI comes up, because `open --args` is not reliable
//! on macOS and two delivery paths would race when starts overlap.
//!
//! - macOS: if the executable lives in `X.app/Contents/MacOS`, use
//!   `open -a X.app`; otherwise spawn it directly (Cargo and Nix builds).
//! - Linux: spawn it directly in a separate process group and do not wait.
//! - Windows: only the named pipe client is implemented, so starting the app
//!   is an explicit error until the GUI provides the pipe server.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Environment variable that overrides the GUI executable (development only).
pub const DESKTOP_ENV: &str = "GITTO_DESKTOP";

/// File name of the GUI executable.
#[cfg(windows)]
pub const DESKTOP_FILE_NAME: &str = "gitto-desktop.exe";

/// File name of the GUI executable.
#[cfg(not(windows))]
pub const DESKTOP_FILE_NAME: &str = "gitto-desktop";

/// A failure before the request could be delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchError(String);

impl LaunchError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for LaunchError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Locates and starts the GUI.
pub fn launch() -> Result<(), LaunchError> {
    let exe = std::env::current_exe().map_err(|error| {
        LaunchError::new(format!("cannot determine the launcher path: {error}"))
    })?;
    let exe = std::fs::canonicalize(&exe)
        .map_err(|error| LaunchError::new(format!("cannot resolve {}: {error}", exe.display())))?;
    let desktop = locate_desktop(&exe, std::env::var_os(DESKTOP_ENV).map(PathBuf::from))?;
    start(&desktop)
}

/// Finds the GUI executable for the given launcher executable.
///
/// `override_path` is `$GITTO_DESKTOP` when it is set. Both are parameters so
/// the lookup can be tested without a running app.
pub fn locate_desktop(
    current_exe: &Path,
    override_path: Option<PathBuf>,
) -> Result<PathBuf, LaunchError> {
    if let Some(path) = override_path {
        if !path.is_file() {
            return Err(LaunchError::new(format!(
                "{DESKTOP_ENV} does not point to a file: {}",
                path.display()
            )));
        }
        return Ok(path);
    }

    let missing = || {
        LaunchError::new(format!(
            "cannot find {DESKTOP_FILE_NAME} next to {}; set {DESKTOP_ENV}",
            current_exe.display()
        ))
    };
    let directory = match current_exe.parent() {
        Some(directory) => directory,
        None => return Err(missing()),
    };
    let candidate = directory.join(DESKTOP_FILE_NAME);
    if candidate.is_file() {
        Ok(candidate)
    } else {
        Err(missing())
    }
}

#[cfg(target_os = "macos")]
fn start(desktop: &Path) -> Result<(), LaunchError> {
    match bundle_root(desktop) {
        Some(bundle) => open_bundle(bundle),
        None => spawn_detached(desktop),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn start(desktop: &Path) -> Result<(), LaunchError> {
    spawn_detached(desktop)
}

#[cfg(windows)]
fn start(_desktop: &Path) -> Result<(), LaunchError> {
    Err(LaunchError::new(
        "cannot start the app: starting the app on Windows is not implemented yet; \
         start gitto-desktop yourself",
    ))
}

/// Returns the `.app` bundle containing `executable`, if there is one.
///
/// Only the path shape is inspected (`X.app/Contents/MacOS/...`), not the file
/// system, so a directory that merely ends in `.app` elsewhere in the path does
/// not count.
#[cfg(target_os = "macos")]
pub fn bundle_root(executable: &Path) -> Option<&Path> {
    use std::ffi::OsStr;

    let macos = executable
        .ancestors()
        .find(|ancestor| ancestor.file_name() == Some(OsStr::new("MacOS")))?;
    let contents = macos.parent()?;
    if contents.file_name() != Some(OsStr::new("Contents")) {
        return None;
    }
    let bundle = contents.parent()?;
    if bundle.extension() == Some(OsStr::new("app")) {
        Some(bundle)
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn open_bundle(bundle: &Path) -> Result<(), LaunchError> {
    let output = Command::new("open")
        .arg("-a")
        .arg(bundle)
        .output()
        .map_err(|error| {
            LaunchError::new(format!("cannot start the app: cannot run open: {error}"))
        })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    let detail = if detail.is_empty() {
        output.status.to_string()
    } else {
        detail.to_owned()
    };
    Err(LaunchError::new(format!("cannot start the app: {detail}")))
}

#[cfg(unix)]
fn spawn_detached(executable: &Path) -> Result<(), LaunchError> {
    use std::os::unix::process::CommandExt;

    Command::new(executable)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // A separate process group keeps the GUI out of the terminal's
        // foreground group, so closing the terminal does not signal it.
        .process_group(0)
        .spawn()
        .map(|_child| ())
        .map_err(|error| {
            LaunchError::new(format!(
                "cannot start the app: cannot run {}: {error}",
                executable.display()
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "gitto-launcher-spawn-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create scratch directory");
        path
    }

    #[test]
    fn the_gui_is_looked_up_next_to_the_launcher() {
        let directory = scratch("sibling");
        let launcher = directory.join("gitto");
        fs::write(&launcher, b"launcher").expect("write launcher");
        let desktop = directory.join(DESKTOP_FILE_NAME);
        fs::write(&desktop, b"desktop").expect("write desktop");

        assert_eq!(
            locate_desktop(&launcher, None).expect("locate desktop"),
            desktop
        );
    }

    #[test]
    fn a_missing_sibling_is_an_error_that_names_the_override() {
        let directory = scratch("missing");
        let launcher = directory.join("gitto");
        fs::write(&launcher, b"launcher").expect("write launcher");

        let error = locate_desktop(&launcher, None).expect_err("no desktop next to launcher");
        assert!(error.to_string().contains("set GITTO_DESKTOP"), "{error}");
        assert!(error.to_string().contains("cannot find"), "{error}");
    }

    #[test]
    fn the_override_is_used_when_it_exists() {
        let directory = scratch("override");
        let launcher = directory.join("gitto");
        fs::write(&launcher, b"launcher").expect("write launcher");
        let desktop = directory.join("target/debug/gitto-desktop");
        fs::create_dir_all(desktop.parent().unwrap()).expect("create target directory");
        fs::write(&desktop, b"desktop").expect("write desktop");

        assert_eq!(
            locate_desktop(&launcher, Some(desktop.clone())).expect("locate override"),
            desktop
        );
    }

    #[test]
    fn a_missing_override_is_an_error() {
        let directory = scratch("bad-override");
        let launcher = directory.join("gitto");
        fs::write(&launcher, b"launcher").expect("write launcher");
        let missing = directory.join("nowhere/gitto-desktop");

        let error = locate_desktop(&launcher, Some(missing)).expect_err("override does not exist");
        assert!(error.to_string().contains(DESKTOP_ENV), "{error}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_bundled_executable_resolves_to_its_app() {
        let executable = Path::new("/Applications/gitto.app/Contents/MacOS/gitto-desktop");
        assert_eq!(
            bundle_root(executable),
            Some(Path::new("/Applications/gitto.app"))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_plain_executable_has_no_bundle() {
        assert_eq!(
            bundle_root(Path::new("/nix/store/abc/bin/gitto-desktop")),
            None
        );
        assert_eq!(bundle_root(Path::new("target/debug/gitto-desktop")), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_directory_elsewhere_in_the_path_is_not_a_bundle() {
        let executable = Path::new("/Users/me/code.app/target/debug/gitto-desktop");
        assert_eq!(bundle_root(executable), None);
    }
}
