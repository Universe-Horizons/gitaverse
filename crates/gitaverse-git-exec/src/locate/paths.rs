//! String paths of either platform, independent of the host (the port of Node's `path.posix`
//! and `path.win32` as far as the locator uses them: `join` and `isAbsolute`).

use gitaverse_ports::Platform;

/// Path operations of one platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PathApi {
    windows: bool,
}

impl PathApi {
    /// The path rules of `platform`.
    pub(crate) fn of(platform: Platform) -> Self {
        Self {
            windows: platform == Platform::Win32,
        }
    }

    fn sep(self) -> char {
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
    pub(crate) fn is_absolute(self, path: &str) -> bool {
        if self.windows {
            if path.starts_with(|c: char| self.is_sep(c)) {
                return true;
            }
            let (drive, rest) = self.split_drive(path);
            return !drive.is_empty() && rest.starts_with(|c: char| self.is_sep(c));
        }
        path.starts_with('/')
    }

    /// Node's `join`: the non-empty parts joined with the separator, then normalised (`.` and
    /// `..` resolved, repeated separators collapsed, `/` turned into `\` on Windows).
    pub(crate) fn join(self, parts: &[&str]) -> String {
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

    fn normalize(self, path: &str) -> String {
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
