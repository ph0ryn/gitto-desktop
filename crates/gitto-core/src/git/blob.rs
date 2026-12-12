//! Reading Git objects (`cat-file`).

use std::io::{BufRead, Read, Write};

use super::repo::Oid;
use super::{GitError, GitRunner};

/// Result of `cat-file --batch-check` for one object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ObjectCheck {
    Object { oid: Oid, kind: String, size: u64 },
    Missing,
}

/// Checks several object ids in one invocation.
pub(crate) fn batch_check(runner: &GitRunner, ids: &[Oid]) -> Result<Vec<ObjectCheck>, GitError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = String::with_capacity(ids.len() * 41);
    for id in ids {
        input.push_str(&id.to_hex());
        input.push('\n');
    }
    let stdout = runner.run_with_stdin(
        &[
            "cat-file",
            "--batch-check=%(objectname) %(objecttype) %(objectsize)",
        ],
        input.as_bytes(),
    )?;
    if !stdout.success() {
        return Err(GitError::Failed {
            status: stdout.status,
            stderr: stdout.stderr.trim().to_owned(),
        });
    }
    let mut checks = Vec::with_capacity(ids.len());
    let text = String::from_utf8_lossy(&stdout.stdout);
    for line in text.split('\n').filter(|line| !line.is_empty()) {
        if line.ends_with(" missing") {
            checks.push(ObjectCheck::Missing);
            continue;
        }
        let mut fields = line.split(' ');
        let oid = fields
            .next()
            .ok_or_else(|| GitError::parse("cat-file output without an object name"))?;
        let kind = fields
            .next()
            .ok_or_else(|| GitError::parse("cat-file output without an object type"))?;
        let size = fields
            .next()
            .ok_or_else(|| GitError::parse("cat-file output without an object size"))?;
        let oid = Oid::from_hex(oid)
            .map_err(|error| GitError::parse(format!("invalid object name: {error}")))?;
        let size = size
            .parse::<u64>()
            .map_err(|_| GitError::parse("invalid object size"))?;
        checks.push(ObjectCheck::Object {
            oid,
            kind: kind.to_owned(),
            size,
        });
    }
    if checks.len() != ids.len() {
        return Err(GitError::parse(
            "cat-file returned fewer objects than requested",
        ));
    }
    Ok(checks)
}

/// Checks one object.
pub(crate) fn object_check(runner: &GitRunner, id: Oid) -> Result<Option<(String, u64)>, GitError> {
    let mut checks = batch_check(runner, &[id])?;
    match checks.pop() {
        Some(ObjectCheck::Object { kind, size, .. }) => Ok(Some((kind, size))),
        Some(ObjectCheck::Missing) => Ok(None),
        None => Ok(None),
    }
}

/// One long-lived `cat-file --batch` child serving many blob reads.
///
/// Reading N blobs through one process replaces N `cat-file` invocations.
/// The child starts lazily on the first query and is killed on drop. After
/// [`BlobBatch::begin`] reports a blob, exactly its bytes plus the trailing
/// newline must be consumed ([`BlobBatch::take`], [`BlobBatch::skip_rest`],
/// [`BlobBatch::end`]) before the next query; `begin` resynchronises by
/// discarding any unconsumed rest.
pub(crate) struct BlobBatch {
    runner: GitRunner,
    child: Option<std::process::Child>,
    stdin: Option<std::process::ChildStdin>,
    stdout: Option<std::io::BufReader<std::process::ChildStdout>>,
    /// Bytes of the current object not yet consumed; 0 when between objects.
    remaining: u64,
    /// A blob header was read and its trailing newline is still owed.
    in_object: bool,
}

impl BlobBatch {
    pub(crate) fn new(runner: GitRunner) -> Self {
        Self {
            runner,
            child: None,
            stdin: None,
            stdout: None,
            remaining: 0,
            in_object: false,
        }
    }

    fn ensure_child(&mut self) -> Result<(), GitError> {
        if self.child.is_some() {
            return Ok(());
        }
        let mut child = self
            .runner
            .build_command(&[
                std::ffi::OsStr::new("cat-file"),
                std::ffi::OsStr::new("--batch"),
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        self.stdin = child.stdin.take();
        self.stdout = child.stdout.take().map(std::io::BufReader::new);
        self.child = Some(child);
        self.remaining = 0;
        self.in_object = false;
        Ok(())
    }

    fn kill_child(&mut self) {
        self.stdin = None;
        self.stdout = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.remaining = 0;
        self.in_object = false;
    }

    /// Starts reading one object: `Ok(Some(size))` for a blob whose bytes
    /// follow, `Ok(None)` when the object is missing locally.
    pub(crate) fn begin(&mut self, id: Oid) -> Result<Option<u64>, GitError> {
        match self.begin_inner(id) {
            Ok(size) => Ok(size),
            Err(error) => {
                self.kill_child();
                Err(error)
            }
        }
    }

    fn begin_inner(&mut self, id: Oid) -> Result<Option<u64>, GitError> {
        self.ensure_child()?;
        if self.in_object {
            self.end_inner()?;
        }
        let stdin = self.stdin.as_mut().expect("child just ensured");
        stdin
            .write_all(id.to_hex().as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        let mut line = String::new();
        let stdout = self.stdout.as_mut().expect("child just ensured");
        let read = stdout
            .read_line(&mut line)
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        if read == 0 {
            return Err(GitError::Unavailable(
                "cat-file --batch closed its output".to_owned(),
            ));
        }
        let line = line.trim_end();
        if line.ends_with(" missing") {
            self.in_object = false;
            self.remaining = 0;
            return Ok(None);
        }
        let mut fields = line.split(' ');
        let echoed = fields.next();
        let kind = fields.next();
        let size = fields.next();
        let (Some(echoed), Some(kind), Some(size)) = (echoed, kind, size) else {
            return Err(GitError::parse("cat-file --batch header without fields"));
        };
        if echoed != id.to_hex() || kind != "blob" {
            return Err(GitError::parse(format!(
                "cat-file --batch answered {line:?} for {}",
                id.to_hex()
            )));
        }
        let size: u64 = size
            .parse()
            .map_err(|_| GitError::parse("invalid object size from cat-file --batch"))?;
        self.in_object = true;
        self.remaining = size;
        Ok(Some(size))
    }

    /// Reads exactly `count` bytes of the current object.
    pub(crate) fn take(&mut self, count: usize) -> Result<Vec<u8>, GitError> {
        match self.take_inner(count) {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                self.kill_child();
                Err(error)
            }
        }
    }

    fn take_inner(&mut self, count: usize) -> Result<Vec<u8>, GitError> {
        let mut bytes = vec![0u8; count];
        let stdout = self
            .stdout
            .as_mut()
            .ok_or_else(|| GitError::Unavailable("cat-file --batch is not running".to_owned()))?;
        stdout
            .read_exact(&mut bytes)
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        self.remaining = self.remaining.saturating_sub(count as u64);
        Ok(bytes)
    }

    /// Consumes the rest of the current object and its trailing newline.
    pub(crate) fn end(&mut self) -> Result<(), GitError> {
        match self.end_inner() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.kill_child();
                Err(error)
            }
        }
    }

    fn end_inner(&mut self) -> Result<(), GitError> {
        if !self.in_object {
            return Ok(());
        }
        let mut left = self.remaining;
        let mut buffer = [0u8; 8192];
        while left > 0 {
            let want = (8192u64).min(left) as usize;
            let stdout = self.stdout.as_mut().ok_or_else(|| {
                GitError::Unavailable("cat-file --batch is not running".to_owned())
            })?;
            let read = stdout
                .read(&mut buffer[..want])
                .map_err(|error| GitError::Unavailable(error.to_string()))?;
            if read == 0 {
                return Err(GitError::Unavailable(
                    "cat-file --batch closed its output".to_owned(),
                ));
            }
            left -= read as u64;
        }
        let mut newline = [0u8; 1];
        let stdout = self
            .stdout
            .as_mut()
            .ok_or_else(|| GitError::Unavailable("cat-file --batch is not running".to_owned()))?;
        stdout
            .read_exact(&mut newline)
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        self.remaining = 0;
        self.in_object = false;
        Ok(())
    }
}

impl Drop for BlobBatch {
    fn drop(&mut self) {
        self.kill_child();
    }
}

/// Reads a blob's raw bytes.
pub(crate) fn read_blob(runner: &GitRunner, id: Oid) -> Result<Vec<u8>, GitError> {
    runner.run_ok(&["cat-file", "blob", &id.to_hex()])
}

/// Reads at most `limit` bytes of a blob and stops the child process.
pub(crate) fn read_blob_limited(
    runner: &GitRunner,
    id: Oid,
    limit: usize,
) -> Result<Vec<u8>, GitError> {
    runner.run_limited(&["cat-file", "blob", &id.to_hex()], limit)
}
