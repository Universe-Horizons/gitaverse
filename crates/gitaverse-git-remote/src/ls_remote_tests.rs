//! Port of `remote/ls-remote.test.ts` (which also covers `lfs.ts`).

use std::time::Duration;

use futures_lite::future::poll_once;
use gitaverse_kernel::{BoxFuture, ErrorCode, Result};
use gitaverse_ports::{
    LfsStatus, LsRemoteOptions, LsRemoteResult, NetworkOptions, RemoteRef, StallTimeout,
};
use gitaverse_testing::FileSystemOp;

use crate::fixtures::{
    FakeStack, StackOptions, expect_err, fake_stack, fake_stack_with, o, oid_a, oid_b, oid_c,
    reason, run, unwrap,
};
use crate::lfs::lfs_patterns;
use crate::parse_ls_remote;

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn ls(s: &FakeStack, repo: bool, target: &str, opts: &LsRemoteOptions) -> Result<LsRemoteResult> {
    run(s.remote.ls_remote(
        repo.then_some(&s.repo),
        target,
        opts,
        &NetworkOptions::default(),
        &o(),
    ))
}

fn rref(name: &str, oid: &gitaverse_domain::Oid) -> RemoteRef {
    RemoteRef {
        name: name.to_owned(),
        oid: oid.clone(),
        peeled: None,
        symref: None,
    }
}

// parseLsRemote

#[test]
fn parses_refs_symrefs_and_peeled_tags_crlf_tolerated() {
    let out = [
        "ref: refs/heads/main\tHEAD".to_owned(),
        format!("{}\tHEAD", oid_a()),
        format!("{}\trefs/heads/main", oid_a()),
        format!("{}\trefs/tags/v1\r", oid_b()),
        format!("{}\trefs/tags/v1^{{}}", oid_c()),
        format!("{}\trefs/heads/ünï", oid_b()),
        String::new(),
    ]
    .join("\n");
    assert_eq!(
        unwrap(parse_ls_remote(out.as_bytes())),
        LsRemoteResult {
            head: Some("refs/heads/main".to_owned()),
            refs: vec![
                RemoteRef {
                    symref: Some("refs/heads/main".to_owned()),
                    ..rref("HEAD", &oid_a())
                },
                rref("refs/heads/main", &oid_a()),
                RemoteRef {
                    peeled: Some(oid_c()),
                    ..rref("refs/tags/v1", &oid_b())
                },
                rref("refs/heads/ünï", &oid_b()),
            ],
        }
    );
}

#[test]
fn empty_output_no_refs_no_head() {
    assert_eq!(
        unwrap(parse_ls_remote(b"")),
        LsRemoteResult {
            refs: Vec::new(),
            head: None
        }
    );
}

#[test]
fn malformed_lines_are_parse_error() {
    for bad in [
        "no-tab".to_owned(),
        format!("{}\t", oid_a()),
        "\tname".to_owned(),
        "zz\trefs/heads/x".to_owned(),
        format!("{}\trefs/tags/x^{{}}", oid_a()),
    ] {
        expect_err(
            parse_ls_remote(format!("{bad}\n").as_bytes()),
            ErrorCode::ParseError,
        );
    }
}

// lsRemote

#[test]
fn argv_for_a_remote_name_with_heads_tags_and_patterns() {
    let s = fake_stack();
    s.spawner
        .on(["ls-remote"])
        .stdout(format!("{}\trefs/heads/main\n", oid_a()));
    let r = unwrap(ls(
        &s,
        true,
        "origin",
        &LsRemoteOptions {
            heads: true,
            tags: true,
            patterns: strings(&["main", "refs/tags/v*"]),
        },
    ));
    assert_eq!(r.refs.len(), 1);
    assert_eq!(
        s.argvs()[0],
        strings(&[
            "--literal-pathspecs",
            "ls-remote",
            "--symref",
            "--heads",
            "--tags",
            "--end-of-options",
            "origin",
            "main",
            "refs/tags/v*"
        ])
    );
}

#[test]
fn a_url_works_without_a_repository_a_name_needs_one() {
    let s = fake_stack();
    s.spawner.on(["ls-remote"]).stdout("");
    unwrap(ls(
        &s,
        false,
        "https://example.com/r.git",
        &LsRemoteOptions::default(),
    ));
    assert_eq!(s.cwd_of(0), None);
    expect_err(
        ls(&s, false, "origin", &LsRemoteOptions::default()),
        ErrorCode::InvalidArgument,
    );
}

#[test]
fn refuses_bad_targets_and_patterns() {
    let s = fake_stack();
    expect_err(
        ls(&s, true, "-x", &LsRemoteOptions::default()),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        ls(&s, true, "ext::sh", &LsRemoteOptions::default()),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        ls(
            &s,
            true,
            "origin",
            &LsRemoteOptions {
                patterns: strings(&["-p"]),
                ..LsRemoteOptions::default()
            },
        ),
        ErrorCode::InvalidArgument,
    );
    assert_eq!(s.calls_len(), 0);
}

#[test]
fn classifies_failures_and_reports_parse_errors() {
    let s = fake_stack();
    s.spawner
        .on(["ls-remote"])
        .stderr("fatal: 'nope' does not appear to be a git repository\n")
        .exit(128);
    s.spawner.on(["ls-remote"]).stdout("garbage\n");
    expect_err(
        ls(&s, true, "nope", &LsRemoteOptions::default()),
        ErrorCode::NotFound,
    );
    expect_err(
        ls(&s, true, "origin", &LsRemoteOptions::default()),
        ErrorCode::ParseError,
    );
}

#[test]
fn is_killed_by_the_watchdog_when_the_remote_hangs() {
    let s = fake_stack_with(StackOptions::deps(|d| {
        d.stall_timeout = StallTimeout::After(Duration::from_millis(50));
    }));
    s.spawner.on(["ls-remote"]).hang();
    let ls_opts = LsRemoteOptions::default();
    let network = NetworkOptions::default();
    let opts = o();
    let mut pending: BoxFuture<'_, Result<LsRemoteResult>> =
        s.remote
            .ls_remote(Some(&s.repo), "origin", &ls_opts, &network, &opts);
    for _ in 0..20 {
        assert!(run(poll_once(&mut pending)).is_none());
    }
    s.clock.advance(Duration::from_millis(50));
    let e = expect_err(run(pending), ErrorCode::Timeout);
    assert_eq!(reason(&e).as_deref(), Some("networkStalled"));
}

// lfsPatterns

#[test]
fn extracts_filter_lfs_patterns_quoted_crlf_comments_macros() {
    let attrs = [
        "# comment",
        "*.psd filter=lfs diff=lfs merge=lfs -text",
        "\"my files/*.bin\" filter=lfs",
        "*.txt text",
        "[attr]binary -diff -merge -text",
        "nofilter",
        "\"unterminated filter=lfs",
        "*.zip\tfilter=lfs\r",
        "",
    ]
    .join("\n");
    assert_eq!(
        lfs_patterns(&attrs),
        strings(&["*.psd", "my files/*.bin", "*.zip"])
    );
    assert!(lfs_patterns("").is_empty());
    assert!(lfs_patterns("*.a -filter=lfs\n*.b filter=lfsx\n").is_empty());
}

// lfsStatus

fn lfs(s: &FakeStack) -> Result<LfsStatus> {
    run(s.remote.lfs_status(&s.repo, &o()))
}

#[test]
fn worktree_installed_from_config_patterns_from_the_root_gitattributes() {
    let s = fake_stack();
    s.spawner
        .on(["config"])
        .stdout("filter.lfs.process\ngit-lfs filter-process\0");
    s.fs.seed([(
        "/work/my repo/.gitattributes",
        "*.psd filter=lfs diff=lfs merge=lfs -text\n",
    )]);
    assert_eq!(
        unwrap(lfs(&s)),
        LfsStatus {
            installed: true,
            tracked: true,
            patterns: strings(&["*.psd"])
        }
    );
    assert_eq!(
        s.argvs()[0],
        strings(&[
            "--literal-pathspecs",
            "config",
            "-z",
            "--get-regexp",
            "--end-of-options",
            "^filter\\.lfs\\.(process|smudge)$"
        ])
    );
}

#[test]
fn not_installed_and_no_gitattributes() {
    let s = fake_stack();
    s.spawner.on(["config"]).exit(1);
    assert_eq!(unwrap(lfs(&s)), LfsStatus::default());
}

#[test]
fn bare_repository_reads_head_gitattributes_missing_none() {
    let s = fake_stack_with(StackOptions {
        bare: true,
        ..StackOptions::default()
    });
    s.spawner.on(["config"]).exit(1).times(2);
    s.spawner.on(["cat-file"]).stdout("*.bin filter=lfs\n");
    s.spawner
        .on(["cat-file"])
        .stderr("fatal: path '.gitattributes' does not exist in 'HEAD'\n")
        .exit(128);
    assert_eq!(unwrap(lfs(&s)).patterns, strings(&["*.bin"]));
    assert!(!unwrap(lfs(&s)).tracked);
    assert_eq!(
        s.argvs()[1],
        strings(&[
            "--literal-pathspecs",
            "cat-file",
            "-p",
            "--end-of-options",
            "HEAD:.gitattributes"
        ])
    );
}

#[test]
fn propagates_config_read_and_cat_file_failures() {
    let s = fake_stack();
    s.spawner
        .on(["config"])
        .stderr("fatal: bad config\n")
        .exit(128);
    expect_err(lfs(&s), ErrorCode::GitFailed);
    s.spawner.on(["config"]).exit(1);
    s.fs.seed([("/work/my repo/.gitattributes", "x")]);
    s.fs.fail_next(FileSystemOp::ReadText, ErrorCode::Io);
    expect_err(lfs(&s), ErrorCode::Io);
    let b = fake_stack_with(StackOptions {
        bare: true,
        ..StackOptions::default()
    });
    b.spawner.on(["config"]).exit(1);
    b.spawner
        .on(["cat-file"])
        .stderr("fatal: not a git repository\n")
        .exit(129);
    expect_err(lfs(&b), ErrorCode::NotARepository);
}
