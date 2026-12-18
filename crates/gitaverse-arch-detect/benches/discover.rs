//! Benchmark (B) of `discover` over a generated Cargo workspace of 2,000 packages (target median
//! < 500 ms): every package a manifest and a source file, one in ten a binary, each depending on
//! the one before it and reading one configuration name. Never asserted in `cargo test`; prints
//! one `gitaverse-bench` protocol line (`cargo xtask bench -p gitaverse-arch-detect`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stdout,
    reason = "benchmark setup and output"
)]

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use gitaverse_arch_detect::{Budget, DiscoverOptions, discover, plan};
use gitaverse_arch_model::{SourceFile, TreeEntry};
use gitaverse_test_support::bench::{Bench, args, selected};

const PACKAGES: usize = 2_000;

/// The files of the generated workspace.
fn workspace() -> Vec<(String, String)> {
    let mut files = vec![(
        "Cargo.toml".to_owned(),
        "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n".to_owned(),
    )];
    for i in 0..PACKAGES {
        let mut manifest = format!(
            "[package]\nname = \"pkg-{i}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n"
        );
        if i > 0 {
            let previous = i - 1;
            let _ = writeln!(
                manifest,
                "pkg-{previous} = {{ path = \"../pkg-{previous}\" }}"
            );
        }
        files.push((format!("crates/pkg-{i}/Cargo.toml"), manifest));
        let source = format!(
            "pub fn value_{i}() -> Option<String> {{\n    std::env::var(\"PKG_{i}_SETTING\").ok()\n}}\n"
        );
        if i % 10 == 0 {
            files.push((
                format!("crates/pkg-{i}/src/main.rs"),
                format!("{source}\nfn main() {{\n    let _ = value_{i}();\n}}\n"),
            ));
        } else {
            files.push((format!("crates/pkg-{i}/src/lib.rs"), source));
        }
    }
    files
}

fn main() -> std::io::Result<()> {
    let args = args();
    let mut out = std::io::stdout().lock();
    let all = workspace();
    let tree: Vec<TreeEntry> = all
        .iter()
        .map(|(p, t)| TreeEntry {
            path: Arc::from(p.as_str()),
            size: Some(t.len() as u64),
        })
        .collect();
    let budget = Budget::default();
    let planned = plan(&tree, &budget);
    let files: Vec<SourceFile> = planned
        .wanted
        .iter()
        .filter_map(|w| {
            all.iter()
                .find(|(p, _)| *p == *w.path)
                .map(|(_, t)| SourceFile {
                    path: Arc::clone(&w.path),
                    role: w.role,
                    text: Arc::from(t.as_str()),
                })
        })
        .collect();
    let options = DiscoverOptions {
        root_name: Some("workspace".to_owned()),
        ..DiscoverOptions::default()
    };

    let name = "arch-detect/discover 2,000 packages (target < 500 ms)";
    if selected(name, &args) {
        Bench::new(name)
            .iterations(5)
            .target(Duration::from_millis(500))
            .run(&mut out, || {
                let model = discover(&tree, &files, &options).expect("a valid model");
                model.components.len()
            })?;
    }
    Ok(())
}
