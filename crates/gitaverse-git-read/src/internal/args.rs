//! Validation of port arguments that the command builder cannot check (keys, patterns). Port
//! of `read/internal/args.ts`.
//!
//! TypeScript's `validCount` and `validTime` have no counterpart: counts are `u32`/`u64` and
//! times `i64` in the Rust port types, so a negative, fractional or non-finite value cannot be
//! passed.

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};

/// The largest count git accepts for `--max-count`/`--skip` (git 2.53+ parses them as `int` and
/// rejects anything larger with "not an integer"; older git wrapped silently).
const MAX_GIT_COUNT: u32 = 2_147_483_647;

/// `n` as the argument of a git count option (`--max-count`, `--skip`), clamped to what every
/// supported git accepts. No repository has more than 2^31 - 1 commits, so the clamp never
/// changes a result.
pub fn git_count(n: u32) -> String {
    n.min(MAX_GIT_COUNT).to_string()
}

/// The first 200 characters of `s` (what an error message quotes of a rejected value).
fn quoted(s: &str) -> String {
    s.chars().take(200).collect()
}

/// True when `s` contains NUL or another ASCII control character (TAB included).
pub fn has_control_char(s: &str) -> bool {
    s.chars().any(|c| c < '\u{20}' || c == '\u{7f}')
}

/// `Err(InvalidArgument)` for a positional pattern that is empty, starts with `-` or contains
/// control characters.
///
/// # Errors
///
/// `InvalidArgument` (`error.readEngine.pattern`, params `kind` and `pattern`).
pub fn valid_pattern(kind: &str, p: &str) -> Result<()> {
    if p.is_empty() || p.starts_with('-') || has_control_char(p) {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "error.readEngine.pattern",
                "The {kind} \"{pattern}\" is not allowed.",
            )
            .with_param("kind", kind)
            .with_param("pattern", quoted(p)),
        ));
    }
    Ok(())
}

fn is_section(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn is_name(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// `Err(InvalidArgument)` unless `key` is `section[.subsection].name` as git accepts it: an
/// alphanumeric/`-` section, a subsection without control characters, a name starting with a
/// letter. Keys starting with `-` or containing control characters are always refused.
///
/// # Errors
///
/// `InvalidArgument` (`error.readEngine.configKey`, param `key`).
pub fn valid_config_key(key: &str) -> Result<()> {
    let bad = || {
        Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "error.readEngine.configKey",
                "The configuration key \"{key}\" is not valid.",
            )
            .with_param("key", quoted(key)),
        ))
    };
    if key.starts_with('-') || has_control_char(key) {
        return bad();
    }
    let (Some(first), Some(last)) = (key.find('.'), key.rfind('.')) else {
        return bad();
    };
    if first == 0 || last == key.len() - 1 {
        return bad();
    }
    let section = key.get(..first).unwrap_or_default();
    let name = key.get(last + 1..).unwrap_or_default();
    if !is_section(section) || !is_name(name) {
        return bad();
    }
    Ok(())
}

/// Escapes the metacharacters of a POSIX extended regular expression (for fixed-string search).
pub fn escape_ere(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(
            c,
            '\\' | '.' | '[' | ']' | '(' | ')' | '*' | '+' | '?' | '{' | '}' | '|' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
