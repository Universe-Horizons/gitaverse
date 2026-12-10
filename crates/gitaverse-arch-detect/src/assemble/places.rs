//! Where a fact belongs: "a fact's place is its evidence path: the element it belongs to is the
//! one whose root directory is the nearest ancestor of that path" (design.md §6.5).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_arch_model::ElementId;

/// The roots of containers and components.
#[derive(Debug, Default)]
pub(crate) struct Places {
    /// The containers made from source, by root directory.
    pub(crate) containers: BTreeMap<Arc<str>, BTreeSet<ElementId>>,
    /// The components, by root directory.
    pub(crate) components: BTreeMap<Arc<str>, ElementId>,
}

/// Whether `dir` is `path` or one of its ancestors (`""` is every path's).
pub(crate) fn contains(dir: &str, path: &str) -> bool {
    dir.is_empty()
        || path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

impl Places {
    /// Records the container `id` at `root`.
    pub(crate) fn add_container(&mut self, root: &str, id: &ElementId) {
        self.containers
            .entry(Arc::from(root))
            .or_default()
            .insert(id.clone());
    }

    /// The containers at exactly `root`.
    pub(crate) fn containers_at(&self, root: &str) -> Vec<ElementId> {
        self.containers
            .get(root)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// The containers whose root is the nearest ancestor of `path` among container roots.
    pub(crate) fn containers_of(&self, path: &str) -> Vec<ElementId> {
        self.containers
            .iter()
            .filter(|(root, _)| contains(root, path))
            .max_by_key(|(root, _)| root.len())
            .map(|(_, ids)| ids.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// The root `path` belongs to: the nearest ancestor of `path` that is the root of containers
    /// or of a component; `None` outside every root.
    pub(crate) fn owner_root(&self, path: &str) -> Option<&str> {
        self.containers
            .keys()
            .chain(self.components.keys())
            .filter(|root| contains(root, path))
            .max_by_key(|root| root.len())
            .map(AsRef::as_ref)
    }

    /// The elements `path` belongs to: the containers of its [`Places::owner_root`]; the
    /// component of that root when it has no container; nothing outside every root.
    pub(crate) fn owners_of(&self, path: &str) -> Vec<ElementId> {
        let Some(root) = self.owner_root(path) else {
            return Vec::new();
        };
        let containers = self.containers_at(root);
        if containers.is_empty() {
            self.components.get(root).cloned().into_iter().collect()
        } else {
            containers
        }
    }
}
