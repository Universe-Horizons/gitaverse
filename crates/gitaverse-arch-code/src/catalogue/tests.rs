use std::collections::{BTreeMap, BTreeSet};

use super::*;

fn file() -> CatalogueFile {
    serde_json::from_str(CATALOGUE_JSON).expect("catalogue.json parses")
}

/// A matcher in the form its lookup compares.
fn normalised(kind: &str, value: &str) -> String {
    match kind {
        "cargo" => cargo_key(value),
        "pip" => pip_key(value),
        "env" | "commands" => value.to_owned(),
        _ => value.to_ascii_lowercase(),
    }
}

#[test]
fn the_catalogue_parses_and_its_ids_are_unique_kebab_case() {
    let f = file();
    assert!(f.products.len() >= 60, "{} products", f.products.len());
    let mut seen = BTreeSet::new();
    for p in &f.products {
        assert!(seen.insert(p.id.clone()), "{} twice", p.id);
        assert!(
            !p.id.is_empty()
                && p.id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !p.id.starts_with('-')
                && !p.id.ends_with('-'),
            "{} is not kebab case",
            p.id
        );
        assert!(!p.name.is_empty() && !p.label.is_empty(), "{}", p.id);
    }
}

#[test]
fn every_product_has_a_valid_relation_and_at_least_one_matcher() {
    for p in &file().products {
        assert!(
            matches!(
                p.relation,
                RelationKind::Calls
                    | RelationKind::ReadsWrites
                    | RelationKind::Publishes
                    | RelationKind::Sends
                    | RelationKind::Authenticates
            ),
            "{}: {:?}",
            p.id,
            p.relation
        );
        assert!(
            p.matchers.lists().iter().any(|(_, l)| !l.is_empty()),
            "{} has no matcher",
            p.id
        );
    }
}

#[test]
fn no_matcher_belongs_to_two_products() {
    let mut owner: BTreeMap<(String, String), Arc<str>> = BTreeMap::new();
    for p in &file().products {
        for (kind, list) in p.matchers.lists() {
            for value in list {
                assert!(
                    !value.trim().is_empty(),
                    "{}: an empty {kind} matcher",
                    p.id
                );
                let k = (kind.to_owned(), normalised(kind, value));
                if let Some(other) = owner.insert(k.clone(), p.id.clone()) {
                    assert_eq!(
                        other, p.id,
                        "{kind} {value} is claimed by {other} and {}",
                        p.id
                    );
                    panic!("{kind} {value} is listed twice by {}", p.id);
                }
            }
        }
    }
}

#[test]
fn matchers_have_the_documented_shapes() {
    for p in &file().products {
        for h in &p.matchers.hosts {
            assert_eq!(h, &h.to_ascii_lowercase(), "{}", p.id);
            assert!(!h.contains(['/', ':', '*']), "{}: host {h}", p.id);
        }
        for e in &p.matchers.env {
            assert!(
                e.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'),
                "{}: env {e}",
                p.id
            );
        }
        for s in &p.matchers.schemes {
            assert!(!s.contains(':'), "{}: scheme {s}", p.id);
        }
        for i in &p.matchers.images {
            assert!(!i.contains(':') && !i.contains('.'), "{}: image {i}", p.id);
        }
    }
}

#[test]
fn the_catalogue_holds_every_product_the_plan_names() {
    let c = catalogue();
    for id in [
        "postgresql",
        "mysql",
        "mariadb",
        "sqlite",
        "mongodb",
        "redis",
        "memcached",
        "elasticsearch",
        "opensearch",
        "rabbitmq",
        "kafka",
        "nats",
        "aws-sqs",
        "aws-sns",
        "aws-s3",
        "google-cloud-storage",
        "azure-blob-storage",
        "minio",
        "cloudflare-r2",
        "stripe",
        "paypal",
        "adyen",
        "braintree",
        "sendgrid",
        "mailgun",
        "postmark",
        "aws-ses",
        "resend",
        "smtp",
        "twilio",
        "vonage",
        "auth0",
        "clerk",
        "okta",
        "aws-cognito",
        "firebase",
        "supabase",
        "sentry",
        "datadog",
        "new-relic",
        "opentelemetry-collector",
        "segment",
        "mixpanel",
        "posthog",
        "google-analytics",
        "algolia",
        "openai-api",
        "anthropic-api",
        "github-api",
        "gitlab-api",
        "bitbucket-api",
        "azure-devops",
        "slack-api",
        "discord-api",
        "cloudflare-api",
        "vercel-api",
        "docker-hub",
        "github-container-registry",
        "os-keychain",
    ] {
        assert!(c.by_id(id).is_some(), "{id} is missing");
    }
    for scheme in [
        "postgres",
        "postgresql",
        "mysql",
        "mongodb",
        "redis",
        "rediss",
        "amqp",
        "amqps",
        "kafka",
        "nats",
    ] {
        assert!(c.scheme(scheme).is_some(), "scheme {scheme}");
    }
    for program in [
        "git",
        "docker",
        "kubectl",
        "terraform",
        "ffmpeg",
        "gpg",
        "ssh",
        "psql",
        "claude",
    ] {
        assert!(
            c.command(program)
                .is_some_and(|p| p.category == ExternalCategory::LocalProgram),
            "program {program}"
        );
    }
    assert_eq!(
        c.dependency(Ecosystem::Cargo, "keyring")
            .map(|p| p.id.as_ref()),
        Some("os-keychain")
    );
    assert_eq!(c.npm("keytar").map(|p| p.id.as_ref()), Some("os-keychain"));
}

#[test]
fn lookups_take_the_longest_matcher_and_normalise_names() {
    let c = catalogue();
    let id = |p: Option<&Record>| p.map(|p| p.id.to_string());
    assert_eq!(id(c.npm("@sentry/node")), Some("sentry".to_owned()));
    assert_eq!(id(c.npm("@SendGrid/Mail")), Some("sendgrid".to_owned()));
    assert_eq!(id(c.npm("@sentryx/node")), None);
    assert_eq!(
        id(c.dependency(Ecosystem::Cargo, "tokio_postgres")),
        Some("postgresql".to_owned())
    );
    assert_eq!(
        id(c.dependency(Ecosystem::Python, "Psycopg2_Binary")),
        Some("postgresql".to_owned())
    );
    assert_eq!(id(c.dependency(Ecosystem::Other, "pg")), None);
    assert_eq!(
        id(c.rust_path("tokio_postgres")),
        Some("postgresql".to_owned())
    );
    assert_eq!(id(c.env("STRIPE_SECRET_KEY")), Some("stripe".to_owned()));
    assert_eq!(id(c.env("STRIPE_")), None, "a prefix alone is no name");
    assert_eq!(
        id(c.env("OTEL_EXPORTER_OTLP_ENDPOINT")),
        Some("opentelemetry-collector".to_owned())
    );
    assert_eq!(id(c.env("DATABASE_URL")), None);
    assert_eq!(id(c.host("api.stripe.com")), Some("stripe".to_owned()));
    assert_eq!(id(c.host("stripe.com")), Some("stripe".to_owned()));
    assert_eq!(id(c.host("notstripe.com")), None);
    assert_eq!(
        id(c.host("bucket.s3.amazonaws.com")),
        Some("aws-s3".to_owned())
    );
    assert_eq!(id(c.host("gitlab.com")), Some("gitlab-api".to_owned()));
    assert_eq!(id(c.host("docs.gitlab.com")), None);
    assert_eq!(id(c.scheme("POSTGRES")), Some("postgresql".to_owned()));
    assert_eq!(id(c.image("bitnami/redis")), Some("redis".to_owned()));
    assert_eq!(id(c.image("acme/redis")), Some("redis".to_owned()));
    assert_eq!(id(c.image("acme/redis-exporter")), None);
}

#[test]
fn an_unreadable_catalogue_gives_empty_lookups() {
    let c = Catalogue::default();
    assert!(c.npm("stripe").is_none());
    assert!(c.host("api.stripe.com").is_none());
    assert!(serde_json::from_str::<CatalogueFile>("{\"products\": [{\"id\": \"x\"}]}").is_err());
}
