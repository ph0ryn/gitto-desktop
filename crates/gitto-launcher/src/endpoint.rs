use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

pub const SOCKET_DIR: &str = "gitto";

pub const SOCKET_FILE: &str = "ipc.sock";

/// Size of `sun_path` including the terminating NUL.
#[cfg(target_os = "macos")]
pub const SUN_PATH_CAPACITY: usize = 104;

/// Size of `sun_path` including the terminating NUL.
#[cfg(not(target_os = "macos"))]
pub const SUN_PATH_CAPACITY: usize = 108;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint(PathBuf);

impl Endpoint {
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl From<PathBuf> for Endpoint {
    fn from(path: PathBuf) -> Self {
        Self(path)
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0.display())
    }
}

pub fn endpoint() -> Result<Endpoint, EndpointError> {
    socket_path(|name| std::env::var_os(name)).map(Endpoint)
}

pub fn socket_path(env: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, EndpointError> {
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

#[cfg(windows)]
fn socket_base(env: &impl Fn(&str) -> Option<OsString>) -> Result<OsString, EndpointError> {
    env("LOCALAPPDATA")
        .or_else(|| env("TEMP"))
        .or_else(|| env("TMP"))
        .ok_or(EndpointError::MissingEnv("LOCALAPPDATA"))
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointError {
    MissingEnv(&'static str),
    NotAbsolute(PathBuf),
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
        let path =
            socket_path(|name| (name == "TMPDIR").then(|| OsString::from("/var/folders/xy/T/")))
                .expect("derive socket path");
        assert_eq!(path, PathBuf::from("/var/folders/xy/T/gitto/ipc.sock"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_requires_tmpdir() {
        let error = socket_path(|_| None).expect_err("TMPDIR is required");
        assert_eq!(error, EndpointError::MissingEnv("TMPDIR"));
        assert_eq!(error.to_string(), "TMPDIR is not set");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_prefers_xdg_runtime_dir() {
        let path = socket_path(|name| match name {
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
        let path = socket_path(|name| (name == "TMPDIR").then(|| OsString::from("/tmp")))
            .expect("derive socket path");
        assert_eq!(path, PathBuf::from("/tmp/gitto/ipc.sock"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_falls_back_to_slash_tmp() {
        let path = socket_path(|_| None).expect("derive socket path");
        assert_eq!(path, PathBuf::from("/tmp/gitto/ipc.sock"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_prefers_localappdata() {
        let path = socket_path(|name| match name {
            "LOCALAPPDATA" => Some(OsString::from(r"C:\Users\me\AppData\Local")),
            "TEMP" => Some(OsString::from(r"C:\Users\me\AppData\Local\Temp")),
            _ => None,
        })
        .expect("derive socket path");
        assert_eq!(
            path,
            PathBuf::from(r"C:\Users\me\AppData\Local\gitto\ipc.sock")
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_falls_back_to_temp_and_tmp() {
        let temp = socket_path(|name| match name {
            "TEMP" => Some(OsString::from(r"C:\Users\me\AppData\Local\Temp")),
            "TMP" => Some(OsString::from(r"C:\Temp")),
            _ => None,
        })
        .expect("fall back to TEMP");
        assert_eq!(
            temp,
            PathBuf::from(r"C:\Users\me\AppData\Local\Temp\gitto\ipc.sock")
        );

        let tmp = socket_path(|name| (name == "TMP").then(|| OsString::from(r"C:\Temp")))
            .expect("fall back to TMP");
        assert_eq!(tmp, PathBuf::from(r"C:\Temp\gitto\ipc.sock"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_requires_an_env_var() {
        let error = socket_path(|_| None).expect_err("LOCALAPPDATA is required");
        assert_eq!(error, EndpointError::MissingEnv("LOCALAPPDATA"));
        assert_eq!(error.to_string(), "LOCALAPPDATA is not set");
    }

    #[test]
    fn relative_bases_are_rejected() {
        let error = finish(PathBuf::from("relative/tmp")).expect_err("relative base rejected");
        assert_eq!(
            error,
            EndpointError::NotAbsolute(PathBuf::from("relative/tmp"))
        );
    }

    #[test]
    fn paths_that_do_not_fit_sun_path_are_rejected() {
        let base = if cfg!(windows) {
            PathBuf::from(format!(r"C:\{}", "a".repeat(200)))
        } else {
            PathBuf::from(format!("/{}", "a".repeat(200)))
        };
        let error = finish(base).expect_err("overlong path rejected");
        assert!(matches!(error, EndpointError::TooLong(_)));
        assert!(error.to_string().contains("too long"));
    }

    #[test]
    fn a_short_path_fits() {
        let base = if cfg!(windows) {
            PathBuf::from(r"C:\tmp")
        } else {
            PathBuf::from("/tmp")
        };
        let path = finish(base).expect("short path fits");
        assert!(crate::codec::path_bytes(&path).len() < SUN_PATH_CAPACITY);
    }
}
