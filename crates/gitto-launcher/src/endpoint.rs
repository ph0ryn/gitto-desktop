//! Derivation of the local IPC endpoint.
//!
//! macOS and Linux use a Unix domain socket under `<base>/gitto/ipc.sock`,
//! where `<base>` is:
//!
//! - macOS: `$TMPDIR` (the per-user temporary directory).
//! - Linux: `$XDG_RUNTIME_DIR`, else `$TMPDIR`, else `/tmp`.
//!
//! The GUI creates the `gitto` directory and binds the socket; the launcher
//! only derives the same path and connects. A path that does not fit the
//! platform's `sun_path` is an error; the launcher does not silently move the
//! endpoint somewhere else.
//!
//! Windows uses the named pipe `\\.\pipe\gitto-ipc`. Only the client side is
//! implemented here; the launcher never creates the pipe.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

/// Directory below the platform base directory.
pub const SOCKET_DIR: &str = "gitto";

/// Socket file name below [`SOCKET_DIR`].
pub const SOCKET_FILE: &str = "ipc.sock";

/// Named pipe the Windows client connects to.
#[cfg(windows)]
pub const PIPE_NAME: &str = r"\\.\pipe\gitto-ipc";

/// Size of `sun_path` including the terminating NUL.
#[cfg(target_os = "macos")]
pub const SUN_PATH_CAPACITY: usize = 104;

/// Size of `sun_path` including the terminating NUL.
#[cfg(all(unix, not(target_os = "macos")))]
pub const SUN_PATH_CAPACITY: usize = 108;

/// Where the launcher looks for the running GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// Unix domain socket path (macOS and Linux).
    #[cfg(unix)]
    Socket(PathBuf),
    /// Named pipe name (Windows).
    #[cfg(windows)]
    Pipe(String),
}

impl fmt::Display for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(unix)]
            Self::Socket(path) => write!(formatter, "{}", path.display()),
            #[cfg(windows)]
            Self::Pipe(name) => write!(formatter, "{name}"),
        }
    }
}

/// Derives the endpoint for the current process.
#[cfg(unix)]
pub fn endpoint() -> Result<Endpoint, EndpointError> {
    unix_socket_path(|name| std::env::var_os(name)).map(Endpoint::Socket)
}

/// Derives the endpoint for the current process.
#[cfg(windows)]
pub fn endpoint() -> Result<Endpoint, EndpointError> {
    Ok(Endpoint::Pipe(PIPE_NAME.to_owned()))
}

/// Derives the socket path from an environment lookup.
///
/// The lookup is a parameter so the derivation can be tested without touching
/// the process environment.
#[cfg(unix)]
pub fn unix_socket_path(env: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, EndpointError> {
    let base = socket_base(&env)?;
    finish(PathBuf::from(base))
}

#[cfg(target_os = "macos")]
fn socket_base(env: &impl Fn(&str) -> Option<OsString>) -> Result<OsString, EndpointError> {
    env("TMPDIR").ok_or(EndpointError::MissingEnv("TMPDIR"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn socket_base(env: &impl Fn(&str) -> Option<OsString>) -> Result<OsString, EndpointError> {
    Ok(env("XDG_RUNTIME_DIR")
        .or_else(|| env("TMPDIR"))
        .unwrap_or_else(|| OsString::from("/tmp")))
}

#[cfg(unix)]
fn finish(base: PathBuf) -> Result<PathBuf, EndpointError> {
    if !base.is_absolute() {
        return Err(EndpointError::NotAbsolute(base));
    }
    let path = base.join(SOCKET_DIR).join(SOCKET_FILE);
    if crate::codec::path_bytes(&path).len() >= SUN_PATH_CAPACITY {
        return Err(EndpointError::TooLong(path));
    }
    Ok(path)
}

/// Failures while deriving the endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointError {
    /// A required environment variable is not set.
    MissingEnv(&'static str),
    /// The base directory is relative, so both sides could disagree on it.
    NotAbsolute(PathBuf),
    /// The resulting socket path does not fit `sun_path`.
    TooLong(PathBuf),
}

impl fmt::Display for EndpointError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEnv(name) => write!(formatter, "{name} is not set"),
            Self::NotAbsolute(path) => {
                write!(formatter, "{} is not an absolute path", path.display())
            }
            Self::TooLong(path) => write!(
                formatter,
                "socket path is too long for this platform: {}",
                path.display()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_puts_the_socket_below_tmpdir() {
        let path = unix_socket_path(|name| {
            (name == "TMPDIR").then(|| OsString::from("/var/folders/xy/T/"))
        })
        .expect("derive socket path");
        assert_eq!(path, PathBuf::from("/var/folders/xy/T/gitto/ipc.sock"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_requires_tmpdir() {
        let error = unix_socket_path(|_| None).expect_err("TMPDIR is required");
        assert_eq!(error, EndpointError::MissingEnv("TMPDIR"));
        assert_eq!(error.to_string(), "TMPDIR is not set");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_prefers_xdg_runtime_dir() {
        let path = unix_socket_path(|name| match name {
            "XDG_RUNTIME_DIR" => Some(OsString::from("/run/user/1000")),
            "TMPDIR" => Some(OsString::from("/tmp/ignored")),
            _ => None,
        })
        .expect("derive socket path");
        assert_eq!(path, PathBuf::from("/run/user/1000/gitto/ipc.sock"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_falls_back_to_tmpdir() {
        let path = unix_socket_path(|name| (name == "TMPDIR").then(|| OsString::from("/tmp")))
            .expect("derive socket path");
        assert_eq!(path, PathBuf::from("/tmp/gitto/ipc.sock"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_falls_back_to_slash_tmp() {
        let path = unix_socket_path(|_| None).expect("derive socket path");
        assert_eq!(path, PathBuf::from("/tmp/gitto/ipc.sock"));
    }

    #[cfg(unix)]
    #[test]
    fn relative_bases_are_rejected() {
        let error = finish(PathBuf::from("relative/tmp")).expect_err("relative base rejected");
        assert_eq!(
            error,
            EndpointError::NotAbsolute(PathBuf::from("relative/tmp"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn paths_that_do_not_fit_sun_path_are_rejected() {
        let base = PathBuf::from(format!("/{}", "a".repeat(200)));
        let error = finish(base).expect_err("overlong path rejected");
        assert!(matches!(error, EndpointError::TooLong(_)));
        assert!(error.to_string().contains("too long"));
    }

    #[cfg(unix)]
    #[test]
    fn a_short_path_fits() {
        let path = finish(PathBuf::from("/tmp")).expect("short path fits");
        assert!(crate::codec::path_bytes(&path).len() < SUN_PATH_CAPACITY);
    }

    #[cfg(windows)]
    #[test]
    fn windows_uses_the_named_pipe() {
        assert_eq!(
            endpoint().expect("derive endpoint"),
            Endpoint::Pipe(r"\\.\pipe\gitto-ipc".to_owned())
        );
    }
}
