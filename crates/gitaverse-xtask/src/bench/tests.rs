//! The bench protocol, evaluation, summary and harness.

use std::time::Duration;

use super::harness::{Bench, selected};
use super::*;

fn record(name: &str, median_ns: u64) -> BenchRecord {
    BenchRecord {
        name: name.to_owned(),
        iterations: 3,
        mean_ns: median_ns,
        median_ns,
        min_ns: median_ns,
        max_ns: median_ns,
        target_ns: None,
        metrics: Vec::new(),
    }
}

#[test]
fn a_record_round_trips_through_its_protocol_line() {
    let mut r = record("graph/100k layout", 21_000_000);
    r.target_ns = Some(1_500_000_000);
    r.metrics.push(Metric {
        name: "layout bytes".to_owned(),
        value: 3_200_000.0,
        unit: "B".to_owned(),
        max: Some(41_943_040.0),
    });
    let line = format_line(&r).unwrap();
    assert!(line.starts_with("gitaverse-bench {\"name\":\"graph/100k layout\""));
    assert!(line.contains("\"medianNs\":21000000"));
    assert!(!line.contains('\n'));
    assert_eq!(parse_line(&line).unwrap().unwrap(), r);
    assert_eq!(parse_line(&format!("{line}\r")).unwrap().unwrap(), r);
}

#[test]
fn optional_fields_may_be_left_out_and_other_lines_are_not_records() {
    let line = r#"gitaverse-bench {"name":"a","iterations":1,"meanNs":1,"medianNs":1,"minNs":1,"maxNs":1}"#;
    let r = parse_line(line).unwrap().unwrap();
    assert_eq!(r.target_ns, None);
    assert!(r.metrics.is_empty(), "{:?}", r.metrics);
    assert!(parse_line("100k rows: full layout: 21ms per iteration").is_none());
    assert!(parse_line("  gitaverse-bench {}").is_none());
    assert_eq!(
        parse_line("gitaverse-bench {\"name\":1}")
            .unwrap()
            .unwrap_err()
            .code(),
        ErrorCode::ParseError
    );
}

#[test]
fn a_median_over_the_target_or_a_metric_over_its_max_fails() {
    let mut slow = record("slow", 2_000);
    slow.target_ns = Some(1_000);
    let mut fast = record("fast", 500);
    fast.target_ns = Some(1_000);
    let mut big = record("big", 1);
    big.metrics.push(Metric {
        name: "store".to_owned(),
        value: 151.0,
        unit: "MB".to_owned(),
        max: Some(150.0),
    });
    let outcomes = evaluate(&[slow, fast, big], None, DEFAULT_TOLERANCE_PERCENT);
    assert_eq!(
        outcomes[0].problems,
        vec!["median 2.0 µs is over the target 1.0 µs"]
    );
    assert!(
        outcomes[1].problems.is_empty(),
        "{:?}",
        outcomes[1].problems
    );
    assert_eq!(
        outcomes[2].problems,
        vec!["store 151 MB is over the target 150 MB"]
    );
}

#[test]
fn a_median_beyond_the_tolerance_of_the_baseline_is_a_regression() {
    let baseline = Results {
        version: 1,
        results: vec![
            record("a", 1_000_000),
            record("b", 1_000_000),
            record("zero", 0),
        ],
    };
    let outcomes = evaluate(
        &[
            record("a", 1_200_000),
            record("b", 1_300_000),
            record("new", 5),
            record("zero", 5),
        ],
        Some(&baseline),
        25.0,
    );
    assert!(
        outcomes[0].problems.is_empty(),
        "{:?}",
        outcomes[0].problems
    );
    assert_eq!(outcomes[0].baseline_median_ns, Some(1_000_000));
    assert_eq!(
        outcomes[1].problems,
        vec!["median 1.3 ms is 30% slower than the baseline 1.0 ms"]
    );
    assert_eq!(outcomes[2].baseline_median_ns, None);
    assert!(
        outcomes[2].problems.is_empty(),
        "{:?}",
        outcomes[2].problems
    );
    assert!(
        outcomes[3].problems.is_empty(),
        "a zero baseline is not compared"
    );
}

#[test]
fn durations_are_formatted_with_a_unit() {
    assert_eq!(format_ns(850), "850 ns");
    assert_eq!(format_ns(21_300), "21.3 µs");
    assert_eq!(format_ns(21_300_000), "21.3 ms");
    assert_eq!(format_ns(1_500_000_000), "1.50 s");
}

#[test]
fn collect_forwards_every_line_and_keeps_the_records() {
    let r = record("x", 10);
    let input = format!(
        "Running benches\n{}\nplain line\n",
        format_line(&r).unwrap()
    );
    let mut out = Vec::new();
    let records = collect(input.as_bytes(), &mut out).unwrap();
    assert_eq!(records, vec![r]);
    assert_eq!(String::from_utf8(out).unwrap(), input);
    let bad = "gitaverse-bench nope\n";
    assert!(collect(bad.as_bytes(), &mut Vec::new()).is_err());
}

#[test]
fn the_summary_marks_failures_and_counts_them() {
    let mut slow = record("slow", 2_000);
    slow.target_ns = Some(1_000);
    let outcomes = evaluate(&[record("ok", 10), slow], None, 25.0);
    let mut out = Vec::new();
    write_summary(&outcomes, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("bench: 2 benchmarks\n  ok   ok: median 10 ns"));
    assert!(text.contains(
        "  FAIL slow: median 2.0 µs (min 2.0 µs, max 2.0 µs, 3 iterations, target 1.0 µs)"
    ));
    assert!(text.ends_with("bench: 1 failed\n"));
}

#[test]
fn an_empty_summary_says_why() {
    let mut out = Vec::new();
    write_summary(&[], &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "bench: 0 benchmarks\n  no `gitaverse-bench` lines: bench targets that print other output \
         are shown above\nbench: 0 failed\n"
    );
}

#[test]
fn the_bench_command_selects_packages_and_passes_the_filter() {
    let args = |cmd: &Command| -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(
        args(&bench_command(Path::new("/r"), &[], None)),
        vec!["bench", "--workspace", "--bench", "*"]
    );
    assert_eq!(
        args(&bench_command(
            Path::new("/r"),
            &["gitaverse-graph".to_owned()],
            Some("100k")
        )),
        vec![
            "bench",
            "-p",
            "gitaverse-graph",
            "--bench",
            "*",
            "--",
            "100k"
        ]
    );
}

#[test]
fn bad_options_are_usage_errors_before_anything_runs() {
    let run = |list: &[&str]| {
        let mut args = Args::new(list.iter().map(|s| (*s).to_owned()).collect());
        command(&mut args, Path::new("/nonexistent"), &mut Vec::new())
            .unwrap_err()
            .code()
    };
    assert_eq!(run(&["--tolerance", "-1"]), ErrorCode::InvalidArgument);
    assert_eq!(run(&["--tolerance", "x"]), ErrorCode::InvalidArgument);
    assert_eq!(run(&["--what"]), ErrorCode::InvalidArgument);
    assert_eq!(run(&["--baseline", "/nonexistent/b.json"]), ErrorCode::Io);
}

#[test]
fn a_baseline_file_must_be_a_results_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.json");
    std::fs::write(&path, "{\"version\":1}").unwrap();
    assert_eq!(
        read_results(&path).unwrap_err().code(),
        ErrorCode::ParseError
    );
    let results = Results {
        version: 1,
        results: vec![record("a", 1)],
    };
    std::fs::write(&path, serde_json::to_string(&results).unwrap()).unwrap();
    assert_eq!(read_results(&path).unwrap(), results);
}

#[test]
fn the_harness_measures_iterations_and_prints_one_protocol_line() {
    let mut calls = 0;
    let mut out = Vec::new();
    let r = Bench::new("h/count")
        .iterations(4)
        .warmup(2)
        .target(Duration::from_secs(60))
        .metric("rows", 3.0, "rows", Some(10.0))
        .run(&mut out, || {
            calls += 1;
            calls
        })
        .unwrap();
    assert_eq!(calls, 6);
    assert_eq!(r.iterations, 4);
    assert!(r.min_ns <= r.median_ns && r.median_ns <= r.max_ns);
    assert!(r.min_ns <= r.mean_ns && r.mean_ns <= r.max_ns);
    assert_eq!(r.target_ns, Some(60_000_000_000));
    let text = String::from_utf8(out).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert_eq!(parse_line(text.trim_end()).unwrap().unwrap(), r);
    let outcomes = evaluate(&[r], None, 25.0);
    assert!(
        outcomes[0].problems.is_empty(),
        "{:?}",
        outcomes[0].problems
    );
}

#[test]
fn the_harness_runs_at_least_one_iteration() {
    assert_eq!(Bench::new("h").iterations(0).measure(|| ()).iterations, 1);
}

#[test]
fn the_filter_ignores_cargo_flags_and_matches_substrings() {
    let args = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert!(selected("graph/100k", &args(&["--bench"])));
    assert!(selected("graph/100k", &args(&["--bench", "100k"])));
    assert!(!selected("graph/1M", &args(&["--bench", "100k"])));
}

#[test]
fn the_median_of_an_even_count_stays_between_the_middle_samples() {
    let b = Bench::new("h/median");
    let r = b.record(&[Duration::from_nanos(1), Duration::from_nanos(1)]);
    assert_eq!((r.min_ns, r.median_ns, r.max_ns), (1, 1, 1));
    let r = b.record(&[
        Duration::from_nanos(3),
        Duration::from_nanos(1),
        Duration::from_nanos(4),
        Duration::from_nanos(8),
    ]);
    assert_eq!(
        (r.min_ns, r.median_ns, r.max_ns, r.iterations),
        (1, 3, 8, 4)
    );
}
