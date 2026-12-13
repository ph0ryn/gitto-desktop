use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub id: u64,
    pub name: String,
    pub repository: PathBuf,
    pub worktree: PathBuf,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub last_opened: u64,
}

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

    pub fn remove(&mut self, id: u64) -> Option<Registration> {
        let index = self.entries.iter().position(|entry| entry.id == id)?;
        Some(self.entries.remove(index))
    }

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

fn display_name(worktree: &Path) -> String {
    worktree
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| worktree.display().to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenPlan {
    Focus {
        tab: u64,
    },
    Reopen {
        registration: u64,
        worktree: PathBuf,
    },
    Create {
        repository: PathBuf,
        worktree: PathBuf,
    },
    SwitchWorktree {
        tab: u64,
        registration: u64,
        current: PathBuf,
        candidate: PathBuf,
    },
}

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
