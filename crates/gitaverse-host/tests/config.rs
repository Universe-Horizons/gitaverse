//! Port of `config.test.ts` and `config.prop.test.ts`: option resolution of `create_core`
//! (defaults per platform, log level, limits and their validation).
//!
//! TS rows whose values a Rust type cannot hold (fractional, negative, NaN and infinite numbers,
//! a log level string that is not one) are waived: `CoreLimitsInput` takes integers and
//! `Duration`s, and the log level is a `LogThreshold` (see `PARITY.md`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

use std::path::PathBuf;
use std::time::Duration;

use gitaverse_api::ApiLimits;
use gitaverse_host::test_support::{must, must_err};
use gitaverse_host::{
    APP_NAME, ApiLimitsInput, ConfigInput, CoreLimits, CoreLimitsInput, DEFAULT_LOG_LEVEL,
    LOG_LEVEL_ENV_VAR, LogThreshold, default_core_limits, resolve_core_config,
};
use gitaverse_kernel::{AppError, ErrorCode, LogLevel};
use gitaverse_ports::Platform;
use gitaverse_testing::{FakeEnv, FakeEnvOptions};
use proptest::prelude::*;

fn env(platform: Platform, cpus: usize, vars: &[(&str, &str)]) -> FakeEnv {
    FakeEnv::with_options(FakeEnvOptions {
        platform: Some(platform),
        cpu_count: Some(cpus),
        vars: vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect(),
        ..FakeEnvOptions::default()
    })
}

fn field(e: &AppError) -> String {
    e.details()
        .get("field")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn with_limits(limits: CoreLimitsInput) -> ConfigInput {
    ConfigInput {
        limits,
        ..ConfigInput::default()
    }
}

// --- resolveCoreConfig defaults ----------------------------------------------------------------

#[test]
fn app_data_directory_on_each_platform_comes_from_the_environment() {
    for (platform, dir, state) in [
        (
            Platform::Linux,
            "/home/test/.config/gitaverse",
            "/home/test/.config/gitaverse/state",
        ),
        (
            Platform::Darwin,
            "/Users/test/Library/Application Support/gitaverse",
            "/Users/test/Library/Application Support/gitaverse/state",
        ),
        (
            Platform::Win32,
            "C:\\Users\\test\\AppData\\Roaming\\gitaverse",
            "C:\\Users\\test\\AppData\\Roaming\\gitaverse\\state",
        ),
    ] {
        let c = must(resolve_core_config(
            &ConfigInput::default(),
            &FakeEnv::for_platform(platform),
        ));
        assert_eq!(c.app_data_dir, PathBuf::from(dir), "{platform:?}");
        assert_eq!(c.state_dir, PathBuf::from(state), "{platform:?}");
    }
}

#[test]
fn an_explicit_app_data_dir_wins_and_is_joined_with_the_platform_separator() {
    let win = must(resolve_core_config(
        &ConfigInput {
            app_data_dir: Some("D:\\data dir".into()),
            ..ConfigInput::default()
        },
        &FakeEnv::for_platform(Platform::Win32),
    ));
    assert_eq!(win.state_dir, PathBuf::from("D:\\data dir\\state"));
    let posix = must(resolve_core_config(
        &ConfigInput {
            app_data_dir: Some("/srv/my data".into()),
            ..ConfigInput::default()
        },
        &FakeEnv::for_platform(Platform::Linux),
    ));
    assert_eq!(posix.state_dir, PathBuf::from("/srv/my data/state"));
}

#[test]
fn rejects_an_empty_app_data_dir() {
    let e = must_err(resolve_core_config(
        &ConfigInput {
            app_data_dir: Some(PathBuf::new()),
            ..ConfigInput::default()
        },
        &FakeEnv::new(),
    ));
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_eq!(e.message().key, "error.host.invalidOption");
    assert_eq!(field(&e), "appDataDir");
}

#[test]
fn log_level_option_then_gitaverse_log_any_case_then_warn() {
    let none = ConfigInput::default();
    assert_eq!(
        must(resolve_core_config(&none, &FakeEnv::new())).log_level,
        DEFAULT_LOG_LEVEL
    );
    assert_eq!(DEFAULT_LOG_LEVEL, LogThreshold::At(LogLevel::Warn));
    let e = env(Platform::Linux, 4, &[(LOG_LEVEL_ENV_VAR, "DeBuG")]);
    assert_eq!(
        must(resolve_core_config(&none, &e)).log_level,
        LogThreshold::At(LogLevel::Debug)
    );
    let error = ConfigInput {
        log_level: Some(LogThreshold::At(LogLevel::Error)),
        ..ConfigInput::default()
    };
    assert_eq!(
        must(resolve_core_config(&error, &e)).log_level,
        LogThreshold::At(LogLevel::Error)
    );
    let silent = ConfigInput {
        log_level: Some(LogThreshold::Silent),
        ..ConfigInput::default()
    };
    assert_eq!(
        must(resolve_core_config(&silent, &e)).log_level,
        LogThreshold::Silent
    );
}

#[test]
fn an_empty_gitaverse_log_counts_as_unset_a_bad_one_is_an_invalid_argument() {
    let empty = env(Platform::Linux, 4, &[(LOG_LEVEL_ENV_VAR, "")]);
    assert_eq!(
        must(resolve_core_config(&ConfigInput::default(), &empty)).log_level,
        LogThreshold::At(LogLevel::Warn)
    );
    let loud = env(Platform::Linux, 4, &[(LOG_LEVEL_ENV_VAR, "loud")]);
    let bad = must_err(resolve_core_config(&ConfigInput::default(), &loud));
    assert_eq!(bad.code(), ErrorCode::InvalidArgument);
    assert_eq!(field(&bad), LOG_LEVEL_ENV_VAR);
    // The option is checked before the environment is even read.
    let info = ConfigInput {
        log_level: Some(LogThreshold::At(LogLevel::Info)),
        ..ConfigInput::default()
    };
    assert_eq!(
        must(resolve_core_config(&info, &loud)).log_level,
        LogThreshold::At(LogLevel::Info)
    );
}

/// Adapted: a typed host cannot pass a level that is not one; the parser of level names (used
/// for `GITAVERSE_LOG` and by hosts reading text) refuses it.
#[test]
fn a_log_level_that_is_not_one_is_rejected() {
    assert_eq!(LogThreshold::parse("verbose"), None);
    assert_eq!(LogThreshold::parse("silent"), Some(LogThreshold::Silent));
    assert_eq!(
        LogThreshold::parse("trace"),
        Some(LogThreshold::At(LogLevel::Trace))
    );
    assert_eq!(LogThreshold::At(LogLevel::Warn).as_str(), "warn");
    assert_eq!(LogThreshold::Silent.level(), None);
}

/// Adapted: Rust values are immutable without `mut`, so `Object.isFrozen` has no counterpart;
/// the app name constant is checked.
#[test]
fn is_frozen_and_carries_the_app_name_constant() {
    assert_eq!(APP_NAME, "gitaverse");
    let c = must(resolve_core_config(
        &ConfigInput::default(),
        &FakeEnv::new(),
    ));
    assert_eq!(c.limits, default_core_limits(&FakeEnv::new()));
}

// --- limits ------------------------------------------------------------------------------------

#[test]
fn per_platform_and_cpu_count_git_processes_and_reserved_slots() {
    for (platform, cpus, max, reserved) in [
        (Platform::Linux, 1, 2, 1),
        (Platform::Linux, 2, 2, 1),
        (Platform::Linux, 4, 3, 1),
        (Platform::Linux, 8, 7, 1),
        (Platform::Linux, 64, 8, 1),
        (Platform::Darwin, 16, 8, 1),
        (Platform::Win32, 1, 2, 1),
        (Platform::Win32, 4, 2, 1),
        (Platform::Win32, 8, 4, 1),
        (Platform::Win32, 64, 4, 1),
    ] {
        let l = default_core_limits(&env(platform, cpus, &[]));
        assert_eq!(l.max_concurrent_git, max, "{platform:?} {cpus}");
        // Two slots keep none back: one interactive request must not starve the rest.
        assert_eq!(
            l.reserved_interactive,
            if max >= 3 { reserved } else { 0 },
            "{platform:?} {cpus}"
        );
        assert_eq!(l.per_repo_max, max);
        assert_eq!(l.api, ApiLimits::default());
    }
}

#[test]
fn cat_file_budget_follows_the_cpu_count_between_2_and_8() {
    let at = |cpus| default_core_limits(&env(Platform::Linux, cpus, &[])).max_cat_file_processes;
    assert_eq!(at(1), 2);
    assert_eq!(at(4), 4);
    assert_eq!(at(128), 8);
}

#[test]
fn partial_overrides_keep_the_other_defaults_including_the_nested_api_limits() {
    let e = env(Platform::Linux, 8, &[]);
    let base = default_core_limits(&e);
    let c = must(resolve_core_config(
        &with_limits(CoreLimitsInput {
            cache_bytes: Some(1024),
            api: ApiLimitsInput {
                changed_coalesce: Some(Duration::from_millis(5)),
                ..ApiLimitsInput::default()
            },
            ..CoreLimitsInput::default()
        }),
        &e,
    ));
    assert_eq!(
        c.limits,
        CoreLimits {
            cache_bytes: 1024,
            api: ApiLimits {
                changed_coalesce: Duration::from_millis(5),
                ..ApiLimits::default()
            },
            ..base
        }
    );
}

#[test]
fn undefined_override_values_do_not_erase_defaults() {
    let e = env(Platform::Linux, 8, &[]);
    let c = must(resolve_core_config(
        &with_limits(CoreLimitsInput {
            max_concurrent_git: None,
            ..CoreLimitsInput::default()
        }),
        &e,
    ));
    assert_eq!(c.limits.max_concurrent_git, 7);
}

#[test]
fn lowering_the_budget_alone_shrinks_the_derived_reserved_slots_instead_of_failing() {
    let e = env(Platform::Linux, 8, &[]);
    let c = must(resolve_core_config(
        &with_limits(CoreLimitsInput {
            max_concurrent_git: Some(1),
            ..CoreLimitsInput::default()
        }),
        &e,
    ));
    assert_eq!(c.limits.max_concurrent_git, 1);
    assert_eq!(c.limits.reserved_interactive, 0);
}

#[test]
fn an_explicit_reservation_that_does_not_fit_is_an_error() {
    let e = must_err(resolve_core_config(
        &with_limits(CoreLimitsInput {
            max_concurrent_git: Some(2),
            reserved_interactive: Some(2),
            ..CoreLimitsInput::default()
        }),
        &FakeEnv::new(),
    ));
    assert_eq!(field(&e), "limits.reservedInteractive");
}

/// The rows of TS `rejects %s = %s` that integers and durations can hold (the fractional,
/// negative, NaN and infinite rows are ruled out by the types).
#[test]
fn rejects_out_of_range_limits() {
    let rows: [(&str, CoreLimitsInput); 5] = [
        (
            "maxConcurrentGit",
            CoreLimitsInput {
                max_concurrent_git: Some(0),
                ..CoreLimitsInput::default()
            },
        ),
        (
            "perRepoMax",
            CoreLimitsInput {
                per_repo_max: Some(0),
                ..CoreLimitsInput::default()
            },
        ),
        (
            "maxCatFileProcesses",
            CoreLimitsInput {
                max_cat_file_processes: Some(0),
                ..CoreLimitsInput::default()
            },
        ),
        (
            "catFilePerRepo",
            CoreLimitsInput {
                cat_file_per_repo: Some(0),
                ..CoreLimitsInput::default()
            },
        ),
        (
            "catFileIdleMs",
            CoreLimitsInput {
                cat_file_idle: Some(Duration::ZERO),
                ..CoreLimitsInput::default()
            },
        ),
    ];
    for (name, limits) in rows {
        let e = must_err(resolve_core_config(
            &with_limits(limits),
            &env(Platform::Linux, 8, &[]),
        ));
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{name}");
        assert_eq!(field(&e), format!("limits.{name}"));
    }
}

/// The representable rows of TS `rejects api.%s = %s`.
#[test]
fn rejects_out_of_range_api_limits() {
    for rows in [0, 1001] {
        let e = must_err(resolve_core_config(
            &with_limits(CoreLimitsInput {
                api: ApiLimitsInput {
                    max_window_rows: Some(rows),
                    ..ApiLimitsInput::default()
                },
                ..CoreLimitsInput::default()
            }),
            &FakeEnv::new(),
        ));
        assert_eq!(field(&e), "limits.api.maxWindowRows", "{rows}");
    }
}

#[test]
fn accepts_the_boundaries_1_process_0_reserved_1000_rows_0_ms() {
    let c = must(resolve_core_config(
        &with_limits(CoreLimitsInput {
            max_concurrent_git: Some(1),
            reserved_interactive: Some(0),
            shutdown_grace: Some(Duration::ZERO),
            api: ApiLimitsInput {
                max_window_rows: Some(1000),
                progress_throttle: Some(Duration::ZERO),
                changed_coalesce: Some(Duration::ZERO),
            },
            ..CoreLimitsInput::default()
        }),
        &FakeEnv::new(),
    ));
    assert_eq!(c.limits.shutdown_grace, Duration::ZERO);
}

// --- properties (config.prop.test.ts) ----------------------------------------------------------

fn platform() -> impl Strategy<Value = Platform> {
    prop_oneof![
        Just(Platform::Linux),
        Just(Platform::Darwin),
        Just(Platform::Win32)
    ]
}

const SIZE_MAX: u64 = 1 << 40;

fn valid_limits() -> impl Strategy<Value = CoreLimitsInput> {
    (
        proptest::option::of(1_usize..=64),
        proptest::option::of(1_usize..=64),
        proptest::option::of(1_usize..=64),
        proptest::option::of(1_usize..=16),
        proptest::option::of(1_u64..=1_000_000),
        proptest::option::of(0..=SIZE_MAX),
        proptest::option::of(0..=SIZE_MAX),
        proptest::option::of(0..=SIZE_MAX),
        proptest::option::of(0..=SIZE_MAX),
    )
        .prop_map(
            |(max, per, cat, per_repo, idle, cache, inline, bg, grace)| CoreLimitsInput {
                max_concurrent_git: max,
                per_repo_max: per,
                max_cat_file_processes: cat,
                cat_file_per_repo: per_repo,
                cat_file_idle: idle.map(Duration::from_millis),
                cache_bytes: cache,
                cat_file_inline_max_bytes: inline,
                background_after: bg.map(Duration::from_millis),
                shutdown_grace: grace.map(Duration::from_millis),
                ..CoreLimitsInput::default()
            },
        )
}

proptest! {
    #[test]
    fn valid_overrides_always_resolve_keep_every_override_and_satisfy_reserved_lt_max(
        p in platform(),
        cpus in 1_usize..=256,
        limits in valid_limits(),
    ) {
        let r = resolve_core_config(&with_limits(limits), &env(p, cpus, &[]));
        prop_assert!(r.is_ok());
        let l = r.unwrap().limits;
        if let Some(v) = limits.max_concurrent_git { prop_assert_eq!(l.max_concurrent_git, v); }
        if let Some(v) = limits.per_repo_max { prop_assert_eq!(l.per_repo_max, v); }
        if let Some(v) = limits.max_cat_file_processes { prop_assert_eq!(l.max_cat_file_processes, v); }
        if let Some(v) = limits.cat_file_per_repo { prop_assert_eq!(l.cat_file_per_repo, v); }
        if let Some(v) = limits.cat_file_idle { prop_assert_eq!(l.cat_file_idle, v); }
        if let Some(v) = limits.cache_bytes { prop_assert_eq!(l.cache_bytes, v); }
        if let Some(v) = limits.cat_file_inline_max_bytes { prop_assert_eq!(l.cat_file_inline_max_bytes, v); }
        if let Some(v) = limits.background_after { prop_assert_eq!(l.background_after, v); }
        if let Some(v) = limits.shutdown_grace { prop_assert_eq!(l.shutdown_grace, v); }
        prop_assert!(l.reserved_interactive < l.max_concurrent_git);
    }

    #[test]
    fn defaults_for_any_platform_and_cpu_count_are_valid_and_within_the_documented_clamps(
        p in platform(),
        cpus in 1_usize..=256,
    ) {
        let r = resolve_core_config(&ConfigInput::default(), &env(p, cpus, &[]));
        prop_assert!(r.is_ok());
        let l = r.unwrap().limits;
        prop_assert!(l.max_concurrent_git >= 2);
        let cap = if p == Platform::Win32 { 4 } else { 8 };
        prop_assert!(l.max_concurrent_git <= cap);
        prop_assert!(l.per_repo_max <= l.max_concurrent_git);
        prop_assert!(l.max_cat_file_processes >= 2);
        prop_assert!(l.max_cat_file_processes <= 8);
    }

    /// Adapted: TS fed any doubles; Rust takes any integers (the types hold no other value).
    #[test]
    fn never_throws_whatever_the_numbers_are(
        a in any::<usize>(),
        b in any::<u64>(),
        rows in any::<u32>(),
    ) {
        let r = resolve_core_config(
            &with_limits(CoreLimitsInput {
                max_concurrent_git: Some(a),
                cache_bytes: Some(b),
                api: ApiLimitsInput { max_window_rows: Some(rows), ..ApiLimitsInput::default() },
                ..CoreLimitsInput::default()
            }),
            &FakeEnv::new(),
        );
        prop_assert!(r.is_ok() || r.is_err());
    }

    /// Adapted: of TS's non-integer or non-positive budgets only 0 is an integer the type holds.
    #[test]
    fn a_non_integer_or_non_positive_process_budget_is_always_rejected(n in 0_usize..=0) {
        let r = resolve_core_config(
            &with_limits(CoreLimitsInput {
                max_concurrent_git: Some(n),
                ..CoreLimitsInput::default()
            }),
            &FakeEnv::new(),
        );
        prop_assert!(r.is_err());
    }
}
