//! Encoding of open requests and decoding of replies.
//!
//! One connection carries one line request and one line reply. The request is
//! `gitto-ipc 1 open <hex-path>` where `<hex-path>` is the lower-case hex of
//! the path bytes (Unix: `OsStr` bytes, Windows: the UTF-8 of the wide path).
//! Hex avoids escaping rules and keeps non-UTF-8 paths intact. The reply is
//! `ok` or `err <code>`.

use std::borrow::Cow;
use std::path::Path;

/// Protocol prefix shared by every request line.
pub const PROTOCOL: &str = "gitto-ipc 1";

/// Upper bound for a request line, including the newline.
pub const MAX_REQUEST_LINE: usize = 16 * 1024;

/// Upper bound for a reply line, including the newline.
pub const MAX_REPLY_LINE: usize = 4 * 1024;

/// A reply the launcher can understand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// The GUI accepted the request and owns it from now on.
    Ok,
    /// The GUI rejected the request with a protocol error code.
    Err(ErrorCode),
}

/// Error codes the GUI may answer with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    UnsupportedVersion,
    BadRequest,
    NotADirectory,
    NotARepository,
    Unreadable,
    Internal,
}

impl ErrorCode {
    /// The wire spelling of this code.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedVersion => "unsupported-version",
            Self::BadRequest => "bad-request",
            Self::NotADirectory => "not-a-directory",
            Self::NotARepository => "not-a-repository",
            Self::Unreadable => "unreadable",
            Self::Internal => "internal",
        }
    }

    /// Parses the wire spelling of a code.
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "unsupported-version" => Some(Self::UnsupportedVersion),
            "bad-request" => Some(Self::BadRequest),
            "not-a-directory" => Some(Self::NotADirectory),
            "not-a-repository" => Some(Self::NotARepository),
            "unreadable" => Some(Self::Unreadable),
            "internal" => Some(Self::Internal),
            _ => None,
        }
    }
}

/// Builds `gitto-ipc 1 open <hex>\n` for `path`.
pub fn open_request(path: &Path) -> Vec<u8> {
    let mut line = format!("{PROTOCOL} open ").into_bytes();
    line.extend_from_slice(hex_encode(&path_bytes(path)).as_bytes());
    line.push(b'\n');
    line
}

/// Builds `gitto-ipc 1 activate\n`, used to bring the running app forward.
pub fn activate_request() -> Vec<u8> {
    format!("{PROTOCOL} activate\n").into_bytes()
}

/// Lower-case hex encoding of `bytes`.
pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    encoded
}

/// Decodes a reply line including its trailing newline.
///
/// Returns `None` for anything that is not `ok\n` or `err <known-code>\n`,
/// including a line without a trailing newline.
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
    let code = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some(Reply::Err(ErrorCode::parse(code)?))
}

/// Path bytes as they are sent over the wire.
#[cfg(unix)]
pub fn path_bytes(path: &Path) -> Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    Cow::Borrowed(path.as_os_str().as_bytes())
}

/// Path bytes as they are sent over the wire.
#[cfg(windows)]
pub fn path_bytes(path: &Path) -> Cow<'_, [u8]> {
    Cow::Owned(path.to_string_lossy().into_owned().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn hex_encodes_lower_case() {
        assert_eq!(hex_encode(b""), "");
        assert_eq!(hex_encode(b"/tmp"), "2f746d70");
        assert_eq!(hex_encode(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
    }

    #[test]
    fn open_request_has_the_contract_shape() {
        assert_eq!(
            open_request(Path::new("/tmp")),
            b"gitto-ipc 1 open 2f746d70\n".to_vec()
        );
    }

    #[test]
    fn activate_request_has_the_contract_shape() {
        assert_eq!(activate_request(), b"gitto-ipc 1 activate\n".to_vec());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_paths_survive_hex_encoding() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let path = PathBuf::from(OsStr::from_bytes(b"/tmp/\xff\xfe"));
        assert_eq!(
            path_bytes(&path).as_ref(),
            b"/tmp/\xff\xfe",
            "non-UTF-8 paths must be sent as raw bytes"
        );
        assert_eq!(
            open_request(&path),
            b"gitto-ipc 1 open 2f746d702ffffe\n".to_vec()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_are_encoded_as_utf8() {
        assert_eq!(path_bytes(Path::new(r"C:\tmp")).as_ref(), b"C:\\tmp");
    }

    #[test]
    fn replies_are_parsed() {
        assert_eq!(parse_reply(b"ok\n"), Some(Reply::Ok));
        assert_eq!(
            parse_reply(b"err not-a-repository\n"),
            Some(Reply::Err(ErrorCode::NotARepository))
        );
        for code in [
            ErrorCode::UnsupportedVersion,
            ErrorCode::BadRequest,
            ErrorCode::NotADirectory,
            ErrorCode::NotARepository,
            ErrorCode::Unreadable,
            ErrorCode::Internal,
        ] {
            assert_eq!(ErrorCode::parse(code.as_str()), Some(code));
        }
    }

    #[test]
    fn malformed_replies_are_rejected() {
        for line in [
            &b""[..],
            b"ok",
            b"ok\r\n",
            b"OK\n",
            b"gitto-ipc 1 ok\n",
            b"err\n",
            b"err \n",
            b"err unknown-code\n",
            b"err internal extra\n",
            b"\xff\n",
        ] {
            assert_eq!(parse_reply(line), None, "{line:?}");
        }
    }
}
