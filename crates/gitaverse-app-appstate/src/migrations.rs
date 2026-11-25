//! Numbered document migrations (Migration chain): each step upgrades one key's document by one
//! schema version. Documents without a `schemaVersion` are version 0 (the pre-release prototype
//! formats, which stored bare arrays and records). Port of `appstate/migrations.ts`.

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde_json::{Map, Value, json};

use crate::model::{
    AppStateKey, DEFAULT_GRAPH_COLUMNS, DEFAULT_INITIAL_COMMIT_LIMIT, GRAPH_COLUMN_IDS,
    MAX_INITIAL_COMMIT_LIMIT, MIN_INITIAL_COMMIT_LIMIT,
};

/// One upgrade step of one key's document from version `from` to `to` (`from + 1`), TS
/// `Migration`.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// The document kind it upgrades.
    pub key: AppStateKey,
    /// The version it reads.
    pub from: u64,
    /// The version it writes.
    pub to: u64,
    /// The pure upgrade. Returns `Err(ParseError)` when the document cannot be salvaged.
    pub migrate: fn(&Value) -> Result<Value>,
}

/// Result of [`migrate_document`] (TS `Migrated`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migrated {
    /// The upgraded document (the input when no step ran).
    pub doc: Value,
    /// The version the document had before migrating.
    pub from_version: u64,
    /// Whether any step ran.
    pub migrated: bool,
}

fn parse_error(key: AppStateKey, reason: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.appstate.migration",
            "The saved {key} cannot be upgraded: {reason}",
        )
        .with_param("key", key.as_str())
        .with_param("reason", reason),
    )
    .with_detail("key", key.as_str())
}

/// A non-empty string.
fn str_of(x: Option<&Value>) -> Option<&str> {
    x.and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// A non-negative integer (TS `Number.isInteger(x) && x >= 0`). JSON written by JavaScript
/// never spells an integer with a fraction, so only integer literals are accepted.
fn non_negative_int(x: Option<&Value>) -> Option<u64> {
    x.and_then(Value::as_u64)
}

/// A legacy commit limit, or the default when it is not an integer in the supported range.
fn commit_limit(x: Option<&Value>) -> u64 {
    let n = non_negative_int(x).unwrap_or(u64::from(DEFAULT_INITIAL_COMMIT_LIMIT));
    if (u64::from(MIN_INITIAL_COMMIT_LIMIT)..=u64::from(MAX_INITIAL_COMMIT_LIMIT)).contains(&n) {
        n
    } else {
        u64::from(DEFAULT_INITIAL_COMMIT_LIMIT)
    }
}

/// Path of a legacy entry: a bare string or an object with `path` / `repoPath`.
fn legacy_path(entry: &Value) -> Option<String> {
    match entry {
        Value::String(s) => (!s.is_empty()).then(|| s.clone()),
        Value::Object(o) => str_of(o.get("path"))
            .or_else(|| str_of(o.get("repoPath")))
            .map(str::to_owned),
        _ => None,
    }
}

fn v0_list(
    key: AppStateKey,
    doc: &Value,
    item: impl Fn(&Value, usize) -> Option<Map<String, Value>>,
) -> Result<Value> {
    let Value::Array(entries) = doc else {
        return Err(parse_error(key, "expected a list"));
    };
    let items: Vec<Value> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| item(entry, index).map(Value::Object))
        .collect();
    Ok(json!({ "schemaVersion": 1, "items": items }))
}

fn with_alias(entry: &Value, mut base: Map<String, Value>) -> Map<String, Value> {
    if let Value::Object(o) = entry
        && let Some(alias) = str_of(o.get("alias")).or_else(|| str_of(o.get("name")))
    {
        base.insert("alias".to_owned(), Value::from(alias));
    }
    base
}

fn v0_to_v1_recents(doc: &Value) -> Result<Value> {
    v0_list(AppStateKey::Recents, doc, |entry, _| {
        let path = legacy_path(entry)?;
        // TS `entry.lastOpened ?? entry.lastOpenedAt`: an absent or null `lastOpened` falls
        // back to `lastOpenedAt`.
        let when = entry.as_object().and_then(|o| {
            o.get("lastOpened")
                .filter(|v| !v.is_null())
                .or_else(|| o.get("lastOpenedAt"))
        });
        let mut base = Map::new();
        base.insert("path".to_owned(), Value::from(path));
        base.insert(
            "lastOpenedAt".to_owned(),
            Value::from(non_negative_int(when).unwrap_or(0)),
        );
        base.insert("missing".to_owned(), Value::Bool(false));
        Some(with_alias(entry, base))
    })
}

fn v0_to_v1_favourites(doc: &Value) -> Result<Value> {
    v0_list(AppStateKey::Favourites, doc, |entry, _| {
        let path = legacy_path(entry)?;
        let mut base = Map::new();
        base.insert("path".to_owned(), Value::from(path));
        base.insert("addedAt".to_owned(), Value::from(0));
        Some(base)
    })
}

fn v0_to_v1_tabs(doc: &Value) -> Result<Value> {
    v0_list(AppStateKey::Tabs, doc, |entry, index| {
        let repo_path = legacy_path(entry)?;
        let mut base = Map::new();
        base.insert("repoPath".to_owned(), Value::from(repo_path));
        base.insert("order".to_owned(), Value::from(index));
        let mut base = with_alias(entry, base);
        if let Some(group) = entry.as_object().and_then(|o| str_of(o.get("group"))) {
            base.insert("worktreeGroup".to_owned(), Value::from(group));
        }
        Some(base)
    })
}

/// `tabs` version 1 to 2 (Rust addition): every version 1 tab is a repository tab; no tab is
/// active. Items without a path (invalid in version 1) are dropped, and the others are put in
/// their `order`.
fn v1_to_v2_tabs(doc: &Value) -> Result<Value> {
    let expected = || parse_error(AppStateKey::Tabs, "expected a tabs document");
    let Value::Object(o) = doc else {
        return Err(expected());
    };
    let Some(Value::Array(items)) = o.get("items") else {
        return Err(expected());
    };
    let mut items: Vec<Value> = items
        .iter()
        .filter_map(|item| {
            let mut item = item.as_object()?.clone();
            str_of(item.get("repoPath"))?;
            item.insert("kind".to_owned(), Value::from("repo"));
            Some(Value::Object(item))
        })
        .collect();
    // Version 1 showed tabs by `order`; version 2 by their place in the list (stable: equal
    // orders keep their places, a tab without one goes last).
    items.sort_by_key(|item| {
        item.get("order")
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX)
    });
    let mut next = o.clone();
    next.insert("schemaVersion".to_owned(), Value::from(2));
    next.insert("items".to_owned(), Value::Array(items));
    next.remove("active");
    Ok(Value::Object(next))
}

fn non_empty_strings(x: Option<&Value>) -> Vec<Value> {
    x.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|s| s.as_str().is_some_and(|s| !s.is_empty()))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn v0_to_v1_repo_ui(doc: &Value) -> Result<Value> {
    let Value::Object(entries) = doc else {
        return Err(parse_error(AppStateKey::RepoUi, "expected a record"));
    };
    let mut repos = Vec::new();
    for (key, value) in entries {
        let Value::Object(value) = value else {
            continue;
        };
        if key.is_empty() {
            continue;
        }
        let graph_columns: Value = match value.get("columns") {
            Some(Value::Array(columns)) => GRAPH_COLUMN_IDS
                .iter()
                .map(|id| {
                    let visible = columns.iter().any(|c| c.as_str() == Some(id.as_str()));
                    json!({ "id": id.as_str(), "visible": visible })
                })
                .collect(),
            _ => serde_json::to_value(DEFAULT_GRAPH_COLUMNS).unwrap_or(Value::Null),
        };
        repos.push(json!({
            "key": key,
            "state": {
                "graphColumns": graph_columns,
                "hiddenRefs": non_empty_strings(value.get("hidden")),
                "soloedRefs": non_empty_strings(value.get("solo")),
                "filters": { "hidden": [], "soloed": [] },
                "initialCommitLimit": commit_limit(value.get("commitLimit")),
            },
        }));
    }
    Ok(json!({ "schemaVersion": 1, "repos": repos }))
}

/// Every migration, ordered by key then version (TS `migrations`).
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        key: AppStateKey::Recents,
        from: 0,
        to: 1,
        migrate: v0_to_v1_recents,
    },
    Migration {
        key: AppStateKey::Favourites,
        from: 0,
        to: 1,
        migrate: v0_to_v1_favourites,
    },
    Migration {
        key: AppStateKey::Tabs,
        from: 0,
        to: 1,
        migrate: v0_to_v1_tabs,
    },
    Migration {
        key: AppStateKey::Tabs,
        from: 1,
        to: 2,
        migrate: v1_to_v2_tabs,
    },
    Migration {
        key: AppStateKey::RepoUi,
        from: 0,
        to: 1,
        migrate: v0_to_v1_repo_ui,
    },
];

/// The `schemaVersion` of a stored document: 0 when it has none (or is not an object), `None`
/// when it is not a non-negative integer (TS `documentVersion`).
pub fn document_version(doc: &Value) -> Option<u64> {
    match doc {
        Value::Object(o) => match o.get("schemaVersion") {
            None => Some(0),
            Some(v) => v.as_u64(),
        },
        _ => Some(0),
    }
}

/// Upgrades `doc` of `key` to the key's own version ([`AppStateKey::schema_version`]) through
/// [`MIGRATIONS`] (TS `migrateDocument` with its default arguments).
///
/// # Errors
///
/// As [`migrate_document_with`].
pub fn migrate_document(key: AppStateKey, doc: Value) -> Result<Migrated> {
    migrate_document_with(key, doc, MIGRATIONS, key.schema_version())
}

/// Upgrades `doc` of `key` to `target` through `chain` (TS `migrateDocument`).
///
/// # Errors
///
/// `ParseError` (`error.appstate.migration`) when the version is malformed or a step is
/// missing or fails; `Unsupported` (`error.appstate.newer`) when the document is newer than
/// `target` (written by a newer build).
pub fn migrate_document_with(
    key: AppStateKey,
    doc: Value,
    chain: &[Migration],
    target: u64,
) -> Result<Migrated> {
    let Some(from_version) = document_version(&doc) else {
        return Err(parse_error(key, "invalid schemaVersion"));
    };
    if from_version > target {
        return Err(AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "error.appstate.newer",
                "The saved {key} was written by a newer version of the app.",
            )
            .with_param("key", key.as_str()),
        )
        .with_detail("key", key.as_str())
        .with_detail("schemaVersion", from_version));
    }
    let mut current = doc;
    for v in from_version..target {
        let Some(step) = chain.iter().find(|m| m.key == key && m.from == v) else {
            return Err(parse_error(key, &format!("no migration from version {v}")));
        };
        current = (step.migrate)(&current)?;
    }
    Ok(Migrated {
        doc: current,
        from_version,
        migrated: from_version < target,
    })
}
