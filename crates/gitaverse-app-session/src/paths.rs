//! Native path normalisation shared by the path classifier and the fingerprints (port of
//! `session/internal/paths.ts`).

/// A path with unified separators (`text`, case kept) and its comparison key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NormalPath {
    pub(crate) text: String,
    /// `text`, lower-cased for Windows paths (case-insensitive file systems).
    pub(crate) key: String,
}

/// Whether `path` is a Windows drive (`C:\`, `C:/`) or UNC (`\\server`) path:
/// `^(?:[A-Za-z]:[\\/]|\\\\)`.
pub(crate) fn is_windows_path(path: &str) -> bool {
    let b = path.as_bytes();
    let drive =
        matches!(b, [d, b':', s, ..] if d.is_ascii_alphabetic() && (*s == b'\\' || *s == b'/'));
    drive || path.starts_with("\\\\")
}

/// Unifies separators to `/` for Windows paths, collapses duplicate separators (keeping a UNC
/// prefix) and drops a trailing separator. POSIX backslashes are file name characters and kept.
pub(crate) fn normalise_path(path: &str) -> NormalPath {
    let windows = is_windows_path(path);
    let unified = if windows {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let unc = windows && unified.starts_with("//");
    let mut text = String::with_capacity(unified.len() + 1);
    if unc {
        text.push('/');
    }
    let mut previous_slash = false;
    for c in unified.chars() {
        if c == '/' {
            if previous_slash {
                continue;
            }
            previous_slash = true;
        } else {
            previous_slash = false;
        }
        text.push(c);
    }
    if text.len() > 1 {
        let trimmed = text.trim_end_matches('/').len();
        text.truncate(trimmed);
    }
    let key = if windows {
        text.to_lowercase()
    } else {
        text.clone()
    };
    NormalPath { text, key }
}

/// The comparison key of a native path (see [`normalise_path`]).
pub(crate) fn path_key(path: &str) -> String {
    normalise_path(path).key
}

/// `path` relative to the root key `root_key` (`""` for the root, case kept), else `None`.
pub(crate) fn relative_to(root_key: &str, path: &NormalPath) -> Option<String> {
    if path.key == root_key {
        return Some(String::new());
    }
    let prefix = if root_key.ends_with('/') {
        root_key.to_owned()
    } else {
        format!("{root_key}/")
    };
    if !path.key.starts_with(&prefix) {
        return None;
    }
    // Lower-casing keeps the length of the paths git and the watchers report; a name whose
    // lower case is longer is not in a git dir we classify.
    path.text.get(prefix.len()..).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    //! Port of the `paths` half of `session/internal/fingerprint.test.ts`.

    use super::*;

    fn np(text: &str, key: &str) -> NormalPath {
        NormalPath {
            text: text.to_owned(),
            key: key.to_owned(),
        }
    }

    #[test]
    fn normalises_posix_and_windows_paths() {
        assert_eq!(normalise_path("/a//b/"), np("/a/b", "/a/b"));
        assert_eq!(normalise_path("/"), np("/", "/"));
        assert_eq!(
            normalise_path("C:\\Repo\\X\\"),
            np("C:/Repo/X", "c:/repo/x")
        );
        assert_eq!(
            normalise_path("\\\\Srv\\Share\\r"),
            np("//Srv/Share/r", "//srv/share/r")
        );
        assert_eq!(path_key("/A/b"), "/A/b");
        assert!(is_windows_path("C:/x"));
        assert!(!is_windows_path("/x"));
    }

    #[test]
    fn relative_to_handles_a_root_ending_in_a_separator() {
        assert_eq!(
            relative_to("/", &normalise_path("/a/b")).as_deref(),
            Some("a/b")
        );
        assert_eq!(
            relative_to("/r", &normalise_path("/r")).as_deref(),
            Some("")
        );
        assert_eq!(relative_to("/r", &normalise_path("/rx")), None);
    }
}
