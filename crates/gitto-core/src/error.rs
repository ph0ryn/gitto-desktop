use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::browse::content::ReadLimits;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    NotFound,
    PermissionDenied,
    NotRegular,
    Io(String),
    ObjectMissing,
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
