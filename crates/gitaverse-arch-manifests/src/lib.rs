//! Gitaverse architecture detectors for manifests, deployment files and CI workflows.
//!
//! Reads the structure and deployment of a repository from its files' texts: packages and
//! workspaces (Cargo, npm, pnpm), deployables, Dockerfiles, compose files, Procfiles, hosting
//! files and GitHub Actions workflows. Each detector returns facts with evidence
//! ([`gitaverse_arch_model::Facts`]); `gitaverse-arch-detect` assembles them into a model.
//!
//! A pure crate: no I/O, no clock, no environment (rust-coding-standards.md §3). A Rust
//! addition: it ports no TypeScript module.

use gitaverse_arch_model::{Facts, SourceFile, TreeEntry, Wanted};

/// Whether a detector of this crate wants to read the file at `path` (repository-relative), of
/// `size` bytes when known, and why: `None` for a file none of them reads.
pub fn wanted(path: &str, size: Option<u64>) -> Option<Wanted> {
    let _ = (path, size);
    None
}

/// Runs every detector of this crate over `files` (the texts of files [`wanted`] chose), with
/// `tree` (every file of the repository) for what a detector infers from paths alone.
pub fn detect(tree: &[TreeEntry], files: &[SourceFile]) -> Facts {
    let _ = (tree, files);
    Facts::default()
}
