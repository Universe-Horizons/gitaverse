//! Port of `rewrite/merge.test.ts`. An unknown fast-forward mode and a dash-led merge base
//! cannot be expressed with the Rust types (compile-time guarantees, see `PARITY.md`).

use std::sync::{Arc, Mutex};

use gitaverse_domain::{ConflictKind, Oid, RepoRelativePath, RepositoryOperationState, Revspec};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    ConflictEntry, ConflictEntryType, FastForwardMode, MergeMessage, MergeOptions, MergeOutcome,
    StageInfo, StopReason, StoppedOutcome,
};
use gitaverse_testing::FileSystemOp;

use crate::test_util::{
    FakeStack, StackOptions, code, err, key, o, oid_a, oid_b, oid_c, ok, reason, run,
    script_settle, script_settle_default, unmerged_record,
};

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn opts(source: &str, ff: FastForwardMode) -> MergeOptions {
    MergeOptions::new(rev(source), ff)
}

fn stage(oid: &Oid) -> StageInfo {
    StageInfo {
        mode: "100644".to_owned(),
        oid: oid.clone(),
    }
}

// MergeCli.merge argv

#[test]
fn ff_modes_map_to_their_flags_with_no_editor_and_no_timeout() {
    for (ff, flag) in [
        (FastForwardMode::Auto, "--ff"),
        (FastForwardMode::Only, "--ff-only"),
        (FastForwardMode::No, "--no-ff"),
    ] {
        let s = FakeStack::new();
        s.on_git(&["merge"], || {})
            .stdout("Merge made by the ort strategy.\n");
        script_settle(&s, "", Some(&oid_b()));
        let out = ok(run(s.engine.merge.merge(
            &s.repo,
            &opts("feature", ff),
            &o(),
        )));
        assert_eq!(
            out,
            MergeOutcome::Merged {
                head: Some(oid_b())
            }
        );
        assert_eq!(
            s.argvs()[0],
            [
                "--literal-pathspecs",
                "merge",
                "--no-edit",
                flag,
                "--end-of-options",
                "feature"
            ]
        );
        let env = s.env_of(0);
        assert_eq!(env["GIT_EDITOR"], ":");
        assert_eq!(env["GIT_SEQUENCE_EDITOR"], ":");
    }
}

#[test]
fn maps_every_option_and_passes_the_message_through_a_removed_file() {
    let s = FakeStack::new();
    let seen = Arc::new(Mutex::new(String::new()));
    let (fs, sink) = (s.fs.clone(), Arc::clone(&seen));
    s.on_git(&["merge"], move || {
        let file = fs
            .list()
            .into_iter()
            .find(|f| f.path.contains("merge-msg-"));
        *sink.lock().unwrap() = file.and_then(|f| fs.peek_text(&f.path)).unwrap_or_default();
    })
    .stdout("Merge made by the ort strategy.\n");
    script_settle(&s, "", Some(&oid_b()));
    let message = "Subject --x\n\n#1 body $(rm -rf /)\n";
    let merge = MergeOptions {
        message: Some(message.to_owned()),
        allow_unrelated_histories: true,
        no_verify: true,
        ..opts("refs/heads/feature", FastForwardMode::No)
    };
    ok(run(s.engine.merge.merge(&s.repo, &merge, &o())));
    let msg_file = s.git_path("gitaverse/merge-msg-1");
    assert_eq!(
        s.argvs()[0],
        [
            "--literal-pathspecs",
            "merge",
            "--no-edit",
            "--no-ff",
            "--allow-unrelated-histories",
            "--no-verify",
            "-F",
            msg_file.as_str(),
            "--cleanup=whitespace",
            "--end-of-options",
            "refs/heads/feature",
        ]
    );
    assert_eq!(*seen.lock().unwrap(), message);
    assert_eq!(s.fs.peek(&msg_file), None);
    assert!(
        !s.calls()
            .iter()
            .flat_map(|c| c.args().to_vec())
            .any(|a| a.contains("rm -rf"))
    );
}

#[test]
fn squash_adds_squash_and_reports_squashed() {
    let s = FakeStack::new();
    s.on_git(&["merge"], || {})
        .stdout("Squash commit -- not updating HEAD\n");
    script_settle(&s, "", Some(&oid_a()));
    let merge = MergeOptions {
        squash: true,
        ..opts("feature", FastForwardMode::Auto)
    };
    let r = ok(run(s.engine.merge.merge(&s.repo, &merge, &o())));
    assert_eq!(
        r,
        MergeOutcome::Squashed {
            head: Some(oid_a())
        }
    );
    assert!(s.argvs()[0].iter().any(|a| a == "--squash"));
}

#[test]
fn reads_fast_forward_and_up_to_date_output() {
    let rows = [
        (
            "Updating 1..2\nFast-forward\n f | 1 +\n",
            MergeOutcome::FastForward {
                head: Some(oid_c()),
            },
        ),
        (
            "Already up to date.\n",
            MergeOutcome::UpToDate {
                head: Some(oid_c()),
            },
        ),
        (
            "Already up-to-date.\n",
            MergeOutcome::UpToDate {
                head: Some(oid_c()),
            },
        ),
    ];
    for (stdout, expected) in rows {
        let s = FakeStack::new();
        s.on_git(&["merge"], || {}).stdout(stdout);
        script_settle(&s, "", Some(&oid_c()));
        let r = ok(run(s.engine.merge.merge(
            &s.repo,
            &opts("x", FastForwardMode::Auto),
            &o(),
        )));
        assert_eq!(r, expected, "{stdout:?}");
    }
}

#[test]
fn a_conflicted_merge_is_a_stopped_outcome_with_the_conflicts() {
    let s = FakeStack::new();
    let (fs, merge_head) = (s.fs.clone(), s.git_path("MERGE_HEAD"));
    s.on_git(&["merge"], move || {
        fs.seed_file(&merge_head, format!("{}\n", oid_c()));
    })
    .stdout("CONFLICT (content): Merge conflict in f\nAutomatic merge failed; fix conflicts\n")
    .exit(1);
    script_settle(
        &s,
        &(unmerged_record("100644", &oid_a(), 1, "f")
            + &unmerged_record("100644", &oid_b(), 2, "f")
            + &unmerged_record("100644", &oid_c(), 3, "f")),
        Some(&oid_a()),
    );
    let r = ok(run(s.engine.merge.merge(
        &s.repo,
        &opts("x", FastForwardMode::No),
        &o(),
    )));
    assert_eq!(
        r,
        MergeOutcome::Stopped(StoppedOutcome {
            reason: StopReason::Conflicts,
            operation: RepositoryOperationState::Merge {
                heads: vec![oid_c()]
            },
            head: Some(oid_a()),
            conflicts: vec![ConflictEntry {
                path: RepoRelativePath::parse("f").unwrap(),
                path_lossy: false,
                kind: ConflictKind::BothModified,
                entry_type: ConflictEntryType::File,
                base: Some(stage(&oid_a())),
                ours: Some(stage(&oid_b())),
                theirs: Some(stage(&oid_c())),
            }],
        })
    );
}

#[test]
fn a_refusal_that_leaves_no_state_stays_an_error() {
    let s = FakeStack::new();
    s.on_git(&["merge"], || {})
        .stderr("error: Your local changes to the following files would be overwritten by merge:\n")
        .exit(1);
    script_settle_default(&s);
    let r = run(s
        .engine
        .merge
        .merge(&s.repo, &opts("x", FastForwardMode::Auto), &o()));
    assert_eq!(code(&r), "WouldOverwrite");
}

#[test]
fn an_unresolved_index_is_a_refusal_not_a_stop() {
    let s = FakeStack::new();
    s.seed_git(&[("MERGE_HEAD", &format!("{}\n", oid_c()))]);
    s.on_git(&["merge"], || {})
        .stderr("error: Merging is not possible because you have unmerged files.\n")
        .exit(128);
    script_settle(
        &s,
        &unmerged_record("100644", &oid_a(), 2, "f"),
        Some(&oid_a()),
    );
    let e = err(run(s.engine.merge.merge(
        &s.repo,
        &opts("x", FastForwardMode::Auto),
        &o(),
    )));
    assert_eq!(e.code(), ErrorCode::Conflict);
    assert_eq!(reason(&e), "unresolvedConflicts");
    // Only the merge ran: no state was read after a refusal.
    assert_eq!(s.argvs().len(), 1);
}

#[test]
fn maps_an_unknown_source_and_an_unborn_squash() {
    let s = FakeStack::new();
    s.on_git(&["merge"], || {})
        .stderr("merge: nope - not something we can merge\n")
        .exit(1);
    s.on_git(&["merge"], || {})
        .stderr("fatal: Squash commit into empty head not supported yet\n")
        .exit(128);
    script_settle_default(&s);
    let a = run(s
        .engine
        .merge
        .merge(&s.repo, &opts("nope", FastForwardMode::Auto), &o()));
    assert_eq!(code(&a), "UnknownRevision");
    let squash = MergeOptions {
        squash: true,
        ..opts("x", FastForwardMode::Auto)
    };
    let e = err(run(s.engine.merge.merge(&s.repo, &squash, &o())));
    assert_eq!(
        format!("{}/{}", e.code().as_str(), reason(&e)),
        "PreconditionFailed/unbornBranch"
    );
}

#[test]
fn refuses_inconsistent_options_before_running_git() {
    let base = opts("x", FastForwardMode::Auto);
    let cases = [
        (
            MergeOptions {
                squash: true,
                ..opts("x", FastForwardMode::No)
            },
            "mergeSquashNoFf",
        ),
        (
            MergeOptions {
                squash: true,
                message: Some("m".to_owned()),
                ..base.clone()
            },
            "mergeSquashMessage",
        ),
        (
            MergeOptions {
                message: Some("  \n".to_owned()),
                ..base.clone()
            },
            "mergeMessage",
        ),
        (
            MergeOptions {
                message: Some("a\0b".to_owned()),
                ..base.clone()
            },
            "mergeMessage",
        ),
    ];
    for (merge, expected) in cases {
        let s = FakeStack::new();
        let r = run(s.engine.merge.merge(&s.repo, &merge, &o()));
        assert_eq!(key(&r), format!("error.rewrite.{expected}"));
        assert!(s.calls().is_empty());
    }
}

#[test]
fn refuses_a_bare_repository() {
    let s = FakeStack::with(StackOptions {
        bare: true,
        ..StackOptions::default()
    });
    let r = run(s
        .engine
        .merge
        .merge(&s.repo, &opts("x", FastForwardMode::Auto), &o()));
    assert_eq!(code(&r), "PreconditionFailed");
}

#[test]
fn reports_a_state_file_it_cannot_read() {
    let s = FakeStack::new();
    s.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    let r = run(s
        .engine
        .merge
        .merge(&s.repo, &opts("x", FastForwardMode::Auto), &o()));
    assert_eq!(code(&r), "Io");
    assert!(s.calls().is_empty());
}

#[test]
fn reports_a_failure_to_write_the_message_file() {
    let with_message = MergeOptions {
        message: Some("m".to_owned()),
        ..opts("x", FastForwardMode::No)
    };
    let s = FakeStack::new();
    s.fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
    let r = run(s.engine.merge.merge(&s.repo, &with_message, &o()));
    assert_eq!(code(&r), "Io");
    let t = FakeStack::new();
    t.fs.fail_next(FileSystemOp::Mkdirp, ErrorCode::Io);
    let r2 = run(t.engine.merge.merge(&t.repo, &with_message, &o()));
    assert_eq!(code(&r2), "Io");
}

#[test]
fn logs_a_message_file_it_cannot_remove_but_still_reports_the_merge() {
    let s = FakeStack::new();
    let fs = s.fs.clone();
    s.on_git(&["merge"], move || {
        fs.fail_next(FileSystemOp::Remove, ErrorCode::Io);
    })
    .stdout("Merge made\n");
    script_settle(&s, "", Some(&oid_b()));
    let _g = s.logger.install();
    let merge = MergeOptions {
        message: Some("m".to_owned()),
        ..opts("x", FastForwardMode::No)
    };
    ok(run(s.engine.merge.merge(&s.repo, &merge, &o())));
    assert_eq!(s.logger.find("rewrite.merge.messageCleanupFailed").len(), 1);
}

// MergeCli.preview

#[test]
fn runs_merge_tree_read_only_and_parses_a_clean_result() {
    let s = FakeStack::new();
    s.on_git(&["merge-tree"], || {})
        .stdout(format!("{}\0", oid_a()));
    let r = ok(run(s.engine.merge.preview(
        &s.repo,
        None,
        &rev("main"),
        &rev("topic"),
        &o(),
    )));
    assert_eq!(r.tree, oid_a());
    assert!(r.clean);
    assert!(r.conflicts.is_empty() && r.messages.is_empty());
    assert_eq!(
        s.argvs()[0],
        [
            "--literal-pathspecs",
            "merge-tree",
            "--write-tree",
            "-z",
            "--end-of-options",
            "main",
            "topic"
        ]
    );
    assert_eq!(s.env_of(0)["GIT_OPTIONAL_LOCKS"], "0");
}

#[test]
fn passes_the_merge_base_and_reads_exit_1_as_conflicts() {
    let s = FakeStack::new();
    s.on_git(&["merge-tree"], || {})
        .stdout(format!(
            "{}\x00100644 {} 2\tf\x00100644 {} 3\tf\0\0\
             1\0f\0CONFLICT (add/add)\0CONFLICT (add/add): Merge conflict in f\n\0",
            oid_a(),
            oid_b(),
            oid_c()
        ))
        .exit(1);
    let r = ok(run(s.engine.merge.preview(
        &s.repo,
        Some(&rev("base")),
        &rev("main"),
        &rev("topic"),
        &o(),
    )));
    assert!(s.argvs()[0].iter().any(|a| a == "--merge-base=base"));
    assert!(!r.clean);
    let kinds: Vec<ConflictKind> = r.conflicts.iter().map(|c| c.kind).collect();
    assert_eq!(kinds, [ConflictKind::BothAdded]);
    assert_eq!(
        r.messages,
        [MergeMessage {
            paths: vec![RepoRelativePath::parse("f").unwrap()],
            message_type: "CONFLICT (add/add)".to_owned(),
            message: "CONFLICT (add/add): Merge conflict in f".to_owned(),
        }]
    );
}

#[test]
fn needs_git_2_40_for_an_explicit_base() {
    for version in ["2.39.2", "1.9.0"] {
        let s = FakeStack::with(StackOptions {
            version,
            ..StackOptions::default()
        });
        let r = run(s
            .engine
            .merge
            .preview(&s.repo, Some(&rev("b")), &rev("m"), &rev("t"), &o()));
        assert_eq!(code(&r), "Unsupported", "{version}");
        assert!(s.calls().is_empty());
    }
}

#[test]
fn maps_failures_and_parse_errors() {
    let s = FakeStack::new();
    s.on_git(&["merge-tree"], || {})
        .stderr("fatal: refusing to merge unrelated histories\n")
        .exit(128);
    s.on_git(&["merge-tree"], || {})
        .stderr("fatal: could not parse as tree x\n")
        .exit(128);
    s.on_git(&["merge-tree"], || {}).stdout("garbage");
    let preview = || {
        run(s
            .engine
            .merge
            .preview(&s.repo, None, &rev("m"), &rev("t"), &o()))
    };
    assert_eq!(code(&preview()), "UnrelatedHistories");
    assert_eq!(code(&preview()), "UnknownRevision");
    assert_eq!(code(&preview()), "ParseError");
}
