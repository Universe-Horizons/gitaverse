//! Edge-case catalogue of the CLI read engine on real git: large ref sets, capability
//! fallbacks, internal refs, stashes, linked worktrees, init, blob streaming and truncation,
//! locked files, awkward paths, cancellation mid-stream. Port of
//! `read/read-engine.int.test.ts`.
//!
//! Every test builds its own isolated environment (TypeScript shares one per file, and one
//! generated 3000-commit repository for the `streams on a large history` group).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; plain emptiness checks; the TS one-letter commit labels are kept"
)]

mod support;

use std::fmt::Write as _;
use std::path::Path;

use futures_lite::StreamExt;
use gitaverse_domain::{
    DiffAlgorithm, DiffOptions, HeadKind, IgnoreWhitespace, ObjectFormat, Oid, RefName,
    RepoRelativePath, RepositoryInfo, Revspec,
};
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, GitCallOptions, IsolatedGitEnv, LargeRepoGenerator,
    LargeRepoOptions, Repo, RepoFixture, RepoFixtureBuilder, ScenarioName, StashOptions,
    git_satisfies,
};
use gitaverse_git_read::test_support::IntEngineOptions;
use gitaverse_git_read::{CapabilitiesOverride, GitCliReadEngine};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::{CallOptions, CancellationToken, DetailValue, ErrorCode};
#[cfg(not(windows))]
use gitaverse_ports::FileHistoryOptions;
use gitaverse_ports::{
    BlobReadOptions, CommitQuery, CommitRefs, CommitTextField, ConfigScope, ContainingRefKind,
    DiffSpec, GraphQuery, InitOptions, RefEnrichField, RefListOptions, StatusOptions,
};
use support::{collect, err_code, int_stack, json, o, ok, text};

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn status_all() -> StatusOptions {
    StatusOptions {
        untracked: gitaverse_domain::UntrackedMode::All,
        ignored: false,
        paths: Vec::new(),
    }
}

/// An engine over a fresh real stack for `env`, and the discovered repository.
fn engine_for(
    env: &IsolatedGitEnv,
    repo: &Repo,
    opts: IntEngineOptions,
) -> (GitCliReadEngine, RepositoryInfo) {
    let (stack, _) = int_stack(env);
    let engine = stack.engine(opts);
    let info = ok(smol::block_on(engine.discovery.discover(repo.path(), &o())));
    (engine, info)
}

fn build(
    env: &IsolatedGitEnv,
    recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> Repo {
    recipe(RepoFixture::in_env(env)).build().unwrap()
}

fn scenario(env: &IsolatedGitEnv, name: ScenarioName) -> Repo {
    name.build(env).unwrap()
}

fn names(refs: &[gitaverse_domain::Ref]) -> Vec<RefName> {
    refs.iter().map(|r| r.name.clone()).collect()
}

// --- refs -------------------------------------------------------------------------------------

#[test]
fn lists_10k_tags_in_under_a_second() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
    });
    let oid = repo.oid("a").to_owned();
    let mut lines = String::new();
    for i in 0..10_000 {
        writeln!(lines, "create refs/tags/t{i:05} {oid}").unwrap();
    }
    repo.git_with(&["update-ref", "--stdin"], &GitCallOptions::stdin(lines))
        .unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let heads = RefListOptions {
        patterns: vec!["refs/heads/".to_owned()],
    };
    ok(smol::block_on(engine.refs.list(&info, &heads, &o()))); // warm-up spawn
    let refs = ok(smol::block_on(engine.refs.list(
        &info,
        &RefListOptions::default(),
        &o(),
    )));
    assert_eq!(
        refs.iter()
            .filter(|r| r.name.as_str().starts_with("refs/tags/"))
            .count(),
        10_000
    );
    // TS also asserts its 1 s budget here. Gating tests make no timing assertions (ADR-0003,
    // rust-coding-standards.md §10): the budget is the `refs_10k_tags` case of the
    // `graph_source` bench (`cargo xtask bench -p gitaverse-git-read`).
    let enriched = ok(smol::block_on(engine.refs.enrich(
        &info,
        &names(&refs),
        &[RefEnrichField::AheadBehindHead],
        &o(),
    )));
    assert_eq!(enriched.len(), 10_001);
    smol::block_on(engine.dispose());
}

#[test]
fn the_rev_list_fallback_ahead_behind_format_false_gives_identical_refs() {
    for name in [
        ScenarioName::Basic,
        ScenarioName::Octopus,
        ScenarioName::Orphan,
        ScenarioName::TrackedBranch,
        ScenarioName::Worktrees,
        ScenarioName::Detached,
        ScenarioName::Bare,
    ] {
        let env = IsolatedGitEnv::new();
        let repo = scenario(&env, name);
        let with = |format: bool| IntEngineOptions {
            capabilities_override: CapabilitiesOverride {
                ahead_behind_format: Some(format),
                ..CapabilitiesOverride::default()
            },
            ..IntEngineOptions::default()
        };
        let (modern, modern_info) = engine_for(&env, &repo, with(true));
        let (legacy, legacy_info) = engine_for(&env, &repo, with(false));
        assert!(!legacy.capabilities.ahead_behind_format);
        let all = names(&ok(smol::block_on(modern.refs.list(
            &modern_info,
            &RefListOptions::default(),
            &o(),
        ))));
        let fields = [RefEnrichField::AheadBehindHead, RefEnrichField::Annotation];
        let b = ok(smol::block_on(legacy.refs.enrich(
            &legacy_info,
            &all,
            &fields,
            &o(),
        )));
        assert!(b.iter().all(|r| r.ahead_behind_head.is_some()), "{name}");
        // `%(ahead-behind:...)` needs git 2.41: older git (the 2.39 CI leg) has only the
        // fallback, so there is nothing to compare it with.
        if git_satisfies(">=2.41", None) {
            let a = ok(smol::block_on(modern.refs.enrich(
                &modern_info,
                &all,
                &fields,
                &o(),
            )));
            assert_eq!(b, a, "{name}");
        }
        smol::block_on(modern.dispose());
        smol::block_on(legacy.dispose());
    }
}

#[test]
fn refs_gitaverse_is_never_returned_nor_walked() {
    let env = IsolatedGitEnv::new();
    let repo = scenario(&env, ScenarioName::Basic);
    repo.write_file("internal.txt", "snapshot\n").unwrap();
    repo.git(&["add", "--", "internal.txt"]).unwrap();
    let tree = repo.git(&["write-tree"]).unwrap().stdout_text();
    let snapshot = repo
        .git(&[
            "commit-tree",
            "-m",
            "undo snapshot",
            "-p",
            repo.oid("c"),
            tree.trim(),
        ])
        .unwrap()
        .stdout_text();
    let snapshot = snapshot.trim().to_owned();
    repo.git(&["update-ref", "refs/gitaverse/undo", &snapshot])
        .unwrap();
    repo.git(&["reset", "-q"]).unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let refs = ok(smol::block_on(engine.refs.list(
        &info,
        &RefListOptions::default(),
        &o(),
    )));
    assert!(
        !refs
            .iter()
            .any(|r| r.name.as_str().starts_with("refs/gitaverse/"))
    );
    let internal = RefListOptions {
        patterns: vec!["refs/gitaverse/".to_owned()],
    };
    assert!(ok(smol::block_on(engine.refs.list(&info, &internal, &o()))).is_empty());
    assert!(
        ok(smol::block_on(engine.refs.enrich(
            &info,
            &[RefName::parse("refs/gitaverse/undo").unwrap()],
            &[RefEnrichField::Annotation],
            &o(),
        )))
        .is_empty()
    );
    let all = CommitQuery {
        refs: Some(CommitRefs::All),
        ..CommitQuery::default()
    };
    let (found, _) = smol::block_on(collect(engine.log.search(&info, &all, &o())));
    assert!(!found.iter().any(|c| c.subject == "undo snapshot"));
    let containing = ok(smol::block_on(engine.log.containing_refs(
        &info,
        &Oid::parse(repo.oid("c")).unwrap(),
        ContainingRefKind::Branch,
        &o(),
    )));
    assert_eq!(containing, [RefName::parse("refs/heads/main").unwrap()]);
    // The snapshot itself is still readable by id (the undo journal needs it).
    let commit = ok(smol::block_on(engine.log.commit(
        &info,
        &Oid::parse(&snapshot).unwrap(),
        &o(),
    )));
    assert_eq!(commit.subject, "undo snapshot");
    smol::block_on(engine.dispose());
}

#[test]
fn all_refs_leave_out_notes_and_prefetch_refs() {
    let env = IsolatedGitEnv::new();
    let repo = scenario(&env, ScenarioName::Basic);
    repo.git(&["notes", "add", "-m", "a note", repo.oid("c")])
        .unwrap();
    let tree = repo.git(&["write-tree"]).unwrap().stdout_text();
    let prefetched = repo
        .git(&[
            "commit-tree",
            "-m",
            "prefetched work",
            "-p",
            repo.oid("c"),
            tree.trim(),
        ])
        .unwrap()
        .stdout_text();
    repo.git(&[
        "update-ref",
        "refs/prefetch/remotes/origin/x",
        prefetched.trim(),
    ])
    .unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let all = CommitQuery {
        refs: Some(CommitRefs::All),
        ..CommitQuery::default()
    };
    let (found, _) = smol::block_on(collect(engine.log.search(&info, &all, &o())));
    assert!(found.iter().any(|c| c.oid.as_str() == repo.oid("c")));
    assert!(!found.iter().any(|c| c.subject == "prefetched work"));
    // `git notes add` writes a commit "Notes added by 'git notes add'" on refs/notes/commits.
    assert!(!found.iter().any(|c| c.subject.starts_with("Notes added")));
    smol::block_on(engine.dispose());
}

#[test]
fn stash_entries_and_their_diffs() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
            .stash(StashOptions::with_files([("README.md", "one\n")]).message("first"))
            .stash(
                StashOptions::with_files([("README.md", "two\n"), ("new.txt", "n\n")])
                    .message("second")
                    .include_untracked(),
            )
    });
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let stashes = ok(smol::block_on(engine.refs.stashes(&info, &o())));
    let rows: Vec<(u32, &str)> = stashes
        .iter()
        .map(|s| (s.index, s.message.as_str()))
        .collect();
    assert_eq!(rows, [(0, "On main: second"), (1, "On main: first")]);
    assert!(stashes[0].untracked_oid.is_some());
    assert!(stashes[1].untracked_oid.is_none());
    assert!(stashes.iter().all(|s| s.base_oid.as_str() == repo.oid("a")));
    let diff = ok(smol::block_on(engine.diff.summary(
        &info,
        &DiffSpec::Stash { index: 1 },
        &DiffOptions::default(),
        &o(),
    )));
    let rows: Vec<serde_json::Value> = diff
        .files
        .iter()
        .map(|f| serde_json::json!([json(&f.status), f.path.as_str()]))
        .collect();
    assert_eq!(rows, [serde_json::json!(["M", "README.md"])]);
    let file = ok(smol::block_on(engine.diff.file(
        &info,
        &DiffSpec::Stash { index: 0 },
        &path("README.md"),
        &DiffOptions::default(),
        &o(),
    )));
    let lines: Vec<String> = file
        .hunks
        .iter()
        .flat_map(|h| {
            h.lines
                .iter()
                .map(|l| format!("{}:{}", json(&l.kind).as_str().unwrap(), l.text))
        })
        .collect();
    assert_eq!(lines, ["del:hello", "add:two"]);
    let st = ok(smol::block_on(engine.status.status(
        &info,
        &status_all(),
        &o(),
    )));
    assert_eq!(st.stash_count, Some(2));
    smol::block_on(engine.dispose());
}

#[test]
fn a_local_upstream_whose_name_contains_a_slash_stays_a_local_branch() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
            .branch("feature/x", BranchOptions::default())
            .commit("b", CommitOptions::with_files([("b.txt", "b\n")]))
    });
    repo.git(&["branch", "--set-upstream-to=feature/x", "main"])
        .unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let st = ok(smol::block_on(engine.status.status(
        &info,
        &status_all(),
        &o(),
    )));
    assert_eq!(
        json(&st.upstream),
        serde_json::json!({ "ref": "refs/heads/feature/x", "ahead": 1, "behind": 0 })
    );
    let main = RefListOptions {
        patterns: vec!["refs/heads/main".to_owned()],
    };
    let listed = ok(smol::block_on(engine.refs.list(&info, &main, &o())));
    assert_eq!(
        listed[0].upstream.as_ref().map(RefName::as_str),
        Some("refs/heads/feature/x")
    );
    smol::block_on(engine.dispose());
}

#[test]
fn ignored_directories_are_the_topmost_directories_an_ignore_pattern_matches() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            CommitOptions::with_files([
                (".gitignore", "target/\n*.log\nbuild/\n"),
                ("sub/.gitignore", "cache/\n"),
                ("sub/keep.txt", "k\n"),
            ]),
        )
    });
    for dir in [
        "target/debug/deps/x",
        "sub/cache/a",
        "src",
        "logs/old",
        "newproj/build/out",
        "empty-build/build",
    ] {
        std::fs::create_dir_all(repo.path().join(dir)).unwrap();
    }
    repo.write_file("target/debug/deps/x/lib.rlib", "x")
        .unwrap();
    repo.write_file("sub/cache/a/blob", "x").unwrap();
    repo.write_file("src/main.rs", "fn main() {}").unwrap();
    repo.write_file("src/run.log", "log").unwrap();
    // Untracked, holding only ignored files: a new file there is not ignored.
    repo.write_file("logs/old/a.log", "log").unwrap();
    // An untracked project with its own build output.
    repo.write_file("newproj/x.txt", "x").unwrap();
    repo.write_file("newproj/build/out/o", "o").unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let mut dirs = ok(smol::block_on(
        engine.status.ignored_directories(&info, &o()),
    ));
    dirs.sort();
    assert_eq!(
        dirs,
        [
            "empty-build/build/",
            "newproj/build/",
            "sub/cache/",
            "target/"
        ]
    );
    smol::block_on(engine.dispose());
}

// --- discovery --------------------------------------------------------------------------------

#[test]
fn linked_worktrees_their_own_worktree_head_and_status_the_shared_common_dir() {
    let env = IsolatedGitEnv::new();
    let repo = scenario(&env, ScenarioName::Worktrees);
    let (stack, _) = int_stack(&env);
    let engine = stack.engine(IntEngineOptions::default());
    let info = ok(smol::block_on(engine.discovery.discover(repo.path(), &o())));
    let feature = RefListOptions {
        patterns: vec!["refs/heads/feature".to_owned()],
    };
    let listed = ok(smol::block_on(engine.refs.list(&info, &feature, &o())));
    let wt_path = listed[0].worktree_path.clone().expect("worktree path");
    let wt = ok(smol::block_on(
        engine.discovery.discover(Path::new(&wt_path), &o()),
    ));
    assert_eq!(
        wt.worktree.as_ref().map(gitaverse_domain::RepoPath::as_str),
        Some(wt_path.as_str())
    );
    assert_eq!(wt.common_dir, info.common_dir);
    assert_ne!(wt.git_dir, info.git_dir);
    assert_eq!(wt.id, info.id);
    assert_eq!(
        json(&ok(smol::block_on(engine.discovery.head(&wt, &o())))),
        serde_json::json!({ "kind": "branch", "ref": "refs/heads/feature", "oid": repo.oid("b") })
    );
    std::fs::write(Path::new(&wt_path).join("wt-only.txt"), "x\n").unwrap();
    let st = ok(smol::block_on(engine.status.status(
        &wt,
        &status_all(),
        &o(),
    )));
    let paths: Vec<&str> = st.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["wt-only.txt"]);
    assert!(
        ok(smol::block_on(engine.status.status(
            &info,
            &status_all(),
            &o()
        )))
        .entries
        .is_empty()
    );
    // Object reads resolve HEAD in the worktree they are asked about (main is at c, wt-1 at b).
    let pools_before = stack.pool_count();
    let guide = path("docs/guide.md");
    let none = BlobReadOptions::default();
    let read = ok(smol::block_on(engine.blob.read(
        &info,
        &rev("HEAD"),
        &guide,
        &none,
        &o(),
    )));
    assert_eq!(text(&read.bytes), "# Guide\n");
    assert_eq!(
        err_code(smol::block_on(engine.blob.read(
            &wt,
            &rev("HEAD"),
            &guide,
            &none,
            &o()
        ))),
        ErrorCode::NotFound
    );
    let root = ok(smol::block_on(engine.blob.ls_tree(
        &wt,
        &rev("HEAD"),
        None,
        &o(),
    )));
    let paths: Vec<&str> = root.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "src"]);
    assert!(
        ok(smol::block_on(engine.diff.summary(
            &wt,
            &DiffSpec::Head,
            &DiffOptions::default(),
            &o()
        )))
        .files
        .is_empty()
    );
    // One pool per worktree, not one per repository id.
    assert_eq!(stack.pool_count() - pools_before, 2);
    smol::block_on(engine.dispose());
}

#[test]
fn init_plain_bare_sha256_and_initial_branch_bad_branch_names_are_refused() {
    let env = IsolatedGitEnv::new();
    let root = env.home().join("init-target");
    std::fs::create_dir_all(&root).unwrap();
    let (stack, _) = int_stack(&env);
    let engine = stack.engine(IntEngineOptions::default());
    let init = |p: &Path, opts: InitOptions| smol::block_on(engine.discovery.init(p, &opts, &o()));
    let plain = ok(init(&root.join("plain"), InitOptions::default()));
    assert!(!plain.is_bare);
    assert_eq!(
        json(&ok(smol::block_on(engine.discovery.head(&plain, &o())))),
        serde_json::json!({ "kind": "unborn", "ref": "refs/heads/main" })
    );
    let bare = ok(init(
        &root.join("bare.git"),
        InitOptions {
            bare: true,
            ..InitOptions::default()
        },
    ));
    assert!(bare.is_bare);
    assert!(bare.worktree.is_none());
    let sha = ok(init(
        &root.join("sha 256 ü"),
        InitOptions {
            object_format: Some(ObjectFormat::Sha256),
            initial_branch: Some("trunk".to_owned()),
            ..InitOptions::default()
        },
    ));
    assert_eq!(sha.object_format, ObjectFormat::Sha256);
    let head = ok(smol::block_on(engine.discovery.head(&sha, &o())));
    assert_eq!(head.kind, HeadKind::Unborn);
    assert_eq!(
        head.ref_name.as_ref().map(RefName::as_str),
        Some("refs/heads/trunk")
    );
    for (dir, branch) in [("x", "bad..name"), ("y", "-c")] {
        assert_eq!(
            err_code(init(
                &root.join(dir),
                InitOptions {
                    initial_branch: Some(branch.to_owned()),
                    ..InitOptions::default()
                },
            )),
            ErrorCode::InvalidArgument
        );
    }
    assert_eq!(
        err_code(init(Path::new("relative"), InitOptions::default())),
        ErrorCode::InvalidArgument
    );
    smol::block_on(engine.dispose());
}

#[test]
fn a_directory_outside_any_repository_is_not_a_repository() {
    let env = IsolatedGitEnv::new();
    let outside = env.home().join("not-a-repo");
    std::fs::create_dir_all(&outside).unwrap();
    let (stack, _) = int_stack(&env);
    let engine = stack.engine(IntEngineOptions::default());
    assert_eq!(
        err_code(smol::block_on(engine.discovery.discover(&outside, &o()))),
        ErrorCode::NotARepository
    );
    smol::block_on(engine.dispose());
}

/// Rust-only (TS has no non-UTF-8 case): discovery runs git in the original directory, so a
/// repository under a directory whose name is not valid UTF-8 is found. Its `RepositoryInfo`
/// carries the lossy text, as every `RepoPath` is UTF-8 (the same limit as Node's strings).
#[cfg(unix)]
#[test]
fn discovers_a_repository_under_a_directory_that_is_not_valid_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let env = IsolatedGitEnv::new();
    let dir = env.home().join(OsStr::from_bytes(b"repo-\xff-latin1"));
    match std::fs::create_dir_all(&dir) {
        Ok(()) => {}
        // APFS (macOS) stores only UTF-8 names: EILSEQ, "Illegal byte sequence".
        Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(92) => {
            eprintln!("skipped: the file system stores only UTF-8 names");
            return;
        }
        Err(e) => panic!("create {}: {e}", dir.display()),
    }
    env.run_ok(&dir, &["init", "--quiet"]);
    env.commit_files(&dir, &[("a.txt", b"a\n")], "a");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("f.txt"), "f\n").unwrap();
    let (stack, _) = int_stack(&env);
    let engine = stack.engine(IntEngineOptions::default());
    let lossy = dir.to_string_lossy().into_owned();
    for start in [
        dir.clone(),
        sub.clone(),
        sub.join("f.txt"),
        dir.join(".git"),
    ] {
        let info = ok(smol::block_on(engine.discovery.discover(&start, &o())));
        assert_eq!(
            info.worktree.as_ref().map(|w| w.as_str().to_owned()),
            Some(lossy.clone()),
            "{}",
            start.display()
        );
        assert!(!info.is_bare);
    }
    smol::block_on(engine.dispose());
}

// --- blobs ------------------------------------------------------------------------------------

#[test]
fn streams_blobs_above_inline_max_bytes_with_the_truncation_flag() {
    let env = IsolatedGitEnv::new();
    let big: Vec<u8> = (0..200_000u32)
        .map(|i| b'a' + u8::try_from(i % 26).unwrap())
        .collect();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            CommitOptions::with_files([("big.txt", big.as_slice())]).file("small.txt", "small\n"),
        )
    });
    let (stack, spawner) = int_stack(&env);
    let engine = stack.engine(IntEngineOptions {
        inline_max_bytes: Some(1024),
        ..IntEngineOptions::default()
    });
    let info = ok(smol::block_on(engine.discovery.discover(repo.path(), &o())));
    let read = |p: &str, max: Option<u64>| {
        smol::block_on(engine.blob.read(
            &info,
            &rev("HEAD"),
            &path(p),
            &BlobReadOptions { max_bytes: max },
            &o(),
        ))
    };
    let full = ok(read("big.txt", None));
    assert_eq!(full.size, 200_000);
    assert!(!full.truncated);
    assert_eq!(full.bytes, big);
    let cut = ok(read("big.txt", Some(5000)));
    assert_eq!(cut.bytes, big[..5000]);
    assert_eq!((cut.size, cut.truncated), (200_000, true));
    assert_eq!(
        json(&ok(smol::block_on(engine.blob.info(
            &info,
            &rev("HEAD"),
            &path("big.txt"),
            &o()
        )))),
        serde_json::json!({ "isBinary": false, "size": 200_000 })
    );
    let small = ok(read("small.txt", Some(3)));
    assert_eq!(text(&small.bytes), "sma");
    assert!(small.truncated);
    // Small objects stay in the long-lived pool process; the big one used a dedicated cat-file.
    let cat_files: Vec<Vec<String>> = spawner
        .spawned_args()
        .into_iter()
        .filter(|a| a.iter().any(|x| x == "cat-file"))
        .collect();
    assert!(
        cat_files
            .iter()
            .any(|a| a.iter().any(|x| x == "--batch-command"))
    );
    assert!(cat_files.iter().any(|a| a.iter().any(|x| x == "blob")));
    smol::block_on(engine.dispose());
}

#[cfg(not(windows))]
#[test]
fn paths_with_a_line_break_are_read_through_rev_parse() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            CommitOptions::with_files([
                ("line\nbreak.txt", "lf name\n"),
                ("tab\tname.txt", "tab\n"),
            ]),
        )
    });
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let read = |p: &str| {
        smol::block_on(engine.blob.read(
            &info,
            &rev("HEAD"),
            &path(p),
            &BlobReadOptions::default(),
            &o(),
        ))
    };
    assert_eq!(text(&ok(read("line\nbreak.txt")).bytes), "lf name\n");
    assert_eq!(err_code(read("missing\nname")), ErrorCode::NotFound);
    assert_eq!(text(&ok(read("tab\tname.txt")).bytes), "tab\n");
    let files = ok(smol::block_on(engine.diff.summary(
        &info,
        &DiffSpec::Commit {
            oid: Oid::parse(repo.oid("a")).unwrap(),
            parent: None,
        },
        &DiffOptions::default(),
        &o(),
    )));
    let mut paths: Vec<&str> = files.files.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["line\nbreak.txt", "tab\tname.txt"]);
    let (history, _) = smol::block_on(collect(engine.history.history(
        &info,
        &path("line\nbreak.txt"),
        &FileHistoryOptions::default(),
        &o(),
    )));
    assert_eq!(history.len(), 1);
    smol::block_on(engine.dispose());
}

// --- status and diffs -------------------------------------------------------------------------

#[test]
fn a_locked_config_file_makes_config_set_fail_with_io() {
    let env = IsolatedGitEnv::new();
    let repo = scenario(&env, ScenarioName::Basic);
    std::fs::write(repo.git_dir().join("config.lock"), "").unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    assert_eq!(
        err_code(smol::block_on(engine.config.set(
            &info,
            "gitaverse.x",
            "y",
            ConfigScope::Local,
            &o()
        ))),
        ErrorCode::Io
    );
    smol::block_on(engine.dispose());
}

#[test]
fn index_lock_status_and_worktree_diffs_still_read() {
    let env = IsolatedGitEnv::new();
    let repo = scenario(&env, ScenarioName::IndexLocked);
    repo.write_file("README.md", "changed\n").unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let st = ok(smol::block_on(engine.status.status(
        &info,
        &status_all(),
        &o(),
    )));
    let entries: Vec<String> = st
        .entries
        .iter()
        .map(|e| format!("{}{} {}", e.index.as_char(), e.worktree.as_char(), e.path))
        .collect();
    assert_eq!(entries, [".M README.md"]);
    let diff = ok(smol::block_on(engine.diff.summary(
        &info,
        &DiffSpec::Worktree,
        &DiffOptions::default(),
        &o(),
    )));
    let paths: Vec<&str> = diff.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["README.md"]);
    smol::block_on(engine.dispose());
}

#[test]
fn an_unborn_branch_with_staged_files_diffs_head_against_the_empty_tree() {
    let env = IsolatedGitEnv::new();
    let repo = scenario(&env, ScenarioName::Empty);
    repo.write_file("first.txt", "first\n").unwrap();
    repo.git(&["add", "--", "first.txt"]).unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let head = ok(smol::block_on(engine.diff.summary(
        &info,
        &DiffSpec::Head,
        &DiffOptions::default(),
        &o(),
    )));
    let rows: Vec<serde_json::Value> = head
        .files
        .iter()
        .map(|f| serde_json::json!([json(&f.status), f.path.as_str()]))
        .collect();
    assert_eq!(rows, [serde_json::json!(["A", "first.txt"])]);
    let file = ok(smol::block_on(engine.diff.file(
        &info,
        &DiffSpec::Head,
        &path("first.txt"),
        &DiffOptions::default(),
        &o(),
    )));
    let lines: Vec<&str> = file.hunks[0]
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(lines, ["first"]);
    smol::block_on(engine.dispose());
}

#[test]
fn whitespace_options_and_algorithms_change_what_a_diff_reports() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", CommitOptions::with_files([("w.txt", "a b\nc\n")]))
            .commit("b", CommitOptions::with_files([("w.txt", "a  b \nc\n")]))
    });
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let spec = DiffSpec::Commit {
        oid: Oid::parse(repo.oid("b")).unwrap(),
        parent: None,
    };
    let summary = ok(smol::block_on(engine.diff.summary(
        &info,
        &spec,
        &DiffOptions::default(),
        &o(),
    )));
    assert_eq!(summary.files.len(), 1);
    let file = |d: DiffOptions| {
        ok(smol::block_on(engine.diff.file(
            &info,
            &spec,
            &path("w.txt"),
            &d,
            &o(),
        )))
    };
    let ws = |w: IgnoreWhitespace| DiffOptions {
        ignore_whitespace: Some(w),
        ..DiffOptions::default()
    };
    assert!(file(ws(IgnoreWhitespace::All)).hunks.is_empty());
    assert!(file(ws(IgnoreWhitespace::Change)).hunks.is_empty());
    assert_eq!(file(ws(IgnoreWhitespace::Eol)).hunks.len(), 1);
    for algorithm in [
        DiffAlgorithm::Myers,
        DiffAlgorithm::Minimal,
        DiffAlgorithm::Patience,
        DiffAlgorithm::Histogram,
    ] {
        let d = DiffOptions {
            algorithm: Some(algorithm),
            ..DiffOptions::default()
        };
        assert_eq!(file(d).hunks.len(), 1, "{algorithm:?}");
    }
    smol::block_on(engine.dispose());
}

#[test]
fn copies_are_reported_only_on_request() {
    let env = IsolatedGitEnv::new();
    let body = "a line long enough to make copy detection reliable\n".repeat(20);
    let changed = format!("{body}x\n");
    let repo = build(&env, |b| {
        b.commit("a", CommitOptions::with_files([("src.txt", body.as_str())]))
            .commit(
                "b",
                CommitOptions::with_files([
                    ("copy.txt", body.as_str()),
                    ("src.txt", changed.as_str()),
                ]),
            )
    });
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let spec = DiffSpec::Commit {
        oid: Oid::parse(repo.oid("b")).unwrap(),
        parent: None,
    };
    let plain = ok(smol::block_on(engine.diff.summary(
        &info,
        &spec,
        &DiffOptions::default(),
        &o(),
    )));
    let copy = plain
        .files
        .iter()
        .find(|f| f.path.as_str() == "copy.txt")
        .unwrap();
    assert_eq!(json(&copy.status), serde_json::json!("A"));
    let copies = ok(smol::block_on(engine.diff.summary(
        &info,
        &spec,
        &DiffOptions {
            copies: Some(true),
            rename_limit: Some(100),
            ..DiffOptions::default()
        },
        &o(),
    )));
    let copy = copies
        .files
        .iter()
        .find(|f| f.path.as_str() == "copy.txt")
        .unwrap();
    assert_eq!(json(&copy.status), serde_json::json!("C"));
    assert_eq!(
        copy.orig_path.as_ref().map(RepoRelativePath::as_str),
        Some("src.txt")
    );
    smol::block_on(engine.dispose());
}

// --- streams on a large history ---------------------------------------------------------------

/// A generated 3000-commit repository (TS `LargeRepoGenerator.generate`, shared per file in TS).
fn large(env: &IsolatedGitEnv) -> Repo {
    LargeRepoGenerator::generate(
        &LargeRepoOptions {
            commits: 3000,
            branches: 2,
            files: 50,
            seed: 7,
            cache_dir: env.home().join("large-cache"),
        },
        env,
    )
    .unwrap()
}

#[test]
fn graph_batches_stream_with_back_pressure_cancelling_mid_stream_kills_git() {
    let env = IsolatedGitEnv::new();
    let repo = large(&env);
    let (engine, info) = engine_for(
        &env,
        &repo,
        IntEngineOptions {
            graph_batch_size: Some(100),
            ..IntEngineOptions::default()
        },
    );
    let query = |order| GraphQuery {
        include: vec![rev("main")],
        exclude: Vec::new(),
        order,
        ..GraphQuery::default()
    };
    let mut stream = engine.graph.stream(&info, &query(GraphOrder::Topo), &o());
    let mut seen = Vec::new();
    smol::block_on(async {
        while let Some(b) = stream.next().await {
            seen.push(b.count);
            if seen.len() == 2 {
                // TS `break` out of `for await` cancels the stream.
                stream.cancel();
                break;
            }
        }
    });
    assert_eq!(
        err_code(smol::block_on(stream.completion())),
        ErrorCode::Cancelled
    );
    assert_eq!(seen, [100, 100]);
    let (full, _) = smol::block_on(collect(engine.graph.stream(
        &info,
        &query(GraphOrder::Date),
        &o(),
    )));
    assert_eq!(full.iter().map(|b| b.count).sum::<usize>(), 3000);
    let first = Oid::from_bytes(&full[0].oids[..20]).unwrap();
    assert_eq!(
        first,
        ok(smol::block_on(engine.log.rev_parse(
            &info,
            &rev("main"),
            &o()
        )))
    );
    smol::block_on(engine.dispose());
}

#[test]
fn an_abort_signal_mid_stream_cancels_a_search_with_partial_results() {
    let env = IsolatedGitEnv::new();
    let repo = large(&env);
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let token = CancellationToken::new();
    let mut stream = engine.log.search(
        &info,
        &CommitQuery::default(),
        &CallOptions::with_cancel(token.clone()),
    );
    let mut n = 0;
    smol::block_on(async {
        while let Some(c) = stream.next().await {
            assert_eq!(c.oid.as_str().len(), 40);
            n += 1;
            if n == 10 {
                token.cancel();
            }
        }
    });
    let e = smol::block_on(stream.completion()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(e.details().get("partial"), Some(&DetailValue::Bool(true)));
    smol::block_on(engine.dispose());
}

#[test]
fn client_side_search_filters_stop_git_once_the_limit_is_reached() {
    let env = IsolatedGitEnv::new();
    let repo = large(&env);
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let filtered = CommitQuery {
        text: Some("Fixture".to_owned()),
        text_in: Some(vec![CommitTextField::Author]),
        limit: Some(5),
        skip: Some(2),
        ..CommitQuery::default()
    };
    let (hits, done) = smol::block_on(collect(engine.log.search(&info, &filtered, &o())));
    ok(done);
    assert_eq!(hits.len(), 5);
    let first_seven = CommitQuery {
        limit: Some(7),
        ..CommitQuery::default()
    };
    let (all, _) = smol::block_on(collect(engine.log.search(&info, &first_seven, &o())));
    let got: Vec<&Oid> = hits.iter().map(|h| &h.oid).collect();
    let expected: Vec<&Oid> = all[2..7].iter().map(|h| &h.oid).collect();
    assert_eq!(got, expected);
    smol::block_on(engine.dispose());
}

#[test]
fn commits_loads_many_ids_in_one_process() {
    let env = IsolatedGitEnv::new();
    let repo = large(&env);
    let (stack, spawner) = int_stack(&env);
    let engine = stack.engine(IntEngineOptions::default());
    let info = ok(smol::block_on(engine.discovery.discover(repo.path(), &o())));
    let five_hundred = CommitQuery {
        limit: Some(500),
        ..CommitQuery::default()
    };
    let (found, _) = smol::block_on(collect(engine.log.search(&info, &five_hundred, &o())));
    let mut oids: Vec<Oid> = found.into_iter().map(|c| c.oid).collect();
    oids.reverse();
    let before = spawner.spawned_count();
    let commits = ok(smol::block_on(engine.log.commits(&info, &oids, &o())));
    let got: Vec<Oid> = commits.into_iter().map(|c| c.oid).collect();
    assert_eq!(got, oids);
    assert_eq!(spawner.spawned_count() - before, 1);
    smol::block_on(engine.dispose());
}

#[test]
fn ignored_paths_match_ignored_files_even_when_force_added() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            CommitOptions::with_files([(".gitignore", ".env\n*.pem\nbuild/\n"), ("a.rs", "x\n")]),
        )
    });
    std::fs::write(repo.path().join(".env"), "K=v\n").unwrap();
    repo.git(&["add", "-f", ".env"]).unwrap();
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let paths: Vec<String> = ["a.rs", ".env", "key.pem", "build/x.o", "dir with space/b"]
        .map(String::from)
        .to_vec();
    let ignored = ok(smol::block_on(engine.status.ignored_paths(
        &info,
        &paths,
        &o(),
    )));
    assert_eq!(ignored, [".env", "key.pem", "build/x.o"]);
}

#[test]
fn changes_of_files_git_was_told_not_to_look_at_are_found() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit(
            "a",
            CommitOptions::with_files([
                ("skipped.txt", "a\n"),
                ("assumed ñ.txt", "a\n"),
                ("same.txt", "a\n"),
                ("absent.txt", "a\n"),
                ("plain.txt", "a\n"),
            ]),
        )
    });
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let read = || ok(smol::block_on(engine.status.unwatched_changes(&info, &o())));
    assert!(read().is_empty());
    repo.git(&["update-index", "--skip-worktree", "skipped.txt", "same.txt"])
        .unwrap();
    repo.git(&["update-index", "--skip-worktree", "absent.txt"])
        .unwrap();
    repo.git(&["update-index", "--assume-unchanged", "assumed ñ.txt"])
        .unwrap();
    for changed in ["skipped.txt", "assumed ñ.txt", "plain.txt"] {
        std::fs::write(repo.path().join(changed), "changed\n").unwrap();
    }
    std::fs::remove_file(repo.path().join("absent.txt")).unwrap();
    // `plain.txt` is a change that every status names.
    assert_eq!(read(), ["assumed ñ.txt", "skipped.txt"]);
}

#[test]
fn the_repositories_that_the_index_records_are_listed_without_gitmodules() {
    let env = IsolatedGitEnv::new();
    let repo = build(&env, |b| {
        b.commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
    });
    let (engine, info) = engine_for(&env, &repo, IntEngineOptions::default());
    let read = || ok(smol::block_on(engine.status.submodule_paths(&info, &o())));
    assert!(read().is_empty());
    for inner in ["inner ñ", "libs/two"] {
        let at = repo.path().join(inner);
        let at = at.to_str().unwrap();
        repo.git(&["init", "-q", at]).unwrap();
        repo.git(&["-C", at, "commit", "-q", "--allow-empty", "-m", "own"])
            .unwrap();
        repo.git(&["add", inner]).unwrap();
    }
    assert_eq!(read(), ["inner ñ", "libs/two"]);
}
