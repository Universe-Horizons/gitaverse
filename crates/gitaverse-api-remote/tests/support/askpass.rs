//! A test askpass bridge for the credential-flow integration tests (Unix only).
//!
//! TS builds the remote engine's real askpass bridge around its helper script. The Rust bridge
//! (`gitaverse_git_engine::remote::AskpassBridge`) lives in `gitaverse-git-engine`, which the
//! API crates may not depend on, not even for tests (rust-port-plan.md §3). This starter does
//! the same job with a shell script: git runs the script with the prompt as its argument; the
//! script drops the prompt into a directory and waits for the answer file; a watcher thread
//! hands each prompt to the session's handler (the credential flow) and writes the answer back
//! (`1<answer>`, or `0` to decline, which makes the script fail as an unanswered prompt does).
//! The real bridge has its own tests in `gitaverse-git-remote` and `gitaverse-app-remote`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::case_sensitive_file_extension_comparisons,
    reason = "test support: a helper script, files and threads"
)]

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use gitaverse_kernel::{BoxFuture, CallOptions, CancellationToken, Result, redact};
use gitaverse_ports::{
    AskpassHandler, AskpassKind, AskpassRequest, AskpassSession, AskpassStarterPort,
};

const SCRIPT: &str = r#"#!/bin/sh
d='@DIR@'
n=$$
printf '%s' "$1" > "$d/req-$n.tmp"
mv "$d/req-$n.tmp" "$d/req-$n"
while [ ! -f "$d/resp-$n" ]; do sleep 0.02; done
r=$(cat "$d/resp-$n")
case "$r" in
  1*) printf '%s\n' "${r#1}" ;;
  *) exit 1 ;;
esac
"#;

/// Starts script-based askpass sessions under `root`.
pub(crate) struct ScriptAskpass {
    root: PathBuf,
    sessions: AtomicUsize,
}

impl ScriptAskpass {
    /// A starter that creates its sessions under `root`.
    pub(crate) fn new(root: &Path) -> Self {
        fs::create_dir_all(root).unwrap();
        Self {
            root: root.to_path_buf(),
            sessions: AtomicUsize::new(0),
        }
    }
}

struct Shared {
    dir: PathBuf,
    handler: AskpassHandler,
    stop: AtomicBool,
    pending: AtomicUsize,
    cancel: CancellationToken,
}

struct ScriptSession {
    env: BTreeMap<String, String>,
    shared: Arc<Shared>,
}

impl AskpassSession for ScriptSession {
    fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    fn pending(&self) -> usize {
        self.shared.pending.load(Ordering::SeqCst)
    }
}

impl Drop for ScriptSession {
    fn drop(&mut self) {
        // Like the real bridge: a released session declines what is still waiting.
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.cancel.cancel();
    }
}

impl AskpassStarterPort for ScriptAskpass {
    fn start<'a>(
        &'a self,
        handler: AskpassHandler,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Arc<dyn AskpassSession>>> {
        let n = self.sessions.fetch_add(1, Ordering::SeqCst);
        let dir = self.root.join(format!("session-{n}"));
        Box::pin(async move {
            fs::create_dir_all(&dir).unwrap();
            let script = dir.join("askpass.sh");
            fs::write(&script, SCRIPT.replace("@DIR@", &dir.to_string_lossy())).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
            let script = script.to_string_lossy().into_owned();
            let env = BTreeMap::from([
                ("GIT_ASKPASS".to_owned(), script.clone()),
                ("SSH_ASKPASS".to_owned(), script),
                ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
            ]);
            let shared = Arc::new(Shared {
                dir,
                handler,
                stop: AtomicBool::new(false),
                pending: AtomicUsize::new(0),
                cancel: CancellationToken::new(),
            });
            let watcher = Arc::clone(&shared);
            thread::spawn(move || watch(&watcher));
            Ok(Arc::new(ScriptSession { env, shared }) as Arc<dyn AskpassSession>)
        })
    }
}

/// Picks up prompts until the session is released.
fn watch(shared: &Arc<Shared>) {
    while !shared.stop.load(Ordering::SeqCst) {
        let Ok(entries) = fs::read_dir(&shared.dir) else {
            break;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_prefix("req-") else {
                continue;
            };
            if id.ends_with(".tmp") {
                continue;
            }
            let taken = shared.dir.join(format!("taken-{id}"));
            if fs::rename(entry.path(), &taken).is_err() {
                continue;
            }
            let prompt = fs::read_to_string(&taken).unwrap_or_default();
            shared.pending.fetch_add(1, Ordering::SeqCst);
            let (shared, id) = (Arc::clone(shared), id.to_owned());
            thread::spawn(move || {
                let request = classify(&prompt);
                let answer = futures_lite::future::block_on((shared.handler)(
                    request,
                    shared.cancel.clone(),
                ));
                let reply = match answer {
                    Ok(Some(secret)) => format!("1{}", secret.expose()),
                    _ => "0".to_owned(),
                };
                let tmp = shared.dir.join(format!("resp-{id}.tmp"));
                fs::write(&tmp, reply).unwrap();
                fs::rename(&tmp, shared.dir.join(format!("resp-{id}"))).unwrap();
                shared.pending.fetch_sub(1, Ordering::SeqCst);
            });
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// The text between the first pair of single quotes.
fn quoted(prompt: &str) -> Option<&str> {
    let (_, rest) = prompt.split_once('\'')?;
    rest.split_once('\'').map(|(inner, _)| inner)
}

/// `user` and `host` of `scheme://[user[:pw]@]host[:port]/...`.
fn url_parts(url: &str) -> (Option<String>, Option<String>) {
    let Some((_, rest)) = url.split_once("://") else {
        return (None, None);
    };
    let authority = rest.split('/').next().unwrap_or("");
    let (user, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, host)) => (
            Some(userinfo.split(':').next().unwrap_or("").to_owned()),
            host,
        ),
        None => (None, authority),
    };
    let host = host_port.split(':').next().unwrap_or("").to_owned();
    (user, (!host.is_empty()).then_some(host))
}

/// Git's credential prompts (`Username for '<url>': `, `Password for '<url>': `).
fn classify(prompt: &str) -> AskpassRequest {
    let kind = if prompt.starts_with("Username for") {
        AskpassKind::Username
    } else if prompt.starts_with("Password for") {
        AskpassKind::Password
    } else {
        AskpassKind::Other
    };
    let url = quoted(prompt).map(str::to_owned);
    let (username, host) = url.as_deref().map_or((None, None), url_parts);
    AskpassRequest {
        kind,
        prompt: redact(prompt).into_owned(),
        url: url.map(|u| redact(&u).into_owned()),
        host,
        username: if kind == AskpassKind::Password {
            username
        } else {
            None
        },
        key_path: None,
    }
}
