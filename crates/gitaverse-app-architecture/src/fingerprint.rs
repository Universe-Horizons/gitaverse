//! The fingerprint of a working folder's scan: everything discovery's result depends on, except
//! the files' contents, which it stands for by their stats.
//!
//! Two scans with the same fingerprint read the same files with the same rules, so the model
//! the first one made is the model the second would make, and the service answers it without
//! reading a file ([`ArchitectureService::discover`](crate::ArchitectureService::discover)). The
//! fingerprint covers the versions (of the fingerprint, the detectors, the crate and the app's
//! build), the folder, the walk's limits and the plan's budget, the layers, whether a
//! repository gave ignore rules and which folders they ignore, every path of the tree, the cuts
//! made before reading, and for each planned file its path, role and limit with what its stat
//! found (kind, size, modification time, permissions and inode). It is the SHA-256 of a
//! length-prefixed encoding of them, so no two inputs share an encoding.
//!
//! The inode tells a file replaced by another from the file itself: tools that extract an
//! archive, copy with `rsync`, check out a commit or save by writing beside a file and renaming
//! over it make a new file, so a rewrite of the same size that keeps the old modification time
//! (an archive's or a package's fixed date, `touch -r`) still changes the fingerprint. A cloud
//! drive that evicts a file's content or downloads it again does so in place and keeps the inode.
//! Two stat fields are left out on purpose: the change time, which moves with every extended
//! attribute a cloud drive or the Finder sets and with every eviction, so a folder in a cloud
//! drive would be read again after each; and the device, which a network volume renumbers at
//! every mount (git leaves both out of its own check for the same reasons). What none of this
//! sees, a file rewritten in place with the same size and its old modification time put back,
//! a Refresh reads again ([`ArchitectureService::rediscover`](crate::ArchitectureService::rediscover)).

use std::collections::BTreeSet;

use gitaverse_app_analysis::sha256_hex;
use gitaverse_arch_detect::{Budget, DiscoverOptions};
use gitaverse_change_map::LayerMap;

use crate::model::{Cut, TreeEntry, Wanted};
use crate::paths::Root;
use crate::walk::{Limits, Seen};

/// The version of the fingerprint. Bump it whenever the walk, the reading, the second barrier or
/// what discovery makes changes without a `DETECTORS_VERSION` bump: a stored model whose
/// fingerprint was made by another version is never reused.
pub(crate) const FINGERPRINT_VERSION: u32 = 1;

/// What a fingerprint is made of: references only, no content.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Input<'a> {
    /// The detectors version (`gitaverse_arch_detect::DETECTORS_VERSION`).
    pub(crate) detectors: u32,
    /// The app's build (empty when the service was not told).
    pub(crate) build: &'a str,
    /// The folder.
    pub(crate) root: &'a Root,
    /// The walk's limits.
    pub(crate) limits: Limits,
    /// The plan's budget.
    pub(crate) budget: &'a Budget,
    /// The layers of the components (`None`: the built-in rules).
    pub(crate) layers: Option<&'a LayerMap>,
    /// Whether the folder was read as an open repository, with its ignore rules.
    pub(crate) repo: bool,
    /// The folders git ignores, root-relative.
    pub(crate) ignored: &'a BTreeSet<String>,
    /// Whether the ignore rules could not be read.
    pub(crate) ignore_failed: bool,
    /// The walk's tree, sorted by path.
    pub(crate) tree: &'a [TreeEntry],
    /// The cuts made before reading: the ignore rules', the walk's and the plan's.
    pub(crate) cuts: &'a [Cut],
    /// How many files under test-data folders the plan left out.
    pub(crate) test_data_files: u64,
    /// The planned files, in plan order.
    pub(crate) wanted: &'a [Wanted],
    /// What the stat of each planned file found, in plan order.
    pub(crate) seen: &'a [Seen],
}

/// A length-prefixed encoding: every text carries its length, every list its count.
#[derive(Default)]
struct Encoding(Vec<u8>);

impl Encoding {
    fn byte(&mut self, b: u8) {
        self.0.push(b);
    }

    fn u64(&mut self, n: u64) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }

    fn i64(&mut self, n: i64) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }

    fn usize(&mut self, n: usize) {
        self.u64(u64::try_from(n).unwrap_or(u64::MAX));
    }

    fn text(&mut self, s: &str) {
        self.usize(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }

    fn flag(&mut self, b: bool) {
        self.byte(u8::from(b));
    }
}

/// The fingerprint of `input`: 64 hexadecimal digits.
pub(crate) fn fingerprint(input: &Input<'_>) -> String {
    let mut e = Encoding::default();
    // 1. The versions.
    e.u64(u64::from(FINGERPRINT_VERSION));
    e.u64(u64::from(input.detectors));
    e.text(env!("CARGO_PKG_VERSION"));
    e.text(input.build);
    // 2. The folder.
    e.text(&input.root.real.to_string_lossy());
    match input.root.name() {
        Some(name) => {
            e.byte(1);
            e.text(&name);
        }
        None => e.byte(0),
    }
    // 3. The walk's limits and the plan's budget.
    e.u64(input.limits.max_dirs);
    e.u64(input.limits.max_files);
    let b = input.budget;
    e.u64(b.max_files_listed);
    e.u64(b.max_files_read);
    e.u64(b.max_manifest_bytes);
    e.u64(b.max_source_bytes);
    e.u64(b.max_total_bytes);
    e.flag(b.source_files);
    // 4. The most elements of one kind a model keeps.
    e.usize(DiscoverOptions::default().max_elements);
    // 5. The layers, by their names and the text of their patterns.
    match input.layers {
        None => e.text("-"),
        Some(layers) => {
            e.text("+");
            e.usize(layers.rules().len());
            for rule in layers.rules() {
                e.text(&rule.layer);
                e.usize(rule.patterns.len());
                for pattern in &rule.patterns {
                    e.text(pattern.as_str());
                }
            }
        }
    }
    // 6 and 7. The repository and its ignore rules.
    e.flag(input.repo);
    e.usize(input.ignored.len());
    for dir in input.ignored {
        e.text(dir);
    }
    e.flag(input.ignore_failed);
    // 8. The tree.
    e.usize(input.tree.len());
    for entry in input.tree {
        e.text(&entry.path);
    }
    // 9. The cuts made before reading, and the test data left out.
    e.usize(input.cuts.len());
    for cut in input.cuts {
        e.text(&cut.limit);
        e.text(&cut.detail);
    }
    e.u64(input.test_data_files);
    // 10. The planned files and what their stats found.
    e.usize(input.wanted.len());
    for (i, w) in input.wanted.iter().enumerate() {
        e.text(&w.path);
        e.text(&format!("{:?}", w.role));
        e.u64(w.max_bytes);
        match input.seen.get(i) {
            None => e.byte(0),
            Some(Seen::Missing) => e.byte(1),
            Some(Seen::Unreadable) => e.byte(2),
            Some(Seen::Found(stat)) => {
                e.byte(3);
                e.text(&format!("{:?}", stat.kind));
                e.u64(stat.size);
                e.i64(stat.mtime_ms);
                e.u64(u64::from(stat.mode));
                e.u64(stat.ino);
            }
        }
    }
    sha256_hex(&e.0)
}

#[cfg(test)]
#[path = "fingerprint_tests.rs"]
mod tests;
