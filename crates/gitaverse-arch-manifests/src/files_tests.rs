use super::*;

fn role(path: &str) -> Option<FileRole> {
    wanted(path).map(|w| w.role)
}

#[test]
fn manifests_deployment_files_and_workflows_are_wanted() {
    for path in [
        "Cargo.toml",
        "crates/a/Cargo.toml",
        "package.json",
        "pnpm-workspace.yaml",
        "pyproject.toml",
        "services/api/requirements.txt",
        "requirements-dev.txt",
        "dev-requirements.txt",
        "Pipfile",
        "setup.cfg",
        "setup.py",
        "go.mod",
        "tools/go.mod",
        "pom.xml",
        "services/api/pom.xml",
        "build.gradle",
        "app/build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
        "Shop.sln",
        "src/Shop.Api/Shop.Api.csproj",
        "tools/Gen/Gen.fsproj",
    ] {
        assert_eq!(role(path), Some(FileRole::Manifest), "{path}");
    }
    for path in [
        "Dockerfile",
        "services/api/Dockerfile",
        "Dockerfile.dev",
        "api.Dockerfile",
        "docker-compose.yml",
        "docker-compose.prod.yaml",
        "compose.yaml",
        "compose.override.yml",
        "Procfile",
        "fly.toml",
        "web/vercel.json",
        "netlify.toml",
        "render.yaml",
    ] {
        assert_eq!(role(path), Some(FileRole::Deployment), "{path}");
    }
    assert_eq!(role(".github/workflows/ci.yml"), Some(FileRole::Pipeline));
    assert_eq!(
        role(".github/workflows/deploy.yaml"),
        Some(FileRole::Pipeline)
    );
    assert_eq!(wanted("Cargo.toml").map(|w| w.max_bytes), Some(1024 * 1024));
}

#[test]
fn other_files_and_skipped_directories_are_not() {
    for path in [
        "README.md",
        "src/main.rs",
        "Cargo.lock",
        "compose.json",
        ".github/workflows/sub/x.yml",
        ".github/ci.yml",
        "a/.github/workflows/ci.txt",
        "node_modules/x/package.json",
        "web/node_modules/x/package.json",
        "target/debug/Cargo.toml",
        "dist/Dockerfile",
        "build/package.json",
        "vendor/a/Cargo.toml",
        ".git/Procfile",
        "requirements.in",
        "docs/requirements.md",
        "venv/lib/pyproject.toml",
        ".venv/lib/python3.12/site-packages/x/setup.py",
        "lib/site-packages/x/requirements.txt",
        "vendor/github.com/x/y/go.mod",
        "go.sum",
        "gradle.properties",
        "build/build.gradle",
        "src/A/A.csproj.user",
        "Directory.Build.props",
    ] {
        assert_eq!(wanted(path), None, "{path}");
    }
}
