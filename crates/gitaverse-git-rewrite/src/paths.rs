//! The two Node path functions the rewrite engine needs beyond git-write's
//! [`PathApi`](gitaverse_git_write::internal::PathApi): `dirname`, and the containment test
//! TypeScript writes with `relative` (`rel === '' || (!rel.startsWith('..') &&
//! !isAbsolute(rel))`).

use gitaverse_git_write::internal::PathApi;

fn is_sep(path: PathApi, c: char) -> bool {
    c == '/' || (path.sep() == '\\' && c == '\\')
}

/// Node's `dirname` of a normalised absolute path: everything before the last separator (the
/// root stays the root).
pub(crate) fn dirname(path: PathApi, native: &str) -> String {
    let normal = path.resolve_absolute(native);
    let Some(at) = normal.rfind(|c| is_sep(path, c)) else {
        return normal;
    };
    let head = normal.get(..at).unwrap_or_default();
    // The separator right after the root (`/x`, `C:\x`) is part of the root.
    if head.is_empty() || (head.len() == 2 && head.ends_with(':')) {
        normal.get(..=at).unwrap_or_default().to_owned()
    } else {
        head.to_owned()
    }
}

/// True when `candidate` is `root` or below it (component-wise; case-insensitive on Windows,
/// like Node's `win32.relative`).
pub(crate) fn is_inside(path: PathApi, root: &str, candidate: &str) -> bool {
    let windows = path.sep() == '\\';
    let norm = |p: &str| {
        let n = path.resolve_absolute(p);
        if windows { n.to_lowercase() } else { n }
    };
    let (root, candidate) = (norm(root), norm(candidate));
    if candidate == root {
        return true;
    }
    let mut prefix = root;
    if !prefix.ends_with(|c| is_sep(path, c)) {
        prefix.push(path.sep());
    }
    candidate.starts_with(&prefix)
}

#[cfg(test)]
mod tests {
    use gitaverse_ports::Platform;

    use super::*;

    #[test]
    fn dirname_and_containment_follow_node_on_both_platforms() {
        let posix = PathApi::of(Platform::Linux);
        assert_eq!(dirname(posix, "/work/my repo/d/x.txt"), "/work/my repo/d");
        assert_eq!(dirname(posix, "/x"), "/");
        assert_eq!(dirname(posix, "/"), "/");
        assert!(is_inside(posix, "/work/r", "/work/r"));
        assert!(is_inside(posix, "/work/r", "/work/r/d"));
        assert!(is_inside(posix, "/", "/tmp"));
        assert!(!is_inside(posix, "/work/r", "/work/rest"));
        assert!(!is_inside(posix, "/work/r", "/tmp/outside"));
        let win = PathApi::of(Platform::Win32);
        assert_eq!(dirname(win, "C:\\work\\r\\x.txt"), "C:\\work\\r");
        assert_eq!(dirname(win, "C:\\x"), "C:\\");
        assert!(is_inside(win, "C:\\Work\\R", "c:\\work\\r\\d"));
        assert!(!is_inside(win, "C:\\work\\r", "D:\\work\\r"));
    }
}
