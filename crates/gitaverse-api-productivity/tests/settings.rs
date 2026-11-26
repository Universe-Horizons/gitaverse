//! Methods of settings, keybindings, themes, profiles and notifications over in-memory
//! services (port of `settings.test.ts`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, JsonValue, NoParams};
use gitaverse_api_productivity::methods::{
    KeybindingsExport, KeybindingsImport, KeybindingsResolve, KeybindingsSetUser,
    NotificationsNotify, NotificationsReset, ProfilesCreate, ProfilesGet, ProfilesList,
    ProfilesRemove, ProfilesSwitch, ProfilesUpdate, SettingsDefinitions, SettingsGet,
    SettingsGetAll, SettingsReset, SettingsSet, ThemesActive, ThemesGet, ThemesList,
};
use gitaverse_api_productivity::{
    KeybindingSourceDto, KeybindingsImportParams, KeybindingsSetUserParams,
    NotificationsNotifyParams, NotificationsNotifyResult, ProfilesCreateParams, ProfilesGetParams,
    ProfilesRemoveParams, ProfilesSwitchParams, ProfilesUpdateParams, ProfilesUpdatePatch,
    RequestMessage, SettingEntryDto, SettingsGetAllParams, SettingsGetParams, SettingsSetParams,
    ThemesActiveParams, ThemesGetParams,
};
use gitaverse_application::{
    NotificationSeverity, ProfileAvatar, ProfileIdentity, ProfileIntegration, ProfileSigningFormat,
    SETTING_KEYS, SettingOrigin, SuppressionReason, SystemColourScheme,
};
use gitaverse_kernel::ErrorCode;
use serde_json::{Value, json};
use support::unit_rig::{Omit, boot, boot_without};
use support::{code_of, must, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn get_params(key: &str, repo_id: Option<&str>) -> SettingsGetParams {
    SettingsGetParams {
        key: key.to_owned(),
        repo_id: repo_id.map(str::to_owned),
    }
}

fn set_params(key: &str, value: Value, repo_id: Option<&str>) -> SettingsSetParams {
    SettingsSetParams {
        key: key.to_owned(),
        value: Some(JsonValue::from(value)),
        repo_id: repo_id.map(str::to_owned),
    }
}

async fn get(c: &ApiClient, key: &str, repo_id: Option<&str>) -> Result<SettingEntryDto, ErrorDto> {
    c.call::<SettingsGet>(get_params(key, repo_id), &o()).await
}

async fn set(
    c: &ApiClient,
    key: &str,
    value: Value,
    repo_id: Option<&str>,
) -> Result<(), ErrorDto> {
    c.call::<SettingsSet>(set_params(key, value, repo_id), &o())
        .await
        .map(drop)
}

async fn reset(c: &ApiClient, key: &str, repo_id: Option<&str>) -> Result<(), ErrorDto> {
    c.call::<SettingsReset>(get_params(key, repo_id), &o())
        .await
        .map(drop)
}

fn v(value: Value) -> JsonValue {
    JsonValue::from(value)
}

// --- settings -----------------------------------------------------------------------------------

#[test]
fn reads_defaults_app_values_and_repository_overrides_with_their_origin() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let (c, repo) = (&rig.client, Some(rig.repo_id.as_str()));
        let theme = must(get(c, "ui.theme", None).await);
        assert_eq!(
            theme,
            SettingEntryDto {
                key: "ui.theme".into(),
                value: v(json!("dark")),
                origin: SettingOrigin::Default
            }
        );
        must(set(c, "ui.theme", json!("light"), None).await);
        let theme = must(get(c, "ui.theme", None).await);
        assert_eq!(
            (theme.value, theme.origin),
            (v(json!("light")), SettingOrigin::App)
        );

        must(set(c, "tools.editor", json!({ "preset": "vscode" }), repo).await);
        let editor = must(get(c, "tools.editor", repo).await);
        assert_eq!(editor.value.get("preset"), Some(&v(json!("vscode"))));
        assert_eq!(editor.origin, SettingOrigin::Repo);
        // Without the repository the override does not apply.
        let editor = must(get(c, "tools.editor", None).await);
        assert_eq!(editor.value.get("preset"), Some(&v(json!("auto"))));
        assert_eq!(editor.origin, SettingOrigin::Default);
        rig.dispose().await;
    });
}

#[test]
fn reset_removes_the_override_of_the_scope() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let (c, repo) = (&rig.client, Some(rig.repo_id.as_str()));
        must(set(c, "ui.avatars", json!("initials"), None).await);
        must(reset(c, "ui.avatars", None).await);
        assert_eq!(
            must(get(c, "ui.avatars", None).await).origin,
            SettingOrigin::Default
        );
        must(set(c, "tools.diff", json!({ "preset": "meld" }), repo).await);
        must(reset(c, "tools.diff", repo).await);
        assert_eq!(
            must(get(c, "tools.diff", repo).await).origin,
            SettingOrigin::Default
        );
        rig.dispose().await;
    });
}

#[test]
fn refuses_unknown_keys_invalid_values_and_keys_not_allowed_per_repository() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let (c, repo) = (&rig.client, Some(rig.repo_id.as_str()));
        assert_eq!(
            code_of(get(c, "nope.nope", None).await),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code_of(set(c, "nope.nope", json!(1), None).await),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code_of(reset(c, "nope.nope", None).await),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code_of(set(c, "ui.theme", json!(42), None).await),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code_of(set(c, "ui.avatars", json!("initials"), repo).await),
            ErrorCode::InvalidArgument
        );
        // Nothing was stored by the refused writes.
        assert_eq!(
            must(get(c, "ui.theme", None).await).origin,
            SettingOrigin::Default
        );
        rig.dispose().await;
    });
}

#[test]
fn prototype_looking_keys_are_unknown_keys_not_lookups() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for key in ["__proto__", "constructor", "toString", "hasOwnProperty"] {
            assert_eq!(
                code_of(get(&rig.client, key, None).await),
                ErrorCode::InvalidArgument,
                "{key}"
            );
            assert_eq!(
                code_of(set(&rig.client, key, json!(1), None).await),
                ErrorCode::InvalidArgument,
                "{key}"
            );
        }
        rig.dispose().await;
    });
}

#[test]
fn an_unknown_repository_is_not_found_for_every_repository_scoped_call() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        let repo = Some("r-404");
        assert_eq!(code_of(get(c, "ui.theme", repo).await), ErrorCode::NotFound);
        let all = c
            .call::<SettingsGetAll>(
                SettingsGetAllParams {
                    repo_id: Some("r-404".into()),
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(all), ErrorCode::NotFound);
        assert_eq!(
            code_of(set(c, "tools.diff", json!({ "preset": "a" }), repo).await),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(reset(c, "tools.diff", repo).await),
            ErrorCode::NotFound
        );
        let active = c
            .call::<ThemesActive>(
                ThemesActiveParams {
                    system: SystemColourScheme::Dark,
                    repo_id: Some("r-404".into()),
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(active), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn get_all_lists_every_catalogue_key_once_with_its_resolved_value() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        must(set(&rig.client, "ui.avatars", json!("initials"), None).await);
        let r = must(
            rig.client
                .call::<SettingsGetAll>(SettingsGetAllParams::default(), &o())
                .await,
        );
        let keys: Vec<&str> = r.settings.iter().map(|s| s.key.as_str()).collect();
        let expected: Vec<&str> = SETTING_KEYS.iter().map(|k| k.as_str()).collect();
        assert_eq!(keys, expected);
        let avatars = r.settings.iter().find(|s| s.key == "ui.avatars").unwrap();
        assert_eq!(avatars.value, v(json!("initials")));
        assert_eq!(avatars.origin, SettingOrigin::App);
        rig.dispose().await;
    });
}

#[test]
fn definitions_list_defaults_and_scopes() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(
            rig.client
                .call::<SettingsDefinitions>(NoParams {}, &o())
                .await,
        );
        assert_eq!(r.definitions.len(), SETTING_KEYS.len());
        let theme = r.definitions.iter().find(|d| d.key == "ui.theme").unwrap();
        assert_eq!(theme.default, v(json!("dark")));
        assert!(theme.profile);
        assert!(!theme.repo);
        assert!(
            r.definitions
                .iter()
                .find(|d| d.key == "tools.editor")
                .unwrap()
                .repo
        );
        rig.dispose().await;
    });
}

#[test]
fn answers_unsupported_for_every_settings_method_without_the_service() {
    run(|spawn| async move {
        let rig = boot_without(&spawn, &[Omit::Settings]).await;
        let c = &rig.client;
        let unsupported = ErrorCode::Unsupported;
        assert_eq!(code_of(get(c, "ui.theme", None).await), unsupported);
        assert_eq!(
            code_of(
                c.call::<SettingsGetAll>(SettingsGetAllParams::default(), &o())
                    .await
            ),
            unsupported
        );
        assert_eq!(
            code_of(set(c, "ui.theme", json!("dark"), None).await),
            unsupported
        );
        assert_eq!(code_of(reset(c, "ui.theme", None).await), unsupported);
        assert_eq!(
            code_of(c.call::<SettingsDefinitions>(NoParams {}, &o()).await),
            unsupported
        );
        assert_eq!(
            code_of(c.call::<KeybindingsResolve>(NoParams {}, &o()).await),
            unsupported
        );
        assert_eq!(
            code_of(c.call::<KeybindingsExport>(NoParams {}, &o()).await),
            unsupported
        );
        assert_eq!(
            code_of(c.call::<ThemesList>(NoParams {}, &o()).await),
            unsupported
        );
        rig.dispose().await;
    });
}

// --- keybindings --------------------------------------------------------------------------------

fn set_user(entries: Value) -> KeybindingsSetUserParams {
    let Value::Array(list) = entries else {
        panic!("entries must be an array");
    };
    KeybindingsSetUserParams {
        entries: list.into_iter().map(JsonValue::from).collect(),
    }
}

#[test]
fn resolves_the_defaults() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(
            rig.client
                .call::<KeybindingsResolve>(NoParams {}, &o())
                .await,
        );
        assert!(r.bindings.len() > 5);
        assert!(
            r.bindings
                .iter()
                .all(|b| b.source == KeybindingSourceDto::Default)
        );
        assert!(r.issues.is_empty());
        rig.dispose().await;
    });
}

#[test]
fn stores_user_entries_and_reports_conflicts_and_the_resolution() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let before = must(
            rig.client
                .call::<KeybindingsResolve>(NoParams {}, &o())
                .await,
        );
        assert!(!before.bindings.is_empty());
        let r = must(
            rig.client
                .call::<KeybindingsSetUser>(
                    set_user(json!([{ "key": "ctrl+alt+shift+q", "command": "app.test" }])),
                    &o(),
                )
                .await,
        );
        assert!(
            r.bindings
                .iter()
                .any(|b| b.command == "app.test" && b.source == KeybindingSourceDto::User)
        );
        let exported = must(
            rig.client
                .call::<KeybindingsExport>(NoParams {}, &o())
                .await,
        );
        assert!(exported.text.contains("app.test"));
        rig.dispose().await;
    });
}

#[test]
fn refuses_invalid_entries_without_changing_anything() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let bad = rig
            .client
            .call::<KeybindingsSetUser>(set_user(json!([{ "nonsense": true }])), &o())
            .await;
        assert_eq!(code_of(bad), ErrorCode::InvalidArgument);
        let exported = must(
            rig.client
                .call::<KeybindingsExport>(NoParams {}, &o())
                .await,
        );
        assert!(!exported.text.contains("nonsense"));
        rig.dispose().await;
    });
}

#[test]
fn imports_a_jsonc_file_comments_trailing_commas_and_rejects_garbage() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let import = |text: &str| KeybindingsImportParams {
            text: text.to_owned(),
        };
        let text = "// my keys\n[\n  { \"key\": \"ctrl+alt+shift+w\", \"command\": \"app.imported\" }, // trailing\n]\n";
        let r = must(
            rig.client
                .call::<KeybindingsImport>(import(text), &o())
                .await,
        );
        assert!(r.bindings.iter().any(|b| b.command == "app.imported"));
        let garbage = rig
            .client
            .call::<KeybindingsImport>(import("{not json"), &o())
            .await;
        assert!(garbage.is_err());
        let object = rig
            .client
            .call::<KeybindingsImport>(import("{\"a\":1}"), &o())
            .await;
        assert_eq!(code_of(object), ErrorCode::InvalidArgument);
        // The earlier import is still in place after the refused ones.
        let exported = must(
            rig.client
                .call::<KeybindingsExport>(NoParams {}, &o())
                .await,
        );
        assert!(exported.text.contains("app.imported"));
        rig.dispose().await;
    });
}

// --- themes -------------------------------------------------------------------------------------

fn active(system: SystemColourScheme) -> ThemesActiveParams {
    ThemesActiveParams {
        system,
        repo_id: None,
    }
}

#[test]
fn lists_built_in_themes_resolves_them_and_picks_by_os_scheme_with_sync() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        let list = must(c.call::<ThemesList>(NoParams {}, &o()).await).themes;
        let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
        assert!(ids.contains(&"light") && ids.contains(&"dark"));
        assert!(list.iter().all(|t| t.builtin));
        let dark = must(
            c.call::<ThemesGet>(ThemesGetParams { id: "dark".into() }, &o())
                .await,
        );
        assert_eq!(dark.id, "dark");
        assert!(dark.builtin);
        assert!(dark.colors.len() > 5);
        let light = SystemColourScheme::Light;
        assert_eq!(
            must(c.call::<ThemesActive>(active(light), &o()).await).id,
            "dark"
        );
        must(set(c, "ui.themeSync", json!(true), None).await);
        assert_eq!(
            must(c.call::<ThemesActive>(active(light), &o()).await).id,
            "light"
        );
        assert_eq!(
            must(
                c.call::<ThemesActive>(active(SystemColourScheme::Dark), &o())
                    .await
            )
            .id,
            "dark"
        );
        rig.dispose().await;
    });
}

#[test]
fn an_unknown_theme_is_not_found_not_a_silent_fallback() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = rig
            .client
            .call::<ThemesGet>(
                ThemesGetParams {
                    id: "does-not-exist".into(),
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

// --- profiles -----------------------------------------------------------------------------------

fn new_profile(name: &str) -> ProfilesCreateParams {
    ProfilesCreateParams {
        name: name.to_owned(),
        identity: None,
        avatar: None,
        integrations: None,
        preferences: None,
        gitconfig_sync: None,
    }
}

#[test]
fn lists_the_default_profile_and_creates_updates_switches_and_removes() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        let list = must(c.call::<ProfilesList>(NoParams {}, &o()).await);
        assert_eq!(list.profiles.len(), 1);
        assert_eq!(
            list.active_id.as_deref(),
            Some(list.profiles[0].id.as_str())
        );

        let mut create = new_profile("Work");
        create.identity = Some(ProfileIdentity {
            name: Some("Ada Lovelace".into()),
            email: Some("ada@work.example.test".into()),
            signing_key: None,
            ..ProfileIdentity::default()
        });
        create.integrations = Some(vec![ProfileIntegration::new("github", "acct-1")]);
        create.preferences = Some(
            [("ui.avatars".to_owned(), v(json!("initials")))]
                .into_iter()
                .collect(),
        );
        create.gitconfig_sync = Some(false);
        let created = must(c.call::<ProfilesCreate>(create, &o()).await);
        assert_eq!(created.name, "Work");
        assert_eq!(created.identity.name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(
            created.identity.email.as_deref(),
            Some("ada@work.example.test")
        );
        assert_eq!(
            created.integrations,
            [ProfileIntegration::new("github", "acct-1")]
        );
        assert_eq!(created.preferences["ui.avatars"], v(json!("initials")));
        assert_eq!(created.tab_count, 0);
        assert!(!created.gitconfig_sync);
        assert_eq!(created.avatar, ProfileAvatar::Initials);
        let wire = serde_json::to_value(&created).unwrap();
        assert!(wire.get("tabs").is_none());

        let updated = must(
            c.call::<ProfilesUpdate>(
                ProfilesUpdateParams {
                    id: created.id.clone(),
                    patch: ProfilesUpdatePatch {
                        name: Some("Work 2".into()),
                        identity: Some(ProfileIdentity {
                            name: Some("Ada Lovelace".into()),
                            email: Some("ada@work.example.test".into()),
                            signing_format: Some(ProfileSigningFormat::Ssh),
                            ssh_private_key: Some("/home/ada/.ssh/id_ed25519".into()),
                            ssh_public_key: Some("/home/ada/.ssh/id_ed25519.pub".into()),
                            ..ProfileIdentity::default()
                        }),
                        ..ProfilesUpdatePatch::default()
                    },
                },
                &o(),
            )
            .await,
        );
        assert_eq!(updated.name, "Work 2");
        assert_eq!(
            updated.identity.signing_format,
            Some(ProfileSigningFormat::Ssh)
        );
        assert_eq!(
            updated.identity.ssh_public_key.as_deref(),
            Some("/home/ada/.ssh/id_ed25519.pub")
        );
        let wire = serde_json::to_value(&updated).unwrap();
        assert_eq!(wire["identity"]["signingFormat"], json!("ssh"));
        assert_eq!(
            wire["identity"]["sshPrivateKey"],
            json!("/home/ada/.ssh/id_ed25519")
        );
        assert!(updated.updated_at >= created.updated_at);

        let switched = must(
            c.call::<ProfilesSwitch>(
                ProfilesSwitchParams {
                    id: created.id.clone(),
                },
                &o(),
            )
            .await,
        );
        assert_eq!(switched.id, created.id);
        assert_eq!(
            must(c.call::<ProfilesList>(NoParams {}, &o()).await).active_id,
            Some(created.id.clone())
        );
        // The profile's preferences now layer over the app scope.
        let avatars = must(get(c, "ui.avatars", None).await);
        assert_eq!(avatars.value, v(json!("initials")));
        assert_eq!(avatars.origin, SettingOrigin::Profile);

        // The active profile cannot be removed; another can.
        let removing = c
            .call::<ProfilesRemove>(
                ProfilesRemoveParams {
                    id: created.id.clone(),
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(removing), ErrorCode::InvalidArgument);
        must(
            c.call::<ProfilesSwitch>(
                ProfilesSwitchParams {
                    id: list.profiles[0].id.clone(),
                },
                &o(),
            )
            .await,
        );
        must(
            c.call::<ProfilesRemove>(
                ProfilesRemoveParams {
                    id: created.id.clone(),
                },
                &o(),
            )
            .await,
        );
        assert_eq!(
            must(c.call::<ProfilesList>(NoParams {}, &o()).await)
                .profiles
                .len(),
            1
        );
        rig.dispose().await;
    });
}

#[test]
fn refuses_duplicates_invalid_preferences_and_unknown_ids() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        must(c.call::<ProfilesCreate>(new_profile("Dup"), &o()).await);
        assert_eq!(
            code_of(c.call::<ProfilesCreate>(new_profile("dup"), &o()).await),
            ErrorCode::InvalidArgument
        );
        let mut bad = new_profile("P2");
        bad.preferences = Some([("ui.theme".to_owned(), v(json!(5)))].into_iter().collect());
        assert_eq!(
            code_of(c.call::<ProfilesCreate>(bad, &o()).await),
            ErrorCode::InvalidArgument
        );
        let nope = || "nope".to_owned();
        assert_eq!(
            code_of(
                c.call::<ProfilesGet>(ProfilesGetParams { id: nope() }, &o())
                    .await
            ),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(
                c.call::<ProfilesUpdate>(
                    ProfilesUpdateParams {
                        id: nope(),
                        patch: ProfilesUpdatePatch::default()
                    },
                    &o()
                )
                .await
            ),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(
                c.call::<ProfilesSwitch>(ProfilesSwitchParams { id: nope() }, &o())
                    .await
            ),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(
                c.call::<ProfilesRemove>(ProfilesRemoveParams { id: nope() }, &o())
                    .await
            ),
            ErrorCode::NotFound
        );
        rig.dispose().await;
    });
}

#[test]
fn get_returns_one_profile_and_never_any_credential_member() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let created = must(
            rig.client
                .call::<ProfilesCreate>(new_profile("Solo"), &o())
                .await,
        );
        let got = must(
            rig.client
                .call::<ProfilesGet>(
                    ProfilesGetParams {
                        id: created.id.clone(),
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(got, created);
        let text = serde_json::to_string(&got).unwrap().to_lowercase();
        assert!(!text.contains("token") && !text.contains("password") && !text.contains("secret"));
        rig.dispose().await;
    });
}

#[test]
fn profiles_answer_unsupported_without_the_service() {
    run(|spawn| async move {
        let rig = boot_without(&spawn, &[Omit::Profiles]).await;
        assert_eq!(
            code_of(rig.client.call::<ProfilesList>(NoParams {}, &o()).await),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code_of(
                rig.client
                    .call::<ProfilesCreate>(new_profile("x"), &o())
                    .await
            ),
            ErrorCode::Unsupported
        );
        rig.dispose().await;
    });
}

// --- notifications ------------------------------------------------------------------------------

fn note() -> NotificationsNotifyParams {
    NotificationsNotifyParams {
        severity: NotificationSeverity::Info,
        source: "plugin.demo".into(),
        title: None,
        message: RequestMessage {
            key: "demo.hello".into(),
            fallback: "Hello".into(),
            params: None,
        },
        dedupe_key: None,
        data: None,
    }
}

async fn notify(c: &ApiClient, p: NotificationsNotifyParams) -> NotificationsNotifyResult {
    must(c.call::<NotificationsNotify>(p, &o()).await)
}

#[test]
fn delivers_then_suppresses_a_duplicate_inside_the_window() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let first = notify(&rig.client, note()).await;
        assert!(first.delivered);
        assert!(first.id.is_some());
        let second = notify(&rig.client, note()).await;
        assert_eq!(
            second,
            NotificationsNotifyResult {
                delivered: false,
                id: None,
                reason: Some(SuppressionReason::Duplicate)
            }
        );
        rig.dispose().await;
    });
}

#[test]
fn suppresses_by_policy_disabled_below_the_minimum_muted_source() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let c = &rig.client;
        must(set(c, "notifications.minSeverity", json!("warning"), None).await);
        assert_eq!(
            notify(c, note()).await.reason,
            Some(SuppressionReason::BelowMinimum)
        );
        let error = NotificationsNotifyParams {
            severity: NotificationSeverity::Error,
            ..note()
        };
        assert!(notify(c, error.clone()).await.delivered);
        must(
            set(
                c,
                "notifications.mutedSources",
                json!(["plugin.demo"]),
                None,
            )
            .await,
        );
        let muted = NotificationsNotifyParams {
            dedupe_key: Some("k2".into()),
            ..error
        };
        assert_eq!(
            notify(c, muted).await.reason,
            Some(SuppressionReason::MutedSource)
        );
        must(set(c, "notifications.enabled", json!(false), None).await);
        let other = NotificationsNotifyParams {
            source: "other".into(),
            ..note()
        };
        assert_eq!(
            notify(c, other).await.reason,
            Some(SuppressionReason::Disabled)
        );
        rig.dispose().await;
    });
}

#[test]
fn reset_forgets_duplicates() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        notify(&rig.client, note()).await;
        assert!(!notify(&rig.client, note()).await.delivered);
        must(
            rig.client
                .call::<NotificationsReset>(NoParams {}, &o())
                .await,
        );
        assert!(notify(&rig.client, note()).await.delivered);
        rig.dispose().await;
    });
}

#[test]
fn notifications_answer_unsupported_without_the_service() {
    run(|spawn| async move {
        let rig = boot_without(&spawn, &[Omit::Notifications]).await;
        assert_eq!(
            code_of(rig.client.call::<NotificationsNotify>(note(), &o()).await),
            ErrorCode::Unsupported
        );
        assert_eq!(
            code_of(
                rig.client
                    .call::<NotificationsReset>(NoParams {}, &o())
                    .await
            ),
            ErrorCode::Unsupported
        );
        rig.dispose().await;
    });
}
