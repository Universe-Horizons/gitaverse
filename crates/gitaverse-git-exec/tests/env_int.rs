//! Port of `command/env.int.test.ts`: the inherited environment allowlist against real git
//! (ADR-0002 amendment 2026-10-21). The "ssh" and "gpg" programs are local shell scripts that
//! record what they see; nothing connects to a network. POSIX only, as in TypeScript.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::{IntStack, Repo, int_stack, locator_for};
use gitaverse_git_exec::{EnvPolicy, GitCommandBuilder, RunOptions};
use gitaverse_kernel::CallOptions;
use gitaverse_test_support::git_env::IsolatedGitEnv;

const LEAK_VALUE: &str = "fake-leak-value-not-allowlisted";

struct Fixture<'e> {
    stack: IntStack,
    repo: Repo<'e>,
    tools: PathBuf,
    gnupg_home: PathBuf,
}

fn script(tools: &Path, name: &str, body: &str) {
    let path = tools.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn fixture(env: &IsolatedGitEnv) -> Fixture<'_> {
    let tools = env.home().join("tools");
    let gnupg_home = env.home().join("custom gnupg home");
    std::fs::create_dir_all(&tools).unwrap();
    std::fs::create_dir_all(&gnupg_home).unwrap();
    std::fs::set_permissions(&gnupg_home, std::fs::Permissions::from_mode(0o700)).unwrap();
    let t = tools.to_string_lossy().into_owned();
    // Fake ssh: records its environment, then fails like an unreachable host.
    script(
        &tools,
        "fake-ssh",
        &format!("env > '{t}/ssh-env.txt'\necho \"fake-ssh: no network in tests\" >&2\nexit 255\n"),
    );
    // Fake gpg: records GNUPGHOME and produces a placeholder detached signature.
    script(
        &tools,
        "fake-gpg",
        &[
            format!("printf '%s\\n' \"${{GNUPGHOME-<unset>}}\" > '{t}/gpg-home.txt'"),
            "cat > /dev/null".to_owned(),
            "printf '\\n[GNUPG:] SIG_CREATED D 1 8 00 0 FAKEFPR\\n' >&2".to_owned(),
            "printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nZmFrZQ==\\n-----END PGP SIGNATURE-----\\n'"
                .to_owned(),
            String::new(),
        ]
        .join("\n"),
    );
    let gnupg = gnupg_home.to_string_lossy().into_owned();
    let ssh = tools.join("fake-ssh").to_string_lossy().into_owned();
    let trace = tools
        .join("trace-without-opt-in.log")
        .to_string_lossy()
        .into_owned();
    let stack = int_stack(
        env,
        &[
            ("GNUPGHOME", &gnupg),
            ("GIT_SSH_COMMAND", &ssh),
            ("GITAVERSE_LEAK_CHECK", LEAK_VALUE),
            ("GIT_SSL_NO_VERIFY", "1"),
            ("GIT_TRACE", &trace),
            ("EDITOR", LEAK_VALUE),
        ],
    );
    let mut repo = Repo::new(env);
    repo.commit("base", &[("f.txt", b"1\n")]);
    Fixture {
        stack,
        repo,
        tools,
        gnupg_home,
    }
}

fn git(f: &Fixture<'_>) -> GitCommandBuilder {
    GitCommandBuilder::new(Some(&f.repo.info("fixture")), &f.stack.installation)
}

#[test]
#[ignore = "real-git"]
fn git_ssh_command_reaches_git_only_allowlisted_variables_reach_its_children() {
    let env = IsolatedGitEnv::new();
    let f = fixture(&env);
    let e = smol::block_on(
        f.stack.executor.run(
            &git(&f)
                .sub("ls-remote")
                .arg("ssh://example.invalid/fake/repo.git")
                .build(),
            RunOptions::default(),
            &CallOptions::default(),
        ),
    )
    .unwrap_err();
    assert!(
        serde_json::to_string(e.details())
            .unwrap()
            .contains("fake-ssh: no network in tests")
    );
    let seen = std::fs::read_to_string(f.tools.join("ssh-env.txt")).unwrap();
    let vars: BTreeMap<&str, &str> = seen.lines().filter_map(|l| l.split_once('=')).collect();
    assert_eq!(
        vars.get("GNUPGHOME").copied(),
        Some(f.gnupg_home.to_str().unwrap())
    );
    assert_eq!(vars.get("GIT_TERMINAL_PROMPT").copied(), Some("0"));
    assert_eq!(vars.get("LC_ALL").copied(), Some("C"));
    assert!(!seen.contains(LEAK_VALUE));
    for k in [
        "GITAVERSE_LEAK_CHECK",
        "GIT_SSL_NO_VERIFY",
        "GIT_TRACE",
        "EDITOR",
    ] {
        assert!(!vars.contains_key(k), "{k}");
    }
    assert!(!f.tools.join("trace-without-opt-in.log").exists());
}

#[test]
#[ignore = "real-git"]
fn gnupghome_reaches_the_signing_program_git_runs_for_commit_gpgsign() {
    let env = IsolatedGitEnv::new();
    let f = fixture(&env);
    let gpg = f.tools.join("fake-gpg").to_string_lossy().into_owned();
    f.repo.git(&["config", "gpg.program", &gpg]);
    f.repo.git(&["config", "commit.gpgsign", "true"]);
    f.repo.write("f.txt", "2\n");
    f.repo.git(&["add", "f.txt"]);
    smol::block_on(f.stack.executor.run(
        &git(&f).sub("commit").opt("-m", "signed").build(),
        RunOptions::default(),
        &CallOptions::default(),
    ))
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.tools.join("gpg-home.txt"))
            .unwrap()
            .trim(),
        f.gnupg_home.to_str().unwrap()
    );
    let head = smol::block_on(
        f.stack.executor.run(
            &git(&f)
                .sub("cat-file")
                .flag("-p")
                .arg("HEAD")
                .read_only()
                .build(),
            RunOptions::default(),
            &CallOptions::default(),
        ),
    )
    .unwrap();
    assert!(String::from_utf8_lossy(&head.stdout).contains("gpgsig -----BEGIN PGP SIGNATURE-----"));
}

#[test]
#[ignore = "real-git"]
fn git_trace_reaches_git_only_with_the_opt_in_with_git_trace_redact_pinned() {
    let env = IsolatedGitEnv::new();
    let f = fixture(&env);
    let trace_file = f.tools.join("trace-with-opt-in.log");
    let mut vars = env.env().clone();
    vars.insert(
        "GIT_TRACE".to_owned(),
        trace_file.to_string_lossy().into_owned(),
    );
    vars.insert("GIT_TRACE_REDACT".to_owned(), "0".to_owned());
    let locator = locator_for(
        vars,
        EnvPolicy {
            inherit_trace: true,
        },
    );
    let executable = f
        .stack
        .installation
        .executable
        .to_string_lossy()
        .into_owned();
    let inst = smol::block_on(locator.locate(Some(&executable), &CallOptions::default())).unwrap();
    let cmd = GitCommandBuilder::new(Some(&f.repo.info("fixture")), &inst)
        .sub("status")
        .read_only()
        .build();
    assert_eq!(cmd.env["GIT_TRACE_REDACT"], "1");
    smol::block_on(
        f.stack
            .executor
            .run(&cmd, RunOptions::default(), &CallOptions::default()),
    )
    .unwrap();
    assert!(
        std::fs::read_to_string(&trace_file)
            .unwrap()
            .contains("trace: built-in: git status")
    );
}
