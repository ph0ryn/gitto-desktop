//! Client side of the launcher ↔ GUI protocol.
//!
//! One connection carries one request line and one reply line. The launcher
//! never binds or listens on the endpoint; a socket that nobody listens on
//! (`ENOENT` / `ECONNREFUSED` on Unix) simply means "the app is not running",
//! which sends the caller to the GUI startup path. Other connection errors are
//! environment failures and are reported without trying to start the app
//! again, so the launcher does not loop on the same failure.
//!
//! The first connection attempt has no explicit timer: `std` has no connect
//! timeout for Unix sockets, and a local connect either succeeds at once or
//! fails at once with `ENOENT` / `ECONNREFUSED`. The 300 ms budget from the
//! design is covered by those classifications instead of a timer; a stalled
//! listener (full backlog) is reported as a connection error instead of being
//! mistaken for a stopped app.

use std::io;
use std::time::{Duration, Instant};

use crate::codec::{self, MAX_REPLY_LINE, Reply};
use crate::endpoint::Endpoint;
use crate::{REPLY_TIMEOUT, STARTUP_POLL_INTERVAL, STARTUP_TIMEOUT};

/// Why a request could not be delivered.
#[derive(Debug)]
pub enum DeliverError {
    /// The endpoint does not exist, i.e. the GUI is not running.
    NotRunning,
    /// The endpoint exists but cannot be used (permissions, wrong socket).
    Connect(io::Error),
    /// The peer closed the connection before answering.
    ClosedEarly,
    /// The peer did not answer within the reply timeout.
    NoResponse,
    /// The peer answered with something that is not `ok` / `err <code> [<hex>]`.
    UnexpectedReply,
    /// The request or reply could not be transferred.
    Io(io::Error),
}

/// Sends `request` and waits for the reply with the default timeout.
pub fn deliver(endpoint: &Endpoint, request: &[u8]) -> Result<Reply, DeliverError> {
    deliver_with_timeout(endpoint, request, REPLY_TIMEOUT)
}

/// Retries while the GUI is starting, then gives up.
///
/// The retry loop only swallows [`DeliverError::NotRunning`]; every other
/// failure is returned immediately.
pub fn deliver_when_ready(endpoint: &Endpoint, request: &[u8]) -> Result<Reply, DeliverError> {
    deliver_until(endpoint, request, STARTUP_TIMEOUT, STARTUP_POLL_INTERVAL)
}

fn deliver_until(
    endpoint: &Endpoint,
    request: &[u8],
    timeout: Duration,
    interval: Duration,
) -> Result<Reply, DeliverError> {
    let deadline = Instant::now() + timeout;
    loop {
        match deliver(endpoint, request) {
            Ok(reply) => return Ok(reply),
            Err(DeliverError::NotRunning) => {}
            Err(error) => return Err(error),
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(DeliverError::NotRunning);
        }
        std::thread::sleep(interval.min(remaining));
    }
}

#[cfg(unix)]
mod platform {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::time::Duration;

    use super::{DeliverError, MAX_REPLY_LINE, Reply, codec};
    use crate::endpoint::Endpoint;

    /// Sends `request` and reads the reply, with an explicit reply timeout.
    pub fn deliver_with_timeout(
        endpoint: &Endpoint,
        request: &[u8],
        reply_timeout: Duration,
    ) -> Result<Reply, DeliverError> {
        let mut stream = UnixStream::connect(socket_path(endpoint)).map_err(connect_error)?;
        stream
            .set_read_timeout(Some(reply_timeout))
            .map_err(DeliverError::Io)?;
        stream
            .set_write_timeout(Some(reply_timeout))
            .map_err(DeliverError::Io)?;

        stream.write_all(request).map_err(exchange_error)?;

        let mut reader = BufReader::new(stream.take(MAX_REPLY_LINE as u64 + 1));
        let mut line = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => Err(DeliverError::ClosedEarly),
            Ok(_) => {
                if line.last() != Some(&b'\n') {
                    return Err(if line.len() > MAX_REPLY_LINE {
                        DeliverError::UnexpectedReply
                    } else {
                        DeliverError::ClosedEarly
                    });
                }
                if line.len() > MAX_REPLY_LINE {
                    return Err(DeliverError::UnexpectedReply);
                }
                codec::parse_reply(&line).ok_or(DeliverError::UnexpectedReply)
            }
            Err(error) if is_timeout(&error) => Err(DeliverError::NoResponse),
            Err(error) => Err(exchange_error(error)),
        }
    }

    fn socket_path(endpoint: &Endpoint) -> &Path {
        match endpoint {
            Endpoint::Socket(path) => path,
        }
    }

    fn connect_error(error: std::io::Error) -> DeliverError {
        match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                DeliverError::NotRunning
            }
            _ => DeliverError::Connect(error),
        }
    }

    /// A peer that hangs up mid-exchange is a closed connection, not a broken
    /// environment. Linux reports a reset where macOS reports end of file, so
    /// both the write and the read side map the same failures here.
    pub(super) fn exchange_error(error: std::io::Error) -> DeliverError {
        match error.kind() {
            std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::UnexpectedEof => DeliverError::ClosedEarly,
            _ => DeliverError::Io(error),
        }
    }

    fn is_timeout(error: &std::io::Error) -> bool {
        matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        )
    }
}

#[cfg(windows)]
mod platform {
    use std::fs::OpenOptions;
    use std::io::{Read, Write};
    use std::time::Duration;

    use super::{DeliverError, MAX_REPLY_LINE, Reply, codec};
    use crate::endpoint::Endpoint;

    /// Sends `request` and reads the reply from the named pipe.
    ///
    /// The named pipe API in `std` has no read timeout, so `reply_timeout` is
    /// accepted for symmetry and is not applied here. The GUI server for the
    /// pipe is not implemented yet, so in practice this only reports that the
    /// app is not running.
    pub fn deliver_with_timeout(
        endpoint: &Endpoint,
        request: &[u8],
        _reply_timeout: Duration,
    ) -> Result<Reply, DeliverError> {
        let Endpoint::Pipe(name) = endpoint;
        let mut pipe = OpenOptions::new()
            .read(true)
            .write(true)
            .open(name)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => DeliverError::NotRunning,
                _ => DeliverError::Connect(error),
            })?;

        pipe.write_all(request)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::UnexpectedEof => DeliverError::ClosedEarly,
                _ => DeliverError::Io(error),
            })?;

        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            match pipe.read(&mut byte) {
                Ok(0) => break,
                Ok(_) => {
                    if line.len() >= MAX_REPLY_LINE {
                        return Err(DeliverError::UnexpectedReply);
                    }
                    line.push(byte[0]);
                    if byte[0] == b'\n' {
                        break;
                    }
                }
                Err(error) => return Err(DeliverError::Io(error)),
            }
        }

        if line.last() != Some(&b'\n') {
            return Err(DeliverError::ClosedEarly);
        }
        codec::parse_reply(&line).ok_or(DeliverError::UnexpectedReply)
    }
}

pub use platform::deliver_with_timeout;

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT_SOCKET: AtomicU32 = AtomicU32::new(0);

    fn socket_endpoint() -> (Endpoint, PathBuf) {
        let number = NEXT_SOCKET.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "gitto-launcher-ipc-{}-{number}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        (Endpoint::Socket(path.clone()), path)
    }

    fn serve_once(
        listener: UnixListener,
        expected: &[u8],
        reply: &[u8],
    ) -> std::thread::JoinHandle<()> {
        let expected = expected.to_vec();
        let reply = reply.to_vec();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept one connection");
            let mut request = String::new();
            BufReader::new(stream.try_clone().expect("clone stream"))
                .read_line(&mut request)
                .expect("read request line");
            assert_eq!(request.as_bytes(), expected);
            (&stream).write_all(&reply).expect("write reply");
        })
    }

    #[test]
    fn delivers_the_request_and_reads_ok() {
        let (endpoint, path) = socket_endpoint();
        let listener = UnixListener::bind(&path).expect("bind test socket");
        let request = codec::open_request(std::path::Path::new("/tmp"));
        let server = serve_once(listener, &request, b"ok\n");

        assert_eq!(deliver(&endpoint, &request).expect("reply"), Reply::Ok);
        server.join().expect("server thread");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn error_codes_are_returned_to_the_caller() {
        let (endpoint, path) = socket_endpoint();
        let listener = UnixListener::bind(&path).expect("bind test socket");
        let request = codec::open_request(std::path::Path::new("/tmp"));
        let server = serve_once(listener, &request, b"err not-a-repository\n");

        assert_eq!(
            deliver(&endpoint, &request).expect("reply"),
            Reply::Err {
                code: codec::ErrorCode::NotARepository,
                message: None,
            }
        );
        server.join().expect("server thread");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_missing_socket_means_the_app_is_not_running() {
        let (endpoint, path) = socket_endpoint();
        let error = deliver(&endpoint, b"gitto-ipc 1 activate -\n").expect_err("no listener");
        assert!(matches!(error, DeliverError::NotRunning));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_error_message_is_decoded_from_the_reply() {
        let (endpoint, path) = socket_endpoint();
        let listener = UnixListener::bind(&path).expect("bind test socket");
        let request = codec::open_request(std::path::Path::new("/tmp"));
        let server = serve_once(listener, &request, b"err internal 6f6f7073\n");

        assert_eq!(
            deliver(&endpoint, &request).expect("reply"),
            Reply::Err {
                code: codec::ErrorCode::Internal,
                message: Some("oops".to_owned()),
            }
        );
        server.join().expect("server thread");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_closed_connection_is_reported() {
        let (endpoint, path) = socket_endpoint();
        let listener = UnixListener::bind(&path).expect("bind test socket");
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept one connection");
            drop(stream);
        });

        let error =
            deliver(&endpoint, b"gitto-ipc 1 activate -\n").expect_err("connection closed early");
        assert!(
            matches!(error, DeliverError::ClosedEarly | DeliverError::NoResponse),
            "{error:?}"
        );
        server.join().expect("server thread");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_silent_app_times_out() {
        let (endpoint, path) = socket_endpoint();
        let listener = UnixListener::bind(&path).expect("bind test socket");
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept one connection");
            std::thread::sleep(Duration::from_millis(200));
            drop(stream);
        });

        let error = deliver_with_timeout(
            &endpoint,
            b"gitto-ipc 1 activate -\n",
            Duration::from_millis(20),
        )
        .expect_err("no reply within the timeout");
        assert!(matches!(error, DeliverError::NoResponse), "{error:?}");
        server.join().expect("server thread");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn waiting_gives_up_with_not_running() {
        let (endpoint, path) = socket_endpoint();
        let error = deliver_until(
            &endpoint,
            b"gitto-ipc 1 activate -\n",
            Duration::from_millis(50),
            Duration::from_millis(10),
        )
        .expect_err("no socket ever appears");
        assert!(matches!(error, DeliverError::NotRunning));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_reset_failure_counts_as_a_closed_connection() {
        // Linux resets the connection for a peer that closes with unread request
        // bytes, so the same failure class arrives on the read side where macOS
        // reports end of file.
        let error = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        assert!(matches!(
            platform::exchange_error(error),
            DeliverError::ClosedEarly
        ));
    }

    #[test]
    fn waiting_delivers_once_the_socket_appears() {
        let (endpoint, path) = socket_endpoint();
        let late_path = path.clone();
        let server = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let listener = UnixListener::bind(&late_path).expect("bind test socket");
            let (stream, _) = listener.accept().expect("accept one connection");
            (&stream).write_all(b"ok\n").expect("write reply");
        });

        let reply = deliver_until(
            &endpoint,
            b"gitto-ipc 1 activate -\n",
            Duration::from_secs(2),
            Duration::from_millis(10),
        )
        .expect("reply after the socket appears");
        assert_eq!(reply, Reply::Ok);
        server.join().expect("server thread");
        let _ = std::fs::remove_file(&path);
    }
}
