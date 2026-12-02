//! Port of `settings/settings-model.test.ts`.

use std::collections::BTreeSet;

use gitaverse_kernel::{DetailValue, ErrorCode};
use serde_json::json;

use super::*;

fn ok(key: SettingKey, v: &Value) -> bool {
    key.definition().check(v).is_ok()
}

mod catalogue {
    use super::*;

    #[test]
    fn every_default_satisfies_its_own_schema() {
        for key in SETTING_KEYS {
            let d = key.definition();
            let parsed = d.check(&d.default_value);
            assert_eq!(parsed.as_ref().ok(), Some(&d.default_value), "{key}");
        }
    }

    #[test]
    fn every_default_decodes_to_its_typed_value() {
        // The typed side of the catalogue (TS checked it with the compiler).
        assert_eq!(setting::UI_THEME.default_value(), "dark");
        assert!(!setting::UI_THEME_SYNC.default_value());
        assert_eq!(setting::UI_THEME_LIGHT.default_value(), "light");
        assert_eq!(setting::UI_THEME_DARK.default_value(), "dark");
        assert_eq!(setting::UI_AVATARS.default_value(), UiAvatarStyle::Avatars);
        assert_eq!(
            setting::UI_NOTIFICATION_POSITION.default_value(),
            NotificationPosition::BottomRight
        );
        assert!(setting::UI_HIDDEN_PANELS.default_value().is_empty());
        assert_eq!(setting::UI_DIFF_LAYERS.default_value(), Vec::new());
        assert!(setting::UI_DIFF_TESTS_NESTED.default_value());
        assert_eq!(setting::LOCALE_LANGUAGE.default_value(), "system");
        assert_eq!(
            setting::LOCALE_DATE_FORMAT.default_value(),
            LocaleDateFormat::Locale
        );
        assert_eq!(
            setting::LOCALE_TIME_FORMAT.default_value(),
            LocaleTimeFormat::Locale
        );
        assert_eq!(
            setting::LOCALE_TIME_ZONE.default_value(),
            LocaleTimeZone::Local
        );
        for kind in TOOL_KINDS {
            assert_eq!(kind.setting().default_value(), ToolSelection::auto());
        }
        assert!(setting::COMMIT_TEMPLATES.default_value().is_empty());
        assert_eq!(setting::COMMIT_DEFAULT_TEMPLATE_ID.default_value(), None);
        assert!(setting::NOTIFICATIONS_ENABLED.default_value());
        assert_eq!(
            setting::NOTIFICATIONS_MIN_SEVERITY.default_value(),
            NotificationSeverity::Info
        );
        assert_eq!(
            setting::NOTIFICATIONS_ROUTES.default_value(),
            NotificationRoutes::default()
        );
        assert_eq!(
            setting::NOTIFICATIONS_DEDUPE_WINDOW_MS.default_value(),
            5000
        );
        assert!(
            setting::NOTIFICATIONS_MUTED_SOURCES
                .default_value()
                .is_empty()
        );
    }

    #[test]
    fn keys_are_dotted_and_unique_and_cover_the_f136_f146_areas() {
        let unique: BTreeSet<&str> = SETTING_KEYS.iter().map(|k| k.as_str()).collect();
        assert_eq!(unique.len(), SETTING_KEYS.len());
        for k in SETTING_KEYS {
            let (section, name) = k.as_str().split_once('.').unwrap();
            assert!(!section.is_empty() && section.bytes().all(|b| b.is_ascii_lowercase()));
            assert!(!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic()));
            assert_eq!(SettingKey::parse(k.as_str()), Some(k));
        }
        for prefix in [
            "ui.",
            "analysis.",
            "locale.",
            "tools.",
            "commit.",
            "notifications.",
        ] {
            assert!(SETTING_KEYS.iter().any(|k| k.as_str().starts_with(prefix)));
        }
        for kind in TOOL_KINDS {
            assert!(is_setting_key(&format!("tools.{}", kind.as_str())));
            assert_eq!(
                kind.setting().key().as_str(),
                format!("tools.{}", kind.as_str())
            );
        }
    }

    #[test]
    fn is_setting_key_rejects_prototype_names_and_unknowns() {
        for k in ["constructor", "__proto__", "toString", "ui", "ui.nope", ""] {
            assert!(!is_setting_key(k), "{k}");
        }
    }

    #[test]
    fn commit_settings_are_repo_scoped_tools_are_profile_and_repo_scoped_ui_is_profile_scoped() {
        let templates = SettingKey::CommitTemplates.definition();
        assert!(templates.repo);
        assert!(!templates.profile);
        let diff = SettingKey::ToolsDiff.definition();
        assert!(diff.repo && diff.profile);
        let theme = SettingKey::UiTheme.definition();
        assert!(!theme.repo && theme.profile);
    }

    #[test]
    fn default_notification_routes_put_errors_on_both_channels() {
        assert_eq!(
            SettingKey::NotificationsRoutes.definition().default_value,
            json!({ "info": "toast", "success": "toast", "warning": "toast", "error": "both" })
        );
        assert_eq!(
            serde_json::to_value(NotificationRoutes::default()).unwrap(),
            SettingKey::NotificationsRoutes.definition().default_value
        );
    }
}

mod tool_selection_schema {
    use super::*;

    fn parses(v: &Value) -> bool {
        ToolSelection::from_value(v).is_ok()
    }

    #[test]
    fn defaults_the_preset_to_auto() {
        assert_eq!(
            ToolSelection::from_value(&json!({})).unwrap(),
            ToolSelection::auto()
        );
        assert_eq!(
            serde_json::to_value(ToolSelection::auto()).unwrap(),
            json!({ "preset": "auto" })
        );
    }

    #[test]
    fn requires_a_template_for_custom_and_forbids_it_otherwise() {
        assert!(!parses(&json!({ "preset": "custom" })));
        assert!(!parses(&json!({ "preset": "vscode", "template": "x" })));
        assert!(parses(&json!({
            "preset": "custom",
            "template": "alacritty --working-directory \"{repo}\"",
        })));
    }

    #[test]
    fn validates_the_custom_template() {
        for template in ["\"unterminated", "{repo} x", "t {bogus}", ""] {
            assert!(
                !parses(&json!({ "preset": "custom", "template": template })),
                "{template}"
            );
        }
    }

    #[test]
    fn rejects_bad_preset_ids_and_unknown_keys() {
        for preset in ["Has Space", "../x", "", &"a".repeat(50)] {
            assert!(!parses(&json!({ "preset": preset })), "{preset}");
        }
        assert!(!parses(&json!({ "preset": "auto", "extra": 1 })));
        assert_eq!(
            ToolSelection::from_value(&json!({ "preset": "auto", "extra": 1 }))
                .unwrap_err()
                .code(),
            ErrorCode::InvalidArgument
        );
    }
}

mod specific_schemas {
    use super::*;

    #[test]
    fn locale_language_accepts_system_and_canonical_tags_only() {
        for good in ["system", "en", "en-US", "de-DE", "zh-Hant-TW", "pt-BR"] {
            assert!(ok(SettingKey::LocaleLanguage, &json!(good)), "{good}");
        }
        for bad in ["", "en_US", &"x".repeat(40), "e", "!!"] {
            assert!(!ok(SettingKey::LocaleLanguage, &json!(bad)), "{bad}");
        }
    }

    #[test]
    fn notifications_dedupe_window_ms_is_a_bounded_integer() {
        let k = SettingKey::NotificationsDedupeWindowMs;
        assert!(ok(k, &json!(0)));
        assert!(ok(k, &json!(3_600_000)));
        // JSON has no NaN; `null` is what `JSON.stringify(NaN)` writes.
        for bad in [
            json!(-1),
            json!(1.5),
            json!(3_600_001),
            json!("5"),
            Value::Null,
        ] {
            assert!(!ok(k, &bad), "{bad}");
        }
    }

    #[test]
    fn ui_hidden_panels_is_limited_in_size_and_shape() {
        let k = SettingKey::UiHiddenPanels;
        assert!(ok(k, &json!(["left", "details.diff"])));
        let many: Vec<String> = (0..51).map(|i| format!("p{i}")).collect();
        assert!(!ok(k, &json!(many)));
        assert!(!ok(k, &json!(["Bad Panel"])));
    }

    #[test]
    fn commit_templates_have_a_slug_id_and_bounded_body() {
        assert!(
            CommitTemplate::from_value(&json!({ "id": "fix", "name": "Fix", "body": "x" })).is_ok()
        );
        assert!(
            CommitTemplate::from_value(&json!({ "id": "Fix", "name": "Fix", "body": "x" }))
                .is_err()
        );
        assert!(
            CommitTemplate::from_value(
                &json!({ "id": "fix", "name": "Fix", "body": "x".repeat(10_001) })
            )
            .is_err()
        );
    }
}

mod validate_values_ {
    use super::*;

    #[test]
    fn keeps_valid_known_values_and_reports_the_rest() {
        let r = validate_values(
            &json!({
                "ui.theme": "light",
                "ui.nope": 1,
                "ui.avatars": "bogus",
                "tools.diff": { "preset": "meld" },
            }),
            SettingScope::App,
        );
        assert_eq!(
            Value::Object(r.values),
            json!({ "ui.theme": "light", "tools.diff": { "preset": "meld" } })
        );
        let mut issues: Vec<String> = r
            .issues
            .iter()
            .map(|i| {
                let kind = if i.reason == "unknown setting" {
                    "unknown"
                } else {
                    "invalid"
                };
                format!("{}:{kind}", i.key)
            })
            .collect();
        issues.sort();
        assert_eq!(issues, ["ui.avatars:invalid", "ui.nope:unknown"]);
    }

    #[test]
    fn applies_zod_defaults_and_strips_nothing_valid() {
        assert_eq!(
            Value::Object(
                validate_values(&json!({ "tools.editor": {} }), SettingScope::App).values
            ),
            json!({ "tools.editor": { "preset": "auto" } })
        );
    }

    #[test]
    fn rejects_keys_outside_the_scope() {
        let profile = validate_values(&json!({ "commit.templates": [] }), SettingScope::Profile);
        assert_eq!(
            profile.issues,
            [SettingsIssue {
                key: "commit.templates".into(),
                reason: "not allowed in the profile scope".into(),
            }]
        );
        let repo = validate_values(&json!({ "ui.theme": "dark" }), SettingScope::Repo);
        assert_eq!(repo.issues[0].reason, "not allowed in the repo scope");
        assert!(
            validate_values(&json!({ "commit.templates": [] }), SettingScope::Repo)
                .issues
                .is_empty()
        );
    }

    #[test]
    fn rejects_a_non_object() {
        // TS also passed `undefined`, which JSON cannot carry.
        for raw in [Value::Null, json!([]), json!("x"), json!(3)] {
            assert_eq!(
                validate_values(&raw, SettingScope::App).issues.len(),
                1,
                "{raw}"
            );
        }
    }

    #[test]
    fn is_safe_against_prototype_pollution_keys() {
        let raw: Value =
            serde_json::from_str(r#"{"__proto__":{"polluted":true},"constructor":1}"#).unwrap();
        let r = validate_values(&raw, SettingScope::App);
        assert_eq!(r.issues.len(), 2);
        assert!(r.values.is_empty());
    }

    #[test]
    fn strict_form_returns_err_with_the_issues_in_details() {
        let e =
            validate_values_strict(&json!({ "ui.theme": "light", "bad": 1 }), SettingScope::App)
                .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "error.settings.invalid-values");
        let expected = DetailValue::List(vec![DetailValue::Map(
            [
                ("key".to_owned(), DetailValue::from("bad")),
                ("reason".to_owned(), DetailValue::from("unknown setting")),
            ]
            .into_iter()
            .collect(),
        )]);
        assert_eq!(e.details().get("issues"), Some(&expected));
        assert_eq!(
            Value::Object(
                validate_values_strict(&json!({ "ui.theme": "light" }), SettingScope::App).unwrap()
            ),
            json!({ "ui.theme": "light" })
        );
    }

    #[test]
    fn schema_version_constant_is_1() {
        assert_eq!(SETTINGS_SCHEMA_VERSION, 1);
    }
}

mod documents {
    use super::*;

    #[test]
    fn settings_document_round_trips_the_ts_json() {
        let ts = json!({ "schemaVersion": 1, "values": { "ui.theme": "light", "x.unknown": 1 } });
        let doc: SettingsDocument = serde_json::from_value(ts.clone()).unwrap();
        assert_eq!(doc.issue(), None);
        assert_eq!(serde_json::to_value(&doc).unwrap(), ts);
        assert!(serde_json::from_value::<SettingsDocument>(json!({ "schemaVersion": 1 })).is_err());
        assert!(
            serde_json::from_value::<SettingsDocument>(
                json!({ "schemaVersion": 1, "values": {}, "extra": 1 })
            )
            .is_err()
        );
        let zero: SettingsDocument =
            serde_json::from_value(json!({ "schemaVersion": 0, "values": {} })).unwrap();
        assert!(zero.issue().is_some());
    }

    #[test]
    fn enums_serialise_to_the_ts_strings() {
        assert_eq!(
            serde_json::to_value(TOOL_KINDS).unwrap(),
            json!(["diff", "merge", "editor", "terminal", "fileManager"])
        );
        for kind in TOOL_KINDS {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(kind.as_str()));
        }
        assert_eq!(
            serde_json::to_value(NOTIFICATION_SEVERITIES).unwrap(),
            json!(["info", "success", "warning", "error"])
        );
        assert_eq!(
            serde_json::to_value(NOTIFICATION_ROUTES).unwrap(),
            json!(["toast", "desktop", "both", "none"])
        );
        assert_eq!(
            serde_json::to_value([
                NotificationPosition::TopLeft,
                NotificationPosition::BottomRight
            ])
            .unwrap(),
            json!(["top-left", "bottom-right"])
        );
        assert_eq!(
            serde_json::to_value([LocaleTimeFormat::H12, LocaleTimeFormat::H24]).unwrap(),
            json!(["12h", "24h"])
        );
        assert_eq!(
            serde_json::to_value([SettingOrigin::Default, SettingOrigin::Repo]).unwrap(),
            json!(["default", "repo"])
        );
    }
}

mod diff_layers {
    use super::*;

    fn layers(v: &Value) -> std::result::Result<Value, String> {
        SettingKey::UiDiffLayers
            .definition()
            .check(v)
            .map_err(|e| format!("{e:?}"))
    }

    #[test]
    fn valid_layers_parse_and_decode() {
        let v = json!([
            {"name": "UI", "patterns": ["crates/*-ui-*/**", "web/{app,lib}/**"]},
            {"name": "Docs", "patterns": ["docs/**"]}
        ]);
        assert_eq!(layers(&v), Ok(v.clone()));
        let typed: Vec<DiffLayer> = serde_json::from_value(v).unwrap();
        assert_eq!(typed[0].name, "UI");
        assert_eq!(typed[1].patterns, ["docs/**"]);
        let d = SettingKey::UiDiffLayers.definition();
        assert!(d.profile && d.repo);
        let d = SettingKey::UiDiffTestsNested.definition();
        assert!(d.profile && !d.repo);
        assert!(ok(SettingKey::UiDiffTestsNested, &json!(false)));
        assert!(!ok(SettingKey::UiDiffTestsNested, &json!("yes")));
    }

    #[test]
    fn imagination_settings_are_an_object_of_known_ranges() {
        let d = SettingKey::UiImagination.definition();
        assert!(d.profile && !d.repo);
        assert_eq!(d.default_value, json!({}));
        assert_eq!(
            SettingKey::parse("ui.imagination"),
            Some(SettingKey::UiImagination)
        );
        let good = json!({
            "pressure": {"firmness": 0.75, "min": 0.1, "top": 0.628},
            "puck": false,
            "puck_at": {"x": 0.25, "y": 1},
            "brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.2, "pressure": "size",
                                "tilt": false, "taper": true, "taper_length": 4.5,
                                "classic_smoothing": true}},
            "later": "kept"
        });
        assert!(ok(SettingKey::UiImagination, &good));
        assert!(ok(SettingKey::UiImagination, &json!({})));
        // Settings saved before the pressure curve had a top stay valid, and both ends of its
        // range are accepted.
        for old in [
            json!({"pressure": {"firmness": 0.75, "min": 0.1}}),
            json!({"pressure": {}}),
            json!({"pressure": {"top": 0.3}}),
            json!({"pressure": {"top": 1}}),
        ] {
            assert!(ok(SettingKey::UiImagination, &old), "{old}");
        }
        // Brush presets saved before a brush had its "Classic smoothing" stay valid.
        let old = json!({"brushes": {"ink": {"size": 6, "opacity": 1, "smoothing": 0.6,
                                             "pressure": "size", "tilt": false, "taper": true},
                                     "pencil": {"classic_smoothing": false}}});
        assert!(ok(SettingKey::UiImagination, &old), "{old}");
        // So do those saved before a brush had its taper length; both ends of its range are
        // accepted.
        for length in [json!(1), json!(2.5), json!(8)] {
            let kept = json!({"brushes": {"ink": {"taper": true, "taper_length": length}}});
            assert!(ok(SettingKey::UiImagination, &kept), "{kept}");
        }
        // Imagination writes its `f32` values widened to `f64`: the least top (0.3 as an `f32`
        // is a little over 0.3) and the largest minimum (0.9 as an `f32` is a little under)
        // are inside their ranges.
        let ends = json!({"pressure": {"top": f64::from(0.3_f32), "min": f64::from(0.9_f32)}});
        assert!(ok(SettingKey::UiImagination, &ends), "{ends}");
        for bad in [
            json!([]),
            json!({"puck": "yes"}),
            json!({"puck_at": [0.5, 0.5]}),
            json!({"puck_at": {"x": 1.5}}),
            json!({"puck_at": {"y": "top"}}),
            json!({"pressure": {"firmness": 2}}),
            json!({"pressure": {"min": 0.95}}),
            json!({"pressure": {"top": 0.29}}),
            json!({"pressure": {"top": 1.01}}),
            json!({"pressure": {"top": "high"}}),
            json!({"brushes": {"crayon": {}}}),
            json!({"brushes": {"ink": {"size": 0}}}),
            json!({"brushes": {"ink": {"pressure": "loud"}}}),
            json!({"brushes": {"ink": {"taper": 1}}}),
            json!({"brushes": {"ink": {"taper_length": 0.9}}}),
            json!({"brushes": {"ink": {"taper_length": 8.1}}}),
            json!({"brushes": {"ink": {"taper_length": "long"}}}),
            json!({"brushes": {"ink": {"classic_smoothing": "on"}}}),
            json!({"brushes": {"ink": {"classic_smoothing": 1}}}),
        ] {
            assert!(!ok(SettingKey::UiImagination, &bad), "{bad}");
        }
    }

    #[test]
    fn a_bad_glob_a_long_pattern_and_too_many_layers_are_refused() {
        let bad_glob = json!([{"name": "X", "patterns": ["src/{a,b"]}]);
        let e = layers(&bad_glob).unwrap_err();
        assert!(e.contains("brace"), "{e}");
        let long = json!([{"name": "X", "patterns": ["a".repeat(257)]}]);
        assert!(layers(&long).is_err());
        let too_many: Vec<Value> = (0..17)
            .map(|i| json!({"name": format!("L{i}"), "patterns": ["x/**"]}))
            .collect();
        assert!(layers(&Value::Array(too_many)).is_err());
        let many_patterns = json!([{"name": "X", "patterns": vec!["x"; 33]}]);
        assert!(layers(&many_patterns).is_err());
        assert!(layers(&json!([{"name": "", "patterns": []}])).is_err());
        assert!(layers(&json!([{"name": "x".repeat(33), "patterns": []}])).is_err());
        assert!(layers(&json!([{"name": "X", "patterns": [], "extra": 1}])).is_err());
        assert!(layers(&json!([{"name": "X"}])).is_err());
        assert!(layers(&json!([{"name": "X", "patterns": [""]}])).is_err());
    }

    #[test]
    fn analysis_settings_have_their_defaults_scopes_and_bounds() {
        assert_eq!(SETTING_KEYS.len(), 35);
        assert!(setting::ANALYSIS_ENABLED.default_value());
        assert_eq!(setting::ANALYSIS_BACKEND.default_value(), "claude-code");
        assert_eq!(setting::ANALYSIS_MODEL.default_value(), "claude-opus-5-5");
        assert_eq!(setting::ANALYSIS_EFFORT.default_value(), "medium");
        assert_eq!(setting::ANALYSIS_MAX_INPUT_TOKENS.default_value(), 150_000);
        assert!(setting::ANALYSIS_ALLOW_FALLBACK.default_value());
        assert!(!setting::ANALYSIS_ALWAYS_CONFIRM.default_value());
        assert!((setting::ANALYSIS_CONFIRM_ABOVE_USD.default_value() - 0.5).abs() < f64::EPSILON);
        let d = SettingKey::AnalysisEnabled.definition();
        assert!(
            d.profile && d.repo,
            "the repository override is the per-repo off switch"
        );
        for k in [
            SettingKey::AnalysisBackend,
            SettingKey::AnalysisModel,
            SettingKey::AnalysisEffort,
            SettingKey::AnalysisMaxInputTokens,
            SettingKey::AnalysisAllowFallback,
            SettingKey::AnalysisAlwaysConfirm,
            SettingKey::AnalysisConfirmAboveUsd,
        ] {
            assert!(!k.definition().repo, "{k}");
        }
        assert!(ok(SettingKey::AnalysisModel, &json!("claude-sonnet-5-5")));
        for bad in ["", "ab", "Claude", "claude opus", "-x1", &"a".repeat(65)] {
            assert!(!ok(SettingKey::AnalysisModel, &json!(bad)), "{bad}");
        }
        assert!(ok(SettingKey::AnalysisBackend, &json!("claude-code")));
        assert!(ok(SettingKey::AnalysisBackend, &json!("api-key")));
        assert!(!ok(SettingKey::AnalysisBackend, &json!("cli")));
        assert!(ok(SettingKey::AnalysisEffort, &json!("xhigh")));
        assert!(!ok(SettingKey::AnalysisEffort, &json!("extreme")));
        assert!(ok(SettingKey::AnalysisMaxInputTokens, &json!(10_000)));
        assert!(!ok(SettingKey::AnalysisMaxInputTokens, &json!(9_999)));
        assert!(!ok(SettingKey::AnalysisMaxInputTokens, &json!(900_001)));
        assert!(!ok(SettingKey::AnalysisMaxInputTokens, &json!(12_000.5)));
        assert!(ok(SettingKey::AnalysisConfirmAboveUsd, &json!(0)));
        assert!(ok(SettingKey::AnalysisConfirmAboveUsd, &json!(2.25)));
        assert!(!ok(SettingKey::AnalysisConfirmAboveUsd, &json!(-0.01)));
        assert!(!ok(SettingKey::AnalysisConfirmAboveUsd, &json!(100.5)));
        assert!(!ok(SettingKey::AnalysisConfirmAboveUsd, &json!("1")));
        assert!(!ok(SettingKey::AnalysisAlwaysConfirm, &json!(1)));
        assert!(
            SettingKey::parse("analysis.baseUrl").is_none(),
            "no base URL setting"
        );
    }
}
