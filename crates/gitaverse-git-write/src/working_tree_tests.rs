//! Port of `write/working-tree.test.ts`.

use gitaverse_domain::Revspec;
use gitaverse_ports::{
    ApplyPatchOptions, CleanOptions, PathSelection, PathSides, Pathspec, PathspecMagic,
};

use crate::fixtures::{FakeStack, cancelled, code, o, oid_a, run};
use crate::working_tree::parse_clean_output;

const LOCK_MESSAGE: &str =
    "fatal: Unable to create '/work/my repo/.git/index.lock': File exists.\n";

fn specs(paths: &[&str]) -> Vec<Pathspec> {
    paths.iter().map(|p| Pathspec::new(*p)).collect()
}

fn sel(paths: &[&str]) -> PathSelection {
    PathSelection::Paths(specs(paths))
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn apply(index: bool, worktree: bool, reverse: bool) -> ApplyPatchOptions {
    ApplyPatchOptions {
        index,
        worktree,
        reverse,
        check: false,
    }
}

fn sides(staged: bool, worktree: bool) -> PathSides {
    PathSides { staged, worktree }
}

#[test]
fn stages_paths_literally_after_dashdash() {
    let s = FakeStack::new();
    s.spawner.on(["add"]).exit(0);
    let r = run(s
        .engine
        .working_tree
        .stage(&s.repo, &sel(&["a b.txt", "ü/[x].txt"]), &o()));
    assert!(r.is_ok());
    assert_eq!(
        s.argvs(),
        vec![argv(&[
            "--literal-pathspecs",
            "add",
            "-A",
            "--",
            "a b.txt",
            "ü/[x].txt"
        ])]
    );
    assert_eq!(
        s.calls()[0].spec.cwd.as_deref(),
        Some(std::path::Path::new("/work/my repo"))
    );
}

#[test]
fn stages_everything_with_all_and_nothing_for_an_empty_list() {
    let s = FakeStack::new();
    s.spawner.on(["add"]).exit(0);
    assert!(
        run(s
            .engine
            .working_tree
            .stage(&s.repo, &PathSelection::All, &o()))
        .is_ok()
    );
    assert!(run(s.engine.working_tree.stage(&s.repo, &sel(&[]), &o())).is_ok());
    assert_eq!(s.argvs(), vec![argv(&["--literal-pathspecs", "add", "-A"])]);
}

#[test]
fn renders_magic_pathspecs_explicitly_no_literal_pathspecs() {
    let s = FakeStack::new();
    s.spawner.on(["add"]).exit(0);
    let paths = PathSelection::Paths(vec![
        Pathspec::with_magic("*.ts", PathspecMagic::Glob),
        Pathspec::new("x"),
    ]);
    let _ = run(s.engine.working_tree.stage(&s.repo, &paths, &o()));
    assert_eq!(
        s.argvs(),
        vec![argv(&["add", "-A", "--", ":(glob)*.ts", ":(literal)x"])]
    );
}

#[test]
fn maps_an_ignored_path_to_precondition_failed_and_a_held_index_lock_to_index_locked() {
    let s = FakeStack::new();
    s.spawner
        .on(["add"])
        .stderr("The following paths are ignored by one of your .gitignore files:\nx.log\n")
        .exit(1);
    s.spawner.on(["add"]).stderr(LOCK_MESSAGE).exit(128);
    let ignored = run(s.engine.working_tree.stage(&s.repo, &sel(&["x.log"]), &o()));
    let e = ignored.expect_err("ignored");
    assert_eq!(e.code().as_str(), "PreconditionFailed");
    assert_eq!(crate::fixtures::reason(&e), "ignored");
    let locked = run(s.engine.working_tree.stage(&s.repo, &sel(&["y"]), &o()));
    assert_eq!(code(&locked), "IndexLocked");
}

#[test]
fn unstages_with_restore_staged_or_reset_q_for_all() {
    let s = FakeStack::new();
    s.spawner
        .on(["rev-parse"])
        .stdout(format!("{}\n", oid_a()))
        .times(2);
    s.spawner.on(["restore"]).exit(0);
    s.spawner.on(["reset"]).exit(0);
    let _ = run(s.engine.working_tree.unstage(&s.repo, &sel(&["a"]), &o()));
    let _ = run(s
        .engine
        .working_tree
        .unstage(&s.repo, &PathSelection::All, &o()));
    let rev_parse = argv(&[
        "--literal-pathspecs",
        "rev-parse",
        "-q",
        "--verify",
        "--end-of-options",
        "HEAD^{commit}",
    ]);
    assert_eq!(
        s.argvs(),
        vec![
            rev_parse.clone(),
            argv(&["--literal-pathspecs", "restore", "--staged", "--", "a"]),
            rev_parse,
            argv(&["--literal-pathspecs", "reset", "-q"]),
        ]
    );
    s.spawner.verify_all_consumed();
}

#[test]
fn unstages_with_rm_cached_on_an_unborn_branch() {
    let s = FakeStack::new();
    s.spawner.on(["rev-parse"]).exit(1).times(2);
    s.spawner.on(["rm"]).exit(0).times(2);
    let _ = run(s
        .engine
        .working_tree
        .unstage(&s.repo, &PathSelection::All, &o()));
    let _ = run(s
        .engine
        .working_tree
        .unstage(&s.repo, &sel(&["n.txt"]), &o()));
    let rms: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|a| a.iter().any(|x| x == "rm"))
        .collect();
    assert_eq!(
        rms,
        vec![
            argv(&[
                "--literal-pathspecs",
                "rm",
                "--cached",
                "-r",
                "-q",
                "--ignore-unmatch",
                "--",
                "."
            ]),
            argv(&[
                "--literal-pathspecs",
                "rm",
                "--cached",
                "-r",
                "-q",
                "--ignore-unmatch",
                "--",
                "n.txt"
            ]),
        ]
    );
    assert!(run(s.engine.working_tree.unstage(&s.repo, &sel(&[]), &o())).is_ok());
    assert_eq!(s.calls().len(), 4);
}

#[test]
fn applies_patches_through_stdin_with_the_right_target_flags() {
    let s = FakeStack::new();
    s.spawner.on(["apply"]).exit(0).persist();
    let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\r\n+b\r\n";
    let wt = &s.engine.working_tree;
    let _ = run(wt.apply_patch(&s.repo, patch, &apply(true, false, false), &o()));
    let _ = run(wt.apply_patch(&s.repo, patch, &apply(true, true, true), &o()));
    let check = ApplyPatchOptions {
        check: true,
        ..apply(false, true, false)
    };
    let _ = run(wt.apply_patch(&s.repo, patch, &check, &o()));
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "apply",
                "--cached",
                "--whitespace=nowarn"
            ]),
            argv(&[
                "--literal-pathspecs",
                "apply",
                "--index",
                "--reverse",
                "--whitespace=nowarn"
            ]),
            argv(&[
                "--literal-pathspecs",
                "apply",
                "--check",
                "--whitespace=nowarn"
            ]),
        ]
    );
    assert_eq!(s.stdin_of(0), patch);
    assert!(!s.calls()[0].args().iter().any(|a| a.contains("diff --git")));
}

#[test]
fn refuses_invalid_apply_patch_input_before_spawning_maps_apply_failures() {
    let s = FakeStack::new();
    let wt = &s.engine.working_tree;
    let none = run(wt.apply_patch(&s.repo, "x", &apply(false, false, false), &o()));
    assert_eq!(code(&none), "InvalidArgument");
    let empty = run(wt.apply_patch(&s.repo, "", &apply(true, false, false), &o()));
    assert_eq!(code(&empty), "InvalidArgument");
    assert!(s.calls().is_empty());
    s.spawner
        .on(["apply"])
        .stderr("error: No valid patches in input (allow with \"--allow-empty\")\n")
        .exit(128);
    s.spawner
        .on(["apply"])
        .stderr("error: patch failed: x:1\nerror: x: patch does not apply\n")
        .exit(1);
    s.spawner
        .on(["apply"])
        .stderr("error: y: does not exist in index\n")
        .exit(1);
    s.spawner
        .on(["apply"])
        .stderr("error: corrupt patch at line 3\n")
        .exit(128);
    let codes: Vec<String> = (0..4)
        .map(|_| {
            code(&run(wt.apply_patch(
                &s.repo,
                "p",
                &apply(true, false, false),
                &o(),
            )))
        })
        .collect();
    assert_eq!(
        codes,
        ["InvalidArgument", "Conflict", "Conflict", "InvalidArgument"]
    );
}

#[test]
fn discards_per_side() {
    let s = FakeStack::new();
    s.spawner.on(["restore"]).exit(0).persist();
    s.spawner
        .on(["rev-parse"])
        .stdout(format!("{}\n", oid_a()))
        .times(2);
    let wt = &s.engine.working_tree;
    let a = specs(&["a"]);
    let _ = run(wt.discard(&s.repo, &a, &sides(false, true), &o()));
    let _ = run(wt.discard(&s.repo, &a, &sides(true, true), &o()));
    let _ = run(wt.discard(&s.repo, &a, &sides(true, false), &o()));
    let restores: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|x| x.iter().any(|y| y == "restore"))
        .collect();
    assert_eq!(
        restores,
        vec![
            argv(&["--literal-pathspecs", "restore", "--worktree", "--", "a"]),
            argv(&[
                "--literal-pathspecs",
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
                "a"
            ]),
            argv(&["--literal-pathspecs", "restore", "--staged", "--", "a"]),
        ]
    );
    let bad = run(wt.discard(&s.repo, &a, &sides(false, false), &o()));
    assert_eq!(code(&bad), "InvalidArgument");
    assert!(run(wt.discard(&s.repo, &[], &sides(true, true), &o())).is_ok());
}

#[test]
fn discards_staged_additions_with_rm_f_on_an_unborn_branch() {
    let s = FakeStack::new();
    s.spawner.on(["rev-parse"]).exit(1);
    s.spawner.on(["rm"]).exit(0);
    let _ = run(s
        .engine
        .working_tree
        .discard(&s.repo, &specs(&["n"]), &sides(true, true), &o()));
    assert_eq!(
        s.argvs()[1],
        argv(&[
            "--literal-pathspecs",
            "rm",
            "-f",
            "-r",
            "-q",
            "--ignore-unmatch",
            "--",
            "n"
        ])
    );
}

#[test]
fn cleans_with_the_requested_flags_and_parses_quoted_output() {
    let s = FakeStack::new();
    s.spawner
        .on(["clean", "-n"])
        .stdout("Would remove \"tab\\there\"\nWould remove dir with space/\n");
    s.spawner.on(["clean", "-f"]).stdout("Removing x\n");
    let listed = run(s.engine.working_tree.clean(
        &s.repo,
        None,
        &CleanOptions {
            directories: true,
            ignored: true,
            dry_run: true,
        },
        &o(),
    ))
    .unwrap();
    let listed: Vec<&str> = listed
        .iter()
        .map(gitaverse_domain::RepoRelativePath::as_str)
        .collect();
    assert_eq!(listed, ["tab\there", "dir with space"]);
    let x = specs(&["x"]);
    let removed =
        run(s
            .engine
            .working_tree
            .clean(&s.repo, Some(&x), &CleanOptions::default(), &o()))
        .unwrap();
    assert_eq!(
        removed
            .iter()
            .map(gitaverse_domain::RepoRelativePath::as_str)
            .collect::<Vec<_>>(),
        ["x"]
    );
    assert_eq!(
        s.argvs(),
        vec![
            argv(&["--literal-pathspecs", "clean", "-n", "-d", "-x"]),
            argv(&["--literal-pathspecs", "clean", "-f", "--", "x"]),
        ]
    );
    let none = run(s.engine.working_tree.clean(
        &s.repo,
        Some(&[]),
        &CleanOptions {
            directories: true,
            ignored: true,
            dry_run: false,
        },
        &o(),
    ));
    assert!(none.is_ok());
    assert_eq!(s.calls().len(), 2);
}

#[test]
fn restores_from_a_revision_and_removes_from_the_index() {
    let s = FakeStack::new();
    s.spawner.on(["restore"]).exit(0);
    s.spawner.on(["rm"]).exit(0);
    let wt = &s.engine.working_tree;
    let rev = Revspec::parse("v1~2").unwrap();
    let _ = run(wt.restore(&s.repo, &rev, &specs(&["a"]), &sides(true, false), &o()));
    let _ = run(wt.remove_from_index(&s.repo, &specs(&["dir"]), &o()));
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "restore",
                "--source=v1~2",
                "--staged",
                "--",
                "a"
            ]),
            argv(&[
                "--literal-pathspecs",
                "rm",
                "--cached",
                "-r",
                "-q",
                "--",
                "dir"
            ]),
        ]
    );
    let head = Revspec::parse("HEAD").unwrap();
    let none = run(wt.restore(&s.repo, &head, &specs(&["a"]), &sides(false, false), &o()));
    assert_eq!(code(&none), "InvalidArgument");
    assert!(run(wt.restore(&s.repo, &head, &[], &sides(true, true), &o())).is_ok());
    assert!(run(wt.remove_from_index(&s.repo, &[], &o())).is_ok());
    assert_eq!(s.calls().len(), 2);
}

#[test]
fn returns_cancelled_without_spawning_when_the_signal_is_already_aborted() {
    let s = FakeStack::new();
    let r = run(s
        .engine
        .working_tree
        .stage(&s.repo, &PathSelection::All, &cancelled()));
    assert_eq!(code(&r), "Cancelled");
    assert!(s.calls().is_empty());
}

// parseCleanOutput

#[test]
fn ignores_unrelated_lines_and_cr_strips_the_directory_slash() {
    let out = b"warning: x\nRemoving a/\r\nWould remove b\n\nSkipping repository c/\n";
    let paths: Vec<String> = parse_clean_output(out)
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect();
    assert_eq!(paths, ["a", "b"]);
}
