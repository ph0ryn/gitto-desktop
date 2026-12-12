//! Repository registrations and the decision of what an open request does.
//!
//! A registration owns one repository, identified by its shared Git directory,
//! and the working directory the user chose to browse. Opening the same
//! repository again resolves to an existing registration, and switching its
//! working directory needs confirmation while a tab is open on the old one
//! (`docs/spec.md:7-17`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// One registered repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub id: u64,
    /// Directory name shown in the tab and the registration list.
    pub name: String,
    /// Shared Git directory; two worktrees of one repository share it.
    pub repository: PathBuf,
    /// Working directory this registration browses.
    pub worktree: PathBuf,
    #[serde(default)]
    pub pinned: bool,
    /// Monotonic use counter, newest highest.
    #[serde(default)]
    pub last_opened: u64,
}

/// The registered repositories, in registration order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    entries: Vec<Registration>,
}

impl Registry {
    pub fn entries(&self) -> &[Registration] {
        &self.entries
    }

    pub fn get(&self, id: u64) -> Option<&Registration> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Registration> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    pub fn find_repository(&self, repository: &Path) -> Option<&Registration> {
        self.entries
            .iter()
            .find(|entry| entry.repository == repository)
    }

    /// Registers a repository, or refreshes the worktree of the existing one.
    /// Returns the registration id and whether it was new.
    pub fn register(&mut self, repository: &Path, worktree: &Path, now: u64) -> (u64, bool) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.repository == repository)
        {
            entry.worktree = worktree.to_path_buf();
            entry.name = display_name(worktree);
            entry.last_opened = now;
            return (entry.id, false);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.entries.push(Registration {
            id,
            name: display_name(worktree),
            repository: repository.to_path_buf(),
            worktree: worktree.to_path_buf(),
            pinned: false,
            last_opened: now,
        });
        (id, true)
    }

    /// Points a registration at another working directory and marks it used.
    pub fn set_worktree(&mut self, id: u64, worktree: &Path, now: u64) {
        if let Some(entry) = self.get_mut(id) {
            entry.worktree = worktree.to_path_buf();
            entry.name = display_name(worktree);
            entry.last_opened = now;
        }
    }

    pub fn touch(&mut self, id: u64, now: u64) {
        if let Some(entry) = self.get_mut(id) {
            entry.last_opened = now;
        }
    }

    pub fn set_pinned(&mut self, id: u64, pinned: bool) {
        if let Some(entry) = self.get_mut(id) {
            entry.pinned = pinned;
        }
    }

    pub fn move_pin(&mut self, from: usize, to: usize) {
        let positions: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.pinned.then_some(i))
            .collect();
        let entry = self.entries.remove(positions[from]);
        self.entries.insert(positions[to], entry);
    }

    /// Removes a registration. The repository on disk is untouched.
    pub fn remove(&mut self, id: u64) -> Option<Registration> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        Some(self.entries.remove(index))
    }

    /// Registrations ordered as the New Tab list shows them: pinned first, then
    /// most recently used.
    pub fn ordered(&self) -> Vec<&Registration> {
        let mut ordered: Vec<&Registration> = self.entries.iter().collect();
        ordered.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.last_opened.cmp(&a.last_opened))
                .then(a.id.cmp(&b.id))
        });
        ordered
    }
}

/// Directory name used as the display name.
fn display_name(worktree: &Path) -> String {
    worktree
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| worktree.display().to_string())
}

/// What an open request should do after the path resolved to a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenPlan {
    /// The repository already has an open tab at the requested worktree.
    Focus { tab: u64 },
    /// The repository is registered and closed: reopen at the requested worktree.
    Reopen {
        registration: u64,
        worktree: PathBuf,
    },
    /// A repository that is not registered yet.
    Create {
        repository: PathBuf,
        worktree: PathBuf,
    },
    /// The repository is open at another working directory (`docs/spec.md:14`).
    SwitchWorktree {
        tab: u64,
        registration: u64,
        current: PathBuf,
        candidate: PathBuf,
    },
}

/// Decides what opening `worktree` of `repository` does.
///
/// `open_tab` is the tab currently showing this repository, with its worktree.
pub fn plan_open(
    registry: &Registry,
    open_tab: Option<(u64, PathBuf)>,
    repository: &Path,
    worktree: &Path,
) -> OpenPlan {
    match (registry.find_repository(repository), open_tab) {
        (None, _) => OpenPlan::Create {
            repository: repository.to_path_buf(),
            worktree: worktree.to_path_buf(),
        },
        (Some(entry), Some((tab, current))) => {
            if current == worktree {
                OpenPlan::Focus { tab }
            } else {
                OpenPlan::SwitchWorktree {
                    tab,
                    registration: entry.id,
                    current,
                    candidate: worktree.to_path_buf(),
                }
            }
        }
        (Some(entry), None) => OpenPlan::Reopen {
            registration: entry.id,
            worktree: worktree.to_path_buf(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        PathBuf::from("/repos/.git")
    }

    #[test]
    fn the_first_open_registers_a_repository() {
        let mut registry = Registry::default();
        assert_eq!(
            plan_open(&registry, None, &repo(), Path::new("/work/gitto")),
            OpenPlan::Create {
                repository: repo(),
                worktree: PathBuf::from("/work/gitto")
            }
        );
        let (id, created) = registry.register(&repo(), Path::new("/work/gitto"), 1);
        assert!(created);
        assert_eq!(
            registry.get(id).map(|entry| entry.name.as_str()),
            Some("gitto")
        );
        assert_eq!(
            plan_open(&registry, None, &repo(), Path::new("/work/gitto")),
            OpenPlan::Reopen {
                registration: id,
                worktree: PathBuf::from("/work/gitto")
            }
        );
    }

    #[test]
    fn a_second_worktree_of_one_repository_keeps_one_registration() {
        let mut registry = Registry::default();
        let (id, _) = registry.register(&repo(), Path::new("/work/gitto"), 1);
        let (again, created) = registry.register(&repo(), Path::new("/work/gitto-next"), 2);
        assert_eq!(id, again);
        assert!(!created);
        assert_eq!(registry.entries().len(), 1);
        assert_eq!(
            registry.get(id).map(|entry| entry.worktree.as_path()),
            Some(Path::new("/work/gitto-next"))
        );
    }

    #[test]
    fn an_open_repository_focuses_its_tab() {
        let mut registry = Registry::default();
        let (id, _) = registry.register(&repo(), Path::new("/work/gitto"), 1);
        assert_eq!(
            plan_open(
                &registry,
                Some((7, PathBuf::from("/work/gitto"))),
                &repo(),
                Path::new("/work/gitto")
            ),
            OpenPlan::Focus { tab: 7 }
        );
        assert_eq!(
            plan_open(
                &registry,
                Some((7, PathBuf::from("/work/gitto"))),
                &repo(),
                Path::new("/work/other")
            ),
            OpenPlan::SwitchWorktree {
                tab: 7,
                registration: id,
                current: PathBuf::from("/work/gitto"),
                candidate: PathBuf::from("/work/other")
            }
        );
    }

    #[test]
    fn a_closed_registration_reopens_at_the_requested_worktree() {
        let mut registry = Registry::default();
        let (id, _) = registry.register(&repo(), Path::new("/work/gitto"), 1);
        assert_eq!(
            plan_open(&registry, None, &repo(), Path::new("/work/gitto")),
            OpenPlan::Reopen {
                registration: id,
                worktree: PathBuf::from("/work/gitto")
            }
        );
    }

    #[test]
    fn removing_a_registration_leaves_the_repository() {
        let mut registry = Registry::default();
        let (id, _) = registry.register(&repo(), Path::new("/work/gitto"), 1);
        assert!(registry.remove(id).is_some());
        assert!(registry.get(id).is_none());
        assert!(registry.remove(id).is_none());
    }

    #[test]
    fn pinned_and_recent_entries_come_first() {
        let mut registry = Registry::default();
        let (a, _) = registry.register(Path::new("/r/a"), Path::new("/w/a"), 1);
        let (b, _) = registry.register(Path::new("/r/b"), Path::new("/w/b"), 2);
        let (c, _) = registry.register(Path::new("/r/c"), Path::new("/w/c"), 3);
        registry.set_pinned(c, true);
        let ids: Vec<u64> = registry.ordered().iter().map(|entry| entry.id).collect();
        assert_eq!(ids, vec![c, b, a]);
    }
}
