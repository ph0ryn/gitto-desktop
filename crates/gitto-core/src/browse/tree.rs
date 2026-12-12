//! File tree with change marks propagated to parent directories.

use std::collections::BTreeMap;
use std::fs;

use crate::browse::changes::{ChangeStatus, ChangesError};
use crate::browse::content::FileMode;
use crate::browse::version::ResolvedEnd;
use crate::error::ReadOptions;
use crate::git::GitError;
use crate::git::repo::Repository;
use crate::git::tree;
use crate::path::RepoPath;

use super::compare::Comparison;

/// Kind of node in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Directory,
    File,
    Symlink,
    Submodule,
}

/// Change marks of one path, aggregated for directories.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeMark {
    pub staged: Option<ChangeStatus>,
    pub unstaged: Option<ChangeStatus>,
    pub conflicted: bool,
}

impl ChangeMark {
    pub fn is_changed(&self) -> bool {
        self.staged.is_some() || self.unstaged.is_some() || self.conflicted
    }

    fn merge(&mut self, other: &ChangeMark) {
        if self.staged.is_none() {
            self.staged = other.staged;
        }
        if self.unstaged.is_none() {
            self.unstaged = other.unstaged;
        }
        self.conflicted |= other.conflicted;
    }
}

/// One node of the file tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub path: RepoPath,
    pub name: String,
    pub kind: NodeKind,
    pub mark: Option<ChangeMark>,
    pub children: Vec<TreeNode>,
}

/// The tree of one comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTree {
    pub roots: Vec<TreeNode>,
    pub file_count: usize,
}

/// Tree construction options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeOptions {
    pub include_unmodified: bool,
}

impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            include_unmodified: true,
        }
    }
}

/// One file of a version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: RepoPath,
    pub mode: FileMode,
}

/// Failure building a tree.
#[derive(Debug, thiserror::Error)]
pub enum TreeError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Changes(#[from] ChangesError),
    #[error("could not inspect {path}: {message}")]
    Io { path: String, message: String },
}

impl Repository {
    /// Builds the tree of the comparison target, completes deleted paths and
    /// propagates marks to parent directories (`docs/spec.md:49,55`).
    pub fn tree(
        &self,
        comparison: &Comparison,
        options: &ReadOptions,
        tree_options: TreeOptions,
    ) -> Result<FileTree, TreeError> {
        let changes = self.changes(comparison, options)?;
        self.tree_with_changes(comparison, &changes, tree_options)
    }

    /// Builds the tree from an already-read change list, so a caller that
    /// displays the changes does not pay for reading them twice.
    pub fn tree_with_changes(
        &self,
        comparison: &Comparison,
        changes: &crate::browse::changes::ChangeList,
        tree_options: TreeOptions,
    ) -> Result<FileTree, TreeError> {
        let base = self.all_files(comparison.new)?;

        Ok(FileTree::from_entries(base, changes, tree_options))
    }
}

impl FileTree {
    /// Combine the target files and change marks after independent reads.
    pub fn from_entries(
        base: Vec<FileEntry>,
        changes: &crate::browse::changes::ChangeList,
        tree_options: TreeOptions,
    ) -> Self {
        let mut marks: BTreeMap<RepoPath, ChangeMark> = BTreeMap::new();
        let mut deleted_modes: BTreeMap<RepoPath, FileMode> = BTreeMap::new();
        for change in &changes.changes {
            let Some(path) = change.new_path.clone().or_else(|| change.old_path.clone()) else {
                continue;
            };
            let mark = marks.entry(path.clone()).or_default();
            match change.row {
                crate::browse::changes::ChangeRow::Staged => mark.staged = Some(change.status),
                crate::browse::changes::ChangeRow::Unstaged => mark.unstaged = Some(change.status),
                crate::browse::changes::ChangeRow::Single => {
                    if change.status == ChangeStatus::Conflicted {
                        mark.conflicted = true;
                    } else if change.status == ChangeStatus::Untracked {
                        mark.unstaged = Some(change.status);
                    } else {
                        mark.staged = Some(change.status);
                    }
                }
            }
            if change.status == ChangeStatus::Deleted
                && let Some(mode) = change.old_mode
            {
                deleted_modes.insert(path, mode);
            }
        }

        let mut files: BTreeMap<RepoPath, (NodeKind, Option<ChangeMark>)> = BTreeMap::new();
        for entry in base {
            let mark = marks.get(&entry.path).cloned();
            if !tree_options.include_unmodified && mark.is_none() {
                continue;
            }
            files.insert(entry.path, (kind_of(entry.mode), mark));
        }
        for (path, mark) in &marks {
            files.entry(path.clone()).or_insert_with(|| {
                (
                    kind_of(*deleted_modes.get(path).unwrap_or(&FileMode::Regular)),
                    Some(mark.clone()),
                )
            });
        }

        let mut directories: BTreeMap<RepoPath, Option<ChangeMark>> = BTreeMap::new();
        for (path, (_, mark)) in &files {
            let mut parent = path.parent();
            while let Some(directory) = parent {
                let entry = directories.entry(directory.clone()).or_default();
                if let Some(mark) = mark {
                    entry.get_or_insert_with(ChangeMark::default).merge(mark);
                }
                parent = directory.parent();
            }
        }

        let roots = assemble(&files, &directories);
        let file_count = files.len();
        FileTree { roots, file_count }
    }
}

impl Repository {
    /// Lists the files of one version.
    ///
    /// The working tree yields tracked files that still exist plus untracked
    /// files that are not ignored; the index hides unmerged stages. The
    /// returned paths are already root-relative.
    pub fn all_files(&self, end: ResolvedEnd) -> Result<Vec<FileEntry>, TreeError> {
        let runner = self.runner();
        match end {
            ResolvedEnd::Empty => Ok(Vec::new()),
            ResolvedEnd::Commit(commit) => Ok(tree::ls_tree(&runner, commit)?
                .into_iter()
                .map(|entry| FileEntry {
                    path: entry.path,
                    mode: entry.mode,
                })
                .collect()),
            ResolvedEnd::Index => Ok(tree::ls_index(&runner)?
                .into_iter()
                .filter(|entry| entry.stage == 0)
                .map(|entry| FileEntry {
                    path: entry.path,
                    mode: entry.mode,
                })
                .collect()),
            ResolvedEnd::Worktree => {
                let index = tree::ls_index(&runner)?;
                let mut modes: BTreeMap<RepoPath, FileMode> = index
                    .into_iter()
                    .filter(|entry| entry.stage == 0)
                    .map(|entry| (entry.path, entry.mode))
                    .collect();
                let mut files = Vec::new();
                for path in tree::list_worktree_paths(&runner)? {
                    let full = self.worktree().join(path.to_path_buf());
                    let metadata = match fs::symlink_metadata(&full) {
                        Ok(metadata) => metadata,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            // Deleted from disk: the change list adds it as a
                            // deleted node instead.
                            continue;
                        }
                        Err(error) => {
                            return Err(TreeError::Io {
                                path: path.display(),
                                message: error.to_string(),
                            });
                        }
                    };
                    let mode = worktree_mode(&metadata, modes.remove(&path));
                    files.push(FileEntry { path, mode });
                }
                Ok(files)
            }
        }
    }
}

fn worktree_mode(metadata: &fs::Metadata, index_mode: Option<FileMode>) -> FileMode {
    if metadata.file_type().is_symlink() {
        return FileMode::Symlink;
    }
    if metadata.is_dir() {
        return FileMode::Submodule;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 != 0 {
            return FileMode::Executable;
        }
    }
    index_mode.unwrap_or(FileMode::Regular)
}

fn kind_of(mode: FileMode) -> NodeKind {
    match mode {
        FileMode::Regular | FileMode::Executable => NodeKind::File,
        FileMode::Symlink => NodeKind::Symlink,
        FileMode::Submodule => NodeKind::Submodule,
    }
}

type FileMap = BTreeMap<RepoPath, (NodeKind, Option<ChangeMark>)>;

fn assemble(
    files: &FileMap,
    directories: &BTreeMap<RepoPath, Option<ChangeMark>>,
) -> Vec<TreeNode> {
    let mut nodes: Vec<TreeNode> = Vec::with_capacity(files.len() + directories.len());
    for (path, mark) in directories {
        nodes.push(TreeNode {
            path: path.clone(),
            name: path.name_display(),
            kind: NodeKind::Directory,
            mark: mark.clone(),
            children: Vec::new(),
        });
    }
    for (path, (kind, mark)) in files {
        nodes.push(TreeNode {
            path: path.clone(),
            name: path.name_display(),
            kind: *kind,
            mark: mark.clone(),
            children: Vec::new(),
        });
    }
    nodes.sort_by(|left, right| left.path.cmp(&right.path));

    let mut children: BTreeMap<RepoPath, Vec<usize>> = BTreeMap::new();
    let mut roots = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        match node.path.parent() {
            Some(parent) => children.entry(parent).or_default().push(index),
            None => roots.push(index),
        }
    }
    build_tree(&nodes, &children, roots)
}

fn build_tree(
    nodes: &[TreeNode],
    children: &BTreeMap<RepoPath, Vec<usize>>,
    indices: Vec<usize>,
) -> Vec<TreeNode> {
    indices
        .into_iter()
        .map(|index| {
            let mut node = nodes[index].clone();
            if node.kind == NodeKind::Directory
                && let Some(child_indices) = children.get(&node.path)
            {
                node.children = build_tree(nodes, children, child_indices.clone());
            }
            node
        })
        .collect()
}
