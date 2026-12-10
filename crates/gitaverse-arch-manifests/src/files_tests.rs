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
    ] {
        assert_eq!(wanted(path), None, "{path}");
    }
}
