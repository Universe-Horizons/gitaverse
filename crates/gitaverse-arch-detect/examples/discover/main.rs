//! Discovers the architecture of a folder and prints a summary:
//! `cargo run -p gitaverse-arch-detect --example discover -- <folder> [--name <name>]
//! [--out <dir>] [--baseline <folder>]`.
//!
//! The folder is walked with `std::fs` (the walk rules of `walk.rs`), planned, read and
//! discovered with `--name`, else the folder's name, as the fallback name of the system (a
//! worktree's folder is often not called after the repository). With `--out`, the
//! example writes `architecture.json` (the saved document) and `architecture.md` (the legend and
//! the six diagrams in colour). With `--baseline`, it discovers that folder the same way and
//! `architecture.md` starts with what changed since it, in its status styles.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "a command-line example: it reads the folder, writes the files and reports on the terminal"
)]

mod walk;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use gitaverse_arch_detect::{DiscoverOptions, discover};
use gitaverse_arch_export::{Changes, lint, render};
use gitaverse_arch_model::{ArchDocument, ArchModel, ExportSections, diff, summary, with_removed};

struct Args {
    folder: PathBuf,
    name: Option<String>,
    out: Option<PathBuf>,
    baseline: Option<PathBuf>,
}

fn args() -> Option<Args> {
    let mut it = std::env::args_os().skip(1);
    let mut folder = None;
    let (mut name, mut out, mut baseline) = (None, None, None);
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--name") => name = Some(it.next()?.into_string().ok()?),
            Some("--out") => out = Some(PathBuf::from(it.next()?)),
            Some("--baseline") => baseline = Some(PathBuf::from(it.next()?)),
            _ if folder.is_none() => folder = Some(PathBuf::from(a)),
            _ => return None,
        }
    }
    Some(Args {
        folder: folder?,
        name,
        out,
        baseline,
    })
}

/// The folder's own name (of its absolute form, so `.` has one).
fn folder_name(folder: &Path) -> String {
    std::fs::canonicalize(folder)
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "system".to_owned())
}

/// Discovers `folder`, with `name` (else the folder's name) as the fallback name of the system.
fn discover_folder(folder: &Path, name: Option<&str>) -> Result<ArchModel, String> {
    let (tree, files, cuts) = walk::collect(folder);
    let options = DiscoverOptions {
        root_name: Some(name.map_or_else(|| folder_name(folder), str::to_owned)),
        cuts,
        ..DiscoverOptions::default()
    };
    discover(&tree, &files, &options).map_err(|e| e.message().fallback.to_string())
}

fn print_summary(label: &str, model: &ArchModel) {
    let s = summary(model);
    let c = &model.coverage;
    println!("{label}: {}", model.system.name);
    println!(
        "  {} containers ({} data stores), {} components in {} layers, {} external systems, {} entities",
        s.services + s.data_stores,
        s.data_stores,
        s.components,
        model.layers.len(),
        s.external_systems,
        s.entities
    );
    println!(
        "  {} relations, {} environments, {} pipelines, {} flows, {} config names, {} actors",
        model.relations.len(),
        s.environments,
        s.pipelines,
        s.flows,
        model.config.len(),
        model.actors.len()
    );
    println!(
        "  read {} of {} files ({} bytes); detectors: {}",
        c.files_read,
        c.files_listed,
        c.bytes_read,
        c.detectors.join(", ")
    );
    if !c.not_found.is_empty() {
        println!("  not found: {}", c.not_found.join(", "));
    }
    let names = |ids: &[gitaverse_arch_model::ElementId]| {
        ids.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!(
        "  containers: {}",
        names(
            &model
                .containers
                .iter()
                .map(|x| x.id.clone())
                .collect::<Vec<_>>()
        )
    );
    println!(
        "  external systems: {}",
        names(
            &model
                .externals
                .iter()
                .map(|x| x.id.clone())
                .collect::<Vec<_>>()
        )
    );
    println!(
        "  environments: {}",
        names(
            &model
                .environments
                .iter()
                .map(|x| x.id.clone())
                .collect::<Vec<_>>()
        )
    );
    println!("  layers: {}", model.layers.join(", "));
    println!("  notes ({}):", model.notes.len());
    for n in &model.notes {
        println!("    - [{:?}] {}", n.kind, n.text);
    }
    println!("  cuts ({}):", c.cuts.len());
    for cut in &c.cuts {
        println!("    - {}: {}", cut.limit, cut.detail);
    }
}

fn main() -> ExitCode {
    let Some(args) = args() else {
        eprintln!("usage: discover <folder> [--name <name>] [--out <dir>] [--baseline <folder>]");
        return ExitCode::from(2);
    };
    let model = match discover_folder(&args.folder, args.name.as_deref()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("discovery failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    print_summary("system", &model);

    let baseline = match &args.baseline {
        Some(b) => match discover_folder(b, None) {
            Ok(m) => {
                print_summary("baseline", &m);
                Some((folder_name(b), m))
            }
            Err(e) => {
                eprintln!("discovery of the baseline failed: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let compared = baseline.as_ref().map(|(name, base)| {
        let d = diff(base, &model);
        let merged = with_removed(base, &model, &d);
        (name.clone(), d, merged)
    });
    if let Some((name, d, _)) = &compared {
        println!(
            "changes since {name}: {} new, {} changed, {} removed",
            d.counts.new, d.counts.changed, d.counts.removed
        );
        for (id, c) in &d.changes {
            if c.status != gitaverse_arch_model::Status::Unchanged {
                let attrs: Vec<&str> = c.attrs.iter().map(|a| a.key.as_ref()).collect();
                println!("  {:?} {id} {}", c.status, attrs.join(", "));
            }
        }
    }

    let Some(out) = args.out else {
        return ExitCode::SUCCESS;
    };
    let changes = compared.as_ref().map(|(name, d, merged)| Changes {
        since: name,
        diff: d,
        merged,
    });
    let markdown = render(&model, &ExportSections::default(), "", changes.as_ref());
    let issues = lint(&markdown);
    if !issues.is_empty() {
        eprintln!("the Mermaid lint found {} issues: {issues:?}", issues.len());
    }
    let json = match ArchDocument::new(model).to_json() {
        Ok(j) => j,
        Err(e) => {
            eprintln!("cannot write the document: {}", e.message().fallback);
            return ExitCode::FAILURE;
        }
    };
    let written = std::fs::create_dir_all(&out)
        .and_then(|()| std::fs::write(out.join("architecture.json"), json))
        .and_then(|()| std::fs::write(out.join("architecture.md"), markdown));
    if let Err(e) = written {
        eprintln!("cannot write to {}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    println!(
        "wrote {} and {}",
        out.join("architecture.json").display(),
        out.join("architecture.md").display()
    );
    ExitCode::SUCCESS
}
