//! Port of `write/repo-admin.test.ts` (worktrees, submodules, hooks, maintenance, engine
//! composition).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_domain::{
    HeadKind, Oid, RefName, RepoPath, RepoRelativePath, Revspec, Submodule, SubmoduleState,
    WorktreeFlag,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, MessageParam, Result};
use gitaverse_ports::{
    CheckoutOptions, CommitGraphInfo, CommitGraphWriteOptions, DirEntry, FileStat, FileSystemPort,
    GcOptions, HookInfo, Platform, RemoveOptions, StashPort, SubmoduleAddOptions,
    SubmoduleDeinitOptions, SubmoduleUpdateOptions, WorktreeAddOptions, WorktreeRemoveOptions,
};
use gitaverse_testing::process::ArgvMatcher;
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};

use crate::fixtures::{FakeStack, StackOptions, code, code_reason, o, oid, oid_a, oid_b, run};
use crate::hooks::{GIT_HOOK_NAMES, is_safe_hook_name};
use crate::maintenance::MAX_COMMIT_GRAPH_READ_BYTES;

fn r(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

fn rel(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn p(s: &str) -> RepoPath {
    RepoPath::parse(s).unwrap()
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn win() -> FakeStack {
    FakeStack::with(StackOptions {
        platform: Platform::Win32,
        bare: false,
    })
}

fn bare() -> FakeStack {
    FakeStack::with(StackOptions {
        platform: Platform::Linux,
        bare: true,
    })
}

struct Wt<'a> {
    path: &'a str,
    head: Option<Oid>,
    branch: Option<&'a str>,
    extra: &'a [&'a str],
}

fn wt(path: &str) -> Wt<'_> {
    Wt {
        path,
        head: None,
        branch: None,
        extra: &[],
    }
}

fn worktree_list(entries: &[Wt<'_>]) -> String {
    let mut out = entries
        .iter()
        .map(|e| {
            let mut fields = vec![
                format!("worktree {}", e.path),
                format!("HEAD {}", e.head.clone().unwrap_or_else(oid_a)),
                match e.branch {
                    None => "detached".to_owned(),
                    Some(b) => format!("branch {b}"),
                },
            ];
            fields.extend(e.extra.iter().map(|x| (*x).to_owned()));
            fields.push(String::new());
            fields.join("\0")
        })
        .collect::<Vec<_>>()
        .join("\0");
    out.push('\0');
    out
}

fn add_opts(path: &str) -> WorktreeAddOptions {
    WorktreeAddOptions::new(p(path))
}

// WorktreeCli

#[test]
fn lists_with_porcelain_z() {
    let s = FakeStack::new();
    s.spawner.on(["worktree", "list"]).stdout(worktree_list(&[
        Wt {
            branch: Some("refs/heads/main"),
            ..wt("/work/my repo")
        },
        Wt {
            extra: &["locked why"],
            ..wt("/w/x")
        },
    ]));
    let list = run(s.engine.worktree.list(&s.repo, &o())).unwrap();
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "worktree",
            "list",
            "--porcelain",
            "-z"
        ])
    );
    let got: Vec<(String, bool, Option<WorktreeFlag>)> = list
        .into_iter()
        .map(|w| (w.path.as_str().to_owned(), w.is_main, w.locked))
        .collect();
    assert_eq!(
        got,
        vec![
            ("/work/my repo".to_owned(), true, None),
            (
                "/w/x".to_owned(),
                false,
                Some(WorktreeFlag {
                    reason: Some("why".to_owned())
                })
            ),
        ]
    );
}

#[test]
fn adds_with_each_option_and_returns_the_listed_worktree_matched_by_real_path() {
    let s = FakeStack::new();
    s.fs.seed_dir("/w/new wt");
    s.spawner.on(["worktree", "add"]).exit(0).times(3);
    s.spawner
        .on(["worktree", "list"])
        .stdout(worktree_list(&[
            Wt {
                branch: Some("refs/heads/main"),
                ..wt("/work/my repo")
            },
            Wt {
                branch: Some("refs/heads/n"),
                head: Some(oid_b()),
                ..wt("/w/new wt")
            },
        ]))
        .times(3);
    let w = &s.engine.worktree;
    let a = run(w.add(
        &s.repo,
        &WorktreeAddOptions {
            new_branch: Some(r("refs/heads/n")),
            commitish: Some(Revspec::parse("v1").unwrap()),
            track: Some(false),
            force: true,
            ..add_opts("/w/new wt")
        },
        &o(),
    ))
    .unwrap();
    assert_eq!(a.path.as_str(), "/w/new wt");
    assert_eq!(a.branch, Some(r("refs/heads/n")));
    assert_eq!(a.head, Some(oid_b()));
    let _ = run(w.add(
        &s.repo,
        &WorktreeAddOptions {
            branch: Some(r("refs/heads/feature")),
            ..add_opts("/w/new wt")
        },
        &o(),
    ));
    let _ = run(w.add(
        &s.repo,
        &WorktreeAddOptions {
            detach: true,
            ..add_opts("/w/new wt")
        },
        &o(),
    ));
    let adds: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|x| x.get(2).is_some_and(|y| y == "add"))
        .collect();
    assert_eq!(
        adds,
        vec![
            argv(&[
                "--literal-pathspecs",
                "worktree",
                "add",
                "-q",
                "-f",
                "--no-track",
                "-b",
                "n",
                "--end-of-options",
                "/w/new wt",
                "v1",
            ]),
            argv(&[
                "--literal-pathspecs",
                "worktree",
                "add",
                "-q",
                "--end-of-options",
                "/w/new wt",
                "feature"
            ]),
            argv(&[
                "--literal-pathspecs",
                "worktree",
                "add",
                "-q",
                "--detach",
                "--end-of-options",
                "/w/new wt"
            ]),
        ]
    );
}

#[test]
fn compares_paths_case_insensitively_on_windows_and_reports_not_found_when_missing() {
    let s = win();
    s.spawner.on(["worktree", "add"]).exit(0).times(2);
    s.spawner
        .on(["worktree", "list"])
        .stdout(worktree_list(&[wt("C:/work/my repo"), wt("C:/W/Linked")]))
        .times(2);
    let a = run(s.engine.worktree.add(
        &s.repo,
        &WorktreeAddOptions {
            detach: true,
            ..add_opts("c:\\w\\linked")
        },
        &o(),
    ))
    .unwrap();
    assert_eq!(a.path.as_str(), "C:/W/Linked");
    let b = run(s.engine.worktree.add(
        &s.repo,
        &WorktreeAddOptions {
            detach: true,
            ..add_opts("C:\\elsewhere")
        },
        &o(),
    ));
    assert_eq!(code(&b), "NotFound");
}

/// A relative `RepoPath` cannot be built in Rust; a Windows path on a Linux installation is
/// not absolute there and takes the same refusal.
#[test]
fn refuses_relative_paths_and_contradictory_options_before_spawning() {
    let s = FakeStack::new();
    let w = &s.engine.worktree;
    let foreign = p("C:\\x\\y");
    assert_eq!(
        code(&run(w.add(
            &s.repo,
            &WorktreeAddOptions::new(foreign.clone()),
            &o()
        ))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(w.remove(
            &s.repo,
            &foreign,
            &WorktreeRemoveOptions::default(),
            &o()
        ))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(w.lock(&s.repo, &foreign, None, &o()))),
        "InvalidArgument"
    );
    assert_eq!(
        code(&run(w.unlock(&s.repo, &foreign, &o()))),
        "InvalidArgument"
    );
    let base = || add_opts("/w/a");
    let cases = [
        WorktreeAddOptions {
            branch: Some(r("refs/heads/a")),
            new_branch: Some(r("refs/heads/b")),
            ..base()
        },
        WorktreeAddOptions {
            new_branch: Some(r("refs/heads/b")),
            detach: true,
            ..base()
        },
        WorktreeAddOptions {
            new_branch: Some(r("refs/tags/b")),
            ..base()
        },
        WorktreeAddOptions {
            branch: Some(r("refs/tags/b")),
            ..base()
        },
    ];
    for c in &cases {
        assert_eq!(code(&run(w.add(&s.repo, c, &o()))), "InvalidArgument");
    }
    assert!(s.calls().is_empty());
}

#[test]
fn removes_locks_unlocks_forgets_and_prunes() {
    let s = FakeStack::new();
    s.spawner.on(["worktree"]).exit(0).persist();
    let w = &s.engine.worktree;
    let path = p("/w/a b");
    let _ = run(w.remove(&s.repo, &path, &WorktreeRemoveOptions { force: true }, &o()));
    let _ = run(w.remove(
        &s.repo,
        &path,
        &WorktreeRemoveOptions { force: false },
        &o(),
    ));
    let _ = run(w.lock(&s.repo, &path, Some("usb ✓"), &o()));
    let _ = run(w.lock(&s.repo, &path, Some(""), &o()));
    let _ = run(w.unlock(&s.repo, &path, &o()));
    let _ = run(w.forget(&s.repo, &path, &o()));
    let _ = run(w.prune(&s.repo, &o()));
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "-c",
                "status.showUntrackedFiles=all",
                "worktree",
                "remove",
                "--force",
                "--end-of-options",
                "/w/a b"
            ]),
            argv(&[
                "--literal-pathspecs",
                "-c",
                "status.showUntrackedFiles=all",
                "worktree",
                "remove",
                "--end-of-options",
                "/w/a b"
            ]),
            argv(&[
                "--literal-pathspecs",
                "worktree",
                "lock",
                "--reason=usb ✓",
                "--end-of-options",
                "/w/a b"
            ]),
            argv(&[
                "--literal-pathspecs",
                "worktree",
                "lock",
                "--end-of-options",
                "/w/a b"
            ]),
            argv(&[
                "--literal-pathspecs",
                "worktree",
                "unlock",
                "--end-of-options",
                "/w/a b"
            ]),
            argv(&[
                "--literal-pathspecs",
                "-c",
                "status.showUntrackedFiles=never-delete",
                "worktree",
                "remove",
                "--end-of-options",
                "/w/a b"
            ]),
            argv(&["--literal-pathspecs", "worktree", "prune"]),
        ]
    );
}

#[test]
fn a_refused_add_says_why_in_words_or_in_gits_own() {
    let s = FakeStack::new();
    let said = [
        (
            "fatal: could not create leading directories of '/w/a/.git': Permission denied\n",
            "You have no permission to write in this place. Choose another folder.",
        ),
        (
            "fatal: could not create leading directories of '/w/f/a/.git': Not a directory\n",
            "A part of this path is a file, not a folder. Choose another folder.",
        ),
        (
            "Preparing worktree\nfatal: cannot lock ref 'refs/heads/a': 'refs/heads/a/b' exists\nhint: x\n",
            "Git refused: cannot lock ref 'refs/heads/a': 'refs/heads/a/b' exists",
        ),
        (
            "fatal: write error: No space left on device\n",
            "Git refused: write error: No space left on device",
        ),
    ];
    for (stderr, words) in said {
        s.spawner.on(["worktree", "add"]).stderr(stderr).exit(128);
        let e = run(s.engine.worktree.add(&s.repo, &add_opts("/w/a"), &o())).unwrap_err();
        let m = e.message();
        let said = match m.param("said") {
            Some(MessageParam::Text(said)) => said.as_str(),
            _ => "",
        };
        assert_eq!(m.fallback.replace("{said}", said), words);
        assert_eq!(e.details().exit_code(), Some(128));
    }
}

#[test]
fn a_folder_that_became_a_link_to_another_worktree_keeps_its_own_name() {
    let s = FakeStack::new();
    s.fs.seed_dir("/w/b");
    s.fs.symlink("/w/a", "/w/b");
    s.spawner.on(["worktree", "list"]).stdout(worktree_list(&[
        wt("/work/my repo"),
        wt("/w/a"),
        wt("/w/b"),
    ]));
    let list = run(s.engine.worktree.list(&s.repo, &o())).unwrap();
    let paths: Vec<&str> = list.iter().map(|w| w.path.as_str()).collect();
    assert_eq!(paths, ["/work/my repo", "/w/a", "/w/b"]);
}

#[test]
fn maps_worktree_failures() {
    let s = FakeStack::new();
    let fail = |msg: &str| {
        s.spawner.on(["worktree"]).stderr(msg).exit(128);
    };
    fail("fatal: '/w/a' contains modified or untracked files, use --force to delete it\n");
    fail(
        "fatal: cannot remove a locked working tree;\nuse 'remove -f -f' to override or unlock first\n",
    );
    fail("fatal: '/w/a' is already locked, reason: x\n");
    fail("fatal: '/w/a' is not locked\n");
    fail("fatal: '/w' is a main working tree\n");
    fail("fatal: '/w/a' is not a working tree\n");
    fail("fatal: 'main' is already used by worktree at '/w'\n");
    fail("fatal: '/w/a' already exists\n");
    let path = p("/w/a");
    let w = &s.engine.worktree;
    let keep = WorktreeRemoveOptions { force: false };
    let results = [
        code_reason(&run(w.remove(&s.repo, &path, &keep, &o()))),
        code_reason(&run(w.remove(&s.repo, &path, &keep, &o()))),
        code_reason(&run(w.lock(&s.repo, &path, None, &o()))),
        code_reason(&run(w.unlock(&s.repo, &path, &o()))),
        code_reason(&run(w.remove(&s.repo, &path, &keep, &o()))),
        code_reason(&run(w.remove(&s.repo, &path, &keep, &o()))),
        code_reason(&run(w.add(
            &s.repo,
            &WorktreeAddOptions {
                branch: Some(r("refs/heads/main")),
                ..add_opts("/w/a")
            },
            &o(),
        ))),
        code_reason(&run(w.add(
            &s.repo,
            &WorktreeAddOptions {
                detach: true,
                ..add_opts("/w/a")
            },
            &o(),
        ))),
    ];
    assert_eq!(
        results,
        [
            "UnstagedChanges:",
            "PreconditionFailed:locked",
            "PreconditionFailed:alreadyLocked",
            "PreconditionFailed:notLocked",
            "PreconditionFailed:mainWorktree",
            "NotFound:",
            "PreconditionFailed:branchCheckedOut",
            "PreconditionFailed:alreadyExists",
        ]
    );
}

// SubmoduleCli

const GITMODULES: &str = "/work/my repo/.gitmodules";
const CONFIG: &str = "submodule.lib.path\nvendor/lib\0submodule.lib.url\nhttps://example.invalid/lib.git\0submodule.other.path\nother\0";

fn status_out() -> String {
    format!(" {} vendor/lib (heads/main)\n-{} other\n", oid_a(), oid_b())
}

fn seed(s: &FakeStack) {
    s.fs.seed([(GITMODULES, "[submodule \"lib\"]\n")]);
}

#[test]
fn lists_from_submodule_status_and_gitmodules() {
    let s = FakeStack::new();
    seed(&s);
    s.spawner.on(["submodule", "status"]).stdout(status_out());
    s.spawner.on(["config", "-z"]).stdout(CONFIG);
    let list = run(s.engine.submodule.list(&s.repo, &o())).unwrap();
    assert_eq!(
        s.argvs(),
        vec![
            argv(&["--literal-pathspecs", "submodule", "status"]),
            argv(&[
                "--literal-pathspecs",
                "config",
                "-z",
                "--file=.gitmodules",
                "--list"
            ]),
        ]
    );
    assert_eq!(
        list,
        vec![
            Submodule {
                name: "lib".to_owned(),
                path: rel("vendor/lib"),
                url: Some("https://example.invalid/lib.git".to_owned()),
                head: Some(oid_a()),
                state: SubmoduleState::Initialized,
            },
            Submodule {
                name: "other".to_owned(),
                path: rel("other"),
                url: None,
                head: Some(oid_b()),
                state: SubmoduleState::Uninitialized,
            },
        ]
    );
}

#[test]
fn lists_nothing_in_a_bare_repository_and_without_gitmodules() {
    let b = bare();
    assert_eq!(run(b.engine.submodule.list(&b.repo, &o())).unwrap(), vec![]);
    assert!(b.calls().is_empty());
    let s = FakeStack::new();
    s.spawner.on(["submodule", "status"]).stdout("");
    assert_eq!(run(s.engine.submodule.list(&s.repo, &o())).unwrap(), vec![]);
    assert_eq!(s.calls().len(), 1);
}

#[test]
fn treats_an_empty_gitmodules_config_exit_1_as_no_declarations() {
    let s = FakeStack::new();
    seed(&s);
    s.spawner.on(["submodule", "status"]).stdout("");
    s.spawner.on(["config", "-z"]).exit(1);
    assert_eq!(run(s.engine.submodule.list(&s.repo, &o())).unwrap(), vec![]);
}

#[test]
fn adds_with_the_url_after_dashdash_then_reads_the_submodule_back() {
    let s = FakeStack::new();
    seed(&s);
    s.spawner.on(["submodule", "add"]).exit(0);
    s.spawner
        .on(["submodule", "status"])
        .stdout(format!(" {} deps/x y\n", oid_a()));
    s.spawner
        .on(["config", "-z"])
        .stdout("submodule.dep.path\ndeps/x y\0submodule.dep.url\n../x.git\0");
    let added = run(s.engine.submodule.add(
        &s.repo,
        &SubmoduleAddOptions {
            url: "../x.git".to_owned(),
            path: rel("deps/x y"),
            name: Some("dep".to_owned()),
            branch: Some("stable".to_owned()),
        },
        &o(),
    ))
    .unwrap();
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "submodule",
            "add",
            "--quiet",
            "-b",
            "stable",
            "--name",
            "dep",
            "--",
            "../x.git",
            "deps/x y",
        ])
    );
    assert_eq!(added.name, "dep");
    assert_eq!(added.path, rel("deps/x y"));
    assert_eq!(added.state, SubmoduleState::Initialized);
}

fn sm_add(url: &str, name: Option<&str>, branch: Option<&str>) -> SubmoduleAddOptions {
    SubmoduleAddOptions {
        url: url.to_owned(),
        path: rel("x"),
        name: name.map(str::to_owned),
        branch: branch.map(str::to_owned),
    }
}

#[test]
fn refuses_dangerous_urls_names_and_branches_before_spawning() {
    let s = FakeStack::new();
    let sm = &s.engine.submodule;
    for url in ["", "-u", "--upload-pack=x"] {
        assert_eq!(
            code(&run(sm.add(&s.repo, &sm_add(url, None, None), &o()))),
            "InvalidArgument"
        );
    }
    for (name, branch) in [
        (Some("a\nb"), None),
        (Some(""), None),
        (None, Some("-x")),
        (Some("-x"), None),
    ] {
        assert_eq!(
            code(&run(sm.add(&s.repo, &sm_add("u", name, branch), &o()))),
            "InvalidArgument"
        );
    }
    assert!(s.calls().is_empty());
}

#[test]
fn maps_add_failures() {
    let s = FakeStack::new();
    s.spawner
        .on(["submodule", "add"])
        .stderr("fatal: 'x' already exists in the index\n")
        .exit(128);
    s.spawner
        .on(["submodule", "add"])
        .stderr("fatal: clone of 'u' into submodule path '/w/x' failed\n")
        .exit(128);
    let sm = &s.engine.submodule;
    assert_eq!(
        code(&run(sm.add(&s.repo, &sm_add("u", None, None), &o()))),
        "PreconditionFailed"
    );
    assert_eq!(
        code(&run(sm.add(&s.repo, &sm_add("u", None, None), &o()))),
        "Io"
    );
}

#[test]
fn inits_updates_and_deinits() {
    let s = FakeStack::new();
    s.spawner.on(["submodule"]).exit(0).persist();
    let sm = &s.engine.submodule;
    let _ = run(sm.init(&s.repo, None, &o()));
    let _ = run(sm.init(&s.repo, Some(&[rel("a b")]), &o()));
    let _ = run(sm.update(&s.repo, &SubmoduleUpdateOptions::default(), &o()));
    let _ = run(sm.update(
        &s.repo,
        &SubmoduleUpdateOptions {
            paths: vec![rel("a")],
            init: true,
            recursive: true,
        },
        &o(),
    ));
    let _ = run(sm.deinit(
        &s.repo,
        &rel("a"),
        &SubmoduleDeinitOptions { force: true },
        &o(),
    ));
    let _ = run(sm.deinit(
        &s.repo,
        &rel("a"),
        &SubmoduleDeinitOptions { force: false },
        &o(),
    ));
    assert_eq!(
        s.argvs(),
        vec![
            argv(&["--literal-pathspecs", "submodule", "init", "--quiet"]),
            argv(&[
                "--literal-pathspecs",
                "submodule",
                "init",
                "--quiet",
                "--",
                "a b"
            ]),
            argv(&["--literal-pathspecs", "submodule", "update", "--quiet"]),
            argv(&[
                "--literal-pathspecs",
                "submodule",
                "update",
                "--quiet",
                "--init",
                "--recursive",
                "--",
                "a"
            ]),
            argv(&[
                "--literal-pathspecs",
                "submodule",
                "deinit",
                "--quiet",
                "-f",
                "--",
                "a"
            ]),
            argv(&[
                "--literal-pathspecs",
                "submodule",
                "deinit",
                "--quiet",
                "--",
                "a"
            ]),
        ]
    );
}

#[test]
fn removes_deinit_rm_config_section_modules_directory() {
    let s = FakeStack::new();
    seed(&s);
    s.fs.seed([
        ("/work/my repo/.git/modules/lib/HEAD", "x"),
        ("/work/my repo/.git/modules/libx/HEAD", "keep"),
    ]);
    s.spawner.on(["submodule", "status"]).stdout(status_out());
    s.spawner.on(["config", "-z"]).stdout(CONFIG);
    s.spawner.on(["submodule", "deinit"]).exit(0);
    s.spawner.on(["rm"]).exit(0);
    s.spawner
        .on(["config", "--local"])
        .stderr("fatal: no such section: submodule.lib\n")
        .exit(128);
    assert_eq!(
        code(&run(s.engine.submodule.remove(
            &s.repo,
            &rel("vendor/lib"),
            &o()
        ))),
        "ok"
    );
    assert_eq!(
        s.argvs()[2..].to_vec(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "submodule",
                "deinit",
                "--quiet",
                "-f",
                "--",
                "vendor/lib"
            ]),
            argv(&[
                "--literal-pathspecs",
                "rm",
                "-f",
                "-q",
                "--ignore-unmatch",
                "--",
                "vendor/lib"
            ]),
            argv(&[
                "--literal-pathspecs",
                "config",
                "--local",
                "--remove-section",
                "--end-of-options",
                "submodule.lib",
            ]),
        ]
    );
    assert!(!run(s
        .fs
        .exists(Path::new("/work/my repo/.git/modules/lib"), &o())));
    assert!(run(s.fs.exists(
        Path::new("/work/my repo/.git/modules/libx/HEAD"),
        &o()
    )));
}

#[test]
fn skips_deinit_for_an_uninitialised_submodule_and_fails_on_config_errors() {
    let s = FakeStack::new();
    seed(&s);
    s.spawner.on(["submodule", "status"]).stdout(status_out());
    s.spawner.on(["config", "-z"]).stdout(CONFIG);
    s.spawner.on(["rm"]).exit(0);
    s.spawner
        .on(["config", "--local"])
        .stderr("fatal: could not lock config file .git/config: File exists\n")
        .exit(255);
    assert_eq!(
        code(&run(s.engine.submodule.remove(
            &s.repo,
            &rel("other"),
            &o()
        ))),
        "IndexLocked"
    );
    assert!(!s.argvs().iter().any(|a| a.iter().any(|x| x == "deinit")));
}

#[test]
fn reports_not_found_for_an_unknown_path() {
    let s = FakeStack::new();
    s.spawner.on(["submodule", "status"]).stdout("");
    assert_eq!(
        code(&run(s.engine.submodule.remove(&s.repo, &rel("x"), &o()))),
        "NotFound"
    );
}

#[test]
fn never_deletes_outside_common_dir_modules_for_odd_names() {
    let s = FakeStack::new();
    let _g = s.logger.install();
    seed(&s);
    s.fs.seed([("/work/my repo/.git/config", "keep")]);
    s.spawner
        .on(["submodule", "status"])
        .exit(0)
        .stdout(format!("-{} odd\n", oid_a()));
    s.spawner
        .on(["config", "-z"])
        .stdout("submodule.../...path\nodd\0");
    s.spawner.on(["rm"]).exit(0);
    s.spawner.on(["config", "--local"]).exit(0);
    assert_eq!(
        code(&run(s.engine.submodule.remove(&s.repo, &rel("odd"), &o()))),
        "ok"
    );
    assert!(run(s
        .fs
        .exists(Path::new("/work/my repo/.git/config"), &o())));
    assert!(!s.logger.find("submodule.remove.unsafeModuleDir").is_empty());
}

// HooksCli

const DIR: &str = "/work/my repo/.git/hooks";

fn hook(name: &str, path: &str, enabled: bool) -> HookInfo {
    HookInfo {
        name: name.to_owned(),
        path: PathBuf::from(path),
        enabled,
    }
}

#[test]
fn resolves_core_hooks_path_absolute_relative_unset() {
    let s = FakeStack::new();
    s.spawner.on(["config"]).exit(1);
    s.spawner.on(["config"]).stdout(".husky/_\n");
    s.spawner.on(["config"]).stdout("/etc/hooks/\n");
    let h = &s.engine.hooks;
    assert_eq!(
        run(h.hooks_path(&s.repo, &o())).unwrap(),
        PathBuf::from(DIR)
    );
    assert_eq!(
        run(h.hooks_path(&s.repo, &o())).unwrap(),
        PathBuf::from("/work/my repo/.husky/_")
    );
    assert_eq!(
        run(h.hooks_path(&s.repo, &o())).unwrap().to_string_lossy(),
        "/etc/hooks/"
    );
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "config",
            "--type=path",
            "--get",
            "--end-of-options",
            "core.hooksPath",
        ])
    );
}

#[test]
fn resolves_against_the_git_directory_of_a_bare_repository_and_windows_paths() {
    let b = bare();
    b.spawner.on(["config"]).stdout("hooks2\n");
    assert_eq!(
        run(b.engine.hooks.hooks_path(&b.repo, &o())).unwrap(),
        PathBuf::from("/work/my repo/hooks2")
    );
    let w = win();
    w.spawner.on(["config"]).exit(1);
    w.spawner.on(["config"]).stdout("hooks\r\n");
    assert_eq!(
        run(w.engine.hooks.hooks_path(&w.repo, &o())).unwrap(),
        PathBuf::from("C:\\work\\my repo\\.git\\hooks")
    );
    assert_eq!(
        run(w.engine.hooks.hooks_path(&w.repo, &o())).unwrap(),
        PathBuf::from("C:\\work\\my repo\\hooks")
    );
}

#[test]
fn lists_known_hooks_active_wins_over_sample_executability_decides_enabled() {
    let s = FakeStack::new();
    s.spawner.on(["config"]).exit(1).persist();
    s.fs.seed([
        (format!("{DIR}/pre-commit"), "x"),
        (format!("{DIR}/pre-commit.sample"), "x"),
        (format!("{DIR}/commit-msg"), "x"),
        (format!("{DIR}/pre-push.sample"), "x"),
        (format!("{DIR}/not-a-hook"), "x"),
        (format!("{DIR}/post-checkout/inner"), "x"),
    ]);
    s.fs.chmod(&format!("{DIR}/pre-commit"), 0o755);
    s.fs.chmod(&format!("{DIR}/commit-msg"), 0o644);
    s.fs.symlink(&format!("{DIR}/post-merge"), "/nowhere");
    let list = run(s.engine.hooks.list(&s.repo, &o())).unwrap();
    assert_eq!(
        list,
        vec![
            hook("commit-msg", &format!("{DIR}/commit-msg"), false),
            hook("pre-commit", &format!("{DIR}/pre-commit"), true),
            hook("pre-push", &format!("{DIR}/pre-push.sample"), false),
        ]
    );
}

#[test]
fn treats_every_hook_file_as_executable_on_windows_whatever_mode_is_reported() {
    let s = win();
    s.spawner.on(["config"]).exit(1);
    let dir = "C:\\work\\my repo\\.git\\hooks";
    s.fs.seed([
        (format!("{dir}\\pre-commit"), "x"),
        (format!("{dir}\\commit-msg"), "x"),
    ]);
    s.fs.chmod(&format!("{dir}\\pre-commit"), 0);
    s.fs.chmod(&format!("{dir}\\commit-msg"), 0o666);
    let list = run(s.engine.hooks.list(&s.repo, &o())).unwrap();
    let got: Vec<(String, bool)> = list.into_iter().map(|h| (h.name, h.enabled)).collect();
    assert_eq!(
        got,
        vec![
            ("commit-msg".to_owned(), true),
            ("pre-commit".to_owned(), true)
        ]
    );
}

#[test]
fn returns_empty_for_a_missing_directory_and_propagates_other_read_errors() {
    let s = FakeStack::new();
    s.spawner.on(["config"]).exit(1).persist();
    assert_eq!(run(s.engine.hooks.list(&s.repo, &o())).unwrap(), vec![]);
    s.fs.seed_dir(DIR);
    s.fs.fail_next(FileSystemOp::ReadDir, gitaverse_kernel::ErrorCode::Io);
    assert_eq!(code(&run(s.engine.hooks.list(&s.repo, &o()))), "Io");
    s.fs.seed([(format!("{DIR}/pre-commit"), "x")]);
    s.fs.fail_next(FileSystemOp::Stat, gitaverse_kernel::ErrorCode::Io);
    assert_eq!(code(&run(s.engine.hooks.list(&s.repo, &o()))), "Io");
}

#[test]
fn enables_and_disables_by_renaming_idempotently() {
    let s = FakeStack::new();
    s.spawner.on(["config"]).exit(1).persist();
    s.fs.seed([
        (format!("{DIR}/pre-push.sample"), "sample"),
        (format!("{DIR}/pre-commit"), "active"),
    ]);
    let h = &s.engine.hooks;
    assert_eq!(
        code(&run(h.set_enabled(&s.repo, "pre-push", true, &o()))),
        "ok"
    );
    assert_eq!(
        s.fs.peek_text(&format!("{DIR}/pre-push")).as_deref(),
        Some("sample")
    );
    assert!(!run(s
        .fs
        .exists(Path::new(&format!("{DIR}/pre-push.sample")), &o())));
    assert_eq!(
        code(&run(h.set_enabled(&s.repo, "pre-push", true, &o()))),
        "ok"
    );
    assert_eq!(
        code(&run(h.set_enabled(&s.repo, "pre-commit", false, &o()))),
        "ok"
    );
    assert_eq!(
        s.fs.peek_text(&format!("{DIR}/pre-commit.sample"))
            .as_deref(),
        Some("active")
    );
    assert_eq!(
        code(&run(h.set_enabled(&s.repo, "pre-commit", false, &o()))),
        "ok"
    );
    assert_eq!(
        code(&run(h.set_enabled(&s.repo, "post-merge", true, &o()))),
        "NotFound"
    );
}

#[test]
fn refuses_unsafe_names() {
    let s = FakeStack::new();
    for bad in [
        "", ".x", "..", "../x", "a/b", "a\\b", "a\0b", "a\nb", "a..b",
    ] {
        assert!(!is_safe_hook_name(bad), "{bad:?}");
        assert_eq!(
            code(&run(s.engine.hooks.set_enabled(&s.repo, bad, true, &o()))),
            "InvalidArgument"
        );
    }
    assert!(GIT_HOOK_NAMES.iter().all(|n| is_safe_hook_name(n)));
    assert!(s.calls().is_empty());
}

// MaintenanceCli

/// A commit-graph file with the given chunk ids (CGPH v1).
fn commit_graph(ids: &[&str]) -> Vec<u8> {
    let n = ids.len();
    let table_end = 8 + (n + 1) * 12;
    let mut bytes = vec![0u8; table_end + 4];
    bytes[..8].copy_from_slice(&[0x43, 0x47, 0x50, 0x48, 1, 1, u8::try_from(n).unwrap(), 0]);
    for (i, id) in ids.iter().enumerate() {
        let at = 8 + i * 12;
        bytes[at..at + 4].copy_from_slice(id.as_bytes());
        bytes[at + 11] = u8::try_from(table_end).unwrap();
    }
    bytes[8 + n * 12 + 11] = u8::try_from(table_end + 4).unwrap();
    bytes
}

const INFO: &str = "/work/my repo/.git/objects/info";

fn graph(present: bool, changed_paths: bool) -> CommitGraphInfo {
    CommitGraphInfo {
        present,
        changed_paths,
    }
}

#[test]
fn disposes_pools_before_writing_the_commit_graph_and_gc() {
    let s = FakeStack::new();
    let log = s.pools.log();
    let spawn_log = Arc::clone(&log);
    s.spawner
        .on(ArgvMatcher::predicate(move |spec| {
            let words: Vec<&str> = spec
                .args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .map(String::as_str)
                .collect();
            spawn_log
                .lock()
                .unwrap()
                .push(format!("spawn:{}", words.join(" ")));
            true
        }))
        .exit(0)
        .persist();
    let m = &s.engine.maintenance;
    let _ = run(m.write_commit_graph(
        &s.repo,
        &CommitGraphWriteOptions {
            changed_paths: true,
        },
        &o(),
    ));
    let _ = run(m.write_commit_graph(
        &s.repo,
        &CommitGraphWriteOptions {
            changed_paths: false,
        },
        &o(),
    ));
    let _ = run(m.gc(
        &s.repo,
        &GcOptions {
            prune: Some("now".to_owned()),
            auto: true,
        },
        &o(),
    ));
    let _ = run(m.gc(&s.repo, &GcOptions::default(), &o()));
    let entries: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .map(|l| {
            if !l.starts_with("spawn:") {
                l.clone()
            } else if l.contains("commit-graph") {
                "spawn:commit-graph".to_owned()
            } else if l.contains("gc") {
                "spawn:gc".to_owned()
            } else {
                l.clone()
            }
        })
        .collect();
    assert_eq!(
        entries,
        [
            "dispose:repo-1",
            "spawn:commit-graph",
            "dispose:repo-1",
            "spawn:commit-graph",
            "dispose:repo-1",
            "spawn:gc",
            "dispose:repo-1",
            "spawn:gc",
        ]
    );
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "commit-graph",
                "write",
                "--reachable",
                "--no-progress",
                "--changed-paths"
            ]),
            argv(&[
                "--literal-pathspecs",
                "commit-graph",
                "write",
                "--reachable",
                "--no-progress"
            ]),
            argv(&[
                "--literal-pathspecs",
                "gc",
                "--quiet",
                "--prune=now",
                "--auto"
            ]),
            argv(&["--literal-pathspecs", "gc", "--quiet"]),
        ]
    );
}

#[test]
fn does_not_dispose_or_spawn_when_cancelled_nor_for_an_invalid_prune() {
    let s = FakeStack::new();
    let c = crate::fixtures::cancelled();
    assert_eq!(
        code(&run(s.engine.maintenance.gc(
            &s.repo,
            &GcOptions::default(),
            &c
        ))),
        "Cancelled"
    );
    assert_eq!(
        code(&run(s.engine.maintenance.write_commit_graph(
            &s.repo,
            &CommitGraphWriteOptions {
                changed_paths: true
            },
            &c
        ))),
        "Cancelled"
    );
    assert_eq!(
        code(&run(s.engine.maintenance.gc(
            &s.repo,
            &GcOptions {
                prune: Some("a\nb".to_owned()),
                auto: false
            },
            &o()
        ))),
        "InvalidArgument"
    );
    assert!(s.pools.disposed().is_empty());
    assert!(s.calls().is_empty());
}

#[test]
fn goes_on_with_gc_when_pool_disposal_rejects_logging_a_warning() {
    let s = FakeStack::new();
    let _g = s.logger.install();
    s.pools.fail_with(AppError::internal("boom"));
    s.spawner.on(["gc"]).exit(0);
    assert_eq!(
        code(&run(s.engine.maintenance.gc(
            &s.repo,
            &GcOptions::default(),
            &o()
        ))),
        "ok"
    );
    assert!(!s.logger.find("maintenance.pools.disposeFailed").is_empty());
    assert_eq!(s.calls().len(), 1);
}

#[test]
fn reports_cancelled_when_aborted_while_the_pools_are_being_disposed() {
    let s = FakeStack::new();
    let opts = CallOptions::default();
    let token = opts.cancel.clone();
    s.pools.before_dispose(move |_| token.cancel());
    assert_eq!(
        code(&run(s.engine.maintenance.gc(
            &s.repo,
            &GcOptions::default(),
            &opts
        ))),
        "Cancelled"
    );
    assert!(s.calls().is_empty());
}

#[test]
fn detects_single_files_and_chains_with_and_without_bloom_chunks() {
    let s = FakeStack::new();
    let m = &s.engine.maintenance;
    assert_eq!(
        run(m.has_commit_graph(&s.repo, &o())).unwrap(),
        graph(false, false)
    );
    s.fs.seed([(
        format!("{INFO}/commit-graph"),
        commit_graph(&["OIDF", "OIDL", "CDAT"]),
    )]);
    assert_eq!(
        run(m.has_commit_graph(&s.repo, &o())).unwrap(),
        graph(true, false)
    );
    let tip = "f".repeat(40);
    s.fs.seed([
        (
            format!("{INFO}/commit-graphs/commit-graph-chain"),
            format!("{}\r\n{tip}\n", "e".repeat(40)).into_bytes(),
        ),
        (
            format!("{INFO}/commit-graphs/graph-{tip}.graph"),
            commit_graph(&["OIDF", "BIDX", "BDAT"]),
        ),
    ]);
    assert_eq!(
        run(m.has_commit_graph(&s.repo, &o())).unwrap(),
        graph(true, true)
    );
}

#[test]
fn treats_a_malformed_or_empty_chain_as_absent_and_propagates_read_errors() {
    let s = FakeStack::new();
    let m = &s.engine.maintenance;
    s.fs.seed([(
        format!("{INFO}/commit-graphs/commit-graph-chain"),
        "garbage\n",
    )]);
    assert_eq!(
        run(m.has_commit_graph(&s.repo, &o())).unwrap(),
        graph(false, false)
    );
    s.fs.seed([(format!("{INFO}/commit-graph"), vec![1u8, 2, 3])]);
    assert_eq!(
        run(m.has_commit_graph(&s.repo, &o())).unwrap(),
        graph(false, false)
    );
    s.fs.fail_next(FileSystemOp::ReadText, gitaverse_kernel::ErrorCode::Io);
    assert_eq!(code(&run(m.has_commit_graph(&s.repo, &o()))), "Io");
    s.fs.fail_next(FileSystemOp::Stat, gitaverse_kernel::ErrorCode::Io);
    assert_eq!(code(&run(m.has_commit_graph(&s.repo, &o()))), "Io");
    s.fs.fail_next(FileSystemOp::ReadFile, gitaverse_kernel::ErrorCode::Io);
    assert_eq!(code(&run(m.has_commit_graph(&s.repo, &o()))), "Io");
}

/// Delegates to an [`InMemoryFileSystem`] but reports every file one byte above the commit-graph
/// read limit (TS monkey-patches `fs.stat`).
struct HugeStats(Arc<InMemoryFileSystem>);

impl FileSystemPort for HugeStats {
    fn read_file<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<u8>>> {
        self.0.read_file(path, opts)
    }
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<String>> {
        self.0.read_text(path, opts)
    }
    fn write_file_atomic<'a>(
        &'a self,
        path: &'a Path,
        data: &'a [u8],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.0.write_file_atomic(path, data, opts)
    }
    fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<FileStat>>> {
        Box::pin(async move {
            let st = self.0.stat(path, opts).await?;
            Ok(st.map(|s| FileStat {
                size: MAX_COMMIT_GRAPH_READ_BYTES + 1,
                ..s
            }))
        })
    }
    fn read_dir<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<DirEntry>>> {
        self.0.read_dir(path, opts)
    }
    fn mkdirp<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.0.mkdirp(path, opts)
    }
    fn remove<'a>(
        &'a self,
        path: &'a Path,
        remove: &'a RemoveOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.0.remove(path, remove, opts)
    }
    fn realpath<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<PathBuf>> {
        self.0.realpath(path, opts)
    }
    fn rename<'a>(
        &'a self,
        from: &'a Path,
        to: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.0.rename(from, to, opts)
    }
    fn exists<'a>(&'a self, path: &'a Path, opts: &'a CallOptions) -> BoxFuture<'a, bool> {
        self.0.exists(path, opts)
    }
}

#[test]
fn does_not_read_huge_commit_graph_files() {
    let fs = Arc::new(InMemoryFileSystem::new());
    let s = FakeStack::with_fs(
        StackOptions::default(),
        Arc::clone(&fs),
        Arc::new(HugeStats(Arc::clone(&fs))),
    );
    s.fs.seed([(
        format!("{INFO}/commit-graph"),
        commit_graph(&["BIDX", "BDAT"]),
    )]);
    assert_eq!(
        run(s.engine.maintenance.has_commit_graph(&s.repo, &o())).unwrap(),
        graph(true, false)
    );
}

// engine composition

/// TS checks the record's keys and `Object.isFrozen`; the Rust record is a struct whose fields
/// the compiler enforces, so this checks that every port is wired (each answers a call).
#[test]
fn exposes_every_write_port_frozen() {
    let s = FakeStack::new();
    let e = &s.engine;
    let c = crate::fixtures::cancelled();
    let codes = [
        code(&run(e.working_tree.stage(
            &s.repo,
            &gitaverse_ports::PathSelection::All,
            &c,
        ))),
        code(&run(e.reset.reset(
            &s.repo,
            &gitaverse_ports::ResetOptions {
                target: Revspec::parse("HEAD").unwrap(),
                mode: gitaverse_ports::ResetMode::Hard,
                paths: vec![],
            },
            &c,
        ))),
        code(&run(e.worktree.prune(&s.repo, &c))),
        code(&run(e.hooks.hooks_path(&s.repo, &c))),
        code(&run(e.maintenance.gc(&s.repo, &GcOptions::default(), &c))),
        code(&run(StashPort::drop(e.stash.as_ref(), &s.repo, 0, &c))),
        code(&run(e.tag.delete(&s.repo, &r("refs/tags/x"), &c))),
        code(&run(e.ref_update.update_index_refresh(&s.repo, &c))),
        code(&run(e.submodule.init(&s.repo, None, &c))),
        code(&run(e.revert.revert(
            &s.repo,
            &gitaverse_ports::RevertOptions {
                oids: vec![oid('1')],
                ..Default::default()
            },
            &c,
        ))),
        code(&run(e.commit.verify(&s.repo, &oid_a(), &c))),
        code(&run(e.branch.delete(
            &s.repo,
            &gitaverse_ports::BranchDeleteOptions {
                name: r("refs/heads/x"),
                force: false,
            },
            &c,
        ))),
    ];
    assert!(codes.iter().all(|c| c == "Cancelled"), "{codes:?}");
    assert!(s.calls().is_empty());
}

#[test]
fn reads_head_for_every_state() {
    let s = FakeStack::new();
    let target = || CheckoutOptions::new(Revspec::parse("x").unwrap());
    s.spawner.on(["checkout"]).exit(0);
    s.spawner
        .on(["symbolic-ref"])
        .stderr("fatal: bad\n")
        .exit(128);
    assert_eq!(
        code(&run(s.engine.branch.checkout(&s.repo, &target(), &o()))),
        "GitFailed"
    );
    s.spawner.on(["checkout"]).exit(0);
    s.spawner.on(["symbolic-ref"]).exit(1);
    s.spawner.on(["rev-parse"]).stdout("zz\n");
    assert_eq!(
        code(&run(s.engine.branch.checkout(&s.repo, &target(), &o()))),
        "ParseError"
    );
    s.spawner.on(["checkout"]).exit(0);
    s.spawner.on(["symbolic-ref"]).exit(1);
    s.spawner.on(["rev-parse"]).exit(1);
    let unborn = run(s.engine.branch.checkout(&s.repo, &target(), &o())).unwrap();
    assert_eq!(unborn.kind, HeadKind::Unborn);
    assert_eq!(unborn.ref_name, None);
    assert_eq!(unborn.oid, None);
}
