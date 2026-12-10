//! Which files the detectors of this crate read, and why.

use std::sync::Arc;

use gitaverse_arch_model::{FileRole, Wanted};

use crate::sql::migrations_dir;
use crate::text::file_name;

/// The most bytes of a source file (larger files are not read).
pub(crate) const MAX_SOURCE_BYTES: u64 = 256 * 1024;
/// The most bytes of a schema file.
pub(crate) const MAX_SCHEMA_BYTES: u64 = 1024 * 1024;
/// The most bytes of an env file.
pub(crate) const MAX_ENV_BYTES: u64 = 64 * 1024;

/// Directories of generated, vendored or installed files.
const SKIPPED_SEGMENTS: [&str; 11] = [
    "node_modules",
    "dist",
    "build",
    "out",
    "target",
    "vendor",
    ".next",
    "coverage",
    "__generated__",
    "venv",
    ".venv",
];

/// The build folders of .NET, left out for C# files only (Rust keeps real sources under
/// `src/bin`).
const DOTNET_BUILD_SEGMENTS: [&str; 2] = ["bin", "obj"];

/// Source extensions.
const SOURCE_EXTENSIONS: [&str; 15] = [
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "rs", "py", "go", "java", "kt", "kts",
    "cs",
];

/// See [`crate::wanted`].
pub(crate) fn wanted(path: &str, size: Option<u64>) -> Option<Wanted> {
    let dir_segments = path.rsplit_once('/').map_or("", |(d, _)| d);
    if dir_segments
        .split('/')
        .any(|s| SKIPPED_SEGMENTS.contains(&s))
    {
        return None;
    }
    let name = file_name(path);
    let make = |role, max_bytes| {
        Some(Wanted {
            path: Arc::from(path),
            role,
            max_bytes,
        })
    };
    let ext = name.rsplit_once('.').map(|(_, e)| e);
    if ext == Some("cs")
        && dir_segments
            .split('/')
            .any(|s| DOTNET_BUILD_SEGMENTS.contains(&s))
    {
        return None;
    }
    if ext == Some("prisma")
        || name == "schema.sql"
        || (ext == Some("sql") && migrations_dir(path).is_some())
    {
        return make(FileRole::Schema, MAX_SCHEMA_BYTES);
    }
    if name == ".env" || name.starts_with(".env.") {
        return make(FileRole::EnvNames, MAX_ENV_BYTES);
    }
    let source = ext.is_some_and(|e| SOURCE_EXTENSIONS.contains(&e))
        && !name.ends_with(".min.js")
        && !name.ends_with(".d.ts")
        && !name.ends_with(".d.mts")
        && !name.ends_with(".d.cts")
        && !is_lock_file(name);
    if source && size.is_none_or(|s| s <= MAX_SOURCE_BYTES) {
        return make(FileRole::Source, MAX_SOURCE_BYTES);
    }
    None
}

/// Lock files that carry a source extension (`yarn.lock.js`, `package-lock.js`).
fn is_lock_file(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    stem.ends_with("-lock") || stem.ends_with("_lock") || name.contains(".lock.")
}

#[cfg(test)]
mod tests;
