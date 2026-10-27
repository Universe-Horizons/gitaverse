//! Parser of VS Code `.code-workspace` files (F-030): JSON with comments and trailing commas, a
//! `folders` array of `{ path, name? }` (relative to the file) or `{ uri, name? }` entries. Port
//! of `workspaces/code-workspace.ts`.

use std::collections::HashSet;

use gitaverse_kernel::{AppError, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::{fail, is_js_space, js_len, js_trim, ws_message};
use crate::paths::{base_name, is_absolute_path, parent_of, path_key_of, resolve_against};

/// Largest accepted file, in UTF-16 code units (TS `MAX_CODE_WORKSPACE_LENGTH`).
pub const MAX_CODE_WORKSPACE_LENGTH: usize = 1_048_576;
/// Most folders read from one file (TS `MAX_CODE_WORKSPACE_FOLDERS`).
pub const MAX_CODE_WORKSPACE_FOLDERS: usize = 5000;

/// A folder entry resolved to an absolute path (TS `CodeWorkspaceFolder`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeWorkspaceFolder {
    /// Absolute, normalised.
    pub path: String,
    /// The entry's `name` (shown instead of the folder name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Why an entry cannot be a local folder (TS `SkippedFolder['reason']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkippedFolderReason {
    /// A non-`file:` URI (`vscode-remote:`, `vscode-vfs:`).
    Remote,
    /// Empty, NUL, not a string, malformed.
    Invalid,
    /// Repeats an earlier folder.
    Duplicate,
}

/// An entry that cannot be a local folder (TS `SkippedFolder`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedFolder {
    /// The raw `path` or `uri` (`""` when the entry had neither as a string).
    pub entry: String,
    /// Why it was skipped.
    pub reason: SkippedFolderReason,
}

/// A parsed file (TS `ParsedCodeWorkspace`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedCodeWorkspace {
    /// The local folders, in file order.
    pub folders: Vec<CodeWorkspaceFolder>,
    /// The entries left out.
    pub skipped: Vec<SkippedFolder>,
}

fn parse_error(reason: &str) -> AppError {
    fail(
        ErrorCode::ParseError,
        ws_message!(
            "codeWorkspace.invalid",
            "The workspace file is not valid: {reason}"
        )
        .with_param("reason", reason),
    )
}

/// Removes comments and trailing commas (string contents are kept verbatim).
///
/// # Errors
///
/// `ParseError` for an unterminated string or block comment.
pub fn strip_json_comments(text: &str) -> Result<String> {
    // Every character the scanner looks for is ASCII, so byte indices always fall on character
    // boundaries where the text is cut.
    let bytes = text.as_bytes();
    let mut out: Vec<&str> = Vec::new();
    // Index in `out` of a comma not yet followed by a significant character.
    let mut pending_comma: Option<usize> = None;
    let mut i = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let n = bytes.len();
    while i < n {
        let ch = bytes[i];
        let next = bytes.get(i + 1).copied();
        if ch == b'"' {
            let mut j = i + 1;
            let mut closed = false;
            while j < n {
                match bytes[j] {
                    b'\\' => j += 2,
                    b'"' => {
                        closed = true;
                        break;
                    }
                    _ => j += 1,
                }
            }
            if !closed {
                return Err(parse_error("unterminated string"));
            }
            pending_comma = None;
            out.push(text.get(i..=j).unwrap_or_default());
            i = j + 1;
        } else if ch == b'/' && next == Some(b'/') {
            while i < n && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
        } else if ch == b'/' && next == Some(b'*') {
            let end = text
                .get(i + 2..)
                .and_then(|rest| rest.find("*/"))
                .ok_or_else(|| parse_error("unterminated comment"))?;
            i += 2 + end + 2;
        } else if ch == b',' {
            pending_comma = Some(out.len());
            out.push(",");
            i += 1;
        } else if ch == b']' || ch == b'}' {
            if let Some(p) = pending_comma.take()
                && let Some(slot) = out.get_mut(p)
            {
                *slot = "";
            }
            out.push(if ch == b']' { "]" } else { "}" });
            i += 1;
        } else {
            let c = text.get(i..).and_then(|s| s.chars().next()).unwrap_or(' ');
            if !is_js_space(c) {
                pending_comma = None;
            }
            out.push(text.get(i..i + c.len_utf8()).unwrap_or_default());
            i += c.len_utf8();
        }
    }
    Ok(out.concat())
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// JavaScript `decodeURIComponent`: `None` where it throws (`%` without two hex digits, bytes
/// that are not UTF-8).
fn decode_uri_component(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hi = hex(*b.get(i + 1)?)?;
            let lo = hex(*b.get(i + 2)?)?;
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `file:///home/me/x` / `file:///c%3A/Users/x` to a native path; `None` for other schemes
/// and malformed URIs.
pub fn file_uri_to_path(uri: &str) -> Option<String> {
    let scheme = uri.get(..7)?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let mut rest = uri.get(7..).unwrap_or_default();
    // `file://host/share` (UNC) keeps its host; `file:///path` has an empty host.
    let mut host = "";
    if !rest.starts_with('/') {
        if let Some(slash) = rest.find('/') {
            host = rest.get(..slash).unwrap_or_default();
            rest = rest.get(slash..).unwrap_or_default();
        } else {
            host = rest;
            rest = "";
        }
    }
    let decoded = decode_uri_component(rest)?;
    if decoded.contains('\0') {
        return None;
    }
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return Some(format!("\\\\{host}{}", decoded.replace('/', "\\")));
    }
    // `/C:` or `/C:/...`.
    let b = decoded.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        let tail = decoded.get(3..).unwrap_or_default();
        if tail.is_empty() {
            return Some(format!("{}:/", char::from(b[1])));
        }
        if tail.starts_with('/') {
            return Some(format!("{}:{tail}", char::from(b[1])));
        }
    }
    Some(decoded)
}

/// `^[a-z][a-z0-9+.-]*://` case-insensitively: a URI with a scheme.
fn has_scheme(entry: &str) -> bool {
    let Some(colon) = entry.find("://") else {
        return false;
    };
    let scheme = entry.get(..colon).unwrap_or_default().as_bytes();
    scheme.first().is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
}

/// A string field of a folder entry: absent is fine, any other non-string value fails the zod
/// object (`Err`).
fn string_field<'a>(
    entry: &'a serde_json::Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<&'a str>, ()> {
    match entry.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(()),
    }
}

/// Reads the folders of a `.code-workspace` file.
///
/// - Relative `path`s resolve against the file's directory; `uri` entries with `file:` are
///   local, other schemes (`vscode-remote:`, `vscode-vfs:`) are skipped as `remote`.
/// - Entries that are empty, contain NUL, are not objects of strings or repeat an earlier
///   folder are skipped.
///
/// `file_path` is the absolute path of the file (only its directory is used).
///
/// # Errors
///
/// `ParseError` for invalid JSON or a malformed `folders` value, `InvalidArgument` for a
/// relative `file_path`, an oversize input or too many folders.
pub fn parse_code_workspace(text: &str, file_path: &str) -> Result<ParsedCodeWorkspace> {
    if !is_absolute_path(file_path) {
        return Err(fail(
            ErrorCode::InvalidArgument,
            ws_message!("path.notAbsolute", "The path {path} is not absolute.")
                .with_param("path", file_path),
        ));
    }
    if js_len(text) > MAX_CODE_WORKSPACE_LENGTH {
        return Err(fail(
            ErrorCode::InvalidArgument,
            ws_message!("codeWorkspace.tooLarge", "The workspace file is too large."),
        ));
    }
    let stripped = strip_json_comments(text)?;
    let json: Value = serde_json::from_str(&stripped).map_err(|e| parse_error(&e.to_string()))?;
    let Value::Object(top) = json else {
        return Err(parse_error("the top level must be an object"));
    };
    let folders = match top.get("folders") {
        None => return Ok(ParsedCodeWorkspace::default()),
        Some(Value::Array(folders)) => folders,
        Some(_) => return Err(parse_error("\"folders\" must be an array")),
    };
    if folders.len() > MAX_CODE_WORKSPACE_FOLDERS {
        return Err(fail(
            ErrorCode::InvalidArgument,
            ws_message!(
                "codeWorkspace.tooManyFolders",
                "The workspace lists too many folders."
            ),
        ));
    }
    let dir = parent_of(file_path).unwrap_or_else(|| file_path.to_owned());
    let mut out = ParsedCodeWorkspace::default();
    let mut seen: HashSet<String> = HashSet::new();
    for raw in folders {
        let fields = match raw {
            Value::Object(o) => (|| {
                Ok::<_, ()>((
                    string_field(o, "path")?,
                    string_field(o, "uri")?,
                    string_field(o, "name")?,
                ))
            })()
            .ok(),
            _ => None,
        };
        let Some((path, uri, name)) = fields else {
            let entry = raw.as_str().unwrap_or_default().to_owned();
            out.skipped.push(SkippedFolder {
                entry,
                reason: SkippedFolderReason::Invalid,
            });
            continue;
        };
        let Some(entry) = path.or(uri) else {
            out.skipped.push(SkippedFolder {
                entry: String::new(),
                reason: SkippedFolderReason::Invalid,
            });
            continue;
        };
        if js_trim(entry).is_empty() || entry.contains('\0') {
            out.skipped.push(SkippedFolder {
                entry: String::new(),
                reason: SkippedFolderReason::Invalid,
            });
            continue;
        }
        let abs = if let Some(path) = path {
            resolve_against(&dir, js_trim(path))
        } else {
            let Some(local) = file_uri_to_path(entry) else {
                out.skipped.push(SkippedFolder {
                    entry: entry.to_owned(),
                    reason: if has_scheme(entry) {
                        SkippedFolderReason::Remote
                    } else {
                        SkippedFolderReason::Invalid
                    },
                });
                continue;
            };
            resolve_against(&dir, &local)
        };
        let Some(abs) = abs else {
            out.skipped.push(SkippedFolder {
                entry: entry.to_owned(),
                reason: SkippedFolderReason::Invalid,
            });
            continue;
        };
        if !seen.insert(path_key_of(&abs)) {
            out.skipped.push(SkippedFolder {
                entry: entry.to_owned(),
                reason: SkippedFolderReason::Duplicate,
            });
            continue;
        }
        let name = name
            .map(js_trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned);
        out.folders.push(CodeWorkspaceFolder { path: abs, name });
    }
    Ok(out)
}

/// The workspace name for a file: its base name without `.code-workspace` (any case).
pub fn code_workspace_name(file_path: &str) -> String {
    const SUFFIX: &str = ".code-workspace";
    let base = base_name(file_path);
    let cut = base.len().saturating_sub(SUFFIX.len());
    let name = match base.get(cut..) {
        Some(tail) if tail.eq_ignore_ascii_case(SUFFIX) => base.get(..cut).unwrap_or_default(),
        _ => base.as_str(),
    };
    if name.is_empty() {
        base.clone()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
#[path = "code_workspace_tests.rs"]
mod tests;
