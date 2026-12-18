//! The products an infrastructure definition declares (a database, a queue, a bucket), as uses
//! of the catalogue's products.
//!
//! The assembler keeps the name and category of the first use of a product it meets, so each
//! use carries the catalogue's own name, category, relation and label, copied from
//! `crates/gitaverse-arch-code/src/catalogue.json` (this crate may not depend on that one).

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, ExternalCategory, RelationKind, UseFact, UseVia};

use crate::common::evidence;

/// A product of the catalogue: its id, name, category, relation and label.
type Product = (
    &'static str,
    &'static str,
    ExternalCategory,
    RelationKind,
    &'static str,
);

/// The catalogue's products that infrastructure definitions declare.
const PRODUCTS: [Product; 11] = [
    (
        "postgresql",
        "PostgreSQL",
        ExternalCategory::Database,
        RelationKind::ReadsWrites,
        "SQL",
    ),
    (
        "mysql",
        "MySQL",
        ExternalCategory::Database,
        RelationKind::ReadsWrites,
        "SQL",
    ),
    (
        "mariadb",
        "MariaDB",
        ExternalCategory::Database,
        RelationKind::ReadsWrites,
        "SQL",
    ),
    (
        "redis",
        "Redis",
        ExternalCategory::Cache,
        RelationKind::ReadsWrites,
        "Redis protocol",
    ),
    (
        "memcached",
        "Memcached",
        ExternalCategory::Cache,
        RelationKind::ReadsWrites,
        "Memcached protocol",
    ),
    (
        "aws-sqs",
        "Amazon SQS",
        ExternalCategory::Queue,
        RelationKind::Publishes,
        "HTTPS/JSON",
    ),
    (
        "aws-sns",
        "Amazon SNS",
        ExternalCategory::Queue,
        RelationKind::Publishes,
        "HTTPS/JSON",
    ),
    (
        "aws-s3",
        "Amazon S3",
        ExternalCategory::ObjectStorage,
        RelationKind::ReadsWrites,
        "HTTPS",
    ),
    (
        "google-cloud-storage",
        "Google Cloud Storage",
        ExternalCategory::ObjectStorage,
        RelationKind::ReadsWrites,
        "HTTPS",
    ),
    (
        "azure-blob-storage",
        "Azure Blob Storage",
        ExternalCategory::ObjectStorage,
        RelationKind::ReadsWrites,
        "HTTPS",
    ),
    (
        "aws-dynamodb",
        "Amazon DynamoDB",
        ExternalCategory::Database,
        RelationKind::ReadsWrites,
        "HTTPS/JSON",
    ),
];

/// The product of a relational database engine as AWS and Google Cloud write it (`postgres`,
/// `aurora-postgresql`, `mysql`, `aurora-mysql`, `mariadb`; Cloud SQL's `POSTGRES_16`,
/// `MYSQL_8_0`): `None` for any other engine.
pub(crate) fn database_engine(engine: &str) -> Option<&'static str> {
    let engine = engine.trim().to_ascii_lowercase();
    match engine.as_str() {
        "postgres" | "postgresql" | "aurora-postgresql" => Some("postgresql"),
        "mysql" | "aurora" | "aurora-mysql" => Some("mysql"),
        "mariadb" => Some("mariadb"),
        _ if engine.starts_with("postgres_") => Some("postgresql"),
        _ if engine.starts_with("mysql_") => Some("mysql"),
        _ => None,
    }
}

/// The product of a cache engine (`redis`, `memcached`): `None` for any other.
pub(crate) fn cache_engine(engine: &str) -> Option<&'static str> {
    match engine.trim().to_ascii_lowercase().as_str() {
        "redis" => Some("redis"),
        "memcached" => Some("memcached"),
        _ => None,
    }
}

/// A use of the product `id` declared by infrastructure as code, at `lines` of `path`; `None`
/// for an id the table does not hold.
pub(crate) fn infrastructure_use(
    id: &str,
    path: &str,
    lines: (u32, u32),
    detector: &str,
    matched: &str,
) -> Option<UseFact> {
    let (id, name, category, relation, label) = PRODUCTS.iter().find(|p| p.0 == id)?;
    Some(UseFact {
        product: Some(Arc::from(*id)),
        host: None,
        name: Arc::from(*name),
        category: *category,
        via: UseVia::Infrastructure,
        relation: *relation,
        label: Arc::from(*label),
        evidence: evidence(path, lines, detector, matched, Confidence::Heuristic),
    })
}

#[cfg(test)]
#[path = "products_tests.rs"]
mod tests;
