//! Port of `settings/settings-service.test.ts`.

use std::panic::{AssertUnwindSafe, catch_unwind};

use gitaverse_kernel::{BoxFuture, CallOptions, DetailValue, ErrorCode};
use gitaverse_testing::{DocumentStoreOp, InMemoryDocumentStore, RecordingLogger};
use serde_json::{Map, json};

use super::*;
use crate::keybindings::{KeybindingConflict, KeybindingConflictKind};
use crate::model::{ToolSelection, UiAvatarStyle};
use crate::test_support::{
    HarnessOptions, SettingsHarness, cancelled, code, ext, harness, harness_on, join_all, o, run,
    settings_harness, settle, stored, track,
};

const NAMES: SettingsDocumentNames = SETTINGS_DOCUMENT_NAMES;

fn loaded_with(opts: HarnessOptions) -> SettingsHarness {
    let h = settings_harness(opts);
    run(h.settings.load(&o())).unwrap();
    h
}

fn loaded() -> SettingsHarness {
    loaded_with(HarnessOptions::default())
}

fn loaded_on(store: &Arc<InMemoryDocumentStore>) -> SettingsHarness {
    let h = harness_on(store);
    run(h.settings.load(&o())).unwrap();
    h
}

fn app() -> SettingsWriteOptions {
    SettingsWriteOptions::default()
}

fn wrepo(path: &str) -> SettingsWriteOptions {
    SettingsWriteOptions::repo(path)
}

fn none() -> SettingsReadOptions {
    SettingsReadOptions::default()
}

fn rrepo(path: &str) -> SettingsReadOptions {
    SettingsReadOptions::repo(path)
}

fn changed(scope: SettingsChangeScope, keys: &[&str], repo: Option<&str>) -> SettingsEvent {
    SettingsEvent::Changed {
        scope,
        keys: keys.iter().map(|k| (*k).to_owned()).collect(),
        repo: repo.map(str::to_owned),
    }
}

fn values(v: Value) -> SettingValues {
    match v {
        Value::Object(m) => m,
        other => panic!("not an object: {other}"),
    }
}

impl SettingsHarness {
    fn set_theme(&self, theme: &str, opts: &SettingsWriteOptions) -> Result<()> {
        run(self
            .settings
            .set(setting::UI_THEME, &theme.to_owned(), opts))
    }

    fn set_default_template(&self, id: &str, opts: &SettingsWriteOptions) -> Result<()> {
        run(self.settings.set(
            setting::COMMIT_DEFAULT_TEMPLATE_ID,
            &Some(id.to_owned()),
            opts,
        ))
    }

    fn set_editor(&self, selection: &ToolSelection, opts: &SettingsWriteOptions) -> Result<()> {
        run(self.settings.set(setting::TOOLS_EDITOR, selection, opts))
    }

    fn theme(&self) -> String {
        self.settings.get(setting::UI_THEME, &none())
    }
}

mod get_and_set {
    use super::*;

    #[test]
    fn returns_defaults_before_anything_is_stored() {
        let h = loaded();
        assert_eq!(h.theme(), "dark");
        assert_eq!(
            h.settings.get_resolved(setting::UI_THEME, &none()),
            ResolvedSetting {
                value: "dark".to_owned(),
                origin: SettingOrigin::Default
            }
        );
        assert_eq!(
            h.settings
                .get(setting::NOTIFICATIONS_DEDUPE_WINDOW_MS, &none()),
            5000
        );
        assert_eq!(
            h.settings.get(setting::TOOLS_DIFF, &none()),
            ToolSelection::auto()
        );
    }

    #[test]
    fn persists_a_value_reports_origin_app_and_survives_a_restart() {
        let h = loaded();
        h.set_theme("light", &app()).unwrap();
        assert_eq!(
            h.settings.get_resolved(setting::UI_THEME, &none()),
            ResolvedSetting {
                value: "light".to_owned(),
                origin: SettingOrigin::App
            }
        );
        let again = loaded_on(&h.store);
        assert_eq!(again.theme(), "light");
    }

    #[test]
    fn rejects_an_invalid_value_without_writing() {
        let h = loaded();
        let r = run(h.settings.set_by_key("ui.avatars", &json!("huge"), &app()));
        assert_eq!(code(r), ErrorCode::InvalidArgument);
        assert!(h.store.writes().is_empty());
        assert_eq!(
            h.settings.get(setting::UI_AVATARS, &none()),
            UiAvatarStyle::Avatars
        );
    }

    #[test]
    fn rejects_unknown_keys_including_prototype_names() {
        let h = loaded();
        for key in ["nope", "constructor", "__proto__", ""] {
            assert_eq!(
                code(run(h.settings.set_by_key(key, &json!(1), &app()))),
                ErrorCode::InvalidArgument,
                "{key}"
            );
        }
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn does_not_write_when_the_value_is_unchanged() {
        let h = loaded();
        h.set_theme("light", &app()).unwrap();
        let before = h.store.writes().len();
        h.set_theme("light", &app()).unwrap();
        assert_eq!(h.store.writes().len(), before);
    }

    #[test]
    fn validates_tool_selections() {
        let h = loaded();
        assert_eq!(
            code(run(h.settings.set_by_key(
                "tools.editor",
                &json!({ "preset": "custom" }),
                &app()
            ))),
            ErrorCode::InvalidArgument
        );
        h.set_editor(&ToolSelection::custom("vim \"{file}\""), &app())
            .unwrap();
        assert_eq!(
            h.settings
                .get(setting::TOOLS_EDITOR, &none())
                .template
                .as_deref(),
            Some("vim \"{file}\"")
        );
    }

    #[test]
    fn reset_removes_the_override() {
        let h = loaded();
        h.set_theme("light", &app()).unwrap();
        run(h.settings.reset(SettingKey::UiTheme, &app())).unwrap();
        assert_eq!(
            h.settings.get_resolved(setting::UI_THEME, &none()).origin,
            SettingOrigin::Default
        );
        run(h.settings.reset(SettingKey::UiTheme, &app())).unwrap();
    }

    #[test]
    fn emits_settings_changed_with_the_key_and_not_for_no_ops() {
        let h = loaded();
        let seen = track(&h.settings);
        h.set_theme("light", &app()).unwrap();
        h.set_theme("light", &app()).unwrap();
        run(h.settings.reset(SettingKey::UiTheme, &app())).unwrap();
        assert_eq!(
            seen.seen(),
            [
                changed(SettingsChangeScope::App, &["ui.theme"], None),
                changed(SettingsChangeScope::App, &["ui.theme"], None),
            ]
        );
        assert_eq!(seen.seen()[0].name(), "settings.changed");
    }

    /// TS caught and logged a throwing listener. The kernel `EventBus` propagates a listener
    /// panic (a defect, rust-coding-standards.md §5.6); the change is persisted and visible
    /// before the event is emitted, so persistence is not broken.
    #[test]
    fn a_throwing_listener_does_not_break_persistence() {
        let h = loaded();
        let sub = h.settings.events().on(|_| panic!("listener bug"));
        let r = catch_unwind(AssertUnwindSafe(|| h.set_theme("light", &app())));
        assert!(r.is_err());
        drop(sub);
        assert_eq!(h.theme(), "light");
        assert_eq!(
            stored(&h.store, NAMES.app).unwrap()["values"]["ui.theme"],
            json!("light")
        );
        h.set_theme("dark", &app()).unwrap();
    }

    #[test]
    fn keeps_unknown_keys_in_the_stored_document_forward_compatibility() {
        let store = Arc::new(InMemoryDocumentStore::new());
        ext(
            &store,
            NAMES.app,
            &json!({ "schemaVersion": 1, "values": { "future.setting": { "a": 1 }, "ui.theme": "light" } }),
        );
        let h = loaded_on(&store);
        assert_eq!(h.theme(), "light");
        run(h
            .settings
            .set(setting::UI_AVATARS, &UiAvatarStyle::Initials, &app()))
        .unwrap();
        assert_eq!(
            stored(&store, NAMES.app).unwrap()["values"]["future.setting"],
            json!({ "a": 1 })
        );
    }

    #[test]
    fn ignores_invalid_stored_values_and_logs_them_once() {
        let store = Arc::new(InMemoryDocumentStore::new());
        ext(
            &store,
            NAMES.app,
            &json!({ "schemaVersion": 1, "values": { "ui.avatars": "broken", "ui.theme": "light" } }),
        );
        let logger = RecordingLogger::new();
        let _g = logger.install();
        let h = loaded_on(&store);
        assert_eq!(
            h.settings.get(setting::UI_AVATARS, &none()),
            UiAvatarStyle::Avatars
        );
        assert_eq!(h.theme(), "light");
        assert_eq!(logger.find("ignoring invalid saved settings").len(), 1);
    }

    #[test]
    fn serialises_concurrent_sets() {
        let h = loaded();
        let s = &h.settings;
        let w = app();
        let light = "light".to_owned();
        let de = "de-DE".to_owned();
        let results = join_all::<BoxFuture<'_, Result<()>>>(vec![
            Box::pin(s.set(setting::UI_THEME, &light, &w)),
            Box::pin(s.set(setting::UI_AVATARS, &UiAvatarStyle::Initials, &w)),
            Box::pin(s.set(setting::LOCALE_LANGUAGE, &de, &w)),
        ]);
        assert!(results.iter().all(Result::is_ok));
        assert_eq!(h.theme(), "light");
        assert_eq!(s.get(setting::UI_AVATARS, &none()), UiAvatarStyle::Initials);
        assert_eq!(s.get(setting::LOCALE_LANGUAGE, &none()), "de-DE");
    }

    #[test]
    fn is_cancellable() {
        let h = loaded();
        let w = SettingsWriteOptions::with_call(cancelled());
        assert_eq!(code(h.set_theme("light", &w)), ErrorCode::Cancelled);
        assert_eq!(h.theme(), "dark");
    }

    #[test]
    fn propagates_store_write_failures_and_leaves_state_untouched() {
        let h = loaded();
        h.store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        assert_eq!(code(h.set_theme("light", &app())), ErrorCode::Io);
        assert_eq!(h.theme(), "dark");
    }
}

mod scopes {
    use super::*;

    #[test]
    fn repo_overrides_beat_app_values_for_repo_eligible_keys() {
        let h = loaded();
        h.set_editor(&ToolSelection::preset("vscode"), &app())
            .unwrap();
        h.set_editor(&ToolSelection::preset("sublime"), &wrepo("/work/a"))
            .unwrap();
        let get = |o: &SettingsReadOptions| h.settings.get(setting::TOOLS_EDITOR, o);
        assert_eq!(get(&rrepo("/work/a")), ToolSelection::preset("sublime"));
        assert_eq!(
            h.settings
                .get_resolved(setting::TOOLS_EDITOR, &rrepo("/work/a"))
                .origin,
            SettingOrigin::Repo
        );
        assert_eq!(get(&rrepo("/work/b")), ToolSelection::preset("vscode"));
        assert_eq!(get(&none()), ToolSelection::preset("vscode"));
    }

    #[test]
    fn rejects_repo_scope_for_keys_that_do_not_allow_it() {
        let h = loaded();
        assert_eq!(
            code(h.set_theme("light", &wrepo("/r"))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(run(h.settings.set(
                setting::TOOLS_DIFF,
                &ToolSelection::auto(),
                &wrepo("  ")
            ))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn repo_keys_are_compared_like_paths_trailing_separator_windows_case() {
        let h = loaded();
        h.set_default_template("x", &wrepo("/work/a/")).unwrap();
        assert_eq!(
            h.settings
                .get(setting::COMMIT_DEFAULT_TEMPLATE_ID, &rrepo("/work/a")),
            Some("x".to_owned())
        );
        h.set_default_template("w", &wrepo("C:\\Work\\Repo"))
            .unwrap();
        assert_eq!(
            h.settings
                .get(setting::COMMIT_DEFAULT_TEMPLATE_ID, &rrepo("c:/work/repo/")),
            Some("w".to_owned())
        );
    }

    #[test]
    fn resetting_the_last_override_removes_the_repo_entry() {
        let h = loaded();
        h.set_default_template("x", &wrepo("/r")).unwrap();
        run(h
            .settings
            .reset(SettingKey::CommitDefaultTemplateId, &wrepo("/r")))
        .unwrap();
        assert_eq!(stored(&h.store, NAMES.repos).unwrap()["repos"], json!([]));
        assert_eq!(
            h.settings
                .get_resolved(setting::COMMIT_DEFAULT_TEMPLATE_ID, &rrepo("/r"))
                .origin,
            SettingOrigin::Default
        );
    }

    #[test]
    fn caps_the_number_of_repositories_with_overrides_dropping_the_oldest() {
        let h = loaded();
        for i in 0..REPO_SETTINGS_CAP + 3 {
            h.set_default_template("x", &wrepo(&format!("/r/{i}")))
                .unwrap();
        }
        let get = |p: &str| {
            h.settings
                .get(setting::COMMIT_DEFAULT_TEMPLATE_ID, &rrepo(p))
        };
        assert_eq!(get("/r/0"), None);
        assert_eq!(
            get(&format!("/r/{}", REPO_SETTINGS_CAP + 2)),
            Some("x".to_owned())
        );
    }

    #[test]
    fn emits_repo_scope_events_with_the_repo() {
        let h = loaded();
        let seen = track(&h.settings);
        h.set_default_template("x", &wrepo("/r")).unwrap();
        assert_eq!(
            seen.seen(),
            [changed(
                SettingsChangeScope::Repo,
                &["commit.defaultTemplateId"],
                Some("/r")
            )]
        );
    }

    #[test]
    fn profile_layer_sits_between_app_and_repo_and_only_for_profile_keys() {
        let h = loaded();
        let seen = track(&h.settings);
        h.set_theme("light", &app()).unwrap();
        h.settings.set_profile_layer(&values(json!({
            "ui.theme": "high-contrast",
            "tools.editor": { "preset": "zed" },
        })));
        assert_eq!(
            h.settings.get_resolved(setting::UI_THEME, &none()),
            ResolvedSetting {
                value: "high-contrast".to_owned(),
                origin: SettingOrigin::Profile
            }
        );
        h.set_editor(&ToolSelection::preset("sublime"), &wrepo("/r"))
            .unwrap();
        assert_eq!(
            h.settings.get(setting::TOOLS_EDITOR, &rrepo("/r")),
            ToolSelection::preset("sublime")
        );
        assert_eq!(
            h.settings.get(setting::TOOLS_EDITOR, &none()),
            ToolSelection::preset("zed")
        );
        let profile: Vec<SettingsEvent> = seen
            .seen()
            .into_iter()
            .filter(|SettingsEvent::Changed { scope, .. }| *scope == SettingsChangeScope::Profile)
            .collect();
        assert_eq!(
            profile,
            [changed(
                SettingsChangeScope::Profile,
                &["tools.editor", "ui.theme"],
                None
            )]
        );
    }

    #[test]
    fn profile_layer_drops_invalid_and_out_of_scope_entries() {
        let h = loaded();
        let logger = RecordingLogger::new();
        let _g = logger.install();
        h.settings.set_profile_layer(&values(json!({
            "commit.templates": [],
            "ui.avatars": "nope",
            "ui.theme": "light",
        })));
        assert_eq!(h.theme(), "light");
        assert_eq!(
            h.settings.get(setting::UI_AVATARS, &none()),
            UiAvatarStyle::Avatars
        );
        assert!(
            h.settings
                .get(setting::COMMIT_TEMPLATES, &none())
                .is_empty()
        );
        assert_eq!(
            logger
                .find("profile preferences contain invalid entries")
                .len(),
            1
        );
    }

    #[test]
    fn clearing_the_profile_layer_restores_the_app_value_and_emits() {
        let h = loaded();
        h.set_theme("light", &app()).unwrap();
        h.settings
            .set_profile_layer(&values(json!({ "ui.theme": "dark" })));
        let seen = track(&h.settings);
        h.settings.set_profile_layer(&Map::new());
        assert_eq!(h.theme(), "light");
        assert_eq!(
            seen.seen(),
            [changed(SettingsChangeScope::Profile, &["ui.theme"], None)]
        );
        h.settings.set_profile_layer(&Map::new());
        assert_eq!(seen.seen().len(), 1);
    }
}

mod validate {
    use super::*;

    #[test]
    fn accepts_a_valid_document_and_parses_values() {
        let h = loaded();
        let r = h
            .settings
            .validate(
                &json!({ "schemaVersion": 1, "values": { "tools.diff": {}, "ui.theme": "light" } }),
            )
            .unwrap();
        assert_eq!(
            serde_json::to_value(r).unwrap(),
            json!({
                "schemaVersion": 1,
                "values": { "tools.diff": { "preset": "auto" }, "ui.theme": "light" },
            })
        );
    }

    #[test]
    fn reports_unknown_keys_and_bad_values() {
        let h = loaded();
        let e = h
            .settings
            .validate(&json!({ "schemaVersion": 1, "values": { "nope": 1, "ui.avatars": 3 } }))
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        let Some(DetailValue::List(issues)) = e.details().get("issues") else {
            panic!("no issues: {e:?}");
        };
        assert_eq!(issues.len(), 2);
    }

    #[test]
    fn rejects_malformed_document() {
        let h = loaded();
        for doc in [
            Value::Null,
            json!("x"),
            json!([]),
            json!({ "values": {} }),
            json!({ "schemaVersion": 0, "values": {} }),
            json!({ "schemaVersion": 1 }),
            json!({ "schemaVersion": 1, "values": {}, "extra": 1 }),
        ] {
            assert_eq!(
                code(h.settings.validate(&doc)),
                ErrorCode::InvalidArgument,
                "{doc}"
            );
        }
    }

    #[test]
    fn reports_a_newer_schema_version_as_unsupported() {
        let h = loaded();
        assert_eq!(
            code(
                h.settings
                    .validate(&json!({ "schemaVersion": 2, "values": {} }))
            ),
            ErrorCode::Unsupported
        );
    }

    #[test]
    fn does_not_apply_anything() {
        let h = loaded();
        let _ = h
            .settings
            .validate(&json!({ "schemaVersion": 1, "values": { "ui.theme": "light" } }));
        assert_eq!(h.theme(), "dark");
        assert!(h.store.writes().is_empty());
    }
}

mod load_and_external_changes {
    use super::*;

    #[test]
    fn survives_a_corrupt_app_document_defaults_parse_error_backup_still_writable() {
        let store = Arc::new(InMemoryDocumentStore::new());
        ext(
            &store,
            NAMES.app,
            &json!({ "schemaVersion": 1, "values": "oops" }),
        );
        let h = harness_on(&store);
        assert_eq!(code(run(h.settings.load(&o()))), ErrorCode::ParseError);
        assert_eq!(h.theme(), "dark");
        assert!(
            h.store
                .writes()
                .iter()
                .any(|w| w.name.starts_with("settings/app.corrupt-"))
        );
        h.set_theme("light", &app()).unwrap();
        assert_eq!(h.theme(), "light");
    }

    #[test]
    fn other_documents_still_load_when_one_is_unusable() {
        let store = Arc::new(InMemoryDocumentStore::new());
        ext(
            &store,
            NAMES.app,
            &json!({ "schemaVersion": 9, "values": {} }),
        );
        ext(
            &store,
            NAMES.keybindings,
            &json!({ "schemaVersion": 1, "bindings": [{ "key": "ctrl+k", "command": "x" }] }),
        );
        let h = harness_on(&store);
        assert_eq!(code(run(h.settings.load(&o()))), ErrorCode::Unsupported);
        assert_eq!(h.settings.keybindings().user().len(), 1);
        assert_eq!(code(h.set_theme("light", &app())), ErrorCode::Unsupported);
    }

    #[test]
    fn load_is_cancellable_and_reports_io() {
        let h = harness();
        assert_eq!(
            code(run(h.settings.load(&cancelled()))),
            ErrorCode::Cancelled
        );
        h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
        assert_eq!(code(run(h.settings.load(&o()))), ErrorCode::Io);
    }

    #[test]
    fn live_reloads_app_settings_changed_by_another_process() {
        let h = loaded();
        let seen = track(&h.settings);
        ext(
            &h.store,
            NAMES.app,
            &json!({ "schemaVersion": 1, "values": { "ui.theme": "high-contrast" } }),
        );
        settle(&h.settings);
        assert_eq!(h.theme(), "high-contrast");
        assert!(
            seen.seen()
                .contains(&changed(SettingsChangeScope::App, &[], None))
        );
    }

    #[test]
    fn live_reloads_repo_overrides() {
        let h = loaded();
        let seen = track(&h.settings);
        ext(
            &h.store,
            NAMES.repos,
            &json!({ "schemaVersion": 1, "repos": [{ "key": "/r", "values": { "commit.defaultTemplateId": "abc" } }] }),
        );
        settle(&h.settings);
        assert_eq!(
            h.settings
                .get(setting::COMMIT_DEFAULT_TEMPLATE_ID, &rrepo("/r")),
            Some("abc".to_owned())
        );
        assert!(
            seen.seen()
                .contains(&changed(SettingsChangeScope::Repo, &[], None))
        );
    }

    #[test]
    fn does_not_emit_for_its_own_writes_via_the_watcher() {
        let h = loaded();
        let seen = track(&h.settings);
        h.set_theme("light", &app()).unwrap();
        settle(&h.settings);
        assert_eq!(
            seen.seen(),
            [changed(SettingsChangeScope::App, &["ui.theme"], None)]
        );
    }

    #[test]
    fn dispose_stops_reloading_and_is_idempotent() {
        let h = loaded();
        h.settings.dispose();
        h.settings.dispose();
        ext(
            &h.store,
            NAMES.app,
            &json!({ "schemaVersion": 1, "values": { "ui.theme": "light" } }),
        );
        settle(&h.settings);
        assert_eq!(h.theme(), "dark");
    }

    #[test]
    fn logs_a_failed_reload() {
        let h = loaded();
        let logger = RecordingLogger::new();
        let _g = logger.install();
        h.store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
        ext(
            &h.store,
            NAMES.app,
            &json!({ "schemaVersion": 1, "values": {} }),
        );
        settle(&h.settings);
        let found = logger.find("settings reload failed");
        assert_eq!(found.len(), 1);
    }
}

mod keybindings {
    use super::*;

    #[test]
    fn start_with_the_defaults() {
        let h = loaded();
        let r = h.settings.keybindings().resolve();
        assert!(r.bindings.len() > 30);
        assert!(r.conflicts.is_empty());
    }

    #[test]
    fn set_user_persists_resolves_per_platform_and_emits() {
        let h = loaded_with(HarnessOptions {
            platform: Some(Platform::Darwin),
            ..HarnessOptions::default()
        });
        let seen = track(&h.settings);
        run(h
            .settings
            .keybindings()
            .set_user(&[json!({ "key": "mod+k", "command": "my.cmd" })], &o()))
        .unwrap();
        let chord = h
            .settings
            .keybindings()
            .resolve()
            .bindings
            .into_iter()
            .find(|b| b.command == "my.cmd")
            .map(|b| b.chord);
        assert_eq!(chord.as_deref(), Some("meta+k"));
        assert_eq!(
            seen.seen(),
            [changed(SettingsChangeScope::Keybindings, &[], None)]
        );
        assert_eq!(
            stored(&h.store, NAMES.keybindings).unwrap()["bindings"],
            json!([{ "key": "mod+k", "command": "my.cmd" }])
        );
    }

    #[test]
    fn set_user_rejects_invalid_entries_and_keeps_the_old_list() {
        let h = loaded();
        let k = h.settings.keybindings();
        run(k.set_user(&[json!({ "key": "ctrl+k", "command": "a" })], &o())).unwrap();
        assert_eq!(
            code(run(k.set_user(
                &[
                    json!({ "key": "ctrl+k", "command": "a" }),
                    json!({ "key": "ctrl+", "command": "b" }),
                ],
                &o()
            ))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(k.user(), [json!({ "key": "ctrl+k", "command": "a" })]);
    }

    #[test]
    fn import_jsonc_accepts_comments_and_returns_the_resolution_with_conflicts() {
        let h = loaded();
        let r = run(h.settings.keybindings().import_jsonc(
            "// mine\n[\n  { \"key\": \"ctrl+k\", \"command\": \"a\" }, // first\n  { \"key\": \"ctrl+k\", \"command\": \"b\" },\n]",
            &o(),
        ))
        .unwrap();
        assert_eq!(
            r.conflicts,
            [KeybindingConflict {
                chord: "ctrl+k".into(),
                when: None,
                kind: KeybindingConflictKind::Duplicate,
                commands: vec!["a".into(), "b".into()],
                with: None,
            }]
        );
    }

    #[test]
    fn import_jsonc_rejects_non_arrays_and_syntax_errors() {
        let h = loaded();
        let k = h.settings.keybindings();
        assert_eq!(
            code(run(k.import_jsonc("{\"key\":\"x\"}", &o()))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(code(run(k.import_jsonc("[{", &o()))), ErrorCode::ParseError);
    }

    #[test]
    fn export_jsonc_round_trips_through_import_jsonc() {
        let h = loaded();
        let list = vec![
            json!({ "key": "ctrl+k ctrl+c", "command": "x", "when": "a && b" }),
            json!({ "key": "ctrl+s", "command": "-stage.all" }),
        ];
        run(h.settings.keybindings().set_user(&list, &o())).unwrap();
        let text = h.settings.keybindings().export_jsonc();
        assert!(text.starts_with("//"));
        let other = loaded();
        run(other.settings.keybindings().import_jsonc(&text, &o())).unwrap();
        assert_eq!(other.settings.keybindings().user(), list);
    }

    #[test]
    fn export_jsonc_matches_the_ts_layout() {
        // `JSON.stringify(bindings, null, 2)` after a comment line.
        let h = loaded();
        assert_eq!(
            h.settings.keybindings().export_jsonc(),
            "// Gitaverse keybindings: entries override the defaults; \"-command\" removes a binding.\n[]\n"
        );
        run(h.settings.keybindings().set_user(
            &[json!({ "key": "ctrl+k", "command": "x", "args": { "a": [1] } })],
            &o(),
        ))
        .unwrap();
        let text = h.settings.keybindings().export_jsonc();
        assert!(text.ends_with(
            "[\n  {\n    \"key\": \"ctrl+k\",\n    \"command\": \"x\",\n    \"args\": {\n      \"a\": [\n        1\n      ]\n    }\n  }\n]\n"
        ));
    }

    #[test]
    fn live_reloads_a_hand_edited_keybindings_document_and_tolerates_invalid_entries() {
        let h = loaded();
        let seen = track(&h.settings);
        ext(
            &h.store,
            NAMES.keybindings,
            &json!({
                "schemaVersion": 1,
                "bindings": [{ "key": "ctrl+9", "command": "live" }, "junk", { "key": "zzz", "command": "bad" }],
            }),
        );
        settle(&h.settings);
        let r = h.settings.keybindings().resolve();
        assert!(r.bindings.iter().any(|b| b.command == "live"));
        assert_eq!(r.issues.iter().map(|i| i.index).collect::<Vec<_>>(), [1, 2]);
        assert!(
            seen.seen()
                .contains(&changed(SettingsChangeScope::Keybindings, &[], None))
        );
    }

    #[test]
    fn flags_user_commands_the_host_does_not_know() {
        let h = loaded_with(HarnessOptions {
            known_commands: Some(vec!["known.cmd".into()]),
            ..HarnessOptions::default()
        });
        run(h.settings.keybindings().set_user(
            &[
                json!({ "key": "ctrl+1", "command": "known.cmd" }),
                json!({ "key": "ctrl+2", "command": "mystery.cmd" }),
            ],
            &o(),
        ))
        .unwrap();
        assert_eq!(h.settings.keybindings().unknown_commands(), ["mystery.cmd"]);
        let none = loaded();
        assert!(none.settings.keybindings().unknown_commands().is_empty());
    }

    #[test]
    fn removing_a_default_via_command_works_end_to_end() {
        let h = loaded();
        run(h.settings.keybindings().set_user(
            &[json!({ "key": "mod+p", "command": "-palette.open" })],
            &o(),
        ))
        .unwrap();
        assert!(
            !h.settings
                .keybindings()
                .resolve()
                .bindings
                .iter()
                .any(|b| b.command == "palette.open")
        );
    }
}

mod themes {
    use super::*;

    fn theme_file(overrides: &Value) -> String {
        let mut base = json!({
            "id": "solar",
            "name": "Solar",
            "base": "light",
            "colors": { "--ga-bg": "#fdf6e3" },
        });
        if let (Some(b), Some(o)) = (base.as_object_mut(), overrides.as_object()) {
            for (k, v) in o {
                b.insert(k.clone(), v.clone());
            }
        }
        base.to_string()
    }

    fn import(h: &SettingsHarness, overrides: &Value) -> Result<CustomTheme> {
        run(h
            .settings
            .themes()
            .import_file(&theme_file(overrides), &o()))
    }

    #[test]
    fn lists_built_ins_first_then_custom_themes() {
        let h = loaded();
        import(&h, &json!({})).unwrap();
        let ids: Vec<String> = h
            .settings
            .themes()
            .list()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, ["light", "dark", "high-contrast", "solar"]);
    }

    #[test]
    fn imports_replaces_by_id_and_removes() {
        let h = loaded();
        let seen = track(&h.settings);
        import(&h, &json!({})).unwrap();
        import(&h, &json!({ "name": "Solar 2" })).unwrap();
        assert_eq!(h.settings.themes().custom().len(), 1);
        assert_eq!(h.settings.themes().resolve("solar").name, "Solar 2");
        run(h.settings.themes().remove("solar", &o())).unwrap();
        assert!(h.settings.themes().custom().is_empty());
        let events = seen.seen();
        assert!(
            events
                .iter()
                .all(|SettingsEvent::Changed { scope, .. }| *scope == SettingsChangeScope::Themes)
        );
        assert_eq!(events.len(), 3);
    }

    #[test]
    fn rejects_invalid_theme_files_and_reserved_ids() {
        let h = loaded();
        assert_eq!(
            code(import(&h, &json!({ "id": "dark" }))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(import(&h, &json!({ "colors": { "--x": "url(x)" } }))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(run(h.settings.themes().import_file("{", &o()))),
            ErrorCode::ParseError
        );
        assert_eq!(
            code(run(h.settings.themes().remove("dark", &o()))),
            ErrorCode::InvalidArgument
        );
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn removing_an_unknown_theme_is_a_no_op() {
        let h = loaded();
        run(h.settings.themes().remove("ghost", &o())).unwrap();
        assert!(h.store.writes().is_empty());
    }

    #[test]
    fn active_honours_sync_with_the_os_scheme_and_falls_back_for_a_removed_theme() {
        let h = loaded();
        import(&h, &json!({})).unwrap();
        let s = &h.settings;
        run(s.set(setting::UI_THEME_SYNC, &true, &app())).unwrap();
        run(s.set(setting::UI_THEME_DARK, &"solar".to_owned(), &app())).unwrap();
        let active = |scheme| s.themes().active(scheme, &none()).id;
        assert_eq!(active(SystemColourScheme::Dark), "solar");
        assert_eq!(active(SystemColourScheme::Light), "light");
        run(s.themes().remove("solar", &o())).unwrap();
        assert_eq!(active(SystemColourScheme::Dark), "dark");
        run(s.set(setting::UI_THEME_SYNC, &false, &app())).unwrap();
        h.set_theme("high-contrast", &app()).unwrap();
        assert_eq!(active(SystemColourScheme::Dark), "high-contrast");
    }

    #[test]
    fn limits_the_number_of_custom_themes() {
        let h = loaded();
        for i in 0..MAX_CUSTOM_THEMES {
            import(&h, &json!({ "id": format!("t{i}") })).unwrap();
        }
        assert_eq!(
            code(import(&h, &json!({ "id": "one-too-many" }))),
            ErrorCode::InvalidArgument
        );
        import(&h, &json!({ "id": "t5", "name": "Replaced" })).unwrap();
    }

    #[test]
    fn live_reload_picks_up_an_edited_theme_and_skips_invalid_or_duplicate_stored_themes() {
        let h = loaded();
        let logger = RecordingLogger::new();
        let _g = logger.install();
        let good = json!({ "id": "one", "name": "One", "base": "dark", "colors": {} });
        ext(
            &h.store,
            NAMES.themes,
            &json!({
                "schemaVersion": 1,
                "themes": [
                    good,
                    good,
                    { "id": "dark", "name": "x", "base": "dark", "colors": {} },
                    { "id": "bad", "name": "", "base": "dark", "colors": {} },
                    5,
                ],
            }),
        );
        settle(&h.settings);
        let ids: Vec<String> = h
            .settings
            .themes()
            .custom()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, ["one"]);
        assert_eq!(logger.find("ignoring invalid saved theme").len(), 4);
    }
}

mod rust_only {
    use super::*;

    fn assert_send<T: Send>(_: &T) {}

    #[test]
    fn services_are_send_and_sync_and_futures_are_send() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<SettingsService>();
        let h = loaded();
        let w = app();
        let light = "light".to_owned();
        let set = h.settings.set(setting::UI_THEME, &light, &w);
        assert_send(&set);
        let call = CallOptions::default();
        let load = h.settings.load(&call);
        assert_send(&load);
        drop((set, load));
    }

    #[test]
    fn document_names_and_event_names_match_ts() {
        assert_eq!(NAMES.app, "settings/app");
        assert_eq!(NAMES.repos, "settings/repos");
        assert_eq!(NAMES.keybindings, "settings/keybindings");
        assert_eq!(NAMES.themes, "settings/themes");
        assert_eq!(
            changed(SettingsChangeScope::Themes, &[], None).name(),
            "settings.changed"
        );
        assert_eq!(
            serde_json::to_value([
                SettingsChangeScope::App,
                SettingsChangeScope::Repo,
                SettingsChangeScope::Profile,
                SettingsChangeScope::Keybindings,
                SettingsChangeScope::Themes,
            ])
            .unwrap(),
            json!(["app", "repo", "profile", "keybindings", "themes"])
        );
    }

    #[test]
    fn documents_round_trip_the_ts_json() {
        let h = loaded();
        h.set_default_template("x", &wrepo("/r")).unwrap();
        h.set_theme("light", &app()).unwrap();
        assert_eq!(
            stored(&h.store, NAMES.repos).unwrap(),
            json!({ "schemaVersion": 1, "repos": [{ "key": "/r", "values": { "commit.defaultTemplateId": "x" } }] })
        );
        assert_eq!(
            stored(&h.store, NAMES.app).unwrap(),
            json!({ "schemaVersion": 1, "values": { "ui.theme": "light" } })
        );
    }

    #[test]
    fn run_reloads_until_cancelled_and_ends_on_dispose() {
        let h = loaded();
        let cancel = CancellationToken::new();
        let settings = Arc::clone(&h.settings);
        let store = Arc::clone(&h.store);
        let token = cancel.clone();
        run(async move {
            let driver = async {
                ext(
                    &store,
                    NAMES.app,
                    &json!({ "schemaVersion": 1, "values": { "ui.theme": "light" } }),
                );
                futures_lite::future::yield_now().await;
                futures_lite::future::yield_now().await;
                assert_eq!(settings.get(setting::UI_THEME, &none()), "light");
                token.cancel();
            };
            futures_lite::future::zip(settings.run(cancel), driver).await;
        });
        let h2 = loaded();
        h2.settings.dispose();
        run(h2.settings.run(CancellationToken::new()));
    }

    #[test]
    fn a_stale_write_is_retried_after_another_instance_won() {
        let h = loaded();
        let other = loaded_on(&h.store);
        other.set_theme("high-contrast", &app()).unwrap();
        run(h
            .settings
            .set(setting::UI_AVATARS, &UiAvatarStyle::Initials, &app()))
        .unwrap();
        assert_eq!(
            stored(&h.store, NAMES.app).unwrap()["values"],
            json!({ "ui.theme": "high-contrast", "ui.avatars": "initials" })
        );
        assert_eq!(h.theme(), "high-contrast");
    }

    #[test]
    fn get_resolved_value_serves_untyped_callers() {
        let h = loaded();
        h.set_theme("light", &app()).unwrap();
        assert_eq!(
            h.settings.get_resolved_value(SettingKey::UiTheme, &none()),
            ResolvedSetting {
                value: json!("light"),
                origin: SettingOrigin::App
            }
        );
        assert_eq!(
            serde_json::to_value(h.settings.get_resolved(setting::UI_THEME, &none())).unwrap(),
            json!({ "value": "light", "origin": "app" })
        );
    }
}
