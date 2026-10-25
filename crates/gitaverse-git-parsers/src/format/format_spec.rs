//! `FormatSpec` (Builder pattern): the one place that produces `--format` strings for the
//! parsers of this crate, so format and parser can never drift apart. Port of
//! `format/format-spec.ts`.
//!
//! Log-style records (graph, full commit, stash list, file history) are used with `-z`: every
//! record starts with the `RS` (0x1e) sentinel and consists of exactly `fields` NUL-terminated
//! fields. Parsers count fields and check the sentinel at every record start, so a field count
//! mismatch is a `ParseError` and can never silently shift fields between records.
//! `for-each-ref` records end with `%00%1e` (git adds `\n`), so `%(worktreepath)` may contain LF.

use serde::{Deserialize, Serialize};

use super::git_version::GitVersion;

/// The capability facts the formats depend on (a subset of ports' `GitCapabilities`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatCapabilities {
    /// The git version.
    pub version: GitVersion,
    /// `%(ahead-behind:<ref>)` in `for-each-ref` (git 2.41+).
    pub ahead_behind_format: bool,
}

/// A format string and the number of fields per record it produces.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RecordFormat {
    /// The `--format` value.
    pub format: String,
    /// Fields per record.
    pub fields: usize,
}

/// Expensive `for-each-ref` fields (same set as ports' `RefEnrichField`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RefEnrichName {
    /// The annotated tag's message and tagger.
    Annotation,
    /// Ahead/behind counts against HEAD.
    AheadBehindHead,
}

/// `for-each-ref` atoms understood by [`ForEachRefParser`](crate::ForEachRefParser).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ForEachRefAtom {
    /// `%(refname)`.
    #[serde(rename = "refname")]
    RefName,
    /// `%(objectname)`.
    #[serde(rename = "objectname")]
    ObjectName,
    /// `%(objecttype)`.
    #[serde(rename = "objecttype")]
    ObjectType,
    /// `%(*objectname)`: the peeled object of a tag.
    #[serde(rename = "*objectname")]
    PeeledObjectName,
    /// `%(HEAD)`: `*` for the checked-out branch.
    #[serde(rename = "HEAD")]
    Head,
    /// `%(upstream)`.
    #[serde(rename = "upstream")]
    Upstream,
    /// `%(upstream:remotename)`.
    #[serde(rename = "upstream:remotename")]
    UpstreamRemoteName,
    /// `%(upstream:track,nobracket)`.
    #[serde(rename = "upstream:track,nobracket")]
    UpstreamTrack,
    /// `%(worktreepath)`.
    #[serde(rename = "worktreepath")]
    WorktreePath,
    /// `%(taggername)`.
    #[serde(rename = "taggername")]
    TaggerName,
    /// `%(taggeremail)`.
    #[serde(rename = "taggeremail")]
    TaggerEmail,
    /// `%(taggerdate:raw)`.
    #[serde(rename = "taggerdate:raw")]
    TaggerDateRaw,
    /// `%(contents:subject)`.
    #[serde(rename = "contents:subject")]
    ContentsSubject,
    /// `%(contents:body)`.
    #[serde(rename = "contents:body")]
    ContentsBody,
    /// `%(ahead-behind:HEAD)` (git 2.41+).
    #[serde(rename = "ahead-behind:HEAD")]
    AheadBehindHead,
}

/// Every atom, in the order of the TypeScript `forEachRefAtoms` list.
pub const FOR_EACH_REF_ATOMS: [ForEachRefAtom; 15] = [
    ForEachRefAtom::RefName,
    ForEachRefAtom::ObjectName,
    ForEachRefAtom::ObjectType,
    ForEachRefAtom::PeeledObjectName,
    ForEachRefAtom::Head,
    ForEachRefAtom::Upstream,
    ForEachRefAtom::UpstreamRemoteName,
    ForEachRefAtom::UpstreamTrack,
    ForEachRefAtom::WorktreePath,
    ForEachRefAtom::TaggerName,
    ForEachRefAtom::TaggerEmail,
    ForEachRefAtom::TaggerDateRaw,
    ForEachRefAtom::ContentsSubject,
    ForEachRefAtom::ContentsBody,
    ForEachRefAtom::AheadBehindHead,
];

impl ForEachRefAtom {
    /// The atom's text inside `%(...)`, identical to the TypeScript string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RefName => "refname",
            Self::ObjectName => "objectname",
            Self::ObjectType => "objecttype",
            Self::PeeledObjectName => "*objectname",
            Self::Head => "HEAD",
            Self::Upstream => "upstream",
            Self::UpstreamRemoteName => "upstream:remotename",
            Self::UpstreamTrack => "upstream:track,nobracket",
            Self::WorktreePath => "worktreepath",
            Self::TaggerName => "taggername",
            Self::TaggerEmail => "taggeremail",
            Self::TaggerDateRaw => "taggerdate:raw",
            Self::ContentsSubject => "contents:subject",
            Self::ContentsBody => "contents:body",
            Self::AheadBehindHead => "ahead-behind:HEAD",
        }
    }

    /// The atom named `name` (the text inside `%(...)`), if it is one this crate understands.
    pub fn from_name(name: &str) -> Option<Self> {
        FOR_EACH_REF_ATOMS.into_iter().find(|a| a.as_str() == name)
    }
}

/// A `for-each-ref` format plus the atoms it requests, in order (pass them to the parser).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RefRecordFormat {
    /// The `--format` value.
    pub format: String,
    /// Fields per record (`atoms.len()`).
    pub fields: usize,
    /// The requested atoms, in order.
    pub atoms: Vec<ForEachRefAtom>,
}

const BASE_REF_ATOMS: [ForEachRefAtom; 9] = [
    ForEachRefAtom::RefName,
    ForEachRefAtom::ObjectName,
    ForEachRefAtom::ObjectType,
    ForEachRefAtom::PeeledObjectName,
    ForEachRefAtom::Head,
    ForEachRefAtom::Upstream,
    ForEachRefAtom::UpstreamRemoteName,
    ForEachRefAtom::UpstreamTrack,
    ForEachRefAtom::WorktreePath,
];

const ANNOTATION_ATOMS: [ForEachRefAtom; 5] = [
    ForEachRefAtom::TaggerName,
    ForEachRefAtom::TaggerEmail,
    ForEachRefAtom::TaggerDateRaw,
    ForEachRefAtom::ContentsSubject,
    ForEachRefAtom::ContentsBody,
];

/// Graph tier columns (architecture.md §7): `%H %P %at %aN %aE %s`.
const GRAPH_PLACEHOLDERS: [&str; 6] = ["%H", "%P", "%at", "%aN", "%aE", "%s"];

const COMMIT_PLACEHOLDERS: [&str; 13] = [
    "%H", "%T", "%P", "%aN", "%aE", "%at", "%aI", "%cN", "%cE", "%ct", "%cI", "%s", "%b",
];

/// `%G? %GS %GK` make git run gpg/ssh verification, so they are opt-in.
const SIGNATURE_PLACEHOLDERS: [&str; 3] = ["%G?", "%GS", "%GK"];

/// Stash entries (`git stash list -z --format=...`): selector, commit, parents, time, subject.
const STASH_PLACEHOLDERS: [&str; 5] = ["%gd", "%H", "%P", "%ct", "%gs"];

/// File history records, followed by `--name-status -z` entries.
const FILE_HISTORY_PLACEHOLDERS: [&str; 7] = ["%H", "%P", "%aN", "%aE", "%at", "%aI", "%s"];

/// Joins log placeholders into a sentinel-framed `-z` record.
fn log_record(placeholders: &[&str]) -> RecordFormat {
    RecordFormat {
        format: format!("%x1e{}", placeholders.join("%x00")),
        fields: placeholders.len(),
    }
}

/// The format builder: `--format` strings and field counts for every log-style parser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormatSpec;

impl FormatSpec {
    /// The record sentinel byte (ASCII RS) that starts every log record.
    pub const RS: u8 = 0x1e;

    /// `git log -z --format=<format>` for the graph tier, parsed by
    /// [`GraphRecordParser`](crate::GraphRecordParser). The same 6 fields for every supported git
    /// version (2.39+).
    pub fn graph(_caps: &FormatCapabilities) -> RecordFormat {
        log_record(&GRAPH_PLACEHOLDERS)
    }

    /// `git log -z --no-walk --format=<format>` / `git show -s -z --format=<format>` for full
    /// commit details, parsed by [`CommitRecordParser`](crate::CommitRecordParser) with the same
    /// `signatures` flag.
    pub fn commit_full(_caps: &FormatCapabilities, signatures: bool) -> RecordFormat {
        if signatures {
            let all: Vec<&str> = COMMIT_PLACEHOLDERS
                .iter()
                .chain(SIGNATURE_PLACEHOLDERS.iter())
                .copied()
                .collect();
            log_record(&all)
        } else {
            log_record(&COMMIT_PLACEHOLDERS)
        }
    }

    /// `git for-each-ref --format=<format>` for the cheap refs pass, plus the atoms of the
    /// requested enrichments (pass `atoms` to [`ForEachRefParser`](crate::ForEachRefParser)).
    /// `AheadBehindHead` adds `%(ahead-behind:HEAD)` only when the git version supports it
    /// (2.41+); otherwise the engine computes it with `rev-list`.
    pub fn for_each_ref(caps: &FormatCapabilities, enrich: &[RefEnrichName]) -> RefRecordFormat {
        let mut atoms = BASE_REF_ATOMS.to_vec();
        if enrich.contains(&RefEnrichName::Annotation) {
            atoms.extend(ANNOTATION_ATOMS);
        }
        // %(ahead-behind:) needs git 2.41.
        if enrich.contains(&RefEnrichName::AheadBehindHead) && caps.ahead_behind_format {
            atoms.push(ForEachRefAtom::AheadBehindHead);
        }
        let joined: Vec<String> = atoms.iter().map(|a| format!("%({})", a.as_str())).collect();
        RefRecordFormat {
            format: format!("{}%00%1e", joined.join("%00")),
            fields: atoms.len(),
            atoms,
        }
    }

    /// `git stash list -z --format=<format>`, parsed by
    /// [`StashListParser`](crate::StashListParser).
    pub fn stash_list() -> RecordFormat {
        log_record(&STASH_PLACEHOLDERS)
    }

    /// `git log -z --name-status --format=<format> [--follow] -- <path>`, parsed by
    /// [`FileHistoryParser`](crate::FileHistoryParser).
    pub fn file_history(_caps: &FormatCapabilities) -> RecordFormat {
        log_record(&FILE_HISTORY_PLACEHOLDERS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(minor: u32) -> FormatCapabilities {
        FormatCapabilities {
            version: GitVersion {
                major: 2,
                minor,
                patch: 0,
                raw: format!("2.{minor}.0"),
            },
            ahead_behind_format: minor >= 41,
        }
    }

    #[test]
    fn exposes_the_rs_sentinel() {
        assert_eq!(FormatSpec::RS, 0x1e);
    }

    #[test]
    fn builds_the_graph_format_rs_then_6_nul_separated_placeholders() {
        let f = FormatSpec::graph(&v(39));
        assert_eq!(
            f,
            RecordFormat {
                format: "%x1e%H%x00%P%x00%at%x00%aN%x00%aE%x00%s".into(),
                fields: 6
            }
        );
        assert_eq!(FormatSpec::graph(&v(45)), f);
    }

    #[test]
    fn builds_the_full_commit_format_with_opt_in_signature_fields() {
        let plain = FormatSpec::commit_full(&v(43), false);
        assert_eq!(plain.fields, 13);
        assert!(plain.format.starts_with("%x1e%H%x00%T%x00%P"));
        assert!(!plain.format.contains("%G?"));
        let signed = FormatSpec::commit_full(&v(43), true);
        assert_eq!(signed.fields, 16);
        assert!(signed.format.ends_with("%b%x00%G?%x00%GS%x00%GK"));
    }

    #[test]
    fn field_count_always_equals_the_number_of_placeholders() {
        for f in [
            FormatSpec::graph(&v(43)),
            FormatSpec::commit_full(&v(43), true),
            FormatSpec::commit_full(&v(43), false),
            FormatSpec::stash_list(),
            FormatSpec::file_history(&v(43)),
        ] {
            assert!(f.format.starts_with("%x1e"));
            assert_eq!(f.format.split("%x00").count(), f.fields);
        }
    }

    #[test]
    fn builds_stash_and_file_history_formats() {
        assert_eq!(
            FormatSpec::stash_list(),
            RecordFormat {
                format: "%x1e%gd%x00%H%x00%P%x00%ct%x00%gs".into(),
                fields: 5
            }
        );
        assert_eq!(FormatSpec::file_history(&v(39)).fields, 7);
    }

    #[test]
    fn builds_the_cheap_for_each_ref_format_terminated_by_nul_rs() {
        let f = FormatSpec::for_each_ref(&v(43), &[]);
        let names: Vec<_> = f.atoms.iter().map(|a| a.as_str()).collect();
        assert_eq!(
            names,
            [
                "refname",
                "objectname",
                "objecttype",
                "*objectname",
                "HEAD",
                "upstream",
                "upstream:remotename",
                "upstream:track,nobracket",
                "worktreepath",
            ]
        );
        assert_eq!(f.fields, 9);
        let joined: Vec<_> = names.iter().map(|a| format!("%({a})")).collect();
        assert_eq!(f.format, format!("{}%00%1e", joined.join("%00")));
    }

    #[test]
    fn adds_annotation_atoms_and_ahead_behind_head_only_when_supported() {
        let both = FormatSpec::for_each_ref(
            &v(41),
            &[RefEnrichName::Annotation, RefEnrichName::AheadBehindHead],
        );
        let tail: Vec<_> = both.atoms[9..].iter().map(|a| a.as_str()).collect();
        assert_eq!(
            tail,
            [
                "taggername",
                "taggeremail",
                "taggerdate:raw",
                "contents:subject",
                "contents:body",
                "ahead-behind:HEAD",
            ]
        );
        assert_eq!(both.fields, 15);
        let old = FormatSpec::for_each_ref(&v(40), &[RefEnrichName::AheadBehindHead]);
        assert!(!old.atoms.contains(&ForEachRefAtom::AheadBehindHead));
        assert_eq!(FormatSpec::for_each_ref(&v(43), &[]).fields, 9);
        for a in &both.atoms {
            assert!(FOR_EACH_REF_ATOMS.contains(a));
            assert_eq!(ForEachRefAtom::from_name(a.as_str()), Some(*a));
            assert_eq!(serde_json::to_value(a).unwrap(), a.as_str());
        }
    }
}
