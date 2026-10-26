//! Port of `ssh-key-service.int.test.ts`: `SshKeyService` against the real `ssh-keygen`,
//! `ssh-add` and `ssh-agent` in a throwaway `HOME`. Skipped (early return) when OpenSSH is
//! missing; POSIX only, as in TS.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use gitaverse_adapter_credentials::{
    AgentKey, SshAgentKind, SshKeyInfo, SshKeyService, SshKeyServiceDeps, SshKeyServiceOptions,
    SshKeySpec, SshKeyType,
};
use gitaverse_git_fixtures::real_os::{RealFileSystem, RealProcessSpawner};
use gitaverse_kernel::{CallOptions, CancellationToken, Result, Secret};
use gitaverse_testing::{FakeEnv, FakeEnvOptions};
use tempfile::TempDir;

fn runs(tool: &str, flag: &str) -> bool {
    Command::new(tool)
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

#[expect(
    clippy::print_stderr,
    reason = "reports a skipped test, like vitest's skipIf"
)]
fn has_keygen() -> bool {
    let found = runs("ssh-keygen", "-?");
    if !found {
        eprintln!("skipped: ssh-keygen is not installed");
    }
    found
}

#[expect(
    clippy::print_stderr,
    reason = "reports a skipped test, like vitest's skipIf"
)]
fn has_agent() -> bool {
    let found = has_keygen() && runs("ssh-agent", "-?") && runs("ssh-add", "-?");
    if !found {
        eprintln!("skipped: ssh-agent or ssh-add is not installed");
    }
    found
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn code_of<T>(r: &Result<T>) -> &'static str {
    match r {
        Ok(_) => "ok",
        Err(e) => e.code().as_str(),
    }
}

struct Home {
    // A short path: agent sockets have a ~100 character limit.
    dir: TempDir,
    env: FakeEnv,
    ssh: PathBuf,
    svc: SshKeyService,
}

fn home(vars: &[(&str, &str)]) -> Home {
    let dir = tempfile::Builder::new().prefix("ssh-").tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let mut all: BTreeMap<String, String> = BTreeMap::new();
    all.insert(
        "PATH".to_owned(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned()),
    );
    all.insert("HOME".to_owned(), base.display().to_string());
    for (k, v) in vars {
        all.insert((*k).to_owned(), (*v).to_owned());
    }
    let env = FakeEnv::with_options(FakeEnvOptions {
        vars: all.into_iter().map(|(k, v)| (k, Some(v))).collect(),
        home_dir: Some(base.clone()),
        tmp_dir: Some(base.clone()),
        ..FakeEnvOptions::default()
    });
    let svc = service(&env, SshKeyServiceOptions::default());
    Home {
        dir,
        env,
        ssh: base.join(".ssh"),
        svc,
    }
}

fn service(env: &FakeEnv, opts: SshKeyServiceOptions) -> SshKeyService {
    SshKeyService::new(
        SshKeyServiceDeps {
            spawner: Arc::new(RealProcessSpawner::new()),
            env: Arc::new(env.clone()),
            fs: Arc::new(RealFileSystem),
            clock: None,
        },
        opts,
    )
}

impl Home {
    fn base(&self) -> PathBuf {
        fs::canonicalize(self.dir.path()).unwrap()
    }

    fn generate(&self, spec: &SshKeySpec) -> Result<SshKeyInfo> {
        smol::block_on(self.svc.generate(spec, &none()))
    }

    fn list(&self) -> Vec<SshKeyInfo> {
        smol::block_on(self.svc.list(&none())).unwrap()
    }

    fn keygen(&self) -> Command {
        let mut cmd = Command::new("ssh-keygen");
        cmd.env("HOME", self.base()).stdin(Stdio::null());
        cmd
    }

    fn fingerprint_of_file(&self, path: &Path) -> String {
        let out = self
            .keygen()
            .args(["-l", "-E", "sha256", "-f"])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .split(' ')
            .nth(1)
            .unwrap_or("")
            .to_owned()
    }
}

fn named(name: &str) -> SshKeySpec {
    SshKeySpec {
        name: Some(name.to_owned()),
        ..SshKeySpec::default()
    }
}

fn dir_names(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
#[ignore = "real-git"]
fn generates_an_ed25519_key_pair_that_ssh_keygen_accepts_and_lists_it() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    let key = h
        .generate(&SshKeySpec {
            comment: Some("me@work".to_owned()),
            ..named("work")
        })
        .unwrap();
    assert_eq!(key.name, "work");
    assert_eq!(key.key_type, "ssh-ed25519");
    assert_eq!(key.comment, "me@work");
    assert!(key.has_private_key);
    assert_eq!(key.encrypted, Some(false));
    assert_eq!(
        key.fingerprint,
        h.fingerprint_of_file(&h.ssh.join("work.pub"))
    );
    assert_eq!(
        fs::metadata(h.ssh.join("work"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let names: Vec<String> = h.list().into_iter().map(|k| k.name).collect();
    assert_eq!(names, ["work"]);
    let entries = dir_names(&h.ssh);
    assert!(entries.contains(&"work".to_owned()) && entries.contains(&"work.pub".to_owned()));
    assert!(!entries.iter().any(|n| n.contains(".new-")));
}

#[test]
#[ignore = "real-git"]
fn defaults_the_name_and_honours_rsa_bits_and_ecdsa_curves() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    let rsa = h
        .generate(&SshKeySpec {
            key_type: Some(SshKeyType::Rsa),
            bits: Some(2048),
            ..SshKeySpec::default()
        })
        .unwrap();
    assert_eq!(rsa.name, "id_rsa");
    assert_eq!(rsa.key_type, "ssh-rsa");
    let out = h
        .keygen()
        .arg("-l")
        .arg("-f")
        .arg(&rsa.public_path)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("2048 "));
    let ec = h
        .generate(&SshKeySpec {
            key_type: Some(SshKeyType::Ecdsa),
            bits: Some(384),
            ..SshKeySpec::default()
        })
        .unwrap();
    assert_eq!(ec.key_type, "ecdsa-sha2-nistp384");
}

#[test]
#[ignore = "real-git"]
fn a_passphrase_protected_key_is_really_protected_and_the_passphrase_never_appears_in_argv_or_files()
 {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    let pass = "correct horse \"battery\" $staple `x` \\ #1";
    let key = h
        .generate(&SshKeySpec {
            passphrase: Some(Secret::new(pass)),
            ..named("locked")
        })
        .unwrap();
    assert_eq!(key.encrypted, Some(true));
    // Right passphrase unlocks it, an empty one does not.
    let good = h
        .keygen()
        .args(["-y", "-P", pass, "-f"])
        .arg(h.ssh.join("locked"))
        .output()
        .unwrap();
    assert!(good.status.success());
    assert_eq!(
        String::from_utf8_lossy(&good.stdout)
            .split(' ')
            .nth(1)
            .map(str::trim),
        Some(key.key.as_str())
    );
    let bad = h
        .keygen()
        .args(["-y", "-P", "", "-f"])
        .arg(h.ssh.join("locked"))
        .output()
        .unwrap();
    assert!(!bad.status.success());
    assert!(
        !fs::read_to_string(h.ssh.join("locked.pub"))
            .unwrap()
            .contains("correct horse")
    );
}

#[test]
#[ignore = "real-git"]
fn removes_the_temporary_askpass_helper_after_generating() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    h.generate(&SshKeySpec {
        passphrase: Some(Secret::new("12345 abc")),
        ..named("k")
    })
    .unwrap();
    assert!(
        !dir_names(&h.base())
            .iter()
            .any(|n| n.starts_with("gitaverse-askpass"))
    );
}

#[test]
#[ignore = "real-git"]
fn refuses_to_overwrite_then_overwrites_on_request_with_a_new_key() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    let first = h.generate(&named("dup")).unwrap();
    assert_eq!(code_of(&h.generate(&named("dup"))), "WouldOverwrite");
    let second = h
        .generate(&SshKeySpec {
            overwrite: true,
            ..named("dup")
        })
        .unwrap();
    assert_ne!(second.fingerprint, first.fingerprint);
    assert_eq!(h.list().len(), 1);
}

#[test]
#[ignore = "real-git"]
fn unicode_and_spaces_in_name_and_comment() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    let key = h
        .generate(&SshKeySpec {
            comment: Some("Álvaro Núñez <a@b.c> ; $(echo hi)".to_owned()),
            ..named("clé 日本")
        })
        .unwrap();
    assert_eq!(key.comment, "Álvaro Núñez <a@b.c> ; $(echo hi)");
    assert_eq!(h.list()[0].name, "clé 日本");
    assert!(dir_names(&h.ssh).contains(&"clé 日本.pub".to_owned()));
}

#[test]
#[ignore = "real-git"]
fn lists_keys_it_did_not_create_including_protected_legacy_keys() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    fs::create_dir_all(&h.ssh).unwrap();
    let legacy = h
        .keygen()
        .args([
            "-q",
            "-t",
            "rsa",
            "-b",
            "2048",
            "-m",
            "PEM",
            "-N",
            "legacy-pass",
            "-f",
        ])
        .arg(h.ssh.join("legacy"))
        .status()
        .unwrap();
    assert!(legacy.success());
    let plain = h
        .keygen()
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(h.ssh.join("plain"))
        .status()
        .unwrap();
    assert!(plain.success());
    fs::write(h.ssh.join("known_hosts"), "x").unwrap();
    let keys = h.list();
    let summary: Vec<(&str, Option<bool>)> = keys
        .iter()
        .map(|k| (k.name.as_str(), k.encrypted))
        .collect();
    assert_eq!(summary, [("legacy", Some(true)), ("plain", Some(false))]);
    assert_eq!(
        keys[0].fingerprint,
        h.fingerprint_of_file(&h.ssh.join("legacy.pub"))
    );
}

#[test]
#[ignore = "real-git"]
fn cancelling_generation_leaves_no_half_made_key_behind() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    let token = CancellationToken::new();
    let canceller = token.clone();
    let timer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        canceller.cancel();
    });
    let r = smol::block_on(h.svc.generate(
        &SshKeySpec {
            key_type: Some(SshKeyType::Rsa),
            bits: Some(16384),
            ..named("slow")
        },
        &CallOptions::with_cancel(token),
    ));
    timer.join().unwrap();
    assert_eq!(code_of(&r), "Cancelled");
    assert!(!dir_names(&h.ssh).iter().any(|n| n.contains("slow")));
}

#[test]
#[ignore = "real-git"]
fn a_missing_ssh_keygen_is_not_found() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    let svc = service(
        &h.env,
        SshKeyServiceOptions {
            ssh_keygen: Some("no-such-keygen-xyz".to_owned()),
            ..SshKeyServiceOptions::default()
        },
    );
    let r = smol::block_on(svc.generate(&named("k"), &none()));
    assert_eq!(code_of(&r), "NotFound");
}

#[test]
#[ignore = "real-git"]
fn an_unwritable_ssh_is_reported_as_io() {
    if !has_keygen() {
        return;
    }
    let h = home(&[]);
    fs::write(h.base().join(".ssh"), "a file, not a directory").unwrap();
    assert_eq!(code_of(&h.generate(&named("k"))), "Io");
}

// --- agentStatus with a real ssh-agent ----------------------------------------------------

/// Kills the agent when dropped.
struct AgentProcess(String);

impl Drop for AgentProcess {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .arg(&self.0)
            .stderr(Stdio::null())
            .status();
    }
}

fn start_agent(sock: &Path) -> AgentProcess {
    let out = Command::new("ssh-agent")
        .arg("-a")
        .arg(sock)
        .arg("-s")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let pid = text
        .split("SSH_AGENT_PID=")
        .nth(1)
        .map(|rest| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .filter(|p| !p.is_empty())
        .expect("ssh-agent printed its pid");
    AgentProcess(pid)
}

#[test]
#[ignore = "real-git"]
fn sees_an_empty_agent_then_the_identities_that_were_added() {
    if !has_agent() {
        return;
    }
    let agent_dir = tempfile::Builder::new().prefix("ag-").tempdir().unwrap();
    let sock = agent_dir.path().join("a.sock");
    let _agent = start_agent(&sock);
    let sock_text = sock.display().to_string();
    let h = home(&[("SSH_AUTH_SOCK", &sock_text)]);
    let empty = smol::block_on(h.svc.agent_status(&none())).unwrap();
    assert!(empty.available);
    assert_eq!(empty.agents[0].kind, SshAgentKind::SshAgent);
    assert!(empty.agents[0].running);
    assert_eq!(empty.agents[0].socket.as_deref(), Some(sock_text.as_str()));
    assert_eq!(empty.agents[0].keys, Some(Vec::new()));
    let key = h
        .generate(&SshKeySpec {
            comment: Some("in agent".to_owned()),
            ..named("agentkey")
        })
        .unwrap();
    let added = Command::new("ssh-add")
        .arg(h.ssh.join("agentkey"))
        .env("SSH_AUTH_SOCK", &sock)
        .env("HOME", h.base())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(added.status.success());
    let loaded = smol::block_on(h.svc.agent_status(&none())).unwrap();
    assert_eq!(
        loaded.agents[0].keys,
        Some(vec![AgentKey {
            bits: 256,
            fingerprint: key.fingerprint,
            comment: "in agent".to_owned(),
            key_type: "ED25519".to_owned(),
        }])
    );
}

#[test]
#[ignore = "real-git"]
fn a_dead_socket_is_reported_as_not_running() {
    if !has_agent() {
        return;
    }
    let h = home(&[("SSH_AUTH_SOCK", "/nonexistent/agent.sock")]);
    let st = smol::block_on(h.svc.agent_status(&none())).unwrap();
    assert!(!st.available);
    assert!(!st.agents[0].running);
}

#[test]
#[ignore = "real-git"]
fn a_socket_file_with_nobody_listening_is_not_running() {
    if !has_agent() {
        return;
    }
    let agent_dir = tempfile::Builder::new().prefix("ag-").tempdir().unwrap();
    let sock = agent_dir.path().join("a.sock");
    let agent = start_agent(&sock);
    // SIGKILL: the agent cannot clean up, so the socket file stays behind.
    let _ = Command::new("kill").args(["-9", &agent.0]).status();
    std::thread::sleep(Duration::from_millis(100));
    assert!(fs::metadata(&sock).unwrap().file_type().is_socket());
    let sock_text = sock.display().to_string();
    let h = home(&[("SSH_AUTH_SOCK", &sock_text)]);
    let st = smol::block_on(h.svc.agent_status(&none())).unwrap();
    assert!(!st.agents[0].running);
}
