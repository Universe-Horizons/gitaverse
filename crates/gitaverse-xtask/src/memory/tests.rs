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
fn names_whether_the_app_narrowed_its_gpu_drivers() {
    assert_eq!(reexec_note(Some("1")), "narrowed GPU drivers");
    assert_eq!(reexec_note(Some("fallback")), "GPU re-exec fallback");
    assert_eq!(reexec_note(None), "no GPU re-exec");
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

fn sample_mb(mb: u64) -> Sample {
    Sample {
        total: Rollup {
            pss_kb: mb * 1024,
            pss_anon_kb: 40 * 1024,
            pss_file_kb: mb.saturating_sub(40) * 1024,
            uss_kb: mb.saturating_sub(60) * 1024,
            rss_kb: (mb + 25) * 1024,
        },
        app_pss_kb: mb * 1024,
        peak_rss_kb: (mb + 40) * 1024,
        children: 0,
        others: 0,
    }
}

fn result(label: &str, pss_mb: &[u64]) -> ScenarioResult {
    ScenarioResult {
        label: label.to_owned(),
        runs: pss_mb
            .iter()
            .map(|mb| Run {
                phases: vec![("settled".to_owned(), sample_mb(*mb))],
                ..Run::default()
            })
            .collect(),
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
    assert!(!defaults.report);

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
        "--report",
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
    assert!(o.breakdown && o.report);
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
    let knobs = [("GITAVERSE_MEMORY_SCRIPT".to_owned(), "ready".to_owned())];
    let cmd = app_command(
        Path::new("/bin/gitaverse"),
        &[PathBuf::from("/r"), PathBuf::from("/s")],
        &knobs,
        work,
        &options,
    );
    assert_eq!(cmd.get_program(), "dbus-run-session");
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(
        args,
        [
            "--",
            "xvfb-run",
            "-a",
            "-s",
            SCREEN,
            "/bin/gitaverse",
            "/r",
            "/s"
        ]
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
    assert!(envs.contains(&("GITAVERSE_MEMORY_SCRIPT".as_ref(), Some("ready".as_ref()))));
}

#[test]
fn names_every_scenario_and_reads_it_back() {
    for scenario in all_scenarios() {
        assert_eq!(Scenario::parse(&scenario.label()), scenario);
    }
    let labels: Vec<String> = all_scenarios().iter().map(Scenario::label).collect();
    assert_eq!(
        labels,
        [
            "empty",
            "demo",
            "100k",
            "history-100k",
            "history-1m",
            "diff",
            "cycle",
            "tabs-1",
            "tabs-10",
            "tabs-25",
            "soak"
        ]
    );
    assert_eq!(Scenario::parse("history-2500"), Scenario::History(2_500));
    assert_eq!(Scenario::parse("tabs-0"), Scenario::Folder("tabs-0".into()));
    assert_eq!(
        Scenario::parse("history-x"),
        Scenario::Folder("history-x".into())
    );
    assert_eq!(parse_count("1m"), Some(1_000_000));
    assert_eq!(parse_count("5000m"), None);
    assert_eq!(parse_count("0k"), None);
    assert_eq!(count_label(2_500), "2500");

    let o = parse(&["--scenario", "all", "--scenario", "/tmp/r"]).unwrap();
    assert_eq!(o.scenarios.len(), all_scenarios().len() + 1);
}

#[test]
fn plans_the_knobs_of_each_scenario() {
    let dir = tempfile::Builder::new()
        .prefix("xtask-memory-plan-")
        .tempdir()
        .unwrap();
    let mut out = Vec::new();
    assert_eq!(
        plan(&Scenario::Empty, dir.path(), &mut out).unwrap(),
        Plan::default()
    );
    let folder = plan(&Scenario::Folder("/r".into()), dir.path(), &mut out).unwrap();
    assert_eq!(folder.folders, [PathBuf::from("/r")]);
    assert_eq!(folder.env, Vec::<(String, String)>::new());
    let tabs = plan(&Scenario::Tabs(2), dir.path(), &mut out).unwrap();
    assert_eq!(
        tabs.folders,
        [dir.path().join("tabs-0"), dir.path().join("tabs-1")]
    );
    let sync = dir.path().join("sync").display().to_string();
    assert_eq!(
        tabs.env,
        [
            (
                "GITAVERSE_MEMORY_SCRIPT".to_owned(),
                "visit-tabs".to_owned()
            ),
            ("GITAVERSE_MEMORY_SYNC".to_owned(), sync),
        ]
    );
}

#[test]
fn reads_the_steps_of_the_apps_memory_script() {
    let text = "1 ready 1 600\n2 closed 1\n3 opened 1\n";
    assert_eq!(sync_event(text, 1).as_deref(), Some("ready 1 600"));
    assert_eq!(sync_event(text, 3).as_deref(), Some("opened 1"));
    assert_eq!(sync_event(text, 4), None);
    assert_eq!(sync_event("garbage\n", 1), None);
    assert_eq!(go_file(Path::new("/w/sync")), PathBuf::from("/w/sync.go"));
}

#[test]
fn sorts_mappings_into_categories() {
    use report::{CATEGORIES, categories, category};
    assert_eq!(category("gitaverse", "gitaverse"), "binary");
    assert_eq!(category("libgallium-25.0.7.so", "gitaverse"), "GL/Mesa");
    assert_eq!(category("libLLVM.so.19.1", "gitaverse"), "GL/Mesa");
    assert_eq!(category("libnvidia-glcore.so.580", "gitaverse"), "GL/Mesa");
    assert_eq!(category("libvulkan_radeon.so", "gitaverse"), "Vulkan ICDs");
    assert_eq!(category("libvulkan.so.1.4", "gitaverse"), "Vulkan ICDs");
    assert_eq!(category("[heap]", "gitaverse"), "[heap]");
    assert_eq!(category("[anon]", "gitaverse"), "arenas+anon");
    assert_eq!(category("NotoSans-Regular.ttf", "gitaverse"), "fonts");
    assert_eq!(category("libc.so.6", "gitaverse"), "other");
    let sums = categories(
        &[
            ("gitaverse".to_owned(), 100),
            ("libEGL_mesa.so.0".to_owned(), 10),
            ("libgallium.so".to_owned(), 20),
            ("[anon]".to_owned(), 7),
            ("libc.so.6".to_owned(), 3),
        ],
        "gitaverse",
    );
    assert_eq!(sums.len(), CATEGORIES.len());
    assert_eq!(
        sums,
        [
            ("binary", 100),
            ("GL/Mesa", 30),
            ("Vulkan ICDs", 0),
            ("fonts", 0),
            ("[heap]", 0),
            ("arenas+anon", 7),
            ("other", 3)
        ]
    );
}

#[test]
fn slopes_and_float_medians() {
    use report::{median_f, slope};
    assert!((slope(&[(1.0, 10.0), (2.0, 12.0), (3.0, 14.0)]) - 2.0).abs() < 1e-9);
    assert!(slope(&[(1.0, 10.0)]).abs() < 1e-9);
    assert!(slope(&[(1.0, 10.0), (1.0, 12.0)]).abs() < 1e-9);
    assert_eq!(median_f(&[]), None);
    assert_eq!(median_f(&[3.0, 1.0, 2.0]), Some(2.0));
    assert_eq!(median_f(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
}

fn phased(label: &str, runs: &[&[(&str, u64)]]) -> ScenarioResult {
    ScenarioResult {
        label: label.to_owned(),
        samples: Vec::new(),
        runs: runs
            .iter()
            .map(|phases| Run {
                phases: phases
                    .iter()
                    .map(|(l, mb)| ((*l).to_owned(), sample_mb(*mb)))
                    .collect(),
                commits: Some(100_600),
                ..Run::default()
            })
            .collect(),
    }
}

fn metric(metrics: &[report::Metric], scenario: &str, name: &str) -> report::Metric {
    metrics
        .iter()
        .find(|m| m.scenario == scenario && m.name == name)
        .cloned()
        .unwrap_or_else(|| panic!("no {scenario} {name}"))
}

#[test]
fn the_report_derives_each_scenarios_metrics() {
    let results = [
        result("100k", &[240, 240, 240]),
        phased(
            "history-100k",
            &[&[("loaded", 290), ("refreshed", 292)][..]; 3],
        ),
        phased(
            "diff",
            &[&[
                ("ready", 250),
                ("big", 280),
                ("hover", 283),
                ("lockfile", 300),
                ("small", 260),
            ]],
        ),
        phased(
            "cycle",
            &[&[
                ("opened 0", 240),
                ("closed 1", 236),
                ("opened 1", 241),
                ("closed 2", 237),
                ("opened 2", 242),
                ("closed 3", 238),
            ]],
        ),
        phased("tabs-1", &[&[("visited", 230)]]),
        phased("tabs-25", &[&[("visited", 254)]]),
        phased(
            "soak",
            &[&[
                ("touch 0", 240),
                ("touch 10", 241),
                ("touch 20", 242),
                ("idle", 245),
            ]],
        ),
    ];
    let m = report::metrics(&results);
    let value = |s: &str, n: &str| metric(&m, s, n).value.unwrap();
    assert!((value("100k", "settled PSS, 600 commits loaded") - 240.0).abs() < 1e-9);
    let history = metric(&m, "history-100k", "settled PSS, whole history");
    assert_eq!((history.target, history.verdict()), (Some(250.0), "misses"));
    // 50 MB more than 100k for 100,000 more commits; the peak (RSS + 40) moves as much.
    assert!((value("history-100k", "PSS per 1000 commits (vs 100k)") - 0.5).abs() < 1e-9);
    assert!((value("history-100k", "peak delta / settled delta") - 1.04).abs() < 1e-9);
    assert!((value("history-100k", "PSS growth after a refresh") - 2.0).abs() < 1e-9);
    assert!((value("diff", "delta against 100k") - 40.0).abs() < 1e-9);
    assert_eq!(
        metric(&m, "diff", "growth after the hover storm").verdict(),
        "meets"
    );
    assert!((value("diff", "change after a small file") + 40.0).abs() < 1e-9);
    let cycle = metric(&m, "cycle", "PSS slope after each close");
    assert!((cycle.value.unwrap() - 1.0).abs() < 1e-9);
    assert_eq!(cycle.verdict(), "misses");
    assert!((value("cycle", "last close minus first open") + 2.0).abs() < 1e-9);
    assert_eq!(
        metric(&m, "tabs-25", "PSS with every tab visited").verdict(),
        "misses"
    );
    assert!((value("tabs", "PSS per open tab") - 1.0).abs() < 1e-9);
    assert!((value("soak", "after the idle minus first refresh") - 5.0).abs() < 1e-9);
    // Second half: touches 10 and 20, one MB per ten touches.
    assert!((value("soak", "PSS slope, second half") - 10.0).abs() < 1e-9);

    // Without the 100k scenario the comparisons are not available.
    let alone = report::metrics(&results[1..2]);
    assert_eq!(
        metric(&alone, "history-100k", "PSS per 1000 commits (vs 100k)").value,
        None
    );

    let text = report::format_report(&results);
    assert!(text.starts_with("scenario"));
    assert!(text.contains("arenas+anon"));
    assert!(text.contains("misses"));
}

#[test]
fn the_small_repository_stream_has_the_asked_shape() {
    let stream = repos::small_repo_stream(7, 300, 40, 5, 12);
    assert_eq!(stream, repos::small_repo_stream(7, 300, 40, 5, 12));
    assert_ne!(stream, repos::small_repo_stream(8, 300, 40, 5, 12));
    assert_eq!(
        stream.lines().filter(|l| l.starts_with("commit ")).count(),
        300
    );
    assert_eq!(
        stream
            .lines()
            .filter(|l| l.starts_with("reset refs/heads/"))
            .count(),
        5
    );
    assert_eq!(
        stream
            .lines()
            .filter(|l| l.starts_with("reset refs/tags/"))
            .count(),
        12
    );
    let first_commit_files = stream
        .split("commit refs/heads/main\nmark :2\n")
        .next()
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("M 100644 inline "))
        .count();
    assert_eq!(first_commit_files, 40);
}

#[test]
fn the_edited_file_changes_about_one_line_in_twenty() {
    let original: Vec<String> = (0..20_000).map(|i| repos::generated_line(i, 0)).collect();
    let edited = repos::edited_generated(20_000);
    let changed = edited
        .lines()
        .zip(&original)
        .filter(|(a, b)| a != b)
        .count();
    assert!((800..1_200).contains(&changed), "{changed} lines changed");
    assert_ne!(repos::lock_line(5, 1), repos::lock_line(5, 2));
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn the_generated_diff_and_tab_repositories_are_cached() {
    let dir = tempfile::Builder::new()
        .prefix("xtask-memory-repos-")
        .tempdir()
        .unwrap();
    let diff = dir.path().join("diff");
    let mut out = Vec::new();
    repos::ensure_diff_repo(&diff, 2_000, 500, &mut out).unwrap();
    assert!(String::from_utf8_lossy(&out).contains("2000-line diff repository"));
    let status = git_out(&diff, &["status", "--porcelain"]);
    let mut changed: Vec<&str> = status.lines().collect();
    changed.sort_unstable();
    assert_eq!(
        changed,
        [" M README.md", " M generated.txt", " M yarn.lock"]
    );
    let mut again = Vec::new();
    repos::ensure_diff_repo(&diff, 2_000, 500, &mut again).unwrap();
    assert!(again.is_empty(), "the second call regenerates nothing");

    let small = dir.path().join("tabs-0");
    repos::ensure_small_repo(&small, 1, &mut out).unwrap();
    assert_eq!(git_out(&small, &["status", "--porcelain"]), "");
    assert_eq!(
        git_out(&small, &["rev-list", "--all", "--count"]).trim(),
        repos::SMALL_COMMITS.to_string()
    );
    assert_eq!(
        git_out(&small, &["tag", "--list"]).lines().count(),
        repos::SMALL_TAGS as usize
    );
    assert_eq!(
        git_out(&small, &["ls-files"]).lines().count(),
        repos::SMALL_FILES as usize
    );
}
