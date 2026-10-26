//! `MergeToolPort` with real processes: a scripted "merge tool" stands in for Meld, `KDiff3`, …
//! Port of `rewrite/mergetool.int.test.ts` (POSIX only, as in TypeScript); every test builds its
//! own isolated environment.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test helpers fail like assertions; plain emptiness assertions as in TS"
)]
#![cfg(unix)]

mod support;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_fixtures::{IsolatedGitEnv, Repo};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{MergeToolCommand, MergeToolResult};
use support::{
    IntStack, TEXT, build_scenario, code, expect_err, git_fail, info_of, int_stack_with, o, reason,
    rel, run, unwrap,
};

const MERGE_SH: &str = r#"log="$1"; code="$2"; shift 2
printf "%s\n" "$@" > "$log"
ls "$(dirname "$1")" >> "$log"
cat "$1" > "$log.base"
if [ "$code" = keep ]; then exit 0; fi
if [ "$code" = sleep ]; then sleep 30; exit 0; fi
cat "$2" "$3" > "$4"
exit "$code"
"#;

struct Case {
    stack: IntStack,
    repo: Repo,
    info: RepositoryInfo,
    tool_dir: PathBuf,
    _env: IsolatedGitEnv,
}

/// The scenario `name` with `git merge theirs` stopped on its conflicts, and the tool script.
fn case_with(name: &str, with_spawner: bool) -> Case {
    let env = IsolatedGitEnv::new();
    let stack = int_stack_with(&env, with_spawner);
    let tool_dir = env.home().join("tools");
    std::fs::create_dir_all(&tool_dir).unwrap();
    std::fs::write(tool_dir.join("merge.sh"), MERGE_SH).unwrap();
    let repo = build_scenario(&env, name);
    git_fail(&repo, &["merge", "theirs"]);
    let info = info_of(&repo, &format!("tool-{name}"));
    Case {
        stack,
        repo,
        info,
        tool_dir,
        _env: env,
    }
}

fn case(name: &str) -> Case {
    case_with(name, true)
}

fn script(c: &Case) -> String {
    c.tool_dir.join("merge.sh").to_string_lossy().into_owned()
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|a| (*a).to_owned()).collect()
}

/// `/bin/sh merge.sh <log> <code> $BASE ${LOCAL} $REMOTE --out=$MERGED`.
fn tool(c: &Case, log: &str, code: &str, trust_exit_code: bool) -> MergeToolCommand {
    MergeToolCommand {
        executable: "/bin/sh".into(),
        args: args(&[
            &script(c),
            log,
            code,
            "$BASE",
            "${LOCAL}",
            "$REMOTE",
            "--out=$MERGED",
        ]),
        trust_exit_code,
    }
}

fn log_path(c: &Case, n: u32) -> String {
    c.repo
        .path()
        .parent()
        .unwrap()
        .join(format!("tool-{n}.log"))
        .to_string_lossy()
        .into_owned()
}

fn tmp_entries(repo: &Repo) -> Vec<String> {
    let tmp = repo.git_dir().join("gitaverse").join("mergetool");
    if !tmp.exists() {
        return Vec::new();
    }
    std::fs::read_dir(tmp)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

fn basename(p: &str) -> String {
    Path::new(p)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

#[test]
#[ignore = "real-git"]
fn passes_the_three_stages_and_the_worktree_file_then_removes_the_temporary_files() {
    let c = case("content");
    let log = log_path(&c, 1);
    // The script writes to "$4", which is "--out=<path>": strip the prefix through a wrapper.
    let wrapper = MergeToolCommand {
        executable: "/bin/sh".into(),
        args: args(&[
            "-c",
            r#"f="$4"; exec sh "$0" "$5" 0 "$1" "$2" "$3" "${f#--out=}""#,
            &script(&c),
            "$BASE",
            "$LOCAL",
            "$REMOTE",
            "--out=$MERGED",
            &log,
        ]),
        trust_exit_code: false,
    };
    let out = unwrap(run(c.stack.engine.merge_tool.launch(
        &c.info,
        &rel("f.txt"),
        &wrapper,
        &o(),
    )));
    assert_eq!(
        out,
        MergeToolResult {
            exit_code: Some(0),
            resolved: true
        }
    );
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.split('\n').collect();
    let (base, local, remote, merged) = (lines[0], lines[1], lines[2], lines[3]);
    let ends_with_stage = |p: &str, tag: &str| {
        let name = basename(p);
        name.starts_with(&format!("f_{tag}_"))
            && Path::new(&name).extension().is_some_and(|e| e == "txt")
    };
    assert!(ends_with_stage(base, "BASE"), "{base}");
    assert!(ends_with_stage(local, "LOCAL"), "{local}");
    assert!(ends_with_stage(remote, "REMOTE"), "{remote}");
    assert_eq!(
        merged,
        c.repo.path().join("f.txt").to_string_lossy().as_ref()
    );
    let mut listed: Vec<String> = lines[4..]
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| (*l).to_owned())
        .collect();
    listed.sort();
    let mut expected: Vec<String> = [base, local, remote].iter().map(|p| basename(p)).collect();
    expected.sort();
    assert_eq!(listed, expected);
    assert_eq!(
        std::fs::read_to_string(format!("{log}.base")).unwrap(),
        TEXT
    );
    assert_eq!(
        std::fs::read_to_string(c.repo.path().join("f.txt")).unwrap(),
        "line 1\nline 2\nours 3\nline 4\nline 5\nline 1\nline 2\ntheirs 3\nline 4\nline 5\n"
    );
    assert!(tmp_entries(&c.repo).is_empty());
    // Launching does not resolve: the path stays conflicted until mark_resolved.
    let paths: Vec<String> = unwrap(run(c.stack.engine.conflicts.list(&c.info, &o())))
        .iter()
        .map(|x| x.path.as_str().to_owned())
        .collect();
    assert_eq!(paths, ["f.txt"]);
}

#[test]
#[ignore = "real-git"]
fn expands_braced_and_bare_forms_and_gives_an_empty_base_for_add_add() {
    let c = case("add-add");
    let log = log_path(&c, 2);
    let tool = MergeToolCommand {
        executable: "/bin/sh".into(),
        args: args(&[
            &script(&c),
            &log,
            "0",
            "${BASE}",
            "$LOCAL",
            "${REMOTE}",
            "$MERGED",
        ]),
        trust_exit_code: false,
    };
    let out = unwrap(run(c.stack.engine.merge_tool.launch(
        &c.info,
        &rel("new.txt"),
        &tool,
        &o(),
    )));
    assert!(out.resolved);
    assert_eq!(std::fs::read_to_string(format!("{log}.base")).unwrap(), "");
    assert_eq!(
        std::fs::read_to_string(c.repo.path().join("new.txt")).unwrap(),
        "ours\ntheirs\n"
    );
}

#[test]
#[ignore = "real-git"]
fn without_trust_exit_code_an_unchanged_file_is_not_resolved_with_it_the_exit_code_decides() {
    let c = case("content");
    let path = rel("f.txt");
    let log = log_path(&c, 3);
    let plain = |code: &str, trust: bool| MergeToolCommand {
        executable: "/bin/sh".into(),
        args: args(&[
            &script(&c),
            &log,
            code,
            "$BASE",
            "$LOCAL",
            "$REMOTE",
            "$MERGED",
        ]),
        trust_exit_code: trust,
    };
    let launch = |tool: MergeToolCommand| {
        unwrap(run(c.stack.engine.merge_tool.launch(
            &c.info,
            &path,
            &tool,
            &o(),
        )))
    };
    assert_eq!(
        launch(plain("keep", false)),
        MergeToolResult {
            exit_code: Some(0),
            resolved: false
        }
    );
    assert_eq!(
        launch(plain("keep", true)),
        MergeToolResult {
            exit_code: Some(0),
            resolved: true
        }
    );
    assert_eq!(
        launch(plain("1", true)),
        MergeToolResult {
            exit_code: Some(1),
            resolved: false
        }
    );
}

#[test]
#[ignore = "real-git"]
fn cancellation_kills_the_tool_and_cleans_up() {
    let c = case("content");
    let log = log_path(&c, 4);
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let started = Instant::now();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        token.cancel();
    });
    let tool = MergeToolCommand {
        executable: "/bin/sh".into(),
        args: args(&[
            &script(&c),
            &log,
            "sleep",
            "$BASE",
            "$LOCAL",
            "$REMOTE",
            "$MERGED",
        ]),
        trust_exit_code: false,
    };
    let r = run(c
        .stack
        .engine
        .merge_tool
        .launch(&c.info, &rel("f.txt"), &tool, &opts));
    canceller.join().unwrap();
    assert_eq!(code(&r), "Cancelled");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(tmp_entries(&c.repo).is_empty());
}

#[test]
#[ignore = "real-git"]
fn refuses_deletions_and_submodules_and_reports_a_missing_tool() {
    let del = case("delete-modify");
    let t = tool(&del, "x", "0", false);
    let e1 = expect_err(
        run(del
            .stack
            .engine
            .merge_tool
            .launch(&del.info, &rel("f.txt"), &t, &o())),
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(reason(&e1), "mergeToolUnsupported");
    let sub = case("submodule");
    let t = tool(&sub, "x", "0", false);
    expect_err(
        run(sub
            .stack
            .engine
            .merge_tool
            .launch(&sub.info, &rel("sub"), &t, &o())),
        ErrorCode::PreconditionFailed,
    );
    let content = case("content");
    let missing = MergeToolCommand {
        executable: content.tool_dir.join("no-such-tool"),
        args: vec![],
        trust_exit_code: false,
    };
    let r3 =
        run(content
            .stack
            .engine
            .merge_tool
            .launch(&content.info, &rel("f.txt"), &missing, &o()));
    assert!(r3.is_err());
    assert!(tmp_entries(&content.repo).is_empty());
}

#[test]
#[ignore = "real-git"]
fn is_unsupported_without_a_process_spawner() {
    let c = case_with("content", false);
    let t = tool(&c, "x", "0", false);
    let r = run(c
        .stack
        .engine
        .merge_tool
        .launch(&c.info, &rel("f.txt"), &t, &o()));
    assert_eq!(code(&r), "Unsupported");
    run(c.stack.engine.dispose());
    run(c.stack.engine.dispose());
}
