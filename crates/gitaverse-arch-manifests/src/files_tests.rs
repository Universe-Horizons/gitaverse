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

#[test]
fn files_the_earlier_detectors_read_stay_theirs() {
    assert_eq!(
        classify(".github/workflows/deployment.yml"),
        Some(FileKind::Workflow)
    );
    assert_eq!(
        classify("deploy/docker-compose.yml"),
        Some(FileKind::Compose)
    );
    assert_eq!(classify("k8s/render.yaml"), Some(FileKind::RenderYaml));
    assert_eq!(classify("deploy/package.json"), Some(FileKind::PackageJson));
    assert_eq!(classify("cfn/package.json"), Some(FileKind::PackageJson));
}

#[test]
fn values_files_are_never_wanted_in_any_folder() {
    for path in [
        "prod.tfvars",
        "terraform.tfvars",
        "infra/staging.auto.tfvars",
        "infra/envs/prod/prod.tfvars.json",
        "k8s/x.tfvars",
        "cfn/a.tfvars.json",
        "Pulumi.dev.yaml",
        "infra/Pulumi.prod.yaml",
        "k8s/Pulumi.staging.yaml",
        "deploy/Pulumi.dev.yml",
        "cloudformation/Pulumi.dev.yaml",
    ] {
        assert_eq!(wanted(path), None, "{path}");
    }
}

#[test]
fn infrastructure_and_ci_files_are_wanted_by_name_then_by_folder() {
    let cases = [
        (".gitlab-ci.yml", FileKind::GitLabCi),
        ("Chart.yaml", FileKind::HelmChart),
        ("k8s/charts/web/Chart.yaml", FileKind::HelmChart),
        ("charts/web/values.yaml", FileKind::HelmValues),
        ("k8s/values-prod.yaml", FileKind::HelmValues),
        ("charts/web/values.staging.yaml", FileKind::HelmValues),
        ("Pulumi.yaml", FileKind::PulumiProject),
        ("deploy/Pulumi.yaml", FileKind::PulumiProject),
        ("k8s/base/kustomization.yaml", FileKind::Kustomization),
        ("kustomization.yml", FileKind::Kustomization),
        ("main.tf", FileKind::Terraform),
        ("infra/environments/prod/main.tf", FileKind::Terraform),
        ("k8s/api.yaml", FileKind::Resources),
        ("kubernetes/x/y.yml", FileKind::Resources),
        ("manifests/config.yaml", FileKind::Resources),
        ("deploy/template.yaml", FileKind::Resources),
        ("deployment/a.yaml", FileKind::Resources),
        ("ops/base/api.yaml", FileKind::Resources),
        ("ops/overlays/prod/patch.yaml", FileKind::Resources),
        ("api-deployment.yaml", FileKind::Resources),
        ("svc/web-Service.yml", FileKind::Resources),
        ("cron/backup-cronjob.yaml", FileKind::Resources),
        ("ingress.yaml", FileKind::Resources),
        ("db-statefulset.yml", FileKind::Resources),
        ("template.yaml", FileKind::Resources),
        ("template.yml", FileKind::Resources),
        ("template.json", FileKind::Resources),
        ("infra/api.template.json", FileKind::Resources),
        ("stack.template.yaml", FileKind::Resources),
        ("cloudformation/network.json", FileKind::Resources),
        ("infra/cfn/queue.yml", FileKind::Resources),
    ];
    for (path, kind) in cases {
        assert_eq!(classify(path), Some(kind), "{path}");
    }
    assert_eq!(role(".gitlab-ci.yml"), Some(FileRole::Pipeline));
    for path in ["main.tf", "Chart.yaml", "template.json", "k8s/api.yaml"] {
        assert_eq!(role(path), Some(FileRole::Deployment), "{path}");
    }
    for path in [
        "ci/.gitlab-ci.yml",
        "config/settings.yaml",
        "k8s/api.json",
        "templates.yaml",
        "my-template.json",
        "values.yml",
        "values-.yaml",
        "Chart.yml",
        "main.tf.json",
        "build/k8s/api.yaml",
        "venv/k8s/api.yaml",
    ] {
        assert_eq!(wanted(path), None, "{path}");
    }
}

#[test]
fn each_resources_rule_names_its_own_files() {
    for path in [
        "k8s/api.yaml",
        "ops/overlays/prod/patch.yaml",
        "api-deployment.yaml",
        "deploy/template.yaml",
        "k8s/kustomization.yaml",
    ] {
        assert!(kubernetes_named(path), "{path}");
    }
    for path in [
        "template.yaml",
        "infra/api.template.json",
        "cfn/queue.yml",
        "cloudformation/network.json",
        "deploy/template.yaml",
    ] {
        assert!(cloudformation_named(path), "{path}");
    }
    for path in [
        "template.yaml",
        "cfn/queue.yml",
        "Chart.yaml",
        "k8s/render.yaml",
    ] {
        assert!(!kubernetes_named(path), "{path}");
    }
    for path in [
        "k8s/api.yaml",
        "api-deployment.yaml",
        "kustomization.yaml",
        "main.tf",
    ] {
        assert!(!cloudformation_named(path), "{path}");
    }
}

#[test]
fn infrastructure_under_a_test_folder_is_not_wanted_but_a_test_environment_is() {
    for path in [
        "tests/e2e/deployment.yaml",
        "e2e/k8s/api.yaml",
        "test/main.tf",
        "services/api/__tests__/template.yaml",
        "tests/charts/web/Chart.yaml",
        "test/infra/Pulumi.yaml",
    ] {
        assert_eq!(role(path), None, "{path}");
    }
    for path in [
        "k8s/overlays/test/kustomization.yaml",
        "infra/environments/test/main.tf",
        "deploy/test-deployment.yaml",
        "testing/k8s/deployment.yaml",
    ] {
        assert!(role(path).is_some(), "{path}");
    }
}
