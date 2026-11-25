//! DTO mappers: shapes, omitted optionals, redaction and byte helpers (port of
//! `dto.test.ts`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::collections::BTreeMap;

use gitaverse_api::{JsonValue, MessageDto};
use gitaverse_api_productivity::dto::{
    blame_hunk, delivered, from_bytes, item_error, keybindings, profile, redacted_text, search_hit,
    terminal_info, to_bytes, workspace, written,
};
use gitaverse_api_productivity::{
    DeliveredNotificationDto, SearchHitDto, TerminalExitDto, WorkspaceDto, WorkspaceRepoDto,
};
use gitaverse_application::{
    CommandResult, DeliveredNotification, DeliveryRoute, FileVersion, KeybindingConflict,
    KeybindingConflictKind, KeybindingIssue, KeybindingResolution, KeybindingSource, Notification,
    NotificationPosition, NotificationSeverity, OpenTab, Profile, ProfileAvatar, ProfileIdentity,
    RecordedMessage, ResolvedKeybinding, SearchEntry, SearchHit, SearchKind, TerminalId,
    TerminalInfo, TerminalState, Warning, WarningDetail, Workspace, WorkspaceKind, WorkspaceRepo,
    WrittenFile,
};
use gitaverse_domain::{RepoId, RepoPath};
use gitaverse_kernel::{AppError, ErrorCode, Message};
use gitaverse_ports::PtyExit;
use serde_json::json;
use support::fakes::hunk;

// --- byte helpers -------------------------------------------------------------------------------

#[test]
fn encode_as_utf8_and_decode_back() {
    let text = "héllo €日本語🎉\r\n\u{1b}[31mred\u{1b}[0m";
    let bytes = to_bytes(text);
    assert!(bytes.len() > text.encode_utf16().count());
    assert_eq!(from_bytes(&bytes), text);
}

#[test]
fn a_lone_surrogate_becomes_u_fffd_never_an_exception() {
    // A Rust string cannot hold a lone surrogate: the replacement happens when UTF-16 text is
    // decoded, so the bytes are the same as TS `toBytes('a\ud800b')`.
    let text = String::from_utf16_lossy(&[0x61, 0xd800, 0x62]);
    assert_eq!(to_bytes(&text), [0x61, 0xef, 0xbf, 0xbd, 0x62]);
}

#[test]
fn invalid_utf8_decodes_with_replacement_characters() {
    assert_eq!(from_bytes(&[0x61, 0xff, 0x62]), "a\u{FFFD}b");
}

#[test]
fn empty_input() {
    assert!(to_bytes("").is_empty());
    assert_eq!(from_bytes(&[]), "");
}

// --- redactedText -------------------------------------------------------------------------------

#[test]
fn removes_url_credentials_and_bearer_tokens_leaves_other_text_alone() {
    assert!(!redacted_text("see https://user:hunter2@example.test/x").contains("hunter2"));
    assert!(!redacted_text("Authorization: Bearer abc.def.ghi").contains("abc.def.ghi"));
    assert_eq!(
        redacted_text("plain ünï 日本語 text"),
        "plain ünï 日本語 text"
    );
}

// --- productivityDto ----------------------------------------------------------------------------

#[test]
fn item_error_keeps_the_code_and_redacts_message_text_and_params() {
    let e = AppError::new(
        ErrorCode::Io,
        Message::new("k", "cannot read https://u:pw12345@example.test/r")
            .with_param("url", "https://u:pw12345@example.test/r")
            .with_param("n", 3_i64),
    );
    let dto = item_error(&e);
    assert_eq!(dto.code, ErrorCode::Io);
    assert!(!serde_json::to_string(&dto).unwrap().contains("pw12345"));
    assert_eq!(dto.message.params.unwrap()["n"], json!(3));
}

#[test]
fn blame_hunk_copies_the_lines_and_omits_absent_members() {
    let h = hunk(1, &["a", "b"]);
    let dto = blame_hunk(&h, true);
    assert_eq!(dto.lines.as_deref().unwrap(), ["a", "b"]);
    let wire = serde_json::to_value(&dto).unwrap();
    assert!(wire.get("previous").is_none());
    let without = serde_json::to_value(blame_hunk(&h, false)).unwrap();
    assert!(without.get("lines").is_none());
}

#[test]
fn search_hit_copies_ranges_and_omits_an_absent_detail_and_repo() {
    let hit = SearchHit {
        entry: SearchEntry::new(SearchKind::Branch, "main", "main"),
        score: 10,
        ranges: vec![(0, 2)],
    };
    let dto = search_hit(&hit);
    assert_eq!(
        dto,
        SearchHitDto {
            kind: SearchKind::Branch,
            id: "main".into(),
            label: "main".into(),
            detail: None,
            repo_id: None,
            score: 10,
            ranges: vec![[0, 2]],
        }
    );
    assert_eq!(
        serde_json::to_value(&dto).unwrap(),
        json!({ "kind": "branch", "id": "main", "label": "main", "score": 10, "ranges": [[0, 2]] })
    );
}

#[test]
fn workspace_drops_absent_optionals_and_copies_lists() {
    let w = Workspace {
        id: "w".into(),
        name: "W".into(),
        kind: WorkspaceKind::Manual,
        source: None,
        color: None,
        hidden: false,
        favourite: false,
        order: 0,
        repos: vec![WorkspaceRepo {
            id: "r".into(),
            path: "/r".into(),
            alias: None,
            name: "r".into(),
            favourite: false,
            missing: None,
        }],
        excluded: vec!["/x".into()],
        created_at: 1,
        synced_at: None,
    };
    let dto = workspace(&w);
    assert_eq!(
        dto,
        WorkspaceDto {
            id: "w".into(),
            name: "W".into(),
            kind: WorkspaceKind::Manual,
            source: None,
            color: None,
            hidden: false,
            favourite: false,
            order: 0,
            repos: vec![WorkspaceRepoDto {
                id: "r".into(),
                path: "/r".into(),
                alias: None,
                name: "r".into(),
                favourite: false,
                missing: None,
            }],
            excluded: vec!["/x".into()],
            created_at: 1,
            synced_at: None,
        }
    );
    assert_eq!(
        serde_json::to_value(&dto).unwrap(),
        json!({
            "id": "w", "name": "W", "kind": "manual", "hidden": false, "favourite": false,
            "order": 0, "repos": [{ "id": "r", "path": "/r", "name": "r", "favourite": false }],
            "excluded": ["/x"], "createdAt": 1
        })
    );
}

#[test]
fn profile_reports_the_tab_count_and_no_tabs() {
    let tab = |path: &str, order| OpenTab {
        repo_path: path.into(),
        alias: None,
        worktree_group: None,
        order,
        kind: gitaverse_application::OpenTabKind::Repo,
        view: None,
    };
    let p = Profile {
        id: "p".into(),
        name: "P".into(),
        identity: ProfileIdentity::default(),
        avatar: ProfileAvatar::Initials,
        integrations: Vec::new(),
        preferences: [("a".to_owned(), json!(1))].into_iter().collect(),
        tabs: vec![tab("/a", 0), tab("/b", 1)],
        gitconfig_sync: false,
        created_at: 1,
        updated_at: 2,
    };
    let dto = profile(&p);
    assert_eq!(dto.tab_count, 2);
    assert!(serde_json::to_value(&dto).unwrap().get("tabs").is_none());
    assert_eq!(dto.preferences["a"], JsonValue::Number(1.0));
}

#[test]
fn keybindings_keep_the_longer_sequence_of_prefix_conflicts_and_omit_absent_members() {
    let dto = keybindings(&KeybindingResolution {
        bindings: vec![ResolvedKeybinding {
            chord: "ctrl+k".into(),
            command: "a".into(),
            when: None,
            args: None,
            source: KeybindingSource::Default,
        }],
        overridden: Vec::new(),
        conflicts: vec![
            KeybindingConflict {
                chord: "ctrl+k".into(),
                when: None,
                kind: KeybindingConflictKind::Prefix,
                commands: vec!["a".into(), "b".into()],
                with: Some("ctrl+k ctrl+c".into()),
            },
            KeybindingConflict {
                chord: "ctrl+j".into(),
                when: None,
                kind: KeybindingConflictKind::Duplicate,
                commands: vec!["a".into(), "b".into()],
                with: None,
            },
        ],
        issues: vec![KeybindingIssue {
            index: 2,
            reason: "bad".into(),
        }],
    });
    let wire = serde_json::to_value(&dto).unwrap();
    assert_eq!(wire["conflicts"][0]["with"], json!("ctrl+k ctrl+c"));
    assert!(wire["conflicts"][1].get("with").is_none());
    assert!(wire["bindings"][0].get("when").is_none());
    assert_eq!(wire["issues"], json!([{ "index": 2, "reason": "bad" }]));
}

#[test]
fn delivered_notification_without_title_or_data() {
    let dto = delivered(&DeliveredNotification {
        id: 4,
        notification: Notification::new(NotificationSeverity::Info, "s", Message::new("k", "f")),
        route: DeliveryRoute::Toast,
        position: NotificationPosition::TopLeft,
        at: 9,
        suppressed_repeats: 2,
    });
    assert_eq!(
        dto,
        DeliveredNotificationDto {
            id: 4,
            severity: NotificationSeverity::Info,
            source: "s".into(),
            title: None,
            message: MessageDto {
                key: "k".into(),
                fallback: "f".into(),
                params: None
            },
            route: DeliveryRoute::Toast,
            position: NotificationPosition::TopLeft,
            at: 9,
            suppressed_repeats: 2,
            data: None,
        }
    );
    assert_eq!(
        serde_json::to_value(&dto).unwrap(),
        json!({
            "id": 4, "severity": "info", "source": "s",
            "message": { "key": "k", "fallback": "f" },
            "route": "toast", "position": "top-left", "at": 9, "suppressedRepeats": 2
        })
    );
}

#[test]
fn terminal_info_keeps_the_exit_signal_only_when_present() {
    let info = |state, exit| TerminalInfo {
        id: TerminalId::new("t"),
        repo_id: RepoId::parse("r").unwrap(),
        worktree: RepoPath::parse("/r").unwrap(),
        cwd: RepoPath::parse("/r").unwrap(),
        state,
        exit,
        cols: 80,
        rows: 24,
        pid: 3,
        buffered_chars: 0,
    };
    let exited = |signal| {
        Some(PtyExit {
            exit_code: 1,
            signal,
        })
    };
    assert_eq!(
        terminal_info(&info(TerminalState::Exited, exited(None))).exit,
        Some(TerminalExitDto {
            exit_code: 1,
            signal: None
        })
    );
    assert_eq!(
        serde_json::to_value(terminal_info(&info(TerminalState::Exited, exited(None))).exit)
            .unwrap(),
        json!({ "exitCode": 1 })
    );
    assert_eq!(
        terminal_info(&info(TerminalState::Exited, exited(Some(9)))).exit,
        Some(TerminalExitDto {
            exit_code: 1,
            signal: Some(9)
        })
    );
    let running = serde_json::to_value(terminal_info(&info(TerminalState::Running, None))).unwrap();
    assert!(running.get("exit").is_none());
}

#[test]
fn written_drops_the_undo_internals_and_keeps_warnings_with_their_details() {
    let details: BTreeMap<String, WarningDetail> =
        [("n".to_owned(), WarningDetail::Number(1.into()))]
            .into_iter()
            .collect();
    let dto = written(&CommandResult {
        op_id: "op".into(),
        value: WrittenFile {
            path: "a.txt".into(),
            created: true,
            changed: true,
            bytes: 3,
            staged: false,
            created_dirs: vec!["d".into()],
            before: None,
            after: "ffff".into(),
            index_after: None,
            version: FileVersion {
                mtime_ms: 1.0,
                size: 3,
            },
        },
        warnings: vec![
            Warning {
                code: "w1".into(),
                message: RecordedMessage::new("k", "see https://u:pw@x.test"),
                details: Some(details),
            },
            Warning {
                code: "w2".into(),
                message: RecordedMessage::new("k2", "plain"),
                details: None,
            },
        ],
        journal_entry_id: None,
    });
    let wire = serde_json::to_value(&dto).unwrap();
    assert!(wire.get("journalEntryId").is_none());
    assert!(wire["value"].get("after").is_none());
    assert_eq!(wire["warnings"][0]["details"], json!({ "n": 1 }));
    assert!(wire["warnings"][1].get("details").is_none());
    assert!(!wire.to_string().contains(":pw@"));
    assert_eq!(wire["value"]["version"], json!({ "mtimeMs": 1, "size": 3 }));
}
