//! Strategy for `git for-each-ref` output with a configurable field list, with the `Ref`
//! records a parser must produce (port of `arb/for-each-ref.ts`). `ahead_behind_head` and
//! `annotation` are never part of the cheap pass.

use gitaverse_domain::{Oid, Ref, RefName, RefObjectType, RefTrack};
use proptest::prelude::*;

use super::primitives::{OidFormat, arb_oid, arb_ref_fragment, arb_ref_name};

/// Format atoms the strategy can render (git-for-each-ref(1) FIELD NAMES).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForEachRefField {
    /// `refname`.
    Refname,
    /// `objectname`.
    Objectname,
    /// `objecttype`.
    Objecttype,
    /// `*objectname`.
    PeeledObjectname,
    /// `HEAD`.
    Head,
    /// `upstream`.
    Upstream,
    /// `upstream:remotename`.
    UpstreamRemotename,
    /// `upstream:track`.
    UpstreamTrack,
    /// `worktreepath`.
    Worktreepath,
}

/// Every field, in the TypeScript order.
pub const FOR_EACH_REF_FIELDS: [ForEachRefField; 9] = [
    ForEachRefField::Refname,
    ForEachRefField::Objectname,
    ForEachRefField::Objecttype,
    ForEachRefField::PeeledObjectname,
    ForEachRefField::Head,
    ForEachRefField::Upstream,
    ForEachRefField::UpstreamRemotename,
    ForEachRefField::UpstreamTrack,
    ForEachRefField::Worktreepath,
];

impl ForEachRefField {
    /// The format atom (`refname`, `*objectname`, `upstream:track`, ...).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Refname => "refname",
            Self::Objectname => "objectname",
            Self::Objecttype => "objecttype",
            Self::PeeledObjectname => "*objectname",
            Self::Head => "HEAD",
            Self::Upstream => "upstream",
            Self::UpstreamRemotename => "upstream:remotename",
            Self::UpstreamTrack => "upstream:track",
            Self::Worktreepath => "worktreepath",
        }
    }
}

/// How records are framed: `--format=%(a)<field_sep>%(b)...` and git's newline after each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForEachRefSpec {
    /// The fields, in order.
    pub fields: Vec<ForEachRefField>,
    /// Separator between fields.
    pub field_sep: String,
    /// Terminator after each record (git always prints a newline).
    pub record_sep: String,
}

impl Default for ForEachRefSpec {
    /// Every field, NUL-separated, newline-terminated (TS `defaultForEachRefSpec`).
    fn default() -> Self {
        Self {
            fields: FOR_EACH_REF_FIELDS.to_vec(),
            field_sep: "\0".to_owned(),
            record_sep: "\n".to_owned(),
        }
    }
}

/// Generated output plus the expected refs in output order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForEachRefOutput {
    /// The bytes git would print.
    pub bytes: Vec<u8>,
    /// The framing.
    pub spec: ForEachRefSpec,
    /// What a parser must produce.
    pub refs: Vec<Ref>,
}

fn track_text(t: Option<&RefTrack>) -> String {
    let Some(t) = t else {
        return String::new();
    };
    if t.gone == Some(true) {
        return "[gone]".to_owned();
    }
    let mut parts = Vec::new();
    if t.ahead > 0 {
        parts.push(format!("ahead {}", t.ahead));
    }
    if t.behind > 0 {
        parts.push(format!("behind {}", t.behind));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("[{}]", parts.join(", "))
    }
}

fn object_type(t: RefObjectType) -> &'static str {
    match t {
        RefObjectType::Commit => "commit",
        RefObjectType::Tag => "tag",
        RefObjectType::Tree => "tree",
        RefObjectType::Blob => "blob",
    }
}

fn field(r: &Ref, f: ForEachRefField) -> String {
    match f {
        ForEachRefField::Refname => r.name.as_str().to_owned(),
        ForEachRefField::Objectname => r.oid.as_str().to_owned(),
        ForEachRefField::Objecttype => object_type(r.object_type).to_owned(),
        ForEachRefField::PeeledObjectname => r
            .peeled
            .as_ref()
            .map(|p| p.as_str().to_owned())
            .unwrap_or_default(),
        ForEachRefField::Head => if r.is_head { "*" } else { " " }.to_owned(),
        ForEachRefField::Upstream => r
            .upstream
            .as_ref()
            .map(|u| u.as_str().to_owned())
            .unwrap_or_default(),
        ForEachRefField::UpstreamRemotename => r.upstream_remote.clone().unwrap_or_default(),
        ForEachRefField::UpstreamTrack => track_text(r.track.as_ref()),
        ForEachRefField::Worktreepath => r.worktree_path.clone().unwrap_or_default(),
    }
}

/// Renders refs in the given framing.
pub fn render_for_each_ref(refs: &[Ref], spec: &ForEachRefSpec) -> Vec<u8> {
    let mut out = String::new();
    for r in refs {
        let values: Vec<String> = spec.fields.iter().map(|f| field(r, *f)).collect();
        out.push_str(&values.join(&spec.field_sep));
        out.push_str(&spec.record_sep);
    }
    out.into_bytes()
}

/// Keeps only what `spec` can express: fields not rendered are dropped from the expectation,
/// and a track with ahead = behind = 0 renders as empty (git prints nothing), so it is dropped.
fn expectation_of(r: &Ref, spec: &ForEachRefSpec) -> Ref {
    let has = |f: ForEachRefField| spec.fields.contains(&f);
    let track_shown =
        has(ForEachRefField::UpstreamTrack) && !track_text(r.track.as_ref()).is_empty();
    Ref {
        name: r.name.clone(),
        oid: r.oid.clone(),
        object_type: r.object_type,
        peeled: r
            .peeled
            .clone()
            .filter(|_| has(ForEachRefField::PeeledObjectname)),
        is_head: has(ForEachRefField::Head) && r.is_head,
        upstream: r
            .upstream
            .clone()
            .filter(|_| has(ForEachRefField::Upstream)),
        upstream_remote: r
            .upstream_remote
            .clone()
            .filter(|_| has(ForEachRefField::UpstreamRemotename)),
        track: r.track.filter(|_| track_shown),
        worktree_path: r
            .worktree_path
            .clone()
            .filter(|_| has(ForEachRefField::Worktreepath)),
        annotation: None,
        ahead_behind_head: None,
    }
}

const WORKTREES: &[&str] = &["/repo", "/work trees/wt 1", "C:\\Users\\dev\\wt"];

fn arb_ref() -> BoxedStrategy<Ref> {
    let track = prop_oneof![
        (0..=99u32, 0..=99u32).prop_map(|(ahead, behind)| RefTrack {
            ahead,
            behind,
            gone: None
        }),
        Just(RefTrack {
            ahead: 0,
            behind: 0,
            gone: Some(true)
        }),
    ];
    let upstream = prop::option::of((
        prop::sample::select(vec!["origin", "upstream"]),
        arb_ref_fragment(),
        track,
    ));
    (
        arb_ref_name(),
        arb_oid(OidFormat::Sha1),
        prop::option::of(arb_oid(OidFormat::Sha1)),
        upstream,
        prop::option::of(prop::sample::select(WORKTREES)),
    )
        .prop_map(|(name, oid, tag, upstream, worktree)| {
            let is_branch = name.as_str().starts_with("refs/heads/");
            let peeled: Option<Oid> = tag.filter(|_| name.as_str().starts_with("refs/tags/"));
            let upstream = upstream.filter(|_| is_branch);
            Ref {
                name,
                oid,
                object_type: if peeled.is_some() {
                    RefObjectType::Tag
                } else {
                    RefObjectType::Commit
                },
                peeled,
                is_head: false,
                upstream: upstream.as_ref().map(|(remote, branch, _)| {
                    RefName::parse(&format!("refs/remotes/{remote}/{branch}"))
                        .expect("a valid component under refs/remotes")
                }),
                upstream_remote: upstream.as_ref().map(|(remote, _, _)| (*remote).to_owned()),
                track: upstream.as_ref().map(|(_, _, track)| *track),
                worktree_path: worktree.filter(|_| is_branch).map(str::to_owned),
                annotation: None,
                ahead_behind_head: None,
            }
        })
        .boxed()
}

/// Outputs of up to `max_refs` refs (TS default 10; unique names, sorted by name as
/// `for-each-ref` sorts them), at most one of them HEAD, rendered with `spec`.
pub fn arb_for_each_ref_output(
    spec: ForEachRefSpec,
    max_refs: usize,
) -> BoxedStrategy<ForEachRefOutput> {
    (prop::collection::vec(arb_ref(), 0..=max_refs), any::<u32>())
        .prop_map(move |(refs, head_pick)| {
            let mut seen = std::collections::HashSet::new();
            let mut sorted: Vec<Ref> = refs
                .into_iter()
                .filter(|r| seen.insert(r.name.clone()))
                .collect();
            sorted.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
            let branches: Vec<usize> = sorted
                .iter()
                .enumerate()
                .filter(|(_, r)| r.name.as_str().starts_with("refs/heads/"))
                .map(|(i, _)| i)
                .collect();
            if !branches.is_empty() {
                let pick = usize::try_from(head_pick).unwrap_or(0) % branches.len();
                sorted[branches[pick]].is_head = true;
            }
            ForEachRefOutput {
                bytes: render_for_each_ref(&sorted, &spec),
                refs: sorted.iter().map(|r| expectation_of(r, &spec)).collect(),
                spec: spec.clone(),
            }
        })
        .boxed()
}
