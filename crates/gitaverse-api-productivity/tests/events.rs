//! Event bridging: settings, profiles, workspaces, notifications and the terminal's binary
//! frames (port of `events.test.ts`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_api::{
    ApiCallOptions, ApiClient, EventEmitter, EventScope, EventSink, JsonValue, MessageDto,
    NoParams, Payload, ReposCloseParams, ReposOpenParams, methods as read,
};
use gitaverse_api_productivity::events::{
    NotificationDelivered, ProfileChanged, SettingsChanged, TerminalClosed, TerminalCwd,
    TerminalData, TerminalExited, TerminalOpened, TerminalResized, WorkspacesBulkProgress,
    WorkspacesChanged,
};
use gitaverse_api_productivity::methods::{
    KeybindingsSetUser, NotificationsNotify, ProfilesCreate, ProfilesList, ProfilesRemove,
    ProfilesSwitch, ProfilesUpdate, SettingsSet, TerminalClose, TerminalOpen, TerminalReplay,
    TerminalResize, WorkspacesAddRepo, WorkspacesBulk, WorkspacesCreate,
};
use gitaverse_api_productivity::{
    JsonScalar, KeybindingsSetUserParams, NotificationsNotifyParams, ProductivityDeps,
    ProductivityServices, ProfileChangedPayload, ProfilesCreateParams, ProfilesRemoveParams,
    ProfilesSwitchParams, ProfilesUpdateParams, ProfilesUpdatePatch, RequestMessage,
    SettingsChangedPayload, SettingsSetParams, TerminalCloseParams, TerminalClosedPayload,
    TerminalExitDto, TerminalExitedPayload, TerminalOpenParams, TerminalReplayParams,
    TerminalResizeParams, TerminalResizedPayload, WorkspacesAddRepoParams, WorkspacesBulkParams,
    WorkspacesChangedPayload, WorkspacesCreateParams, bridge_events,
};
use gitaverse_application::{
    BulkAction, BulkItemStatus, BulkProgressState, DeliveryRoute, NotificationPosition,
    NotificationSeverity, OpenTerminalOptions, ProfileChangeKind, SettingsChangeScope,
    SettingsEvent, SettingsService, SettingsServiceDeps, TerminalCloseReason, TerminalEvent,
    TerminalId, WorkspaceChangeReason,
};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message};
use gitaverse_ports::Platform;
use gitaverse_testing::{FakeClock, InMemoryDocumentStore, RecordingLogger};
use serde_json::json;
use support::unit_rig::{UnitRig, boot, seed_repos};
use support::{eventually, lock, must, named, names, run, settle};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

async fn set(c: &ApiClient, key: &str, value: serde_json::Value, repo_id: Option<&str>) {
    must(
        c.call::<SettingsSet>(
            SettingsSetParams {
                key: key.to_owned(),
                value: Some(JsonValue::from(value)),
                repo_id: repo_id.map(str::to_owned),
            },
            &o(),
        )
        .await,
    );
}

fn message(key: &str, fallback: &str) -> RequestMessage {
    RequestMessage {
        key: key.to_owned(),
        fallback: fallback.to_owned(),
        params: None,
    }
}

// --- settings, profile, workspace and notification events --------------------------------------

#[test]
fn settings_changed_names_the_scope_and_keys_repository_changes_carry_the_repo_id() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let repo_id = rig.repo_id.clone();
        set(&rig.client, "ui.theme", json!("light"), None).await;
        set(
            &rig.client,
            "tools.editor",
            json!({ "preset": "vim" }),
            Some(&repo_id),
        )
        .await;
        settle().await;
        let ev = named::<SettingsChanged>(&rig.events);
        assert!(ev.contains(&SettingsChangedPayload {
            scope: SettingsChangeScope::App,
            keys: vec!["ui.theme".into()],
            repo_id: None
        }));
        assert!(ev.contains(&SettingsChangedPayload {
            scope: SettingsChangeScope::Repo,
            keys: vec!["tools.editor".into()],
            repo_id: Some(repo_id)
        }));
        rig.dispose().await;
    });
}

#[test]
fn keybinding_changes_are_announced() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        must(
            rig.client
                .call::<KeybindingsSetUser>(
                    KeybindingsSetUserParams {
                        entries: vec![JsonValue::from(
                            json!({ "key": "ctrl+alt+shift+q", "command": "app.test" }),
                        )],
                    },
                    &o(),
                )
                .await,
        );
        settle().await;
        assert!(
            named::<SettingsChanged>(&rig.events)
                .iter()
                .any(|e| e.scope == SettingsChangeScope::Keybindings)
        );
        rig.dispose().await;
    });
}

#[test]
fn reach_connections_that_did_not_open_the_repository() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let (_other, events) = rig.connect();
        set(&rig.client, "ui.avatars", json!("initials"), None).await;
        settle().await;
        assert_eq!(named::<SettingsChanged>(&events).len(), 1);
        rig.dispose().await;
    });
}

#[test]
fn profile_changed_for_create_update_switch_and_remove() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        let p = must(
            c.call::<ProfilesCreate>(
                ProfilesCreateParams {
                    name: "P".into(),
                    identity: None,
                    avatar: None,
                    integrations: None,
                    preferences: None,
                    gitconfig_sync: None,
                },
                &o(),
            )
            .await,
        );
        must(
            c.call::<ProfilesUpdate>(
                ProfilesUpdateParams {
                    id: p.id.clone(),
                    patch: ProfilesUpdatePatch {
                        gitconfig_sync: Some(false),
                        ..ProfilesUpdatePatch::default()
                    },
                },
                &o(),
            )
            .await,
        );
        let switch = |id: &str| ProfilesSwitchParams { id: id.to_owned() };
        must(c.call::<ProfilesSwitch>(switch(&p.id), &o()).await);
        let first = must(c.call::<ProfilesList>(NoParams {}, &o()).await).profiles[0]
            .id
            .clone();
        must(c.call::<ProfilesSwitch>(switch(&first), &o()).await);
        must(
            c.call::<ProfilesRemove>(ProfilesRemoveParams { id: p.id.clone() }, &o())
                .await,
        );
        settle().await;
        let kinds: Vec<ProfileChangeKind> = named::<ProfileChanged>(&rig.events)
            .into_iter()
            .map(|e: ProfileChangedPayload| e.kind)
            .collect();
        for kind in [
            ProfileChangeKind::Created,
            ProfileChangeKind::Updated,
            ProfileChangeKind::Switched,
            ProfileChangeKind::Removed,
        ] {
            assert!(kinds.contains(&kind), "{kind:?}");
        }
        rig.dispose().await;
    });
}

#[test]
fn workspaces_changed_and_bulk_progress() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        seed_repos(&rig.fs, &["/w/a"]);
        let w = must(
            c.call::<WorkspacesCreate>(
                WorkspacesCreateParams {
                    name: "W".into(),
                    color: None,
                },
                &o(),
            )
            .await,
        );
        must(
            c.call::<WorkspacesAddRepo>(
                WorkspacesAddRepoParams {
                    workspace_id: w.id.clone(),
                    path: "/w/a".into(),
                },
                &o(),
            )
            .await,
        );
        must(
            c.call::<WorkspacesBulk>(
                WorkspacesBulkParams {
                    action: BulkAction::Fetch,
                    workspace_id: w.id.clone(),
                    repo_ids: None,
                    concurrency: None,
                    fetch: None,
                    pull: None,
                    record: None,
                    keep_open: None,
                },
                &o(),
            )
            .await,
        );
        settle().await;
        let changed = named::<WorkspacesChanged>(&rig.events);
        assert!(changed.contains(&WorkspacesChangedPayload {
            reason: WorkspaceChangeReason::Created,
            workspace_id: Some(w.id.clone()),
            repo_id: None
        }));
        assert!(
            changed
                .iter()
                .any(|c| c.reason == WorkspaceChangeReason::Repos)
        );
        let progress = named::<WorkspacesBulkProgress>(&rig.events);
        let states: Vec<BulkProgressState> = progress.iter().map(|p| p.state).collect();
        assert_eq!(
            states,
            [BulkProgressState::Started, BulkProgressState::Finished]
        );
        let last = &progress[1];
        assert_eq!(last.action, BulkAction::Fetch);
        assert_eq!(last.workspace_id, w.id);
        assert_eq!(last.status, Some(BulkItemStatus::Ok));
        assert_eq!((last.done, last.total), (1, 1));
        assert_eq!(last.path, "/w/a");
        rig.dispose().await;
    });
}

#[test]
fn notification_delivered_carries_the_policy_outcome_and_redacts_secrets() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let url = "https://user:hunter2@example.test/r.git";
        let mut text = message("push.failed.detail", &format!("Could not push to {url}"));
        text.params = Some(
            [
                (
                    "url".to_owned(),
                    gitaverse_api_productivity::MessageParamValue::Text(url.into()),
                ),
                (
                    "n".to_owned(),
                    gitaverse_api_productivity::MessageParamValue::Number(2.0),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let data: BTreeMap<String, JsonScalar> =
            [("repo".to_owned(), JsonScalar::Text("/w/a".into()))]
                .into_iter()
                .collect();
        must(
            rig.client
                .call::<NotificationsNotify>(
                    NotificationsNotifyParams {
                        severity: NotificationSeverity::Error,
                        source: "remote.push".into(),
                        title: Some(message("push.failed", "Push failed")),
                        message: text,
                        dedupe_key: None,
                        data: Some(data),
                    },
                    &o(),
                )
                .await,
        );
        settle().await;
        let delivered = named::<NotificationDelivered>(&rig.events);
        let e = &delivered[0];
        assert_eq!(e.severity, NotificationSeverity::Error);
        assert_eq!(e.source, "remote.push");
        assert_eq!(e.route, DeliveryRoute::Both);
        assert_eq!(e.position, NotificationPosition::BottomRight);
        assert_eq!(
            e.title,
            Some(MessageDto {
                key: "push.failed".into(),
                fallback: "Push failed".into(),
                params: None
            })
        );
        assert_eq!(
            e.data.as_ref().unwrap()["repo"],
            JsonValue::String("/w/a".into())
        );
        assert_eq!(e.suppressed_repeats, 0);
        assert!(!serde_json::to_string(e).unwrap().contains("hunter2"));
        rig.dispose().await;
    });
}

#[test]
fn a_suppressed_notification_raises_no_event() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        set(&rig.client, "notifications.enabled", json!(false), None).await;
        must(
            rig.client
                .call::<NotificationsNotify>(
                    NotificationsNotifyParams {
                        severity: NotificationSeverity::Info,
                        source: "x".into(),
                        title: None,
                        message: message("a", "b"),
                        dedupe_key: None,
                        data: None,
                    },
                    &o(),
                )
                .await,
        );
        settle().await;
        assert!(named::<NotificationDelivered>(&rig.events).is_empty());
        rig.dispose().await;
    });
}

// --- terminal events ----------------------------------------------------------------------------

async fn open(rig: &UnitRig) -> String {
    must(
        rig.client
            .call::<TerminalOpen>(
                TerminalOpenParams {
                    repo_id: rig.repo_id.clone(),
                    worktree: None,
                    cols: None,
                    rows: None,
                    env: None,
                },
                &o(),
            )
            .await,
    )
    .id
}

fn utf16_len(s: &str) -> u64 {
    s.encode_utf16().count() as u64
}

#[test]
fn opened_data_as_binary_frames_with_offsets_cwd_resized_exited_closed() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let repo_id = rig.repo_id.clone();
        let id = open(&rig).await;
        let pty = rig.pty.last();
        pty.emit("héllo ");
        pty.emit("日本語 🎉\r\n");
        pty.emit("\u{1b}]7;file://host/tmp/work%20dir\u{7}");
        must(
            rig.client
                .call::<TerminalResize>(
                    TerminalResizeParams {
                        id: id.clone(),
                        cols: 90,
                        rows: 20,
                    },
                    &o(),
                )
                .await,
        );
        pty.end(2);
        settle().await;
        must(
            rig.client
                .call::<TerminalClose>(TerminalCloseParams { id: id.clone() }, &o())
                .await,
        );
        settle().await;

        let opened = named::<TerminalOpened>(&rig.events);
        assert_eq!(opened[0].info.id, id);
        assert_eq!(opened[0].info.repo_id, repo_id);

        let data = named::<TerminalData>(&rig.events);
        assert!(data.len() >= 2);
        for d in &data {
            assert_eq!(
                (d.repo_id.as_str(), d.id.as_str()),
                (repo_id.as_str(), id.as_str())
            );
        }
        assert_eq!(String::from_utf8(data[0].data.clone()).unwrap(), "héllo ");
        assert_eq!(data[0].offset, 0);
        assert_eq!(
            String::from_utf8(data[1].data.clone()).unwrap(),
            "日本語 🎉\r\n"
        );
        assert_eq!(data[1].offset, utf16_len("héllo "));

        let cwd = named::<TerminalCwd>(&rig.events);
        assert_eq!(
            (
                cwd[0].repo_id.as_str(),
                cwd[0].id.as_str(),
                cwd[0].cwd.as_str()
            ),
            (repo_id.as_str(), id.as_str(), "/tmp/work dir")
        );
        assert_eq!(
            named::<TerminalResized>(&rig.events)[0],
            TerminalResizedPayload {
                repo_id: repo_id.clone(),
                id: id.clone(),
                cols: 90,
                rows: 20
            }
        );
        assert_eq!(
            named::<TerminalExited>(&rig.events)[0],
            TerminalExitedPayload {
                repo_id: repo_id.clone(),
                id: id.clone(),
                exit: TerminalExitDto {
                    exit_code: 2,
                    signal: None
                }
            }
        );
        assert_eq!(
            named::<TerminalClosed>(&rig.events)[0],
            TerminalClosedPayload {
                repo_id: repo_id.clone(),
                id: id.clone(),
                reason: TerminalCloseReason::Requested
            }
        );
        // Order of the lifecycle.
        let order: Vec<String> = names(&rig.events)
            .into_iter()
            .filter(|n| n.starts_with("terminal."))
            .collect();
        let at = |n: &str| order.iter().position(|x| x == n).unwrap();
        assert!(at("terminal.opened") < at("terminal.exited"));
        assert!(at("terminal.exited") < at("terminal.closed"));
        rig.dispose().await;
    });
}

#[test]
fn replay_plus_live_events_join_without_a_gap_or_overlap() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let id = open(&rig).await;
        rig.pty.last().emit("one ");
        let replay = must(
            rig.client
                .call::<TerminalReplay>(TerminalReplayParams { id }, &o())
                .await,
        );
        rig.pty.last().emit("two ");
        settle().await;
        let live: String = named::<TerminalData>(&rig.events)
            .into_iter()
            .filter(|d| d.offset >= replay.offset)
            .map(|d| String::from_utf8(d.data).unwrap())
            .collect();
        assert_eq!(String::from_utf8(replay.data).unwrap() + &live, "one two ");
        rig.dispose().await;
    });
}

#[test]
fn terminal_events_go_only_to_connections_watching_the_terminal_repository() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let (_other, events) = rig.connect();
        open(&rig).await;
        rig.pty.last().emit("secret output");
        settle().await;
        assert_eq!(named::<TerminalData>(&rig.events).len(), 1);
        assert!(named::<TerminalOpened>(&events).is_empty());
        assert!(named::<TerminalData>(&events).is_empty());
        rig.dispose().await;
    });
}

#[test]
fn closing_the_repository_closes_its_terminals_and_announces_the_reason() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let id = open(&rig).await;
        let _watching = rig.terminal.watch_registry(&rig.session.registry);
        // A second connection watches the repository too; the closing one stops watching it.
        let (watcher, events) = rig.connect();
        must(
            watcher
                .call::<read::ReposOpen>(
                    ReposOpenParams {
                        path: "/repo".into(),
                        visibility: None,
                    },
                    &o(),
                )
                .await,
        );
        must(
            rig.client
                .call::<read::ReposClose>(
                    ReposCloseParams {
                        repo_id: rig.repo_id.clone(),
                    },
                    &o(),
                )
                .await,
        );
        eventually(|| !named::<TerminalClosed>(&events).is_empty()).await;
        let closed = &named::<TerminalClosed>(&events)[0];
        assert_eq!(closed.id, id);
        assert_eq!(closed.reason, TerminalCloseReason::SessionClosed);
        rig.dispose().await;
    });
}

#[test]
fn a_large_burst_of_output_is_delivered_completely_and_in_order() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        open(&rig).await;
        let chunks: Vec<String> = (0..300).map(|i| format!("line {i} ü\r\n")).collect();
        for c in &chunks {
            rig.pty.last().emit(c);
        }
        settle().await;
        let got: String = named::<TerminalData>(&rig.events)
            .into_iter()
            .map(|d| String::from_utf8(d.data).unwrap())
            .collect();
        assert_eq!(got, chunks.concat());
        rig.dispose().await;
    });
}

// --- lifecycle of the bridge --------------------------------------------------------------------

#[test]
fn disposing_the_server_releases_every_service_subscription() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        assert!(!rig.terminal.events.is_empty());
        assert!(!rig.settings.events().is_empty());
        assert!(!rig.notifications.events().is_empty());
        rig.server.dispose().await;
        assert!(rig.terminal.events.is_empty());
        assert!(rig.settings.events().is_empty());
        assert!(rig.profiles.events().is_empty());
        assert!(rig.workspaces.events().is_empty());
        assert!(rig.notifications.events().is_empty());
        rig.dispose().await;
    });
}

/// A sink whose delivery fails (TS `emit` throwing).
struct Failing;

impl EventEmitter for Failing {
    fn emit_payload(&self, _event: &str, _payload: Payload, _scope: EventScope) {
        panic!("boom");
    }
}

/// A sink that records what it gets.
#[derive(Default)]
struct Recording(Mutex<Vec<(String, EventScope)>>);

impl EventEmitter for Recording {
    fn emit_payload(&self, event: &str, _payload: Payload, scope: EventScope) {
        lock(&self.0).push((event.to_owned(), scope));
    }
}

#[test]
fn a_sink_that_throws_is_logged_and_never_reaches_the_service() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let logger = RecordingLogger::new();
        let _installed = logger.install();
        let settings = Arc::new(SettingsService::new(SettingsServiceDeps {
            store: Arc::new(InMemoryDocumentStore::new()),
            clock: Arc::new(FakeClock::new()),
            platform: Platform::Linux,
            known_commands: None,
        }));
        let deps = ProductivityDeps {
            services: ProductivityServices {
                settings: Some(Arc::clone(&settings)),
                ..ProductivityServices::default()
            },
            sessions: Arc::clone(&rig.deps.sessions),
        };
        let release = bridge_events(&deps, &EventSink::new(Arc::new(Failing)));
        settings.events().emit(&SettingsEvent::Changed {
            scope: SettingsChangeScope::App,
            keys: vec!["ui.theme".into()],
            repo: None,
        });
        assert_eq!(logger.find("productivity event emit failed").len(), 1);
        release.release();
        assert!(settings.events().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn a_terminal_opened_before_the_bridge_started_is_scoped_through_the_service() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t1 = rig
            .terminal
            .open(
                &rig.session.session,
                &OpenTerminalOptions::default(),
                &CallOptions::default(),
            )
            .await
            .unwrap();
        let recording = Arc::new(Recording::default());
        let deps = ProductivityDeps {
            services: ProductivityServices {
                terminal: Some(Arc::clone(&rig.terminal)),
                ..ProductivityServices::default()
            },
            sessions: Arc::clone(&rig.deps.sessions),
        };
        let release = bridge_events(&deps, &EventSink::new(Arc::clone(&recording) as _));
        let data = |id: &str| TerminalEvent::Data {
            id: TerminalId::new(id),
            data: "x".into(),
            offset: 0,
        };
        rig.terminal.events.emit(&data(t1.as_str()));
        rig.terminal.events.emit(&data("ghost"));
        let emitted = lock(&recording.0).clone();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].1, EventScope::repo(rig.repo_id.clone()));
        release.release();
        rig.dispose().await;
    });
}

#[test]
fn terminal_output_is_never_written_to_the_log() {
    run(|spawn| async move {
        let logger = RecordingLogger::new();
        let _installed = logger.install();
        let rig = boot(&spawn).await;
        open(&rig).await;
        rig.pty.last().emit("TOP-SECRET-OUTPUT");
        settle().await;
        assert!(!format!("{:?}", logger.records()).contains("TOP-SECRET-OUTPUT"));
        rig.dispose().await;
    });
}

#[test]
fn an_error_type_survives_app_error_codes_of_the_services_are_kept() {
    let e = AppError::new(ErrorCode::Io, Message::new("k", "f"));
    assert_eq!(e.code(), ErrorCode::Io);
}
