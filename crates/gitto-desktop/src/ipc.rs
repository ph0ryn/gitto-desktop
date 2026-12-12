//! The local IPC endpoint the launcher talks to.
//!
//! The wire format is shared with `gitto-launcher` and fixed by the contract:
//! one connection carries one line request
//! (`gitto-ipc 1 open <hex-path>` or `gitto-ipc 1 activate -`) and one line
//! reply (`ok` or `err <code> [<hex-message>]`). The derivation of the socket
//! path and the single-instance lock follow the launcher's Node: a second
//! instance forwards `activate` to the running one and exits
//! (`docs/architecture.md:25`).

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Protocol prefix of every request line.
pub const PROTOCOL: &str = "gitto-ipc 1";
/// Largest request line, including the newline.
pub const MAX_REQUEST_LINE: usize = 16 * 1024;
/// Directory below the platform base directory.
pub const SOCKET_DIR: &str = "gitto";
/// Socket file name below [`SOCKET_DIR`].
pub const SOCKET_FILE: &str = "ipc.sock";
/// File whose lock marks the running instance.
pub const LOCK_FILE: &str = "ipc.lock";

/// A request the GUI accepted or forwarded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Open this absolute directory; its repository is resolved by the GUI.
    Open(PathBuf),
    /// Bring the running window to the front.
    Activate,
}

/// Why a request was refused; the wire code is sent to the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    UnsupportedVersion,
    BadRequest,
    NotADirectory,
    NotARepository,
    Unreadable,
    Internal,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::UnsupportedVersion => "unsupported-version",
            Refusal::BadRequest => "bad-request",
            Refusal::NotADirectory => "not-a-directory",
            Refusal::NotARepository => "not-a-repository",
            Refusal::Unreadable => "unreadable",
            Refusal::Internal => "internal",
        }
    }

    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "unsupported-version" => Some(Refusal::UnsupportedVersion),
            "bad-request" => Some(Refusal::BadRequest),
            "not-a-directory" => Some(Refusal::NotADirectory),
            "not-a-repository" => Some(Refusal::NotARepository),
            "unreadable" => Some(Refusal::Unreadable),
            "internal" => Some(Refusal::Internal),
            _ => None,
        }
    }
}

/// A reply from the GUI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Err {
        code: Refusal,
        message: Option<String>,
    },
}

impl Reply {
    pub fn line(&self) -> Vec<u8> {
        match self {
            Reply::Ok => b"ok\n".to_vec(),
            Reply::Err { code, message } => match message {
                Some(message) => {
                    format!("err {} {}\n", code.as_str(), hex_encode(message.as_bytes()))
                        .into_bytes()
                }
                None => format!("err {}\n", code.as_str()).into_bytes(),
            },
        }
    }
}

/// Builds `gitto-ipc 1 open <hex-path>\n`.
pub fn open_request(path: &Path) -> Vec<u8> {
    let mut line = format!("{PROTOCOL} open ").into_bytes();
    line.extend_from_slice(hex_encode(&path_bytes(path)).as_bytes());
    line.push(b'\n');
    line
}

/// Builds `gitto-ipc 1 activate -\n`.
pub fn activate_request() -> Vec<u8> {
    format!("{PROTOCOL} activate -\n").into_bytes()
}

/// Parses a request line, with its trailing newline.
pub fn parse_request(line: &[u8]) -> Result<Request, Refusal> {
    let line = line.strip_suffix(b"\n").ok_or(Refusal::BadRequest)?;
    let text = std::str::from_utf8(line).map_err(|_| Refusal::BadRequest)?;
    let mut parts = text.split(' ');
    if parts.next() != Some("gitto-ipc") {
        return Err(Refusal::UnsupportedVersion);
    }
    match parts.next() {
        Some("1") => {}
        Some(_) => return Err(Refusal::UnsupportedVersion),
        None => return Err(Refusal::BadRequest),
    }
    match parts.next() {
        Some("open") => {
            let encoded = parts.next().ok_or(Refusal::BadRequest)?;
            if parts.next().is_some() {
                return Err(Refusal::BadRequest);
            }
            let bytes = hex_decode(encoded).ok_or(Refusal::BadRequest)?;
            let path = path_from_bytes(&bytes);
            if !path.is_absolute() {
                return Err(Refusal::BadRequest);
            }
            Ok(Request::Open(path))
        }
        Some("activate") => {
            if parts.next() != Some("-") || parts.next().is_some() {
                return Err(Refusal::BadRequest);
            }
            Ok(Request::Activate)
        }
        _ => Err(Refusal::BadRequest),
    }
}

/// Parses a reply line, with its trailing newline.
pub fn parse_reply(line: &[u8]) -> Option<Reply> {
    let line = line.strip_suffix(b"\n")?;
    if line == b"ok" {
        return Some(Reply::Ok);
    }
    let text = std::str::from_utf8(line).ok()?;
    let mut parts = text.split(' ');
    if parts.next()? != "err" {
        return None;
    }
    let code = Refusal::parse(parts.next()?)?;
    let message = match parts.next() {
        None => None,
        Some(encoded) => Some(String::from_utf8_lossy(&hex_decode(encoded)?).into_owned()),
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Reply::Err { code, message })
}

/// Lower-case hex.
pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    encoded
}

/// Hex to bytes, accepting both cases.
pub fn hex_decode(encoded: &str) -> Option<Vec<u8>> {
    let digits = encoded.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some(nibble(pair[0])? << 4 | nibble(pair[1])?))
        .collect()
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// Path bytes as they travel over the wire.
#[cfg(unix)]
pub fn path_bytes(path: &Path) -> std::borrow::Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    std::borrow::Cow::Borrowed(path.as_os_str().as_bytes())
}

/// Path bytes as they travel over the wire.
#[cfg(not(unix))]
pub fn path_bytes(path: &Path) -> std::borrow::Cow<'_, [u8]> {
    std::borrow::Cow::Owned(path.to_string_lossy().into_owned().into_bytes())
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

/// Derives the socket path from an environment lookup.
///
/// macOS uses `$TMPDIR`; other Unix systems prefer `$XDG_RUNTIME_DIR`, then
/// `$TMPDIR`, then `/tmp`. A path that does not fit `sun_path` is an error
/// rather than silently moving elsewhere.
#[cfg(unix)]
pub fn socket_path(env: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, EndpointError> {
    let base = if cfg!(target_os = "macos") {
        env("TMPDIR").ok_or(EndpointError::MissingEnv("TMPDIR"))?
    } else {
        env("XDG_RUNTIME_DIR")
            .or_else(|| env("TMPDIR"))
            .unwrap_or_else(|| OsString::from("/tmp"))
    };
    let base = PathBuf::from(base);
    if !base.is_absolute() {
        return Err(EndpointError::NotAbsolute(base));
    }
    let path = base.join(SOCKET_DIR).join(SOCKET_FILE);
    if path_bytes(&path).len() >= sun_path_capacity() {
        return Err(EndpointError::TooLong(path));
    }
    Ok(path)
}

/// The socket path of this process.
#[cfg(unix)]
pub fn endpoint() -> Result<PathBuf, EndpointError> {
    socket_path(|name| std::env::var_os(name))
}

#[cfg(target_os = "macos")]
fn sun_path_capacity() -> usize {
    104
}

#[cfg(all(unix, not(target_os = "macos")))]
fn sun_path_capacity() -> usize {
    108
}

/// Failure deriving the endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndpointError {
    MissingEnv(&'static str),
    NotAbsolute(PathBuf),
    TooLong(PathBuf),
}

impl std::fmt::Display for EndpointError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EndpointError::MissingEnv(name) => write!(formatter, "{name} is not set"),
            EndpointError::NotAbsolute(path) => {
                write!(formatter, "{} is not absolute", path.display())
            }
            EndpointError::TooLong(path) => {
                write!(formatter, "socket path is too long: {}", path.display())
            }
        }
    }
}

/// Failure starting the server.
#[derive(Debug)]
pub enum ServerError {
    /// Another instance holds the lock; this process should forward instead.
    AlreadyRunning,
    Endpoint(EndpointError),
    Io(std::io::Error),
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServerError::AlreadyRunning => write!(formatter, "another gitto window is running"),
            ServerError::Endpoint(error) => write!(formatter, "{error}"),
            ServerError::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl From<std::io::Error> for ServerError {
    fn from(error: std::io::Error) -> Self {
        ServerError::Io(error)
    }
}

/// A running request server. Dropping it closes the socket.
pub struct Server {
    endpoint: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    _lock: File,
}

impl Server {
    /// Binds the endpoint and starts accepting requests.
    ///
    /// `handler` runs on the accept thread and must return quickly: it hands
    /// the request to the GUI and reports whether the request was accepted.
    pub fn start(
        handler: impl Fn(Request) -> Result<(), Refusal> + Send + 'static,
    ) -> Result<Server, ServerError> {
        let endpoint = endpoint().map_err(ServerError::Endpoint)?;
        Server::start_at(endpoint, handler)
    }

    /// Like [`Server::start`], at an explicit socket path (tests, and the
    /// headless verification runs).
    pub fn start_at(
        endpoint: PathBuf,
        handler: impl Fn(Request) -> Result<(), Refusal> + Send + 'static,
    ) -> Result<Server, ServerError> {
        let directory = endpoint
            .parent()
            .ok_or_else(|| ServerError::Io(std::io::Error::other("socket has no directory")))?;
        std::fs::create_dir_all(directory)?;
        let lock_path = directory.join(LOCK_FILE);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(_) => return Err(ServerError::AlreadyRunning),
        }
        // The lock is ours, so a socket file here is left over from a crash.
        #[cfg(unix)]
        {
            use std::os::unix::net::UnixListener;
            let _ = std::fs::remove_file(&endpoint);
            let listener = UnixListener::bind(&endpoint)?;
            listener.set_nonblocking(true)?;
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let thread = std::thread::spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            serve_connection(stream, &handler);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(30));
                        }
                        Err(_) => break,
                    }
                }
            });
            Ok(Server {
                endpoint,
                stop,
                thread: Some(thread),
                _lock: lock,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = handler;
            Err(ServerError::Io(std::io::Error::other(
                "the IPC server is implemented for Unix only",
            )))
        }
    }

    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }

    /// Stops accepting and removes the socket file.
    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

#[cfg(unix)]
fn serve_connection(
    mut stream: std::os::unix::net::UnixStream,
    handler: &impl Fn(Request) -> Result<(), Refusal>,
) {
    let reply = match read_line(&mut stream) {
        Ok(line) => match parse_request(&line) {
            Ok(Request::Open(path)) => match validate_directory(&path) {
                Ok(()) => match handler(Request::Open(path)) {
                    Ok(()) => Reply::Ok,
                    Err(code) => Reply::Err {
                        code,
                        message: None,
                    },
                },
                Err(code) => Reply::Err {
                    code,
                    message: None,
                },
            },
            Ok(Request::Activate) => match handler(Request::Activate) {
                Ok(()) => Reply::Ok,
                Err(code) => Reply::Err {
                    code,
                    message: None,
                },
            },
            Err(code) => Reply::Err {
                code,
                message: None,
            },
        },
        Err(code) => Reply::Err {
            code,
            message: None,
        },
    };
    let _ = stream.write_all(&reply.line());
    let _ = stream.flush();
}

#[cfg(unix)]
fn read_line(stream: &mut std::os::unix::net::UnixStream) -> Result<Vec<u8>, Refusal> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                line.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
                if line.len() > MAX_REQUEST_LINE {
                    return Err(Refusal::BadRequest);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Refusal::Unreadable),
        }
    }
    if line.is_empty() {
        return Err(Refusal::BadRequest);
    }
    Ok(line)
}

/// Rejects requests that cannot be a browsable directory before they reach the
/// window: missing paths, files, and directories outside any Git work tree.
fn validate_directory(path: &Path) -> Result<(), Refusal> {
    let metadata = std::fs::metadata(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => Refusal::NotADirectory,
        std::io::ErrorKind::PermissionDenied => Refusal::Unreadable,
        _ => Refusal::Unreadable,
    })?;
    if !metadata.is_dir() {
        return Err(Refusal::NotADirectory);
    }
    if !has_git_ancestor(path) {
        return Err(Refusal::NotARepository);
    }
    Ok(())
}

fn has_git_ancestor(path: &Path) -> bool {
    let mut current = Some(path);
    while let Some(directory) = current {
        if directory.join(".git").exists() {
            return true;
        }
        current = directory.parent();
    }
    false
}

/// Sends one request to a running instance and reads its reply.
#[cfg(unix)]
pub fn send(endpoint: &Path, line: &[u8]) -> std::io::Result<Reply> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(endpoint)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(line)?;
    stream.flush()?;
    let mut reply = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                reply.push(byte[0]);
                if byte[0] == b'\n' || reply.len() > 4096 {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(parse_reply(&reply).unwrap_or(Reply::Err {
        code: Refusal::Internal,
        message: Some("the running window sent an unreadable reply".to_owned()),
    }))
}

#[cfg(not(unix))]
pub fn send(_endpoint: &Path, _line: &[u8]) -> std::io::Result<Reply> {
    Err(std::io::Error::other(
        "the IPC client is implemented for Unix only",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_format_matches_the_launcher() {
        assert_eq!(
            open_request(Path::new("/tmp")),
            b"gitto-ipc 1 open 2f746d70\n".to_vec()
        );
        assert_eq!(activate_request(), b"gitto-ipc 1 activate -\n".to_vec());
        assert_eq!(hex_encode(b""), "");
        assert_eq!(hex_decode("2F746D70"), Some(b"/tmp".to_vec()));
    }

    #[test]
    fn requests_round_trip() {
        let path = PathBuf::from("/Users/me/project");
        assert_eq!(parse_request(&open_request(&path)), Ok(Request::Open(path)));
        assert_eq!(parse_request(&activate_request()), Ok(Request::Activate));
    }

    #[test]
    fn malformed_requests_are_refused() {
        assert_eq!(parse_request(b"ok\n"), Err(Refusal::UnsupportedVersion));
        assert_eq!(
            parse_request(b"gitto-ipc 2 open 2f\n"),
            Err(Refusal::UnsupportedVersion)
        );
        assert_eq!(
            parse_request(b"gitto-ipc 1 open\n"),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse_request(b"gitto-ipc 1 open 2f extra\n"),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse_request(b"gitto-ipc 1 open 2f"),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse_request(b"gitto-ipc 1 open 7a\n"),
            Err(Refusal::BadRequest),
            "relative paths are refused"
        );
        assert_eq!(
            parse_request(b"gitto-ipc 1 activate x\n"),
            Err(Refusal::BadRequest)
        );
        assert_eq!(
            parse_request(b"gitto-ipc 1 open zz\n"),
            Err(Refusal::BadRequest)
        );
    }

    #[test]
    fn replies_match_what_the_launcher_parses() {
        assert_eq!(Reply::Ok.line(), b"ok\n".to_vec());
        let refusal = Reply::Err {
            code: Refusal::NotARepository,
            message: Some("no repository here".to_owned()),
        };
        assert_eq!(
            refusal.line(),
            b"err not-a-repository 6e6f207265706f7369746f72792068657265\n".to_vec()
        );
        assert_eq!(parse_reply(&refusal.line()), Some(refusal));
        assert_eq!(
            parse_reply(b"err internal\n"),
            Some(Reply::Err {
                code: Refusal::Internal,
                message: None
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn socket_paths_follow_the_platform_rule() {
        let path = socket_path(|name| match name {
            "TMPDIR" => Some(OsString::from("/var/folders/x/T/")),
            "XDG_RUNTIME_DIR" => Some(OsString::from("/run/user/1000")),
            _ => None,
        })
        .expect("derive endpoint");
        if cfg!(target_os = "macos") {
            assert_eq!(path, PathBuf::from("/var/folders/x/T/gitto/ipc.sock"));
        } else {
            assert_eq!(path, PathBuf::from("/run/user/1000/gitto/ipc.sock"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_server_answers_requests_and_refuses_bad_ones() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("ipc.sock");
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let handler_seen = Arc::clone(&seen);
        let server = Server::start_at(socket.clone(), move |request| {
            handler_seen.lock().unwrap().push(request);
            Ok(())
        })
        .expect("start the server");

        assert_eq!(
            send(server.endpoint(), &open_request(&repo)).unwrap(),
            Reply::Ok
        );
        assert_eq!(
            send(server.endpoint(), &activate_request()).unwrap(),
            Reply::Ok
        );
        let missing = dir.path().join("missing");
        assert_eq!(
            send(server.endpoint(), &open_request(&missing)).unwrap(),
            Reply::Err {
                code: Refusal::NotADirectory,
                message: None
            }
        );
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(
            send(server.endpoint(), &open_request(&plain)).unwrap(),
            Reply::Err {
                code: Refusal::NotARepository,
                message: None
            }
        );
        assert_eq!(
            send(server.endpoint(), b"gitto-ipc 9 open 2f\n").unwrap(),
            Reply::Err {
                code: Refusal::UnsupportedVersion,
                message: None
            }
        );
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen, vec![Request::Open(repo), Request::Activate]);
        server.shutdown();
        assert!(!socket.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_second_server_reports_that_another_instance_runs() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("ipc.sock");
        let server = Server::start_at(socket.clone(), |_request| Ok(())).expect("first server");
        let second = Server::start_at(socket, |_request| Ok(()));
        assert!(matches!(second, Err(ServerError::AlreadyRunning)));
        server.shutdown();
    }
}
