//! Port of `remote/strategy.test.ts` and `remote/strategy.prop.test.ts`.

use gitaverse_kernel::ErrorCode;
use gitaverse_ports::FastForwardMode;
use proptest::prelude::*;
use serde_json::json;

use super::*;

fn none() -> PullConfig {
    PullConfig::default()
}

fn cfg(branch: Option<&str>, pull: Option<&str>, ff: Option<&str>) -> PullConfig {
    PullConfig {
        branch_rebase: branch.map(str::to_owned),
        pull_rebase: pull.map(str::to_owned),
        pull_ff: ff.map(str::to_owned),
    }
}

fn pick(mode: PullMode, c: &PullConfig) -> PullStrategy {
    select_pull_strategy(mode, c).unwrap_or_else(|e| panic!("unexpected {:?}", e.code()))
}

// --- parseGitBool --------------------------------------------------------------------------------

#[test]
fn parse_git_bool_reads_every_boolean_spelling() {
    for (v, want) in [
        ("true", true),
        ("TRUE", true),
        ("yes", true),
        ("On", true),
        ("1", true),
        ("", true),
        (" true ", true),
        ("false", false),
        ("No", false),
        ("off", false),
        ("0", false),
    ] {
        assert_eq!(parse_git_bool(v), Some(want), "{v:?}");
    }
}

#[test]
fn parse_git_bool_is_not_a_boolean_otherwise() {
    for v in ["2", "maybe", "tru", "only", "merges"] {
        assert_eq!(parse_git_bool(v), None, "{v:?}");
    }
}

// --- selectPullStrategy: strategy selection matrix ---------------------------------------------

#[test]
fn select_pull_strategy_follows_the_strategy_selection_matrix() {
    use PullMode::{Auto, FfOnly, Merge, Rebase};
    // [mode, branch.rebase, pull.rebase, pull.ff] → [kind, ff, rebaseMerges, source]
    #[allow(clippy::type_complexity, reason = "the TS matrix as one table")]
    let matrix: [(
        PullMode,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        &str,
        &str,
        bool,
        &str,
    ); 23] = [
        (Auto, None, None, None, "merge", "auto", false, "default"),
        (
            Auto,
            None,
            Some("true"),
            None,
            "rebase",
            "auto",
            false,
            "pull.rebase",
        ),
        (
            Auto,
            None,
            Some("false"),
            None,
            "merge",
            "auto",
            false,
            "pull.rebase",
        ),
        (
            Auto,
            None,
            Some("merges"),
            None,
            "rebase",
            "auto",
            true,
            "pull.rebase",
        ),
        (
            Auto,
            None,
            Some("m"),
            None,
            "rebase",
            "auto",
            true,
            "pull.rebase",
        ),
        (
            Auto,
            None,
            Some("interactive"),
            None,
            "rebase",
            "auto",
            false,
            "pull.rebase",
        ),
        (
            Auto,
            None,
            Some("i"),
            None,
            "rebase",
            "auto",
            false,
            "pull.rebase",
        ),
        (
            Auto,
            None,
            None,
            Some("only"),
            "ffOnly",
            "only",
            false,
            "pull.ff",
        ),
        (
            Auto,
            None,
            None,
            Some("false"),
            "merge",
            "no",
            false,
            "pull.ff",
        ),
        (
            Auto,
            None,
            None,
            Some("true"),
            "merge",
            "auto",
            false,
            "pull.ff",
        ),
        (
            Auto,
            None,
            Some("true"),
            Some("only"),
            "rebase",
            "auto",
            false,
            "pull.rebase",
        ),
        (
            Auto,
            None,
            Some("false"),
            Some("only"),
            "ffOnly",
            "only",
            false,
            "pull.ff",
        ),
        (
            Auto,
            Some("true"),
            Some("false"),
            None,
            "rebase",
            "auto",
            false,
            "branch.rebase",
        ),
        (
            Auto,
            Some("false"),
            Some("true"),
            None,
            "merge",
            "auto",
            false,
            "branch.rebase",
        ),
        (
            Auto,
            Some("merges"),
            None,
            Some("false"),
            "rebase",
            "auto",
            true,
            "branch.rebase",
        ),
        (
            Auto,
            Some("false"),
            None,
            Some("false"),
            "merge",
            "no",
            false,
            "pull.ff",
        ),
        (
            FfOnly,
            None,
            Some("true"),
            Some("false"),
            "ffOnly",
            "only",
            false,
            "mode",
        ),
        (
            Merge,
            None,
            Some("true"),
            None,
            "merge",
            "auto",
            false,
            "mode",
        ),
        (
            Merge,
            None,
            None,
            Some("false"),
            "merge",
            "no",
            false,
            "mode",
        ),
        (
            Merge,
            None,
            None,
            Some("only"),
            "merge",
            "auto",
            false,
            "mode",
        ),
        (
            Rebase,
            None,
            None,
            Some("only"),
            "rebase",
            "auto",
            false,
            "mode",
        ),
        (
            Rebase,
            Some("merges"),
            None,
            None,
            "rebase",
            "auto",
            true,
            "mode",
        ),
        (
            Rebase,
            None,
            Some("false"),
            None,
            "rebase",
            "auto",
            false,
            "mode",
        ),
    ];
    for (mode, branch, pull, ff, kind, want_ff, merges, source) in matrix {
        let s = pick(mode, &cfg(branch, pull, ff));
        assert_eq!(
            serde_json::to_value(s).unwrap(),
            json!({ "kind": kind, "ff": want_ff, "rebaseMerges": merges, "source": source }),
            "{mode:?} {branch:?} {pull:?} {ff:?}"
        );
    }
}

#[test]
fn rejects_an_invalid_value_with_invalid_argument() {
    for (key, c) in [
        ("pull.ff", cfg(None, None, Some("sometimes"))),
        ("pull.rebase", cfg(None, Some("preserve"), None)),
        ("branch.<name>.rebase", cfg(Some("yes please"), None, None)),
    ] {
        let e = select_pull_strategy(PullMode::Auto, &c).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.details().get("key").and_then(|v| v.as_str()), Some(key));
    }
}

#[test]
fn validates_the_configuration_even_for_explicit_modes_git_refuses_invalid_values_too() {
    assert!(select_pull_strategy(PullMode::FfOnly, &cfg(None, None, Some("bogus"))).is_err());
}

#[test]
fn accepts_git_boolean_spellings_in_any_case() {
    assert_eq!(
        pick(PullMode::Auto, &cfg(None, Some("YES"), None)).kind,
        PullStrategyKind::Rebase
    );
    assert_eq!(
        pick(PullMode::Auto, &cfg(None, None, Some("ONLY"))).kind,
        PullStrategyKind::FfOnly
    );
    assert_eq!(
        pick(PullMode::Auto, &cfg(None, None, Some("Off"))).ff,
        FastForwardMode::No
    );
    assert_eq!(pick(PullMode::Auto, &none()).kind, PullStrategyKind::Merge);
}

// --- strategy.prop.test.ts ---------------------------------------------------------------------

const BOOLS: [&str; 10] = [
    "true", "false", "yes", "no", "on", "off", "1", "0", "TRUE", "False",
];

fn rebase_value() -> impl Strategy<Value = Option<String>> {
    let mut values: Vec<&'static str> = BOOLS.to_vec();
    values.extend(["merges", "m", "interactive", "i"]);
    proptest::option::of(proptest::sample::select(values).prop_map(str::to_owned))
}

fn ff_value() -> impl Strategy<Value = Option<String>> {
    let mut values: Vec<&'static str> = BOOLS.to_vec();
    values.extend(["only", "ONLY"]);
    proptest::option::of(proptest::sample::select(values).prop_map(str::to_owned))
}

fn config() -> impl Strategy<Value = PullConfig> {
    (rebase_value(), rebase_value(), ff_value()).prop_map(
        |(branch_rebase, pull_rebase, pull_ff)| PullConfig {
            branch_rebase,
            pull_rebase,
            pull_ff,
        },
    )
}

fn mode() -> impl Strategy<Value = PullMode> {
    proptest::sample::select(PullMode::ALL.to_vec())
}

proptest! {
    #[test]
    fn every_valid_configuration_yields_a_strategy(m in mode(), c in config()) {
        prop_assert!(select_pull_strategy(m, &c).is_ok());
    }

    #[test]
    fn explicit_modes_decide_the_kind_whatever_the_configuration(c in config()) {
        let kinds: Vec<Option<PullStrategyKind>> = [PullMode::FfOnly, PullMode::Merge, PullMode::Rebase]
            .iter()
            .map(|m| select_pull_strategy(*m, &c).ok().map(|s| s.kind))
            .collect();
        prop_assert_eq!(
            kinds,
            vec![
                Some(PullStrategyKind::FfOnly),
                Some(PullStrategyKind::Merge),
                Some(PullStrategyKind::Rebase)
            ]
        );
    }

    #[test]
    fn branch_name_rebase_when_set_overrides_pull_rebase_in_auto_mode(
        branch in rebase_value(),
        pull in rebase_value(),
        ff in ff_value(),
    ) {
        prop_assume!(branch.is_some());
        let a = select_pull_strategy(PullMode::Auto, &PullConfig {
            branch_rebase: branch.clone(),
            pull_rebase: pull,
            pull_ff: ff.clone(),
        });
        let b = select_pull_strategy(PullMode::Auto, &PullConfig {
            branch_rebase: branch,
            pull_rebase: None,
            pull_ff: ff,
        });
        prop_assert!(matches!((a, b), (Ok(a), Ok(b)) if a.kind == b.kind));
    }

    #[test]
    fn only_rebase_strategies_may_use_rebase_merges_only_ff_only_uses_ff_only(
        m in mode(),
        c in config(),
    ) {
        if let Ok(s) = select_pull_strategy(m, &c) {
            if s.rebase_merges {
                prop_assert_eq!(s.kind, PullStrategyKind::Rebase);
            }
            prop_assert_eq!(s.ff == FastForwardMode::Only, s.kind == PullStrategyKind::FfOnly);
        }
    }
}
