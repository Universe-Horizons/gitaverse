//! Port of `settings/themes.test.ts`.

use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;

fn file(patch: &Value) -> String {
    let mut base = json!({
        "id": "solar",
        "name": "Solar",
        "base": "dark",
        "colors": { "--ga-bg": "#002b36" },
    });
    for (k, v) in patch.as_object().unwrap() {
        base[k] = v.clone();
    }
    base.to_string()
}

mod built_in_themes {
    use super::*;

    #[test]
    fn provide_light_dark_and_high_contrast_with_the_same_variables() {
        let ids: Vec<_> = BUILTIN_THEME_IDS.iter().map(|b| b.as_str()).collect();
        assert_eq!(ids, ["light", "dark", "high-contrast"]);
        let keys: Vec<Vec<String>> = BUILTIN_THEME_IDS
            .iter()
            .map(|id| builtin_theme(*id).colors.keys().cloned().collect())
            .collect();
        assert_eq!(keys[1], keys[0]);
        assert_eq!(keys[2], keys[0]);
        assert!(keys[0].len() >= 10);
    }

    #[test]
    fn only_use_safe_colours() {
        for id in BUILTIN_THEME_IDS {
            for (name, v) in builtin_theme(id).colors {
                assert!(name.starts_with("--") && name.as_bytes()[2].is_ascii_lowercase());
                assert!(is_safe_colour(&v), "{v}");
            }
        }
    }

    #[test]
    fn high_contrast_has_black_background_white_foreground_and_a_strong_border() {
        let c = builtin_theme(BuiltinThemeId::HighContrast).colors;
        assert_eq!(c["--ga-bg"], "#000000");
        assert_eq!(c["--ga-fg"], "#ffffff");
        assert_eq!(c["--ga-border"], "#ffffff");
    }
}

mod is_safe_colour_ {
    use super::*;

    #[test]
    fn accepts() {
        for v in [
            "#fff",
            "#FFFA",
            "#00ff00",
            "#00ff0080",
            "rgb(1, 2, 3)",
            "rgba(0,0,0,.5)",
            "hsl(120deg 50% 50%)",
            "rgb(0 0 0 / 50%)",
            "transparent",
            "currentColor",
        ] {
            assert!(is_safe_colour(v), "{v}");
        }
    }

    #[test]
    fn rejects() {
        let long = format!("#{}", "a".repeat(100));
        for v in [
            "url(http://evil/x)",
            "red; background: url(x)",
            "#12",
            "#12345",
            "rgb(var(--x))",
            "expression(alert(1))",
            "}</style><script>",
            "rgb(1,2,3) !important",
            "/* c */ #fff",
            "red",
            "",
            long.as_str(),
            "calc(1+2)",
        ] {
            assert!(!is_safe_colour(v), "{v}");
        }
    }
}

mod parse_theme_file_ {
    use super::*;

    #[test]
    fn parses_a_jsonc_theme_file_with_comments() {
        let r = parse_theme_file(
            "// my theme\n{\"id\":\"solar\",\"name\":\"Solar\",\"base\":\"dark\",\"colors\":{\"--ga-bg\":\"#002b36\", /* x */},}",
        );
        assert_eq!(r.unwrap().id, "solar");
    }

    #[test]
    fn rejects_built_in_ids() {
        for id in BUILTIN_THEME_IDS {
            let e = parse_theme_file(&file(&json!({ "id": id.as_str() }))).unwrap_err();
            assert_eq!(e.message().key, "error.settings.theme-reserved");
        }
    }

    #[test]
    fn rejects() {
        let cases = [
            ("bad id", json!({"id": "Has Space"})),
            ("empty name", json!({"name": ""})),
            ("bad base", json!({"base": "sepia"})),
            ("bad variable name", json!({"colors": {"ga-bg": "#fff"}})),
            ("unsafe colour", json!({"colors": {"--ga-bg": "url(x)"}})),
            ("extra key", json!({"extra": 1})),
        ];
        for (name, patch) in cases {
            let e = parse_theme_file(&file(&patch)).unwrap_err();
            assert_eq!(e.code(), ErrorCode::InvalidArgument, "{name}");
        }
    }

    #[test]
    fn rejects_too_many_colours() {
        let mut colors = serde_json::Map::new();
        for i in 0..=MAX_THEME_COLOURS {
            let letters: String = i
                .to_string()
                .chars()
                .map(|d| char::from(b'a' + u8::try_from(d.to_digit(10).unwrap()).unwrap()))
                .collect();
            colors.insert(format!("--c{letters}"), json!("#000"));
        }
        assert!(parse_theme_file(&file(&json!({ "colors": colors }))).is_err());
    }

    #[test]
    fn reports_malformed_json_as_parse_error() {
        assert_eq!(
            parse_theme_file("{ nope").unwrap_err().code(),
            ErrorCode::ParseError
        );
    }
}

mod resolve_theme_ {
    use super::*;

    fn custom() -> CustomTheme {
        CustomTheme::from_value(&json!({
            "id": "solar",
            "name": "Solar",
            "base": "light",
            "colors": { "--ga-bg": "#fdf6e3", "--ga-extra": "#123456" },
        }))
        .unwrap()
    }

    #[test]
    fn merges_custom_colours_over_the_base_palette() {
        let t = resolve_theme("solar", &[custom()], BuiltinThemeId::Dark);
        assert!(!t.builtin);
        assert_eq!(t.base, BuiltinThemeId::Light);
        assert_eq!(t.colors["--ga-bg"], "#fdf6e3");
        assert_eq!(
            t.colors["--ga-fg"],
            builtin_theme(BuiltinThemeId::Light).colors["--ga-fg"]
        );
        assert_eq!(t.colors["--ga-extra"], "#123456");
    }

    #[test]
    fn returns_built_ins_by_id() {
        assert!(resolve_theme("dark", &[custom()], BuiltinThemeId::Dark).builtin);
    }

    #[test]
    fn falls_back_for_an_unknown_id() {
        assert_eq!(
            resolve_theme("gone", &[custom()], BuiltinThemeId::Dark).id,
            "dark"
        );
        assert_eq!(
            resolve_theme("gone", &[custom()], BuiltinThemeId::Light).id,
            "light"
        );
    }

    #[test]
    fn is_builtin_theme_id_() {
        assert!(is_builtin_theme_id("dark"));
        assert!(!is_builtin_theme_id("solar"));
    }
}

mod choose_theme_id_ {
    use super::*;

    fn base() -> ThemeChoice {
        ThemeChoice {
            theme: "high-contrast".into(),
            theme_sync: false,
            theme_light: "light".into(),
            theme_dark: "solar".into(),
        }
    }

    #[test]
    fn uses_the_explicit_theme_without_sync() {
        assert_eq!(
            choose_theme_id(&base(), SystemColourScheme::Dark),
            "high-contrast"
        );
        assert_eq!(
            choose_theme_id(&base(), SystemColourScheme::Light),
            "high-contrast"
        );
    }

    #[test]
    fn follows_the_os_with_sync() {
        let synced = ThemeChoice {
            theme_sync: true,
            ..base()
        };
        assert_eq!(choose_theme_id(&synced, SystemColourScheme::Dark), "solar");
        assert_eq!(choose_theme_id(&synced, SystemColourScheme::Light), "light");
    }
}

mod theme_id_schema {
    use super::*;

    proptest! {
        #[test]
        fn accepts_slugs(s in "[a-z0-9][a-z0-9._-]{0,20}") {
            prop_assert!(is_valid_theme_id(&s));
        }
    }

    #[test]
    fn accepts_slugs_and_rejects_others() {
        let long = "x".repeat(65);
        for bad in ["", "-x", "A", "a b", "a/b", long.as_str()] {
            assert!(!is_valid_theme_id(bad), "{bad}");
        }
    }
}
