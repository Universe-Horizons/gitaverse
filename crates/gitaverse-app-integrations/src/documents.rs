//! Read-validate-mutate-write of a small JSON document with optimistic concurrency (port of
//! `integrations/internal/documents.ts`). The zod schema is a [`StoredDocument`]: serde for the
//! shape plus a `validate` step for the rules zod checked beyond it (rust-coding-standards.md
//! §13.5).

use gitaverse_kernel::{CallOptions, DetailValue, ErrorCode, Result};
use gitaverse_ports::DocumentStorePort;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::support::integration_error;

/// Optimistic-concurrency attempts before `Stale` is returned.
pub(crate) const MAX_WRITE_ATTEMPTS: u32 = 5;

/// Issues reported in a `ParseError` (TS keeps the first five zod issues).
const MAX_ISSUES: usize = 5;

/// A stored document type: its serde shape, its validation and its empty value.
pub(crate) trait StoredDocument: Serialize + DeserializeOwned {
    /// The value of a missing document.
    fn empty() -> Self;

    /// The rules beyond the serde shape (TS zod refinements); each problem as `path: message`.
    fn validate(&self) -> Vec<String> {
        Vec::new()
    }
}

/// A loaded document: its validated value and the version to write against.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Loaded<T> {
    pub(crate) value: T,
    pub(crate) version: Option<u64>,
}

fn invalid(name: &str, issues: Vec<String>) -> gitaverse_kernel::AppError {
    let list = issues
        .into_iter()
        .take(MAX_ISSUES)
        .map(DetailValue::Text)
        .collect();
    integration_error(
        ErrorCode::ParseError,
        "integration.documentInvalid",
        "The stored {name} data is invalid.",
    )
    .with_detail("name", name)
    .with_detail("issues", DetailValue::List(list))
}

/// Parses a stored value: the serde shape, then [`StoredDocument::validate`].
pub(crate) fn parse_document<T: StoredDocument>(name: &str, doc: &Value) -> Result<T> {
    let value: T =
        serde_json::from_value(doc.clone()).map_err(|e| invalid(name, vec![e.to_string()]))?;
    let issues = value.validate();
    if issues.is_empty() {
        Ok(value)
    } else {
        Err(invalid(name, issues))
    }
}

/// Reads `name`; a missing document is [`StoredDocument::empty`].
///
/// # Errors
///
/// `ParseError` for invalid data, and the store's errors.
pub(crate) async fn load_document<T: StoredDocument>(
    store: &dyn DocumentStorePort,
    name: &str,
    o: &CallOptions,
) -> Result<Loaded<T>> {
    match store.read(name, o).await? {
        None => Ok(Loaded {
            value: T::empty(),
            version: None,
        }),
        Some(stored) => Ok(Loaded {
            value: parse_document(name, &stored.doc)?,
            version: Some(stored.version),
        }),
    }
}

/// Applies `mutate` to the current document and writes it, retrying on `Stale` (another writer
/// won) with the fresh document. `mutate` returns the new document and a result, or an error
/// that aborts without writing.
///
/// # Errors
///
/// `mutate`'s error, `Stale` after [`MAX_WRITE_ATTEMPTS`] lost races, `ParseError` and the
/// store's errors.
pub(crate) async fn update_document<T: StoredDocument, R>(
    store: &dyn DocumentStorePort,
    name: &str,
    mut mutate: impl FnMut(T) -> Result<(T, R)>,
    o: &CallOptions,
) -> Result<R> {
    let mut attempt = 1;
    loop {
        let loaded = load_document::<T>(store, name, o).await?;
        let (next, result) = mutate(loaded.value)?;
        let doc = serde_json::to_value(&next).map_err(|e| {
            gitaverse_kernel::AppError::internal(format!("a {name} document is not JSON: {e}"))
        })?;
        match store.write(name, &doc, loaded.version, o).await {
            Ok(_) => return Ok(result),
            Err(e) if e.code() == ErrorCode::Stale && attempt < MAX_WRITE_ATTEMPTS => {
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
#[path = "documents_tests.rs"]
mod tests;
