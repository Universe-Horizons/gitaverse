//! Port of `write/plumbing.test.ts` (reset, revert, ref update).

use std::path::PathBuf;

use gitaverse_domain::{
    ObjectFormat, Oid, RefName, RepoRelativePath, Revspec, TreeEntry, TreeEntryType,
};
use gitaverse_ports::{
    ExpectedOld, Pathspec, Platform, ReadTreeOptions, ResetMode, ResetOptions, RevertOptions,
    UpdatableRef, WriteTreeOptions,
};

use crate::fixtures::{FakeStack, StackOptions, code, o, oid_a, oid_b, oid_c, run};
use crate::reset::reset_strategy;

fn r(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn reset(target: &str, mode: ResetMode, paths: &[&str]) -> ResetOptions {
    ResetOptions {
        target: rev(target),
        mode,
        paths: paths.iter().map(|p| Pathspec::new(*p)).collect(),
    }
}

fn entry(path: &str, mode: &str, entry_type: TreeEntryType, oid: Oid) -> TreeEntry {
    TreeEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        mode: mode.to_owned(),
        entry_type,
        oid,
        size: None,
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "builds the Option field of the index-file options"
)]
fn index_file(p: &str) -> Option<PathBuf> {
    Some(PathBuf::from(p))
}

// ResetCli (one strategy per mode)

#[test]
fn each_mode_runs_git_reset_q_flag_target_dashdash() {
    let cases = [
        (ResetMode::Soft, "--soft"),
        (ResetMode::Mixed, "--mixed"),
        (ResetMode::Hard, "--hard"),
        (ResetMode::Keep, "--keep"),
    ];
    for (mode, flag) in cases {
        let s = FakeStack::new();
        s.spawner.on(["reset"]).exit(0);
        let res = run(s
            .engine
            .reset
            .reset(&s.repo, &reset("HEAD~2", mode, &[]), &o()));
        assert_eq!(code(&res), "ok");
        assert_eq!(
            s.argvs()[0],
            argv(&["--literal-pathspecs", "reset", "-q", flag, "HEAD~2", "--"])
        );
        assert_eq!(reset_strategy(mode).flag, flag);
    }
}

#[test]
fn resets_paths_without_a_mode_flag_mixed_only() {
    let s = FakeStack::new();
    s.spawner.on(["reset"]).exit(0);
    let _ = run(s
        .engine
        .reset
        .reset(&s.repo, &reset("HEAD", ResetMode::Mixed, &["a b"]), &o()));
    assert_eq!(
        s.argvs()[0],
        argv(&["--literal-pathspecs", "reset", "-q", "HEAD", "--", "a b"])
    );
    for mode in [ResetMode::Soft, ResetMode::Hard, ResetMode::Keep] {
        let res = run(s
            .engine
            .reset
            .reset(&s.repo, &reset("HEAD", mode, &["a"]), &o()));
        assert_eq!(code(&res), "InvalidArgument");
    }
    // An empty path list is a whole reset.
    s.spawner.on(["reset"]).exit(0);
    let _ = run(s
        .engine
        .reset
        .reset(&s.repo, &reset("HEAD", ResetMode::Hard, &[]), &o()));
    assert_eq!(
        s.argvs()[1],
        argv(&["--literal-pathspecs", "reset", "-q", "--hard", "HEAD", "--"])
    );
}

/// The unknown-mode half of the TS case is impossible in Rust (`ResetMode` is a closed enum).
#[test]
fn refuses_an_unknown_mode_and_maps_keep_refusals_to_would_overwrite() {
    let s = FakeStack::new();
    s.spawner
        .on(["reset"])
        .stderr(
            "error: Entry 'a' not uptodate. Cannot merge.\nfatal: Could not reset index file to revision 'x'.\n",
        )
        .exit(128);
    let keep = run(s
        .engine
        .reset
        .reset(&s.repo, &reset("x", ResetMode::Keep, &[]), &o()));
    assert_eq!(code(&keep), "WouldOverwrite");
    s.spawner
        .on(["reset"])
        .stderr("fatal: Failed to resolve 'nope' as a valid revision.\n")
        .exit(128);
    let unknown = run(s
        .engine
        .reset
        .reset(&s.repo, &reset("nope", ResetMode::Hard, &[]), &o()));
    assert_eq!(code(&unknown), "UnknownRevision");
}

// RevertCli

#[test]
fn reverts_with_no_edit_and_the_options() {
    let s = FakeStack::new();
    s.spawner.on(["revert"]).exit(0).times(2);
    let _ = run(s.engine.revert.revert(
        &s.repo,
        &RevertOptions {
            oids: vec![oid_a(), oid_b()],
            ..RevertOptions::default()
        },
        &o(),
    ));
    let _ = run(s.engine.revert.revert(
        &s.repo,
        &RevertOptions {
            oids: vec![oid_c()],
            no_commit: true,
            mainline: Some(2),
        },
        &o(),
    ));
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "revert",
                "--no-edit",
                "--end-of-options",
                oid_a().as_str(),
                oid_b().as_str(),
            ]),
            argv(&[
                "--literal-pathspecs",
                "revert",
                "--no-edit",
                "--no-commit",
                "-m",
                "2",
                "--end-of-options",
                oid_c().as_str(),
            ]),
        ]
    );
}

#[test]
fn validates_input_and_maps_failures() {
    let s = FakeStack::new();
    let empty = run(s
        .engine
        .revert
        .revert(&s.repo, &RevertOptions::default(), &o()));
    assert_eq!(code(&empty), "InvalidArgument");
    let zero = run(s.engine.revert.revert(
        &s.repo,
        &RevertOptions {
            oids: vec![oid_a()],
            mainline: Some(0),
            ..RevertOptions::default()
        },
        &o(),
    ));
    assert_eq!(code(&zero), "InvalidArgument");
    let a = oid_a();
    let short = &a.as_str()[..7];
    s.spawner
        .on(["revert"])
        .stderr(format!(
            "error: could not revert {short}... x\nhint: after resolving\n"
        ))
        .exit(1);
    s.spawner
        .on(["revert"])
        .stderr(format!(
            "error: commit {} is a merge but no -m option was given.\nfatal: revert failed\n",
            oid_a()
        ))
        .exit(128);
    s.spawner
        .on(["revert"])
        .stderr(format!(
            "error: mainline was specified but commit {} is not a merge.\n",
            oid_a()
        ))
        .exit(128);
    s.spawner
        .on(["revert"])
        .stderr("error: your local changes would be overwritten by revert.\n")
        .exit(128);
    let one = RevertOptions {
        oids: vec![oid_a()],
        ..RevertOptions::default()
    };
    let codes: Vec<String> = (0..4)
        .map(|_| code(&run(s.engine.revert.revert(&s.repo, &one, &o()))))
        .collect();
    assert_eq!(
        codes,
        [
            "Conflict",
            "InvalidArgument",
            "InvalidArgument",
            "GitFailed"
        ]
    );
}

// RefUpdateCli

#[test]
fn passes_cas_arguments_to_update_ref_with_create_reflog() {
    let s = FakeStack::new();
    s.spawner.on(["update-ref"]).exit(0).persist();
    let u = &s.engine.ref_update;
    let x = UpdatableRef::Ref(r("refs/heads/x"));
    let _ = run(u.update(
        &s.repo,
        &x,
        &oid_a(),
        &ExpectedOld::Oid(oid_b()),
        "undo: x\nmore",
        &o(),
    ));
    let _ = run(u.update(
        &s.repo,
        &x,
        &oid_a(),
        &ExpectedOld::MustNotExist,
        "create",
        &o(),
    ));
    let _ = run(u.update(
        &s.repo,
        &UpdatableRef::Head,
        &oid_a(),
        &ExpectedOld::Unconditional,
        "move",
        &o(),
    ));
    let _ = run(u.delete(&s.repo, &r("refs/heads/x"), Some(&oid_b()), &o()));
    let _ = run(u.delete(&s.repo, &r("refs/heads/x"), None, &o()));
    let zeros = "0".repeat(40);
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "update-ref",
                "--create-reflog",
                "-m",
                "undo: x more",
                "--end-of-options",
                "refs/heads/x",
                oid_a().as_str(),
                oid_b().as_str(),
            ]),
            argv(&[
                "--literal-pathspecs",
                "update-ref",
                "--create-reflog",
                "-m",
                "create",
                "--end-of-options",
                "refs/heads/x",
                oid_a().as_str(),
                &zeros,
            ]),
            argv(&[
                "--literal-pathspecs",
                "update-ref",
                "--create-reflog",
                "-m",
                "move",
                "--end-of-options",
                "HEAD",
                oid_a().as_str(),
            ]),
            argv(&[
                "--literal-pathspecs",
                "update-ref",
                "--no-deref",
                "-d",
                "--end-of-options",
                "refs/heads/x",
                oid_b().as_str(),
            ]),
            argv(&[
                "--literal-pathspecs",
                "update-ref",
                "--no-deref",
                "-d",
                "--end-of-options",
                "refs/heads/x"
            ]),
        ]
    );
}

#[test]
fn uses_the_sha256_null_id_for_expected_old_null() {
    let s = FakeStack::new();
    s.spawner.on(["update-ref"]).exit(0);
    let mut repo = s.repo.clone();
    repo.object_format = ObjectFormat::Sha256;
    let new = Oid::parse(&"e".repeat(64)).unwrap();
    let _ = run(s.engine.ref_update.update(
        &repo,
        &UpdatableRef::Ref(r("refs/heads/x")),
        &new,
        &ExpectedOld::MustNotExist,
        "c",
        &o(),
    ));
    let a = &s.argvs()[0];
    assert_eq!(
        a[a.len() - 2..].to_vec(),
        vec![new.as_str().to_owned(), "0".repeat(64)]
    );
}

#[test]
fn maps_cas_failures_to_precondition_failed() {
    let s = FakeStack::new();
    s.spawner
        .on(["update-ref"])
        .stderr(format!(
            "fatal: update_ref failed for ref 'refs/heads/x': cannot lock ref 'refs/heads/x': is at {} but expected {}\n",
            oid_c(),
            oid_b()
        ))
        .exit(128);
    s.spawner
        .on(["update-ref"])
        .stderr("fatal: update_ref failed for ref 'refs/heads/x': cannot lock ref 'refs/heads/x': reference already exists\n")
        .exit(128);
    s.spawner
        .on(["update-ref"])
        .stderr(
            "error: cannot lock ref 'refs/heads/x': unable to resolve reference 'refs/heads/x'\n",
        )
        .exit(1);
    let u = &s.engine.ref_update;
    let x = UpdatableRef::Ref(r("refs/heads/x"));
    let moved = run(u.update(&s.repo, &x, &oid_a(), &ExpectedOld::Oid(oid_b()), "r", &o()));
    assert_eq!(code(&moved), "PreconditionFailed");
    let created = run(u.update(&s.repo, &x, &oid_a(), &ExpectedOld::MustNotExist, "r", &o()));
    assert_eq!(code(&created), "PreconditionFailed");
    let deleted = run(u.delete(&s.repo, &r("refs/heads/x"), Some(&oid_b()), &o()));
    assert_eq!(code(&deleted), "PreconditionFailed");
}

/// The invalid ref names and `-x` treeish of the TS case cannot be built in Rust (`RefName` and
/// `Revspec` validate on construction); the reason and index-file checks remain.
#[test]
fn validates_refs_reasons_and_index_files_before_spawning() {
    let s = FakeStack::new();
    let u = &s.engine.ref_update;
    assert!(RefName::parse("refs/heads/a..b").is_err());
    assert!(Revspec::parse("-x").is_err());
    let blank = run(u.update(
        &s.repo,
        &UpdatableRef::Ref(r("refs/heads/x")),
        &oid_a(),
        &ExpectedOld::MustNotExist,
        "\n",
        &o(),
    ));
    assert_eq!(code(&blank), "InvalidArgument");
    let relative = run(u.write_tree(
        &s.repo,
        &WriteTreeOptions {
            index_file: index_file("rel.index"),
        },
        &o(),
    ));
    assert_eq!(code(&relative), "InvalidArgument");
    let nul = run(u.read_tree(
        &s.repo,
        &Revspec::from(oid_a()),
        &ReadTreeOptions {
            reset: false,
            index_file: index_file("/a\0b"),
        },
        &o(),
    ));
    assert_eq!(code(&nul), "InvalidArgument");
    let msg = run(u.commit_tree(&s.repo, &oid_a(), &[], "a\0b", &o()));
    assert_eq!(code(&msg), "InvalidArgument");
    assert!(s.calls().is_empty());
}

#[test]
fn runs_symbolic_ref_write_tree_and_read_tree_with_git_index_file_only_when_asked() {
    let s = FakeStack::new();
    s.spawner.on(["symbolic-ref"]).exit(0);
    s.spawner
        .on(["write-tree"])
        .stdout(format!("{}\n", oid_a()))
        .times(2);
    s.spawner.on(["read-tree"]).exit(0).times(2);
    let u = &s.engine.ref_update;
    let _ = run(u.symbolic_update(&s.repo, &UpdatableRef::Head, &r("refs/heads/y"), &o()));
    assert_eq!(
        run(u.write_tree(&s.repo, &WriteTreeOptions::default(), &o())).unwrap(),
        oid_a()
    );
    let backup = WriteTreeOptions {
        index_file: index_file("/tmp/backup.index"),
    };
    assert_eq!(run(u.write_tree(&s.repo, &backup, &o())).unwrap(), oid_a());
    let _ = run(u.read_tree(
        &s.repo,
        &rev("HEAD^{tree}"),
        &ReadTreeOptions {
            reset: true,
            index_file: None,
        },
        &o(),
    ));
    let _ = run(u.read_tree(
        &s.repo,
        &Revspec::from(oid_b()),
        &ReadTreeOptions {
            reset: false,
            index_file: index_file("/tmp/backup.index"),
        },
        &o(),
    ));
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "symbolic-ref",
                "-m",
                "gitaverse: symbolic-ref",
                "--end-of-options",
                "HEAD",
                "refs/heads/y",
            ]),
            argv(&["--literal-pathspecs", "write-tree"]),
            argv(&["--literal-pathspecs", "write-tree"]),
            argv(&[
                "--literal-pathspecs",
                "read-tree",
                "--reset",
                "--end-of-options",
                "HEAD^{tree}"
            ]),
            argv(&[
                "--literal-pathspecs",
                "read-tree",
                "--end-of-options",
                oid_b().as_str()
            ]),
        ]
    );
    assert_eq!(s.env_of(1).get("GIT_INDEX_FILE"), None);
    assert_eq!(
        s.env_of(2).get("GIT_INDEX_FILE").map(String::as_str),
        Some("/tmp/backup.index")
    );
    assert_eq!(s.env_of(3).get("GIT_INDEX_FILE"), None);
    assert_eq!(
        s.env_of(4).get("GIT_INDEX_FILE").map(String::as_str),
        Some("/tmp/backup.index")
    );
}

#[test]
fn accepts_a_windows_index_file_path_on_win32() {
    let s = FakeStack::with(StackOptions {
        platform: Platform::Win32,
        bare: false,
    });
    s.spawner
        .on(["write-tree"])
        .stdout(format!("{}\n", oid_a()));
    let ok = run(s.engine.ref_update.write_tree(
        &s.repo,
        &WriteTreeOptions {
            index_file: index_file("C:\\tmp\\b.index"),
        },
        &o(),
    ));
    assert_eq!(code(&ok), "ok");
    assert_eq!(
        s.env_of(0).get("GIT_INDEX_FILE").map(String::as_str),
        Some("C:\\tmp\\b.index")
    );
    let relative = run(s.engine.ref_update.write_tree(
        &s.repo,
        &WriteTreeOptions {
            index_file: index_file("relative\\b.index"),
        },
        &o(),
    ));
    assert_eq!(code(&relative), "InvalidArgument");
}

#[test]
fn writes_commits_trees_and_blobs_through_stdin() {
    let s = FakeStack::new();
    s.spawner
        .on(["commit-tree"])
        .stdout(format!("{}\n", oid_c()));
    s.spawner.on(["mktree"]).stdout(format!("{}\n", oid_b()));
    s.spawner
        .on(["hash-object"])
        .stdout(format!("{}\n", oid_a()));
    let u = &s.engine.ref_update;
    let msg = "snapshot --amend\n";
    assert_eq!(
        run(u.commit_tree(&s.repo, &oid_a(), &[oid_b(), oid_c()], msg, &o())).unwrap(),
        oid_c()
    );
    let entries = [
        entry("a b", "100644", TreeEntryType::Blob, oid_a()),
        entry("d", "040000", TreeEntryType::Tree, oid_b()),
        entry("m", "160000", TreeEntryType::Commit, oid_c()),
    ];
    assert_eq!(run(u.mktree(&s.repo, &entries, &o())).unwrap(), oid_b());
    let data = [0u8, 255, 10, 13];
    assert_eq!(run(u.hash_object(&s.repo, &data, &o())).unwrap(), oid_a());
    let a = s.argvs();
    assert_eq!(
        a[0],
        argv(&[
            "--literal-pathspecs",
            "commit-tree",
            "--no-gpg-sign",
            "-p",
            oid_b().as_str(),
            "-p",
            oid_c().as_str(),
            "-F",
            "-",
            "--end-of-options",
            oid_a().as_str(),
        ])
    );
    assert_eq!(s.stdin_of(0), msg);
    assert_eq!(a[1], argv(&["--literal-pathspecs", "mktree", "-z"]));
    assert_eq!(
        s.stdin_of(1),
        format!(
            "100644 blob {}\ta b\u{0}040000 tree {}\td\u{0}160000 commit {}\tm\u{0}",
            oid_a(),
            oid_b(),
            oid_c()
        )
    );
    assert_eq!(
        a[2],
        argv(&["--literal-pathspecs", "hash-object", "-w", "--stdin"])
    );
    assert_eq!(s.stdin_bytes(2), vec![0, 255, 10, 13]);
}

#[test]
fn refuses_bad_tree_entries_and_reports_unparsable_output() {
    let s = FakeStack::new();
    let u = &s.engine.ref_update;
    let nested = run(u.mktree(
        &s.repo,
        &[entry("a/b", "100644", TreeEntryType::Blob, oid_a())],
        &o(),
    ));
    assert_eq!(code(&nested), "InvalidArgument");
    let mismatch = run(u.mktree(
        &s.repo,
        &[entry("a", "100644", TreeEntryType::Tree, oid_a())],
        &o(),
    ));
    assert_eq!(code(&mismatch), "InvalidArgument");
    s.spawner.on(["hash-object"]).stdout("not an oid\n");
    let parse = run(u.hash_object(&s.repo, &[], &o()));
    assert_eq!(code(&parse), "ParseError");
}

#[test]
fn refreshes_the_index_exit_1_is_fine_and_skips_bare_repositories() {
    let s = FakeStack::new();
    s.spawner
        .on(["update-index"])
        .stdout("a: needs update\n")
        .exit(1);
    assert_eq!(
        code(&run(s
            .engine
            .ref_update
            .update_index_refresh(&s.repo, &o()))),
        "ok"
    );
    assert_eq!(
        s.argvs()[0],
        argv(&["--literal-pathspecs", "update-index", "-q", "--refresh"])
    );
    let bare = FakeStack::with(StackOptions {
        platform: Platform::Linux,
        bare: true,
    });
    assert_eq!(
        code(&run(bare
            .engine
            .ref_update
            .update_index_refresh(&bare.repo, &o()))),
        "ok"
    );
    assert!(bare.calls().is_empty());
}
