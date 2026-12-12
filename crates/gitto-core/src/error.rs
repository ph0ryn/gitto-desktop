//! Shared error and cancellation types.
//!
//! Reading failures are values, not errors: a file that cannot be read must be
//! distinguishable from an empty file and from a version that does not exist
//! (`docs/architecture.md`: "欠損と読み取り失敗を空の結果に置き換えない").

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::browse::content::ReadLimits;

/// Why a single file or object could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    /// The path or object does not exist in this version.
    NotFound,
    /// The operating system denied access.
    PermissionDenied,
    /// The path exists but is not a regular file (for example a directory).
    NotRegular,
    /// Any other I/O failure.
    Io(String),
    /// Git reports the object as missing locally.
    ObjectMissing,
    /// The stored bytes could not be decoded as expected.
    Decode(String),
}

impl std::fmt::Display for ReadFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadFailure::NotFound => f.write_str("not found"),
            ReadFailure::PermissionDenied => f.write_str("permission denied"),
            ReadFailure::NotRegular => f.write_str("not a regular file"),
            ReadFailure::Io(message) => write!(f, "i/o error: {message}"),
            ReadFailure::ObjectMissing => f.write_str("object is missing locally"),
            ReadFailure::Decode(message) => write!(f, "decode error: {message}"),
        }
    }
}

impl std::error::Error for ReadFailure {}

impl From<std::io::Error> for ReadFailure {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::NotFound => ReadFailure::NotFound,
            std::io::ErrorKind::PermissionDenied => ReadFailure::PermissionDenied,
            _ => ReadFailure::Io(error.to_string()),
        }
    }
}

/// Cooperative cancellation shared between the GUI and a running read.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Limits and cancellation applied to multi-file reads.
#[derive(Clone, Debug, Default)]
pub struct ReadOptions {
    pub limits: ReadLimits,
    pub cancel: Option<CancelToken>,
}

impl ReadOptions {
    pub fn new(limits: ReadLimits) -> Self {
        Self {
            limits,
            cancel: None,
        }
    }

    pub fn with_cancel(mut self, cancel: CancelToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(CancelToken::is_cancelled)
    }
}
