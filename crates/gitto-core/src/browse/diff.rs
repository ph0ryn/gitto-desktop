//! Line diffing as a pure function over two [`SideContent`] values.
//!
//! The diff does not touch Git or the file system, so it can be tested
//! directly. `similar` provides the line sequence alignment; the module only
//! adds line numbers, hunks and the mapping rules from `docs/spec.md:57`.

use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::error::ReadFailure;
use crate::path::RepoPath;

use super::content::{ContentState, SideContent};

/// Kind of one diff line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Deleted,
    Added,
}

/// One line of a diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// 1-based line in the old version; `None` for added lines.
    pub old_line: Option<u32>,
    /// 1-based line in the new version; `None` for deleted lines.
    pub new_line: Option<u32>,
    /// Line text without the line terminator.
    pub text: Vec<u8>,
    /// True when the version ends without a newline after this line.
    pub no_trailing_newline: bool,
}

/// A hunk of contiguous diff lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub lines: Vec<DiffLine>,
}

/// A full line diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineDiff {
    pub old_path: Option<RepoPath>,
    pub new_path: Option<RepoPath>,
    pub hunks: Vec<Hunk>,
    pub additions: u32,
    pub deletions: u32,
    pub old_line_count: u32,
    pub new_line_count: u32,
    /// Every line in order; hunks are a view over this.
    lines: Vec<DiffLine>,
}

/// One row of the split view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRow {
    pub old: Option<DiffLine>,
    pub new: Option<DiffLine>,
}

/// Diff options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffOptions {
    pub context: u32,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self { context: 3 }
    }
}

/// Result of diffing two sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffOutcome {
    Text(LineDiff),
    NotText {
        reason: NonTextReason,
    },
    Unavailable {
        side: DiffSide,
        failure: ReadFailure,
    },
}

/// Which side a problem came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffSide {
    Old,
    New,
}

/// Why two versions cannot be shown as a line diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NonTextReason {
    Binary { side: DiffSide },
    TooLarge { side: DiffSide, size: u64 },
}

impl LineDiff {
    /// Rows for the split (side-by-side) view: deleted lines are paired with
    /// added lines in order, context lines are paired with themselves.
    pub fn rows(&self) -> impl Iterator<Item = DiffRow> + '_ {
        let mut rows = Vec::new();
        for hunk in &self.hunks {
            let mut deleted: Vec<&DiffLine> = Vec::new();
            let mut added: Vec<&DiffLine> = Vec::new();
            for line in &hunk.lines {
                match line.kind {
                    LineKind::Context => {
                        flush_rows(&mut deleted, &mut added, &mut rows);
                        rows.push(DiffRow {
                            old: Some(line.clone()),
                            new: Some(line.clone()),
                        });
                    }
                    LineKind::Deleted => deleted.push(line),
                    LineKind::Added => added.push(line),
                }
            }
            flush_rows(&mut deleted, &mut added, &mut rows);
        }
        rows.into_iter()
    }

    /// Rebuilds the hunks with a different amount of context without re-reading
    /// the file (`docs/spec.md:57`).
    pub fn with_context(&self, context: u32) -> LineDiff {
        LineDiff {
            old_path: self.old_path.clone(),
            new_path: self.new_path.clone(),
            hunks: build_hunks(&self.lines, context),
            additions: self.additions,
            deletions: self.deletions,
            old_line_count: self.old_line_count,
            new_line_count: self.new_line_count,
            lines: self.lines.clone(),
        }
    }

    /// All lines in order, ignoring hunk boundaries.
    pub fn lines(&self) -> &[DiffLine] {
        &self.lines
    }
}

/// Diffs two versions. Paths are taken from each version, so renames map
/// deleted lines to the old path and added lines to the new path.
pub fn line_diff(old: &SideContent, new: &SideContent, options: DiffOptions) -> DiffOutcome {
    // Identical text: every line is context and no hunk can exist, so the
    // alignment pass has nothing to contribute.
    if let (ContentState::Text { bytes: old_bytes }, ContentState::Text { bytes: new_bytes }) =
        (&old.state, &new.state)
        && old_bytes == new_bytes
    {
        let lines: Vec<DiffLine> = split_lines(old_bytes)
            .into_iter()
            .enumerate()
            .map(|(index, key)| DiffLine {
                kind: LineKind::Context,
                old_line: Some(index as u32 + 1),
                new_line: Some(index as u32 + 1),
                text: key.text.to_vec(),
                no_trailing_newline: !key.ends_with_newline,
            })
            .collect();
        let line_count = lines.len() as u32;
        return DiffOutcome::Text(LineDiff {
            old_path: Some(old.version.path().clone()),
            new_path: Some(new.version.path().clone()),
            hunks: Vec::new(),
            additions: 0,
            deletions: 0,
            old_line_count: line_count,
            new_line_count: line_count,
            lines,
        });
    }

    // A submodule line is formatted at call time so [`LineKey`] can borrow.
    let mut old_submodule = String::new();
    let mut new_submodule = String::new();
    let Some(old_lines) = side_lines(&old.state, &mut old_submodule) else {
        return non_text(&old.state, DiffSide::Old);
    };
    let Some(new_lines) = side_lines(&new.state, &mut new_submodule) else {
        return non_text(&new.state, DiffSide::New);
    };

    let ops = capture_diff_slices(Algorithm::Myers, &old_lines, &new_lines);

    let mut lines = Vec::new();
    let mut additions = 0u32;
    let mut deletions = 0u32;
    for op in &ops {
        match *op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for offset in 0..len {
                    let old_line = old_index + offset;
                    let new_line = new_index + offset;
                    lines.push(build_line(
                        LineKind::Context,
                        old_line,
                        new_line,
                        &old_lines[old_line],
                    ));
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                for offset in 0..old_len {
                    let old_line = old_index + offset;
                    lines.push(build_line(
                        LineKind::Deleted,
                        old_line,
                        usize::MAX,
                        &old_lines[old_line],
                    ));
                    deletions += 1;
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for offset in 0..new_len {
                    let new_line = new_index + offset;
                    lines.push(build_line(
                        LineKind::Added,
                        usize::MAX,
                        new_line,
                        &new_lines[new_line],
                    ));
                    additions += 1;
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                for offset in 0..old_len {
                    let old_line = old_index + offset;
                    lines.push(build_line(
                        LineKind::Deleted,
                        old_line,
                        usize::MAX,
                        &old_lines[old_line],
                    ));
                    deletions += 1;
                }
                for offset in 0..new_len {
                    let new_line = new_index + offset;
                    lines.push(build_line(
                        LineKind::Added,
                        usize::MAX,
                        new_line,
                        &new_lines[new_line],
                    ));
                    additions += 1;
                }
            }
        }
    }

    let hunks = build_hunks(&lines, options.context);
    DiffOutcome::Text(LineDiff {
        old_path: Some(old.version.path().clone()),
        new_path: Some(new.version.path().clone()),
        hunks,
        additions,
        deletions,
        old_line_count: old_lines.len() as u32,
        new_line_count: new_lines.len() as u32,
        lines,
    })
}

fn build_line(kind: LineKind, old_index: usize, new_index: usize, line: &LineKey<'_>) -> DiffLine {
    DiffLine {
        kind,
        old_line: (old_index != usize::MAX).then(|| old_index as u32 + 1),
        new_line: (new_index != usize::MAX).then(|| new_index as u32 + 1),
        text: line.text.to_vec(),
        no_trailing_newline: !line.ends_with_newline,
    }
}

fn build_hunks(lines: &[DiffLine], context: u32) -> Vec<Hunk> {
    let context = context as usize;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.kind != LineKind::Context {
            let start = index.saturating_sub(context);
            let end = (index + context + 1).min(lines.len());
            match ranges.last_mut() {
                Some((_, last_end)) if start <= *last_end => {
                    *last_end = (*last_end).max(end);
                }
                _ => ranges.push((start, end)),
            }
        }
    }

    let mut hunks = Vec::with_capacity(ranges.len());
    let mut old_seen = 0u32;
    let mut new_seen = 0u32;
    let mut cursor = 0usize;
    for (start, end) in ranges {
        // Count old and new lines in the gap before this hunk.
        while cursor < start {
            let line = &lines[cursor];
            if line.old_line.is_some() {
                old_seen += 1;
            }
            if line.new_line.is_some() {
                new_seen += 1;
            }
            cursor += 1;
        }
        let slice = &lines[start..end];
        let mut old_count = 0u32;
        let mut new_count = 0u32;
        let mut old_start = None;
        let mut new_start = None;
        for line in slice {
            if let Some(old_line) = line.old_line {
                old_count += 1;
                if old_start.is_none() {
                    old_start = Some(old_line);
                }
            }
            if let Some(new_line) = line.new_line {
                new_count += 1;
                if new_start.is_none() {
                    new_start = Some(new_line);
                }
            }
        }
        hunks.push(Hunk {
            old_start: old_start.unwrap_or(old_seen),
            old_count,
            new_start: new_start.unwrap_or(new_seen),
            new_count,
            lines: slice.to_vec(),
        });
        old_seen += old_count;
        new_seen += new_count;
        cursor = end;
    }
    hunks
}

fn flush_rows<'a>(
    deleted: &mut Vec<&'a DiffLine>,
    added: &mut Vec<&'a DiffLine>,
    rows: &mut Vec<DiffRow>,
) {
    let count = deleted.len().max(added.len());
    for index in 0..count {
        rows.push(DiffRow {
            old: deleted.get(index).map(|line| (*line).clone()),
            new: added.get(index).map(|line| (*line).clone()),
        });
    }
    deleted.clear();
    added.clear();
}

fn non_text(state: &ContentState, side: DiffSide) -> DiffOutcome {
    match state {
        ContentState::Unreadable { failure } => DiffOutcome::Unavailable {
            side,
            failure: failure.clone(),
        },
        ContentState::Binary { .. } => DiffOutcome::NotText {
            reason: NonTextReason::Binary { side },
        },
        ContentState::TooLarge { size, .. } => DiffOutcome::NotText {
            reason: NonTextReason::TooLarge { side, size: *size },
        },
        // `side_lines` only returns `None` for the cases above.
        _ => DiffOutcome::NotText {
            reason: NonTextReason::Binary { side },
        },
    }
}

/// Line text plus whether it was terminated, so a change of the final newline
/// is reported like Git does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct LineKey<'a> {
    text: &'a [u8],
    ends_with_newline: bool,
}

/// Returns `None` when the content cannot be shown as lines.
fn side_lines<'a>(state: &'a ContentState, submodule: &'a mut String) -> Option<Vec<LineKey<'a>>> {
    match state {
        ContentState::Absent => Some(Vec::new()),
        ContentState::Text { bytes } => Some(split_lines(bytes)),
        ContentState::Symlink { target } => Some(split_lines(target)),
        ContentState::Submodule { commit } => {
            submodule.clear();
            submodule.push_str("Subproject commit ");
            submodule.push_str(&commit.to_hex());
            let text: &'a String = submodule;
            Some(vec![LineKey {
                text: text.as_bytes(),
                ends_with_newline: false,
            }])
        }
        ContentState::Binary { .. }
        | ContentState::TooLarge { .. }
        | ContentState::Unreadable { .. } => None,
    }
}

fn split_lines(bytes: &[u8]) -> Vec<LineKey<'_>> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            lines.push(LineKey {
                text: &bytes[start..index],
                ends_with_newline: true,
            });
            start = index + 1;
        }
    }
    if start < bytes.len() {
        lines.push(LineKey {
            text: &bytes[start..],
            ends_with_newline: false,
        });
    }
    lines
}
