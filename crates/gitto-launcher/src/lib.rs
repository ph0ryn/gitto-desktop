//! `gitto` launcher library.
//!
//! The launcher validates one directory argument, hands its absolute path to a
//! running `gitto-desktop` over the user-local IPC endpoint, and starts the GUI
//! first when it is not running. It does not read Git data, does not link the
//! desktop or core crates, and does not own the IPC server: binding the
//! endpoint and keeping a single GUI alive are the app's job.
//!
//! The wire format is fixed by the repository contract:
//!
//! ```text
//! gitto-ipc 1 open <hex-encoded-absolute-path>\n
//! gitto-ipc 1 activate -\n
//! ```
//!
//! and the reply is `ok\n` or `err <code> [<hex-message>]\n`.

#![forbid(unsafe_code)]

pub mod cli;
pub mod client;
pub mod codec;
pub mod endpoint;
pub mod repo_probe;
pub mod spawn;

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

/// Longest directory path handed to the GUI (the request line is capped at
/// 16 KiB, which holds an 8 KiB path in hex).
pub const MAX_PATH_BYTES: usize = 8 * 1024;

/// How long the launcher waits for the endpoint after starting the GUI.
pub const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

/// How often the launcher retries the endpoint while waiting for the GUI.
pub const STARTUP_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long the launcher waits for the reply after sending the request.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(3);

/// A failure of the launcher, split by the exit code the CLI has to return.
#[derive(Debug)]
pub enum LauncherError {
    /// The arguments are not a single directory argument (exit code 2).
    Usage(String),
    /// The request could not be delivered (exit code 1).
    Runtime(String),
}

impl LauncherError {
    /// Process exit code for this failure.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) => 2,
            Self::Runtime(_) => 1,
        }
    }

    /// Message printed to standard error without the `gitto: ` prefix.
    pub fn message(&self) -> &str {
        match self {
            Self::Usage(message) | Self::Runtime(message) => message,
        }
    }
}

/// Validates the arguments and delivers an open request.
///
/// Returns as soon as the GUI accepts the request; the launcher does not wait
/// for the browsing session to end.
pub fn open_directory(args: &[OsString]) -> Result<(), LauncherError> {
    let target = cli::target(args)?;
    let endpoint =
        endpoint::endpoint().map_err(|error| LauncherError::Runtime(error.to_string()))?;
    let request = codec::open_request(&target);

    let reply = match client::deliver(&endpoint, &request) {
        Ok(reply) => reply,
        Err(client::DeliverError::NotRunning) => {
            spawn::launch().map_err(|error| LauncherError::Runtime(error.to_string()))?;
            client::deliver_when_ready(&endpoint, &request).map_err(deliver_error)?
        }
        Err(error) => return Err(deliver_error(error)),
    };

    accept(reply, &target)
}

fn deliver_error(error: client::DeliverError) -> LauncherError {
    use client::DeliverError;
    let message = match error {
        DeliverError::NotRunning => format!(
            "started the app but could not deliver the request within {}s",
            STARTUP_TIMEOUT.as_secs()
        ),
        DeliverError::Connect(cause) => {
            format!("cannot connect to the running app: {cause}")
        }
        DeliverError::ClosedEarly => "the app exited before accepting the request".to_owned(),
        DeliverError::NoResponse => "no response from the running app".to_owned(),
        DeliverError::UnexpectedReply => "unexpected reply from the app".to_owned(),
        DeliverError::Io(cause) => format!("cannot talk to the running app: {cause}"),
    };
    LauncherError::Runtime(message)
}

fn accept(reply: codec::Reply, target: &Path) -> Result<(), LauncherError> {
    match reply {
        codec::Reply::Ok => Ok(()),
        codec::Reply::Err { code, message } => Err(LauncherError::Runtime(reply_message(
            code,
            message.as_deref(),
            target,
        ))),
    }
}

fn reply_message(code: codec::ErrorCode, message: Option<&str>, target: &Path) -> String {
    use codec::ErrorCode;
    let path = target.display();
    match code {
        ErrorCode::UnsupportedVersion => match message {
            Some(version) => {
                format!("the app speaks protocol v1 only (got {version}); update both")
            }
            None => "the app speaks protocol v1 only; update both".to_owned(),
        },
        ErrorCode::BadRequest => match message {
            Some(message) => format!("the app rejected the request: {message}"),
            None => "the app rejected the request".to_owned(),
        },
        ErrorCode::NotADirectory => format!("not a directory: {path}"),
        ErrorCode::NotARepository => format!("not inside a Git repository: {path}"),
        ErrorCode::Unreadable => match message {
            Some(message) => message.to_owned(),
            None => format!("the app cannot read: {path}"),
        },
        ErrorCode::Internal => match message {
            Some(message) => message.to_owned(),
            None => "the app failed to accept the request".to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_errors_exit_with_two_and_runtime_errors_with_one() {
        assert_eq!(LauncherError::Usage("x".to_owned()).exit_code(), 2);
        assert_eq!(LauncherError::Runtime("x".to_owned()).exit_code(), 1);
    }

    #[test]
    fn an_ok_reply_accepts_the_request() {
        assert!(accept(codec::Reply::Ok, Path::new("/repo")).is_ok());
    }

    #[test]
    fn error_codes_become_launcher_messages() {
        let target = Path::new("/repo");
        let message = |code| reply_message(code, None, target);
        assert_eq!(
            message(codec::ErrorCode::NotADirectory),
            "not a directory: /repo"
        );
        assert_eq!(
            message(codec::ErrorCode::NotARepository),
            "not inside a Git repository: /repo"
        );
        assert_eq!(
            message(codec::ErrorCode::Unreadable),
            "the app cannot read: /repo"
        );
        assert_eq!(
            message(codec::ErrorCode::BadRequest),
            "the app rejected the request"
        );
        assert!(
            message(codec::ErrorCode::UnsupportedVersion).contains("protocol v1"),
            "unsupported-version must mention the protocol version"
        );
    }

    #[test]
    fn a_detail_from_the_app_is_used_in_the_message() {
        let target = Path::new("/repo");
        assert_eq!(
            reply_message(codec::ErrorCode::BadRequest, Some("weird path"), target),
            "the app rejected the request: weird path"
        );
        assert_eq!(
            reply_message(codec::ErrorCode::UnsupportedVersion, Some("2"), target),
            "the app speaks protocol v1 only (got 2); update both"
        );
        assert_eq!(
            reply_message(
                codec::ErrorCode::Unreadable,
                Some("permission denied"),
                target
            ),
            "permission denied"
        );
        assert_eq!(
            reply_message(codec::ErrorCode::Internal, Some("failed"), target),
            "failed"
        );
    }

    #[test]
    fn a_startup_timeout_names_the_configured_limit() {
        let error = deliver_error(client::DeliverError::NotRunning);
        assert!(
            error.message().contains("within 15s"),
            "{}",
            error.message()
        );
    }
}
