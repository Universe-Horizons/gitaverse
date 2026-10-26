//! String paths of either platform, independent of the host: the port of Node's `path.posix` and
//! `path.win32` as far as the locator and the engine crates use them (`join`, `normalize`,
//! `resolve` against an absolute base, `isAbsolute`, `sep`). Commands follow the installation's
//! platform, not the host's, so the Windows rules run (and are tested) on every host. Shared by
//! the locator and the engine crates (`gitaverse-git-write` re-exports it in `internal`), which
//! TypeScript duplicated per module.

use gitaverse_ports::Platform;

/// Path operations of one platform (TS `ctx.path`, and the locator's `path.posix`/`path.win32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathApi {
    windows: bool,
}

impl PathApi {
    /// The path rules of `platform` (`win32` rules for Windows, POSIX otherwise).
    pub fn of(platform: Platform) -> Self {
        Self {
            windows: platform == Platform::Win32,
        }
    }

    /// The preferred separator (`\` on Windows, `/` elsewhere).
    pub fn sep(self) -> char {
        if self.windows { '\\' } else { '/' }
    }

    fn is_sep(self, c: char) -> bool {
        c == '/' || (self.windows && c == '\\')
    }

    /// Splits a Windows drive (`C:`) off the front.
    fn split_drive(self, path: &str) -> (&str, &str) {
        if !self.windows {
            return ("", path);
        }
        let mut chars = path.chars();
        match (chars.next(), chars.next()) {
            (Some(letter), Some(':')) if letter.is_ascii_alphabetic() => path.split_at(2),
            _ => ("", path),
        }
    }

    /// Node's `isAbsolute`: a leading separator (after an optional Windows drive).
    pub fn is_absolute(self, path: &str) -> bool {
        if self.windows {
            if path.starts_with(|c: char| self.is_sep(c)) {
                return true;
            }
            let (drive, rest) = self.split_drive(path);
            return !drive.is_empty() && rest.starts_with(|c: char| self.is_sep(c));
        }
        path.starts_with('/')
    }

    /// Node's `join`: the non-empty parts joined with the separator, then normalised.
    pub fn join(self, parts: &[&str]) -> String {
        let joined = parts
            .iter()
            .filter(|p| !p.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(&self.sep().to_string());
        if joined.is_empty() {
            return ".".to_owned();
        }
        self.normalize(&joined)
    }

    /// Node's `normalize`: `.` and `..` resolved, repeated separators collapsed, `/` turned
    /// into `\` on Windows; a trailing separator is kept.
    pub fn normalize(self, path: &str) -> String {
        let (drive, rest) = self.split_drive(path);
        let absolute = rest.starts_with(|c: char| self.is_sep(c));
        let trailing = rest.ends_with(|c: char| self.is_sep(c));
        let mut out: Vec<&str> = Vec::new();
        for segment in rest.split(|c: char| self.is_sep(c)) {
            match segment {
                "" | "." => {}
                ".." => {
                    if out.last().is_some_and(|s| *s != "..") {
                        out.pop();
                    } else if !absolute {
                        out.push("..");
                    }
                }
                s => out.push(s),
            }
        }
        let sep = self.sep().to_string();
        let mut result = String::from(drive);
        if absolute {
            result.push_str(&sep);
        }
        result.push_str(&out.join(&sep));
        if trailing && !out.is_empty() {
            result.push_str(&sep);
        }
        if result.is_empty() {
            ".".to_owned()
        } else {
            result
        }
    }

    /// Node's `resolve(base, path)` for an absolute `base`: `path` when it is absolute, else
    /// `base` joined with `path`; normalised, without a trailing separator (except a root).
    pub fn resolve(self, base: &str, path: &str) -> String {
        let joined = if self.is_absolute(path) {
            self.normalize(path)
        } else {
            self.join(&[base, path])
        };
        self.strip_trailing(joined)
    }

    /// Node's single-argument `resolve` of an absolute path: normalised, no trailing separator.
    pub fn resolve_absolute(self, path: &str) -> String {
        self.strip_trailing(self.normalize(path))
    }

    fn strip_trailing(self, mut p: String) -> String {
        let (drive, rest) = self.split_drive(&p);
        let root_len = drive.len() + 1;
        let is_root = rest.len() <= 1;
        while !is_root && p.len() > root_len && p.ends_with(|c: char| self.is_sep(c)) {
            p.pop();
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_resolves_and_normalises_like_node() {
        let posix = PathApi::of(Platform::Linux);
        assert_eq!(posix.join(&["/usr//bin/", "git"]), "/usr/bin/git");
        assert_eq!(posix.join(&["/a/b", "../c", "./d"]), "/a/c/d");
        assert_eq!(posix.normalize("/etc/hooks/"), "/etc/hooks/");
        assert_eq!(
            posix.resolve("/work/my repo", ".husky/_"),
            "/work/my repo/.husky/_"
        );
        assert_eq!(posix.resolve("/work/my repo", "/abs/x/"), "/abs/x");
        assert_eq!(posix.resolve_absolute("/w/x/"), "/w/x");
        assert_eq!(posix.resolve_absolute("/"), "/");
        assert!(posix.is_absolute("/x"));
        assert!(!posix.is_absolute("C:\\x"));
        let win = PathApi::of(Platform::Win32);
        assert_eq!(
            win.join(&["C:\\work\\my repo\\.git", "hooks"]),
            "C:\\work\\my repo\\.git\\hooks"
        );
        assert_eq!(
            win.resolve("C:\\work\\my repo", "hooks"),
            "C:\\work\\my repo\\hooks"
        );
        assert_eq!(win.resolve_absolute("C:/W/Linked"), "C:\\W\\Linked");
        assert_eq!(win.resolve_absolute("C:\\"), "C:\\");
        assert!(win.is_absolute("C:\\x"));
        assert!(win.is_absolute("\\x"));
        assert!(!win.is_absolute("C:x"));
        assert!(!win.is_absolute("relative\\b.index"));
        assert_eq!(win.sep(), '\\');
        assert_eq!(posix.sep(), '/');
    }

    #[test]
    fn joins_and_normalises_like_node() {
        let posix = PathApi::of(Platform::Linux);
        assert_eq!(posix.join(&["/usr//bin/", "git"]), "/usr/bin/git");
        assert_eq!(posix.join(&["/a/b", "../c", "./d"]), "/a/c/d");
        assert_eq!(
            posix.join(&["/w/.git", "reftable/tables.list"]),
            "/w/.git/reftable/tables.list"
        );
        assert!(posix.is_absolute("/x"));
        assert!(!posix.is_absolute("x/y"));
        let win = PathApi::of(Platform::Win32);
        assert_eq!(
            win.join(&["C:\\Program Files", "Git", "cmd", "git.exe"]),
            "C:\\Program Files\\Git\\cmd\\git.exe"
        );
        assert_eq!(win.join(&["C:/Tools/", "git.exe"]), "C:\\Tools\\git.exe");
        assert!(win.is_absolute("C:\\x"));
        assert!(win.is_absolute("\\x"));
        assert!(!win.is_absolute("C:x"));
        assert!(!win.is_absolute("relative"));
    }
}
