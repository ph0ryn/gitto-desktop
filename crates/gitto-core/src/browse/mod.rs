//! Browsing: comparisons, change lists, trees, contents, diffs, read state,
//! history and search.
//!
//! Everything here is independent of Rune and window state; callers own the
//! threads and the generation checks.

pub mod changes;
pub mod compare;
pub mod content;
pub mod diff;
pub mod history;
pub mod read_state;
pub mod search;
pub mod tree;
pub mod version;

pub use changes::{ChangeList, ChangeRow, ChangeStatus, ChangesError, FileChange};
pub use compare::{
    CompareMode, CompareSpec, Comparison, ComparisonKind, ResolveError, ViewRequest,
};
pub use content::{
    Config, ContentError, ContentState, DEFAULT_BINARY_PROBE, DEFAULT_MAX_RAW_BYTES,
    DEFAULT_MAX_TEXT_BYTES, FileMode, FileView, ReadLimits, ReadSession, SideContent,
};
pub use diff::{
    DiffLine, DiffOptions, DiffOutcome, DiffRow, DiffSide, Hunk, LineDiff, LineKind, NonTextReason,
    line_diff,
};
pub use history::{CommitInfo, HistoryError, HistoryPage, HistoryRequest};
pub use read_state::{
    ComparisonKey, ContentDigest, Presence, ReadKey, ReadStamp, ReadStateError, RegistrationId,
    SideStamp,
};
pub use search::{
    SearchError, SearchHit, SearchPattern, SearchRequest, SearchResults, SearchScope,
    filter_file_names,
};
pub use tree::{ChangeMark, FileEntry, FileTree, NodeKind, TreeError, TreeNode, TreeOptions};
pub use version::{
    ConflictVersions, Endpoint, FileVersions, IndexStage, ResolvedEnd, VersionError, VersionPair,
    VersionRef,
};
