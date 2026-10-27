//! JSONL undo-journal fixtures, one list of lines per scenario (port of `journal-fixtures.ts`).
//!
//! The authoritative journal schema belongs to the command pipeline (`UndoJournal` of
//! `gitaverse-app-commands`). This module keeps the persisted shape the fixtures follow
//! ([`JOURNAL_SCHEMA_VERSION`]) and a strict line parser, so tests can check that every fixture
//! parses.
//!
//! Line format: one JSON object per line. The first line is a header
//! `{ "v": 1, "kind": "header", "repo": <identity>, "worktree": <name> }`; later lines are
//! entries `{ "v": 1, "kind": "entry", "id", "at", "type", "params", "description", "touches",
//! "snapshot", "result" }` or markers `{ "v": 1, "kind": "undone" | "redone", "id", "at" }`.

use std::collections::BTreeMap;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The journal schema version the fixtures and [`parse_journal_lines`] implement.
pub const JOURNAL_SCHEMA_VERSION: u32 = 1;

/// The description of a journal entry (a message key and its English fallback).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalDescription {
    /// The message key.
    pub key: String,
    /// The English text.
    pub fallback: String,
}

/// A parsed journal line (TS `JournalLine`). Serialises to the JSON line it was parsed from
/// (key order aside).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[expect(
    clippy::large_enum_variant,
    reason = "a test fixture mirroring the TS line union; its `serde_json` maps are IndexMaps since `preserve_order` (wave 6)"
)]
pub enum JournalLine {
    /// The first line.
    Header {
        /// The schema version.
        v: u32,
        /// The repository identity.
        repo: String,
        /// The worktree name.
        worktree: String,
    },
    /// A journaled command.
    Entry {
        /// The schema version.
        v: u32,
        /// The operation id.
        id: String,
        /// When it ran (milliseconds since the epoch).
        at: f64,
        /// The command type.
        #[serde(rename = "type")]
        command_type: String,
        /// The parameters (absent stays absent).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        params: Option<Value>,
        /// What the command did.
        description: JournalDescription,
        /// The areas it touched.
        touches: Vec<String>,
        /// The snapshot id.
        snapshot: String,
        /// The result (absent stays absent).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
    },
    /// An undo of an entry (`undone`).
    Undone {
        /// The schema version.
        v: u32,
        /// The entry's id.
        id: String,
        /// When (milliseconds since the epoch).
        at: f64,
    },
    /// A redo of an entry (`redone`).
    Redone {
        /// The schema version.
        v: u32,
        /// The entry's id.
        id: String,
        /// When (milliseconds since the epoch).
        at: f64,
    },
}

impl JournalLine {
    /// The line's `kind` (`header`, `entry`, `undone`, `redone`).
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Header { .. } => "header",
            Self::Entry { .. } => "entry",
            Self::Undone { .. } => "undone",
            Self::Redone { .. } => "redone",
        }
    }

    /// The line's schema version.
    pub const fn v(&self) -> u32 {
        match self {
            Self::Header { v, .. }
            | Self::Entry { v, .. }
            | Self::Undone { v, .. }
            | Self::Redone { v, .. } => *v,
        }
    }

    /// The line as one line of JSON (TS `JSON.stringify(line)`).
    pub fn to_json_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

fn bad(line: usize, why: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "testing.journal.invalidLine",
            format!("Journal line {line} is invalid: {why}"),
        )
        .with_param("line", line),
    )
}

fn string(raw: &Map<String, Value>, key: &str) -> Option<String> {
    raw.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn shown(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn parse_line(raw: &Value, n: usize) -> Result<JournalLine> {
    let Value::Object(raw) = raw else {
        return Err(bad(n, "not an object"));
    };
    if raw.get("v").and_then(Value::as_f64) != Some(f64::from(JOURNAL_SCHEMA_VERSION)) {
        return Err(bad(
            n,
            &format!("unsupported version {}", shown(raw.get("v"))),
        ));
    }
    let v = JOURNAL_SCHEMA_VERSION;
    let at = raw.get("at").and_then(Value::as_f64);
    match raw.get("kind").and_then(Value::as_str) {
        Some("header") => {
            let (Some(repo), Some(worktree)) = (string(raw, "repo"), string(raw, "worktree"))
            else {
                return Err(bad(n, "header needs repo and worktree"));
            };
            Ok(JournalLine::Header { v, repo, worktree })
        }
        Some("entry") => {
            let (Some(id), Some(at), Some(command_type), Some(snapshot)) = (
                string(raw, "id"),
                at,
                string(raw, "type"),
                string(raw, "snapshot"),
            ) else {
                return Err(bad(n, "entry needs id, at, type and snapshot"));
            };
            let description = raw.get("description").and_then(Value::as_object);
            let (Some(key), Some(fallback)) = (
                description.and_then(|d| string(d, "key")),
                description.and_then(|d| string(d, "fallback")),
            ) else {
                return Err(bad(n, "entry needs a description"));
            };
            let touches: Option<Vec<String>> = raw
                .get("touches")
                .and_then(Value::as_array)
                .and_then(|t| t.iter().map(|x| x.as_str().map(str::to_owned)).collect());
            let Some(touches) = touches else {
                return Err(bad(n, "entry needs touches"));
            };
            Ok(JournalLine::Entry {
                v,
                id,
                at,
                command_type,
                params: raw.get("params").cloned(),
                description: JournalDescription { key, fallback },
                touches,
                snapshot,
                result: raw.get("result").cloned(),
            })
        }
        Some(kind @ ("undone" | "redone")) => {
            let (Some(id), Some(at)) = (string(raw, "id"), at) else {
                return Err(bad(n, "marker needs id and at"));
            };
            Ok(if kind == "undone" {
                JournalLine::Undone { v, id, at }
            } else {
                JournalLine::Redone { v, id, at }
            })
        }
        _ => Err(bad(n, "unknown kind")),
    }
}

/// JavaScript's `String.prototype.trim` set: Unicode white space and the byte order mark.
fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
}

/// Parses journal lines (TS `parseJournalLines`). The first line must be a header. A torn final
/// line (a crash mid-append: not JSON) is dropped, as `DocumentStorePort::read_lines` does,
/// whatever blank lines follow it; a bad earlier line is an `Err(ParseError)` naming its
/// 1-based line number (message parameter `line`).
///
/// # Errors
///
/// `ParseError` for a line that is not JSON (except a torn last line), not an object, of
/// another schema version, of an unknown kind or missing fields, an entry before the header,
/// or a second header.
pub fn parse_journal_lines<S: AsRef<str>>(lines: &[S]) -> Result<Vec<JournalLine>> {
    let mut out: Vec<JournalLine> = Vec::new();
    let last_text = lines.iter().rposition(|l| !is_blank(l.as_ref()));
    for (i, text) in lines.iter().enumerate() {
        let text = text.as_ref();
        let n = i + 1;
        if is_blank(text) {
            continue;
        }
        let Ok(json) = serde_json::from_str::<Value>(text) else {
            if Some(i) == last_text {
                break;
            }
            return Err(bad(n, "not JSON"));
        };
        let parsed = parse_line(&json, n)?;
        let is_header = matches!(parsed, JournalLine::Header { .. });
        if out.is_empty() && !is_header {
            return Err(bad(n, "missing header"));
        }
        if !out.is_empty() && is_header {
            return Err(bad(n, "second header"));
        }
        out.push(parsed);
    }
    Ok(out)
}

fn header(worktree: &str) -> String {
    json!({ "v": 1, "kind": "header", "repo": "fixture-repo", "worktree": worktree }).to_string()
}

fn entry(id: &str, at: u64, command_type: &str, params: &Value, touches: &[&str]) -> String {
    let last = id.chars().last().map(String::from).unwrap_or_default();
    json!({
        "v": 1,
        "kind": "entry",
        "id": id,
        "at": at,
        "type": command_type,
        "params": params,
        "description": { "key": format!("command.{command_type}"), "fallback": format!("Run {command_type}") },
        "touches": touches,
        "snapshot": format!("{}{last}", "0".repeat(39)),
        "result": { "ok": true },
    })
    .to_string()
}

fn marker(kind: &str, id: &str, at: u64) -> String {
    json!({ "v": 1, "kind": kind, "id": id, "at": at }).to_string()
}

/// Journals by scenario (TS `journalFixtures`); every list is a valid JSONL document (one
/// string per line): `empty`, `single`, `undo-redo`, `unicode-and-spaces`, `torn-last-line`.
pub fn journal_fixtures() -> BTreeMap<&'static str, Vec<String>> {
    let first = json!({ "message": "first" });
    let mut m = BTreeMap::new();
    m.insert("empty", vec![header("main")]);
    m.insert(
        "single",
        vec![
            header("main"),
            entry(
                "op-1",
                1_700_000_000_000,
                "commit",
                &first,
                &["head", "refs", "index"],
            ),
        ],
    );
    m.insert(
        "undo-redo",
        vec![
            header("main"),
            entry(
                "op-1",
                1_700_000_000_000,
                "commit",
                &first,
                &["head", "refs", "index"],
            ),
            entry(
                "op-2",
                1_700_000_001_000,
                "branch.create",
                &json!({ "name": "feature" }),
                &["refs"],
            ),
            marker("undone", "op-2", 1_700_000_002_000),
            marker("redone", "op-2", 1_700_000_003_000),
        ],
    );
    m.insert(
        "unicode-and-spaces",
        vec![
            header("wt with space"),
            entry(
                "op-1",
                1_700_000_000_000,
                "commit",
                &json!({ "message": "Änderung \u{1F600} \"quoted\"\nsecond line" }),
                &["head"],
            ),
        ],
    );
    m.insert(
        "torn-last-line",
        vec![
            header("main"),
            entry("op-1", 1_700_000_000_000, "commit", &first, &["head"]),
            r#"{"v":1,"kind":"entry","id":"op-2","at":17000"#.to_owned(),
        ],
    );
    m
}
