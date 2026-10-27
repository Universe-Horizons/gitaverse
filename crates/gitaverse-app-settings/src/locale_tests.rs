//! Port of `settings/locale.test.ts`.

use gitaverse_ports::Platform;
use gitaverse_testing::{FakeEnv, FakeEnvOptions};

use super::*;

fn prefs() -> LocalePreferences {
    LocalePreferences {
        language: "en-US".into(),
        date_format: LocaleDateFormat::Locale,
        time_format: LocaleTimeFormat::Locale,
        time_zone: LocaleTimeZone::Utc,
    }
}

fn env(vars: &[(&str, &str)]) -> FakeEnv {
    env_on(Platform::Linux, vars)
}

fn env_on(platform: Platform, vars: &[(&str, &str)]) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    })
}

/// `Date.UTC(year, month0, day, hour, minute)` in milliseconds.
fn utc(year: i64, month0: i64, day: i64, hour: i64, minute: i64) -> i64 {
    // Days from the civil date (inverse of `civil_from_days`).
    let (y, m) = if month0 < 2 {
        (year - 1, month0 + 13)
    } else {
        (year, month0 + 1)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m - 3) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400_000 + hour * 3_600_000 + minute * 60_000
}

/// 2026-03-05T14:07:00Z.
fn t0() -> i64 {
    utc(2026, 2, 5, 14, 7)
}

mod resolve_language_ {
    use super::*;

    #[test]
    fn canonicalises_explicit_tags() {
        let e = FakeEnv::new();
        assert_eq!(resolve_language("en-us", &e), "en-US");
        assert_eq!(resolve_language("DE-de", &e), "de-DE");
    }

    #[test]
    fn falls_back_for_invalid_explicit_tags() {
        assert_eq!(
            resolve_language("not a tag", &FakeEnv::new()),
            FALLBACK_LANGUAGE
        );
    }

    #[test]
    fn reads_the_system_language_from_lc_all_lc_messages_then_lang() {
        assert_eq!(
            resolve_language("system", &env(&[("LANG", "de_DE.UTF-8")])),
            "de-DE"
        );
        assert_eq!(
            resolve_language(
                "system",
                &env(&[("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "fr_FR.UTF-8")])
            ),
            "fr-FR"
        );
        assert_eq!(
            resolve_language(
                "system",
                &env(&[
                    ("LANG", "de_DE"),
                    ("LC_MESSAGES", "fr_FR"),
                    ("LC_ALL", "es_ES.UTF-8")
                ])
            ),
            "es-ES"
        );
    }

    #[test]
    fn handles_modifiers_c_and_posix_and_missing_variables() {
        assert_eq!(
            resolve_language("system", &env(&[("LANG", "sr_RS@latin")])),
            "sr-RS"
        );
        assert_eq!(
            resolve_language("system", &env(&[("LC_ALL", "C"), ("LANG", "pt_BR.UTF-8")])),
            "pt-BR"
        );
        assert_eq!(
            resolve_language("system", &env(&[("LANG", "POSIX")])),
            FALLBACK_LANGUAGE
        );
        assert_eq!(
            resolve_language("system", &FakeEnv::new()),
            FALLBACK_LANGUAGE
        );
        assert_eq!(
            resolve_language("system", &env(&[("LANG", "")])),
            FALLBACK_LANGUAGE
        );
        assert_eq!(
            resolve_language("system", &env(&[("LANG", "???")])),
            FALLBACK_LANGUAGE
        );
    }

    #[test]
    fn works_on_win32_environments_with_case_insensitive_names() {
        assert_eq!(
            resolve_language("system", &env_on(Platform::Win32, &[("lang", "it_IT")])),
            "it-IT"
        );
    }
}

mod create_date_formatter_ {
    use super::*;

    #[test]
    fn formats_the_locale_date_and_time_in_utc() {
        let f = create_date_formatter(&prefs(), "en-US");
        assert_eq!(f.date(t0()), "Mar 5, 2026");
        assert_eq!(f.date_time(t0()), "Mar 5, 2026 2:07\u{202f}PM");
    }

    #[test]
    fn respects_12h_and_24h_preferences() {
        let h24 = LocalePreferences {
            time_format: LocaleTimeFormat::H24,
            ..prefs()
        };
        assert_eq!(
            create_date_formatter(&h24, "en-US").date_time(t0()),
            "Mar 5, 2026 14:07"
        );
        let h12 = LocalePreferences {
            time_format: LocaleTimeFormat::H12,
            ..prefs()
        };
        let text = create_date_formatter(&h12, "de-DE").date_time(t0());
        assert!(text.ends_with("2:07\u{202f}PM"), "{text}");
    }

    #[test]
    fn formats_iso_regardless_of_language() {
        for language in ["en-US", "de-DE", "ja-JP", "ar-EG"] {
            let p = LocalePreferences {
                date_format: LocaleDateFormat::Iso,
                language: language.into(),
                ..prefs()
            };
            let f = create_date_formatter(&p, language);
            assert_eq!(f.date(t0()), "2026-03-05");
            assert_eq!(f.date_time(t0()), "2026-03-05 14:07");
        }
    }

    #[test]
    fn iso_uses_24_hour_time_at_midnight() {
        let p = LocalePreferences {
            date_format: LocaleDateFormat::Iso,
            ..prefs()
        };
        let f = create_date_formatter(&p, "en-US");
        assert_eq!(f.date_time(utc(2026, 0, 1, 0, 5)), "2026-01-01 00:05");
    }

    #[test]
    fn localises_to_the_language() {
        let p = LocalePreferences {
            language: "de-DE".into(),
            ..prefs()
        };
        let text = create_date_formatter(&p, "de-DE").date(t0());
        assert!(
            ["5. März 2026", "5. Marz 2026", "05.03.2026", "5. Mär 2026"].contains(&text.as_str()),
            "{text}"
        );
    }

    #[test]
    fn time_zone_utc_vs_local_differ_in_representation_but_both_work() {
        let p = LocalePreferences {
            time_zone: LocaleTimeZone::Local,
            ..prefs()
        };
        let local = create_date_formatter(&p, "en-US");
        assert!(local.date(t0()).contains("2026"));
        // Rust-only: the host's offset applies to `local` only.
        let shifted = create_date_formatter(&p, "en-US").with_local_offset(|_| -15 * 60);
        assert_eq!(shifted.date(t0()), "Mar 4, 2026");
        let utc_prefs = create_date_formatter(&prefs(), "en-US").with_local_offset(|_| -15 * 60);
        assert_eq!(utc_prefs.date(t0()), "Mar 5, 2026");
    }

    #[test]
    fn relative_text_up_to_30_days_then_falls_back_to_the_date() {
        let p = LocalePreferences {
            date_format: LocaleDateFormat::Relative,
            ..prefs()
        };
        let f = create_date_formatter(&p, "en-US");
        let t = t0();
        assert_eq!(f.relative(t - 3 * 3_600_000, t), "3 hours ago");
        assert_eq!(f.relative(t + 2 * 86_400_000, t), "in 2 days");
        assert_eq!(f.relative(t - 5 * 60_000, t), "5 minutes ago");
        assert_eq!(f.relative(t - 10_000, t), "10 seconds ago");
        assert_eq!(f.relative(t, t), "now");
        assert!(
            f.relative(t - 40 * 86_400_000, t)
                .starts_with("Jan 24, 2026")
        );
    }

    #[test]
    fn auto_uses_relative_only_for_the_relative_preference() {
        let p = LocalePreferences {
            date_format: LocaleDateFormat::Relative,
            ..prefs()
        };
        let rel = create_date_formatter(&p, "en-US");
        assert_eq!(rel.auto(t0() - 3_600_000, t0()), "1 hour ago");
        let abs = create_date_formatter(&prefs(), "en-US");
        assert_eq!(abs.auto(t0() - 3_600_000, t0()), "Mar 5, 2026");
    }

    #[test]
    fn handles_the_epoch_and_far_future_timestamps() {
        let p = LocalePreferences {
            date_format: LocaleDateFormat::Iso,
            ..prefs()
        };
        let f = create_date_formatter(&p, "en-US");
        assert_eq!(f.date(0), "1970-01-01");
        assert_eq!(f.date(utc(9999, 11, 31, 0, 0)), "9999-12-31");
    }
}

mod rust_only {
    use super::*;

    #[test]
    fn canonical_language_follows_bcp47_syntax_and_casing() {
        assert_eq!(
            canonical_language("zh-hant-tw").as_deref(),
            Some("zh-Hant-TW")
        );
        assert_eq!(canonical_language("en-419").as_deref(), Some("en-419"));
        assert_eq!(
            canonical_language("de-DE-1996-fonipa").as_deref(),
            Some("de-DE-1996-fonipa")
        );
        assert_eq!(
            canonical_language("en-u-ca-gregory-a-bcd").as_deref(),
            Some("en-a-bcd-u-ca-gregory")
        );
        assert_eq!(
            canonical_language("en-x-private").as_deref(),
            Some("en-x-private")
        );
        for bad in [
            "",
            "e",
            "en_US",
            "!!",
            "abcd",
            "en-fonipa-fonipa",
            "en-u",
            "en-x",
            "en-a-b-a-c",
        ] {
            assert_eq!(canonical_language(bad), None, "{bad}");
        }
    }

    #[test]
    fn other_languages_and_relative_words() {
        let p = prefs();
        assert_eq!(create_date_formatter(&p, "fr-FR").date(t0()), "5 mars 2026");
        assert_eq!(
            create_date_formatter(&p, "es").date_time(t0()),
            "5 mar 2026 14:07"
        );
        assert_eq!(
            create_date_formatter(&p, "en-GB").date_time(t0()),
            "5 Mar 2026 14:07"
        );
        assert_eq!(create_date_formatter(&p, "ja-JP").date(t0()), "2026-03-05");
        let f = create_date_formatter(&p, "en-US");
        assert_eq!(f.relative(t0() - 86_400_000, t0()), "yesterday");
        assert_eq!(f.relative(t0() + 86_400_000, t0()), "tomorrow");
        assert_eq!(f.relative(t0() + 60_000, t0()), "in 1 minute");
        assert_eq!(
            f.date_time(utc(2026, 0, 1, 0, 5)),
            "Jan 1, 2026 12:05\u{202f}AM"
        );
        assert!(format!("{f:?}").contains("DateFormatter"));
    }
}
