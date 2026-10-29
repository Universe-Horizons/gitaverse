//! The `/proc` parsers, the table, the budget and the generated history of `measure-memory`.

use super::*;

const ROLLUP: &str = "\
5592f1a0e000-7ffd0b5e1000 ---p 00000000 00:00 0                          [rollup]
Rss:              268412 kB
Pss:              241020 kB
Pss_Dirty:         60088 kB
Pss_Anon:          47112 kB
Pss_File:         193440 kB
Pss_Shmem:           468 kB
Shared_Clean:      29280 kB
Private_Clean:     20000 kB
Private_Dirty:     51000 kB
";

#[test]
fn reads_the_pss_fields_of_smaps_rollup() {
    assert_eq!(
        parse_rollup(ROLLUP),
        Rollup {
            pss_kb: 241_020,
            pss_anon_kb: 47_112,
            pss_file_kb: 193_440,
            uss_kb: 71_000,
            rss_kb: 268_412,
        }
    );
    // `Pss:` is not confused with `Pss_Dirty:`, and missing fields are 0.
    assert_eq!(parse_rollup("Pss_Dirty: 5 kB\n"), Rollup::default());
    assert_eq!(
        kb_field("VmRSS:\t  1000 kB\nVmHWM:\t  2048 kB\n", "VmHWM:"),
        2048
    );
}

#[test]
fn rollups_add_up_over_processes() {
    let mut total = parse_rollup(ROLLUP);
    total += parse_rollup(
        "Rss: 10 kB\nPss: 4 kB\nPss_Anon: 3 kB\nPss_File: 1 kB\nPrivate_Dirty: 2 kB\n",
    );
    assert_eq!(total.pss_kb, 241_024);
    assert_eq!(total.pss_anon_kb, 47_115);
    assert_eq!(total.pss_file_kb, 193_441);
    assert_eq!(total.uss_kb, 71_002);
    assert_eq!(total.rss_kb, 268_422);
}

#[test]
fn reads_the_parent_pid_after_the_command_name() {
    assert_eq!(
        parse_stat_ppid("1234 (gitaverse) S 1200 1234 1200 0"),
        Some(1200)
    );
    // A command name with spaces and parentheses.
    assert_eq!(parse_stat_ppid("77 (a) b (c) R 5 77 5 0"), Some(5));
    assert_eq!(parse_stat_ppid("garbage"), None);
}

#[test]
fn walks_the_process_tree_below_a_root() {
    // xvfb-run (10) runs Xvfb (11) and the app (12); the app runs git (13), which runs a
    // helper (14). 20 is unrelated.
    let procs = [(11, 10), (12, 10), (13, 12), (14, 13), (20, 1), (10, 1)];
    assert_eq!(descendants(12, &procs), vec![12, 13, 14]);
    assert_eq!(descendants(10, &procs), vec![10, 11, 12, 13, 14]);
    assert_eq!(descendants(99, &procs), vec![99]);
}

#[test]
fn groups_smaps_by_mapping_largest_first() {
    let smaps = "\
55d0c0000000-55d0c4000000 r-xp 00000000 103:05 1234 /home/u/target/release/gitaverse
Pss:               46000 kB
55d0c4000000-55d0c5000000 rw-p 00000000 00:00 0                          [heap]
Pss:               30000 kB
7f0000000000-7f0001000000 rw-p 00000000 00:00 0
Pss:                8000 kB
7f0001000000-7f0002000000 r-xp 00000000 103:05 99 /usr/lib/x86_64-linux-gnu/libnvidia-glcore.so.580
Pss:               60000 kB
7f0002000000-7f0003000000 r--p 00100000 103:05 99 /usr/lib/x86_64-linux-gnu/libnvidia-glcore.so.580
Pss:                5000 kB
7f0003000000-7f0003001000 rw-s 00000000 00:06 7 /dev/nvidiactl
Pss:                   0 kB
";
    assert_eq!(
        breakdown(smaps),
        vec![
            ("libnvidia-glcore.so.580".to_owned(), 65_000),
            ("gitaverse".to_owned(), 46_000),
            ("[heap]".to_owned(), 30_000),
            ("[anon]".to_owned(), 8_000),
        ]
    );
}

#[test]
fn reads_one_variable_of_a_process_environment() {
    let environ = b"HOME=/tmp/h\0DISPLAY=:99\0EMPTY=\0";
    assert_eq!(environ_var(environ, "DISPLAY").as_deref(), Some(":99"));
    assert_eq!(environ_var(environ, "EMPTY").as_deref(), Some(""));
    assert_eq!(environ_var(environ, "DISP"), None);
}

#[test]
fn names_the_executable_of_a_process() {
    assert_eq!(exe_name("/repo/target/release/gitaverse"), "gitaverse");
    assert_eq!(
        exe_name("/repo/target/debug/gitaverse (deleted)"),
        "gitaverse"
    );
    assert_eq!(exe_name("gitaverse-glibc"), "gitaverse-glibc");
}

#[test]
fn medians_and_megabytes() {
    assert_eq!(median(&[]), 0);
    assert_eq!(median(&[3, 1, 2]), 2);
    assert_eq!(median(&[4, 1, 3, 2]), 2);
    assert_eq!(mb(256_000), "250.0");
    assert_eq!(mb(241_020), "235.4");
    assert_eq!(mb(0), "0.0");
}

fn result(label: &str, pss_mb: &[u64]) -> ScenarioResult {
    ScenarioResult {
        label: label.to_owned(),
        samples: pss_mb
            .iter()
            .map(|mb| Sample {
                total: Rollup {
                    pss_kb: mb * 1024,
                    pss_anon_kb: 40 * 1024,
                    pss_file_kb: (mb - 40) * 1024,
                    uss_kb: (mb - 60) * 1024,
                    rss_kb: (mb + 25) * 1024,
                },
                app_pss_kb: mb * 1024,
                peak_rss_kb: (mb + 40) * 1024,
                children: 0,
                others: 0,
            })
            .collect(),
    }
}

#[test]
fn the_table_reports_medians_and_the_range_of_the_runs() {
    let table = format_table(&[
        result("empty", &[230, 238, 232]),
        result("100k", &[263, 251, 255]),
    ]);
    let lines: Vec<&str> = table.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].starts_with("scenario"));
    let empty: Vec<&str> = lines[1].split_whitespace().collect();
    assert_eq!(
        empty,
        [
            "empty",
            "3",
            "232.0",
            "230.0-238.0",
            "232.0",
            "40.0",
            "192.0",
            "172.0",
            "257.0",
            "272.0",
            "1"
        ]
    );
    assert!(lines[2].starts_with("100k"));
    assert!(lines[2].contains(" 255.0 "));
}

#[test]
fn the_budget_compares_the_median() {
    assert_eq!(over_budget(&result("100k", &[240, 260, 249]), 250), None);
    assert_eq!(
        over_budget(&result("100k", &[263, 251, 255]), 250).as_deref(),
        Some("over budget: 100k median 255.0 MB PSS > 250 MB")
    );
}

fn parse(args: &[&str]) -> Result<Options> {
    Options::parse(&mut Args::new(
        args.iter().map(|a| (*a).to_owned()).collect(),
    ))
}

#[test]
fn parses_the_command_line() {
    let defaults = parse(&[]).unwrap();
    assert_eq!(defaults.scenarios, vec![Scenario::Empty, Scenario::Large]);
    assert_eq!(defaults.runs, DEFAULT_RUNS);
    assert_eq!(defaults.settle, DEFAULT_SETTLE);
    assert_eq!(defaults.budget_mb, None);
    assert!(defaults.binary.is_none() && defaults.env.is_empty() && !defaults.breakdown);

    let o = parse(&[
        "--scenario",
        "100k",
        "--scenario=demo",
        "--scenario=/tmp/repo",
        "--runs",
        "5",
        "--settle-secs=4",
        "--budget-mb",
        "250",
        "--env",
        "MALLOC_ARENA_MAX=2",
        "--binary",
        "target/release/gitaverse",
        "--breakdown",
    ])
    .unwrap();
    assert_eq!(
        o.scenarios,
        vec![
            Scenario::Large,
            Scenario::Demo,
            Scenario::Folder(PathBuf::from("/tmp/repo"))
        ]
    );
    assert_eq!(o.runs, 5);
    assert_eq!(o.settle, Duration::from_secs(4));
    assert_eq!(o.budget_mb, Some(250));
    assert_eq!(o.env, vec![("MALLOC_ARENA_MAX".to_owned(), "2".to_owned())]);
    assert_eq!(o.binary, Some(PathBuf::from("target/release/gitaverse")));
    assert!(o.breakdown);
    assert_eq!(o.scenarios[1].label(), "demo");
    assert_eq!(o.scenarios[2].label(), "/tmp/repo");

    for bad in [
        &["--runs", "three"][..],
        &["--env", "NOVALUE"],
        &["--budget-mb", "250", "--scenario", "empty"],
        &["--unknown"],
    ] {
        let error = parse(bad).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidArgument, "{bad:?}");
    }
}

#[test]
fn the_history_stream_is_the_spikes_deterministic_shape() {
    let stream = fast_import_stream(10_000);
    assert_eq!(stream, fast_import_stream(10_000));
    let commits = stream.lines().filter(|l| l.starts_with("commit ")).count();
    assert_eq!(commits, 10_000);
    assert!(stream.starts_with("commit refs/heads/main\nmark :1\nauthor Developer "));
    let merges = stream.lines().filter(|l| l.starts_with("merge :")).count();
    assert!(merges > 100, "{merges} merges");
    // At most eight topic branches.
    assert!(stream.lines().any(|l| l == "commit refs/heads/topic/0"));
    assert!(!stream.lines().any(|l| l == "commit refs/heads/topic/8"));
    // A tag every 2,000 trunk commits.
    assert!(stream.contains("reset refs/tags/v1\nfrom :"));
}

#[test]
fn the_generated_repository_is_cached() {
    let dir = tempfile::Builder::new()
        .prefix("xtask-memory-")
        .tempdir()
        .unwrap();
    let repo = dir.path().join("repo");
    let mut out = Vec::new();
    ensure_large_repo(&repo, 300, &mut out).unwrap();
    assert!(String::from_utf8_lossy(&out).contains("generating the 300-commit repository"));
    let count = Command::new("git")
        .current_dir(&repo)
        .args(["rev-list", "--all", "--count"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&count.stdout).trim(), "300");
    assert!(repo.join(".git/objects/info/commit-graph").exists());

    let mut again = Vec::new();
    ensure_large_repo(&repo, 300, &mut again).unwrap();
    assert!(again.is_empty(), "the second call regenerates nothing");
}

#[test]
fn the_run_is_isolated_from_the_users_session() {
    let work = Path::new("/repo/target/memory");
    let options = parse(&["--env", "MALLOC_ARENA_MAX=2"]).unwrap();
    let cmd = app_command(
        Path::new("/bin/gitaverse"),
        Some(Path::new("/r")),
        work,
        &options,
    );
    assert_eq!(cmd.get_program(), "dbus-run-session");
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(
        args,
        ["--", "xvfb-run", "-a", "-s", SCREEN, "/bin/gitaverse", "/r"]
    );
    let envs: Vec<_> = cmd.get_envs().collect();
    // The user's display, Wayland socket and session bus are removed, so GPUI draws on Xvfb.
    for var in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"] {
        assert!(envs.contains(&(var.as_ref(), None)), "{var}");
    }
    // HOME and every XDG directory, the runtime one included, are under the task's folder.
    for var in ["HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR"] {
        let value = envs
            .iter()
            .find(|(k, _)| *k == var)
            .and_then(|(_, v)| *v)
            .unwrap();
        assert!(Path::new(value).starts_with(work), "{var}");
    }
    assert!(envs.contains(&("MALLOC_ARENA_MAX".as_ref(), Some("2".as_ref()))));
}
