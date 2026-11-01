//! Precision of the content scanner on this repository: run over every `.rs` and `.md` file of
//! the working tree (read at test time; tests never read git history), it may only flag files
//! on the checked-in allowlist, which holds the scanner's own tests and the fixtures that carry
//! fake credentials on purpose. A new false positive fails with the file, the rule and the line
//! (never the matched text).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a test that walks the working tree with std::fs (the crate under test does no I/O)"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gitaverse_app_analysis::secrets::scan_text;

const ALLOWLIST: &str = include_str!("secret_scan_allowlist.txt");

fn walk(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            // Build output and hidden directories (`.git`, agent worktrees under `.claude`).
            if name != "target" && name != "node_modules" && !name.starts_with('.') {
                walk(&path, root, out);
            }
        } else if kind.is_file()
            && Path::new(&name)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rs") || e.eq_ignore_ascii_case("md"))
        {
            out.push(path.strip_prefix(root).unwrap().to_path_buf());
        }
    }
}

#[test]
fn flags_only_allowlisted_files_of_this_repository() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root.canonicalize().unwrap();
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    assert!(files.len() > 100, "the walk found the workspace");
    let allowed: BTreeSet<&str> = ALLOWLIST
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let mut unexpected = Vec::new();
    for rel in files {
        let Ok(text) = std::fs::read_to_string(root.join(&rel)) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if let Some(hit) = scan_text(&text)
            && !allowed.contains(rel.as_str())
            && !allowed
                .iter()
                .any(|a| a.ends_with('/') && rel.starts_with(a))
        {
            unexpected.push(format!("{rel}: rule {} at line {}", hit.rule, hit.line));
        }
    }
    assert!(
        unexpected.is_empty(),
        "new secret-scanner hits (add true fixtures to tests/secret_scan_allowlist.txt):\n{}",
        unexpected.join("\n")
    );
}
