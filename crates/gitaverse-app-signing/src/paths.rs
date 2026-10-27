//! Native path helpers on strings (port of `signing/paths.ts`). Configured paths
//! (`gpg.ssh.allowedSignersFile`) are strings in git's config and the target platform is the
//! `EnvPort`'s, not the host's, so these work on `str` with the platform's separator.

use gitaverse_ports::Platform;

/// Joins path segments with the platform separator, stripping trailing separators of `base`
/// (TS `joinNative`).
pub(crate) fn join_native(platform: Platform, base: &str, rest: &[&str]) -> String {
    let sep = if platform == Platform::Win32 {
        '\\'
    } else {
        '/'
    };
    let mut out = base.trim_end_matches(['\\', '/']).to_owned();
    for r in rest {
        out.push(sep);
        out.push_str(r);
    }
    if out.is_empty() { sep.to_string() } else { out }
}

fn is_drive_letter(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

/// True for `/x`, `C:\x`, `C:/x` and `\\server\share` (TS `isAbsoluteNative`).
pub(crate) fn is_absolute_native(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/')
        || p.starts_with("\\\\")
        || (b.len() >= 3 && is_drive_letter(b[0]) && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
}

/// The directory part of a native path (`/x` → `/`, `C:\x` → `C:\`, a bare name → `""`;
/// TS `parentDir`).
pub(crate) fn parent_dir(p: &str) -> &str {
    let Some(i) = p.rfind(['/', '\\']) else {
        return "";
    };
    let head = &p[..i];
    let hb = head.as_bytes();
    let root = i == 0 || (hb.len() == 2 && is_drive_letter(hb[0]) && hb[1] == b':');
    if root { &p[..=i] } else { head }
}

/// Resolves a configured path: `~/x` against `home`, a relative path against `base`
/// (TS `resolveConfigured`).
pub(crate) fn resolve_configured(platform: Platform, p: &str, home: &str, base: &str) -> String {
    if p == "~" {
        return home.to_owned();
    }
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        return join_native(platform, home, &[rest]);
    }
    if is_absolute_native(p) {
        p.to_owned()
    } else {
        join_native(platform, base, &[p])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // paths.test.ts: joinNative
    #[test]
    fn joins_with_the_platform_separator_and_strips_trailing_separators_of_the_base() {
        assert_eq!(
            join_native(Platform::Linux, "/home/x/", &[".ssh", "id.pub"]),
            "/home/x/.ssh/id.pub"
        );
        assert_eq!(
            join_native(Platform::Win32, "C:\\Users\\x\\", &[".ssh"]),
            "C:\\Users\\x\\.ssh"
        );
        assert_eq!(join_native(Platform::Darwin, "/", &["tmp"]), "/tmp");
        assert_eq!(join_native(Platform::Linux, "/", &[]), "/");
    }

    // paths.test.ts: isAbsoluteNative (it.each, 4 + 5 rows)
    #[test]
    fn is_absolute_native_accepts_and_rejects() {
        for p in ["/x", "C:\\x", "c:/x", "\\\\server\\share"] {
            assert!(is_absolute_native(p), "accepts {p}");
        }
        for p in ["x", "./x", "~/x", "C:x", ""] {
            assert!(!is_absolute_native(p), "rejects {p:?}");
        }
    }

    // paths.test.ts: resolveConfigured
    #[test]
    fn expands_tilde_against_home_keeps_absolute_paths_and_anchors_relative_ones_at_the_base() {
        let l = Platform::Linux;
        assert_eq!(resolve_configured(l, "~", "/home/u", "/repo"), "/home/u");
        assert_eq!(
            resolve_configured(l, "~/s", "/home/u", "/repo"),
            "/home/u/s"
        );
        assert_eq!(
            resolve_configured(Platform::Win32, "~\\s", "C:\\U", "C:\\r"),
            "C:\\U\\s"
        );
        assert_eq!(
            resolve_configured(l, "/etc/s", "/home/u", "/repo"),
            "/etc/s"
        );
        assert_eq!(
            resolve_configured(l, "rel/s", "/home/u", "/repo"),
            "/repo/rel/s"
        );
    }

    // paths.test.ts: parentDir (it.each, 6 rows)
    #[test]
    fn parent_dir_of_each_path() {
        for (p, dir) in [
            ("/a/b/c", "/a/b"),
            ("/x", "/"),
            ("C:\\Users\\x\\f", "C:\\Users\\x"),
            ("C:\\f", "C:\\"),
            ("C:/f", "C:/"),
            ("name", ""),
        ] {
            assert_eq!(parent_dir(p), dir, "{p}");
        }
    }
}
