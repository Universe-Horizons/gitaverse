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

#[test]
fn imports_match_their_longest_known_prefix() {
    let c = catalogue();
    let id = |p: Option<&Record>| p.map(|p| p.id.to_string());
    assert_eq!(
        id(c.python_module("stripe.checkout")),
        Some("stripe".to_owned())
    );
    assert_eq!(
        id(c.python_module("slack_sdk")),
        Some("slack-api".to_owned())
    );
    assert_eq!(id(c.python_module("MySQLdb")), Some("mysql".to_owned()));
    assert_eq!(
        id(c.python_module("google.cloud.storage.blob")),
        Some("google-cloud-storage".to_owned())
    );
    assert_eq!(id(c.python_module("google.cloud.pubsub")), None);
    assert_eq!(id(c.python_module("psycopg2_binary_x")), None);
    assert_eq!(
        id(c.go_import("github.com/jackc/pgx/v5/pgxpool")),
        Some("postgresql".to_owned())
    );
    assert_eq!(
        id(c.go_import("github.com/aws/aws-sdk-go-v2/service/s3/types")),
        Some("aws-s3".to_owned())
    );
    assert_eq!(id(c.go_import("github.com/aws/aws-sdk-go-v2/config")), None);
    assert_eq!(id(c.go_import("github.com/jackc/pgxx")), None);
    assert_eq!(
        id(c.java_import("software.amazon.awssdk.services.sesv2.SesV2Client")),
        Some("aws-ses".to_owned())
    );
    assert_eq!(
        id(c.java_import("software.amazon.awssdk.services.ses.SesClient")),
        Some("aws-ses".to_owned())
    );
    assert_eq!(
        id(c.java_import("software.amazon.awssdk.core.SdkBytes")),
        None
    );
    assert_eq!(id(c.java_import("com.stripex.Thing")), None);
    assert_eq!(
        id(c.dotnet_namespace("Stripe.Checkout")),
        Some("stripe".to_owned())
    );
    assert_eq!(
        id(c.dotnet_namespace("Amazon.S3.Model")),
        Some("aws-s3".to_owned())
    );
    assert_eq!(
        id(c.dotnet_namespace("Discord.WebSocket")),
        Some("discord-api".to_owned())
    );
    assert_eq!(id(c.dotnet_namespace("Amazon.Lambda")), None);
}

#[test]
fn go_keys_drop_a_major_version_suffix_only() {
    assert_eq!(
        go_key("github.com/Stripe/stripe-go/v76"),
        "github.com/stripe/stripe-go"
    );
    assert_eq!(go_key("github.com/jackc/pgx/v5"), "github.com/jackc/pgx");
    assert_eq!(go_key("github.com/lib/pq"), "github.com/lib/pq");
    assert_eq!(go_key("gopkg.in/gomail.v2"), "gopkg.in/gomail.v2");
    assert_eq!(go_key("example.com/x/v"), "example.com/x/v");
    assert_eq!(go_key("example.com/x/vx2"), "example.com/x/vx2");
    for g in file().products.iter().flat_map(|p| p.matchers.go.iter()) {
        assert_eq!(
            go_key(g),
            g.to_ascii_lowercase(),
            "go matcher {g} carries a version"
        );
    }
}

#[test]
fn the_products_and_images_other_crates_name_as_text_exist() {
    let c = catalogue();
    let dynamo = c.by_id("aws-dynamodb").expect("aws-dynamodb");
    assert_eq!(dynamo.name.as_ref(), "Amazon DynamoDB");
    assert_eq!(dynamo.category, ExternalCategory::Database);
    assert_eq!(dynamo.relation, RelationKind::ReadsWrites);
    assert_eq!(dynamo.label.as_ref(), "HTTPS/JSON");
    for (eco, name) in [
        (Ecosystem::Npm, "@aws-sdk/client-dynamodb"),
        (Ecosystem::Cargo, "aws-sdk-dynamodb"),
        (
            Ecosystem::Go,
            "github.com/aws/aws-sdk-go-v2/service/dynamodb",
        ),
        (Ecosystem::Maven, "software.amazon.awssdk:dynamodb"),
        (Ecosystem::DotNet, "AWSSDK.DynamoDBv2"),
    ] {
        assert_eq!(
            c.dependency(eco, name).map(|p| p.id.as_ref()),
            Some("aws-dynamodb"),
            "{name}"
        );
    }
    assert_eq!(
        c.image("bitnami/opensearch").map(|p| p.id.as_ref()),
        Some("opensearch")
    );
}

#[test]
fn import_matchers_have_the_documented_shapes() {
    for p in &file().products {
        for (kind, list) in [
            ("python", &p.matchers.python),
            ("java", &p.matchers.java),
            ("dotnet", &p.matchers.dotnet),
        ] {
            for m in list {
                assert!(
                    !m.is_empty()
                        && !m.starts_with('.')
                        && !m.ends_with('.')
                        && m.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_'),
                    "{}: {kind} {m}",
                    p.id
                );
            }
        }
        for m in &p.matchers.maven {
            assert_eq!(m.matches(':').count(), 1, "{}: maven {m}", p.id);
        }
    }
}
