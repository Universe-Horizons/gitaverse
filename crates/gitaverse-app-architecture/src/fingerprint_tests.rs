//! The fingerprint of a scan: equal inputs give equal values, each input changed alone gives
//! another value, and a file's content is no input (equal stats, equal fingerprints).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_arch_detect::{Budget, ReadPlan};
use gitaverse_change_map::LayerMap;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{FileKind, FileStat};
use gitaverse_testing::InMemoryFileSystem;

use super::*;
use crate::model::FileRole;
use crate::slots::Slots;
use crate::walk::stat_planned;

/// Everything an [`Input`] refers to.
#[derive(Clone)]
struct Parts {
    root: Root,
    budget: Budget,
    layers: Option<LayerMap>,
    ignored: BTreeSet<String>,
    tree: Vec<TreeEntry>,
    cuts: Vec<Cut>,
    wanted: Vec<Wanted>,
    seen: Vec<Seen>,
}

fn entry(path: &str) -> TreeEntry {
    TreeEntry {
        path: Arc::from(path),
        size: None,
    }
}

fn wanted(path: &str, role: FileRole) -> Wanted {
    Wanted {
        path: Arc::from(path),
        role,
        max_bytes: 1024,
    }
}

fn file(size: u64, mtime_ms: i64) -> Seen {
    Seen::Found(FileStat {
        kind: FileKind::File,
        size,
        mtime_ms,
        mode: 0o644,
        ino: u64::try_from(mtime_ms).unwrap_or(0) % 100_000 + size,
    })
}

fn cut(limit: &str, detail: &str) -> Cut {
    Cut {
        limit: Arc::from(limit),
        detail: Arc::from(detail),
    }
}

fn base() -> Parts {
    Parts {
        root: Root {
            path: PathBuf::from("/work/shop"),
            real: PathBuf::from("/private/work/shop"),
        },
        budget: Budget::default(),
        layers: Some(
            LayerMap::from_spec(&[
                ("UI".to_owned(), vec!["web/**".to_owned()]),
                ("Core".to_owned(), vec!["src/**".to_owned()]),
            ])
            .unwrap(),
        ),
        ignored: BTreeSet::from(["build".to_owned()]),
        tree: vec![
            entry("README.md"),
            entry("package.json"),
            entry("src/server.js"),
        ],
        cuts: vec![cut(
            "files read",
            "5000 files is the limit (1 file was left out)",
        )],
        wanted: vec![
            wanted("package.json", FileRole::Manifest),
            wanted("src/server.js", FileRole::Source),
        ],
        seen: vec![file(120, 1_700_000_000_000), file(80, 1_700_000_000_500)],
    }
}

fn input(p: &Parts) -> Input<'_> {
    Input {
        detectors: 2,
        build: "0.0.0+0123456789ab",
        root: &p.root,
        limits: Limits::default(),
        budget: &p.budget,
        layers: p.layers.as_ref(),
        repo: false,
        ignored: &p.ignored,
        ignore_failed: false,
        tree: &p.tree,
        cuts: &p.cuts,
        test_data_files: 3,
        wanted: &p.wanted,
        seen: &p.seen,
    }
}

/// The fingerprint of the base parts changed by `f`.
fn parts_changed(f: impl FnOnce(&mut Parts)) -> String {
    let mut p = base();
    f(&mut p);
    fingerprint(&input(&p))
}

/// The fingerprint of the base input changed by `f`.
fn input_changed(f: impl FnOnce(&mut Input<'_>)) -> String {
    let p = base();
    let mut i = input(&p);
    f(&mut i);
    fingerprint(&i)
}

fn stat_of(seen: &mut Seen) -> &mut FileStat {
    match seen {
        Seen::Found(stat) => stat,
        Seen::Missing | Seen::Unreadable => panic!("the base finds every file"),
    }
}

#[test]
fn equal_inputs_give_equal_fingerprints() {
    let a = base();
    let b = base();
    assert_eq!(fingerprint(&input(&a)), fingerprint(&input(&b)));
    let fp = fingerprint(&input(&a));
    assert_eq!(fp.len(), 64);
    assert!(fp.bytes().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn each_input_changed_alone_gives_another_fingerprint() {
    let base_fp = fingerprint(&input(&base()));
    let changed: Vec<(&str, String)> = vec![
        (
            "a path added",
            parts_changed(|p| p.tree.push(entry("src/new.js"))),
        ),
        (
            "a path renamed",
            parts_changed(|p| p.tree[0] = entry("README.txt")),
        ),
        (
            "a size",
            parts_changed(|p| stat_of(&mut p.seen[0]).size = 121),
        ),
        (
            "an mtime",
            parts_changed(|p| stat_of(&mut p.seen[0]).mtime_ms += 1),
        ),
        (
            "a mode",
            parts_changed(|p| stat_of(&mut p.seen[0]).mode = 0),
        ),
        (
            "an inode",
            parts_changed(|p| stat_of(&mut p.seen[0]).ino += 1),
        ),
        (
            "a kind",
            parts_changed(|p| stat_of(&mut p.seen[0]).kind = FileKind::Directory),
        ),
        ("missing", parts_changed(|p| p.seen[1] = Seen::Missing)),
        (
            "unreadable",
            parts_changed(|p| p.seen[1] = Seen::Unreadable),
        ),
        (
            "a planned path",
            parts_changed(|p| p.wanted[1] = wanted("src/app.js", FileRole::Source)),
        ),
        (
            "a role",
            parts_changed(|p| p.wanted[1].role = FileRole::Deployment),
        ),
        (
            "a file's limit",
            parts_changed(|p| p.wanted[1].max_bytes = 2048),
        ),
        (
            "files listed",
            parts_changed(|p| p.budget.max_files_listed += 1),
        ),
        (
            "files read",
            parts_changed(|p| p.budget.max_files_read += 1),
        ),
        (
            "manifest bytes",
            parts_changed(|p| p.budget.max_manifest_bytes += 1),
        ),
        (
            "source bytes",
            parts_changed(|p| p.budget.max_source_bytes += 1),
        ),
        (
            "bytes in all",
            parts_changed(|p| p.budget.max_total_bytes += 1),
        ),
        (
            "source files",
            parts_changed(|p| p.budget.source_files = false),
        ),
        (
            "the directories limit",
            input_changed(|i| i.limits.max_dirs += 1),
        ),
        (
            "the files limit",
            input_changed(|i| i.limits.max_files += 1),
        ),
        ("no layers", parts_changed(|p| p.layers = None)),
        (
            "a layer's name",
            parts_changed(|p| {
                p.layers = Some(
                    LayerMap::from_spec(&[
                        ("Web".to_owned(), vec!["web/**".to_owned()]),
                        ("Core".to_owned(), vec!["src/**".to_owned()]),
                    ])
                    .unwrap(),
                );
            }),
        ),
        (
            "a layer's pattern",
            parts_changed(|p| {
                p.layers = Some(
                    LayerMap::from_spec(&[
                        ("UI".to_owned(), vec!["app/**".to_owned()]),
                        ("Core".to_owned(), vec!["src/**".to_owned()]),
                    ])
                    .unwrap(),
                );
            }),
        ),
        (
            "an ignored folder",
            parts_changed(|p| {
                p.ignored.insert("vendor".to_owned());
            }),
        ),
        (
            "the ignore rules failed",
            input_changed(|i| i.ignore_failed = true),
        ),
        (
            "a walk cut",
            parts_changed(|p| {
                p.cuts.push(cut(
                    "unreadable directories",
                    "1 directory could not be read",
                ));
            }),
        ),
        (
            "a plan cut",
            parts_changed(|p| {
                p.cuts[0] = cut(
                    "files read",
                    "5000 files is the limit (2 files were left out)",
                );
            }),
        ),
        ("test data", input_changed(|i| i.test_data_files += 1)),
        ("a repository", input_changed(|i| i.repo = true)),
        (
            "the folder",
            parts_changed(|p| p.root.real = PathBuf::from("/private/work/shop-2")),
        ),
        (
            "the folder's name",
            parts_changed(|p| p.root.path = PathBuf::from("/work/store")),
        ),
        (
            "the build",
            input_changed(|i| i.build = "0.0.0+fedcba987654"),
        ),
        ("no build", input_changed(|i| i.build = "")),
        ("the detectors", input_changed(|i| i.detectors = 3)),
    ];
    for (what, fp) in &changed {
        assert_ne!(fp, &base_fp, "{what} did not change the fingerprint");
    }
    let distinct: BTreeSet<&String> = changed.iter().map(|(_, fp)| fp).collect();
    assert_eq!(distinct.len(), changed.len(), "two changes gave one value");
}

#[test]
fn a_files_content_is_no_input() {
    // Two folders whose files have the same names, sizes, times and permissions, and other bytes.
    let stats = |content: [&str; 2]| {
        let fs = Arc::new(InMemoryFileSystem::new());
        fs.seed([
            ("/repo/package.json", content[0]),
            ("/repo/src/server.js", content[1]),
        ]);
        let plan = ReadPlan {
            wanted: vec![
                wanted("package.json", FileRole::Manifest),
                wanted("src/server.js", FileRole::Source),
            ],
            ..ReadPlan::default()
        };
        let seen = smol::block_on(stat_planned(
            &(fs as Arc<dyn gitaverse_ports::FileSystemPort>),
            Path::new("/repo"),
            &plan,
            &Slots::new(4),
            &CallOptions::default(),
        ))
        .unwrap();
        (plan, seen)
    };
    let (plan, one) = stats(["{\"name\":\"a\"}", "require('x');"]);
    let (_, other) = stats(["{\"name\":\"b\"}", "require('y');"]);
    assert_eq!(one, other);
    let mut p = base();
    p.wanted = plan.wanted;
    p.seen = one;
    let a = fingerprint(&input(&p));
    p.seen = other;
    assert_eq!(fingerprint(&input(&p)), a);
}
