//! The persisted undo journal: one JSON object per line, schema version per line, numbered
//! migrations and the replay that turns lines into journal entries (port of
//! `commands/journal-schema.ts`).
//!
//! Schema 2 (current):
//! - `{ v, kind: 'header', repo, worktree }`: first line of every segment;
//! - `{ v, kind: 'entry', id, at, type, params, description, touches, snapshot,
//!   snapshotCommit?, result, after }`: a journaled command;
//! - `{ v, kind: 'undone', id, at }` and `{ v, kind: 'redone', id, at, after?, snapshot?,
//!   snapshotCommit? }`: undo/redo markers (a redo that re-executed records its new state).
//!
//! Schema 1 (written by the application-testing fixtures before this module existed) has no
//! `after` state; migrated entries get `after: null` and cannot be undone (no CAS data).

use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{ErrorCode, Result};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::internal::support::command_error;
use crate::types::{EntryStatus, JournalEntry, RecordedMessage, RecordedState};

/// The schema version this code writes (TS `journalSchemaVersion`, barrel name
/// `undoJournalSchemaVersion`).
pub const JOURNAL_SCHEMA_VERSION: u64 = 2;

/// One migration step: a line of schema `n` to a line of schema `n + 1` (pure, on raw JSON).
pub type JournalMigration = fn(Map<String, Value>) -> Map<String, Value>;

fn migrate_1_to_2(mut line: Map<String, Value>) -> Map<String, Value> {
    if line.get("kind").and_then(Value::as_str) == Some("entry") {
        line.insert("after".to_owned(), Value::Null);
    }
    line.insert("v".to_owned(), Value::from(2));
    line
}

/// The released migrations, by the version they upgrade from (TS `journalMigrations`). A
/// released step is never edited; a format change is a new step and a version bump.
pub const JOURNAL_MIGRATIONS: [(u64, JournalMigration); 1] = [(1, migrate_1_to_2)];

/// The migration from version `from`, if any.
pub fn journal_migration(from: u64) -> Option<JournalMigration> {
    JOURNAL_MIGRATIONS
        .iter()
        .find(|(v, _)| *v == from)
        .map(|(_, m)| *m)
}

/// A journaled command line.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryLine {
    /// The operation id (non-empty).
    pub id: String,
    /// Milliseconds since the epoch.
    pub at: u64,
    /// The command type (non-empty; TS `type`).
    pub entry_type: String,
    /// The validated parameters.
    pub params: Value,
    /// What the command did.
    pub description: RecordedMessage,
    /// Areas the command touched.
    pub touches: Vec<ChangeArea>,
    /// The snapshot id, `None` when none was taken.
    pub snapshot: Option<String>,
    /// The snapshot commit when the entry was written (a hint).
    pub snapshot_commit: Option<String>,
    /// The handler's result.
    pub result: Value,
    /// State after the command; `None` for migrated schema-1 entries.
    pub after: Option<RecordedState>,
}

/// One line of the current schema (TS `JournalLine`); `v` is always [`JOURNAL_SCHEMA_VERSION`].
#[derive(Debug, Clone, PartialEq)]
pub enum JournalLine {
    /// `header`.
    Header {
        /// The repository identity.
        repo: String,
        /// The worktree (path).
        worktree: String,
    },
    /// `entry`.
    Entry(Box<EntryLine>),
    /// `undone`.
    Undone {
        /// The entry id.
        id: String,
        /// When.
        at: u64,
    },
    /// `redone`.
    Redone {
        /// The entry id.
        id: String,
        /// When.
        at: u64,
        /// The new post-command state of a re-executed redo.
        after: Option<RecordedState>,
        /// The new snapshot of a re-executed redo.
        snapshot: Option<String>,
        /// Its commit.
        snapshot_commit: Option<String>,
    },
}

impl JournalLine {
    /// The `kind` string.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Header { .. } => "header",
            Self::Entry(_) => "entry",
            Self::Undone { .. } => "undone",
            Self::Redone { .. } => "redone",
        }
    }
}

// Serialisation in the TS key order (`v`, `kind`, then the fields as TS writes them).

#[derive(Serialize)]
struct HeaderOut<'a> {
    v: u64,
    kind: &'static str,
    repo: &'a str,
    worktree: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryOut<'a> {
    v: u64,
    kind: &'static str,
    id: &'a str,
    at: u64,
    #[serde(rename = "type")]
    entry_type: &'a str,
    params: &'a Value,
    description: &'a RecordedMessage,
    touches: &'a [ChangeArea],
    snapshot: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_commit: Option<&'a str>,
    // TS `JSON.stringify` drops an `undefined` result; `null` reads back the same.
    #[serde(skip_serializing_if = "Value::is_null")]
    result: &'a Value,
    after: Option<&'a RecordedState>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MarkerOut<'a> {
    v: u64,
    kind: &'static str,
    id: &'a str,
    at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<&'a RecordedState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_commit: Option<&'a str>,
}

impl Serialize for JournalLine {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let v = JOURNAL_SCHEMA_VERSION;
        match self {
            Self::Header { repo, worktree } => HeaderOut {
                v,
                kind: "header",
                repo,
                worktree,
            }
            .serialize(serializer),
            Self::Entry(e) => EntryOut {
                v,
                kind: "entry",
                id: &e.id,
                at: e.at,
                entry_type: &e.entry_type,
                params: &e.params,
                description: &e.description,
                touches: &e.touches,
                snapshot: e.snapshot.as_deref(),
                snapshot_commit: e.snapshot_commit.as_deref(),
                result: &e.result,
                after: e.after.as_ref(),
            }
            .serialize(serializer),
            Self::Undone { id, at } => MarkerOut {
                v,
                kind: "undone",
                id,
                at: *at,
                after: None,
                snapshot: None,
                snapshot_commit: None,
            }
            .serialize(serializer),
            Self::Redone {
                id,
                at,
                after,
                snapshot,
                snapshot_commit,
            } => MarkerOut {
                v,
                kind: "redone",
                id,
                at: *at,
                after: after.as_ref(),
                snapshot: snapshot.as_deref(),
                snapshot_commit: snapshot_commit.as_deref(),
            }
            .serialize(serializer),
        }
    }
}

// Deserialisation (zod `journalLineSchema`): structure through serde, the rest checked below.

#[derive(Deserialize)]
struct HeaderIn {
    repo: String,
    worktree: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntryIn {
    id: String,
    at: u64,
    #[serde(rename = "type")]
    entry_type: String,
    #[serde(default)]
    params: Value,
    description: RecordedMessage,
    touches: Vec<ChangeArea>,
    snapshot: Option<String>,
    #[serde(default)]
    snapshot_commit: Option<String>,
    #[serde(default)]
    result: Value,
    after: Option<RecordedState>,
}

#[derive(Deserialize)]
struct MarkerIn {
    id: String,
    at: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RedoneIn {
    id: String,
    at: u64,
    #[serde(default)]
    after: Option<RecordedState>,
    #[serde(default)]
    snapshot: Option<String>,
    #[serde(default)]
    snapshot_commit: Option<String>,
}

/// zod `message`: params are a record of strings and numbers.
fn valid_message(m: &RecordedMessage) -> bool {
    m.params
        .as_ref()
        .is_none_or(|p| p.values().all(|v| v.is_string() || v.is_number()))
}

/// Parses a migrated raw line into the current schema; `None` when it does not fit.
fn line_of(raw: Map<String, Value>) -> Option<JournalLine> {
    if raw.get("v").and_then(Value::as_u64) != Some(JOURNAL_SCHEMA_VERSION) {
        return None;
    }
    let kind = raw.get("kind").and_then(Value::as_str)?.to_owned();
    let has = |k: &str| raw.contains_key(k);
    let required_nullable = has("snapshot") && has("after");
    let value = Value::Object(raw);
    match kind.as_str() {
        "header" => {
            let h: HeaderIn = serde_json::from_value(value).ok()?;
            Some(JournalLine::Header {
                repo: h.repo,
                worktree: h.worktree,
            })
        }
        "entry" => {
            // `snapshot` and `after` are `.nullable()`, not `.optional()`: they must be present.
            if !required_nullable {
                return None;
            }
            let e: EntryIn = serde_json::from_value(value).ok()?;
            if e.id.is_empty() || e.entry_type.is_empty() || !valid_message(&e.description) {
                return None;
            }
            Some(JournalLine::Entry(Box::new(EntryLine {
                id: e.id,
                at: e.at,
                entry_type: e.entry_type,
                params: e.params,
                description: e.description,
                touches: e.touches,
                snapshot: e.snapshot,
                snapshot_commit: e.snapshot_commit,
                result: e.result,
                after: e.after,
            })))
        }
        "undone" => {
            let m: MarkerIn = serde_json::from_value(value).ok()?;
            Some(JournalLine::Undone { id: m.id, at: m.at })
        }
        "redone" => {
            let m: RedoneIn = serde_json::from_value(value).ok()?;
            Some(JournalLine::Redone {
                id: m.id,
                at: m.at,
                after: m.after,
                snapshot: m.snapshot,
                snapshot_commit: m.snapshot_commit,
            })
        }
        _ => None,
    }
}

/// Why a line was dropped by [`parse_journal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DropReason {
    /// Not JSON (a torn or corrupt line).
    Json,
    /// JSON that does not fit the schema.
    Schema,
}

/// A dropped line (1-based line number).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct DroppedLine {
    /// 1-based line number.
    pub line: usize,
    /// Why.
    pub reason: DropReason,
}

/// Parsed journal text.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedJournal {
    /// The valid lines, migrated to the current schema.
    pub lines: Vec<JournalLine>,
    /// The dropped lines.
    pub dropped: Vec<DroppedLine>,
    /// True when at least one line was migrated from an older schema.
    pub migrated: bool,
}

/// The integral value of a JSON number (`Number.isInteger`).
fn integer(v: &Value) -> Option<i128> {
    if let Some(n) = v.as_i64() {
        return Some(i128::from(n));
    }
    if let Some(n) = v.as_u64() {
        return Some(i128::from(n));
    }
    let f = v.as_f64()?;
    #[allow(
        clippy::cast_possible_truncation,
        reason = "an integral f64 within the i128 range converts exactly enough for a version"
    )]
    (f.is_finite() && f.fract() == 0.0 && f.abs() < 1e30).then_some(f as i128)
}

/// Parses and migrates journal lines. A torn last line (crash during append) and lines that
/// are not valid (corruption) are dropped and reported.
///
/// # Errors
///
/// `ParseError` (`commands.journal.newerVersion`, `details.version`) for a line from a newer
/// schema, so this version never rewrites or appends to a journal it cannot read.
pub fn parse_journal<S: AsRef<str>>(lines: &[S]) -> Result<ParsedJournal> {
    let mut out = Vec::new();
    let mut dropped = Vec::new();
    let mut migrated = false;
    for (i, text) in lines.iter().enumerate() {
        let text = text.as_ref();
        if text.trim().is_empty() {
            continue;
        }
        let line = i + 1;
        let Ok(json) = serde_json::from_str::<Value>(text) else {
            dropped.push(DroppedLine {
                line,
                reason: DropReason::Json,
            });
            continue;
        };
        let Value::Object(mut raw) = json else {
            dropped.push(DroppedLine {
                line,
                reason: DropReason::Schema,
            });
            continue;
        };
        let Some(mut v) = raw.get("v").and_then(integer) else {
            dropped.push(DroppedLine {
                line,
                reason: DropReason::Schema,
            });
            continue;
        };
        if v > i128::from(JOURNAL_SCHEMA_VERSION) {
            return Err(command_error(
                ErrorCode::ParseError,
                "commands.journal.newerVersion",
                "The undo journal was written by a newer version of the application.",
            )
            .with_detail("version", i64::try_from(v).unwrap_or(i64::MAX)));
        }
        while v < i128::from(JOURNAL_SCHEMA_VERSION) {
            let Some(step) = u64::try_from(v).ok().and_then(journal_migration) else {
                break;
            };
            raw = step(raw);
            migrated = true;
            v += 1;
        }
        match line_of(raw) {
            Some(l) => out.push(l),
            None => dropped.push(DroppedLine {
                line,
                reason: DropReason::Schema,
            }),
        }
    }
    Ok(ParsedJournal {
        lines: out,
        dropped,
        migrated,
    })
}

/// The header of a replayed journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalHeader {
    /// The repository identity.
    pub repo: String,
    /// The worktree.
    pub worktree: String,
}

/// Header and entries (oldest first, with their undo status) of a journal.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayedJournal {
    /// The first header.
    pub header: Option<JournalHeader>,
    /// The entries.
    pub entries: Vec<JournalEntry>,
}

/// Replays lines into entries. Undo is a stack: `undone` marks the newest `done` entry,
/// `redone` the oldest `undone` one, and a new entry discards every `undone` entry (the redo
/// branch). Markers that do not fit (unknown id, wrong order) are ignored.
pub fn replay_journal(lines: &[JournalLine]) -> ReplayedJournal {
    let mut header: Option<JournalHeader> = None;
    let mut list: Vec<JournalEntry> = Vec::new();
    for line in lines {
        match line {
            JournalLine::Header { repo, worktree } => {
                if header.is_none() {
                    header = Some(JournalHeader {
                        repo: repo.clone(),
                        worktree: worktree.clone(),
                    });
                }
            }
            JournalLine::Entry(e) => {
                list.retain(|x| x.status == EntryStatus::Done);
                list.push(JournalEntry {
                    id: e.id.clone(),
                    at: e.at,
                    entry_type: e.entry_type.clone(),
                    params: e.params.clone(),
                    description: e.description.clone(),
                    touches: e.touches.clone(),
                    snapshot: e.snapshot.clone(),
                    snapshot_commit: e.snapshot_commit.clone(),
                    result: e.result.clone(),
                    after: e.after.clone(),
                    status: EntryStatus::Done,
                });
            }
            JournalLine::Undone { id, .. } => {
                if let Some(top) = list
                    .iter_mut()
                    .rev()
                    .find(|x| x.status == EntryStatus::Done)
                    && top.id == *id
                {
                    top.status = EntryStatus::Undone;
                }
            }
            JournalLine::Redone {
                id,
                after,
                snapshot,
                snapshot_commit,
                ..
            } => {
                let Some(next) = list.iter_mut().find(|x| x.status == EntryStatus::Undone) else {
                    continue;
                };
                if next.id != *id {
                    continue;
                }
                next.status = EntryStatus::Done;
                if let Some(after) = after {
                    next.after = Some(after.clone());
                }
                if let Some(s) = snapshot {
                    next.snapshot = Some(s.clone());
                }
                if let Some(c) = snapshot_commit {
                    next.snapshot_commit = Some(c.clone());
                }
            }
        }
    }
    ReplayedJournal {
        header,
        entries: list,
    }
}

#[cfg(test)]
#[path = "journal_schema_tests.rs"]
mod tests;
