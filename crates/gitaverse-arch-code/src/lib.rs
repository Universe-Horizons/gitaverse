//! Gitaverse architecture detectors for source code.
//!
//! Finds what the code talks to and stores: the external systems it uses (manifest
//! dependencies, images, SDK imports, URL hosts, connection schemes and configuration names,
//! matched against a catalogue of known products), the names of configuration variables (never
//! their values), entry points and data schemas. Each detector returns facts with evidence
//! ([`gitaverse_arch_model::Facts`]). Source code is read in JavaScript, TypeScript, Rust,
//! Python, Go, Java, Kotlin and C#; schemas from Prisma, SQL migrations, `TypeORM`, Django,
//! `SQLAlchemy`, Diesel and `SeaORM`.
//!
//! A program of the catalogue is found where the code starts it by name (`Command::new("git")`),
//! and also where a string literal names its executable's file name (`git.exe` in any letter
//! case, after the last slash or backslash), because a program is often started through a path
//! resolved elsewhere; both are `Heuristic`. An HTTP route of a router mounted under one prefix
//! has the whole path, and its evidence says what its own line registers and where the prefix
//! comes from (`POST /stripe, mounted at /webhooks (src/server.ts:8)`).
//!
//! Test code is not architecture: it says what the tests talk to, not what the program does.
//! Whole test files never reach this crate (the pipeline leaves out what
//! `gitaverse_change_map::path_kind` calls a test); inside a Rust file, every item under
//! `#[cfg(test)]` is blanked before a detector reads the text, and the file of a module declared
//! that way (`#[cfg(test)] mod props;`) is not read.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

mod catalogue;
mod entrypoints;
mod env;
mod externals;
mod lex;
mod orm;
mod paths;
mod prisma;
mod source;
mod sql;
mod testcode;
mod text;

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_arch_model::{
    ExternalCategory, Facts, FileRole, ImageFact, PackageFact, ServiceFact, SourceFile, TreeEntry,
    Wanted,
};

use crate::catalogue::catalogue;
use crate::text::{extension, file_name};

/// What the code detectors read: the tree, the files' texts, and what the manifest detectors
/// already found (packages, compose services, Dockerfile images).
#[derive(Debug, Clone, Copy)]
pub struct CodeInput<'a> {
    /// Every file of the repository.
    pub tree: &'a [TreeEntry],
    /// The texts of the files [`wanted`] chose.
    pub files: &'a [SourceFile],
    /// The packages the manifest detectors found.
    pub packages: &'a [PackageFact],
    /// The services of deployment definitions.
    pub services: &'a [ServiceFact],
    /// The images of Dockerfiles.
    pub images: &'a [ImageFact],
}

/// A product of the catalogue of known external systems.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Product {
    /// The catalogue id (`stripe`, `postgresql`), the key of `ext:<id>`.
    pub id: Arc<str>,
    /// The product's name.
    pub name: Arc<str>,
    /// What it is.
    pub category: ExternalCategory,
}

/// The names of this crate's detectors, as [`Facts::detectors`] lists them.
const DETECTORS: [&str; 10] = [
    "entrypoints",
    "env",
    "externals",
    "prisma",
    "sql",
    orm::typeorm::DETECTOR,
    orm::django::DETECTOR,
    orm::sqlalchemy::DETECTOR,
    orm::diesel::DETECTOR,
    orm::seaorm::DETECTOR,
];

/// Whether a detector of this crate wants to read the file at `path` (repository-relative), of
/// `size` bytes when known, and why: `None` for a file none of them reads.
///
/// Schemas: `*.prisma`, `.sql` files under a directory named `migrations` or `migrate`, and
/// `schema.sql`. Env names: `.env` and `.env.*` (the application layer reduces them to names
/// with [`env_names_only`] before anything else reads them). Source: JavaScript, TypeScript,
/// Rust, Python (`.py`), Go, Java, Kotlin (`.kt`, `.kts`) and C# files up to 256 KiB (the ORM
/// schemas of code are read from them). Nothing under `node_modules`, `dist`, `build`, `out`,
/// `target`, `vendor`, `.next`, `coverage`, `__generated__`, `venv` or `.venv`, no C# file under
/// the .NET build folders `bin` and `obj` (Rust keeps real sources under `src/bin`), and no
/// minified bundle, type declaration or lock file.
pub fn wanted(path: &str, size: Option<u64>) -> Option<Wanted> {
    paths::wanted(path, size)
}

/// Runs every detector of this crate over `input`: external systems (programs among them, run by
/// name or named by their executable's file name), configuration names, entry points (a mounted
/// route cites its own line and the mount), Prisma schemas, SQL migrations, and the ORM schemas
/// of `TypeORM`, Django, `SQLAlchemy`, Diesel and `SeaORM`. The same input in any order gives
/// the same facts.
///
/// An ORM entity is named by the table its source declares, else by its class, and its schema
/// root is the root of the package its file belongs to (the longest root among
/// `input.packages` that is the file's directory or an ancestor of it, `""` when none is). A
/// table with an ORM source and SQL migrations gives one fact from each.
///
/// Source files are those of role `Source`; compose files of role `Deployment` are read for
/// connection-string schemes; `EnvNames` files give names only (they are reduced again here);
/// `Schema` files give entities. Development and build dependencies are not uses: like test
/// code, they say what the tests and the build talk to.
pub fn detect(input: &CodeInput<'_>) -> Facts {
    let cat = catalogue();
    let mut facts = Facts::default();

    // Source text, without test code.
    let sources = source::prepare(input.files);
    let mounts = entrypoints::mounts(&sources);
    externals::dependencies(input.packages, cat, &mut facts.uses);
    for src in &sources {
        let imports = externals::imports(src);
        externals::import_uses(src, &imports, cat, &mut facts.uses);
        externals::string_uses(src, cat, &mut facts.uses);
        externals::commands(src, &imports, cat, &mut facts.uses);
        externals::aws_clients(src, &imports, cat, &mut facts.uses);
        env::code_facts(src, cat, &mut facts.env_names, &mut facts.uses);
        entrypoints::routes(src, &imports, cat, &mounts, &mut facts.entrypoints);
        entrypoints::queues(src, &imports, cat, &mut facts.entrypoints, &mut facts.uses);
    }

    // Connection strings in compose files.
    for f in input
        .files
        .iter()
        .filter(|f| f.role == FileRole::Deployment && is_compose(&f.path))
    {
        externals::text_schemes(&f.path, &f.text, cat, &mut facts.uses);
    }

    // Env files.
    for f in input.files.iter().filter(|f| f.role == FileRole::EnvNames) {
        env::file_facts(&f.path, &f.text, cat, &mut facts.env_names, &mut facts.uses);
    }

    // Schemas.
    let schemas: Vec<(&str, &str)> = input
        .files
        .iter()
        .filter(|f| f.role == FileRole::Schema)
        .map(|f| (f.path.as_ref(), f.text.as_ref()))
        .collect();
    let prisma_files: Vec<(&str, &str)> = schemas
        .iter()
        .copied()
        .filter(|(p, _)| extension(p) == Some("prisma"))
        .collect();
    let sql_files: Vec<(&str, &str)> = schemas
        .iter()
        .copied()
        .filter(|(p, _)| extension(p) == Some("sql"))
        .collect();
    let mut prisma_entities = Vec::new();
    prisma::detect(&prisma_files, &mut prisma_entities, &mut facts.env_names);
    let known: BTreeSet<&str> = input
        .tree
        .iter()
        .map(|t| t.path.as_ref())
        .chain(input.files.iter().map(|f| f.path.as_ref()))
        .collect();
    let mut sql_entities = Vec::new();
    sql::detect(&sql_files, &known, &mut sql_entities);

    let orm = orm::detect(&sources, input.packages);

    let found = [
        ("entrypoints", !facts.entrypoints.is_empty()),
        ("env", !facts.env_names.is_empty()),
        ("externals", !facts.uses.is_empty()),
        ("prisma", !prisma_entities.is_empty()),
        ("sql", !sql_entities.is_empty()),
        (orm::typeorm::DETECTOR, !orm.typeorm.is_empty()),
        (orm::django::DETECTOR, !orm.django.is_empty()),
        (orm::sqlalchemy::DETECTOR, !orm.sqlalchemy.is_empty()),
        (orm::diesel::DETECTOR, !orm.diesel.is_empty()),
        (orm::seaorm::DETECTOR, !orm.sea_orm.is_empty()),
    ];
    facts.entities.extend(prisma_entities);
    facts.entities.extend(sql_entities);
    facts.entities.extend(orm.typeorm);
    facts.entities.extend(orm.django);
    facts.entities.extend(orm.sqlalchemy);
    facts.entities.extend(orm.diesel);
    facts.entities.extend(orm.sea_orm);
    facts.detectors = DETECTORS.iter().map(|d| Arc::from(*d)).collect();
    facts.not_found = found
        .iter()
        .filter(|(_, any)| !any)
        .map(|(d, _)| Arc::from(*d))
        .collect();
    finish(&mut facts);
    facts
}

/// Whether `path` is a compose file (`docker-compose.yml`, `compose.prod.yaml`).
fn is_compose(path: &str) -> bool {
    let name = file_name(path);
    (name.starts_with("docker-compose") || name.starts_with("compose"))
        && matches!(extension(name), Some("yml" | "yaml"))
}

/// Sorts every list and drops exact duplicates, so the output does not depend on the order of
/// the input.
fn finish(facts: &mut Facts) {
    facts.uses.sort();
    facts.uses.dedup();
    facts.env_names.sort();
    facts.env_names.dedup();
    facts.entrypoints.sort();
    facts.entrypoints.dedup();
    facts.entities.sort();
    facts.entities.dedup();
}

/// The text of an env file with every value removed: only the names of its variables remain.
/// The application layer passes every `.env` file through it before anything else sees it.
///
/// The line count is kept: each `NAME=value` or `export NAME=value` line becomes `NAME=`, and
/// every other line (comments, blank lines, the continuation lines of a quoted value that spans
/// lines, anything that is not an assignment) becomes empty. Nothing after an `=` survives.
pub fn env_names_only(text: &str) -> String {
    env::env_names_only(text)
}

/// The catalogue's product that the image `image` (`postgres:16`, `bitnami/redis`,
/// `docker.io/library/rabbitmq:3-management`) runs, if any. The registry, the `library/`
/// namespace, the tag and the digest are ignored; the repository is matched whole, then by its
/// last segment.
pub fn product_of_image(image: &str) -> Option<Product> {
    let image = image.trim();
    let no_digest = image.split('@').next().unwrap_or(image);
    // The tag follows the last `:` after the last `/`.
    let (head, last) = no_digest.rsplit_once('/').unwrap_or(("", no_digest));
    let last = last.split(':').next().unwrap_or(last);
    let mut segments: Vec<&str> = head
        .split('/')
        .filter(|s| !s.is_empty())
        .chain(std::iter::once(last))
        .collect();
    // A registry: a first segment with a dot or a port, or `localhost`.
    if segments.len() > 1
        && segments
            .first()
            .is_some_and(|s| s.contains(['.', ':']) || *s == "localhost")
    {
        segments.remove(0);
    }
    if segments.len() > 1 && segments.first() == Some(&"library") {
        segments.remove(0);
    }
    let repository = segments.join("/");
    if repository.is_empty() {
        return None;
    }
    catalogue()
        .image(&repository)
        .map(catalogue::Record::product)
}

/// The catalogue's product with the id `id` (`postgresql`, `aws-dynamodb`), if any. The id is
/// compared as written.
pub fn product_by_id(id: &str) -> Option<Product> {
    catalogue().by_id(id).map(catalogue::Record::product)
}

/// The catalogue's product that the host `host` (`api.stripe.com`, `ghcr.io`) belongs to, if
/// any. Case, a port and a final dot are ignored.
pub fn product_of_host(host: &str) -> Option<Product> {
    let host = host.trim().to_ascii_lowercase();
    let host = host.split(':').next().unwrap_or("").trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    catalogue().host(host).map(catalogue::Record::product)
}

#[cfg(test)]
mod tests;
