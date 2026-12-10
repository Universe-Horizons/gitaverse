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

#[test]
fn a_job_name_reads_each_expression_as_per_its_context_path() {
    assert_eq!(
        readable_name("Linux install (${{ matrix.image }})"),
        "Linux install (per matrix.image)"
    );
    assert_eq!(
        readable_name("Tests on git ${{ matrix.git }}"),
        "Tests on git per matrix.git"
    );
    assert_eq!(
        readable_name("Build ${{matrix.os}} ${{ matrix.target.triple }}"),
        "Build per matrix.os per matrix.target.triple"
    );
    assert_eq!(
        readable_name("Deploy (${{ inputs.environment || 'staging' }})"),
        "Deploy (per inputs.environment)"
    );
    assert_eq!(
        readable_name("${{ format('{0} on {1}', matrix.rust, matrix.os) }}"),
        "per matrix.rust"
    );
    assert_eq!(
        readable_name("Release ${{ needs.plan.outputs.tag }}"),
        "Release per needs.plan.outputs.tag"
    );
    assert_eq!(readable_name("Lint ${{ 'all' }}"), "Lint per expression");
}

#[test]
fn a_job_name_without_a_whole_expression_stays_as_written() {
    assert_eq!(readable_name("Release build"), "Release build");
    assert_eq!(readable_name("Costs $5 {{ not }}"), "Costs $5 {{ not }}");
    assert_eq!(readable_name("Open ${{ matrix.os"), "Open ${{ matrix.os");
    assert_eq!(readable_name("  Spaced   out  "), "Spaced out");
}
