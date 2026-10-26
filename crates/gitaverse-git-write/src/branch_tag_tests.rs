//! Port of `write/branch-tag.test.ts`.

use gitaverse_domain::{HeadKind, HeadState, Oid, RefName, Revspec};
use gitaverse_ports::{
    BranchCreateOptions, BranchDeleteOptions, BranchRenameOptions, CheckoutOptions, CheckoutTarget,
    SignMode, TagCreateOptions, UpstreamOptions,
};

use crate::fixtures::{FakeStack, code, code_reason, o, oid_a, oid_b, run};

fn r(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn create(name: &str) -> BranchCreateOptions {
    BranchCreateOptions {
        name: r(name),
        start_point: None,
        checkout: false,
        track: None,
        force: false,
    }
}

fn script_head_state(s: &FakeStack, branch: Option<&str>, oid: Option<&Oid>) {
    match branch {
        None => {
            s.spawner.on(["symbolic-ref"]).exit(1);
        }
        Some(b) => {
            s.spawner.on(["symbolic-ref"]).stdout(format!("{b}\n"));
        }
    }
    match oid {
        None => {
            s.spawner.on(["rev-parse"]).exit(1);
        }
        Some(o) => {
            s.spawner.on(["rev-parse"]).stdout(format!("{o}\n"));
        }
    }
}

fn head(kind: HeadKind, name: Option<&str>, oid: Option<Oid>) -> HeadState {
    HeadState {
        kind,
        ref_name: name.map(r),
        oid,
    }
}

fn tag(name: &str) -> TagCreateOptions {
    TagCreateOptions {
        name: r(name),
        target: None,
        message: None,
        sign: SignMode::Default,
        force: false,
    }
}

// BranchCli

#[test]
fn creates_with_every_option_then_reads_the_ref_back() {
    let s = FakeStack::new();
    s.spawner.on(["branch"]).exit(0);
    s.spawner.on(["checkout"]).exit(0);
    s.spawner.on(["for-each-ref"]).stdout(s.ref_record(
        "refs/heads/topic",
        &oid_a(),
        "commit",
        "*",
    ));
    let created = run(s.engine.branch.create(
        &s.repo,
        &BranchCreateOptions {
            name: r("refs/heads/topic"),
            start_point: Some(rev("origin/main")),
            force: true,
            track: Some(true),
            checkout: true,
        },
        &o(),
    ))
    .unwrap();
    assert_eq!(created.name.as_str(), "refs/heads/topic");
    assert_eq!(created.oid, oid_a());
    assert!(created.is_head);
    let argvs = s.argvs();
    assert_eq!(
        argvs[0],
        argv(&[
            "--literal-pathspecs",
            "branch",
            "-f",
            "--track",
            "--end-of-options",
            "topic",
            "origin/main",
        ])
    );
    assert_eq!(
        argvs[1],
        argv(&["--literal-pathspecs", "checkout", "-q", "topic", "--"])
    );
    let list = &argvs[2];
    assert_eq!(
        &list[0..2],
        &argv(&["--literal-pathspecs", "for-each-ref"])[..]
    );
    assert!(list[2].starts_with("--format="));
    assert_eq!(
        &list[list.len() - 2..],
        &argv(&["--end-of-options", "refs/heads/topic"])[..]
    );
}

#[test]
fn passes_no_track_for_track_false_and_refuses_names_outside_refs_heads() {
    let s = FakeStack::new();
    s.spawner.on(["branch"]).exit(0);
    s.spawner
        .on(["for-each-ref"])
        .stdout(s.ref_record("refs/heads/x", &oid_a(), "commit", ""));
    let _ = run(s.engine.branch.create(
        &s.repo,
        &BranchCreateOptions {
            track: Some(false),
            ..create("refs/heads/x")
        },
        &o(),
    ));
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "branch",
            "--no-track",
            "--end-of-options",
            "x",
        ])
    );
    for bad in ["refs/tags/x", "refs/remotes/o/x", "refs/heads-x/y"] {
        let res = run(s.engine.branch.create(&s.repo, &create(bad), &o()));
        assert_eq!(code(&res), "InvalidArgument", "{bad}");
    }
}

#[test]
fn returns_not_found_when_the_ref_vanished_before_it_was_read_back() {
    let s = FakeStack::new();
    s.spawner.on(["branch"]).exit(0);
    s.spawner
        .on(["for-each-ref"])
        .stdout(s.ref_record("refs/heads/xy", &oid_a(), "commit", ""));
    let res = run(s
        .engine
        .branch
        .create(&s.repo, &create("refs/heads/x"), &o()));
    assert_eq!(code(&res), "NotFound");
}

#[test]
fn maps_git_failures_of_create() {
    let s = FakeStack::new();
    s.spawner
        .on(["branch"])
        .stderr("fatal: a branch named 'x' already exists\n")
        .exit(128);
    s.spawner
        .on(["branch"])
        .stderr("fatal: cannot force update the branch 'main' used by worktree at '/w'\n")
        .exit(128);
    let a = run(s
        .engine
        .branch
        .create(&s.repo, &create("refs/heads/x"), &o()));
    let forced = BranchCreateOptions {
        force: true,
        ..create("refs/heads/main")
    };
    let b = run(s.engine.branch.create(&s.repo, &forced, &o()));
    assert!(
        code_reason(&a).ends_with(":alreadyExists"),
        "{}",
        code_reason(&a)
    );
    assert!(
        code_reason(&b).ends_with(":branchCheckedOut"),
        "{}",
        code_reason(&b)
    );
}

#[test]
fn deletes_with_d_d_and_renames_with_m_m() {
    let s = FakeStack::new();
    s.spawner.on(["branch"]).exit(0).times(4);
    s.spawner
        .on(["for-each-ref"])
        .stdout(s.ref_record("refs/heads/b", &oid_b(), "commit", ""))
        .times(2);
    let del = |name: &str, force: bool| BranchDeleteOptions {
        name: r(name),
        force,
    };
    let ren = |from: &str, to: &str, force: bool| BranchRenameOptions {
        from: r(from),
        to: r(to),
        force,
    };
    let _ = run(s
        .engine
        .branch
        .delete(&s.repo, &del("refs/heads/a", false), &o()));
    let _ = run(s
        .engine
        .branch
        .delete(&s.repo, &del("refs/heads/a", true), &o()));
    let _ = run(s
        .engine
        .branch
        .rename(&s.repo, &ren("refs/heads/a", "refs/heads/b", false), &o()));
    let _ = run(s
        .engine
        .branch
        .rename(&s.repo, &ren("refs/heads/a", "refs/heads/b", true), &o()));
    let branches: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|a| a.get(1).is_some_and(|x| x == "branch"))
        .collect();
    assert_eq!(
        branches,
        vec![
            argv(&[
                "--literal-pathspecs",
                "branch",
                "-d",
                "--end-of-options",
                "a"
            ]),
            argv(&[
                "--literal-pathspecs",
                "branch",
                "-D",
                "--end-of-options",
                "a"
            ]),
            argv(&[
                "--literal-pathspecs",
                "branch",
                "-m",
                "--end-of-options",
                "a",
                "b"
            ]),
            argv(&[
                "--literal-pathspecs",
                "branch",
                "-M",
                "--end-of-options",
                "a",
                "b"
            ]),
        ]
    );
    let bad =
        run(s
            .engine
            .branch
            .rename(&s.repo, &ren("refs/heads/a", "refs/tags/b", false), &o()));
    assert_eq!(code(&bad), "InvalidArgument");
    let bad2 =
        run(s
            .engine
            .branch
            .rename(&s.repo, &ren("refs/tags/a", "refs/heads/b", false), &o()));
    assert_eq!(code(&bad2), "InvalidArgument");
    let bad3 = run(s
        .engine
        .branch
        .delete(&s.repo, &del("refs/tags/a", false), &o()));
    assert_eq!(code(&bad3), "InvalidArgument");
}

#[test]
fn maps_delete_failures() {
    let s = FakeStack::new();
    s.spawner
        .on(["branch"])
        .stderr("error: branch 'zz' not found.\n")
        .exit(1);
    s.spawner
        .on(["branch"])
        .stderr("error: the branch 'x' is not fully merged.\n")
        .exit(1);
    s.spawner
        .on(["branch"])
        .stderr("error: Cannot delete branch 'main' checked out at '/w'\n")
        .exit(1);
    let del = BranchDeleteOptions {
        name: r("refs/heads/x"),
        force: false,
    };
    let codes: Vec<String> = (0..3)
        .map(|_| code_reason(&run(s.engine.branch.delete(&s.repo, &del, &o()))))
        .collect();
    assert_eq!(
        codes,
        [
            "NotFound:",
            "PreconditionFailed:notFullyMerged",
            "PreconditionFailed:branchCheckedOut",
        ]
    );
}

#[test]
fn checks_out_a_branch_by_short_name_and_anything_else_as_a_revision() {
    let s = FakeStack::new();
    s.spawner.on(["checkout"]).exit(0).times(4);
    script_head_state(&s, Some("refs/heads/feature"), Some(&oid_a()));
    script_head_state(&s, None, Some(&oid_a()));
    script_head_state(&s, Some("refs/heads/new"), Some(&oid_a()));
    script_head_state(&s, Some("refs/heads/x"), None);
    let b = &s.engine.branch;
    let h1 = run(b.checkout(
        &s.repo,
        &CheckoutOptions {
            merge: true,
            ..CheckoutOptions::new(r("refs/heads/feature"))
        },
        &o(),
    ));
    let h2 = run(b.checkout(
        &s.repo,
        &CheckoutOptions {
            detach: true,
            force: true,
            ..CheckoutOptions::new(r("refs/heads/feature"))
        },
        &o(),
    ));
    let h3 = run(b.checkout(
        &s.repo,
        &CheckoutOptions {
            create_branch: Some(r("refs/heads/new")),
            ..CheckoutOptions::new(rev("v1.0"))
        },
        &o(),
    ));
    let h4 = run(b.checkout(
        &s.repo,
        &CheckoutOptions::new(r("refs/remotes/origin/x")),
        &o(),
    ));
    let checkouts: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|a| a.get(1).is_some_and(|x| x == "checkout"))
        .collect();
    assert_eq!(
        checkouts,
        vec![
            argv(&[
                "--literal-pathspecs",
                "checkout",
                "-q",
                "-m",
                "feature",
                "--"
            ]),
            argv(&[
                "--literal-pathspecs",
                "checkout",
                "-q",
                "-f",
                "--detach",
                "refs/heads/feature",
                "--"
            ]),
            argv(&[
                "--literal-pathspecs",
                "checkout",
                "-q",
                "-b",
                "new",
                "v1.0",
                "--"
            ]),
            argv(&[
                "--literal-pathspecs",
                "checkout",
                "-q",
                "refs/remotes/origin/x",
                "--"
            ]),
        ]
    );
    assert_eq!(
        [h1.unwrap(), h2.unwrap(), h3.unwrap(), h4.unwrap()],
        [
            head(HeadKind::Branch, Some("refs/heads/feature"), Some(oid_a())),
            head(HeadKind::Detached, None, Some(oid_a())),
            head(HeadKind::Branch, Some("refs/heads/new"), Some(oid_a())),
            head(HeadKind::Unborn, Some("refs/heads/x"), None),
        ]
    );
}

#[test]
fn refuses_contradictory_checkout_options_and_a_short_name_starting_with_dash() {
    let s = FakeStack::new();
    let b = &s.engine.branch;
    let mut cases = vec![
        CheckoutOptions {
            force: true,
            merge: true,
            ..CheckoutOptions::new(r("refs/heads/a"))
        },
        CheckoutOptions {
            detach: true,
            create_branch: Some(r("refs/heads/b")),
            ..CheckoutOptions::new(r("refs/heads/a"))
        },
        CheckoutOptions {
            create_branch: Some(r("refs/tags/b")),
            ..CheckoutOptions::new(rev("HEAD"))
        },
    ];
    // `refs/heads/-rf` is not a valid ref name in Rust (RefName::parse refuses it); the same
    // target as a revision string exercises the short-name path.
    if let Ok(dash) = RefName::parse("refs/heads/-rf") {
        cases.push(CheckoutOptions::new(dash));
    } else {
        cases.push(CheckoutOptions {
            target: CheckoutTarget::Rev(rev("refs/heads/-rf")),
            ..CheckoutOptions::new(rev("HEAD"))
        });
    }
    for c in &cases {
        let res = run(b.checkout(&s.repo, c, &o()));
        assert_eq!(code(&res), "InvalidArgument", "{c:?}");
    }
    assert!(s.calls().is_empty());
}

#[test]
fn maps_a_blocked_checkout_to_would_overwrite() {
    let s = FakeStack::new();
    s.spawner
        .on(["checkout"])
        .stderr(
            "error: Your local changes to the following files would be overwritten by checkout:\n\ta\nPlease commit your changes or stash them before you switch branches.\nAborting\n",
        )
        .exit(1);
    let res =
        run(s
            .engine
            .branch
            .checkout(&s.repo, &CheckoutOptions::new(r("refs/heads/x")), &o()));
    assert_eq!(code(&res), "WouldOverwrite");
}

#[test]
fn sets_and_unsets_the_upstream_unsetting_a_missing_upstream_is_a_no_op() {
    let s = FakeStack::new();
    s.spawner.on(["branch"]).exit(0).times(2);
    s.spawner
        .on(["branch"])
        .stderr("fatal: branch 'x' has no upstream information\n")
        .exit(128);
    s.spawner
        .on(["branch"])
        .stderr("fatal: something else\n")
        .exit(128);
    let b = &s.engine.branch;
    let up = |branch: &str, upstream: Option<&str>| UpstreamOptions {
        branch: r(branch),
        upstream: upstream.map(r),
    };
    let _ = run(b.set_upstream(
        &s.repo,
        &up("refs/heads/x", Some("refs/remotes/origin/x")),
        &o(),
    ));
    let _ = run(b.set_upstream(&s.repo, &up("refs/heads/x", None), &o()));
    let again = run(b.set_upstream(&s.repo, &up("refs/heads/x", None), &o()));
    let other = run(b.set_upstream(&s.repo, &up("refs/heads/x", None), &o()));
    assert_eq!(
        s.argvs()[..2].to_vec(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "branch",
                "--set-upstream-to=refs/remotes/origin/x",
                "--end-of-options",
                "x",
            ]),
            argv(&[
                "--literal-pathspecs",
                "branch",
                "--unset-upstream",
                "--end-of-options",
                "x"
            ]),
        ]
    );
    assert!(again.is_ok());
    assert_eq!(code(&other), "GitFailed");
    let bad = run(b.set_upstream(&s.repo, &up("refs/tags/x", None), &o()));
    assert_eq!(code(&bad), "InvalidArgument");
    s.spawner
        .on(["branch"])
        .stderr(
            "fatal: the requested upstream branch 'refs/remotes/origin/none' does not exist\nhint: \nhint: If you are planning on basing your work on an upstream\n",
        )
        .exit(128);
    let missing = run(b.set_upstream(
        &s.repo,
        &up("refs/heads/x", Some("refs/remotes/origin/none")),
        &o(),
    ));
    assert_eq!(code_reason(&missing), "NotFound:upstreamMissing");
}

// TagCli

#[test]
fn creates_lightweight_tags_without_stdin_and_annotated_ones_through_stdin() {
    let s = FakeStack::new();
    s.spawner.on(["tag"]).exit(0).times(2);
    s.spawner
        .on(["for-each-ref"])
        .stdout(s.ref_record("refs/tags/v1", &oid_a(), "commit", ""))
        .times(2);
    let _ = run(s.engine.tag.create(
        &s.repo,
        &TagCreateOptions {
            target: Some(rev("HEAD~1")),
            force: true,
            ..tag("refs/tags/v1")
        },
        &o(),
    ));
    let _ = run(s.engine.tag.create(
        &s.repo,
        &TagCreateOptions {
            message: Some("# release\n".to_owned()),
            sign: SignMode::NoSign,
            ..tag("refs/tags/v1")
        },
        &o(),
    ));
    let tags: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|a| a.get(1).is_some_and(|x| x == "tag"))
        .collect();
    assert_eq!(
        tags,
        vec![
            argv(&[
                "--literal-pathspecs",
                "tag",
                "-f",
                "--end-of-options",
                "v1",
                "HEAD~1"
            ]),
            argv(&[
                "--literal-pathspecs",
                "tag",
                "-a",
                "--no-sign",
                "--cleanup=whitespace",
                "-F",
                "-",
                "--end-of-options",
                "v1",
            ]),
        ]
    );
    assert_eq!(s.stdin_of(2), "# release\n");
}

#[test]
fn signs_with_s_an_empty_message_when_none_is_given() {
    let s = FakeStack::new();
    s.spawner.on(["tag"]).exit(0);
    s.spawner
        .on(["for-each-ref"])
        .stdout(s.ref_record("refs/tags/s", &oid_a(), "tag", ""));
    let res = run(s.engine.tag.create(
        &s.repo,
        &TagCreateOptions {
            sign: SignMode::Sign,
            ..tag("refs/tags/s")
        },
        &o(),
    ));
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "tag",
            "-s",
            "--cleanup=whitespace",
            "-F",
            "-",
            "--end-of-options",
            "s",
        ])
    );
    assert_eq!(s.stdin_of(0), "");
}

#[test]
fn uses_tag_gpg_sign_with_sign_default_and_maps_signing_failures_to_auth_failed() {
    let s = FakeStack::new();
    s.spawner
        .on(["tag"])
        .stderr("error: gpg failed to sign the data\nerror: unable to sign the tag\n")
        .exit(128);
    let res = run(s.engine.tag.create(
        &s.repo,
        &TagCreateOptions {
            message: Some("m".to_owned()),
            ..tag("refs/tags/s")
        },
        &o(),
    ));
    assert_eq!(
        s.argvs()[0][2..4].to_vec(),
        argv(&["-a", "--cleanup=whitespace"])
    );
    assert_eq!(code(&res), "AuthFailed");
}

#[test]
fn maps_existing_and_missing_tags_refuses_nul_and_other_namespaces() {
    let s = FakeStack::new();
    s.spawner
        .on(["tag"])
        .stderr("fatal: tag 'v1' already exists\n")
        .exit(128);
    s.spawner
        .on(["tag"])
        .stderr("error: tag 'v9' not found.\n")
        .exit(1);
    s.spawner.on(["tag"]).exit(0);
    let exists = run(s.engine.tag.create(&s.repo, &tag("refs/tags/v1"), &o()));
    let missing = run(s.engine.tag.delete(&s.repo, &r("refs/tags/v9"), &o()));
    let ok = run(s.engine.tag.delete(&s.repo, &r("refs/tags/v2"), &o()));
    assert_eq!(
        [code(&exists), code(&missing), code(&ok)],
        ["PreconditionFailed", "NotFound", "ok"]
    );
    assert_eq!(
        s.argvs()[2],
        argv(&["--literal-pathspecs", "tag", "-d", "--end-of-options", "v2"])
    );
    let nul = run(s.engine.tag.create(
        &s.repo,
        &TagCreateOptions {
            message: Some("a\0b".to_owned()),
            ..tag("refs/tags/x")
        },
        &o(),
    ));
    assert_eq!(code(&nul), "InvalidArgument");
    let ns = run(s.engine.tag.delete(&s.repo, &r("refs/heads/x"), &o()));
    assert_eq!(code(&ns), "InvalidArgument");
}
