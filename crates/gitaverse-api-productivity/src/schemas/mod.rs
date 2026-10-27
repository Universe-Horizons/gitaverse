//! Wire schemas of the productivity method group (port of `schemas.ts`): the parameters of
//! every method (serde types plus [`Validate`]), the results and DTOs, and the payload of every
//! event.
//!
//! Two layers of validation, on purpose (like the other groups):
//! - these schemas check shapes, limits and cheap syntax (control characters, a leading `-`
//!   that a command line would take for an option, lengths), so a bad request fails at the
//!   boundary;
//! - the services re-validate semantics (settings values, paths, plans) and answer
//!   `InvalidArgument`.
//!
//! No defaults: the services apply them. Terminal output travels as bytes (`Vec<u8>`, the TS
//! `Uint8Array`): passed as it is in process, a `$bin` marker in the JSON codec.

mod dtos;
mod params;

pub use dtos::*;
pub use params::*;

use gitaverse_api::{IssueCode, Issues, check, js_len};
use serde::{Deserialize, Deserializer};

/// Default `maxLines` of `blame.file` (TS `defaultBlameLines`).
pub const DEFAULT_BLAME_LINES: u32 = 100_000;
/// Largest `maxLines` of `blame.file` (TS `maxBlameLines`).
pub const MAX_BLAME_LINES: u32 = 2_000_000;
/// Largest text of `files.write` in UTF-16 code units (TS `maxFileTextChars`; the service caps
/// the encoded bytes).
pub const MAX_FILE_TEXT_CHARS: usize = 16 * 1024 * 1024;
/// Most bytes (or UTF-16 code units of text) of one `terminal.write` (TS
/// `maxTerminalWriteBytes`).
pub const MAX_TERMINAL_WRITE_BYTES: usize = 1_048_576;

const MAX_KEYBINDING_ENTRIES: usize = 5000;
const MAX_JSONC_TEXT: usize = 1_000_000;
const MAX_IDS: usize = 10_000;
const MAX_PROFILE_INTEGRATIONS: usize = 50;

/// True when `s` contains a control character (C0, DEL): never valid in names or paths (TS
/// `hasControl`).
pub fn has_control(s: &str) -> bool {
    s.chars().any(|c| c < '\u{20}' || c == '\u{7f}')
}

/// `repoIdParam`: a repository id as issued by `repos.open` (1 to 4096 characters, a valid
/// `RepoId`).
pub fn repo_id_param(issues: &mut Issues, s: &str) {
    check::repo_id(issues, s);
}

/// `.min(min).max(max)` of a string plus `refine(!hasControl, message)`.
fn bounded_text(issues: &mut Issues, s: &str, min: usize, max: usize, control: &str) {
    check::len_between(issues, s, min, max);
    check::refine(issues, !has_control(s), control);
}

/// `revText`: bounded, no control characters, never an option.
fn rev_text(issues: &mut Issues, s: &str) {
    bounded_text(issues, s, 1, 1024, "control character in revision");
    check::refine(
        issues,
        !s.starts_with('-'),
        "a revision cannot start with a dash",
    );
}

/// `pathText`: a path inside the working tree (the service resolves and validates it).
fn path_text(issues: &mut Issues, s: &str) {
    bounded_text(issues, s, 1, 4096, "control character in path");
}

/// `fsPathText`: a path on the machine (checked by the service).
fn fs_path_text(issues: &mut Issues, s: &str) {
    bounded_text(issues, s, 1, 4096, "control character in path");
}

/// `idText`: an identifier minted by a service.
fn id_text(issues: &mut Issues, s: &str) {
    bounded_text(issues, s, 1, 256, "control character in id");
}

/// `nameText`: a name shown to the user.
fn name_text(issues: &mut Issues, s: &str) {
    bounded_text(issues, s, 1, 256, "control character in name");
}

/// `settingKeyText`: a dotted settings key.
fn setting_key_text(issues: &mut Issues, s: &str) {
    bounded_text(issues, s, 1, 100, "control character in key");
}

/// `idList`: at most 10 000 ids.
fn id_list(issues: &mut Issues, ids: &[String]) {
    check::max_items(issues, ids.len(), MAX_IDS);
    check::each(issues, ids, |i, id| id_text(i, id));
}

/// `hexColor`: `#rrggbb`.
fn hex_color(issues: &mut Issues, s: &str) {
    let b = s.as_bytes();
    let ok = b.len() == 7 && b[0] == b'#' && b[1..].iter().all(u8::is_ascii_hexdigit);
    issues.check(ok, IssueCode::InvalidString, "not a #rrggbb colour");
}

/// `.max(max)` of a zod string, counted in UTF-16 code units.
fn max_text(issues: &mut Issues, s: &str, max: usize) {
    check::max_len(issues, s, max);
}

/// `.int().min(min).max(max)` of an optional number field.
fn opt_between<T: PartialOrd + std::fmt::Display + Copy>(
    issues: &mut Issues,
    name: &str,
    n: Option<T>,
    min: T,
    max: T,
) {
    if let Some(n) = n {
        issues.field(name, |i| check::between(i, n, min, max));
    }
}

/// Every character of `s` is ASCII and satisfies `ok` (a regex character class).
fn all_ascii(s: &str, ok: impl Fn(u8) -> bool) -> bool {
    s.bytes().all(ok)
}

/// UTF-16 length of `s` (zod's string length).
fn utf16_len(s: &str) -> usize {
    js_len(s)
}

/// Deserialises a field that must be present but may be `null` (zod `.nullable()` without
/// `.optional()`): serde would otherwise read a missing `Option` field as `None`.
fn required_nullable<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

/// Deserialises a field that may be absent, `null` or a value (zod `.nullable().optional()`):
/// absent is `None` (with `#[serde(default)]`), `null` is `Some(None)`.
#[expect(
    clippy::option_option,
    reason = "zod `.nullable().optional()`: absent, null and a value differ"
)]
fn optional_nullable<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}
