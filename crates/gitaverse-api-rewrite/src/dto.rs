//! DTO mappers of the rewrite group (TS `rewriteDto`, Mapper pattern): application records to
//! the wire records at the crate root. Texts that can carry user data (warnings, branch and
//! commit labels, `merge-tree` messages) go through the kernel's `redact`, so credentials in
//! URLs or secret-looking values never reach a client. File contents (conflict regions, stage
//! texts) are the user's own data and travel verbatim: a merge editor must get back exactly the
//! bytes it was shown.

use std::collections::BTreeMap;

use gitaverse_api::MessageDto;
use gitaverse_application::{
    AbortResult, CherryPickResult, CommandResult, ConflictFileView, ConflictList, ConflictSummary,
    MergeAnalysis, OperationBanner, PlanCommitEntry, PlanEntry, RebasePlan, RebaseRange,
    ResolvedResult, RewriteOutcome, SequenceResult, Warning,
};
use gitaverse_domain::RepositoryOperationState;
use gitaverse_patch::{ConflictSegment, SideLabel, SideLabelKind};
use gitaverse_ports::{ConflictEntry, ConflictStages, MergePreview, StageContent, StageInfo};

use crate::dtos::{
    AbortResultDto, BannerActionsDto, BannerDto, CherryPickResultDto, CommandResultDto,
    ConflictEntryDto, ConflictFileViewDto, ConflictLabelsDto, ConflictSegmentDto,
    ConflictStagesDto, ConflictSummaryDto, ConflictsListResult, HeadDto, MergeAnalysisDto,
    MergeMessageDto, MergePreviewDto, OperationStateDto, PlanDto, ProgressDto, RefChangeDto,
    ResolvedResultDto, RewriteOutcomeDto, SequenceResultDto, SideLabelDto, SideLabelsDto, SidesDto,
    StageContentDto, StageInfoDto, StagedDto, TargetDto, WarningDto,
};
use crate::params::{PlanCommitDto, PlanEntryDto, RebaseRangeDto};

/// `text` with registered secrets, URL credentials and authorization headers masked (TS
/// `redactedText`).
pub fn redacted_text(text: &str) -> String {
    gitaverse_kernel::redact(text).into_owned()
}

/// A command warning, its fallback redacted.
pub fn warning(w: &Warning) -> WarningDto {
    WarningDto {
        code: w.code.clone(),
        message: MessageDto {
            key: w.message.key.clone(),
            fallback: redacted_text(&w.message.fallback),
            params: w
                .message
                .params
                .as_ref()
                .map(|p| p.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
        },
        details: w.details.as_ref().map(|d| {
            d.iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<BTreeMap<_, _>>()
        }),
    }
}

/// A command result with its value mapped by `map`.
pub fn command_result<V, W>(
    r: &CommandResult<V>,
    map: impl FnOnce(&V) -> W,
) -> CommandResultDto<W> {
    CommandResultDto {
        op_id: r.op_id.clone(),
        value: map(&r.value),
        warnings: r.warnings.iter().map(warning).collect(),
        journal_entry_id: r.journal_entry_id.clone(),
    }
}

/// The conflicted paths of a stopped command.
fn conflict_summaries(list: &[ConflictSummary]) -> Vec<ConflictSummaryDto> {
    list.iter()
        .map(|c| ConflictSummaryDto {
            path: c.path.clone(),
            kind: c.kind,
            entry_type: c.entry_type,
        })
        .collect()
}

/// How a merge, rebase, cherry-pick, fast-forward or squash merge ended.
pub fn outcome(o: &RewriteOutcome) -> RewriteOutcomeDto {
    RewriteOutcomeDto {
        status: o.status,
        reason: o.reason,
        operation: o.operation,
        conflicts: conflict_summaries(&o.conflicts),
        autostash: o.autostash,
        pre: HeadDto {
            ref_name: o.pre.ref_name.clone(),
            oid: o.pre.oid.clone(),
        },
        post: HeadDto {
            ref_name: o.post.ref_name.clone(),
            oid: o.post.oid.clone(),
        },
        target: TargetDto {
            ref_name: o.target.ref_name.clone(),
            before: o.target.before.clone(),
        },
        refs: o
            .refs
            .iter()
            .map(|r| RefChangeDto {
                ref_name: r.ref_name.clone(),
                before: r.before.clone(),
                after: r.after.clone(),
            })
            .collect(),
        index_before: o.index_before.clone(),
        staged: o.staged.as_ref().map(|s| StagedDto {
            index: s.index.clone(),
        }),
    }
}

/// The outcome of a cherry-pick with the number of commits picked.
pub fn cherry_pick_result(r: &CherryPickResult) -> CherryPickResultDto {
    CherryPickResultDto {
        outcome: outcome(&r.outcome),
        picked: r.picked,
    }
}

/// How `continue` or `skip` ended.
pub fn sequence_result(r: &SequenceResult) -> SequenceResultDto {
    SequenceResultDto {
        status: r.status,
        reason: r.reason,
        operation: r.operation,
        conflicts: conflict_summaries(&r.conflicts),
        head: r.head.clone(),
    }
}

/// What `abort` aborted.
pub fn abort_result(r: &AbortResult) -> AbortResultDto {
    AbortResultDto {
        aborted: r.aborted,
        head: r.head.clone(),
    }
}

/// The paths a resolution resolved and how many remain.
pub fn resolved_result(r: &ResolvedResult) -> ResolvedResultDto {
    ResolvedResultDto {
        paths: r.paths.clone(),
        remaining: r.remaining,
    }
}

/// The operation in progress (the rebased branch's name redacted).
pub fn operation_state(s: &RepositoryOperationState) -> OperationStateDto {
    match s {
        RepositoryOperationState::None => OperationStateDto::None,
        RepositoryOperationState::Bisect => OperationStateDto::Bisect,
        RepositoryOperationState::Merge { heads } => OperationStateDto::Merge {
            heads: heads.iter().map(ToString::to_string).collect(),
        },
        RepositoryOperationState::Rebase {
            interactive,
            onto,
            head_name,
            current,
            total,
        } => OperationStateDto::Rebase {
            interactive: *interactive,
            onto: onto.as_ref().map(ToString::to_string),
            head_name: head_name.as_ref().map(|h| redacted_text(h.as_str())),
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

fn stage_info(s: &StageInfo) -> StageInfoDto {
    StageInfoDto {
        mode: s.mode.clone(),
        oid: s.oid.to_string(),
    }
}

/// A conflicted path with its stages.
pub fn conflict_entry(e: &ConflictEntry) -> ConflictEntryDto {
    ConflictEntryDto {
        path: e.path.as_str().to_owned(),
        path_lossy: e.path_lossy,
        kind: e.kind,
        entry_type: e.entry_type,
        base: e.base.as_ref().map(stage_info),
        ours: e.ours.as_ref().map(stage_info),
        theirs: e.theirs.as_ref().map(stage_info),
    }
}

fn sides(ours: &str, theirs: &str) -> SidesDto {
    SidesDto {
        ours: redacted_text(ours),
        theirs: redacted_text(theirs),
    }
}

/// The in-progress banner (side names redacted).
pub fn banner(b: &OperationBanner) -> BannerDto {
    BannerDto {
        operation: operation_state(&b.operation),
        kind: b.kind,
        conflicts: b.conflicts.iter().map(conflict_entry).collect(),
        stopped_at: b.stopped_at.as_ref().map(ToString::to_string),
        progress: b.progress.map(|p| ProgressDto {
            current: p.current,
            total: p.total,
        }),
        remaining: b.remaining,
        sides: sides(&b.sides.ours, &b.sides.theirs),
        actions: BannerActionsDto {
            continue_operation: b.actions.continue_operation,
            skip: b.actions.skip,
            abort: b.actions.abort,
        },
    }
}

/// The conflicted paths and the side names.
pub fn conflict_list(l: &ConflictList) -> ConflictsListResult {
    ConflictsListResult {
        operation: operation_state(&l.operation),
        entries: l.entries.iter().map(conflict_entry).collect(),
        sides: sides(&l.sides.ours, &l.sides.theirs),
    }
}

/// The TS string of a side label kind.
fn label_kind(kind: SideLabelKind) -> &'static str {
    match kind {
        SideLabelKind::None => "none",
        SideLabelKind::Head => "head",
        SideLabelKind::Ref => "ref",
        SideLabelKind::Commit => "commit",
        SideLabelKind::ParentOf => "parent-of",
        SideLabelKind::Other => "other",
    }
}

fn label(l: &SideLabel) -> SideLabelDto {
    let red = |s: &Option<String>| s.as_deref().map(redacted_text);
    SideLabelDto {
        kind: label_kind(l.kind).to_owned(),
        raw: red(&l.raw),
        ref_name: red(&l.ref_name),
        commit: l.commit.clone(),
        subject: red(&l.subject),
        path: l.path.clone(),
        display: red(&l.display),
    }
}

/// A conflicted text file parsed into regions (contents verbatim, labels redacted).
pub fn conflict_file_view(v: &ConflictFileView) -> ConflictFileViewDto {
    let segments = v
        .file
        .segments()
        .iter()
        .map(|s| match s {
            ConflictSegment::Context(c) => ConflictSegmentDto::Context {
                start_line: c.start_line,
                text: c.text.clone(),
            },
            ConflictSegment::Conflict(c) => ConflictSegmentDto::Conflict {
                index: c.index,
                start_line: c.start_line,
                end_line: c.end_line,
                ours: c.ours.clone(),
                base: c.base.clone(),
                theirs: c.theirs.clone(),
                labels: ConflictLabelsDto {
                    ours: c.labels.ours.clone(),
                    base: c.labels.base.clone(),
                    theirs: c.labels.theirs.clone(),
                },
            },
        })
        .collect();
    ConflictFileViewDto {
        path: v.path.clone(),
        style: v.file.style(),
        marker_size: v.file.marker_size(),
        eol: v.file.eol(),
        segments,
        sides: SideLabelsDto {
            ours: label(&v.labels.ours),
            base: v.labels.base.as_ref().map(label),
            theirs: label(&v.labels.theirs),
        },
    }
}

/// UTF-8 text of `bytes`, or `None` for binary content (NUL or invalid UTF-8). A `truncated`
/// content may end inside a multi-byte character: that incomplete tail is dropped instead of
/// taking the whole text for binary (TS decodes in stream mode).
fn text_of(bytes: &[u8], truncated: bool) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        // `error_len() == None`: the input ends inside a character, which a cut can do.
        Err(e) if truncated && e.error_len().is_none() => bytes
            .get(..e.valid_up_to())
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::to_owned),
        // Not UTF-8: an expected input, shown as binary.
        Err(_) => None,
    }
}

fn stage_content(s: &StageContent) -> StageContentDto {
    StageContentDto {
        mode: s.mode.clone(),
        oid: s.oid.to_string(),
        size: s.size,
        truncated: s.truncated,
        text: if s.mode == "160000" {
            None
        } else {
            text_of(&s.bytes, s.truncated)
        },
    }
}

/// The stages of a conflicted path with their texts (`null` for binary content and
/// submodules).
pub fn conflict_stages(s: &ConflictStages) -> ConflictStagesDto {
    ConflictStagesDto {
        path: s.path.as_str().to_owned(),
        kind: s.kind,
        entry_type: s.entry_type,
        base: s.base.as_ref().map(stage_content),
        ours: s.ours.as_ref().map(stage_content),
        theirs: s.theirs.as_ref().map(stage_content),
    }
}

fn merge_preview(p: &MergePreview) -> MergePreviewDto {
    MergePreviewDto {
        tree: p.tree.to_string(),
        clean: p.clean,
        conflicts: p.conflicts.iter().map(conflict_entry).collect(),
        messages: p
            .messages
            .iter()
            .map(|m| MergeMessageDto {
                paths: m.paths.iter().map(|p| p.as_str().to_owned()).collect(),
                message_type: m.message_type.clone(),
                message: redacted_text(&m.message),
            })
            .collect(),
    }
}

/// What a merge would do, with the `merge-tree` preview.
pub fn merge_analysis(a: &MergeAnalysis) -> MergeAnalysisDto {
    MergeAnalysisDto {
        ours: a.ours.to_string(),
        theirs: a.theirs.to_string(),
        merge_base: a.merge_base.as_ref().map(ToString::to_string),
        up_to_date: a.up_to_date,
        fast_forward: a.fast_forward,
        preview: a.preview.as_ref().map(merge_preview),
    }
}

fn commit_dto(e: &PlanCommitEntry) -> PlanCommitDto {
    PlanCommitDto {
        oid: e.oid.clone(),
        subject: e.subject.clone(),
        message: e.message.clone(),
        fixup_message: e.fixup_message,
    }
}

/// The wire form of a plan entry.
pub fn plan_entry(e: &PlanEntry) -> PlanEntryDto {
    match e {
        PlanEntry::Pick(c) => PlanEntryDto::Pick(commit_dto(c)),
        PlanEntry::Reword(c) => PlanEntryDto::Reword(commit_dto(c)),
        PlanEntry::Edit(c) => PlanEntryDto::Edit(commit_dto(c)),
        PlanEntry::Squash(c) => PlanEntryDto::Squash(commit_dto(c)),
        PlanEntry::Fixup(c) => PlanEntryDto::Fixup(commit_dto(c)),
        PlanEntry::Drop(c) => PlanEntryDto::Drop(commit_dto(c)),
        PlanEntry::Exec { command } => PlanEntryDto::Exec {
            command: command.clone(),
        },
        PlanEntry::Break => PlanEntryDto::Break {},
        PlanEntry::Label { label } => PlanEntryDto::Label {
            label: label.clone(),
        },
        PlanEntry::Reset { label } => PlanEntryDto::Reset {
            label: label.clone(),
        },
        PlanEntry::Merge {
            heads,
            original,
            message,
        } => PlanEntryDto::Merge {
            heads: heads.clone(),
            original: original.clone(),
            message: message.clone(),
        },
        PlanEntry::UpdateRef { ref_name } => PlanEntryDto::UpdateRef {
            ref_name: ref_name.clone(),
        },
    }
}

fn commit_entry(c: &PlanCommitDto) -> PlanCommitEntry {
    PlanCommitEntry {
        oid: c.oid.clone(),
        subject: c.subject.clone(),
        message: c.message.clone(),
        fixup_message: c.fixup_message,
    }
}

/// The application plan entry of a wire entry (the inverse of [`plan_entry`]).
pub fn to_plan_entry(e: &PlanEntryDto) -> PlanEntry {
    match e {
        PlanEntryDto::Pick(c) => PlanEntry::Pick(commit_entry(c)),
        PlanEntryDto::Reword(c) => PlanEntry::Reword(commit_entry(c)),
        PlanEntryDto::Edit(c) => PlanEntry::Edit(commit_entry(c)),
        PlanEntryDto::Squash(c) => PlanEntry::Squash(commit_entry(c)),
        PlanEntryDto::Fixup(c) => PlanEntry::Fixup(commit_entry(c)),
        PlanEntryDto::Drop(c) => PlanEntry::Drop(commit_entry(c)),
        PlanEntryDto::Exec { command } => PlanEntry::Exec {
            command: command.clone(),
        },
        PlanEntryDto::Break {} => PlanEntry::Break,
        PlanEntryDto::Label { label } => PlanEntry::Label {
            label: label.clone(),
        },
        PlanEntryDto::Reset { label } => PlanEntry::Reset {
            label: label.clone(),
        },
        PlanEntryDto::Merge {
            heads,
            original,
            message,
        } => PlanEntry::Merge {
            heads: heads.clone(),
            original: original.clone(),
            message: message.clone(),
        },
        PlanEntryDto::UpdateRef { ref_name } => PlanEntry::UpdateRef {
            ref_name: ref_name.clone(),
        },
    }
}

/// The wire form of a range.
pub fn range(r: &RebaseRange) -> RebaseRangeDto {
    RebaseRangeDto {
        upstream: r.upstream.clone(),
        onto: r.onto.clone(),
        from: r.from.clone(),
        to: r.to.clone(),
        root: r.root,
    }
}

/// The application range of a wire range (the inverse of [`range`]).
pub fn to_range(r: &RebaseRangeDto) -> RebaseRange {
    RebaseRange {
        upstream: r.upstream.clone(),
        onto: r.onto.clone(),
        from: r.from.clone(),
        to: r.to.clone(),
        root: r.root,
    }
}

/// A plan: its entries, the git todo, the range and whether it is a plain rebase.
pub fn plan(p: &RebasePlan) -> PlanDto {
    PlanDto {
        entries: p.entries().iter().map(plan_entry).collect(),
        todo: p.to_todo(),
        range: p.range().map(range),
        plain: p.is_plain(),
    }
}
