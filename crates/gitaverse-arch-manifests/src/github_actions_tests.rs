use super::*;

fn kind(script: &str) -> Option<(JobKind, String)> {
    run_kind(script)
}

#[test]
fn run_scripts_are_recognised_by_their_most_telling_command() {
    assert_eq!(
        kind("cargo fmt --check\ncargo clippy -- -D warnings"),
        Some((JobKind::Check, "cargo fmt".into()))
    );
    assert_eq!(
        kind("npm ci\nnpm run lint"),
        Some((JobKind::Check, "npm run lint".into()))
    );
    assert_eq!(
        kind("pnpm test"),
        Some((JobKind::Check, "pnpm test".into()))
    );
    assert_eq!(kind("pytest -q"), Some((JobKind::Check, "pytest".into())));
    assert_eq!(
        kind("go test ./..."),
        Some((JobKind::Check, "go test".into()))
    );
    assert_eq!(
        kind("mvn -B test"),
        Some((JobKind::Check, "mvn -B test".into()))
    );
    assert_eq!(
        kind("./gradlew test"),
        Some((JobKind::Check, "gradlew test".into()))
    );
    assert_eq!(
        kind("npm run build\nnpm test"),
        Some((JobKind::Build, "npm run build".into()))
    );
    assert_eq!(
        kind("docker build -t x .\ndocker push x"),
        Some((JobKind::Publish, "docker push".into()))
    );
    assert_eq!(
        kind("cargo publish"),
        Some((JobKind::Publish, "cargo publish".into()))
    );
    assert_eq!(
        kind("flyctl deploy --remote-only"),
        Some((JobKind::Deploy, "flyctl deploy".into()))
    );
    assert_eq!(
        kind("kubectl apply -f k8s/"),
        Some((JobKind::Deploy, "kubectl apply".into()))
    );
    assert_eq!(
        kind("helm upgrade --install app ./chart"),
        Some((JobKind::Deploy, "helm upgrade".into()))
    );
    assert_eq!(
        kind("terraform apply -auto-approve"),
        Some((JobKind::Deploy, "terraform apply".into()))
    );
    assert_eq!(
        kind("vercel --prod"),
        Some((JobKind::Deploy, "vercel --prod".into()))
    );
    assert_eq!(
        kind("gcloud run deploy api"),
        Some((JobKind::Deploy, "gcloud run deploy".into()))
    );
    assert_eq!(
        kind("aws cloudformation deploy --template x"),
        Some((JobKind::Deploy, "aws cloudformation deploy".into()))
    );
    assert_eq!(kind("# cargo test\necho hi"), None);
    assert_eq!(kind("echo deploying"), None);
}
