//! The changed-files tree (Rust addition, board A of the change map): a commit's, the staged or
//! the unstaged files grouped by package (crate), then folder, then file, with the line counts
//! of every group, badges for new, deleted, renamed, binary and uncounted files, and tests
//! nested under the code they test.
//!
//! [`FileTree::build`] groups the files once (when they change); [`FileTree::flatten`] lays out
//! the visible rows for the expansion overrides and the filter of a [`TreeUi`]. The selection
//! is not an input of either, so selecting a file never rebuilds the rows: the view reads it
//! while it draws the visible ones.
//!
//! Row keys name a node across rebuilds and carry the side, so a partly staged file has
//! distinct rows in the staged and the unstaged trees: files `c:{path}`, `s:{path}`,
//! `u:{path}`; folders `d:{side}:{path}`; packages `p:{side}:{name}`; test groups
//! `t:{side}:{owner path}`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gitaverse_change_map::{LayerMap, PathKind, package_of, path_kind, tested_code_candidates};

use crate::types::{FileStat, FileStatus};

/// Groups start expanded only when the whole change has at most this many files; a larger
/// change opens collapsed to its packages.
pub const AUTO_EXPAND_LIMIT: u32 = 200;

/// Which files a tree shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TreeSide {
    /// A commit's files.
    Commit,
    /// The staged files.
    Staged,
    /// The unstaged files (untracked included).
    Unstaged,
}

impl TreeSide {
    /// The one-letter prefix of its keys.
    pub fn prefix(self) -> &'static str {
        match self {
            Self::Commit => "c",
            Self::Staged => "s",
            Self::Unstaged => "u",
        }
    }

    /// The key of the file row of `path`.
    pub fn file_key(self, path: &str) -> Arc<str> {
        Arc::from(format!("{}:{path}", self.prefix()))
    }
}

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A package (crate).
    Package,
    /// A folder (single-child folder chains are compacted into one: `src/store`).
    Folder,
    /// A file, by index into the tree's files.
    File {
        /// The index.
        index: u32,
    },
    /// The tests of one code file, shown right after it.
    TestsGroup,
}

/// How the tree groups its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BuildOptions {
    /// Tests under the code they test.
    pub nest_tests: bool,
    /// Grouped by package and folder; otherwise a flat list sorted by path (the List mode).
    pub grouped: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            nest_tests: true,
            grouped: true,
        }
    }
}

/// What the view keeps of a tree between builds: which groups the user opened or closed, the
/// filter, and whether tests nest under their code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeUi {
    /// Expanded (`true`) or collapsed (`false`) by the user, by row key; any other group follows
    /// [`AUTO_EXPAND_LIMIT`].
    pub overrides: Arc<BTreeMap<Arc<str>, bool>>,
    /// The filter: a case-insensitive part of the path, or `layer:<name>`, `kind:<code|test|docs>`
    /// or `package:<name>` (`package:-` for files outside packages).
    pub filter: Arc<str>,
    /// Tests under the code they test.
    pub nest_tests: bool,
}

impl Default for TreeUi {
    fn default() -> Self {
        Self {
            overrides: Arc::new(BTreeMap::new()),
            filter: Arc::from(""),
            nest_tests: true,
        }
    }
}

/// A file row's badge.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Badge {
    /// An added file.
    New,
    /// A deleted file.
    Deleted,
    /// A renamed file.
    Renamed {
        /// Its old path.
        from: Arc<str>,
        /// Similarity, in percent.
        similarity: Option<u8>,
    },
    /// A copied file.
    Copied {
        /// The source.
        from: Arc<str>,
    },
    /// A binary file.
    Binary,
    /// An untracked file.
    Untracked,
    /// Lines not counted.
    Uncounted,
}

impl Badge {
    /// The short text of the badge.
    pub fn text(&self) -> &'static str {
        match self {
            Self::New => "NEW",
            Self::Deleted => "deleted",
            Self::Renamed { .. } => "renamed",
            Self::Copied { .. } => "copied",
            Self::Binary => "binary",
            Self::Untracked => "untracked",
            Self::Uncounted => "not counted",
        }
    }

    /// The badge of `f`, if any: untracked, then the status, then binary, then uncounted.
    pub fn of(f: &FileStat) -> Option<Self> {
        if f.untracked {
            return Some(Self::Untracked);
        }
        match (f.status, &f.orig_path) {
            (FileStatus::Added, _) => return Some(Self::New),
            (FileStatus::Deleted, _) => return Some(Self::Deleted),
            (FileStatus::Renamed, Some(from)) => {
                return Some(Self::Renamed {
                    from: Arc::clone(from),
                    similarity: f.similarity,
                });
            }
            (FileStatus::Copied, Some(from)) => {
                return Some(Self::Copied {
                    from: Arc::clone(from),
                });
            }
            _ => {}
        }
        if f.binary {
            Some(Self::Binary)
        } else if f.uncounted {
            Some(Self::Uncounted)
        } else {
            None
        }
    }
}

/// What a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowKind {
    /// A package.
    Package,
    /// A folder.
    Folder,
    /// A file.
    File,
    /// The tests of a code file.
    TestsGroup,
}

/// One visible row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    /// The node's key.
    pub key: Arc<str>,
    /// Nesting depth (0 for the top level).
    pub depth: u16,
    /// What it is.
    pub kind: RowKind,
    /// Its label: a package or file name, a folder chain (`src/store`).
    pub label: Arc<str>,
    /// Added lines (of the files below a group).
    pub add: u32,
    /// Deleted lines.
    pub del: u32,
    /// Files (1 for a file row).
    pub files: u32,
    /// The badge of a file row.
    pub badge: Option<Badge>,
    /// Whether a group is expanded; `None` for a file.
    pub expanded: Option<bool>,
    /// The file's index into the tree's files.
    pub file: Option<u32>,
    /// 0-based place among its visible siblings (AccessKit counts from 0).
    pub pos_in_set: u32,
    /// Its visible siblings, itself included.
    pub set_size: u32,
    /// A test shown under the code it tests.
    pub nested_test: bool,
}

/// The visible rows and where each key is among them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flat {
    /// The rows, top to bottom.
    pub rows: Arc<[TreeRow]>,
    /// Row index by key.
    pub index: Arc<HashMap<Arc<str>, u32>>,
}

impl Flat {
    /// The index of the row with `key`, if it is visible.
    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.index.get(key).and_then(|i| usize::try_from(*i).ok())
    }
}

/// How a node sorts among its siblings: its rank (packages, folders, files), its name ignoring
/// case, then a test group after its owner, then the name as written.
type Order = (u8, String, u8, Arc<str>);

/// The order of a node of `rank` named `name` (`sub` 1 for a test group).
fn order(rank: u8, name: &str, sub: u8) -> Order {
    (rank, name.to_lowercase(), sub, Arc::from(name))
}

#[derive(Debug, Clone)]
struct Node {
    kind: NodeKind,
    key: Arc<str>,
    label: Arc<str>,
    parent: Option<u32>,
    children: Vec<u32>,
    add: u32,
    del: u32,
    files: u32,
    nested_test: bool,
    /// Sorts siblings: packages, then folders, then files (a test group right after its
    /// owner), each by name ignoring case.
    order: Order,
}

/// A built tree; [`flatten`](Self::flatten) gives its visible rows.
#[derive(Debug, Clone)]
pub struct FileTree {
    nodes: Vec<Node>,
    roots: Vec<u32>,
    side: TreeSide,
    files: Arc<[FileStat]>,
    /// The layer of each file.
    layers: Vec<Arc<str>>,
    /// The kind of each file.
    kinds: Vec<PathKind>,
    /// The package of each file (`None` outside packages).
    packages: Vec<Option<Arc<str>>>,
    /// The node of each file.
    file_nodes: Vec<u32>,
}

/// `u32` of a count that fits (node and file counts are far below `u32::MAX`).
fn n32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `usize` of a node index.
fn ix(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The tree as it is built.
struct Builder {
    side: TreeSide,
    nodes: Vec<Node>,
    roots: Vec<u32>,
    by_key: HashMap<Arc<str>, u32>,
}

impl Builder {
    /// The node with `key`, made under `parent` when it does not exist yet.
    fn ensure(
        &mut self,
        key: String,
        kind: NodeKind,
        label: &str,
        parent: Option<u32>,
        order: Order,
    ) -> u32 {
        if let Some(&id) = self.by_key.get(key.as_str()) {
            return id;
        }
        let id = n32(self.nodes.len());
        let key: Arc<str> = Arc::from(key);
        self.nodes.push(Node {
            kind,
            key: Arc::clone(&key),
            label: Arc::from(label),
            parent,
            children: Vec::new(),
            add: 0,
            del: 0,
            files: 0,
            nested_test: false,
            order,
        });
        self.by_key.insert(key, id);
        match parent {
            Some(p) => self.nodes[ix(p)].children.push(id),
            None => self.roots.push(id),
        }
        id
    }

    /// The folder node of `dir` (a repository path) below `top`, made with its parents.
    fn folder(&mut self, top: Option<u32>, base: &str, rel_dir: &str) -> Option<u32> {
        let mut parent = top;
        let mut prefix = base.to_owned();
        for part in rel_dir.split('/').filter(|p| !p.is_empty()) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            let key = format!("d:{}:{prefix}", self.side.prefix());
            parent = Some(self.ensure(key, NodeKind::Folder, part, parent, order(1, part, 0)));
        }
        parent
    }

    /// The node `path` goes under: its package, then its folders.
    fn parent_of(&mut self, path: &str) -> Option<u32> {
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        match package_of(path) {
            Some(package) => {
                let key = format!("p:{}:{}", self.side.prefix(), package.name);
                let top = self.ensure(
                    key,
                    NodeKind::Package,
                    package.name,
                    None,
                    order(0, package.name, 0),
                );
                let rel = dir
                    .strip_prefix(package.root)
                    .map_or("", |r| r.trim_start_matches('/'));
                self.folder(Some(top), package.root, rel)
            }
            None => self.folder(None, "", dir),
        }
    }

    fn file(&mut self, index: usize, f: &FileStat, parent: Option<u32>, label: &str) -> u32 {
        let key = format!("{}:{}", self.side.prefix(), f.path);
        let id = self.ensure(
            key,
            NodeKind::File { index: n32(index) },
            label,
            parent,
            order(2, label, 0),
        );
        let node = &mut self.nodes[ix(id)];
        node.add = f.add;
        node.del = f.del;
        node.files = 1;
        id
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl FileTree {
    /// Groups `files` (in any order) for `side`. Line counts of every group are the sums of
    /// their files.
    pub fn build(
        files: Arc<[FileStat]>,
        side: TreeSide,
        options: BuildOptions,
        layers: &LayerMap,
    ) -> Self {
        let kinds: Vec<PathKind> = files.iter().map(|f| path_kind(&f.path)).collect();
        let mut b = Builder {
            side,
            nodes: Vec::with_capacity(files.len() * 2),
            roots: Vec::new(),
            by_key: HashMap::with_capacity(files.len() * 2),
        };
        let mut file_nodes = vec![0_u32; files.len()];
        if options.grouped {
            let by_path: HashMap<&str, usize> = files
                .iter()
                .enumerate()
                .map(|(i, f)| (&*f.path, i))
                .collect();
            let mut deferred: Vec<(usize, usize)> = Vec::new();
            for (i, f) in files.iter().enumerate() {
                if options.nest_tests
                    && kinds[i] == PathKind::Test
                    && let Some(owner) = tested_code_candidates(&f.path)
                        .iter()
                        .find_map(|c| by_path.get(c.as_str()).copied())
                        .filter(|&o| kinds[o] == PathKind::Code)
                {
                    deferred.push((i, owner));
                    continue;
                }
                let parent = b.parent_of(&f.path);
                file_nodes[i] = b.file(i, f, parent, file_name(&f.path));
            }
            for (i, owner) in deferred {
                let owner_path = &files[owner].path;
                let owner_name = file_name(owner_path);
                let parent = b.nodes[ix(file_nodes[owner])].parent;
                let key = format!("t:{}:{owner_path}", side.prefix());
                let label = format!("Tests of {owner_name}");
                let group = b.ensure(
                    key,
                    NodeKind::TestsGroup,
                    &label,
                    parent,
                    order(2, owner_name, 1),
                );
                let f = &files[i];
                let id = b.file(i, f, Some(group), file_name(&f.path));
                b.nodes[ix(id)].nested_test = true;
                file_nodes[i] = id;
            }
        } else {
            for (i, f) in files.iter().enumerate() {
                file_nodes[i] = b.file(i, f, None, &f.path);
            }
        }
        let mut tree = Self {
            nodes: b.nodes,
            roots: b.roots,
            side,
            layers: files
                .iter()
                .map(|f| Arc::from(layers.layer_of(&f.path)))
                .collect(),
            packages: files
                .iter()
                .map(|f| package_of(&f.path).map(|p| Arc::from(p.name)))
                .collect(),
            kinds,
            files,
            file_nodes,
        };
        tree.sum_and_sort();
        tree.compact();
        tree
    }

    /// The files.
    pub fn files(&self) -> &Arc<[FileStat]> {
        &self.files
    }

    /// The side.
    pub fn side(&self) -> TreeSide {
        self.side
    }

    /// The layer of file `index`.
    pub fn layer_of(&self, index: u32) -> Option<&str> {
        self.layers.get(ix(index)).map(|l| &**l)
    }

    /// Sums the counts of every group and sorts siblings.
    fn sum_and_sort(&mut self) {
        // Children always come after their parents, so a reverse pass sums bottom-up.
        for id in (0..self.nodes.len()).rev() {
            let Some(parent) = self.nodes[id].parent else {
                continue;
            };
            let (add, del, files) = (self.nodes[id].add, self.nodes[id].del, self.nodes[id].files);
            let p = &mut self.nodes[ix(parent)];
            p.add = p.add.saturating_add(add);
            p.del = p.del.saturating_add(del);
            p.files = p.files.saturating_add(files);
        }
        let orders: Vec<Order> = self.nodes.iter().map(|n| n.order.clone()).collect();
        let by_order = |a: &u32, b: &u32| orders[ix(*a)].cmp(&orders[ix(*b)]);
        self.roots.sort_by(by_order);
        for node in &mut self.nodes {
            node.children.sort_by(by_order);
        }
    }

    /// Merges each folder whose only child is a folder into it (`src` + `store` = `src/store`);
    /// the merged node keeps the deeper key.
    fn compact(&mut self) {
        for id in 0..self.nodes.len() {
            if self.nodes[id].kind != NodeKind::Folder {
                continue;
            }
            while let [only] = self.nodes[id].children[..] {
                if self.nodes[ix(only)].kind != NodeKind::Folder {
                    break;
                }
                let child = std::mem::take(&mut self.nodes[ix(only)].children);
                let label: Arc<str> = Arc::from(format!(
                    "{}/{}",
                    self.nodes[id].label,
                    self.nodes[ix(only)].label
                ));
                let key = Arc::clone(&self.nodes[ix(only)].key);
                for &c in &child {
                    self.nodes[ix(c)].parent = Some(n32(id));
                }
                let node = &mut self.nodes[id];
                node.children = child;
                node.label = label;
                node.key = key;
            }
        }
    }

    /// Whether file `index` passes `filter`.
    fn passes(&self, index: usize, filter: &Filter) -> bool {
        match filter {
            Filter::None => true,
            Filter::Layer(name) => self.layers[index].eq_ignore_ascii_case(name),
            Filter::Kind(kind) => self.kinds[index] == *kind,
            Filter::Package(None) => self.packages[index].is_none(),
            Filter::Package(Some(name)) => self.packages[index]
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(name)),
            Filter::Text(text) => {
                let f = &self.files[index];
                f.path.to_lowercase().contains(text.as_str())
                    || f.orig_path
                        .as_deref()
                        .is_some_and(|o| o.to_lowercase().contains(text.as_str()))
            }
        }
    }

    /// The visible rows for `ui`: groups open per the overrides (by default when the change has
    /// at most [`AUTO_EXPAND_LIMIT`] files), and only the files passing the filter, with every
    /// group above a match forced open.
    pub fn flatten(&self, ui: &TreeUi) -> Flat {
        let filter = Filter::parse(&ui.filter);
        let filtering = filter != Filter::None;
        let visible: Vec<bool> = if filtering {
            let mut v = vec![false; self.nodes.len()];
            for (i, &node) in self.file_nodes.iter().enumerate() {
                if self.passes(i, &filter) {
                    let mut at = Some(node);
                    while let Some(n) = at {
                        if v[ix(n)] {
                            break;
                        }
                        v[ix(n)] = true;
                        at = self.nodes[ix(n)].parent;
                    }
                }
            }
            v
        } else {
            vec![true; self.nodes.len()]
        };
        let open_by_default = n32(self.files.len()) <= AUTO_EXPAND_LIMIT;
        let mut rows: Vec<TreeRow> = Vec::new();
        let mut index: HashMap<Arc<str>, u32> = HashMap::new();
        // (node, depth, position, siblings), pushed in reverse so they pop in order.
        let mut stack: Vec<(u32, u16, u32, u32)> = Vec::new();
        let push_children = |stack: &mut Vec<(u32, u16, u32, u32)>, ids: &[u32], depth: u16| {
            let shown: Vec<u32> = ids.iter().copied().filter(|&c| visible[ix(c)]).collect();
            let size = n32(shown.len());
            for (pos, &c) in shown.iter().enumerate().rev() {
                stack.push((c, depth, n32(pos), size));
            }
        };
        push_children(&mut stack, &self.roots, 0);
        while let Some((id, depth, pos, size)) = stack.pop() {
            let node = &self.nodes[ix(id)];
            let (kind, file, expanded) = match node.kind {
                NodeKind::File { index } => (RowKind::File, Some(index), None),
                k => {
                    let open = filtering
                        || ui
                            .overrides
                            .get(&node.key)
                            .copied()
                            .unwrap_or(open_by_default);
                    let kind = match k {
                        NodeKind::Package => RowKind::Package,
                        NodeKind::TestsGroup => RowKind::TestsGroup,
                        _ => RowKind::Folder,
                    };
                    (kind, None, Some(open))
                }
            };
            index.insert(Arc::clone(&node.key), n32(rows.len()));
            rows.push(TreeRow {
                key: Arc::clone(&node.key),
                depth,
                kind,
                label: Arc::clone(&node.label),
                add: node.add,
                del: node.del,
                files: node.files,
                badge: file.and_then(|i| self.files.get(ix(i))).and_then(Badge::of),
                expanded,
                file,
                pos_in_set: pos,
                set_size: size,
                nested_test: node.nested_test,
            });
            if expanded == Some(true) {
                push_children(&mut stack, &node.children, depth.saturating_add(1));
            }
        }
        Flat {
            rows: rows.into(),
            index: Arc::new(index),
        }
    }

    /// The keys of the groups above the file `path`, outermost first (to reveal it).
    pub fn ancestors_of(&self, path: &str) -> Vec<Arc<str>> {
        let Some(i) = self.files.iter().position(|f| &*f.path == path) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut at = self.nodes[ix(self.file_nodes[i])].parent;
        while let Some(n) = at {
            out.push(Arc::clone(&self.nodes[ix(n)].key));
            at = self.nodes[ix(n)].parent;
        }
        out.reverse();
        out
    }

    /// How many nodes the tree has (packages, folders, groups and files).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

/// A parsed [`TreeUi::filter`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum Filter {
    None,
    Layer(String),
    Kind(PathKind),
    Package(Option<String>),
    Text(String),
}

impl Filter {
    fn parse(text: &str) -> Self {
        let text = text.trim();
        if text.is_empty() {
            return Self::None;
        }
        if let Some(layer) = text.strip_prefix("layer:") {
            return Self::Layer(layer.trim().to_owned());
        }
        if let Some(package) = text.strip_prefix("package:") {
            let name = package.trim();
            return Self::Package((name != "-").then(|| name.to_owned()));
        }
        if let Some(kind) = text.strip_prefix("kind:") {
            match kind.trim() {
                "code" => return Self::Kind(PathKind::Code),
                "test" | "tests" => return Self::Kind(PathKind::Test),
                "docs" => return Self::Kind(PathKind::Docs),
                _ => {}
            }
        }
        Self::Text(text.to_lowercase())
    }
}

/// The widths of a row's `+`/`−` bar, in permille of `max` (the largest row's total), each at
/// least 1 when its count is not zero.
pub fn bar_widths(add: u32, del: u32, max: u32) -> (u16, u16) {
    if max == 0 {
        return (0, 0);
    }
    let w = |n: u32| -> u16 {
        if n == 0 {
            return 0;
        }
        let p = u64::from(n) * 1000 / u64::from(max);
        u16::try_from(p.clamp(1, 1000)).unwrap_or(1000)
    };
    (w(add), w(del))
}

#[cfg(test)]
mod tests;
