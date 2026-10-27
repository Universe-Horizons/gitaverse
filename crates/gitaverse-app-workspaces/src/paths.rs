//! Pure path helpers for native absolute paths of both flavours (POSIX and Windows drive/UNC),
//! independent of the platform the code runs on: workspaces store paths as the user typed them.
//! Port of `workspaces/internal/paths.ts`.

/// `C:\` or `C:/` at the start.
fn has_drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// True for `C:\...`, `C:/...` and `\\server\share` paths.
pub(crate) fn is_windows_path(path: &str) -> bool {
    has_drive(path) || path.starts_with("\\\\")
}

/// True for an absolute POSIX or Windows path.
pub(crate) fn is_absolute_path(path: &str) -> bool {
    path.starts_with('/') || is_windows_path(path)
}

/// Removes trailing `/` and `\` (TS `replace(/[\\/]+$/, '')`).
pub(crate) fn trim_separators(path: &str) -> &str {
    path.trim_end_matches(['\\', '/'])
}

struct Parsed {
    /// Empty (POSIX), `C:`, or `\\server\share` (no trailing separator).
    root: String,
    segments: Vec<String>,
    sep: char,
}

fn split_any(s: &str) -> Vec<String> {
    s.split(['\\', '/'])
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse(path: &str) -> Option<Parsed> {
    if let Some(rest) = path.strip_prefix("\\\\") {
        let parts = split_any(rest);
        let (server, share) = (parts.first()?, parts.get(1)?);
        return Some(Parsed {
            root: format!("\\\\{server}\\{share}"),
            segments: parts.get(2..).unwrap_or_default().to_vec(),
            sep: '\\',
        });
    }
    if has_drive(path) {
        return Some(Parsed {
            root: path.get(..2).unwrap_or_default().to_owned(),
            segments: split_any(path.get(3..).unwrap_or_default()),
            sep: if path.contains('\\') { '\\' } else { '/' },
        });
    }
    if path.starts_with('/') {
        return Some(Parsed {
            root: String::new(),
            segments: path
                .split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
            sep: '/',
        });
    }
    None
}

fn resolve_segments(segments: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::with_capacity(segments.len());
    for s in segments {
        match s.as_str() {
            "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn join(root: &str, sep: char, segs: &[&str]) -> String {
    if root.is_empty() {
        return format!("/{}", segs.join("/"));
    }
    if segs.is_empty() {
        return format!("{root}{sep}");
    }
    format!("{root}{sep}{}", segs.join(&sep.to_string()))
}

/// Collapses `.`, `..` and repeated separators and drops trailing separators; the separator
/// style of the input is kept. `..` never climbs above the root.
///
/// `None` for a relative path (callers decide how to report it).
pub(crate) fn normalize_absolute(path: &str) -> Option<String> {
    let p = parse(path)?;
    let segs = resolve_segments(&p.segments);
    if !p.root.is_empty() && segs.is_empty() {
        let sep = if p.sep == '\\' || p.root.starts_with("\\\\") {
            '\\'
        } else {
            '/'
        };
        return Some(format!("{}{sep}", p.root));
    }
    Some(join(&p.root, p.sep, &segs))
}

/// Joins `child` (relative, or absolute: then it wins) to the absolute `base` and normalises.
pub(crate) fn resolve_against(base: &str, child: &str) -> Option<String> {
    if is_absolute_path(child) {
        return normalize_absolute(child);
    }
    let b = parse(base)?;
    let joined = format!("{}{}{child}", trim_separators(base), b.sep);
    normalize_absolute(&joined)
}

/// Appends one child name to an absolute path (no normalisation of `name`).
pub(crate) fn join_name(base: &str, name: &str) -> String {
    let sep = if base.contains('\\') && !base.contains('/') {
        '\\'
    } else {
        '/'
    };
    if base.ends_with('/') || base.ends_with('\\') {
        format!("{base}{name}")
    } else {
        format!("{base}{sep}{name}")
    }
}

/// Parent directory of a normalised absolute path; `None` at the root.
pub(crate) fn parent_of(path: &str) -> Option<String> {
    let p = parse(path)?;
    let (_, parent) = p.segments.split_last()?;
    let segs: Vec<&str> = parent.iter().map(String::as_str).collect();
    Some(join(&p.root, p.sep, &segs))
}

/// Last segment of an absolute path (`""` for a root or a relative path).
pub(crate) fn base_name(path: &str) -> String {
    parse(path)
        .and_then(|p| p.segments.last().cloned())
        .unwrap_or_default()
}

/// Comparison key: normalised; Windows paths (drive or UNC) compare case-insensitively with `/`
/// for `\`. Relative or unparsable input is returned trimmed of trailing separators.
pub(crate) fn path_key_of(path: &str) -> String {
    let n = normalize_absolute(path).unwrap_or_else(|| trim_separators(path).to_owned());
    if is_windows_path(&n) {
        n.replace('\\', "/").to_lowercase()
    } else {
        n
    }
}

/// True when `inner` equals `outer` or lies below it (by [`path_key_of`]).
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "ported helper, used by tests only")
)]
pub(crate) fn is_within(outer: &str, inner: &str) -> bool {
    let o = path_key_of(outer);
    let i = path_key_of(inner);
    let (o, i) = (o.trim_end_matches('/'), i.trim_end_matches('/'));
    i == o || i.strip_prefix(o).is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    //! Port of `workspaces/paths.test.ts`.

    use proptest::prelude::*;

    use super::*;

    fn n(p: &str) -> Option<String> {
        normalize_absolute(p)
    }

    #[test]
    fn normalises_posix_paths() {
        assert_eq!(n("/a/b/../c/./d//").as_deref(), Some("/a/c/d"));
        assert_eq!(n("/..").as_deref(), Some("/"));
        assert_eq!(n("rel/x"), None);
    }

    #[test]
    fn normalises_windows_paths_keeping_the_separator_style() {
        assert_eq!(n("C:\\a\\..\\b\\").as_deref(), Some("C:\\b"));
        assert_eq!(n("C:/a/./b").as_deref(), Some("C:/a/b"));
        assert_eq!(n("C:\\").as_deref(), Some("C:\\"));
        assert_eq!(
            n("\\\\srv\\share\\x\\..\\y").as_deref(),
            Some("\\\\srv\\share\\y")
        );
        assert_eq!(n("\\\\srv"), None);
    }

    #[test]
    fn resolves_relative_against_a_base() {
        assert_eq!(
            resolve_against("/w/ws", "../repo").as_deref(),
            Some("/w/repo")
        );
        assert_eq!(
            resolve_against("C:\\w", "a\\b").as_deref(),
            Some("C:\\w\\a\\b")
        );
        assert_eq!(resolve_against("/w", "/abs").as_deref(), Some("/abs"));
        assert_eq!(resolve_against("rel", "x"), None);
    }

    #[test]
    fn parent_base_name_join() {
        assert_eq!(parent_of("/a/b").as_deref(), Some("/a"));
        assert_eq!(parent_of("/a").as_deref(), Some("/"));
        assert_eq!(parent_of("/"), None);
        assert_eq!(parent_of("C:\\a").as_deref(), Some("C:\\"));
        assert_eq!(base_name("/a/b.git"), "b.git");
        assert_eq!(base_name("/"), "");
        assert_eq!(join_name("/a", "b"), "/a/b");
        assert_eq!(join_name("/", "b"), "/b");
        assert_eq!(join_name("C:\\a", "b"), "C:\\a\\b");
    }

    #[test]
    fn path_keys_ignore_case_and_separators_on_windows_only() {
        assert_eq!(path_key_of("C:\\Users\\Me\\"), path_key_of("c:/users/me"));
        assert_ne!(path_key_of("/Users/Me"), path_key_of("/users/me"));
    }

    #[test]
    fn is_within_cases() {
        assert!(is_within("/a", "/a/b"));
        assert!(is_within("/a", "/a"));
        assert!(!is_within("/a", "/ab"));
        assert!(is_within("/", "/x"));
        assert!(is_absolute_path("D:\\x"));
        assert!(!is_absolute_path("x"));
    }

    fn seg() -> impl Strategy<Value = String> {
        "[a-zA-Z0-9._ -]{1,8}".prop_filter("not a dot segment", |s| s != "." && s != "..")
    }

    proptest! {
        #[test]
        fn normalisation_is_idempotent_and_never_leaves_dot_segments(
            segs in prop::collection::vec(
                prop_oneof![seg(), Just("..".to_owned()), Just(".".to_owned())],
                0..=8,
            )
        ) {
            let normal = n(&format!("/{}", segs.join("/")));
            prop_assert!(normal.is_some());
            let normal = normal.unwrap_or_default();
            prop_assert_eq!(n(&normal), Some(normal.clone()));
            prop_assert!(!normal.split('/').any(|s| s == ".."));
        }

        #[test]
        fn parent_of_join_p_name_is_p(segs in prop::collection::vec(seg(), 1..=5), name in seg()) {
            let p = format!("/{}", segs.join("/"));
            prop_assert_eq!(parent_of(&join_name(&p, &name)), Some(p.clone()));
            prop_assert_eq!(base_name(&join_name(&p, &name)), name);
        }
    }
}
