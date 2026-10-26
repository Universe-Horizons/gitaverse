//! Windows long-path handling (port of `fs/long-path.ts`): Win32 APIs reject paths of
//! `MAX_PATH` (260) characters or more unless they carry the `\\?\` prefix (directories are
//! limited to 248 so that an 8.3 file name still fits). The prefix disables normalisation, so
//! the path is normalised first.
//!
//! The functions work on strings with Windows rules on every host, so the rules are tested on
//! Linux too.

use gitaverse_ports::Platform;

/// Length (in UTF-16 code units, as Node counted) from which the prefix is applied: the
/// directory limit, `MAX_PATH` minus 12.
pub const LONG_PATH_THRESHOLD: usize = 248;

const VERBATIM_PREFIX: &str = r"\\?\";
const DEVICE_PREFIX: &str = r"\\.\";
const UNC_VERBATIM_PREFIX: &str = r"\\?\UNC\";

fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

/// `path.win32.isAbsolute`: a drive with a separator, a UNC path, or a rooted path (`\x`).
pub(crate) fn win32_is_absolute(p: &str) -> bool {
    let mut chars = p.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(c), _, _) if is_sep(c) => true,
        (Some(d), Some(':'), Some(s)) => d.is_ascii_alphabetic() && is_sep(s),
        _ => false,
    }
}

/// `path.win32.normalize`: separators become `\`, `.` and `..` segments are resolved (never
/// above the root of an absolute path), repeated separators collapse, and a trailing separator
/// is kept.
pub(crate) fn win32_normalize(p: &str) -> String {
    if p.is_empty() {
        return ".".to_owned();
    }
    let chars: Vec<char> = p.chars().collect();
    let mut root = String::new();
    let mut absolute = false;
    let mut rest_start = 0;
    let first_two_seps = chars.len() >= 2 && chars.iter().take(2).all(|c| is_sep(*c));
    if first_two_seps {
        // UNC: `\\server\share\...`.
        let mut i = 2;
        let server_start = i;
        while chars.get(i).is_some_and(|c| !is_sep(*c)) {
            i += 1;
        }
        let server: String = chars
            .get(server_start..i)
            .unwrap_or_default()
            .iter()
            .collect();
        while chars.get(i).is_some_and(|c| is_sep(*c)) {
            i += 1;
        }
        let share_start = i;
        while chars.get(i).is_some_and(|c| !is_sep(*c)) {
            i += 1;
        }
        let share: String = chars
            .get(share_start..i)
            .unwrap_or_default()
            .iter()
            .collect();
        if server.is_empty() || share.is_empty() {
            // Not a full UNC root: treat as rooted.
            root.push('\\');
            absolute = true;
            rest_start = 1;
        } else {
            root = format!(r"\\{server}\{share}\");
            absolute = true;
            rest_start = i;
        }
    } else if chars.len() >= 2
        && chars.first().is_some_and(char::is_ascii_alphabetic)
        && chars.get(1) == Some(&':')
    {
        root.push(chars.first().copied().unwrap_or('C'));
        root.push(':');
        rest_start = 2;
        if chars.get(2).is_some_and(|c| is_sep(*c)) {
            root.push('\\');
            absolute = true;
            rest_start = 3;
        }
    } else if chars.first().is_some_and(|c| is_sep(*c)) {
        root.push('\\');
        absolute = true;
        rest_start = 1;
    }
    let rest: String = chars.get(rest_start..).unwrap_or_default().iter().collect();
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split(is_sep) {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.last().is_some_and(|s| *s != "..") {
                    segments.pop();
                } else if !absolute {
                    segments.push("..");
                }
            }
            other => segments.push(other),
        }
    }
    let mut tail = segments.join("\\");
    if tail.is_empty() && !absolute {
        tail.push('.');
    }
    if !tail.is_empty() && chars.last().is_some_and(|c| is_sep(*c)) {
        tail.push('\\');
    }
    root + &tail
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// The path to hand to the OS on `platform`: unchanged on POSIX and for short or relative
/// Windows paths; `\\?\C:\...` or `\\?\UNC\server\share\...` for long absolute ones.
pub fn to_native_path(path: &str, platform: Platform) -> String {
    if platform != Platform::Win32 {
        return path.to_owned();
    }
    if path.starts_with(VERBATIM_PREFIX) || path.starts_with(DEVICE_PREFIX) {
        return path.to_owned();
    }
    if utf16_len(path) < LONG_PATH_THRESHOLD || !win32_is_absolute(path) {
        return path.to_owned();
    }
    let normalised = win32_normalize(path);
    // A drive-relative path such as `\foo` has no drive letter and cannot take the prefix.
    if let Some(rest) = normalised.strip_prefix(r"\\") {
        return format!("{UNC_VERBATIM_PREFIX}{rest}");
    }
    let bytes = normalised.as_bytes();
    if bytes.len() >= 3
        && bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && bytes.get(2) == Some(&b'\\')
    {
        return format!("{VERBATIM_PREFIX}{normalised}");
    }
    path.to_owned()
}

/// Removes a `\\?\` prefix (as `realpath` returns it) on Windows.
pub fn from_native_path(path: &str, platform: Platform) -> String {
    if platform != Platform::Win32 {
        return path.to_owned();
    }
    if let Some(rest) = path.strip_prefix(UNC_VERBATIM_PREFIX) {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path.strip_prefix(VERBATIM_PREFIX) {
        return rest.to_owned();
    }
    path.to_owned()
}

/// Whether `path` already is a verbatim (`\\?\`) or device (`\\.\`) path.
pub(crate) fn is_verbatim(path: &str) -> bool {
    path.starts_with(VERBATIM_PREFIX) || path.starts_with(DEVICE_PREFIX)
}
