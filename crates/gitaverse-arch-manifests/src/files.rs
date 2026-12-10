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
            Self::Workflow => FileRole::Pipeline,
            Self::Dockerfile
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
        _ => return None,
    };
    Some(kind)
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
