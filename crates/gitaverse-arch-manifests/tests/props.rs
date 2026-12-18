//! Property tests (P): the detectors never panic or loop on arbitrary text for any file name
//! they read, and the order of the files never changes the facts.

#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside the test functions"
)]

use std::sync::Arc;

use gitaverse_arch_manifests::{detect, wanted};
use gitaverse_arch_model::{SourceFile, TreeEntry};
use proptest::prelude::*;

const NAMES: [&str; 38] = [
    "Cargo.toml",
    "crates/a/Cargo.toml",
    "package.json",
    "pnpm-workspace.yaml",
    "Dockerfile",
    "api/Dockerfile.dev",
    "docker-compose.yml",
    "compose.prod.yaml",
    "Procfile",
    "fly.toml",
    "vercel.json",
    "netlify.toml",
    "render.yaml",
    ".github/workflows/ci.yml",
    "pyproject.toml",
    "services/api/requirements-dev.txt",
    "Pipfile",
    "setup.cfg",
    "setup.py",
    "go.mod",
    "tools/go.mod",
    "pom.xml",
    "app/build.gradle.kts",
    "build.gradle",
    "settings.gradle",
    "Shop.sln",
    "src/Shop.Api/Shop.Api.csproj",
    "tools/Gen/Gen.fsproj",
    "k8s/api-deployment.yaml",
    "k8s/overlays/prod/kustomization.yaml",
    "infra/environments/prod/main.tf",
    "charts/web/Chart.yaml",
    "charts/web/values-prod.yaml",
    "infra/Pulumi.yaml",
    "template.yaml",
    "deploy/template.yaml",
    "infra/cfn/api.template.json",
    ".gitlab-ci.yml",
];

/// Text made of the tokens these formats are built from, so the parsers go deep.
fn structured() -> impl Strategy<Value = String> {
    let token = prop_oneof![
        Just("services:\n".to_owned()),
        Just("jobs:\n".to_owned()),
        Just("on:".to_owned()),
        Just("  - ".to_owned()),
        Just(": ".to_owned()),
        Just("\n".to_owned()),
        Just("  ".to_owned()),
        Just("&a ".to_owned()),
        Just("*a".to_owned()),
        Just("<<: ".to_owned()),
        Just("[".to_owned()),
        Just("]".to_owned()),
        Just("{".to_owned()),
        Just("}".to_owned()),
        Just("\"".to_owned()),
        Just(",".to_owned()),
        Just("=".to_owned()),
        Just("[[bin]]\n".to_owned()),
        Just("[package]\nname = \"x\"\n".to_owned()),
        Just("FROM a AS b\n".to_owned()),
        Just("EXPOSE 1-65535\n".to_owned()),
        Just("\\\n".to_owned()),
        Just("<<EOF\n".to_owned()),
        Just("${{ secrets.X }}".to_owned()),
        Just("run: cargo test\n".to_owned()),
        Just("[project]\nname = \"x\"\ndependencies = [\"flask\"]\n".to_owned()),
        Just("[tool.poetry.group.dev.dependencies]\n".to_owned()),
        Just("-e ../x\n".to_owned()),
        Just("install_requires=[".to_owned()),
        Just("celery[redis]>=5; python_version < '3'".to_owned()),
        Just("module example.com/x\n".to_owned()),
        Just("require (\n".to_owned()),
        Just(")\n".to_owned()),
        Just(" // indirect\n".to_owned()),
        Just("replace a => ../tools\n".to_owned()),
        Just("<project><artifactId>a</artifactId>".to_owned()),
        Just("<dependencies><dependency><groupId>g</groupId><artifactId>x</artifactId>".to_owned()),
        Just("</dependency></dependencies></project>".to_owned()),
        Just("dependencies {\n".to_owned()),
        Just("plugins {\n".to_owned()),
        Just("implementation(\"g:a:1\")\n".to_owned()),
        Just("include ':app', \n".to_owned()),
        Just("/* ".to_owned()),
        Just("\"\"\"".to_owned()),
        Just("<Project Sdk=\"Microsoft.NET.Sdk.Web\">".to_owned()),
        Just("<ItemGroup><PackageReference Include=\"x\" />".to_owned()),
        Just("<ProjectReference Include=\"..\\A\\A.csproj\" />".to_owned()),
        Just("</ItemGroup></Project>".to_owned()),
        Just("Project(\"{G}\") = \"A\", \"src\\A\\A.csproj\", \"{H}\"\n".to_owned()),
        Just("apiVersion: v1\n".to_owned()),
        Just("kind: Deployment\n".to_owned()),
        Just("kind: Service\n".to_owned()),
        Just("kind: Ingress\n".to_owned()),
        Just("metadata:\n  name: api\n".to_owned()),
        Just("containers:\n".to_owned()),
        Just("resources:\n  - ../../base\n".to_owned()),
        Just("---\n".to_owned()),
        Just("resource \"aws_db_instance\" \"db\" {\n".to_owned()),
        Just("provider \"aws\" {\n  region = \"eu-west-1\"\n".to_owned()),
        Just("engine = \"postgres\"\n".to_owned()),
        Just("module \"app\" { source = \"../x\" }\n".to_owned()),
        Just("<<-EOT\n".to_owned()),
        Just("EOT\n".to_owned()),
        Just("${".to_owned()),
        Just("# ".to_owned()),
        Just("dependencies:\n  - name: postgresql\n    repository: bitnami\n".to_owned()),
        Just("image:\n  repository: x\n".to_owned()),
        Just("replicaCount: 2\n".to_owned()),
        Just("name: shop\nruntime:\n  name: nodejs\n".to_owned()),
        Just("Resources:\n".to_owned()),
        Just("Type: AWS::Serverless::Function\n".to_owned()),
        Just("Properties:\n  Engine: postgres\n".to_owned()),
        Just("!Ref ".to_owned()),
        Just("{\"Resources\": {\"A\": {\"Type\": \"AWS::S3::Bucket\"}}}".to_owned()),
        Just("AWSTemplateFormatVersion".to_owned()),
        Just("spec:\n  inputs:\n".to_owned()),
        Just("stages: [build, test]\n".to_owned()),
        Just("extends: [.a, .b]\n".to_owned()),
        Just(".a:\n  extends: .b\n".to_owned()),
        Just("!reference [.a, script]".to_owned()),
        Just("script:\n".to_owned()),
        Just("needs: []\n".to_owned()),
        Just("rules:\n  - if: $CI_COMMIT_TAG\n".to_owned()),
        Just("$[[ inputs.env ]]".to_owned()),
        "[a-z0-9_.-]{1,6}",
    ];
    prop::collection::vec(token, 0..80).prop_map(|t| t.concat())
}

fn file(path: &str, text: String) -> SourceFile {
    SourceFile {
        path: Arc::from(path),
        role: wanted(path, None).map(|w| w.role).unwrap(),
        text: Arc::from(text),
    }
}

proptest! {
    #[test]
    fn detect_never_panics_on_arbitrary_text(
        name in prop::sample::select(NAMES.to_vec()),
        text in prop_oneof![any::<String>(), structured()],
    ) {
        let facts = detect(&[], &[file(name, text)]);
        prop_assert_eq!(facts.detectors.len(), 17);
    }

    #[test]
    fn the_order_of_the_files_never_changes_the_facts(
        texts in prop::collection::vec(structured(), NAMES.len()),
        order in Just((0..NAMES.len()).collect::<Vec<_>>()).prop_shuffle(),
    ) {
        let files: Vec<SourceFile> = NAMES
            .iter()
            .zip(texts)
            .map(|(name, text)| file(name, text))
            .collect();
        let tree: Vec<TreeEntry> = files
            .iter()
            .map(|f| TreeEntry { path: Arc::clone(&f.path), size: None })
            .collect();
        let shuffled: Vec<SourceFile> = order.iter().map(|i| files[*i].clone()).collect();
        let mut reversed_tree = tree.clone();
        reversed_tree.reverse();
        prop_assert_eq!(detect(&tree, &files), detect(&reversed_tree, &shuffled));
    }
}
