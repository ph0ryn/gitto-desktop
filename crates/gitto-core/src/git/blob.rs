//! Reading Git objects (`cat-file`).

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
