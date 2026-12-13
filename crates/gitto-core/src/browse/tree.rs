//! File tree with change marks propagated to parent directories.

use super::changes::{ChangeList, FileChange};
use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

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
        // With unmodified files hidden, the tree contains exactly the change
        // paths, so listing the whole version would be thrown away.
        let base = if tree_options.include_unmodified {
            self.all_files(comparison.new)?
        } else {
            change_entries(changes)
        };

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
        Self::build(base, &changes.changes, tree_options)
    }

    fn build<'a>(
        base: Vec<FileEntry>,
        changes: impl IntoIterator<Item = &'a FileChange>,
        tree_options: TreeOptions,
    ) -> Self {
        let mut marks: BTreeMap<RepoPath, ChangeMark> = BTreeMap::new();
        let mut deleted_modes: BTreeMap<RepoPath, FileMode> = BTreeMap::new();
        for change in changes {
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
                if let Some(slot) = directories.get_mut(&directory) {
                    if let Some(mark) = mark {
                        slot.get_or_insert_with(ChangeMark::default).merge(mark);
                        // The ancestors are registered, but the mark still
                        // has to reach them.
                        parent = directory.parent();
                        continue;
                    }
                    // Registered directories always have their ancestors
                    // registered too, so nothing is left to visit.
                    break;
                }
                let mut slot = None;
                if let Some(mark) = mark {
                    slot.get_or_insert_with(ChangeMark::default).merge(mark);
                }
                directories.insert(directory.clone(), slot);
                parent = directory.parent();
            }
        }

        let file_count = files.len();
        let roots = assemble(files, directories);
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
                let root = self.worktree();
                for path in tree::list_worktree_paths(&runner)? {
                    let full = join_relative(root, &path);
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

/// Joins a repository-relative path onto the work tree root with a single
/// allocation (`to_path_buf` plus `join` would allocate twice).
fn join_relative(root: &std::path::Path, path: &RepoPath) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        root.join(OsStr::from_bytes(path.as_bytes()))
    }
    #[cfg(not(unix))]
    {
        root.join(path.to_path_buf())
    }
}

fn kind_of(mode: FileMode) -> NodeKind {
    match mode {
        FileMode::Regular | FileMode::Executable => NodeKind::File,
        FileMode::Symlink => NodeKind::Symlink,
        FileMode::Submodule => NodeKind::Submodule,
    }
}

type FileMap = BTreeMap<RepoPath, (NodeKind, Option<ChangeMark>)>;

/// Target-version entries built from the change rows alone; the mode of the
/// last row for a path matches the version the comparison points at.
fn change_entries(changes: &crate::browse::changes::ChangeList) -> Vec<FileEntry> {
    let mut modes: BTreeMap<RepoPath, FileMode> = BTreeMap::new();
    for change in &changes.changes {
        let Some(path) = change.new_path.clone().or_else(|| change.old_path.clone()) else {
            continue;
        };
        let mode = if change.status == ChangeStatus::Deleted {
            change.old_mode
        } else {
            change.new_mode.or(change.old_mode)
        }
        .unwrap_or(FileMode::Regular);
        modes.insert(path, mode);
    }
    modes
        .into_iter()
        .map(|(path, mode)| FileEntry { path, mode })
        .collect()
}

fn assemble(files: FileMap, directories: BTreeMap<RepoPath, Option<ChangeMark>>) -> Vec<TreeNode> {
    // One sorted map of every node; the iteration order is already the order
    // the previous clone-and-re-sort pass produced.
    let mut nodes: FileMap = files;
    for (path, mark) in directories {
        nodes.insert(path, (NodeKind::Directory, mark));
    }

    let mut children: BTreeMap<Option<RepoPath>, Vec<TreeNode>> = BTreeMap::new();
    for (path, (kind, mark)) in nodes {
        let parent = path.parent();
        let name = path.name_display();
        children.entry(parent).or_default().push(TreeNode {
            path,
            name,
            kind,
            mark,
            children: Vec::new(),
        });
    }
    build_tree(&mut children, None)
}

fn build_tree(
    children: &mut BTreeMap<Option<RepoPath>, Vec<TreeNode>>,
    parent: Option<RepoPath>,
) -> Vec<TreeNode> {
    let Some(mut nodes) = children.remove(&parent) else {
        return Vec::new();
    };
    for node in &mut nodes {
        if node.kind == NodeKind::Directory {
            node.children = build_tree(children, Some(node.path.clone()));
        }
    }
    nodes
}

/// Marks propagate to ancestors, never to sibling roots. A weak reference
/// in the session lets evicting a tab release all its nodes.
#[derive(Debug)]
pub struct TreeSnapshot {
    pub file_count: usize,
    roots: Vec<Arc<Root>>,
}

#[derive(Debug)]
struct Root {
    fingerprint: blake3::Hash,
    count: usize,
    node: TreeNode,
}

impl TreeSnapshot {
    pub fn roots(&self) -> impl DoubleEndedIterator<Item = &TreeNode> + Clone {
        self.roots.iter().map(|root| &root.node)
    }
}

#[derive(Default)]
struct Group<'a> {
    files: Vec<FileEntry>,
    changes: Vec<&'a FileChange>,
}

impl Group<'_> {
    // Include the inputs FileTree::build uses. Line counts and content
    // digests change on saves but do not affect the tree.
    fn fingerprint(&self) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(&self.files.len().to_le_bytes());
        for file in &self.files {
            hash.update(file.path.as_bytes())
                .update(&[0, file.mode as u8]);
        }
        for change in &self.changes {
            let path = change
                .new_path
                .as_ref()
                .or(change.old_path.as_ref())
                .unwrap();
            hash.update(path.as_bytes()).update(&[
                0,
                change.row as u8,
                change.status as u8,
                change.old_mode.map_or(u8::MAX, |mode| mode as u8),
            ]);
        }
        hash.finalize()
    }
}

impl super::content::ReadSession {
    /// Revalidate membership and modes even after missed watcher events,
    /// but rebuild only roots whose tree inputs changed.
    pub fn refresh_tree(
        &mut self,
        files: Vec<FileEntry>,
        changes: &ChangeList,
    ) -> Arc<TreeSnapshot> {
        fn name(path: &RepoPath) -> &[u8] {
            path.as_bytes().split(|b| *b == b'/').next().unwrap()
        }
        let mut groups = BTreeMap::<Vec<u8>, Group>::new();
        for file in files {
            groups
                .entry(name(&file.path).to_vec())
                .or_default()
                .files
                .push(file);
        }
        for change in &changes.changes {
            if let Some(path) = change.new_path.as_ref().or(change.old_path.as_ref()) {
                groups
                    .entry(name(path).to_vec())
                    .or_default()
                    .changes
                    .push(change);
            }
        }
        let previous = self.tree.upgrade();
        let mut roots = Vec::with_capacity(groups.len());
        for (name, group) in groups {
            let fingerprint = group.fingerprint();
            if let Some(old) = &previous
                && let Ok(index) = old
                    .roots
                    .binary_search_by(|root| root.node.path.as_bytes().cmp(&name))
                && old.roots[index].fingerprint == fingerprint
            {
                roots.push(old.roots[index].clone());
                continue;
            }
            let mut tree = FileTree::build(group.files, group.changes, TreeOptions::default());
            roots.push(Arc::new(Root {
                fingerprint,
                count: tree.file_count,
                node: tree.roots.pop().expect("nonempty root group"),
            }));
        }
        let snapshot = Arc::new(TreeSnapshot {
            file_count: roots.iter().map(|root| root.count).sum(),
            roots,
        });
        self.tree = Arc::downgrade(&snapshot);
        snapshot
    }
}
