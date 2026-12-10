//! Gitaverse discovers itself (I): the live working tree, two levels above this crate, walked
//! with the walk of the `discover` example. Invariants are asserted, so the test survives new
//! crates and new workflows: among them, that build scripts, benches and examples prove nothing,
//! that git is found where Gitaverse really locates it, and that the programs are linked, as
//! inferred, to what their libraries use. The external systems alone are pinned: a new one is
//! either a system Gitaverse starts to talk to or a false find, and both are to be looked at.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the test reads the repository's own working tree"
)]

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use gitaverse_arch_detect::{DiscoverOptions, discover, is_test_data};
use gitaverse_arch_model::{
    ArchModel, Confidence, ContainerKind, Evidence, ExternalCategory, validate,
};
use gitaverse_change_map::{PathKind, path_kind};

use support::walk;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf()
}

fn model() -> ArchModel {
    let root = repository();
    let (tree, files, cuts) = walk::collect(&root);
    let options = DiscoverOptions {
        root_name: Some("gitaverse".to_owned()),
        cuts,
        ..DiscoverOptions::default()
    };
    discover(&tree, &files, &options).unwrap()
}

/// Every evidence of the model, with what it proves.
fn evidence<'m>(m: &'m ArchModel) -> Vec<(String, &'m Evidence)> {
    let mut out: Vec<(String, &'m Evidence)> = Vec::new();
    let mut add = |id: String, es: &'m [Evidence]| {
        out.extend(es.iter().map(|e| (id.clone(), e)));
    };
    add("system".to_owned(), &m.system.evidence);
    for x in &m.actors {
        add(x.id.to_string(), &x.evidence);
    }
    for x in &m.externals {
        add(x.id.to_string(), &x.evidence);
    }
    for x in &m.containers {
        add(x.id.to_string(), &x.evidence);
    }
    for x in &m.components {
        add(x.id.to_string(), &x.evidence);
    }
    for x in &m.entities {
        add(x.id.to_string(), &x.evidence);
    }
    for x in &m.relations {
        add(x.id.to_string(), &x.evidence);
    }
    for x in &m.environments {
        add(x.id.to_string(), &x.evidence);
    }
    for x in &m.pipelines {
        add(x.id.to_string(), &x.evidence);
        for j in &x.jobs {
            add(j.id.to_string(), &j.evidence);
        }
    }
    for x in &m.config {
        add(x.id().to_string(), &x.evidence);
    }
    for x in &m.notes {
        add(format!("note {}", x.text), &x.evidence);
    }
    out
}

#[test]
fn gitaverse_discovers_itself() {
    let root = repository();
    let m = model();
    validate(&m).unwrap();

    // Every directory of crates/ with a manifest is a component.
    let mut crates = Vec::new();
    for entry in fs::read_dir(root.join("crates")).unwrap() {
        let path = entry.unwrap().path();
        if path.join("Cargo.toml").is_file() {
            crates.push(format!(
                "crates/{}",
                path.file_name().unwrap().to_string_lossy()
            ));
        }
    }
    assert!(crates.len() > 40, "{} crates", crates.len());
    let components: BTreeSet<&str> = m.components.iter().map(|c| &*c.root).collect();
    for c in &crates {
        assert!(components.contains(c.as_str()), "{c} is a component");
    }

    // The programs, each once, and no test helper program.
    for (name, kind, root) in [
        (
            "gitaverse",
            ContainerKind::Desktop,
            Some("crates/gitaverse-desktop"),
        ),
        (
            "gitaverse-core",
            ContainerKind::Cli,
            Some("crates/gitaverse-cli"),
        ),
        (
            "gitaverse-askpass",
            ContainerKind::Cli,
            Some("crates/gitaverse-git-remote"),
        ),
        ("gitaverse-imagination-mcp", ContainerKind::Cli, None),
        ("gitaverse-xtask", ContainerKind::Tool, None),
    ] {
        let found: Vec<_> = m.containers.iter().filter(|c| &*c.name == name).collect();
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        assert_eq!(found[0].kind, kind, "{name}");
        if let Some(root) = root {
            assert_eq!(found[0].root.as_deref(), Some(root), "{name}");
        }
    }
    assert!(
        m.containers.iter().all(|c| !c.name.contains("test")),
        "no test helper program: {:?}",
        m.containers.iter().map(|c| &c.name).collect::<Vec<_>>()
    );

    // The Anthropic API, proven by the adapter's constants.
    let anthropic = m
        .externals
        .iter()
        .find(|e| e.id.as_str() == "ext:anthropic-api")
        .expect("ext:anthropic-api");
    assert!(
        anthropic
            .evidence
            .iter()
            .any(|e| &*e.path == "crates/gitaverse-adapter-claude/src/constants.rs"),
        "{:?}",
        anthropic.evidence
    );
    // GitLab, proven by the adapter that keeps its host as a bare `gitlab.com`.
    let gitlab = m
        .externals
        .iter()
        .find(|e| e.id.as_str() == "ext:gitlab-api")
        .expect("ext:gitlab-api");
    assert_eq!(&*gitlab.name, "GitLab API");
    assert_eq!(gitlab.category, ExternalCategory::SourceHosting);
    assert!(
        gitlab.evidence.iter().any(|e| &*e.path
            == "crates/gitaverse-adapter-hosting-gitlab/src/lib.rs"
            && &*e.matched == "gitlab.com"),
        "{:?}",
        gitlab.evidence
    );
    // User-facing text is no use: the clone dialog's hint `("GitLab", "gitlab.com")` names the
    // host, and the UI crates talk to no external system.
    for e in &m.externals {
        assert!(
            e.evidence
                .iter()
                .all(|ev| !ev.path.starts_with("crates/gitaverse-ui-")),
            "{}: {:?}",
            e.id.as_str(),
            e.evidence
        );
    }
    for r in &m.relations {
        assert!(
            !(r.from.as_str().starts_with("cmp:crates/gitaverse-ui-")
                && r.to.as_str().starts_with("ext:")),
            "{} -> {}",
            r.from.as_str(),
            r.to.as_str()
        );
    }

    // The external systems Gitaverse talks to, and no other.
    let externals: BTreeSet<&str> = m.externals.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        externals,
        BTreeSet::from([
            "ext:anthropic-api",
            "ext:azure-devops",
            "ext:bitbucket-api",
            "ext:git",
            "ext:github-api",
            "ext:gitlab-api",
            "ext:os-keychain",
        ])
    );

    for absent in ["ext:postgresql", "ext:stripe", "ext:sendgrid"] {
        assert!(
            m.externals.iter().all(|e| e.id.as_str() != absent),
            "{absent} is a product only the tests name"
        );
    }

    // One pipeline per workflow file.
    let workflows: BTreeSet<String> = fs::read_dir(root.join(".github/workflows"))
        .map(|d| {
            d.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| {
                    Path::new(n).extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml")
                    })
                })
                .map(|n| format!(".github/workflows/{n}"))
                .collect()
        })
        .unwrap_or_default();
    let pipelines: BTreeSet<String> = m.pipelines.iter().map(|p| p.path.to_string()).collect();
    assert_eq!(pipelines, workflows);
    // A job named with `${{ }}` expressions (the Linux install and the git matrix) reads each
    // as `per <path>`: no raw expression reaches a name the app or the document shows.
    for j in m.pipelines.iter().flat_map(|p| &p.jobs) {
        assert!(
            !j.name.contains("${{") && !j.name.contains("}}"),
            "{} is named {:?}",
            j.id,
            j.name
        );
    }
    if workflows.is_empty() {
        assert!(
            m.coverage
                .not_found
                .iter()
                .any(|n| &**n == "github-actions")
        );
    }

    // Evidence: never in test data, never test code for what the program talks to, always a
    // file that exists with its lines inside it.
    for (id, e) in evidence(&m) {
        assert!(!is_test_data(&e.path), "{id}: {}", e.path);
        let proves_use = id.starts_with("ext:")
            || id.starts_with("cfg:")
            || (id.starts_with("rel:") && id.contains("->ext:"));
        if proves_use {
            assert_ne!(path_kind(&e.path), PathKind::Test, "{id}: {}", e.path);
        }
        let file = root.join(&*e.path);
        let text = fs::read_to_string(&file)
            .unwrap_or_else(|err| panic!("{id}: {} cannot be read: {err}", e.path));
        if let Some(lines) = e.lines {
            let count = u32::try_from(text.lines().count()).unwrap();
            assert!(lines.start >= 1, "{id}: {}", e.path);
            assert!(
                lines.start + lines.lines.saturating_sub(1) <= count.max(1),
                "{id}: {}:{} past the end ({count} lines)",
                e.path,
                lines.start
            );
        }
    }
    for c in &m.containers {
        for ep in &c.entrypoints {
            assert_ne!(path_kind(&ep.evidence.path), PathKind::Test, "{}", c.id);
        }
    }

    // Build scripts, benches and examples are not the program: they prove no external system,
    // relation, configuration name or entry point.
    let not_the_program = |path: &str| {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        dir.split('/').any(|s| s == "examples" || s == "benches")
            || (name == "build.rs" && root.join(dir).join("Cargo.toml").is_file())
    };
    for (id, e) in evidence(&m) {
        let proves = id.starts_with("ext:") || id.starts_with("rel:") || id.starts_with("cfg:");
        if proves {
            assert!(!not_the_program(&e.path), "{id}: {}", e.path);
        }
    }
    for c in &m.containers {
        for ep in &c.entrypoints {
            assert!(
                !not_the_program(&ep.evidence.path),
                "{}: {}",
                c.id,
                ep.evidence.path
            );
        }
    }

    // git, found where Gitaverse locates it.
    let git = m
        .externals
        .iter()
        .find(|e| e.id.as_str() == "ext:git")
        .expect("ext:git");
    assert!(
        git.evidence
            .iter()
            .any(|e| e.path.starts_with("crates/gitaverse-git-exec/src/")),
        "{:?}",
        git.evidence
    );

    // The programs do what their libraries do: inferred links, never exact ones.
    for program in [
        "ctr:crates/gitaverse-cli#gitaverse-core",
        "ctr:crates/gitaverse-desktop#gitaverse",
    ] {
        for system in ["ext:anthropic-api", "ext:git"] {
            let r = m
                .relations
                .iter()
                .find(|r| r.from.as_str() == program && r.to.as_str() == system)
                .unwrap_or_else(|| panic!("{program} -> {system}"));
            assert_ne!(r.confidence, Confidence::Exact, "{}", r.id);
        }
    }
}
