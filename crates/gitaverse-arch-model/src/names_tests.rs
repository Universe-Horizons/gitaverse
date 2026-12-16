//! Unit tests of `names`: element ids in the values of the diff become names, and detectors
//! say in plain words what they looked for.

use super::*;

fn names() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = [
        ("ctr:a#api", "api"),
        ("ctr:a#api-admin", "admin console"),
        ("ctr:compose#db", "db"),
        ("ent:prisma#order", "Order"),
    ]
    .into_iter()
    .map(|(id, name)| (id.to_owned(), name.to_owned()))
    .collect();
    // `id_names` gives them longest first.
    out.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    out
}

#[test]
fn the_longest_id_wins() {
    assert_eq!(
        with_names("ctr:a#api-admin on Fly.io, ctr:a#api on Fly.io", &names()),
        "admin console on Fly.io, api on Fly.io"
    );
}

#[test]
fn an_id_is_read_at_the_start_and_after_a_separator() {
    assert_eq!(
        with_names(
            "ctr:compose#db,ctr:a#api;ctr:a#api (ctr:compose#db)",
            &names()
        ),
        "db,api;api (db)"
    );
    assert_eq!(
        with_names("id: pk; order: ent:prisma#order.id", &names()),
        "id: pk; order: Order.id"
    );
    // Inside a word it is not an id.
    assert_eq!(
        with_names("xctr:a#api and see:ctr:a#api", &names()),
        "xctr:a#api and see:ctr:a#api"
    );
}

#[test]
fn an_unknown_id_is_left_alone() {
    assert_eq!(
        with_names("ctr:zz#queue on Docker Compose, ctr:a#api", &names()),
        "ctr:zz#queue on Docker Compose, api"
    );
    assert_eq!(with_names("", &names()), "");
}

/// Every detector of the manifest and code crates, as `Coverage::detectors` lists them.
const DETECTORS: [&str; 27] = [
    "cargo",
    "npm",
    "dockerfile",
    "compose",
    "procfile",
    "hosting",
    "github-actions",
    "python",
    "go",
    "jvm",
    "dotnet",
    "kubernetes",
    "terraform",
    "helm",
    "pulumi",
    "cloudformation",
    "gitlab-ci",
    "entrypoints",
    "env",
    "externals",
    "prisma",
    "sql",
    "typeorm",
    "django",
    "sqlalchemy",
    "diesel",
    "sea-orm",
];

#[test]
fn every_detector_says_in_plain_words_what_it_looked_for() {
    for name in DETECTORS {
        let words = looked_for(name);
        assert_ne!(words, name, "{name} has no plain words");
        assert!(!words.is_empty(), "{name}");
    }
    assert_eq!(looked_for("sea-orm"), "SeaORM entities");
    assert_eq!(looked_for("gitlab-ci"), "a GitLab CI pipeline");
    assert_eq!(looked_for("kubernetes"), "Kubernetes manifests");
}

#[test]
fn an_unknown_detector_stays_as_it_is() {
    assert_eq!(looked_for("future-detector"), "future-detector");
}
