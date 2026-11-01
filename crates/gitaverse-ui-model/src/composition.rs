//! The composition bar above the changed-files tree (Rust addition, board A of the change map):
//! how a change's added lines split by layer (UI, Core, Adapters, ...), by code, tests and docs,
//! or by crate.
//!
//! The bar splits added lines; a change that adds nothing splits its deleted lines and says so
//! ([`Measure`]). Files whose lines were not counted are reported, never guessed.

use std::sync::Arc;

use gitaverse_change_map::{LayerMap, PathKind, package_of, path_kind};

use crate::types::FileStat;

/// How the bar splits the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Split {
    /// By layer ([`LayerMap`]).
    #[default]
    Layer,
    /// Code, tests and docs.
    CodeVsTests,
    /// By crate: the six largest, then "Others".
    Crate,
}

/// What the segments measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Measure {
    /// Added lines.
    Added,
    /// Deleted lines (the change adds nothing).
    Deleted,
}

/// One segment of the bar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Segment {
    /// The tree filter that shows this segment's files (`layer:UI`, `kind:test`,
    /// `package:gitaverse-ui-model`); empty for "Others".
    pub key: Arc<str>,
    /// The legend's name (`UI`, `Tests`, `gitaverse-ui-model`).
    pub label: Arc<str>,
    /// Added lines.
    pub add: u32,
    /// Deleted lines.
    pub del: u32,
    /// Files.
    pub files: u32,
    /// Its share of the measured lines, in permille; the shares sum to 1000 when anything was
    /// measured.
    pub permille: u16,
}

impl Segment {
    /// The lines it measures.
    pub fn measured(&self, measure: Measure) -> u32 {
        match measure {
            Measure::Added => self.add,
            Measure::Deleted => self.del,
        }
    }
}

/// The bar of one change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Composition {
    /// Added lines of the whole change.
    pub total_add: u32,
    /// Deleted lines.
    pub total_del: u32,
    /// What the segments split.
    pub measure: Measure,
    /// The segments with at least one file, in legend order (by size for crates).
    pub segments: Arc<[Segment]>,
    /// Files whose lines were not counted.
    pub uncounted_files: u32,
}

impl Composition {
    /// The lines the bar splits.
    pub fn measured_total(&self) -> u32 {
        match self.measure {
            Measure::Added => self.total_add,
            Measure::Deleted => self.total_del,
        }
    }
}

/// The crates shown by name before "Others".
pub const TOP_CRATES: usize = 6;

/// The label of the files outside any package in the crate split.
pub const ROOT_LABEL: &str = "(root)";

/// Largest-remainder shares of `values` in permille; all zero when they sum to zero.
fn shares(values: &[u32]) -> Vec<u16> {
    let total: u64 = values.iter().map(|&v| u64::from(v)).sum();
    if total == 0 {
        return vec![0; values.len()];
    }
    let mut out: Vec<u64> = Vec::with_capacity(values.len());
    let mut rest: Vec<(u64, usize)> = Vec::with_capacity(values.len());
    for (i, &v) in values.iter().enumerate() {
        let exact = u64::from(v) * 1000;
        out.push(exact / total);
        rest.push((exact % total, i));
    }
    let given: u64 = out.iter().sum();
    // Largest remainders first; ties go to the earlier segment.
    rest.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for &(_, i) in rest.iter().take(usize::try_from(1000 - given).unwrap_or(0)) {
        out[i] += 1;
    }
    out.into_iter()
        .map(|p| u16::try_from(p).unwrap_or(1000))
        .collect()
}

/// A segment being summed.
struct Group {
    key: String,
    label: String,
    add: u32,
    del: u32,
    files: u32,
}

impl Group {
    fn new(key: String, label: String) -> Self {
        Self {
            key,
            label,
            add: 0,
            del: 0,
            files: 0,
        }
    }

    fn take(&mut self, f: &FileStat) {
        self.add = self.add.saturating_add(f.add);
        self.del = self.del.saturating_add(f.del);
        self.files += 1;
    }
}

/// The group named `key` in `groups`, added at the end when missing.
fn group<'a>(groups: &'a mut Vec<Group>, key: &str, label: &str) -> &'a mut Group {
    let at = if let Some(at) = groups.iter().position(|g| g.key == key) {
        at
    } else {
        groups.push(Group::new(key.to_owned(), label.to_owned()));
        groups.len() - 1
    };
    &mut groups[at]
}

/// The bar of `files` split by `split`.
pub fn compose(files: &[FileStat], map: &LayerMap, split: Split) -> Composition {
    let total_add = files.iter().fold(0_u32, |n, f| n.saturating_add(f.add));
    let total_del = files.iter().fold(0_u32, |n, f| n.saturating_add(f.del));
    let measure = if total_add == 0 && total_del > 0 {
        Measure::Deleted
    } else {
        Measure::Added
    };
    let pick = |g: &Group| match measure {
        Measure::Added => g.add,
        Measure::Deleted => g.del,
    };
    let mut groups: Vec<Group> = Vec::new();
    match split {
        Split::Layer => {
            for layer in map.order() {
                groups.push(Group::new(format!("layer:{layer}"), layer.to_owned()));
            }
            for f in files {
                let layer = map.layer_of(&f.path);
                group(&mut groups, &format!("layer:{layer}"), layer).take(f);
            }
        }
        Split::CodeVsTests => {
            for (key, label) in [
                ("kind:code", "Code"),
                ("kind:test", "Tests"),
                ("kind:docs", "Docs"),
            ] {
                groups.push(Group::new(key.to_owned(), label.to_owned()));
            }
            for f in files {
                let key = match path_kind(&f.path) {
                    PathKind::Code => "kind:code",
                    PathKind::Test => "kind:test",
                    PathKind::Docs => "kind:docs",
                };
                group(&mut groups, key, "").take(f);
            }
        }
        Split::Crate => {
            for f in files {
                match package_of(&f.path) {
                    Some(p) => group(&mut groups, &format!("package:{}", p.name), p.name),
                    None => group(&mut groups, "package:-", ROOT_LABEL),
                }
                .take(f);
            }
            groups.sort_by(|a, b| pick(b).cmp(&pick(a)).then(a.label.cmp(&b.label)));
            if groups.len() > TOP_CRATES + 1 {
                let mut others = Group::new(String::new(), "Others".to_owned());
                for g in groups.drain(TOP_CRATES..) {
                    others.add = others.add.saturating_add(g.add);
                    others.del = others.del.saturating_add(g.del);
                    others.files += g.files;
                }
                groups.push(others);
            }
        }
    }
    groups.retain(|g| g.files > 0);
    let measured: Vec<u32> = groups.iter().map(pick).collect();
    let segments: Vec<Segment> = groups
        .into_iter()
        .zip(shares(&measured))
        .map(|(g, permille)| Segment {
            key: Arc::from(g.key),
            label: Arc::from(g.label),
            add: g.add,
            del: g.del,
            files: g.files,
            permille,
        })
        .collect();
    Composition {
        total_add,
        total_del,
        measure,
        segments: segments.into(),
        uncounted_files: u32::try_from(files.iter().filter(|f| f.uncounted).count())
            .unwrap_or(u32::MAX),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::types::FileStatus;

    fn stat(path: &str, add: u32, del: u32) -> FileStat {
        FileStat::new(path, FileStatus::Modified, add, del)
    }

    fn summary(c: &Composition) -> Vec<(String, u32, u16)> {
        c.segments
            .iter()
            .map(|s| (s.label.to_string(), s.measured(c.measure), s.permille))
            .collect()
    }

    #[test]
    fn the_layer_split_follows_the_legend_and_sums_to_a_thousand() {
        let files = [
            stat("crates/gitaverse-ui-panels/src/a.rs", 60, 1),
            stat("crates/gitaverse-app-settings/src/b.rs", 30, 0),
            stat("docs/c.md", 10, 0),
            stat("crates/gitaverse-ui-model/src/d.rs", 0, 5),
        ];
        let c = compose(&files, &LayerMap::default_rules(), Split::Layer);
        assert_eq!(c.measure, Measure::Added);
        assert_eq!((c.total_add, c.total_del), (100, 6));
        assert_eq!(
            summary(&c),
            [
                ("UI".to_owned(), 60, 600),
                ("Core".to_owned(), 30, 300),
                ("Docs".to_owned(), 10, 100)
            ]
        );
        assert_eq!(&*c.segments[0].key, "layer:UI");
        assert_eq!(c.segments[0].files, 2);
        assert_eq!(c.measured_total(), 100);
    }

    #[test]
    fn a_change_that_adds_nothing_splits_its_deleted_lines() {
        let files = [stat("docs/a.md", 0, 3), stat("Cargo.toml", 0, 1)];
        let c = compose(&files, &LayerMap::default_rules(), Split::Layer);
        assert_eq!(c.measure, Measure::Deleted);
        assert_eq!(
            summary(&c),
            [("Tooling".to_owned(), 1, 250), ("Docs".to_owned(), 3, 750)]
        );
        let empty = compose(&[], &LayerMap::default_rules(), Split::Layer);
        assert_eq!(empty.measure, Measure::Added);
        assert_eq!(empty.segments.len(), 0);
    }

    #[test]
    fn code_tests_and_docs_split() {
        let files = [
            stat("crates/c/src/a.rs", 3, 0),
            stat("crates/c/tests/a.rs", 1, 0),
            stat("README.md", 0, 0),
        ];
        let c = compose(&files, &LayerMap::default_rules(), Split::CodeVsTests);
        assert_eq!(
            summary(&c),
            [
                ("Code".to_owned(), 3, 750),
                ("Tests".to_owned(), 1, 250),
                ("Docs".to_owned(), 0, 0)
            ]
        );
        assert_eq!(&*c.segments[1].key, "kind:test");
    }

    #[test]
    fn the_crate_split_shows_the_six_largest_then_others() {
        let mut files: Vec<FileStat> = (1..=8)
            .map(|i| stat(&format!("crates/c{i}/src/a.rs"), i * 10, 0))
            .collect();
        files.push(stat("Cargo.toml", 5, 0));
        let c = compose(&files, &LayerMap::default_rules(), Split::Crate);
        let labels: Vec<&str> = c.segments.iter().map(|s| &*s.label).collect();
        assert_eq!(labels, ["c8", "c7", "c6", "c5", "c4", "c3", "Others"]);
        assert_eq!(c.segments[6].add, 20 + 10 + 5);
        assert_eq!(c.segments[6].files, 3);
        assert_eq!(&*c.segments[6].key, "");
        assert_eq!(&*c.segments[0].key, "package:c8");
        let few = compose(&files[..2], &LayerMap::default_rules(), Split::Crate);
        assert_eq!(few.segments.len(), 2);
        let root = compose(
            &[stat("x.txt", 1, 0)],
            &LayerMap::default_rules(),
            Split::Crate,
        );
        assert_eq!(&*root.segments[0].label, ROOT_LABEL);
        assert_eq!(&*root.segments[0].key, "package:-");
    }

    #[test]
    fn uncounted_files_are_reported() {
        let files = [
            stat("a.rs", 1, 0),
            FileStat::uncounted("big.log", FileStatus::Added),
        ];
        let c = compose(&files, &LayerMap::default_rules(), Split::Layer);
        assert_eq!(c.uncounted_files, 1);
        assert_eq!(c.total_add, 1);
    }

    proptest! {
        #[test]
        fn shares_sum_to_a_thousand(values in proptest::collection::vec(0_u32..100_000, 1..12)) {
            let s = shares(&values);
            let sum: u32 = s.iter().map(|&p| u32::from(p)).sum();
            if values.iter().any(|&v| v > 0) {
                prop_assert_eq!(sum, 1000);
            } else {
                prop_assert_eq!(sum, 0);
            }
        }
    }
}
