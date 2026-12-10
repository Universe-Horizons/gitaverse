//! DTO mappers (Mapper pattern) of the productivity group, the port of `dto.ts`
//! (`productivityDto`): application records to the wire types of [`crate::schemas`].
//!
//! Texts that can carry user data from outside (error texts of partial results, URLs of hosted
//! items, warning and notification messages) go through [`redacted_text`], so credentials in
//! URLs or secret-looking values never reach a client. File contents, blame lines and terminal
//! output are the user's own data and travel verbatim.

use std::collections::BTreeMap;

use gitaverse_api::{JsonValue, MessageDto};
use gitaverse_application::{
    AuthorGroup, BulkProgress, BulkResult, CommandResult, DeliveredNotification, FolderRepo,
    FolderRepoKind, FolderRepoSummaries, FolderRepoSummary, FolderScan, InboxDetail, InboxItem,
    InboxResult, KeybindingConflictKind, KeybindingResolution, KeybindingSource, Profile,
    RecordedMessage, ResolvedKeybinding, ResolvedTheme, SearchHit, SyncResult, TerminalInfo,
    WarningDetail, WipRepo, WipReport, WorkingFile, Workspace, WorkspaceRepo, WrittenFile,
};
use gitaverse_domain::Signature;
use gitaverse_kernel::{AppError, DetailValue, Message, MessageParam, redact};
use gitaverse_ports::BlameHunk;
use serde::Serialize;
use serde_json::Value;

use crate::schemas::{
    AuthorGroupDto, BlameHunkDto, BlamePreviousDto, BulkItemDto, BulkResultDto, BulkSummaryDto,
    DeliveredNotificationDto, FileVersionDto, FolderRepoDto, FolderRepoFailureDto,
    FolderRepoSummariesDto, FolderRepoSummaryDto, FolderScanDto, IdentityDto, InboxCountsDto,
    InboxDetailDto, InboxFailureDto, InboxIssueDto, InboxItemBaseDto, InboxItemDto,
    InboxPullRequestDto, InboxResultDto, InboxSkippedDto, InboxWipDto, ItemErrorDto,
    KeybindingConflictDto, KeybindingConflictKindDto, KeybindingDto, KeybindingIssueDto,
    KeybindingResolutionDto, KeybindingSourceDto, LastCommitDto, ProfileDto, SearchHitDto,
    SignatureDto, SyncResultDto, SyncSkippedDto, TerminalExitDto, TerminalInfoDto, ThemeDto,
    UpstreamDto, WarningDto, WipFailureDto, WipRepoDto, WipReportDto, WipSkippedDto,
    WorkingFileDto, WorkspaceDto, WorkspaceRepoDto, WorkspacesBulkProgressPayload, WrittenFileDto,
    WrittenValueDto,
};

/// Redacts a string (registered secrets, URL credentials, authorization headers; TS
/// `redactedText`).
pub fn redacted_text(text: &str) -> String {
    redact(text).into_owned()
}

/// UTF-8 bytes of terminal text (TS `toBytes`). A Rust string is always well-formed, so the
/// TS replacement of lone surrogates happened when the text was decoded.
pub fn to_bytes(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

/// Text of client input bytes; invalid sequences become U+FFFD (TS `fromBytes`).
pub fn from_bytes(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The TS string of an enum serialised as a string (`"missing"`, `"fastForward"`).
fn wire_name<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(s)) => s,
        _ => String::new(),
    }
}

fn u64_of(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// A kernel message with its fallback and string parameters redacted.
pub(crate) fn message(m: &Message) -> MessageDto {
    let params = (!m.params.is_empty()).then(|| {
        m.params
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    MessageParam::Text(s) => Value::String(redacted_text(s)),
                    MessageParam::Number(n) => Value::from(*n),
                };
                ((*k).to_owned(), value)
            })
            .collect()
    });
    MessageDto {
        key: m.key.to_owned(),
        fallback: redacted_text(&m.fallback),
        params,
    }
}

/// A recorded (journal) message with its fallback and string parameters redacted.
fn recorded_message(m: &RecordedMessage) -> MessageDto {
    let params = m.params.as_ref().map(|p| {
        p.iter()
            .map(|(k, v)| {
                let value = match v {
                    Value::String(s) => Value::String(redacted_text(s)),
                    other => other.clone(),
                };
                (k.clone(), value)
            })
            .collect()
    });
    MessageDto {
        key: m.key.clone(),
        fallback: redacted_text(&m.fallback),
        params,
    }
}

/// The code and redacted message of an error of one item (TS `itemError`).
pub fn item_error(e: &AppError) -> ItemErrorDto {
    ItemErrorDto {
        code: e.code(),
        message: message(e.message()),
    }
}

fn signature(s: &Signature) -> SignatureDto {
    SignatureDto {
        name: s.name.clone(),
        email: s.email.clone(),
        time: s.time,
        offset_minutes: s.offset_minutes,
    }
}

/// A blame hunk; `with_lines: false` leaves the line texts out (TS `blameHunk`).
pub fn blame_hunk(h: &BlameHunk, with_lines: bool) -> BlameHunkDto {
    BlameHunkDto {
        oid: h.oid.to_string(),
        final_start: h.final_start,
        line_count: h.line_count,
        orig_start: h.orig_start,
        path: h.path.to_string(),
        author: signature(&h.author),
        committer: signature(&h.committer),
        summary: h.summary.clone(),
        previous: h.previous.as_ref().map(|p| BlamePreviousDto {
            oid: p.oid.to_string(),
            path: p.path.to_string(),
        }),
        boundary: h.boundary,
        lines: with_lines.then(|| h.lines.clone()),
    }
}

/// A search hit (TS `searchHit`).
pub fn search_hit(h: &SearchHit) -> SearchHitDto {
    SearchHitDto {
        kind: h.entry.kind,
        id: h.entry.id.clone(),
        label: h.entry.label.clone(),
        detail: h.entry.detail.clone(),
        repo_id: h.entry.repo.as_ref().map(ToString::to_string),
        score: h.score,
        ranges: h.ranges.iter().map(|&(a, b)| [a, b]).collect(),
    }
}

/// An author group (TS `authorGroup`).
pub fn author_group(g: &AuthorGroup) -> AuthorGroupDto {
    AuthorGroupDto {
        key: g.key.clone(),
        name: g.name.clone(),
        emails: g.emails.clone(),
        identities: g
            .identities
            .iter()
            .map(|i| IdentityDto {
                name: i.name.clone(),
                email: i.email.clone(),
            })
            .collect(),
        commits: g.commits,
        last_time: g.last_time,
        filter: g.filter.clone(),
    }
}

fn binding(b: &ResolvedKeybinding) -> KeybindingDto {
    KeybindingDto {
        chord: b.chord.clone(),
        command: b.command.clone(),
        when: b.when.clone(),
        args: b.args.clone().map(JsonValue::from),
        source: match b.source {
            KeybindingSource::Default => KeybindingSourceDto::Default,
            KeybindingSource::User => KeybindingSourceDto::User,
        },
    }
}

/// A keybinding resolution (TS `keybindings`).
pub fn keybindings(r: &KeybindingResolution) -> KeybindingResolutionDto {
    KeybindingResolutionDto {
        bindings: r.bindings.iter().map(binding).collect(),
        overridden: r.overridden.iter().map(binding).collect(),
        conflicts: r
            .conflicts
            .iter()
            .map(|c| KeybindingConflictDto {
                chord: c.chord.clone(),
                when: c.when.clone(),
                kind: match c.kind {
                    KeybindingConflictKind::Duplicate => KeybindingConflictKindDto::Duplicate,
                    KeybindingConflictKind::Prefix => KeybindingConflictKindDto::Prefix,
                },
                commands: c.commands.clone(),
                with: c.with.clone(),
            })
            .collect(),
        issues: r
            .issues
            .iter()
            .map(|i| KeybindingIssueDto {
                index: u64_of(i.index),
                reason: i.reason.clone(),
            })
            .collect(),
    }
}

/// A resolved theme (TS `theme`).
pub fn theme(t: &ResolvedTheme) -> ThemeDto {
    ThemeDto {
        id: t.id.clone(),
        name: t.name.clone(),
        base: wire_name(&t.base),
        builtin: t.builtin,
        colors: t.colors.clone(),
    }
}

/// A profile without its tabs: their number only (TS `profile`).
pub fn profile(p: &Profile) -> ProfileDto {
    ProfileDto {
        id: p.id.clone(),
        name: p.name.clone(),
        identity: p.identity.clone(),
        avatar: p.avatar.clone(),
        integrations: p.integrations.clone(),
        preferences: p
            .preferences
            .iter()
            .map(|(k, v)| (k.clone(), JsonValue::from(v.clone())))
            .collect(),
        tab_count: u64_of(p.tabs.len()),
        gitconfig_sync: p.gitconfig_sync,
        created_at: p.created_at,
        updated_at: p.updated_at,
    }
}

/// A repository of a workspace (TS `workspaceRepo`).
pub fn workspace_repo(r: &WorkspaceRepo) -> WorkspaceRepoDto {
    WorkspaceRepoDto {
        id: r.id.clone(),
        path: r.path.clone(),
        alias: r.alias.clone(),
        name: r.name.clone(),
        favourite: r.favourite,
        missing: r.missing,
    }
}

/// A workspace (TS `workspace`).
pub fn workspace(w: &Workspace) -> WorkspaceDto {
    WorkspaceDto {
        id: w.id.clone(),
        name: w.name.clone(),
        kind: w.kind,
        source: w.source.clone(),
        color: w.color.clone(),
        hidden: w.hidden,
        favourite: w.favourite,
        order: w.order,
        repos: w.repos.iter().map(workspace_repo).collect(),
        excluded: w.excluded.clone(),
        created_at: w.created_at,
        synced_at: w.synced_at,
    }
}

/// What a sync or import did (TS `syncResult`).
pub fn sync_result(r: &SyncResult) -> SyncResultDto {
    SyncResultDto {
        workspace: workspace(&r.workspace),
        created: r.created,
        added: u64_of(r.added),
        removed: u64_of(r.removed),
        skipped: r
            .skipped
            .iter()
            .map(|s| SyncSkippedDto {
                path: s.path.clone(),
                reason: wire_name(&s.reason),
            })
            .collect(),
        truncated: r.truncated,
    }
}

/// The result of a bulk run, failures redacted (TS `bulkResult`).
pub fn bulk_result(r: &BulkResult) -> BulkResultDto {
    BulkResultDto {
        action: r.action,
        workspace_id: r.workspace_id.clone(),
        items: r
            .items
            .iter()
            .map(|i| BulkItemDto {
                repo_id: i.repo_id.clone(),
                path: i.path.clone(),
                status: i.status,
                reason: i.reason.as_ref().map(wire_name),
                error: i.error.as_ref().map(item_error),
                outcome: i.outcome.as_ref().map(wire_name),
                updates: i.updates.map(u64_of),
                session_id: i.session_id.clone(),
                duration_ms: i.duration_ms,
            })
            .collect(),
        summary: BulkSummaryDto {
            ok: u64_of(r.summary.ok),
            failed: u64_of(r.summary.failed),
            skipped: u64_of(r.summary.skipped),
            cancelled: u64_of(r.summary.cancelled),
            conflicts: u64_of(r.summary.conflicts),
        },
        cancelled: r.cancelled,
    }
}

/// Progress of a bulk run (TS `bulkProgress`).
pub fn bulk_progress(p: &BulkProgress) -> WorkspacesBulkProgressPayload {
    WorkspacesBulkProgressPayload {
        action: p.action,
        workspace_id: p.workspace_id.clone(),
        repo_id: p.repo_id.clone(),
        path: p.path.clone(),
        state: p.state,
        status: p.status,
        done: u64_of(p.done),
        total: u64_of(p.total),
    }
}

/// A WIP row (TS `wipRepo`).
pub fn wip_repo(w: &WipRepo) -> WipRepoDto {
    WipRepoDto {
        repo_id: w.repo_id.clone(),
        path: w.path.clone(),
        name: w.name.clone(),
        head: w.head,
        branch: w.branch.clone(),
        upstream: w.upstream.map(|u| UpstreamDto {
            ahead: u.ahead,
            behind: u.behind,
        }),
        staged: u64_of(w.counts.staged),
        unstaged: u64_of(w.counts.unstaged),
        untracked: u64_of(w.counts.untracked),
        conflicted: u64_of(w.counts.conflicted),
        changed: u64_of(w.counts.changed),
        truncated: w.truncated,
        stash_count: w.stash_count,
        operation: w.operation,
        dirty: w.dirty,
    }
}

fn inbox_item(i: &InboxItem) -> InboxItemDto {
    let b = &i.base;
    InboxItemDto {
        base: InboxItemBaseDto {
            id: b.id.clone(),
            repo_id: b.repo_id.clone(),
            repo_path: b.repo_path.clone(),
            repo_name: b.repo_name.clone(),
            title: b.title.clone(),
            updated_at: b.updated_at,
            web_url: b.web_url.as_deref().map(redacted_text),
        },
        detail: match &i.detail {
            InboxDetail::Pr(pr) => InboxDetailDto::Pr(InboxPullRequestDto {
                number: pr.number,
                state: pr.state,
                draft: pr.draft,
                author: pr.author.clone(),
                head_branch: pr.head_branch.clone(),
                base_branch: pr.base_branch.clone(),
                review_state: pr.review_state,
                mergeable: pr.mergeable,
                labels: pr.labels.clone(),
            }),
            InboxDetail::Issue(issue) => InboxDetailDto::Issue(InboxIssueDto {
                number: issue.number,
                key: issue.key.clone(),
                state: issue.state,
                author: issue.author.clone(),
                labels: issue.labels.clone(),
                assignees: issue.assignees.clone(),
            }),
            InboxDetail::Wip(w) => InboxDetailDto::Wip(InboxWipDto {
                wip: wip_repo(&w.wip),
            }),
        },
    }
}

/// The inbox: URLs and failures redacted (TS `inbox`).
pub fn inbox(r: &InboxResult) -> InboxResultDto {
    InboxResultDto {
        items: r.items.iter().map(inbox_item).collect(),
        skipped: r
            .skipped
            .iter()
            .map(|s| InboxSkippedDto {
                repo_id: s.repo_id.clone(),
                path: s.path.clone(),
                source: s.source,
                reason: wire_name(&s.reason),
            })
            .collect(),
        failures: r
            .failures
            .iter()
            .map(|f| InboxFailureDto {
                repo_id: f.repo_id.clone(),
                path: f.path.clone(),
                source: f.source,
                error: item_error(&f.error),
            })
            .collect(),
        counts: InboxCountsDto {
            pr: u64_of(r.counts.pr),
            issue: u64_of(r.counts.issue),
            wip: u64_of(r.counts.wip),
        },
        truncated: r.truncated,
    }
}

/// The WIP report: failures redacted (TS `wipReport`).
pub fn wip_report(r: &WipReport) -> WipReportDto {
    WipReportDto {
        repos: r.repos.iter().map(wip_repo).collect(),
        skipped: r
            .skipped
            .iter()
            .map(|s| WipSkippedDto {
                repo_id: s.repo_id.clone(),
                path: s.path.clone(),
                reason: wire_name(&s.reason),
            })
            .collect(),
        failures: r
            .failures
            .iter()
            .map(|f| WipFailureDto {
                repo_id: f.repo_id.clone(),
                path: f.path.clone(),
                error: item_error(&f.error),
            })
            .collect(),
        examined: u64_of(r.examined),
    }
}

fn version(v: &gitaverse_application::FileVersion) -> FileVersionDto {
    FileVersionDto {
        mtime_ms: v.mtime_ms,
        size: v.size,
    }
}

/// A file read for editing (TS `workingFile`).
pub fn working_file(f: &WorkingFile) -> WorkingFileDto {
    WorkingFileDto {
        path: f.path.clone(),
        binary: f.binary,
        content: f.content.clone(),
        encoding: f.encoding,
        bom: f.bom,
        eol: f.eol,
        lossy: f.lossy,
        symlink: f.symlink,
        version: version(&f.version),
    }
}

fn warning_detail(d: &WarningDetail) -> JsonValue {
    match d {
        WarningDetail::Bool(b) => JsonValue::Bool(*b),
        WarningDetail::Number(n) => n.as_f64().map_or(JsonValue::Null, JsonValue::Number),
        WarningDetail::Text(s) => JsonValue::String(s.clone()),
    }
}

/// A save: the fingerprints and the index tree of `WrittenFile` are internal to undo (TS
/// `written`).
pub fn written(r: &CommandResult<WrittenFile>) -> WrittenFileDto {
    let v = &r.value;
    WrittenFileDto {
        op_id: r.op_id.clone(),
        value: WrittenValueDto {
            path: v.path.clone(),
            created: v.created,
            changed: v.changed,
            bytes: v.bytes,
            staged: v.staged,
            created_dirs: v.created_dirs.clone(),
            version: version(&v.version),
        },
        warnings: r
            .warnings
            .iter()
            .map(|w| WarningDto {
                code: w.code.clone(),
                message: recorded_message(&w.message),
                details: w.details.as_ref().map(|d| {
                    d.iter()
                        .map(|(k, v)| (k.clone(), warning_detail(v)))
                        .collect()
                }),
            })
            .collect(),
        journal_entry_id: r.journal_entry_id.clone(),
    }
}

/// A terminal (TS `terminalInfo`).
pub fn terminal_info(i: &TerminalInfo) -> TerminalInfoDto {
    TerminalInfoDto {
        id: i.id.as_str().to_owned(),
        repo_id: i.repo_id.to_string(),
        worktree: i.worktree.to_string(),
        cwd: i.cwd.to_string(),
        state: i.state,
        exit: i.exit.map(|e| TerminalExitDto {
            exit_code: e.exit_code,
            signal: e.signal,
        }),
        cols: i.cols,
        rows: i.rows,
        pid: i.pid,
        buffered_chars: u64_of(i.buffered_chars),
    }
}

/// A notification detail value as free-form JSON.
fn detail_value(d: &DetailValue) -> JsonValue {
    match d {
        DetailValue::Null => JsonValue::Null,
        DetailValue::Bool(b) => JsonValue::Bool(*b),
        #[expect(
            clippy::cast_precision_loss,
            reason = "JSON numbers are doubles, as in TS"
        )]
        DetailValue::Int(n) => JsonValue::Number(*n as f64),
        DetailValue::Text(s) => JsonValue::String(s.clone()),
        DetailValue::List(items) => JsonValue::Array(items.iter().map(detail_value).collect()),
        DetailValue::Map(map) => JsonValue::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), detail_value(v)))
                .collect(),
        ),
    }
}

/// A delivered notification (TS `delivered`).
pub fn delivered(n: &DeliveredNotification) -> DeliveredNotificationDto {
    let x = &n.notification;
    DeliveredNotificationDto {
        id: n.id,
        severity: x.severity,
        source: x.source.clone(),
        title: x.title.as_ref().map(message),
        message: message(&x.message),
        route: n.route,
        position: n.position,
        at: n.at,
        suppressed_repeats: n.suppressed_repeats,
        data: x.data.as_ref().map(|d| {
            d.iter()
                .map(|(k, v)| (k.clone(), detail_value(v)))
                .collect::<BTreeMap<_, _>>()
        }),
    }
}

/// A repository found below a folder (Rust addition, F-195).
pub fn folder_repo(r: &FolderRepo) -> FolderRepoDto {
    let (kind, main) = match &r.kind {
        FolderRepoKind::Repository => ("repository", None),
        FolderRepoKind::LinkedWorktree { main } => ("linkedWorktree", main.clone()),
        FolderRepoKind::Submodule => ("submodule", None),
        FolderRepoKind::Bare => ("bare", None),
    };
    FolderRepoDto {
        path: r.path.clone(),
        rel: r.rel.clone(),
        kind: kind.to_owned(),
        main,
        via_symlink: r.via_symlink,
        depth: r.depth,
    }
}

/// The result of a folder scan (Rust addition, F-195).
pub fn folder_scan(s: &FolderScan) -> FolderScanDto {
    FolderScanDto {
        root: s.root.clone(),
        repos: s.repos.iter().map(folder_repo).collect(),
        cut: s.cut.as_ref().map(wire_name),
        depth_limited: s.depth_limited,
        unreadable: s.unreadable,
        directories: s.directories,
    }
}

fn folder_repo_summary(r: &FolderRepoSummary) -> FolderRepoSummaryDto {
    FolderRepoSummaryDto {
        path: r.path.clone(),
        head: r.head,
        branch: r.branch.clone(),
        upstream: r.upstream.map(|u| UpstreamDto {
            ahead: u.ahead,
            behind: u.behind,
        }),
        staged: u64_of(r.counts.staged),
        unstaged: u64_of(r.counts.unstaged),
        untracked: u64_of(r.counts.untracked),
        conflicted: u64_of(r.counts.conflicted),
        changed: u64_of(r.counts.changed),
        dirty: r.dirty,
        operation: r.operation,
        truncated: r.truncated,
        last_commit: r.last_commit.as_ref().map(|c| LastCommitDto {
            oid: c.oid.clone(),
            summary: c.summary.clone(),
            author: c.author.clone(),
            time: c.time,
        }),
    }
}

/// The summaries of repositories in a folder; failures carry the redacted error (Rust
/// addition, F-195).
pub fn folder_summaries(r: &FolderRepoSummaries) -> FolderRepoSummariesDto {
    FolderRepoSummariesDto {
        repos: r.repos.iter().map(folder_repo_summary).collect(),
        failures: r
            .failures
            .iter()
            .map(|f| FolderRepoFailureDto {
                path: f.path.clone(),
                error: gitaverse_api::ErrorDto::from_app_error(&f.error),
            })
            .collect(),
    }
}
