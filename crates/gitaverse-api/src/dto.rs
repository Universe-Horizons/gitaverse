//! DTO mappers (DTO / Mapper pattern): domain and application values to their wire form. Port of
//! `packages/api/src/dto.ts` (the TS `dto` object; `dto.ref` is [`reference()`], a Rust keyword
//! otherwise).
//!
//! Mappers copy only the fields of the wire schema, so internal properties never leak; newtypes
//! fall away (DTO fields are plain strings); maps become lists; errors are redacted again and
//! lose their cause ([`error`]). Graph rows become binary columns ([`graph_rows`]);
//! [`graph_rows_from_dto`] decodes them.

use std::collections::BTreeMap;

use gitaverse_application::{
    AvatarRef, BlobView, CommitDetailsView, FileDiffView, GraphHandle, GraphRowsView, RefsView,
    RemoteRefGroup, RepoSummary,
};
use gitaverse_domain::{
    Blob, BlobInfo, Commit, CommitSummary, ConfigEntry, Diff, FileDiff, FileDiffSummary,
    FileHistoryEntry, HeadState, IntralinePair, Ref, RepositoryInfo, RepositoryOperationState,
    StashRef, StatusEntry, WorkingTreeStatus,
};
use gitaverse_graph::{
    Decoration, DecorationValue, EdgeKind, RowLabel, SyntheticRow, UNLOADED_ROW,
};
use gitaverse_kernel::{AppError, LogRecord};
use serde::{Deserialize, Serialize};

use crate::error_dto::ErrorDto;
use crate::json_safe::fields_to_json;
use crate::schemas::{
    AvatarRefDto, BlobDto, BlobInfoDto, BlobTextDto, CommitDetailsDto, CommitDto, CommitSummaryDto,
    ConfigEntryDto, DecorationDto, DecorationValueDto, DiffDto, FileDiffDto, FileDiffSummaryDto,
    FileHistoryEntryDto, GRAPH_EDGE_WORDS, GraphAuthorDto, GraphHandleDto, GraphRowsDto,
    HeadStateDto, IdentityDto, IntralinePairDto, LogRecordDto, OperationStateDto, RefDto,
    RefsCountsDto, RefsGenerationsDto, RefsViewDto, RemoteRefsDto, RepoSummaryDto,
    RepositoryInfoDto, RowLabelDto, RowLabelsDto, StashDto, StatusDto, StatusEntryDto,
    SyntheticEntryDto, SyntheticRowDto, UpstreamDto, WordSegmentDto,
};

fn strings<T: ToString>(items: &[T]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

fn opt_string<T: ToString>(item: Option<&T>) -> Option<String> {
    item.map(ToString::to_string)
}

fn u64_of(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// A commit.
pub fn commit(c: &Commit) -> CommitDto {
    CommitDto {
        oid: c.oid.to_string(),
        tree: c.tree.to_string(),
        parents: strings(&c.parents),
        author: c.author.clone(),
        committer: c.committer.clone(),
        subject: c.subject.clone(),
        body: c.body.clone(),
        signature: c.signature.clone(),
        trailers: c.trailers.clone(),
    }
}

/// A commit in a list.
pub fn commit_summary(c: &CommitSummary) -> CommitSummaryDto {
    CommitSummaryDto {
        oid: c.oid.to_string(),
        parents: strings(&c.parents),
        author: c.author.clone(),
        committed: c.committed,
        subject: c.subject.clone(),
    }
}

/// A ref (TS `dto.ref`).
pub fn reference(r: &Ref) -> RefDto {
    RefDto {
        name: r.name.to_string(),
        oid: r.oid.to_string(),
        object_type: r.object_type,
        peeled: opt_string(r.peeled.as_ref()),
        is_head: r.is_head,
        upstream: opt_string(r.upstream.as_ref()),
        upstream_remote: r.upstream_remote.clone(),
        track: r.track,
        worktree_path: r.worktree_path.clone(),
        annotation: r.annotation.clone(),
        ahead_behind_head: r.ahead_behind_head,
    }
}

/// A stash entry.
pub fn stash(s: &StashRef) -> StashDto {
    StashDto {
        index: s.index,
        oid: s.oid.to_string(),
        base_oid: s.base_oid.to_string(),
        index_oid: s.index_oid.to_string(),
        untracked_oid: opt_string(s.untracked_oid.as_ref()),
        message: s.message.clone(),
        time: s.time,
    }
}

/// Where HEAD points.
pub fn head(h: &HeadState) -> HeadStateDto {
    HeadStateDto {
        kind: h.kind,
        ref_name: opt_string(h.ref_name.as_ref()),
        oid: opt_string(h.oid.as_ref()),
    }
}

fn remote_group(g: &RemoteRefGroup) -> RemoteRefsDto {
    RemoteRefsDto {
        remote: g.remote.clone(),
        refs: g.refs.iter().map(reference).collect(),
    }
}

/// The refs view of the left panel.
pub fn refs_view(v: &RefsView) -> RefsViewDto {
    RefsViewDto {
        head: head(&v.head),
        local: v.local.iter().map(reference).collect(),
        remotes: v.remotes.iter().map(remote_group).collect(),
        tags: v.tags.iter().map(reference).collect(),
        stashes: v.stashes.iter().map(stash).collect(),
        counts: RefsCountsDto {
            local: u64_of(v.counts.local),
            remote: u64_of(v.counts.remote),
            tags: u64_of(v.counts.tags),
            stashes: u64_of(v.counts.stashes),
        },
        generations: RefsGenerationsDto {
            refs: v.generations.refs,
            head: v.generations.head,
            stash: v.generations.stash,
        },
    }
}

fn status_entry(e: &StatusEntry) -> StatusEntryDto {
    StatusEntryDto {
        path: e.path.to_string(),
        orig_path: opt_string(e.orig_path.as_ref()),
        index: e.index,
        worktree: e.worktree,
        submodule: e.submodule,
        modes: e.modes.clone(),
        conflict: e.conflict,
        path_lossy: e.path_lossy,
    }
}

/// An operation in progress.
pub fn operation(op: &RepositoryOperationState) -> OperationStateDto {
    match op {
        RepositoryOperationState::None => OperationStateDto::None,
        RepositoryOperationState::Bisect => OperationStateDto::Bisect,
        RepositoryOperationState::Merge { heads } => OperationStateDto::Merge {
            heads: strings(heads),
        },
        RepositoryOperationState::Rebase {
            interactive,
            onto,
            head_name,
            current,
            total,
        } => OperationStateDto::Rebase {
            interactive: *interactive,
            onto: opt_string(onto.as_ref()),
            head_name: opt_string(head_name.as_ref()),
            current: *current,
            total: *total,
        },
        RepositoryOperationState::CherryPick { head } => OperationStateDto::CherryPick {
            head: head.to_string(),
        },
        RepositoryOperationState::Revert { head } => OperationStateDto::Revert {
            head: head.to_string(),
        },
    }
}

/// The working tree status.
pub fn status(s: &WorkingTreeStatus) -> StatusDto {
    StatusDto {
        head: head(&s.head),
        upstream: s.upstream.as_ref().map(|u| UpstreamDto {
            ref_name: u.ref_name.to_string(),
            ahead: u.ahead,
            behind: u.behind,
        }),
        entries: s.entries.iter().map(status_entry).collect(),
        stash_count: s.stash_count,
        operation: operation(&s.operation),
        untracked_mode: s.untracked_mode,
        truncated: s.truncated,
    }
}

fn file_summary(f: &FileDiffSummary) -> FileDiffSummaryDto {
    FileDiffSummaryDto {
        path: f.path.to_string(),
        orig_path: opt_string(f.orig_path.as_ref()),
        status: f.status,
        similarity: f.similarity.map(u32::from),
        additions: f.additions,
        deletions: f.deletions,
        binary: f.binary,
        mode_old: f.mode_old.clone(),
        mode_new: f.mode_new.clone(),
        submodule: f.submodule,
    }
}

/// The files of a diff.
pub fn diff(d: &Diff) -> DiffDto {
    DiffDto {
        files: d.files.iter().map(file_summary).collect(),
        truncated: d.truncated,
    }
}

fn intraline(p: &IntralinePair) -> IntralinePairDto {
    IntralinePairDto {
        del_index: u64_of(p.del_index),
        add_index: u64_of(p.add_index),
        segments: p
            .segments
            .iter()
            .map(|s| WordSegmentDto {
                kind: s.kind,
                text: s.text.clone(),
            })
            .collect(),
        similarity: p.similarity,
    }
}

/// One file's diff (without word-level changes).
pub fn file_diff(f: &FileDiff) -> FileDiffDto {
    FileDiffDto {
        summary: file_summary(&f.summary),
        hunks: f.hunks.clone(),
        eol: f.eol,
        truncated: f.truncated,
        no_newline_at_eof: f.no_newline_at_eof,
        words: None,
    }
}

/// One file's diff with its word-level changes, when computed.
pub fn file_diff_view(v: &FileDiffView) -> FileDiffDto {
    FileDiffDto {
        words: v.words.as_ref().map(|w| w.iter().map(intraline).collect()),
        ..file_diff(&v.diff)
    }
}

/// Blob metadata.
pub fn blob_info(i: &BlobInfo) -> BlobInfoDto {
    i.clone()
}

/// A blob without decoded text.
pub fn blob(b: &Blob) -> BlobDto {
    BlobDto {
        oid: b.oid.to_string(),
        size: b.size,
        bytes: b.bytes.clone(),
        truncated: b.truncated,
        info: b.info.clone(),
        text: None,
    }
}

/// A blob with its decoded text, when it is text.
pub fn blob_view(v: &BlobView) -> BlobDto {
    BlobDto {
        text: v.text.as_ref().map(|t| BlobTextDto {
            encoding: t.encoding,
            eol: t.eol,
            content: t.content.clone(),
            lossy: t.lossy,
            bom: t.bom,
        }),
        ..blob(&v.blob)
    }
}

fn decoration(d: &Decoration) -> DecorationDto {
    DecorationDto {
        kind: d.kind.clone(),
        text: d.text.clone(),
        data: d.data.as_ref().map(|data| {
            data.iter()
                .map(|(k, v)| {
                    let v = match v {
                        DecorationValue::Text(s) => DecorationValueDto::Text(s.clone()),
                        DecorationValue::Number(n) => DecorationValueDto::Number(*n),
                        DecorationValue::Bool(b) => DecorationValueDto::Bool(*b),
                    };
                    (k.clone(), v)
                })
                .collect()
        }),
    }
}

/// A ref label of a graph row.
pub fn row_label(l: &RowLabel) -> RowLabelDto {
    RowLabelDto {
        kind: l.kind,
        ref_name: opt_string(l.ref_name.as_ref()),
        name: l.name.clone(),
        is_head: l.is_head,
        grouped: strings(&l.grouped),
        decorations: l.decorations.iter().map(decoration).collect(),
    }
}

/// A synthetic graph row.
pub fn synthetic_row(s: &SyntheticRow) -> SyntheticRowDto {
    match s {
        SyntheticRow::Stash(s) => SyntheticRowDto::Stash {
            id: s.id.clone(),
            index: s.index,
            oid: s.oid.to_string(),
            parent: s.parent.to_string(),
            message: s.message.clone(),
            time: s.time,
        },
        SyntheticRow::Wip(w) => SyntheticRowDto::Wip {
            id: w.id.clone(),
            worktree_path: w.worktree_path.to_string(),
            is_main: w.is_main,
            parent: opt_string(w.parent.as_ref()),
            branch: opt_string(w.branch.as_ref()),
            counts: w.counts,
            operation: w.operation.map(Into::into),
        },
    }
}

const fn edge_kind_code(kind: EdgeKind) -> u32 {
    match kind {
        EdgeKind::Parent => 0,
        EdgeKind::Merge => 1,
    }
}

/// The columnar form of a rows window (see [`GraphRowsDto`]).
#[expect(
    clippy::cast_precision_loss,
    reason = "times are Unix seconds, far below 2^53 (TS stores them in a Float64Array)"
)]
pub fn graph_rows(v: &GraphRowsView) -> GraphRowsDto {
    let n = v.rows.len();
    let edge_count: usize = v.rows.iter().map(|r| r.edges.len()).sum();
    let mut out = GraphRowsDto {
        from: u64_of(v.from),
        count: u64_of(n),
        oids: Vec::with_capacity(n),
        lanes: Vec::with_capacity(n),
        colors: Vec::with_capacity(n),
        author_ids: Vec::with_capacity(n),
        times: Vec::with_capacity(n),
        flags: Vec::with_capacity(n),
        subjects: Vec::with_capacity(n),
        edge_offsets: Vec::with_capacity(n + 1),
        edges: Vec::with_capacity(edge_count * GRAPH_EDGE_WORDS),
        labels: Vec::new(),
        synthetic: Vec::new(),
        authors: v
            .authors
            .iter()
            .map(|(id, who)| GraphAuthorDto {
                id: i64::from(*id),
                name: who.name.clone(),
                email: who.email.clone(),
            })
            .collect(),
    };
    let mut e: u32 = 0;
    for (i, r) in v.rows.iter().enumerate() {
        out.oids.push(r.oid.to_string());
        out.subjects.push(r.subject.clone());
        out.lanes.push(u32::from(r.lane));
        out.colors.push(u32::from(r.color));
        out.author_ids
            .push(i32::try_from(r.author_id).unwrap_or(-1));
        out.times.push(r.time as f64);
        out.flags.push(u8::from(r.is_merge));
        out.edge_offsets.push(e);
        for edge in &r.edges {
            out.edges.extend_from_slice(&[
                u32::from(edge.from_lane),
                u32::from(edge.to_lane),
                edge.to_row,
                edge_kind_code(edge.kind),
            ]);
            e += 1;
        }
        if !r.labels.is_empty() {
            out.labels.push(RowLabelsDto {
                row: u64_of(i),
                labels: r.labels.iter().map(row_label).collect(),
            });
        }
        if let Some(s) = &r.synthetic {
            out.synthetic.push(SyntheticEntryDto {
                row: u64_of(i),
                value: synthetic_row(s),
            });
        }
    }
    out.edge_offsets.push(e);
    out
}

/// A graph handle with the repository it belongs to.
pub fn graph_handle(h: &GraphHandle, repo_id: &str) -> GraphHandleDto {
    GraphHandleDto {
        id: h.id.clone(),
        repo_id: repo_id.to_owned(),
        refs_generation: h.refs_generation,
        total: u64_of(h.total),
        complete: h.complete,
        order: h.order,
        commit_graph: h.commit_graph,
    }
}

/// A commit with everything the details panel shows.
pub fn commit_details(v: &CommitDetailsView) -> CommitDetailsDto {
    CommitDetailsDto {
        commit: commit(&v.commit),
        parents: v.parents.iter().map(commit_summary).collect(),
        refs: v.refs.iter().map(reference).collect(),
        signature: v.signature.clone(),
        files: diff(&v.files),
        trailers: v.trailers.clone(),
        co_authors: v
            .co_authors
            .iter()
            .map(|i| IdentityDto {
                name: i.name.clone(),
                email: i.email.clone(),
            })
            .collect(),
    }
}

/// One entry of a file history.
pub fn file_history_entry(h: &FileHistoryEntry) -> FileHistoryEntryDto {
    FileHistoryEntryDto {
        commit: commit_summary(&h.commit),
        path: h.path.to_string(),
        previous_path: opt_string(h.previous_path.as_ref()),
        status: h.status,
    }
}

/// A configuration entry.
pub fn config_entry(c: &ConfigEntry) -> ConfigEntryDto {
    c.clone()
}

/// A repository; `id` replaces `info.id` (a session id with a worktree suffix).
pub fn repository(info: &RepositoryInfo, id: Option<&str>) -> RepositoryInfoDto {
    RepositoryInfoDto {
        id: id.map_or_else(|| info.id.to_string(), str::to_owned),
        worktree: opt_string(info.worktree.as_ref()),
        git_dir: info.git_dir.to_string(),
        common_dir: info.common_dir.to_string(),
        is_bare: info.is_bare,
        is_shallow: info.is_shallow,
        object_format: info.object_format,
    }
}

/// An open session.
pub fn repo_summary(s: &RepoSummary) -> RepoSummaryDto {
    RepoSummaryDto {
        id: s.id.to_string(),
        path: s.path.clone(),
        git_dir: s.git_dir.clone(),
        common_dir: s.common_dir.clone(),
        worktree_group: s.worktree_group.clone(),
        is_bare: s.is_bare,
        is_linked_worktree: s.is_linked_worktree,
        visibility: s.visibility,
        watching: s.watching,
        generations: None,
    }
}

/// An avatar.
pub fn avatar(a: &AvatarRef) -> AvatarRefDto {
    match a {
        AvatarRef::Initials { initials, color } => AvatarRefDto::Initials {
            initials: initials.clone(),
            color: *color,
        },
        AvatarRef::Image {
            url,
            provider,
            initials,
            color,
        } => AvatarRefDto::Image {
            url: url.clone(),
            provider: provider.clone(),
            initials: initials.clone(),
            color: *color,
        },
    }
}

/// A log record: fields redacted again and bounded (TS `toJsonObject`).
pub fn log_record(r: &LogRecord) -> LogRecordDto {
    LogRecordDto {
        level: r.level.into(),
        msg: r.msg.clone(),
        time: r
            .time
            .map(|t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX)),
        fields: fields_to_json(&r.fields),
    }
}

/// The wire form of an error: the only way an `AppError` crosses the boundary (TS
/// `dto.error`, see [`ErrorDto::from_app_error`]).
pub fn error(e: &AppError) -> ErrorDto {
    ErrorDto::from_app_error(e)
}

/// A decoded graph edge; `to_row` is `None` while the target commit is not loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphEdgeDto {
    /// Column it leaves from.
    pub from_lane: u32,
    /// Column it arrives at.
    pub to_lane: u32,
    /// View row it arrives at.
    pub to_row: Option<u32>,
    /// First-parent line or merge line.
    pub kind: EdgeKind,
}

/// One row of a [`GraphRowsDto`], decoded (hosts printing rows, tests).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphRowDto {
    /// View row.
    pub row: u64,
    /// Commit id.
    pub oid: String,
    /// Node column.
    pub lane: u32,
    /// Colour id.
    pub color: u32,
    /// Author id (-1 for synthetic rows).
    pub author_id: i32,
    /// The author, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<IdentityDto>,
    /// Unix seconds (written as JS writes numbers: `1700000000`, not `1700000000.0`).
    #[serde(with = "crate::wire::num")]
    pub time: f64,
    /// Subject.
    pub subject: String,
    /// A merge commit.
    pub is_merge: bool,
    /// Edges to later rows.
    pub edges: Vec<GraphEdgeDto>,
    /// Ref labels.
    pub labels: Vec<RowLabelDto>,
    /// The synthetic row shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthetic: Option<SyntheticRowDto>,
}

/// Decodes the columnar rows window into one value per row (TS `graphRowsFromDto`).
pub fn graph_rows_from_dto(d: &GraphRowsDto) -> Vec<GraphRowDto> {
    let labels: BTreeMap<u64, &Vec<RowLabelDto>> =
        d.labels.iter().map(|l| (l.row, &l.labels)).collect();
    let synthetic: BTreeMap<u64, &SyntheticRowDto> =
        d.synthetic.iter().map(|s| (s.row, &s.value)).collect();
    let authors: BTreeMap<i64, IdentityDto> = d
        .authors
        .iter()
        .map(|a| {
            (
                a.id,
                IdentityDto {
                    name: a.name.clone(),
                    email: a.email.clone(),
                },
            )
        })
        .collect();
    let count = usize::try_from(d.count).unwrap_or(0);
    let word = |at: usize| d.edges.get(at).copied().unwrap_or(0);
    (0..count)
        .map(|i| {
            let start = d.edge_offsets.get(i).copied().unwrap_or(0) as usize;
            let end = d.edge_offsets.get(i + 1).copied().unwrap_or(0) as usize;
            let edges = (start..end)
                .map(|e| {
                    let w = e * GRAPH_EDGE_WORDS;
                    let to_row = word(w + 2);
                    GraphEdgeDto {
                        from_lane: word(w),
                        to_lane: word(w + 1),
                        to_row: (to_row != UNLOADED_ROW).then_some(to_row),
                        kind: if word(w + 3) == 1 {
                            EdgeKind::Merge
                        } else {
                            EdgeKind::Parent
                        },
                    }
                })
                .collect();
            let row = u64_of(i);
            let author_id = d.author_ids.get(i).copied().unwrap_or(-1);
            GraphRowDto {
                row: d.from + row,
                oid: d.oids.get(i).cloned().unwrap_or_default(),
                lane: d.lanes.get(i).copied().unwrap_or(0),
                color: d.colors.get(i).copied().unwrap_or(0),
                author_id,
                author: authors.get(&i64::from(author_id)).cloned(),
                time: d.times.get(i).copied().unwrap_or(0.0),
                subject: d.subjects.get(i).cloned().unwrap_or_default(),
                is_merge: d.flags.get(i).copied().unwrap_or(0) & 1 == 1,
                edges,
                labels: labels.get(&row).map(|l| (*l).clone()).unwrap_or_default(),
                synthetic: synthetic.get(&row).map(|s| (*s).clone()),
            }
        })
        .collect()
}
