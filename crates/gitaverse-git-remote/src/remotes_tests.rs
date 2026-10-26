//! Port of `remote/remotes.test.ts`.

use gitaverse_kernel::{CallOptions, ErrorCode, REDACTED};
use gitaverse_ports::{Remote, RemoteAddOptions, RemoteSetUrlOptions};

use crate::fixtures::{expect_err, fake_stack, o, reason, run, unwrap};
use crate::remotes::{REMOTE_RULES, parse_remote_config};

fn config_out(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}\n{v}\0")).collect()
}

fn origin_config() -> String {
    config_out(&[
        ("remote.origin.url", "https://example.com/team/repo.git"),
        ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
    ])
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn add_opts(name: &str, url: &str) -> RemoteAddOptions {
    RemoteAddOptions {
        name: name.to_owned(),
        url: url.to_owned(),
        no_tags: false,
    }
}

#[test]
fn the_refinement_patterns_compile() {
    assert!(REMOTE_RULES.iter().all(|r| r.pattern.is_some()));
}

// parseRemoteConfig

#[test]
fn groups_keys_by_remote_in_first_appearance_order_dotted_names_push_urls_refspecs() {
    let remotes = parse_remote_config(
        config_out(&[
            ("remote.origin.url", "git@example.com:team/repo.git"),
            ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
            ("remote.my.fork.url", "/srv/fork.git"),
            ("remote.my.fork.pushurl", "/srv/push-a.git"),
            ("remote.my.fork.pushurl", "/srv/push-b.git"),
            ("remote.origin.fetch", "+refs/tags/*:refs/tags/*"),
            ("remote.origin.URL", "ignored-second-url"),
            (
                "remote.push-only.pushurl",
                "https://u:p4ss@example.com/x.git",
            ),
            ("remote.settings-only.prune", "true"),
            ("remote.noval", ""),
            ("other.key", "x"),
        ])
        .as_bytes(),
    );
    assert_eq!(
        remotes,
        [
            Remote {
                name: "origin".to_owned(),
                fetch_url: Some("git@example.com:team/repo.git".to_owned()),
                push_urls: Vec::new(),
                fetch_refspecs: strings(&[
                    "+refs/heads/*:refs/remotes/origin/*",
                    "+refs/tags/*:refs/tags/*"
                ]),
                credentials_in_url: false,
            },
            Remote {
                name: "my.fork".to_owned(),
                fetch_url: Some("/srv/fork.git".to_owned()),
                push_urls: strings(&["/srv/push-a.git", "/srv/push-b.git"]),
                fetch_refspecs: Vec::new(),
                credentials_in_url: false,
            },
            Remote {
                name: "push-only".to_owned(),
                fetch_url: None,
                push_urls: vec![format!("https://u:{REDACTED}@example.com/x.git")],
                fetch_refspecs: Vec::new(),
                credentials_in_url: true,
            },
        ]
    );
}

#[test]
fn flags_and_redacts_credentials_in_the_fetch_url() {
    let remotes = parse_remote_config(
        config_out(&[("remote.o.url", "https://bot:t0k3n@h/r.git")]).as_bytes(),
    );
    let r = remotes.first().expect("one remote");
    assert_eq!(
        r.fetch_url.as_deref(),
        Some(format!("https://bot:{REDACTED}@h/r.git").as_str())
    );
    assert!(r.credentials_in_url);
    assert!(!serde_json::to_string(r).expect("JSON").contains("t0k3n"));
}

#[test]
fn handles_empty_output_and_a_record_without_a_newline() {
    assert!(parse_remote_config(b"").is_empty());
    assert_eq!(
        parse_remote_config(b"remote.x.url\0"),
        [Remote {
            name: "x".to_owned(),
            fetch_url: Some(String::new()),
            push_urls: Vec::new(),
            fetch_refspecs: Vec::new(),
            credentials_in_url: false,
        }]
    );
}

// RemotesCli

#[test]
fn list_reads_remote_config_read_only_and_maps_exit_1_to_no_remotes() {
    let s = fake_stack();
    s.spawner.on(["config"]).stdout(origin_config());
    s.spawner.on(["config"]).exit(1);
    let first = unwrap(run(s.remote.list(&s.repo, &o())));
    assert_eq!(
        first.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["origin"]
    );
    assert!(unwrap(run(s.remote.list(&s.repo, &o()))).is_empty());
    assert_eq!(
        s.argvs()[0],
        strings(&[
            "--literal-pathspecs",
            "config",
            "-z",
            "--get-regexp",
            "--end-of-options",
            "^remote\\."
        ])
    );
    assert_eq!(
        s.env_of(0).get("GIT_OPTIONAL_LOCKS").map(String::as_str),
        Some("0")
    );
}

#[test]
fn add_validates_runs_remote_add_with_no_tags_and_returns_the_new_remote() {
    let s = fake_stack();
    s.spawner.on(["remote", "add"]).exit(0);
    s.spawner.on(["config"]).stdout(origin_config());
    let r = unwrap(run(s.remote.add(
        &s.repo,
        &RemoteAddOptions {
            no_tags: true,
            ..add_opts("origin", "https://example.com/team/repo.git")
        },
        &o(),
    )));
    assert_eq!(r.name, "origin");
    assert_eq!(
        s.argvs()[0],
        strings(&[
            "--literal-pathspecs",
            "remote",
            "add",
            "--no-tags",
            "--end-of-options",
            "origin",
            "https://example.com/team/repo.git"
        ])
    );
}

#[test]
fn add_refuses_invalid_names_and_urls_without_running_git() {
    let s = fake_stack();
    for opts in [
        add_opts("-x", "/r.git"),
        add_opts("o", "ext::sh -c id"),
        add_opts("o", "https://u:p@h/r.git"),
    ] {
        expect_err(
            run(s.remote.add(&s.repo, &opts, &o())),
            ErrorCode::InvalidArgument,
        );
    }
    assert_eq!(s.calls_len(), 0);
}

#[test]
fn add_an_existing_remote_is_precondition_failed_already_exists() {
    let s = fake_stack();
    s.spawner
        .on(["remote", "add"])
        .stderr("error: remote origin already exists.\n")
        .exit(3);
    let e = expect_err(
        run(s.remote.add(&s.repo, &add_opts("origin", "/r.git"), &o())),
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(reason(&e).as_deref(), Some("alreadyExists"));
}

#[test]
fn remove_runs_remote_remove_a_missing_remote_is_not_found() {
    let s = fake_stack();
    s.spawner.on(["remote", "remove"]).exit(0);
    s.spawner
        .on(["remote", "remove"])
        .stderr("error: No such remote: 'gone'\n")
        .exit(2);
    unwrap(run(s.remote.remove(&s.repo, "origin", &o())));
    expect_err(
        run(s.remote.remove(&s.repo, "gone", &o())),
        ErrorCode::NotFound,
    );
    assert_eq!(
        s.argvs()[0],
        strings(&[
            "--literal-pathspecs",
            "remote",
            "remove",
            "--end-of-options",
            "origin"
        ])
    );
    expect_err(
        run(s.remote.remove(&s.repo, "bad name", &o())),
        ErrorCode::InvalidArgument,
    );
}

#[test]
fn rename_runs_remote_rename_and_reads_the_renamed_remote_back() {
    let s = fake_stack();
    s.spawner.on(["remote", "rename"]).exit(0);
    s.spawner
        .on(["config"])
        .stdout(config_out(&[("remote.upstream.url", "/r.git")]));
    let r = unwrap(run(s.remote.rename(&s.repo, "origin", "upstream", &o())));
    assert_eq!(r.name, "upstream");
    assert_eq!(r.fetch_url.as_deref(), Some("/r.git"));
    assert_eq!(
        s.argvs()[0],
        strings(&[
            "--literal-pathspecs",
            "remote",
            "rename",
            "--no-progress",
            "--end-of-options",
            "origin",
            "upstream"
        ])
    );
    expect_err(
        run(s.remote.rename(&s.repo, "origin", "a..b", &o())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        run(s.remote.rename(&s.repo, "", "x", &o())),
        ErrorCode::InvalidArgument,
    );
}

#[test]
fn set_url_fetch_and_push_urls_not_found_when_the_remote_vanished_meanwhile() {
    let s = fake_stack();
    s.spawner.on(["remote", "set-url"]).exit(0).times(2);
    s.spawner
        .on(["config"])
        .stdout(config_out(&[("remote.origin.url", "/new.git")]));
    s.spawner.on(["config"]).exit(1);
    let plain = RemoteSetUrlOptions::default();
    assert_eq!(
        unwrap(run(s.remote.set_url(
            &s.repo,
            "origin",
            "/new.git",
            &plain,
            &o()
        )))
        .fetch_url,
        Some("/new.git".to_owned())
    );
    expect_err(
        run(s.remote.set_url(
            &s.repo,
            "origin",
            "/push.git",
            &RemoteSetUrlOptions { push: true },
            &o(),
        )),
        ErrorCode::NotFound,
    );
    assert_eq!(
        s.argvs()[0],
        strings(&[
            "--literal-pathspecs",
            "remote",
            "set-url",
            "--end-of-options",
            "origin",
            "/new.git"
        ])
    );
    assert_eq!(
        s.argvs()[2],
        strings(&[
            "--literal-pathspecs",
            "remote",
            "set-url",
            "--push",
            "--end-of-options",
            "origin",
            "/push.git"
        ])
    );
    expect_err(
        run(s.remote.set_url(&s.repo, "x y", "/a", &plain, &o())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        run(s.remote.set_url(&s.repo, "origin", "fd::3", &plain, &o())),
        ErrorCode::InvalidArgument,
    );
}

#[test]
fn local_commands_are_not_killed_by_an_abort_once_running_and_refuse_a_pre_aborted_call() {
    let s = fake_stack();
    let opts = CallOptions::default();
    opts.cancel.cancel();
    expect_err(run(s.remote.list(&s.repo, &opts)), ErrorCode::Cancelled);
    expect_err(
        run(s.remote.remove(&s.repo, "origin", &opts)),
        ErrorCode::Cancelled,
    );
    assert_eq!(s.calls_len(), 0);
}

#[test]
fn propagates_config_failures_of_add_list() {
    let s = fake_stack();
    s.spawner.on(["remote", "add"]).exit(0);
    s.spawner
        .on(["config"])
        .stderr("fatal: bad config line 1\n")
        .exit(128);
    expect_err(
        run(s.remote.add(&s.repo, &add_opts("o", "/r.git"), &o())),
        ErrorCode::GitFailed,
    );
}
