//! Core of the gitto desktop app: version resolution, comparisons, Git and
//! working-file reads, diffs, read state, history, search and change detection.
//!
//! The crate is independent of Rune and of window state. All APIs are
//! blocking; callers run them off the UI thread and decide which results are
//! still current. Reading never writes the repository: Git is invoked with
//! optional locks, lazy fetch, external diff and textconv disabled
//! (`docs/architecture.md:47`).

pub mod browse;
pub mod error;
pub mod git;
pub mod path;
pub mod watch;

pub use browse::changes::{ChangeList, ChangeRow, ChangeStatus, ChangesError, FileChange};
pub use browse::compare::{
    CompareMode, CompareSpec, Comparison, ComparisonKind, ResolveError, ViewRequest,
};
pub use browse::content::{
    Config, ContentError, ContentState, DEFAULT_BINARY_PROBE, DEFAULT_MAX_RAW_BYTES,
    DEFAULT_MAX_TEXT_BYTES, FileMode, FileView, ReadLimits, ReadSession, SideContent,
};
pub use browse::diff::{
    DiffLine, DiffOptions, DiffOutcome, DiffRow, DiffSide, Hunk, LineDiff, LineKind, NonTextReason,
    line_diff,
};
pub use browse::history::{CommitInfo, HistoryError, HistoryPage, HistoryRequest};
pub use browse::read_state::{
    ComparisonKey, ContentDigest, Presence, ReadKey, ReadStamp, ReadStateError, RegistrationId,
    SideStamp,
};
pub use browse::search::{
    SearchError, SearchHit, SearchPattern, SearchRequest, SearchResults, SearchScope,
    filter_file_names,
};
pub use browse::tree::{
    ChangeMark, FileEntry, FileTree, NodeKind, TreeError, TreeNode, TreeOptions,
};
pub use browse::version::{
    ConflictVersions, Endpoint, FileVersions, IndexStage, ResolvedEnd, VersionError, VersionPair,
    VersionRef,
};
pub use error::{CancelToken, ReadFailure, ReadOptions};
pub use git::repo::{
    DiscoverError, InvalidPathReason, ObjectFormat, Oid, OidError, Repository, RepositoryId,
};
pub use path::{PathError, RepoPath};
pub use watch::{ChangeSignal, WatchError, WatchEvent, WatchOptions, Watcher};
