//! Gitaverse architecture detectors for manifests, deployment files and CI workflows.
//!
//! Reads the structure and deployment of a repository from its files' texts: packages and
//! workspaces (Cargo, npm, pnpm, Python, Go, Maven, Gradle, .NET), deployables, Dockerfiles,
//! compose files, Procfiles, hosting files, GitHub Actions workflows, and infrastructure and CI
//! files (Kubernetes manifests and kustomize overlays, Terraform, Helm charts, Pulumi projects,
//! `CloudFormation` and SAM templates, GitLab CI pipelines). Each detector returns facts with
//! evidence ([`gitaverse_arch_model::Facts`]); `gitaverse-arch-detect` assembles them into a
//! model.
//!
//! Every fact points at the file and the lines that prove it, and its `matched` text is built
//! from names and key paths: the value of an environment entry is never read into a fact.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

mod cargo;
mod cloudformation;
mod common;
mod compose;
mod dockerfile;
mod dotnet;
mod files;
mod github_actions;
mod gitlab_ci;
mod go;
mod gradle;
mod hcl;
mod helm;
mod hosting;
mod json_doc;
mod jvm;
mod kubernetes;
mod lines;
mod maven;
mod npm;
mod paths;
mod procfile;
mod products;
mod pulumi;
mod python;
mod scan;
mod terraform;
mod toml_doc;
mod xml_doc;
mod yaml;

use std::sync::Arc;

use gitaverse_arch_model::{Facts, SourceFile, TreeEntry, Wanted};

use crate::common::Input;
use crate::files::FileKind;

/// A detector: its name, the files whose presence in the tree means it found something (`None`
/// for a detector whose content decides, which adds itself to [`Facts::not_found`]), and how it
/// runs.
type Detector = (
    &'static str,
    Option<&'static [FileKind]>,
    fn(&Input<'_>, &mut Facts),
);

/// Whether a detector of this crate wants to read the file at `path` (repository-relative), of
/// `size` bytes when known, and why: `None` for a file none of them reads.
///
/// Manifests (`Cargo.toml`, `package.json`, `pnpm-workspace.yaml`; `pyproject.toml`,
/// `requirements*.txt`, `Pipfile`, `setup.cfg`, `setup.py`; `go.mod`; `pom.xml`, `build.gradle`, `build.gradle.kts`, `settings.gradle`,
/// `settings.gradle.kts`; `*.sln`, `*.csproj`, `*.fsproj`), deployment files (Dockerfiles,
/// compose files, `Procfile`, `fly.toml`, `vercel.json`, `netlify.toml`, `render.yaml`), workflows
/// (`.github/workflows/*.yml`), then infrastructure and CI files: `.gitlab-ci.yml` at the root,
/// `Chart.yaml` and Helm values files, `Pulumi.yaml`, kustomization files, `*.tf`, and YAML or
/// JSON files that may be Kubernetes manifests or `CloudFormation` templates (by their name or
/// folder: their content decides). `*.tfvars`, `*.tfvars.json` and `Pulumi.<stack>.yaml` hold
/// values and are never read, nor is an infrastructure file under a test folder (`tests`,
/// `__tests__`, `e2e`, or `test` unless it names an environment as in `overlays/test`). Nothing
/// under `node_modules`, `target`, `dist`, `build`, `vendor`
/// or `.git`, and from the Python manifests on nothing under `venv`, `.venv` or `site-packages`;
/// at most 1 MiB of each. The size does not change the answer: the plan applies the budgets and
/// reports what they cut.
pub fn wanted(path: &str, size: Option<u64>) -> Option<Wanted> {
    let _ = size;
    files::wanted(path)
}

/// Runs every detector of this crate over `files` (the texts of files [`wanted`] chose), with
/// `tree` (every file of the repository) for what a detector infers from paths alone.
///
/// The detectors are `cargo`, `npm`, `dockerfile`, `compose`, `procfile`, `hosting`,
/// `github-actions`, `python`, `go`, `jvm`, `dotnet`, `kubernetes`, `terraform`, `helm`, `pulumi`, `cloudformation` and `gitlab-ci`: each adds its
/// name
/// to [`Facts::detectors`], and to [`Facts::not_found`] when neither the tree nor the files hold
/// one of its files (for `kubernetes` and `cloudformation`, whose files' content decides, when no
/// file read held a manifest or a template and none their rules name was left unread). A file that does not parse adds a note
/// and nothing else. The order of `tree` and `files` does not change the result.
pub fn detect(tree: &[TreeEntry], files: &[SourceFile]) -> Facts {
    let input = Input::new(tree, files);
    let mut facts = Facts::default();
    let detectors: [Detector; 17] = [
        (cargo::NAME, Some(&[FileKind::CargoToml]), cargo::detect),
        (
            npm::NAME,
            Some(&[FileKind::PackageJson, FileKind::PnpmWorkspace]),
            npm::detect,
        ),
        (
            dockerfile::NAME,
            Some(&[FileKind::Dockerfile]),
            dockerfile::detect,
        ),
        (compose::NAME, Some(&[FileKind::Compose]), compose::detect),
        (
            procfile::NAME,
            Some(&[FileKind::Procfile]),
            procfile::detect,
        ),
        (hosting::NAME, Some(&hosting::KINDS), hosting::detect),
        (
            github_actions::NAME,
            Some(&[FileKind::Workflow]),
            github_actions::detect,
        ),
        (python::NAME, Some(&python::KINDS), python::detect),
        (go::NAME, Some(&go::KINDS), go::detect),
        (jvm::NAME, Some(&jvm::KINDS), jvm::detect),
        (dotnet::NAME, Some(&dotnet::KINDS), dotnet::detect),
        (kubernetes::NAME, None, kubernetes::detect),
        (
            terraform::NAME,
            Some(&[FileKind::Terraform]),
            terraform::detect,
        ),
        (helm::NAME, Some(&helm::PRESENCE), helm::detect),
        (
            pulumi::NAME,
            Some(&[FileKind::PulumiProject]),
            pulumi::detect,
        ),
        (cloudformation::NAME, None, cloudformation::detect),
        (
            gitlab_ci::NAME,
            Some(&[FileKind::GitLabCi]),
            gitlab_ci::detect,
        ),
    ];
    for (name, kinds, run) in detectors {
        facts.detectors.push(Arc::from(name));
        if kinds.is_some_and(|k| !input.has_any(k)) {
            facts.not_found.push(Arc::from(name));
        }
        run(&input, &mut facts);
    }
    facts
}
