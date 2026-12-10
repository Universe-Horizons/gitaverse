//! Gitaverse architecture detectors for source code.
//!
//! Finds what the code talks to and stores: the external systems it uses (manifest
//! dependencies, images, SDK imports, URL hosts, connection schemes and configuration names,
//! matched against a catalogue of known products), the names of configuration variables (never
//! their values), entry points and data schemas. Each detector returns facts with evidence
//! ([`gitaverse_arch_model::Facts`]).
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

use std::sync::Arc;

use gitaverse_arch_model::{
    ExternalCategory, Facts, ImageFact, PackageFact, ServiceFact, SourceFile, TreeEntry, Wanted,
};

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

/// Whether a detector of this crate wants to read the file at `path` (repository-relative), of
/// `size` bytes when known, and why: `None` for a file none of them reads.
pub fn wanted(path: &str, size: Option<u64>) -> Option<Wanted> {
    let _ = (path, size);
    None
}

/// Runs every detector of this crate over `input`.
pub fn detect(input: &CodeInput<'_>) -> Facts {
    let _ = input;
    Facts::default()
}

/// The text of an env file with every value removed: only the names of its variables remain.
/// The application layer passes every `.env` file through it before anything else sees it.
pub fn env_names_only(text: &str) -> String {
    let _ = text;
    String::new()
}

/// The catalogue's product that the image `image` (`postgres:16`, `redis`) runs, if any.
pub fn product_of_image(image: &str) -> Option<Product> {
    let _ = image;
    None
}

/// The catalogue's product that the host `host` (`api.stripe.com`, `ghcr.io`) belongs to, if
/// any.
pub fn product_of_host(host: &str) -> Option<Product> {
    let _ = host;
    None
}
