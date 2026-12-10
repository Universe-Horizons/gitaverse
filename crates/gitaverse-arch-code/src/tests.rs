use super::*;

fn id(p: Option<Product>) -> Option<String> {
    p.map(|p| p.id.to_string())
}

#[test]
fn images_give_their_product() {
    for (image, product) in [
        ("postgres:16", Some("postgresql")),
        ("postgres", Some("postgresql")),
        ("bitnami/redis", Some("redis")),
        ("bitnami/redis:7.2", Some("redis")),
        ("docker.io/library/rabbitmq:3-management", Some("rabbitmq")),
        ("library/mongo", Some("mongo-is-mongodb")),
        ("ghcr.io/acme/postgres:15@sha256:0000", Some("postgresql")),
        ("localhost:5000/redis", Some("redis")),
        (
            "docker.elastic.co/elasticsearch/elasticsearch:8.13.0",
            Some("elasticsearch"),
        ),
        (
            "otel/opentelemetry-collector-contrib:0.98.0",
            Some("opentelemetry-collector"),
        ),
        ("node:20-alpine", None),
        ("acme/redis-exporter", None),
        ("", None),
    ] {
        let want = product.map(|p| {
            if p == "mongo-is-mongodb" {
                "mongodb"
            } else {
                p
            }
        });
        assert_eq!(id(product_of_image(image)).as_deref(), want, "{image}");
    }
}

#[test]
fn hosts_give_their_product() {
    assert_eq!(
        id(product_of_host("api.stripe.com")).as_deref(),
        Some("stripe")
    );
    assert_eq!(
        id(product_of_host("API.Stripe.com:443")).as_deref(),
        Some("stripe")
    );
    assert_eq!(
        id(product_of_host("ghcr.io")).as_deref(),
        Some("github-container-registry")
    );
    assert_eq!(
        id(product_of_host("registry-1.docker.io")).as_deref(),
        Some("docker-hub")
    );
    assert_eq!(
        id(product_of_host("docker.io")).as_deref(),
        Some("docker-hub")
    );
    assert_eq!(
        id(product_of_host("api.anthropic.com.")).as_deref(),
        Some("anthropic-api")
    );
    assert_eq!(id(product_of_host("example.com")), None);
    assert_eq!(id(product_of_host("")), None);
    let p = product_of_host("api.sendgrid.com").unwrap();
    assert_eq!(
        (p.name.as_ref(), p.category),
        ("SendGrid", ExternalCategory::Email)
    );
}

#[test]
fn detect_lists_its_detectors_and_what_it_did_not_find() {
    let facts = detect(&CodeInput {
        tree: &[],
        files: &[],
        packages: &[],
        services: &[],
        images: &[],
    });
    let names: Vec<&str> = facts.detectors.iter().map(AsRef::as_ref).collect();
    assert_eq!(names, DETECTORS);
    let missing: Vec<&str> = facts.not_found.iter().map(AsRef::as_ref).collect();
    assert_eq!(missing, DETECTORS);
}

#[test]
fn env_files_are_reduced_again_inside_detect() {
    let files = [SourceFile {
        path: Arc::from(".env"),
        role: FileRole::EnvNames,
        text: Arc::from("STRIPE_KEY=placeholder-value\n"),
    }];
    let facts = detect(&CodeInput {
        tree: &[],
        files: &files,
        packages: &[],
        services: &[],
        images: &[],
    });
    let json = serde_json::to_string(&facts).unwrap_or_default();
    assert!(!json.contains("placeholder-value"));
    assert_eq!(facts.env_names.len(), 1);
    assert_eq!(facts.uses.len(), 1);
}

#[test]
fn compose_files_are_recognised() {
    assert!(is_compose("docker-compose.yml"));
    assert!(is_compose("deploy/docker-compose.prod.yaml"));
    assert!(is_compose("compose.yml"));
    assert!(!is_compose("compose.json"));
    assert!(!is_compose("my-compose.yml"));
}
