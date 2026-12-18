//! Which files the detectors read, by name.

use std::sync::Arc;

use gitaverse_arch_model::{FileRole, Wanted};

use crate::paths::{dir_of, file_name};

/// The most bytes read of one file.
pub(crate) const MAX_BYTES: u64 = 1024 * 1024;

/// Directories never read: dependencies, build output and git's own folder.
const SKIPPED_DIRS: [&str; 6] = ["node_modules", "target", "dist", "build", "vendor", ".git"];

/// Directories whose manifests of the later ecosystems are never read: Python environments and
/// installed packages.
const SKIPPED_ENV_DIRS: [&str; 3] = ["venv", ".venv", "site-packages"];

/// A file a detector reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileKind {
    /// `Cargo.toml`.
    CargoToml,
    /// `package.json`.
    PackageJson,
    /// `pnpm-workspace.yaml`.
    PnpmWorkspace,
    /// `Dockerfile`, `Dockerfile.*`, `*.Dockerfile`.
    Dockerfile,
    /// `docker-compose*.yml`, `compose*.yaml`.
    Compose,
    /// `Procfile`.
    Procfile,
    /// `fly.toml`.
    FlyToml,
    /// `vercel.json`.
    VercelJson,
    /// `netlify.toml`.
    NetlifyToml,
    /// `render.yaml`.
    RenderYaml,
    /// `.github/workflows/*.yml`.
    Workflow,
    /// `pyproject.toml`.
    PyProject,
    /// `requirements*.txt`, `*requirements.txt`.
    Requirements,
    /// `Pipfile`.
    Pipfile,
    /// `setup.cfg`.
    SetupCfg,
    /// `setup.py`.
    SetupPy,
    /// `go.mod`.
    GoMod,
    /// `pom.xml`.
    Pom,
    /// `build.gradle`, `build.gradle.kts`.
    GradleBuild,
    /// `settings.gradle`, `settings.gradle.kts`.
    GradleSettings,
    /// `*.sln`.
    Solution,
    /// `*.csproj`, `*.fsproj`.
    DotNetProject,
    /// `Chart.yaml`.
    HelmChart,
    /// `values.yaml`, `values-<env>.yaml`, `values.<env>.yaml`.
    HelmValues,
    /// `kustomization.yaml`, `kustomization.yml`.
    Kustomization,
    /// A YAML or JSON file that may be a Kubernetes manifest or a `CloudFormation` template (see
    /// [`kubernetes_named`] and [`cloudformation_named`]): its content decides.
    Resources,
    /// `*.tf`.
    Terraform,
    /// `Pulumi.yaml`.
    PulumiProject,
    /// `.gitlab-ci.yml` at the repository's root.
    GitLabCi,
}

impl FileKind {
    fn role(self) -> FileRole {
        match self {
            Self::CargoToml
            | Self::PackageJson
            | Self::PnpmWorkspace
            | Self::PyProject
            | Self::Requirements
            | Self::Pipfile
            | Self::SetupCfg
            | Self::SetupPy
            | Self::GoMod
            | Self::Pom
            | Self::GradleBuild
            | Self::GradleSettings
            | Self::Solution
            | Self::DotNetProject => FileRole::Manifest,
            Self::Workflow | Self::GitLabCi => FileRole::Pipeline,
            Self::HelmChart
            | Self::HelmValues
            | Self::Kustomization
            | Self::Resources
            | Self::Terraform
            | Self::PulumiProject
            | Self::Dockerfile
            | Self::Compose
            | Self::Procfile
            | Self::FlyToml
            | Self::VercelJson
            | Self::NetlifyToml
            | Self::RenderYaml => FileRole::Deployment,
        }
    }
}

/// What kind of file `path` is, `None` for a file no detector reads or one under a skipped
/// directory.
pub(crate) fn classify(path: &str) -> Option<FileKind> {
    let dir = dir_of(path);
    if dir
        .split('/')
        .any(|segment| SKIPPED_DIRS.contains(&segment))
    {
        return None;
    }
    let name = file_name(path);
    let yaml = std::path::Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"));
    let kind = match name {
        "Cargo.toml" => FileKind::CargoToml,
        "package.json" => FileKind::PackageJson,
        "pnpm-workspace.yaml" => FileKind::PnpmWorkspace,
        "Procfile" => FileKind::Procfile,
        "fly.toml" => FileKind::FlyToml,
        "vercel.json" => FileKind::VercelJson,
        "netlify.toml" => FileKind::NetlifyToml,
        "render.yaml" => FileKind::RenderYaml,
        "Dockerfile" => FileKind::Dockerfile,
        _ if name.starts_with("Dockerfile.") || name.ends_with(".Dockerfile") => {
            FileKind::Dockerfile
        }
        _ if yaml && (name.starts_with("docker-compose") || name.starts_with("compose")) => {
            FileKind::Compose
        }
        _ if yaml && dir == ".github/workflows" => FileKind::Workflow,
        _ => return later_ecosystem(dir, name),
    };
    Some(kind)
}

/// The manifests of the ecosystems added after the first detectors, never under a Python
/// environment or its installed packages.
fn later_ecosystem(dir: &str, name: &str) -> Option<FileKind> {
    if dir
        .split('/')
        .any(|segment| SKIPPED_ENV_DIRS.contains(&segment))
    {
        return None;
    }
    let stem = name.strip_suffix(".txt").unwrap_or("");
    let extension = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = match name {
        "pyproject.toml" => FileKind::PyProject,
        "Pipfile" => FileKind::Pipfile,
        "setup.cfg" => FileKind::SetupCfg,
        "setup.py" => FileKind::SetupPy,
        "go.mod" => FileKind::GoMod,
        "pom.xml" => FileKind::Pom,
        "build.gradle" | "build.gradle.kts" => FileKind::GradleBuild,
        "settings.gradle" | "settings.gradle.kts" => FileKind::GradleSettings,
        _ if extension == "sln" => FileKind::Solution,
        _ if extension == "csproj" || extension == "fsproj" => FileKind::DotNetProject,
        _ if stem.starts_with("requirements") || stem.ends_with("requirements") => {
            FileKind::Requirements
        }
        _ => return infrastructure(dir, name),
    };
    Some(kind)
}

/// Folders whose YAML files may be Kubernetes manifests (`base` and `overlays` are kustomize's).
const KUBERNETES_DIRS: [&str; 7] = [
    "k8s",
    "kubernetes",
    "manifests",
    "deploy",
    "deployment",
    "base",
    "overlays",
];

/// Words of a file name that may be a Kubernetes manifest.
const KUBERNETES_WORDS: [&str; 5] = ["deployment", "statefulset", "cronjob", "service", "ingress"];

/// Folders whose YAML and JSON files may be `CloudFormation` templates.
const CLOUDFORMATION_DIRS: [&str; 2] = ["cloudformation", "cfn"];

/// The infrastructure and CI files, after every earlier arm: files that hold only values first
/// (never read, in any folder) and files under a test folder (never read, see
/// [`in_test_folder`]), then rules on the file's name, then rules on a folder.
fn infrastructure(dir: &str, name: &str) -> Option<FileKind> {
    if holds_values(name) || in_test_folder(dir) {
        return None;
    }
    let kind = match name {
        ".gitlab-ci.yml" if dir.is_empty() => FileKind::GitLabCi,
        "Chart.yaml" => FileKind::HelmChart,
        "Pulumi.yaml" => FileKind::PulumiProject,
        "kustomization.yaml" | "kustomization.yml" => FileKind::Kustomization,
        _ if is_helm_values(name) => FileKind::HelmValues,
        _ if extension(name) == "tf" => FileKind::Terraform,
        _ if kubernetes_rule(dir, name) || cloudformation_rule(dir, name) => FileKind::Resources,
        _ => return None,
    };
    Some(kind)
}

/// Folders of tests: what they deploy is set up for a test, not the system's own.
const TEST_DIRS: [&str; 3] = ["tests", "__tests__", "e2e"];

/// Folders that name an environment by their child folder (`overlays/test`).
const ENVIRONMENT_PARENTS: [&str; 4] = ["overlays", "environments", "envs", "env"];

/// Whether `dir` is under a test folder: `tests`, `__tests__`, `e2e`, or `test` unless it names an
/// environment (`overlays/test`, `environments/test`).
fn in_test_folder(dir: &str) -> bool {
    let segments: Vec<&str> = dir.split('/').collect();
    segments.iter().enumerate().any(|(i, s)| {
        TEST_DIRS.contains(s)
            || (*s == "test"
                && !i
                    .checked_sub(1)
                    .and_then(|p| segments.get(p))
                    .is_some_and(|parent| ENVIRONMENT_PARENTS.contains(parent)))
    })
}

/// `*.tfvars`, `*.tfvars.json` and `Pulumi.<stack>.yaml`: values, whose names in the tree say
/// all that a fact needs.
fn holds_values(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tfvars") || lower.ends_with(".tfvars.json") {
        return true;
    }
    name.strip_prefix("Pulumi.")
        .and_then(|rest| {
            rest.strip_suffix(".yaml")
                .or_else(|| rest.strip_suffix(".yml"))
        })
        .is_some_and(|stack| !stack.is_empty())
}

/// `values.yaml`, `values-<env>.yaml`, `values.<env>.yaml`.
fn is_helm_values(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".yaml") else {
        return false;
    };
    stem == "values"
        || stem
            .strip_prefix("values-")
            .or_else(|| stem.strip_prefix("values."))
            .is_some_and(|env| !env.is_empty())
}

/// The lower-case extension of a file name (`""` when it has none).
fn extension(name: &str) -> String {
    std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn in_dir_named(dir: &str, names: &[&str]) -> bool {
    dir.split('/')
        .any(|segment| names.contains(&segment.to_ascii_lowercase().as_str()))
}

/// A YAML file in a Kubernetes folder, or whose name holds a workload's or a route's kind.
fn kubernetes_rule(dir: &str, name: &str) -> bool {
    if !matches!(extension(name).as_str(), "yaml" | "yml") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    KUBERNETES_WORDS.iter().any(|w| lower.contains(w)) || in_dir_named(dir, &KUBERNETES_DIRS)
}

/// `template.{yaml,yml,json}`, `*.template.{yaml,yml,json}`, or a YAML or JSON file in a
/// `CloudFormation` folder.
fn cloudformation_rule(dir: &str, name: &str) -> bool {
    let extension = extension(name);
    if !matches!(extension.as_str(), "yaml" | "yml" | "json") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower
        .get(..lower.len().saturating_sub(extension.len() + 1))
        .unwrap_or("");
    stem == "template" || stem.ends_with(".template") || in_dir_named(dir, &CLOUDFORMATION_DIRS)
}

/// Whether the Kubernetes detector's rules name `path` (a kustomization file, or a file of kind
/// [`FileKind::Resources`] that a Kubernetes rule names).
pub(crate) fn kubernetes_named(path: &str) -> bool {
    match classify(path) {
        Some(FileKind::Kustomization) => true,
        Some(FileKind::Resources) => kubernetes_rule(dir_of(path), file_name(path)),
        _ => false,
    }
}

/// Whether the `CloudFormation` detector's rules name `path` (a file of kind
/// [`FileKind::Resources`] that a `CloudFormation` rule names).
pub(crate) fn cloudformation_named(path: &str) -> bool {
    classify(path) == Some(FileKind::Resources)
        && cloudformation_rule(dir_of(path), file_name(path))
}

/// See [`crate::wanted`].
pub(crate) fn wanted(path: &str) -> Option<Wanted> {
    classify(path).map(|kind| Wanted {
        path: Arc::from(path),
        role: kind.role(),
        max_bytes: MAX_BYTES,
    })
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
