//! Patch text writing. Port of `patch/render.ts`.

use gitaverse_domain::{DiffLineKind, DiffStatus, FileDiff, Hunk, HunkHeader};

use super::quote::{line_name, quote_name};

/// Octal file modes of the `old mode`/`new mode` header lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModeChange {
    pub(crate) old: String,
    pub(crate) new: String,
}

/// Whether a moved file is a rename or a copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveKind {
    Rename,
    Copy,
}

impl MoveKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::Copy => "copy",
        }
    }
}

/// What a file section of a patch does to the file as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FileChange {
    Modify {
        path: String,
        modes: Option<ModeChange>,
    },
    Create {
        path: String,
        mode: String,
    },
    Delete {
        path: String,
        mode: String,
    },
    Move {
        kind: MoveKind,
        from: String,
        to: String,
        similarity: Option<u8>,
        modes: Option<ModeChange>,
    },
}

const NO_NEWLINE: &str = "\\ No newline at end of file";
const DEV_NULL: &str = "/dev/null";
const DEFAULT_MODE: &str = "100644";

fn push_range(out: &mut String, start: u32, count: u32) {
    out.push_str(&start.to_string());
    if count != 1 {
        out.push(',');
        out.push_str(&count.to_string());
    }
}

/// `@@ -a,b +c,d @@ section`, with a count of 1 omitted as git does.
pub(crate) fn render_hunk_header(h: &HunkHeader) -> String {
    let mut out = String::from("@@ -");
    push_range(&mut out, h.old_start, h.old_lines);
    out.push_str(" +");
    push_range(&mut out, h.new_start, h.new_lines);
    out.push_str(" @@");
    if let Some(section) = h.section.as_deref().filter(|s| !s.is_empty()) {
        out.push(' ');
        out.push_str(section);
    }
    out
}

fn marker(kind: DiffLineKind) -> char {
    match kind {
        DiffLineKind::Context => ' ',
        DiffLineKind::Add => '+',
        DiffLineKind::Del => '-',
    }
}

/// The old and new names of a change (`None` for `/dev/null`).
fn paths(change: &FileChange) -> (Option<&str>, Option<&str>) {
    match change {
        FileChange::Modify { path, .. } => (Some(path), Some(path)),
        FileChange::Create { path, .. } => (None, Some(path)),
        FileChange::Delete { path, .. } => (Some(path), None),
        FileChange::Move { from, to, .. } => (Some(from), Some(to)),
    }
}

/// Builder for patch text. Lines are appended to one string, so building a patch is linear in
/// its size. Every line, including the last, ends with `\n`; `DiffLine.text` is written byte for
/// byte, so a CR of a CRLF line (kept in `text`) survives.
#[derive(Debug, Default)]
pub(crate) struct PatchWriter {
    out: String,
}

impl PatchWriter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn line(&mut self, parts: &[&str]) {
        for part in parts {
            self.out.push_str(part);
        }
        self.out.push('\n');
    }

    /// Writes the extended git header of one file.
    pub(crate) fn file_header(&mut self, change: &FileChange) -> &mut Self {
        let (a, b) = paths(change);
        let left = a.or(b).unwrap_or_default();
        let right = b.or(a).unwrap_or_default();
        let left = quote_name(&format!("a/{left}")).into_owned();
        let right = quote_name(&format!("b/{right}")).into_owned();
        self.line(&["diff --git ", &left, " ", &right]);
        match change {
            FileChange::Modify { modes, .. } => self.modes(modes.as_ref()),
            FileChange::Create { mode, .. } => self.line(&["new file mode ", mode]),
            FileChange::Delete { mode, .. } => self.line(&["deleted file mode ", mode]),
            FileChange::Move {
                kind,
                from,
                to,
                similarity,
                modes,
            } => {
                self.modes(modes.as_ref());
                if let Some(similarity) = similarity {
                    self.line(&["similarity index ", &similarity.to_string(), "%"]);
                }
                self.line(&[kind.as_str(), " from ", &quote_name(from)]);
                self.line(&[kind.as_str(), " to ", &quote_name(to)]);
            }
        }
        self
    }

    fn modes(&mut self, modes: Option<&ModeChange>) {
        if let Some(m) = modes {
            self.line(&["old mode ", &m.old]);
            self.line(&["new mode ", &m.new]);
        }
    }

    /// Writes the `---`/`+++` lines; git omits them when a file section has no hunks.
    pub(crate) fn file_names(&mut self, change: &FileChange) -> &mut Self {
        let (a, b) = paths(change);
        let name = |prefix: &str, p: Option<&str>| {
            p.map_or_else(
                || DEV_NULL.to_owned(),
                |p| line_name(&format!("{prefix}{p}")),
            )
        };
        let (minus, plus) = (name("a/", a), name("b/", b));
        self.line(&["--- ", &minus]);
        self.line(&["+++ ", &plus]);
        self
    }

    /// Writes `Binary files ... differ`, what `git diff` prints without `--binary`.
    pub(crate) fn binary_notice(&mut self, change: &FileChange) -> &mut Self {
        let (a, b) = paths(change);
        let name = |prefix: &str, p: Option<&str>| {
            p.map_or_else(
                || DEV_NULL.to_owned(),
                |p| quote_name(&format!("{prefix}{p}")).into_owned(),
            )
        };
        let (left, right) = (name("a/", a), name("b/", b));
        self.line(&["Binary files ", &left, " and ", &right, " differ"]);
        self
    }

    /// Writes one hunk: header, body and `\ No newline at end of file` markers.
    pub(crate) fn hunk(&mut self, h: &Hunk) -> &mut Self {
        let header = render_hunk_header(&h.header);
        self.line(&[&header]);
        for line in &h.lines {
            self.out.push(marker(line.kind));
            self.line(&[&line.text]);
            if line.no_newline == Some(true) {
                self.line(&[NO_NEWLINE]);
            }
        }
        self
    }

    /// Writes a whole file section.
    pub(crate) fn file(&mut self, change: &FileChange, hunks: &[Hunk]) -> &mut Self {
        self.file_header(change);
        if !hunks.is_empty() {
            self.file_names(change);
        }
        for h in hunks {
            self.hunk(h);
        }
        self
    }

    /// The patch text.
    pub(crate) fn build(self) -> String {
        self.out
    }
}

fn mode_change(f: &FileDiff) -> Option<ModeChange> {
    match (&f.summary.mode_old, &f.summary.mode_new) {
        (Some(old), Some(new)) if old != new => Some(ModeChange {
            old: old.clone(),
            new: new.clone(),
        }),
        _ => None,
    }
}

/// The file-level change a file diff describes (`T`, `U` and `X` are rendered as a
/// modification). Mode changes are included only when `modes` is true.
pub(crate) fn file_change_of(f: &FileDiff, modes: bool) -> FileChange {
    let s = &f.summary;
    let modes = if modes { mode_change(f) } else { None };
    match (s.status, &s.orig_path) {
        (DiffStatus::Added, _) => FileChange::Create {
            path: s.path.to_string(),
            mode: s
                .mode_new
                .clone()
                .unwrap_or_else(|| DEFAULT_MODE.to_owned()),
        },
        (DiffStatus::Deleted, _) => FileChange::Delete {
            path: s.path.to_string(),
            mode: s
                .mode_old
                .clone()
                .unwrap_or_else(|| DEFAULT_MODE.to_owned()),
        },
        (status @ (DiffStatus::Renamed | DiffStatus::Copied), Some(orig)) => FileChange::Move {
            kind: if status == DiffStatus::Renamed {
                MoveKind::Rename
            } else {
                MoveKind::Copy
            },
            from: orig.to_string(),
            to: s.path.to_string(),
            similarity: s.similarity,
            modes,
        },
        (
            DiffStatus::Renamed
            | DiffStatus::Copied
            | DiffStatus::Modified
            | DiffStatus::TypeChanged
            | DiffStatus::Unmerged
            | DiffStatus::Unknown,
            _,
        ) => FileChange::Modify {
            path: s.path.to_string(),
            modes,
        },
    }
}

/// Renders a file diff as a git patch: extended header (modes, new/deleted file, similarity,
/// rename/copy), `---`/`+++` names and hunks exactly as stored. Names are C-quoted when git
/// would quote them. A binary file renders as git's `Binary files ... differ` notice, which
/// `git apply` cannot apply.
pub(crate) fn render_file_diff(f: &FileDiff) -> String {
    let change = file_change_of(f, true);
    let mut w = PatchWriter::new();
    if f.summary.binary {
        w.file_header(&change).binary_notice(&change);
    } else {
        w.file(&change, &f.hunks);
    }
    w.build()
}

#[cfg(test)]
pub(crate) mod tests {
    use gitaverse_domain::{DiffLine, FileDiffSummary, FileEol, NoNewlineAtEof, RepoRelativePath};

    use super::*;
    use crate::patch::hunk_ops::tests::header;

    pub(crate) fn lines(ls: &[&str]) -> String {
        ls.iter().flat_map(|l| [*l, "\n"]).collect()
    }

    pub(crate) fn path(p: &str) -> RepoRelativePath {
        RepoRelativePath::parse(p).unwrap()
    }

    /// A modification of `f.txt` without hunks (TS `file({})`).
    pub(crate) fn file() -> FileDiff {
        FileDiff {
            summary: FileDiffSummary {
                path: path("f.txt"),
                orig_path: None,
                status: DiffStatus::Modified,
                similarity: None,
                additions: None,
                deletions: None,
                binary: false,
                mode_old: None,
                mode_new: None,
                submodule: None,
            },
            hunks: vec![],
            eol: FileEol::Lf,
            truncated: false,
            no_newline_at_eof: NoNewlineAtEof::default(),
        }
    }

    fn one_hunk() -> Vec<Hunk> {
        let mut del = DiffLine::new(DiffLineKind::Del, "a");
        del.old_no = Some(1);
        let mut add = DiffLine::new(DiffLineKind::Add, "b");
        add.new_no = Some(1);
        vec![Hunk {
            header: header(1, 1, 1, 1),
            lines: vec![del, add],
        }]
    }

    fn with(f: impl FnOnce(&mut FileDiff)) -> FileDiff {
        let mut d = file();
        f(&mut d);
        d
    }

    #[test]
    fn omits_a_count_of_1_and_writes_the_section_after_a_space() {
        assert_eq!(render_hunk_header(&header(3, 1, 3, 2)), "@@ -3 +3,2 @@");
        assert_eq!(
            render_hunk_header(&HunkHeader {
                section: Some("f()".to_owned()),
                ..header(0, 0, 1, 1)
            }),
            "@@ -0,0 +1 @@ f()"
        );
        assert_eq!(
            render_hunk_header(&HunkHeader {
                section: Some(String::new()),
                ..header(2, 3, 1, 0)
            }),
            "@@ -2,3 +1,0 @@"
        );
    }

    #[test]
    fn renders_a_modification() {
        assert_eq!(
            render_file_diff(&with(|f| f.hunks = one_hunk())),
            lines(&[
                "diff --git a/f.txt b/f.txt",
                "--- a/f.txt",
                "+++ b/f.txt",
                "@@ -1 +1 @@",
                "-a",
                "+b"
            ])
        );
    }

    #[test]
    fn renders_a_mode_change_with_and_without_hunks_equal_modes_are_not_a_change() {
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.mode_old = Some("100644".into());
                f.summary.mode_new = Some("100755".into());
            })),
            lines(&[
                "diff --git a/f.txt b/f.txt",
                "old mode 100644",
                "new mode 100755"
            ])
        );
        assert!(
            !render_file_diff(&with(|f| {
                f.summary.mode_old = Some("100644".into());
                f.summary.mode_new = Some("100644".into());
                f.hunks = one_hunk();
            }))
            .contains("mode")
        );
        assert!(
            !render_file_diff(&with(|f| {
                f.summary.mode_old = Some("100644".into());
                f.hunks = one_hunk();
            }))
            .contains("mode")
        );
    }

    #[test]
    fn renders_new_and_deleted_files_with_a_default_mode() {
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.status = DiffStatus::Added;
                f.summary.mode_new = Some("100755".into());
            })),
            lines(&["diff --git a/f.txt b/f.txt", "new file mode 100755"])
        );
        assert_eq!(
            render_file_diff(&with(|f| f.summary.status = DiffStatus::Added)),
            lines(&["diff --git a/f.txt b/f.txt", "new file mode 100644"])
        );
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.status = DiffStatus::Deleted;
                f.hunks = one_hunk();
            })),
            lines(&[
                "diff --git a/f.txt b/f.txt",
                "deleted file mode 100644",
                "--- a/f.txt",
                "+++ /dev/null",
                "@@ -1 +1 @@",
                "-a",
                "+b",
            ])
        );
    }

    #[test]
    fn renders_renames_and_copies_with_similarity_and_modes() {
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.status = DiffStatus::Renamed;
                f.summary.orig_path = Some(path("o.txt"));
                f.summary.similarity = Some(75);
                f.summary.mode_old = Some("100644".into());
                f.summary.mode_new = Some("100755".into());
                f.hunks = one_hunk();
            })),
            lines(&[
                "diff --git a/o.txt b/f.txt",
                "old mode 100644",
                "new mode 100755",
                "similarity index 75%",
                "rename from o.txt",
                "rename to f.txt",
                "--- a/o.txt",
                "+++ b/f.txt",
                "@@ -1 +1 @@",
                "-a",
                "+b",
            ])
        );
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.status = DiffStatus::Copied;
                f.summary.orig_path = Some(path("o.txt"));
            })),
            lines(&[
                "diff --git a/o.txt b/f.txt",
                "copy from o.txt",
                "copy to f.txt"
            ])
        );
    }

    #[test]
    fn renders_a_rename_without_orig_path_as_a_modification() {
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.status = DiffStatus::Renamed;
                f.hunks = one_hunk();
            })),
            render_file_diff(&with(|f| f.hunks = one_hunk()))
        );
    }

    #[test]
    fn renders_t_u_and_x_as_modifications() {
        for status in [
            DiffStatus::TypeChanged,
            DiffStatus::Unmerged,
            DiffStatus::Unknown,
        ] {
            assert_eq!(
                render_file_diff(&with(|f| {
                    f.summary.status = status;
                    f.hunks = one_hunk();
                })),
                render_file_diff(&with(|f| f.hunks = one_hunk()))
            );
        }
    }

    #[test]
    fn renders_binary_files_as_the_binary_files_differ_notice() {
        assert_eq!(
            render_file_diff(&with(|f| f.summary.binary = true)),
            lines(&[
                "diff --git a/f.txt b/f.txt",
                "Binary files a/f.txt and b/f.txt differ"
            ])
        );
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.binary = true;
                f.summary.status = DiffStatus::Added;
            })),
            lines(&[
                "diff --git a/f.txt b/f.txt",
                "new file mode 100644",
                "Binary files /dev/null and b/f.txt differ",
            ])
        );
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.binary = true;
                f.summary.status = DiffStatus::Deleted;
                f.summary.path = path("t\tb");
            })),
            lines(&[
                "diff --git \"a/t\\tb\" \"b/t\\tb\"",
                "deleted file mode 100644",
                "Binary files \"a/t\\tb\" and /dev/null differ",
            ])
        );
    }

    #[test]
    fn writes_no_newline_markers_and_cr_bytes_exactly() {
        let mut del = DiffLine::new(DiffLineKind::Del, "a\r");
        del.old_no = Some(1);
        del.no_newline = Some(true);
        let mut add = DiffLine::new(DiffLineKind::Add, "a\r");
        add.new_no = Some(1);
        let f = with(|f| {
            f.hunks = vec![Hunk {
                header: header(1, 1, 1, 1),
                lines: vec![del, add],
            }];
        });
        assert_eq!(
            render_file_diff(&f),
            "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-a\r\n\\ No newline at end of file\n+a\r\n"
        );
    }

    #[test]
    fn quotes_special_names_and_tab_terminates_names_with_spaces() {
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.path = path("dir with space/f.txt");
                f.hunks = one_hunk();
            })),
            lines(&[
                "diff --git a/dir with space/f.txt b/dir with space/f.txt",
                "--- a/dir with space/f.txt\t",
                "+++ b/dir with space/f.txt\t",
                "@@ -1 +1 @@",
                "-a",
                "+b",
            ])
        );
        assert!(
            render_file_diff(&with(|f| {
                f.summary.path = path("q\"uote");
                f.hunks = one_hunk();
            }))
            .contains("diff --git \"a/q\\\"uote\" \"b/q\\\"uote\"\n--- \"a/q\\\"uote\"\n+++ \"b/q\\\"uote\"\n")
        );
        assert!(
            render_file_diff(&with(|f| {
                f.summary.path = path("ünï 日本.txt");
                f.hunks = one_hunk();
            }))
            .contains("diff --git a/ünï 日本.txt b/ünï 日本.txt\n--- a/ünï 日本.txt\t\n")
        );
        assert_eq!(
            render_file_diff(&with(|f| {
                f.summary.status = DiffStatus::Renamed;
                f.summary.path = path("n\nl");
                f.summary.orig_path = Some(path("b\\s"));
            })),
            lines(&[
                "diff --git \"a/b\\\\s\" \"b/n\\nl\"",
                "rename from \"b\\\\s\"",
                "rename to \"n\\nl\""
            ])
        );
    }
}
