//! Reference resolution and commit relationships.

use super::repo::Oid;
use super::{GitError, GitRunner};

/// Resolves a revision to a commit id, or `None` when it does not exist.
///
/// The suffix `^{commit}` makes tags and other objects resolve to the commit
/// they point at.
pub(crate) fn resolve_commit(runner: &GitRunner, revision: &str) -> Result<Option<Oid>, GitError> {
    let spec = format!("{revision}^{{commit}}");
    let output = runner.run(&["rev-parse", "--verify", "--quiet", &spec])?;
    if !output.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Oid::from_hex(trimmed)
        .map(Some)
        .map_err(|error| GitError::parse(format!("invalid object name from rev-parse: {error}")))
}

/// Resolves `HEAD`, returning `None` for an unborn branch.
pub(crate) fn resolve_head(runner: &GitRunner) -> Result<Option<Oid>, GitError> {
    if let Some(commit) = resolve_commit(runner, "HEAD")? {
        return Ok(Some(commit));
    }
    // Distinguish an unborn branch from a ref whose object is missing locally.
    let symbolic = runner.run(&["symbolic-ref", "--quiet", "HEAD"])?;
    if !symbolic.success() {
        return Ok(None);
    }
    let reference = String::from_utf8_lossy(&symbolic.stdout).trim().to_owned();
    if let Some(commit) = resolve_commit(runner, &reference)? {
        return Ok(Some(commit));
    }
    if runner
        .run(&["show-ref", "--verify", "--quiet", &reference])?
        .success()
    {
        return Err(GitError::Failed {
            status: 1,
            stderr: format!("object for {reference} is not available locally"),
        });
    }
    Ok(None)
}

/// Resolves a reference, distinguishing a missing ref from a missing object.
pub(crate) fn resolve_ref(runner: &GitRunner, reference: &str) -> Result<Option<Oid>, GitError> {
    if let Some(commit) = resolve_commit(runner, reference)? {
        return Ok(Some(commit));
    }
    if runner
        .run(&["show-ref", "--verify", "--quiet", reference])?
        .success()
    {
        return Err(GitError::Failed {
            status: 1,
            stderr: format!("object for {reference} is not available locally"),
        });
    }
    Ok(None)
}

/// Parents recorded in the commit object itself.
///
/// `git log --format=%P` hides parents outside a shallow boundary, but the raw
/// commit object keeps them; that distinction decides whether a comparison is
/// possible (`docs/spec.md:47`).
pub(crate) fn commit_parents(runner: &GitRunner, commit: Oid) -> Result<Vec<Oid>, GitError> {
    let stdout = runner.run_ok(&["cat-file", "commit", &commit.to_hex()])?;
    let header_end = stdout
        .windows(2)
        .position(|window| window == b"\n\n")
        .unwrap_or(stdout.len());
    let mut parents = Vec::new();
    for line in stdout[..header_end].split(|byte| *byte == b'\n') {
        if let Some(rest) = line.strip_prefix(b"parent ") {
            let oid = Oid::from_hex_bytes(rest).map_err(|error| {
                GitError::parse(format!("invalid parent in commit object: {error}"))
            })?;
            parents.push(oid);
        }
    }
    Ok(parents)
}

/// All merge bases of two commits, in Git's order.
///
/// An empty result means the histories have no common ancestor. Two or more
/// results mean the base is ambiguous (criss-cross merges).
pub(crate) fn merge_bases(runner: &GitRunner, left: Oid, right: Oid) -> Result<Vec<Oid>, GitError> {
    let output = runner.run(&["merge-base", "--all", &left.to_hex(), &right.to_hex()])?;
    if output.status == 1 && output.stdout.is_empty() {
        return Ok(Vec::new());
    }
    if !output.success() {
        return Err(GitError::Failed {
            status: output.status,
            stderr: output.stderr.trim().to_owned(),
        });
    }
    let mut bases = Vec::new();
    for record in output.stdout.split(|byte| *byte == b'\n') {
        let text = String::from_utf8_lossy(record);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        bases.push(Oid::from_hex(text).map_err(|error| {
            GitError::parse(format!("invalid object name from merge-base: {error}"))
        })?);
    }
    Ok(bases)
}
