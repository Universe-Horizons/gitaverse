//! Port of `src/dto.test.ts`: DTO mappers (shapes, optional members, redaction, binary stage
//! content, schema conformance). TS checked conformance with the zod result schema; here every
//! DTO is written to JSON and read back into its wire type unchanged.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test code"
)]

mod support;

use std::collections::BTreeMap;

use gitaverse_api_rewrite::dto::{self, redacted_text};
use gitaverse_api_rewrite::{
    BannerDto, CommandResultDto, ConflictFileViewDto, ConflictSegmentDto, ConflictStagesDto,
    MergeAnalysisDto, OperationChangedPayload, PlanDto, RewriteOutcomeDto,
};
use gitaverse_application::{
    AbortResult, CherryPickResult, CommandResult, ConflictFileView, ConflictSummary, MergeAnalysis,
    OperationBanner, OperationKind, PlanCommit, PlanEntry, RebasePlan, RebaseRange,
    RecordedMessage, ResolvedResult, RewriteOperation, RewriteOutcome, RewriteStatus,
    SequenceResult, SequenceStatus, StagedIndex, Warning, WarningDetail,
};
use gitaverse_domain::{ConflictKind, Oid, RefName, RepoRelativePath, RepositoryOperationState};
use gitaverse_kernel::Secret;
use gitaverse_patch::{
    ParseConflictsOptions, SideLabel, SideLabelKind, SideLabels, parse_conflicts,
};
use gitaverse_ports::{
    AutostashOutcome, ConflictEntryType, ConflictStages, MergeMessage, MergePreview, StageContent,
    StopReason,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use support::fake_services::{no_banner, rebase_banner, sample_conflict, sample_outcome};
use support::oid;

fn to_json<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap()
}

/// The DTO survives its wire JSON unchanged (TS: conforms to the result schema).
fn conforms<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(v: &T) {
    let back: T = serde_json::from_value(to_json(v)).unwrap();
    assert_eq!(&back, v);
}

fn full_oid(c: char) -> Oid {
    Oid::parse(&oid(c)).unwrap()
}

// --- redactedText -----------------------------------------------------------------------------

#[test]
fn masks_url_credentials_and_registered_secrets() {
    assert!(!redacted_text("see https://me:hunter2pass@h.test/r.git now").contains("hunter2pass"));
    let _secret = Secret::new("very-fake-token-123");
    assert!(!redacted_text("x very-fake-token-123 y").contains("very-fake-token-123"));
    assert_eq!(redacted_text("plain text"), "plain text");
}

// --- banner -----------------------------------------------------------------------------------

#[test]
fn maps_a_rebase_banner_and_conforms_to_the_event_schema() {
    let dto = dto::banner(&rebase_banner());
    let v = to_json(&dto);
    assert_eq!(v["kind"], "rebase");
    assert_eq!(
        v["operation"],
        json!({ "kind": "rebase", "interactive": true, "current": 1, "total": 3 })
    );
    assert_eq!(v["progress"], json!({ "current": 1, "total": 3 }));
    assert_eq!(v["remaining"], 2);
    assert_eq!(v["stoppedAt"], oid('d'));
    assert_eq!(v["sides"], json!({ "ours": "main", "theirs": "topic" }));
    assert_eq!(
        v["actions"],
        json!({ "continue": false, "skip": true, "abort": true })
    );
    assert_eq!(v["conflicts"][0]["path"], "a.txt");
    assert_eq!(v["conflicts"][0]["kind"], "bothModified");
    assert_eq!(v["conflicts"][0]["type"], "file");
    conforms(&OperationChangedPayload {
        repo_id: "r-1".into(),
        banner: dto,
    });
}

#[test]
fn omits_absent_members_and_maps_every_operation_kind() {
    assert_eq!(
        to_json(&dto::banner(&no_banner())),
        json!({
            "operation": { "kind": "none" },
            "kind": "none",
            "conflicts": [],
            "sides": { "ours": "main", "theirs": "" },
            "actions": { "continue": false, "skip": false, "abort": false },
        })
    );
    let ops = [
        (RepositoryOperationState::None, json!({ "kind": "none" })),
        (
            RepositoryOperationState::Merge {
                heads: vec![full_oid('b')],
            },
            json!({ "kind": "merge", "heads": [oid('b')] }),
        ),
        (
            RepositoryOperationState::Rebase {
                interactive: false,
                onto: None,
                head_name: None,
                current: None,
                total: None,
            },
            json!({ "kind": "rebase", "interactive": false }),
        ),
        (
            RepositoryOperationState::CherryPick {
                head: full_oid('c'),
            },
            json!({ "kind": "cherryPick", "head": oid('c') }),
        ),
        (
            RepositoryOperationState::Revert {
                head: full_oid('d'),
            },
            json!({ "kind": "revert", "head": oid('d') }),
        ),
        (
            RepositoryOperationState::Bisect,
            json!({ "kind": "bisect" }),
        ),
    ];
    for (operation, expected) in ops {
        let banner = OperationBanner {
            kind: RewriteOperation::of(&operation),
            operation,
            ..no_banner()
        };
        let dto = dto::banner(&banner);
        assert_eq!(to_json(&dto.operation), expected);
        conforms(&OperationChangedPayload {
            repo_id: "r".into(),
            banner: dto,
        });
    }
}

#[test]
fn redacts_branch_names_that_carry_credentials() {
    let mut banner = no_banner();
    banner.sides.ours = "https://u:topsecretpw@h.test/x".into();
    banner.sides.theirs = "t".into();
    let dto = dto::banner(&banner);
    assert!(!serde_json::to_string(&dto).unwrap().contains("topsecretpw"));
    // Rust addition: the rebased branch name goes through redaction (unchanged when clean).
    let mut rebase = no_banner();
    rebase.operation = RepositoryOperationState::Rebase {
        interactive: true,
        onto: None,
        head_name: Some(RefName::parse("refs/heads/main").unwrap()),
        current: None,
        total: None,
    };
    let v = to_json(&dto::banner(&rebase));
    assert_eq!(v["operation"]["headName"], "refs/heads/main");
}

// --- command results --------------------------------------------------------------------------

#[test]
fn maps_the_outcome_and_keeps_the_journal_entry_id_and_warnings() {
    let mut params = serde_json::Map::new();
    params.insert("n".into(), json!(1));
    let r = CommandResult {
        op_id: "op-9".into(),
        value: sample_outcome(),
        warnings: vec![Warning {
            code: "published".into(),
            message: RecordedMessage {
                key: "k".into(),
                fallback: "pushed to https://u:pw12345@h.test/x".into(),
                params: Some(params),
            },
            details: Some(BTreeMap::from([(
                "n".to_owned(),
                WarningDetail::Number(1.into()),
            )])),
        }],
        journal_entry_id: Some("j-7".into()),
    };
    let dto = dto::command_result(&r, dto::outcome);
    assert_eq!(dto.op_id, "op-9");
    assert_eq!(dto.journal_entry_id.as_deref(), Some("j-7"));
    assert!(
        !serde_json::to_string(&dto.warnings)
            .unwrap()
            .contains("pw12345")
    );
    assert_eq!(to_json(&dto.warnings[0].message.params), json!({ "n": 1 }));
    conforms::<CommandResultDto<RewriteOutcomeDto>>(&dto);
}

#[test]
fn stopped_outcomes_carry_reason_operation_conflicts_autostash_and_staged() {
    let dto = dto::outcome(&RewriteOutcome {
        status: RewriteStatus::Stopped,
        reason: Some(StopReason::Conflicts),
        operation: Some(RewriteOperation::Rebase),
        conflicts: vec![ConflictSummary {
            path: "a.txt".into(),
            kind: ConflictKind::BothAdded,
            entry_type: ConflictEntryType::File,
        }],
        autostash: Some(AutostashOutcome::Conflicted),
        staged: Some(StagedIndex { index: None }),
        index_before: None,
        ..sample_outcome()
    });
    let v = to_json(&dto);
    assert_eq!(v["reason"], "conflicts");
    assert_eq!(v["operation"], "rebase");
    assert_eq!(
        v["conflicts"],
        json!([{ "path": "a.txt", "kind": "bothAdded", "type": "file" }])
    );
    assert_eq!(v["autostash"], "conflicted");
    assert_eq!(v["staged"], json!({ "index": null }));
    assert_eq!(v["indexBefore"], Value::Null);
    conforms(&dto);
}

#[test]
fn maps_the_cherry_pick_sequence_abort_and_resolved_results() {
    let picked = dto::cherry_pick_result(&CherryPickResult {
        outcome: sample_outcome(),
        picked: 3,
    });
    assert_eq!(picked.picked, 3);
    assert_eq!(to_json(&picked)["picked"], 3);
    assert_eq!(to_json(&picked)["status"], "completed");
    assert_eq!(
        to_json(&dto::sequence_result(&SequenceResult {
            status: SequenceStatus::Stopped,
            reason: Some(StopReason::Edit),
            operation: Some(RewriteOperation::Rebase),
            conflicts: Vec::new(),
            head: None,
        })),
        json!({
            "status": "stopped",
            "reason": "edit",
            "operation": "rebase",
            "conflicts": [],
            "head": null,
        })
    );
    assert_eq!(
        to_json(&dto::abort_result(&AbortResult {
            aborted: OperationKind::Merge,
            head: Some(oid('a')),
        })),
        json!({ "aborted": "merge", "head": oid('a') })
    );
    assert_eq!(
        to_json(&dto::resolved_result(&ResolvedResult {
            paths: vec!["a".into()],
            remaining: 2,
        })),
        json!({ "paths": ["a"], "remaining": 2 })
    );
}

// --- conflicts --------------------------------------------------------------------------------

fn stage_of(bytes: &[u8], mode: &str) -> StageContent {
    StageContent {
        mode: mode.into(),
        oid: full_oid('9'),
        size: bytes.len() as u64,
        bytes: bytes.to_vec(),
        truncated: false,
    }
}

fn stages(ours: Option<StageContent>, theirs: Option<StageContent>) -> ConflictStages {
    ConflictStages {
        path: sample_conflict().path,
        kind: ConflictKind::BothModified,
        entry_type: ConflictEntryType::File,
        base: None,
        ours,
        theirs,
    }
}

#[test]
fn stage_text_is_utf8_or_null_for_binary_invalid_utf8_and_submodules() {
    let mut s = stages(
        Some(stage_of(&[0x61, 0x00, 0x62], "100644")),
        Some(stage_of(&[0xff, 0xfe, 0x41], "100644")),
    );
    s.base = Some(stage_of("ünï\r\ncode\n".as_bytes(), "100644"));
    let dto = dto::conflict_stages(&s);
    assert_eq!(
        dto.base.as_ref().unwrap().text.as_deref(),
        Some("ünï\r\ncode\n")
    );
    assert_eq!(dto.ours.as_ref().unwrap().text, None);
    assert_eq!(dto.theirs.as_ref().unwrap().text, None);
    let mut sub = s.clone();
    sub.entry_type = ConflictEntryType::Submodule;
    sub.base = Some(stage_of(b"Subproject commit abc", "160000"));
    assert_eq!(dto::conflict_stages(&sub).base.unwrap().text, None);
    conforms::<ConflictStagesDto>(&dto);
}

#[test]
fn truncated_stages_keep_the_flag_and_an_empty_stage_has_empty_text() {
    let mut ours = stage_of(&[], "100644");
    ours.truncated = true;
    let mut s = stages(Some(ours), None);
    s.kind = ConflictKind::BothAdded;
    let dto = dto::conflict_stages(&s);
    let ours = dto.ours.as_ref().unwrap();
    assert_eq!(ours.text.as_deref(), Some(""));
    assert_eq!(ours.size, 0);
    assert!(ours.truncated);
    assert!(dto.base.is_none());
}

#[test]
fn a_truncated_stage_cut_inside_a_multi_byte_character_is_text_not_binary() {
    let full = "añb".as_bytes();
    let cut = &full[..2]; // 'a' and the first byte of 'ñ'
    let mut ours = stage_of(cut, "100644");
    ours.size = full.len() as u64;
    ours.truncated = true;
    let truncated = dto::conflict_stages(&stages(Some(ours), Some(stage_of(cut, "100644"))));
    assert_eq!(truncated.ours.unwrap().text.as_deref(), Some("a"));
    // the same bytes, complete, are not valid UTF-8
    assert_eq!(truncated.theirs.unwrap().text, None);
    // invalid bytes before the cut are still binary
    let mut bad = stage_of(&[0x61, 0xff, 0x62, 0xc3], "100644");
    bad.truncated = true;
    let invalid = dto::conflict_stages(&stages(Some(bad), None));
    assert_eq!(invalid.ours.unwrap().text, None);
}

#[test]
fn a_parsed_conflicted_file_keeps_its_text_byte_for_byte_crlf_included() {
    let text = "top\r\n<<<<<<< HEAD\r\nours\r\n=======\r\ntheirs\r\n>>>>>>> topic\r\nend\r\n";
    let file = parse_conflicts(text, None, ParseConflictsOptions::default()).unwrap();
    let label = |kind, raw: &str, display: Option<&str>| SideLabel {
        kind,
        raw: Some(raw.into()),
        ref_name: Some(raw.into()),
        commit: None,
        subject: None,
        path: None,
        display: display.map(Into::into),
    };
    let dto = dto::conflict_file_view(&ConflictFileView {
        path: "a.txt".into(),
        file,
        labels: SideLabels {
            ours: label(SideLabelKind::Head, "HEAD", Some("main")),
            base: None,
            theirs: label(SideLabelKind::Ref, "topic", None),
        },
    });
    let v = to_json(&dto);
    assert_eq!(v["eol"], "crlf");
    assert_eq!(v["style"], "merge");
    let rebuilt: String = dto
        .segments
        .iter()
        .map(|x| match x {
            ConflictSegmentDto::Context { text, .. } => text.clone(),
            ConflictSegmentDto::Conflict { ours, theirs, .. } => {
                format!("<<<<<<< HEAD\r\n{ours}=======\r\n{theirs}>>>>>>> topic\r\n")
            }
        })
        .collect();
    assert_eq!(rebuilt, text);
    assert_eq!(
        dto.segments
            .iter()
            .filter(|x| matches!(x, ConflictSegmentDto::Conflict { .. }))
            .count(),
        1
    );
    conforms::<ConflictFileViewDto>(&dto);
}

#[test]
fn the_merge_analysis_maps_a_preview_with_messages() {
    let dto = dto::merge_analysis(&MergeAnalysis {
        ours: full_oid('a'),
        theirs: full_oid('b'),
        merge_base: None,
        up_to_date: false,
        fast_forward: false,
        preview: Some(MergePreview {
            tree: full_oid('e'),
            clean: false,
            conflicts: vec![sample_conflict()],
            messages: vec![MergeMessage {
                paths: vec![RepoRelativePath::parse("a.txt").unwrap()],
                message_type: "CONFLICT".into(),
                message: "both modified".into(),
            }],
        }),
    });
    assert_eq!(dto.merge_base, None);
    assert_eq!(to_json(&dto)["mergeBase"], Value::Null);
    assert_eq!(
        to_json(&dto.preview.as_ref().unwrap().messages[0]),
        json!({ "paths": ["a.txt"], "type": "CONFLICT", "message": "both modified" })
    );
    conforms::<MergeAnalysisDto>(&dto);
}

// --- plans ------------------------------------------------------------------------------------

#[test]
fn a_plan_maps_to_entries_todo_range_and_the_plain_flag() {
    let plain = RebasePlan::from_commits(
        &[PlanCommit::new(oid('1'), Some("one".into()))],
        Some(RebaseRange::upstream("main")),
    );
    let dto = dto::plan(&plain);
    let v = to_json(&dto);
    assert_eq!(v["plain"], true);
    assert_eq!(v["range"], json!({ "upstream": "main" }));
    assert_eq!(
        v["entries"],
        json!([{ "action": "pick", "oid": oid('1'), "subject": "one" }])
    );
    assert_eq!(dto.todo, format!("pick {} one\n", oid('1')));
    let edited = plain.reword(0, "new message\nbody").unwrap();
    let d2 = dto::plan(&edited);
    assert!(!d2.plain);
    let e0 = to_json(&d2.entries[0]);
    assert_eq!(e0["action"], "reword");
    assert_eq!(e0["message"], "new message\nbody");
    conforms::<PlanDto>(&d2);
}

#[test]
fn maps_every_entry_kind() {
    let entries = [
        json!({ "action": "pick", "oid": oid('1') }),
        json!({ "action": "fixup", "oid": oid('2'), "fixupMessage": "use" }),
        json!({ "action": "exec", "command": "make" }),
        json!({ "action": "break" }),
        json!({ "action": "label", "label": "x" }),
        json!({ "action": "reset", "label": "x" }),
        json!({ "action": "merge", "heads": ["x"], "original": oid('3'), "message": "m" }),
        json!({ "action": "update-ref", "ref": "refs/heads/x" }),
    ];
    for e in entries {
        let entry: PlanEntry = serde_json::from_value(e.clone()).unwrap();
        let wire = dto::plan_entry(&entry);
        assert_eq!(to_json(&wire), e);
        assert_eq!(dto::to_plan_entry(&wire), entry);
    }
}

#[test]
fn banner_dto_round_trips_through_json() {
    // Rust addition: the banner DTO is its own wire type.
    conforms::<BannerDto>(&dto::banner(&rebase_banner()));
}
