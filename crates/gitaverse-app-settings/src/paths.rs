//! Minimal cross-platform path helpers over path text (the core has no `std::path` semantics
//! for another platform). Port of `settings/internal/paths.ts`.

use gitaverse_ports::{PathSeparator, Platform};

use crate::errors::js_trim;

/// The path separator of `platform`.
pub(crate) fn separator_of(platform: Platform) -> char {
    match platform {
        Platform::Win32 => '\\',
        Platform::Linux | Platform::Darwin => '/',
    }
}

/// Joins segments with the platform separator, avoiding doubled separators. Segments are not
/// normalised.
pub(crate) fn join_path(platform: Platform, segments: &[&str]) -> String {
    let sep = separator_of(platform);
    let mut out = String::new();
    for raw in segments {
        if raw.is_empty() {
            continue;
        }
        if out.is_empty() {
            out.push_str(raw);
            continue;
        }
        if out.ends_with(['/', '\\']) {
            out.pop();
        }
        out.push(sep);
        out.push_str(raw.trim_start_matches(['/', '\\']));
    }
    out
}

/// True for a path that is absolute on `platform` (POSIX root, drive letter or UNC).
pub(crate) fn is_absolute_path(platform: Platform, path: &str) -> bool {
    match platform {
        Platform::Win32 => {
            let b = path.as_bytes();
            let drive = matches!(b, [l, b':', b'\\' | b'/', ..] if l.is_ascii_alphabetic());
            let unc = matches!(b, [b'\\', b'\\', c, ..] if *c != b'\\');
            drive || unc
        }
        Platform::Linux | Platform::Darwin => path.starts_with('/'),
    }
}

/// Entries of a `PATH`-like list: empty entries are skipped and, on Windows (`;`), the entries
/// are trimmed and surrounding double quotes removed.
pub(crate) fn split_path_list(value: Option<&str>, separator: PathSeparator) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in value.split(separator.as_char()) {
        let entry = match separator {
            PathSeparator::Semicolon => {
                let t = js_trim(part);
                t.strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(t)
            }
            PathSeparator::Colon => part,
        };
        if !entry.is_empty() {
            out.push(entry.to_owned());
        }
    }
    out
}

/// True for a Windows batch file (`.cmd`, `.bat`, any case). Such files can only be started
/// through `cmd.exe`, whose argument parsing makes them unsafe for untrusted arguments, so
/// tools are never launched through them.
#[allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "the path is lower-cased first"
)]
pub(crate) fn is_batch_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".cmd") || lower.ends_with(".bat")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separator_of_() {
        assert_eq!(separator_of(Platform::Win32), '\\');
        assert_eq!(separator_of(Platform::Linux), '/');
        assert_eq!(separator_of(Platform::Darwin), '/');
    }

    #[test]
    fn join_path_avoids_doubled_separators() {
        assert_eq!(
            join_path(Platform::Linux, &["/usr/bin/", "code"]),
            "/usr/bin/code"
        );
        assert_eq!(
            join_path(Platform::Linux, &["/usr/bin", "/code"]),
            "/usr/bin/code"
        );
        assert_eq!(
            join_path(Platform::Win32, &["C:\\Tools\\", "code.cmd"]),
            "C:\\Tools\\code.cmd"
        );
        assert_eq!(
            join_path(Platform::Win32, &["C:\\Tools", "\\code.cmd"]),
            "C:\\Tools\\code.cmd"
        );
        assert_eq!(join_path(Platform::Linux, &["", "a", "", "b"]), "a/b");
        assert_eq!(join_path(Platform::Linux, &[]), "");
    }

    #[test]
    fn is_absolute_path_() {
        assert!(is_absolute_path(Platform::Linux, "/a"));
        assert!(!is_absolute_path(Platform::Linux, "a"));
        assert!(!is_absolute_path(Platform::Linux, "C:\\a"));
        assert!(is_absolute_path(Platform::Win32, "C:\\a"));
        assert!(is_absolute_path(Platform::Win32, "c:/a"));
        assert!(is_absolute_path(Platform::Win32, "\\\\srv\\share"));
        assert!(!is_absolute_path(Platform::Win32, "a\\b"));
        assert!(!is_absolute_path(Platform::Win32, "\\\\"));
    }

    #[test]
    fn split_path_list_skips_empty_entries_and_unquotes_on_windows() {
        assert_eq!(
            split_path_list(Some("/a::/b:"), PathSeparator::Colon),
            ["/a", "/b"]
        );
        assert_eq!(
            split_path_list(Some("C:\\a;\"C:\\b c\";;"), PathSeparator::Semicolon),
            ["C:\\a", "C:\\b c"]
        );
        assert!(split_path_list(None, PathSeparator::Colon).is_empty());
        assert!(split_path_list(Some(""), PathSeparator::Semicolon).is_empty());
    }

    #[test]
    fn batch_files_are_recognised_in_any_case() {
        assert!(is_batch_file("C:\\x\\a.CMD"));
        assert!(is_batch_file("run.bat"));
        assert!(!is_batch_file("code.exe"));
    }
}
