//! This crate reads its own source when Gitaverse discovers itself. Outside test code it names
//! no system it talks to (its patterns and catalogue words sit in strings, comments and the
//! JSON catalogue), so its own detectors find nothing in it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests read the crate's own source"
)]

use std::fs;
use std::path::Path;
use std::sync::Arc;

use gitaverse_arch_code::{CodeInput, detect, wanted};
use gitaverse_arch_model::{SourceFile, TreeEntry};

fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(&path, base, out);
        } else {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, fs::read_to_string(&path).unwrap()));
        }
    }
}

#[test]
fn the_crate_finds_nothing_in_its_own_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    walk(&root.join("src"), root, &mut files);
    files.sort();
    let tree: Vec<TreeEntry> = files
        .iter()
        .map(|(p, t)| TreeEntry {
            path: Arc::from(p.as_str()),
            size: Some(u64::try_from(t.len()).unwrap()),
        })
        .collect();
    let read: Vec<SourceFile> = files
        .iter()
        .filter_map(|(p, t)| {
            wanted(p, Some(u64::try_from(t.len()).unwrap())).map(|w| SourceFile {
                path: Arc::from(p.as_str()),
                role: w.role,
                text: Arc::from(t.as_str()),
            })
        })
        .collect();
    assert!(read.len() >= 10, "only {} files read", read.len());
    let facts = detect(&CodeInput {
        tree: &tree,
        files: &read,
        packages: &[],
        services: &[],
        images: &[],
    });
    assert!(facts.uses.is_empty(), "{:#?}", facts.uses);
    assert!(facts.env_names.is_empty(), "{:#?}", facts.env_names);
    assert!(facts.entrypoints.is_empty(), "{:#?}", facts.entrypoints);
    assert!(facts.entities.is_empty(), "{:#?}", facts.entities);
}
