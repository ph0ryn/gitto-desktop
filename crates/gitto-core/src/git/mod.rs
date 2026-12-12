//! System Git access.
//!
//! Every Git call in `gitto-core` goes through [`GitRunner`], which centralizes
//! the read-only guarantees from `docs/architecture.md`: no optional locks, no
//! lazy fetch, no external diff, no textconv, no pager, no fsmonitor hook.
//! Calling out to the system `git` keeps `.gitignore`, attributes, rename
//! detection and merge-base semantics identical to what the user sees.

pub(crate) mod blob;
pub(crate) mod diffstat;
pub(crate) mod grep;
pub(crate) mod log;
pub(crate) mod repo;
pub(crate) mod rev;
pub(crate) mod status;
pub(crate) mod tree;

pub use repo::{
    DiscoverError, InvalidPathReason, ObjectFormat, Oid, OidError, Repository, RepositoryId,
};

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Failure of the Git subprocess itself.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git executable could not be started: {0}")]
    Unavailable(String),
    #[error("git failed with status {status}: {stderr}")]
    Failed { status: i32, stderr: String },
    #[error("git output could not be parsed: {reason}")]
    Parse { reason: String },
}

impl GitError {
    pub(crate) fn parse(reason: impl Into<String>) -> Self {
        GitError::Parse {
            reason: reason.into(),
        }
    }
}

/// Raw result of one Git invocation.
#[derive(Clone, Debug)]
pub(crate) struct GitOutput {
    pub stdout: Vec<u8>,
    pub status: i32,
    pub stderr: String,
}

impl GitOutput {
    pub(crate) fn success(&self) -> bool {
        self.status == 0
    }
}

/// Runs Git commands read-only in a fixed working directory.
#[derive(Clone, Debug)]
pub(crate) struct GitRunner {
    cwd: PathBuf,
}

/// Configuration forced on every invocation.
const FORCED_CONFIG: &[(&str, &str)] = &[
    // Never refresh the index stat cache or take optional locks.
    ("core.fsmonitor", "false"),
    // Never read into submodules (outside the registered root).
    ("submodule.recurse", "false"),
    // Stable, uncolored, unquoted output.
    ("color.ui", "false"),
    ("core.quotePath", "false"),
    ("core.pager", "cat"),
    // Raw diff output must carry full object names; Git abbreviates them when
    // a commit is passed explicitly.
    ("core.abbrev", "no"),
    ("advice.detachedHead", "false"),
];

/// Environment variables that would redirect Git away from the discovered repo.
const REMOVED_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
];

impl GitRunner {
    pub(crate) fn new(cwd: impl Into<PathBuf>) -> Self {
        Self { cwd: cwd.into() }
    }

    fn build_command(&self, args: &[&OsStr]) -> Command {
        let mut command = Command::new("git");
        command
            .arg("--no-pager")
            .arg("--no-optional-locks")
            .arg("--literal-pathspecs");
        if supports_no_lazy_fetch() {
            command.arg("--no-lazy-fetch");
        }
        for (key, value) in FORCED_CONFIG {
            command.arg("-c").arg(format!("{key}={value}"));
        }
        command.arg("-C").arg(&self.cwd);
        command.args(args);
        command
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_PAGER", "cat")
            .env("PAGER", "cat")
            .env("LC_ALL", "C")
            .env("LANG", "C");
        #[cfg(unix)]
        command.env("GIT_ASKPASS", "/bin/false");
        for name in REMOVED_ENV {
            command.env_remove(name);
        }
        command
    }

    /// Runs Git and returns its output whatever the exit status.
    pub(crate) fn run(&self, args: &[&str]) -> Result<GitOutput, GitError> {
        self.run_os(&args.iter().map(OsStr::new).collect::<Vec<_>>())
    }

    pub(crate) fn run_os(&self, args: &[&OsStr]) -> Result<GitOutput, GitError> {
        let output = self
            .build_command(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        Ok(GitOutput {
            stdout: output.stdout,
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// Runs Git with bytes on standard input.
    pub(crate) fn run_with_stdin(
        &self,
        args: &[&str],
        stdin: &[u8],
    ) -> Result<GitOutput, GitError> {
        let mut child = self
            .build_command(&args.iter().map(OsStr::new).collect::<Vec<_>>())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        if let Some(mut pipe) = child.stdin.take() {
            pipe.write_all(stdin)
                .map_err(|error| GitError::Unavailable(error.to_string()))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        Ok(GitOutput {
            stdout: output.stdout,
            status: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// Runs Git and maps a non-zero exit status to [`GitError::Failed`].
    pub(crate) fn run_ok(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let output = self.run(args)?;
        if output.success() {
            Ok(output.stdout)
        } else {
            Err(GitError::Failed {
                status: output.status,
                stderr: output.stderr,
            })
        }
    }

    /// Runs Git and keeps at most `limit` bytes of standard output.
    ///
    /// The child is killed once the limit is exceeded; this is used to probe
    /// huge blobs or files without reading them into memory.
    pub(crate) fn run_limited(&self, args: &[&str], limit: usize) -> Result<Vec<u8>, GitError> {
        let mut child = self
            .build_command(&args.iter().map(OsStr::new).collect::<Vec<_>>())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| GitError::Unavailable(error.to_string()))?;
        let mut collected = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let mut buffer = [0u8; 8192];
            while collected.len() < limit {
                let want = (limit - collected.len()).min(buffer.len());
                match stdout.read(&mut buffer[..want]) {
                    Ok(0) => break,
                    Ok(read) => collected.extend_from_slice(&buffer[..read]),
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(GitError::Unavailable(error.to_string()));
                    }
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        Ok(collected)
    }
}

/// Whether this Git understands `--no-lazy-fetch` (added in Git 2.46).
///
/// The environment variable `GIT_NO_LAZY_FETCH=1` is set for every call even
/// when the flag is unavailable; older Git simply ignores unknown environment
/// variables.
fn supports_no_lazy_fetch() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        Command::new("git")
            .arg("--no-lazy-fetch")
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    })
}

/// Splits NUL-separated output into records.
pub(crate) fn nul_records(bytes: &[u8]) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut records: Vec<&[u8]> = bytes.split(|byte| *byte == 0).collect();
    // `-z` output ends with a terminator, so the final element is empty.
    if records.last().is_some_and(|record| record.is_empty()) {
        records.pop();
    }
    records
}
