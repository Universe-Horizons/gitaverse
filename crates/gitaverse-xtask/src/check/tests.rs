//! The gate's steps and the step runner (with a scripted runner; the real one spawns cargo).

use super::*;

fn shown(steps: &[Step]) -> Vec<String> {
    steps.iter().map(Step::display).collect()
}

#[test]
fn the_default_gate_is_the_local_gate() {
    assert_eq!(
        shown(&steps(&Options::default())),
        vec![
            "cargo fmt --all --check",
            "cargo clippy --workspace --all-targets --all-features -- -D warnings",
            "cargo xtask check-crate-graph --strict",
            "cargo xtask check-traceability --strict",
            "cargo xtask check-docs",
            "cargo xtask check-test-egress",
            "cargo test --workspace --all-features",
        ]
    );
}

#[test]
fn fix_formats_no_test_skips_the_tests_and_trailing_args_go_to_cargo_test() {
    let fixed = steps(&Options {
        fix: true,
        no_test: true,
        test_args: Vec::new(),
    });
    assert_eq!(shown(&fixed)[0], "cargo fmt --all");
    assert_eq!(fixed.len(), 6);
    let filtered = steps(&Options {
        test_args: vec![
            "--no-fail-fast".to_owned(),
            "--".to_owned(),
            "--nocapture".to_owned(),
        ],
        ..Options::default()
    });
    assert_eq!(
        shown(&filtered).last().unwrap(),
        "cargo test --workspace --all-features --no-fail-fast -- --nocapture"
    );
}

fn scripted(failing: &'static [usize]) -> impl FnMut(&Step, &mut dyn Write) -> Result<u8> {
    let mut index = 0;
    move |_, _| {
        index += 1;
        Ok(u8::from(failing.contains(&index)))
    }
}

#[test]
fn stops_at_the_first_failure_unless_keep_going() {
    let all = steps(&Options::default());
    let mut out = Vec::new();
    let failed = run_steps(&all, false, &mut out, &mut scripted(&[2, 5])).unwrap();
    assert_eq!(failed, vec![all[1].display()]);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("==> cargo fmt --all --check\n==> cargo clippy"));
    assert!(!out.contains("check-crate-graph"));
    assert!(out.ends_with(&format!("check: failed: {}\n", all[1].display())));

    let mut out = Vec::new();
    let failed = run_steps(&all, true, &mut out, &mut scripted(&[2, 5])).unwrap();
    assert_eq!(failed, vec![all[1].display(), all[4].display()]);
}

#[test]
fn reports_success_when_every_step_passes() {
    let mut out = Vec::new();
    let failed = run_steps(
        &steps(&Options::default()),
        false,
        &mut out,
        &mut scripted(&[]),
    )
    .unwrap();
    assert_eq!(failed, Vec::<String>::new());
    assert!(
        String::from_utf8(out)
            .unwrap()
            .ends_with("check: all steps passed\n")
    );
}

#[test]
fn the_in_process_checks_run_against_the_repository() {
    let mut out = Vec::new();
    let code = run_step(
        &Step::Task("check-docs", Vec::new()),
        &crate::repo_root(),
        &mut out,
    )
    .unwrap();
    let out = String::from_utf8(out).unwrap();
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("check-docs: "));
}

#[test]
fn unknown_options_are_usage_errors() {
    let mut out = Vec::new();
    let err = command(
        &mut Args::new(vec!["--bogus".to_owned()]),
        Path::new("."),
        &mut out,
    )
    .unwrap_err();
    assert!(err.to_string().contains("unknown option `--bogus`"));
}
