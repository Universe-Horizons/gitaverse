//! Side labels from marker and branch names. Port of `conflicts/labels.ts`.

use serde::{Deserialize, Serialize};

use super::types::ConflictFile;

/// What a marker label names. Git writes `HEAD` (merge, ours), a branch or other ref name
/// (merge, theirs), `<abbrev> (<subject>)` (rebase, cherry-pick, revert),
/// `parent of <abbrev> (<subject>)` (their base), a bare abbreviated id (diff3 base of a merge),
/// free text (`merged common ancestors`, `Updated upstream`, `Stashed changes`), each optionally
/// followed by `:<path>` when the sides disagree on the file name (renames).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SideLabelKind {
    /// No label (a bare marker or no region).
    None,
    /// `HEAD`.
    Head,
    /// A ref name.
    Ref,
    /// An abbreviated commit id, optionally with its subject.
    Commit,
    /// `parent of <abbrev> (<subject>)`.
    ParentOf,
    /// Anything else.
    Other,
}

/// A parsed marker label.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct SideLabel {
    /// What the label names.
    pub kind: SideLabelKind,
    /// The label exactly as written after the marker; `None` for `SideLabelKind::None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    /// `HEAD` or the ref name (`Head`, `Ref`).
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// Abbreviated object id (`Commit`, `ParentOf`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Commit subject shown in parentheses (`Commit`, `ParentOf`), when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// File path suffix (`:<path>`), when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Text to show for the side: the branch hint when given, else the label without its path
    /// suffix. `None` when nothing is known (the caller shows its own "Current"/"Incoming").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

impl SideLabel {
    /// A label of `kind` with no other field set.
    pub fn new(kind: SideLabelKind) -> Self {
        Self {
            kind,
            raw: None,
            ref_name: None,
            commit: None,
            subject: None,
            path: None,
            display: None,
        }
    }
}

/// Side labels of a file; `base` is present only when some region has a base section.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct SideLabels {
    /// The current side.
    pub ours: SideLabel,
    /// The common ancestor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<SideLabel>,
    /// The incoming side.
    pub theirs: SideLabel,
}

/// Caller knowledge that improves labels (e.g. from the operation state).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SideLabelHints {
    /// Branch checked out ("current"); shown for the ours side instead of `HEAD`.
    pub ours_branch: Option<String>,
    /// Branch or commit being merged in ("incoming"); shown for the theirs side.
    pub theirs_branch: Option<String>,
    /// Known file paths, to strip a `:<path>` suffix exactly even when a subject holds `:`.
    pub paths: Vec<String>,
}

/// JavaScript's `\s` (ECMAScript `WhiteSpace` and `LineTerminator`), so label parsing matches
/// the TypeScript regexes exactly.
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// `^(parent of )?([0-9a-f]{4,64}) \((.*)\)(?::(.+))?$` with the `s` flag: returns
/// `(parent_of, oid, subject, suffix)`. The greedy `(.*)` takes the last `)` that is followed by
/// the end or by `:` and at least one character.
fn match_commit(body: &str) -> Option<(bool, &str, &str, Option<&str>)> {
    let (parent_of, rest) = match body.strip_prefix("parent of ") {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let hex = rest.bytes().take_while(|&b| is_lower_hex(b)).count();
    if !(4..=64).contains(&hex) {
        return None;
    }
    let (oid, rest) = rest.split_at_checked(hex)?;
    let inner = rest.strip_prefix(" (")?;
    for (p, _) in inner.rmatch_indices(')') {
        let subject = inner.get(..p)?;
        let after = inner.get(p + 1..)?;
        if after.is_empty() {
            return Some((parent_of, oid, subject, None));
        }
        if let Some(suffix) = after.strip_prefix(':')
            && !suffix.is_empty()
        {
            return Some((parent_of, oid, subject, Some(suffix)));
        }
    }
    None
}

/// `^([^\s:]+)(?::(.+))?$` with the `s` flag: returns `(name, suffix)`. Ref names cannot contain
/// whitespace or `:` (git check-ref-format), so the first `:` starts the path suffix.
fn match_ref(body: &str) -> Option<(&str, Option<&str>)> {
    let end = body
        .find(|c: char| c == ':' || is_js_whitespace(c))
        .unwrap_or(body.len());
    if end == 0 {
        return None;
    }
    let (name, rest) = body.split_at_checked(end)?;
    if rest.is_empty() {
        return Some((name, None));
    }
    match rest.strip_prefix(':') {
        Some(suffix) if !suffix.is_empty() => Some((name, Some(suffix))),
        _ => None,
    }
}

/// `^[0-9a-f]{7,64}$`.
fn is_abbrev(name: &str) -> bool {
    (7..=64).contains(&name.len()) && name.bytes().all(is_lower_hex)
}

/// `raw` without a known `:<path>` suffix (the longest known path wins).
fn strip_known_path<'a>(raw: &'a str, paths: &'a [String]) -> (&'a str, Option<&'a str>) {
    let mut sorted: Vec<&String> = paths.iter().collect();
    sorted.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for p in sorted {
        if p.is_empty() {
            continue;
        }
        if let Some(body) = raw
            .strip_suffix(p.as_str())
            .and_then(|b| b.strip_suffix(':'))
            && !body.is_empty()
        {
            return (body, Some(p));
        }
    }
    (raw, None)
}

/// Parses one marker label (see [`SideLabelKind`]). Pure and total: unknown shapes are `Other`
/// with the label as `display`.
pub fn parse_side_label(raw: Option<&str>, paths: &[String]) -> SideLabel {
    let Some(raw) = raw else {
        return SideLabel::new(SideLabelKind::None);
    };
    let (body, known_path) = strip_known_path(raw, paths);
    if let Some((parent_of, oid, subject, suffix)) = match_commit(body) {
        let display = match suffix {
            None => body,
            Some(s) => body.get(..body.len() - s.len() - 1).unwrap_or(body),
        };
        return SideLabel {
            kind: if parent_of {
                SideLabelKind::ParentOf
            } else {
                SideLabelKind::Commit
            },
            raw: Some(raw.to_owned()),
            commit: Some(oid.to_owned()),
            subject: Some(subject.to_owned()),
            path: known_path.or(suffix).map(str::to_owned),
            display: Some(display.to_owned()),
            ..SideLabel::new(SideLabelKind::None)
        };
    }
    if let Some((name, suffix)) = match_ref(body) {
        let base = SideLabel {
            raw: Some(raw.to_owned()),
            path: known_path.or(suffix).map(str::to_owned),
            display: Some(name.to_owned()),
            ..SideLabel::new(SideLabelKind::None)
        };
        if name == "HEAD" {
            return SideLabel {
                kind: SideLabelKind::Head,
                ref_name: Some(name.to_owned()),
                ..base
            };
        }
        if is_abbrev(name) {
            return SideLabel {
                kind: SideLabelKind::Commit,
                commit: Some(name.to_owned()),
                ..base
            };
        }
        return SideLabel {
            kind: SideLabelKind::Ref,
            ref_name: Some(name.to_owned()),
            ..base
        };
    }
    SideLabel {
        kind: SideLabelKind::Other,
        raw: Some(raw.to_owned()),
        path: known_path.map(str::to_owned),
        display: (!body.is_empty()).then(|| body.to_owned()),
        ..SideLabel::new(SideLabelKind::None)
    }
}

fn with_display(label: SideLabel, display: Option<&str>) -> SideLabel {
    match display {
        Some(d) if !d.is_empty() => SideLabel {
            display: Some(d.to_owned()),
            ..label
        },
        _ => label,
    }
}

/// Labels for the sides of a conflicted file, from the first region that carries each label
/// (git writes the same labels on every region of a file), improved by `hints`: the ours side
/// shows `ours_branch` and the theirs side `theirs_branch` when given (F-091 "sides labelled by
/// branch name").
pub fn side_labels(f: &ConflictFile, hints: &SideLabelHints) -> SideLabels {
    let paths = &hints.paths;
    let ours = f.chunks().find_map(|c| c.labels.ours.as_deref());
    let theirs = f.chunks().find_map(|c| c.labels.theirs.as_deref());
    let any_base = f.chunks().any(|c| c.base.is_some());
    let base = f
        .chunks()
        .filter(|c| c.base.is_some())
        .find_map(|c| c.labels.base.as_deref());
    SideLabels {
        ours: with_display(parse_side_label(ours, paths), hints.ours_branch.as_deref()),
        base: any_base.then(|| parse_side_label(base, paths)),
        theirs: with_display(
            parse_side_label(theirs, paths),
            hints.theirs_branch.as_deref(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::conflicts::fixtures::{Region, region};
    use crate::{ParseConflictsOptions, parse_conflicts};

    fn label_json(raw: Option<&str>, paths: &[&str]) -> Value {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        serde_json::to_value(parse_side_label(raw, &paths)).unwrap()
    }

    fn parse(t: &str) -> ConflictFile {
        parse_conflicts(t, None, ParseConflictsOptions::default()).unwrap()
    }

    #[test]
    fn parses_labels() {
        let cases: [(Option<&str>, Value); 15] = [
            (None, json!({ "kind": "none" })),
            (
                Some("HEAD"),
                json!({ "kind": "head", "ref": "HEAD", "raw": "HEAD", "display": "HEAD" }),
            ),
            (
                Some("feature/login"),
                json!({ "kind": "ref", "ref": "feature/login", "raw": "feature/login", "display": "feature/login" }),
            ),
            (
                Some("feature/ünï"),
                json!({ "kind": "ref", "ref": "feature/ünï", "raw": "feature/ünï", "display": "feature/ünï" }),
            ),
            (
                Some("HEAD:a.txt"),
                json!({ "kind": "head", "ref": "HEAD", "raw": "HEAD:a.txt", "path": "a.txt", "display": "HEAD" }),
            ),
            (
                Some("theirs:dir/b c.txt"),
                json!({ "kind": "ref", "ref": "theirs", "raw": "theirs:dir/b c.txt", "path": "dir/b c.txt", "display": "theirs" }),
            ),
            (
                Some("44ba70e"),
                json!({ "kind": "commit", "commit": "44ba70e", "raw": "44ba70e", "display": "44ba70e" }),
            ),
            (
                Some("9618a65:a.txt"),
                json!({ "kind": "commit", "commit": "9618a65", "raw": "9618a65:a.txt", "path": "a.txt", "display": "9618a65" }),
            ),
            (
                Some("181d28f (feat)"),
                json!({ "kind": "commit", "raw": "181d28f (feat)", "commit": "181d28f", "subject": "feat", "display": "181d28f (feat)" }),
            ),
            (
                Some("181d28f (fix: a (b) c):b.txt"),
                json!({
                    "kind": "commit",
                    "raw": "181d28f (fix: a (b) c):b.txt",
                    "commit": "181d28f",
                    "subject": "fix: a (b) c",
                    "path": "b.txt",
                    "display": "181d28f (fix: a (b) c)",
                }),
            ),
            (
                Some("parent of 181d28f (feat)"),
                json!({
                    "kind": "parent-of",
                    "raw": "parent of 181d28f (feat)",
                    "commit": "181d28f",
                    "subject": "feat",
                    "display": "parent of 181d28f (feat)",
                }),
            ),
            (
                Some("merged common ancestors"),
                json!({ "kind": "other", "raw": "merged common ancestors", "display": "merged common ancestors" }),
            ),
            (
                Some("Updated upstream"),
                json!({ "kind": "other", "raw": "Updated upstream", "display": "Updated upstream" }),
            ),
            (
                Some("Stashed changes"),
                json!({ "kind": "other", "raw": "Stashed changes", "display": "Stashed changes" }),
            ),
            (Some(""), json!({ "kind": "other", "raw": "" })),
        ];
        for (raw, expected) in cases {
            assert_eq!(label_json(raw, &[]), expected, "{raw:?}");
        }
    }

    #[test]
    fn a_ref_with_an_empty_path_suffix_is_not_a_ref() {
        // `(?::(.+))?$`: a trailing `:` with no path does not match the ref pattern.
        assert_eq!(
            label_json(Some("HEAD:"), &[]),
            json!({ "kind": "other", "raw": "HEAD:", "display": "HEAD:" })
        );
    }

    #[test]
    fn strips_a_known_path_exactly_even_when_it_contains_spaces_colons_or_parentheses() {
        assert_eq!(
            label_json(
                Some("181d28f (subject):we:ird (x).txt"),
                &["we:ird (x).txt"]
            ),
            json!({
                "kind": "commit",
                "raw": "181d28f (subject):we:ird (x).txt",
                "commit": "181d28f",
                "subject": "subject",
                "path": "we:ird (x).txt",
                "display": "181d28f (subject)",
            })
        );
        assert_eq!(
            label_json(Some("Stashed changes:a b.txt"), &["a b.txt"]),
            json!({
                "kind": "other",
                "raw": "Stashed changes:a b.txt",
                "path": "a b.txt",
                "display": "Stashed changes",
            })
        );
        let l = label_json(Some("HEAD:sub/a.txt"), &["a.txt", "sub/a.txt"]);
        assert_eq!(l["path"], "sub/a.txt");
        assert_eq!(l["ref"], "HEAD");
        assert_eq!(
            label_json(Some(":a.txt"), &["a.txt"]),
            json!({ "kind": "other", "raw": ":a.txt", "display": ":a.txt" })
        );
    }

    #[test]
    fn ignores_known_paths_that_are_not_a_suffix_empty_or_the_whole_label() {
        assert_eq!(
            label_json(Some("HEAD"), &["", "HEAD", "other.txt"]),
            json!({ "kind": "head", "ref": "HEAD", "raw": "HEAD", "display": "HEAD" })
        );
    }

    fn diff3() -> ConflictFile {
        let r = Region {
            ours: &["o"],
            base: Some(&["b"]),
            theirs: &["t"],
            ours_label: Some("HEAD"),
            base_label: Some("44ba70e"),
            theirs_label: Some("feature"),
            ..Region::default()
        };
        parse(&(region(&r) + &region(&r)))
    }

    fn json_of(l: &SideLabels) -> Value {
        serde_json::to_value(l).unwrap()
    }

    #[test]
    fn reads_labels_from_the_markers() {
        assert_eq!(
            json_of(&side_labels(&diff3(), &SideLabelHints::default())),
            json!({
                "ours": { "kind": "head", "ref": "HEAD", "raw": "HEAD", "display": "HEAD" },
                "base": { "kind": "commit", "commit": "44ba70e", "raw": "44ba70e", "display": "44ba70e" },
                "theirs": { "kind": "ref", "ref": "feature", "raw": "feature", "display": "feature" },
            })
        );
    }

    #[test]
    fn shows_branch_names_from_hints_f_091() {
        let l = side_labels(
            &diff3(),
            &SideLabelHints {
                ours_branch: Some("main".into()),
                theirs_branch: Some("feature/login".into()),
                paths: vec![],
            },
        );
        assert_eq!(
            (
                l.ours.kind,
                l.ours.raw.as_deref(),
                l.ours.display.as_deref()
            ),
            (SideLabelKind::Head, Some("HEAD"), Some("main"))
        );
        assert_eq!(
            (
                l.theirs.kind,
                l.theirs.raw.as_deref(),
                l.theirs.display.as_deref()
            ),
            (SideLabelKind::Ref, Some("feature"), Some("feature/login"))
        );
        let empty = side_labels(
            &diff3(),
            &SideLabelHints {
                ours_branch: Some(String::new()),
                ..SideLabelHints::default()
            },
        );
        assert_eq!(empty.ours.display.as_deref(), Some("HEAD"));
    }

    #[test]
    fn has_no_base_for_a_merge_style_file_and_falls_back_to_hints_for_bare_markers() {
        let f = parse("<<<<<<<\na\n=======\nb\n>>>>>>>\n");
        assert_eq!(
            json_of(&side_labels(&f, &SideLabelHints::default())),
            json!({ "ours": { "kind": "none" }, "theirs": { "kind": "none" } })
        );
        assert_eq!(
            json_of(&side_labels(
                &f,
                &SideLabelHints {
                    ours_branch: Some("main".into()),
                    theirs_branch: Some("topic".into()),
                    paths: vec![],
                }
            )),
            json!({
                "ours": { "kind": "none", "display": "main" },
                "theirs": { "kind": "none", "display": "topic" },
            })
        );
    }

    #[test]
    fn takes_the_first_region_that_carries_each_label() {
        let f = parse(
            &("<<<<<<<\na\n|||||||\nb\n=======\nc\n>>>>>>>\n".to_owned()
                + &region(&Region {
                    ours: &["x"],
                    base: Some(&["y"]),
                    theirs: &["z"],
                    ours_label: Some("HEAD:p"),
                    base_label: Some("B"),
                    theirs_label: Some("T"),
                    ..Region::default()
                })),
        );
        let l = side_labels(
            &f,
            &SideLabelHints {
                paths: vec!["p".into()],
                ..SideLabelHints::default()
            },
        );
        assert_eq!(
            (l.ours.raw.as_deref(), l.ours.path.as_deref()),
            (Some("HEAD:p"), Some("p"))
        );
        assert_eq!(l.base.and_then(|b| b.raw).as_deref(), Some("B"));
        assert_eq!(l.theirs.raw.as_deref(), Some("T"));
    }

    #[test]
    fn labels_a_file_without_regions_as_unknown() {
        assert_eq!(
            json_of(&side_labels(&parse("x\n"), &SideLabelHints::default())),
            json!({ "ours": { "kind": "none" }, "theirs": { "kind": "none" } })
        );
    }
}
