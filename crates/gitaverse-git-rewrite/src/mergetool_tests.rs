//! Port of `rewrite/mergetool.test.ts`. Tool commands and paths the Rust types cannot hold
//! (`args` that is not an array or holds a number, a `null` tool, an empty path) are
//! compile-time guarantees here; see `PARITY.md`. TypeScript patched the scripted pool's `read`
//! for the "big file" case; here a wrapper pool does it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures_lite::future;
use gitaverse_domain::{Oid, RepoRelativePath};
use gitaverse_git_exec::{ObjectContent, ObjectInfo, ObjectReadOptions};
use gitaverse_git_read::ObjectPool;
use gitaverse_git_read::test_support::ScriptedPool;
use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, DetailValue, ErrorCode, Result};
use gitaverse_ports::{KillMode, MergeToolCommand, MergeToolResult, ProcessSpec, ProcessStdin};
use gitaverse_testing::FileSystemOp;
use gitaverse_testing::process::{ArgvMatcher, ArgvToken};

use crate::mergetool::{MergeToolFiles, expand_tool_args, stage_file_name};
use crate::test_util::{
    FakeStack, StackOptions, code, err, key, o, oid_a, oid_b, oid_c, ok, run, unmerged_record,
};

const MERGED: &str = "/work/my repo/src/a.b.txt";

fn p(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn tool() -> MergeToolCommand {
    MergeToolCommand {
        executable: PathBuf::from("/opt/meld"),
        args: [
            "--base=$BASE",
            "${LOCAL}",
            "$REMOTE",
            "-o",
            "$MERGED",
            "$BASEMENT",
            "$$LOCAL",
        ]
        .iter()
        .map(|a| (*a).to_owned())
        .collect(),
        trust_exit_code: false,
    }
}

fn three_stages() -> String {
    unmerged_record("100644", &oid_a(), 1, "src/a.b.txt")
        + &unmerged_record("100644", &oid_b(), 2, "src/a.b.txt")
        + &unmerged_record("100644", &oid_c(), 3, "src/a.b.txt")
}

/// Scripts a conflicted `src/a.b.txt` (`records`, default the three stages) whose blobs the
/// pool has, except `missing`.
fn conflicted_with(s: &FakeStack, records: Option<String>, missing: Option<&Oid>) {
    s.spawner
        .on(["ls-files"])
        .stdout(records.unwrap_or_else(three_stages));
    for (oid, body) in [
        (oid_a(), "base\n"),
        (oid_b(), "ours\n"),
        (oid_c(), "theirs\n"),
    ] {
        if missing != Some(&oid) {
            s.add_blob(&oid, body.as_bytes());
        }
    }
    s.fs.seed_file(MERGED, "<<<<<<< conflict\n");
}

fn conflicted(s: &FakeStack) {
    conflicted_with(s, None, None);
}

fn launch(s: &FakeStack, tool: &MergeToolCommand) -> Result<MergeToolResult> {
    run(s
        .engine
        .merge_tool
        .launch(&s.repo, &p("src/a.b.txt"), tool, &o()))
}

fn base_arg() -> ArgvMatcher {
    ArgvMatcher::from(vec![ArgvToken::regex("^--base=")])
}

#[test]
fn writes_the_stages_runs_the_tool_without_a_shell_and_removes_the_temporary_files() {
    let s = FakeStack::new();
    conflicted(&s);
    let dir = s.git_path("gitaverse/mergetool/1");
    let seen = Arc::new(Mutex::new(BTreeMap::new()));
    let (fs, sink, d) = (s.fs.clone(), Arc::clone(&seen), dir.clone());
    s.tool_spawner
        .on(ArgvMatcher::predicate(move |spec: &ProcessSpec| {
            let mut seen = sink.lock().unwrap();
            for (k, f) in [
                ("base", "a.b_BASE_1.txt"),
                ("local", "a.b_LOCAL_1.txt"),
                ("remote", "a.b_REMOTE_1.txt"),
            ] {
                seen.insert(k, fs.peek_text(&format!("{d}/{f}")).unwrap_or_default());
            }
            fs.seed_file(MERGED, "resolved\n");
            spec.executable == std::path::Path::new("/opt/meld")
        }));
    let r = ok(launch(&s, &tool()));
    assert_eq!(
        r,
        MergeToolResult {
            exit_code: Some(0),
            resolved: true
        }
    );
    let spec = s.tool_spawner.calls()[0].spec.clone();
    assert_eq!(
        spec.args,
        [
            format!("--base={dir}/a.b_BASE_1.txt"),
            format!("{dir}/a.b_LOCAL_1.txt"),
            format!("{dir}/a.b_REMOTE_1.txt"),
            "-o".to_owned(),
            MERGED.to_owned(),
            "$BASEMENT".to_owned(),
            format!("${dir}/a.b_LOCAL_1.txt"),
        ]
    );
    assert_eq!(spec.cwd, Some(PathBuf::from("/work/my repo")));
    assert_eq!(spec.env, s.installation.env);
    assert_eq!(spec.stdin, ProcessStdin::Ignore);
    assert_eq!(
        *seen.lock().unwrap(),
        BTreeMap::from([
            ("base", "base\n".to_owned()),
            ("local", "ours\n".to_owned()),
            ("remote", "theirs\n".to_owned()),
        ])
    );
    assert!(!s.fs_has("mergetool/1"));
}

#[test]
fn an_unchanged_file_is_not_resolved_trust_exit_code_trusts_the_exit_code() {
    let s = FakeStack::new();
    conflicted(&s);
    s.tool_spawner.on(base_arg()).exit(0);
    s.tool_spawner.on(base_arg()).exit(1);
    s.spawner.on(["ls-files"]).stdout(
        unmerged_record("100644", &oid_b(), 2, "src/a.b.txt")
            + &unmerged_record("100644", &oid_c(), 3, "src/a.b.txt"),
    );
    assert_eq!(
        ok(launch(&s, &tool())),
        MergeToolResult {
            exit_code: Some(0),
            resolved: false
        }
    );
    let trusted = MergeToolCommand {
        trust_exit_code: true,
        ..tool()
    };
    assert_eq!(
        ok(launch(&s, &trusted)),
        MergeToolResult {
            exit_code: Some(1),
            resolved: false
        }
    );
}

#[test]
fn a_merged_file_that_appears_counts_as_resolved_one_that_vanishes_does_not() {
    let s = FakeStack::new();
    conflicted(&s);
    s.fs.seed_file(MERGED, "");
    run(gitaverse_ports::FileSystemPort::remove(
        s.fs.as_ref(),
        std::path::Path::new(MERGED),
        &gitaverse_ports::RemoveOptions { recursive: false },
        &o(),
    ))
    .unwrap();
    let fs = s.fs.clone();
    s.tool_spawner.on(ArgvMatcher::predicate(move |_| {
        fs.seed_file(MERGED, "new\n");
        true
    }));
    assert_eq!(
        ok(launch(&s, &tool())),
        MergeToolResult {
            exit_code: Some(0),
            resolved: true
        }
    );
    let t = FakeStack::new();
    conflicted(&t);
    let fs = t.fs.clone();
    t.tool_spawner.on(ArgvMatcher::predicate(move |_| {
        future::block_on(gitaverse_ports::FileSystemPort::remove(
            fs.as_ref(),
            std::path::Path::new(MERGED),
            &gitaverse_ports::RemoveOptions { recursive: false },
            &CallOptions::default(),
        ))
        .unwrap();
        true
    }));
    assert_eq!(
        ok(launch(&t, &tool())),
        MergeToolResult {
            exit_code: Some(0),
            resolved: false
        }
    );
}

#[test]
fn cancellation_kills_the_tool_tree_and_still_cleans_up() {
    let s = FakeStack::new();
    conflicted(&s);
    s.tool_spawner.on(base_arg()).hang();
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let path = p("src/a.b.txt");
    let tool = tool();
    let pending = s.engine.merge_tool.launch(&s.repo, &path, &tool, &opts);
    let canceller = async {
        for _ in 0..10_000 {
            if !s.tool_spawner.calls().is_empty() {
                break;
            }
            future::yield_now().await;
        }
        token.cancel();
    };
    let (r, ()) = run(future::zip(pending, canceller));
    assert_eq!(code(&r), "Cancelled");
    assert_eq!(s.tool_spawner.calls()[0].killed(), Some(KillMode::Tree));
    assert!(!s.fs_has("mergetool/1"));
}

#[test]
fn a_pre_aborted_signal_never_starts_the_tool() {
    let s = FakeStack::new();
    conflicted(&s);
    let opts = CallOptions::default();
    opts.cancel.cancel();
    let r = run(s
        .engine
        .merge_tool
        .launch(&s.repo, &p("src/a.b.txt"), &tool(), &opts));
    assert_eq!(code(&r), "Cancelled");
    assert!(s.tool_spawner.calls().is_empty());
}

#[test]
fn reports_a_missing_tool_and_file_system_failures_cleaning_up() {
    let s = FakeStack::new();
    conflicted(&s);
    s.tool_spawner
        .on(base_arg())
        .spawn_error(ErrorCode::NotFound);
    assert_eq!(code(&launch(&s, &tool())), "NotFound");
    for op in [FileSystemOp::Mkdirp, FileSystemOp::WriteFileAtomic] {
        let t = FakeStack::new();
        conflicted(&t);
        t.fs.fail_next(op, ErrorCode::Io);
        assert_eq!(code(&launch(&t, &tool())), "Io", "{op:?}");
        assert!(t.tool_spawner.calls().is_empty());
    }
    let u = FakeStack::new();
    conflicted(&u);
    let fs = u.fs.clone();
    u.tool_spawner.on(ArgvMatcher::predicate(move |_| {
        fs.fail_next(FileSystemOp::Remove, ErrorCode::Io);
        true
    }));
    let _g = u.logger.install();
    assert!(launch(&u, &tool()).is_ok());
    assert_eq!(u.logger.find("rewrite.mergeTool.cleanupFailed").len(), 1);
}

/// A pool that reports `OID_B` as truncated (TS patched `ScriptedPool.read`).
struct TruncatingPool(Arc<ScriptedPool>);

impl ObjectPool for TruncatingPool {
    fn info<'a>(
        &'a self,
        spec: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectInfo>> {
        self.0.info(spec, opts)
    }

    fn read<'a>(
        &'a self,
        spec: &'a str,
        read: ObjectReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ObjectContent>> {
        Box::pin(async move {
            let r = self.0.read(spec, read, opts).await?;
            Ok(ObjectContent {
                truncated: spec == oid_b().as_str(),
                ..r
            })
        })
    }

    fn dispose(&self) -> BoxFuture<'_, Result<()>> {
        self.0.dispose()
    }
}

#[test]
fn refuses_unsupported_conflicts_big_files_bad_tools_bare_repositories() {
    let del = FakeStack::new();
    conflicted_with(
        &del,
        Some(
            unmerged_record("100644", &oid_a(), 1, "src/a.b.txt")
                + &unmerged_record("100644", &oid_c(), 3, "src/a.b.txt"),
        ),
        None,
    );
    let e1 = err(launch(&del, &tool()));
    assert_eq!(
        e1.details().get("reason"),
        Some(&DetailValue::from("mergeToolUnsupported"))
    );
    assert_eq!(
        e1.details().get("kind"),
        Some(&DetailValue::from("deletedByUs"))
    );
    let link = FakeStack::new();
    conflicted_with(
        &link,
        Some(
            unmerged_record("120000", &oid_b(), 2, "src/a.b.txt")
                + &unmerged_record("120000", &oid_c(), 3, "src/a.b.txt"),
        ),
        None,
    );
    let e2 = err(launch(&link, &tool()));
    assert_eq!(
        e2.details().get("type"),
        Some(&DetailValue::from("symlink"))
    );

    let big = FakeStack::with(StackOptions {
        wrap_pool: Some(|pool| Arc::new(TruncatingPool(pool))),
        ..StackOptions::default()
    });
    conflicted(&big);
    big.add_blob(&oid_b(), &[0u8; 4096]);
    assert_eq!(
        key(&launch(&big, &tool())),
        "error.rewrite.mergeToolTooLarge"
    );

    for missing in [oid_c(), oid_a(), oid_b()] {
        let s = FakeStack::new();
        conflicted_with(&s, None, Some(&missing));
        assert!(launch(&s, &tool()).is_err());
    }

    let s = FakeStack::new();
    for bad in [
        MergeToolCommand {
            executable: PathBuf::new(),
            args: vec![],
            trust_exit_code: false,
        },
        MergeToolCommand {
            executable: PathBuf::from("x\0"),
            args: vec![],
            trust_exit_code: false,
        },
        MergeToolCommand {
            executable: PathBuf::from("x"),
            args: vec!["a\0".to_owned()],
            trust_exit_code: false,
        },
    ] {
        let r = run(s.engine.merge_tool.launch(&s.repo, &p("f"), &bad, &o()));
        assert_eq!(code(&r), "InvalidArgument", "{bad:?}");
    }
    let bare = FakeStack::with(StackOptions {
        bare: true,
        ..StackOptions::default()
    });
    let r5 = run(bare
        .engine
        .merge_tool
        .launch(&bare.repo, &p("f"), &tool(), &o()));
    assert_eq!(code(&r5), "PreconditionFailed");
    let none = FakeStack::with(StackOptions {
        no_spawner: true,
        ..StackOptions::default()
    });
    let r6 = run(none
        .engine
        .merge_tool
        .launch(&none.repo, &p("f"), &tool(), &o()));
    assert_eq!(code(&r6), "Unsupported");
    let listing = FakeStack::new();
    listing
        .spawner
        .on(["ls-files"])
        .stderr("fatal: x\n")
        .exit(128);
    assert!(
        run(listing
            .engine
            .merge_tool
            .launch(&listing.repo, &p("f"), &tool(), &o()))
        .is_err()
    );
}

// helpers

#[test]
fn stage_file_name_keeps_the_extension_and_handles_dotfiles_and_plain_names() {
    assert_eq!(
        stage_file_name("dir/name.tar.gz", "BASE", 3),
        "name.tar_BASE_3.gz"
    );
    assert_eq!(
        stage_file_name(".gitignore", "LOCAL", 1),
        ".gitignore_LOCAL_1"
    );
    assert_eq!(
        stage_file_name("Makefile", "REMOTE", 2),
        "Makefile_REMOTE_2"
    );
}

#[test]
fn expand_tool_args_replaces_only_whole_placeholder_names() {
    let files = MergeToolFiles {
        base: "/b".to_owned(),
        local: "/l".to_owned(),
        remote: "/r".to_owned(),
        merged: "/m".to_owned(),
    };
    let args: Vec<String> = [
        "$BASE",
        "${MERGED}",
        "x$REMOTE_y",
        "$LOCALE",
        "$REMOTE.txt",
        "$",
    ]
    .iter()
    .map(|a| (*a).to_owned())
    .collect();
    assert_eq!(
        expand_tool_args(&args, &files),
        ["/b", "/m", "x$REMOTE_y", "$LOCALE", "/r.txt", "$"]
    );
}
