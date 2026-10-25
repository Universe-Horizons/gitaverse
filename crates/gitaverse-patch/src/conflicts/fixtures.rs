//! Builders of conflicted text for unit and property tests (port of
//! `conflicts/__fixtures__/build.ts`; test code only). `unwrap`/`unwrapErr` map onto
//! `Result::unwrap`/`unwrap_err`, and `frozen` is unnecessary: Rust operations take `&ConflictFile`.

/// One conflict region as git writes it.
#[derive(Debug, Clone)]
pub(crate) struct Region<'a> {
    pub(crate) ours: &'a [&'a str],
    /// Base lines; `None` for a merge-style region.
    pub(crate) base: Option<&'a [&'a str]>,
    pub(crate) theirs: &'a [&'a str],
    pub(crate) ours_label: Option<&'a str>,
    pub(crate) base_label: Option<&'a str>,
    pub(crate) theirs_label: Option<&'a str>,
    /// Line ending of every line.
    pub(crate) eol: &'a str,
    /// Marker size.
    pub(crate) size: usize,
}

impl Default for Region<'_> {
    fn default() -> Self {
        Self {
            ours: &[],
            base: None,
            theirs: &[],
            ours_label: Some("HEAD"),
            base_label: Some("base"),
            theirs_label: Some("feature"),
            eol: "\n",
            size: 7,
        }
    }
}

/// Lines joined with `eol` after each line.
pub(crate) fn text_eol(ls: &[&str], eol: &str) -> String {
    ls.iter().flat_map(|l| [*l, eol]).collect()
}

/// Lines joined with LF after each line.
pub(crate) fn text(ls: &[&str]) -> String {
    text_eol(ls, "\n")
}

/// One conflict region exactly as git writes it.
pub(crate) fn region(r: &Region<'_>) -> String {
    let marker = |ch: char, label: Option<&str>| {
        let mut s: String = std::iter::repeat_n(ch, r.size).collect();
        if let Some(label) = label {
            s.push(' ');
            s.push_str(label);
        }
        s.push_str(r.eol);
        s
    };
    let mut out = marker('<', r.ours_label);
    out.push_str(&text_eol(r.ours, r.eol));
    if let Some(base) = r.base {
        out.push_str(&marker('|', r.base_label));
        out.push_str(&text_eol(base, r.eol));
    }
    out.push_str(&marker('=', None));
    out.push_str(&text_eol(r.theirs, r.eol));
    out.push_str(&marker('>', r.theirs_label));
    out
}
