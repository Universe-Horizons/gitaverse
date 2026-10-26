//! `CredentialStorePort` over `git credential fill|approve|reject`, so the user's own helpers
//! (git-credential-manager, osxkeychain, libsecret, store, cache, ...) do the storing. Port of
//! `git-credential-store.ts`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, TimerSource};
use gitaverse_ports::{
    CredentialStorePort, DocumentStorePort, EnvPort, GitCredential, ProcessSpawnerPort,
};

use crate::git_env::git_child_env;
use crate::protocol::{
    credential_from_url, encode_credential, host_key, invalid_approve, parse_credential_output,
    validate_credential,
};
use crate::remembered_hosts::{RememberedHost, RememberedHosts};
use crate::run::{Captured, RunSpec, run_to_completion};

/// What a [`GitCredentialStore`] is built from.
#[derive(Clone)]
pub struct GitCredentialStoreDeps {
    /// Runs `git credential`.
    pub spawner: Arc<dyn ProcessSpawnerPort>,
    /// The inherited environment and the platform.
    pub env: Arc<dyn EnvPort>,
    /// Holds the remembered-hosts list.
    pub documents: Arc<dyn DocumentStorePort>,
    /// Enforces `opts.timeout` (failing with `Timeout`); without it the spawner enforces it.
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for GitCredentialStoreDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitCredentialStoreDeps")
            .field("clock", &self.clock.is_some())
            .finish_non_exhaustive()
    }
}

/// Options of a [`GitCredentialStore`].
#[derive(Debug, Clone, Default)]
pub struct GitCredentialStoreOptions {
    /// git executable; default `git`.
    pub program: Option<String>,
    /// Working directory, so that a repository's own `credential.*` config applies.
    pub cwd: Option<PathBuf>,
    /// Explicit extras of the child environment (e.g. the `GIT_ASKPASS` of the core's askpass
    /// bridge so that helpers can ask the user). They replace inherited variables of the same
    /// name but not the pinned `GIT_TERMINAL_PROMPT=0` / `LC_ALL=C`. Do not put secrets here.
    pub env: BTreeMap<String, String>,
}

/// `git credential` says this when no helper had an answer and prompting is impossible
/// (TS: a case-insensitive regular expression).
fn is_no_answer(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    [
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "no such device or address",
        "authentication failed",
        "askpass",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

#[derive(Clone, Copy)]
enum Verb {
    Fill,
    Approve,
    Reject,
}

impl Verb {
    fn as_str(self) -> &'static str {
        match self {
            Self::Fill => "fill",
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }
}

fn to_entry(c: &GitCredential) -> RememberedHost {
    RememberedHost {
        protocol: c.protocol.clone(),
        host: c.host.clone(),
        path: c.path.clone(),
        username: c.username.clone(),
    }
}

fn from_entry(e: &RememberedHost) -> GitCredential {
    GitCredential {
        protocol: e.protocol.clone(),
        host: e.host.clone(),
        path: e.path.clone(),
        username: e.username.clone(),
        ..GitCredential::default()
    }
}

fn is_stop(code: ErrorCode) -> bool {
    matches!(code, ErrorCode::Cancelled | ErrorCode::Timeout)
}

fn failure(verb: Verb, run: &Captured) -> AppError {
    let mut error = AppError::new(
        ErrorCode::Io,
        Message::new(
            "error.credentials.helperFailed",
            "git credential {verb} failed.",
        )
        .with_param("verb", verb.as_str()),
    )
    .with_command(["credential", verb.as_str()])
    .with_stderr_tail(&run.stderr);
    if let Some(code) = run.code {
        error = error.with_exit_code(code);
    }
    if let Some(signal) = &run.signal {
        error = error.with_detail("signal", signal.as_str());
    }
    error
}

/// Talks to the credential helpers through git. Secrets travel on stdin only; the child
/// environment is the ADR-0002 allowlist of inherited variables (`GIT_DIR`, `GIT_CONFIG*` and
/// the like never reach git), the caller's extras, and the pinned `GIT_TERMINAL_PROMPT=0` (git
/// must never block on a terminal prompt) and `LC_ALL=C`.
///
/// Every credential that is approved is also noted in a persisted remembered-hosts list (host,
/// user and path, never a secret); [`forget_all`](CredentialStorePort::forget_all) rejects
/// exactly those entries. Credentials stored by other tools are not remembered and not touched.
/// `approve`, `reject` and `forget_all` are serialised so the helper and the list never
/// disagree.
pub struct GitCredentialStore {
    deps: GitCredentialStoreDeps,
    opts: GitCredentialStoreOptions,
    remembered: RememberedHosts,
    queue: async_lock::Mutex<()>,
}

impl std::fmt::Debug for GitCredentialStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitCredentialStore")
            .field("opts", &self.opts)
            .finish_non_exhaustive()
    }
}

impl GitCredentialStore {
    /// A store over `deps` with `opts`.
    pub fn new(deps: GitCredentialStoreDeps, opts: GitCredentialStoreOptions) -> Self {
        let remembered = RememberedHosts::new(Arc::clone(&deps.documents));
        Self {
            deps,
            opts,
            remembered,
            queue: async_lock::Mutex::new(()),
        }
    }

    /// The persisted remembered-hosts list (read access for settings screens).
    pub fn remembered_hosts(&self) -> &RememberedHosts {
        &self.remembered
    }

    async fn git(
        &self,
        verb: Verb,
        credential: &GitCredential,
        opts: &CallOptions,
    ) -> Result<Captured> {
        let env = git_child_env(
            self.deps.env.inherited(),
            &self.opts.env,
            self.deps.env.platform(),
        );
        run_to_completion(
            RunSpec {
                spawner: self.deps.spawner.as_ref(),
                clock: self.deps.clock.as_deref(),
                executable: self.opts.program.as_deref().unwrap_or("git"),
                args: vec!["credential".to_owned(), verb.as_str().to_owned()],
                env,
                cwd: self.opts.cwd.as_deref(),
                stdin: Some(encode_credential(credential).into_bytes()),
            },
            opts,
        )
        .await
    }

    async fn fill_impl(&self, url: &str, opts: &CallOptions) -> Result<Option<GitCredential>> {
        opts.cancel.check()?;
        let wanted = credential_from_url(url)?;
        let run = self.git(Verb::Fill, &wanted, opts).await?;
        if run.code == Some(0) {
            return Ok(parse_credential_output(&run.stdout, &wanted));
        }
        if run.code.is_some() && is_no_answer(&run.stderr) {
            return Ok(None);
        }
        Err(failure(Verb::Fill, &run))
    }

    async fn approve_impl(&self, credential: &GitCredential, opts: &CallOptions) -> Result<()> {
        let _turn = self.queue.lock().await;
        opts.cancel.check()?;
        validate_credential(credential)?;
        if credential.username.is_none() || credential.password.is_none() {
            return Err(invalid_approve());
        }
        let run = match self.git(Verb::Approve, credential, opts).await {
            Ok(run) => run,
            Err(e) => {
                // Cancelled or timed out: git may already have stored it. Remembering too much
                // is harmless (forget_all's reject of an absent credential succeeds); too
                // little is not.
                if is_stop(e.code()) {
                    let _ = self
                        .remembered
                        .add(&to_entry(credential), &CallOptions::default())
                        .await;
                }
                return Err(e);
            }
        };
        if run.code != Some(0) {
            return Err(failure(Verb::Approve, &run));
        }
        // git has stored it: record it even if the caller cancels now, or forget_all would
        // miss it.
        self.remembered
            .add(&to_entry(credential), &CallOptions::default())
            .await
    }

    async fn reject_impl(&self, credential: &GitCredential, opts: &CallOptions) -> Result<()> {
        let _turn = self.queue.lock().await;
        opts.cancel.check()?;
        validate_credential(credential)?;
        let run = self.git(Verb::Reject, credential, opts).await?;
        if run.code != Some(0) {
            return Err(failure(Verb::Reject, &run));
        }
        let key = host_key(&credential.protocol, &credential.host);
        // git has erased it: drop the entry even if the caller cancels now.
        self.remembered
            .remove(
                |e| {
                    host_key(&e.protocol, &e.host) == key
                        && (credential.username.is_none() || e.username == credential.username)
                        && (credential.path.is_none() || e.path == credential.path)
                },
                &CallOptions::default(),
            )
            .await
    }

    /// Rejects every remembered credential and empties the list. Entries whose rejection
    /// failed stay in the list (so a later call retries them) and the call fails with `Io`
    /// naming them; cancellation stops after the entry in flight.
    async fn forget_all_impl(&self, opts: &CallOptions) -> Result<()> {
        let _turn = self.queue.lock().await;
        let listed = self.remembered.list(opts).await?;
        let mut done: Vec<RememberedHost> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut stop: Option<AppError> = None;
        let mut first_cause: Option<AppError> = None;
        for entry in &listed {
            if let Err(e) = opts.cancel.check() {
                stop = Some(e);
                break;
            }
            match self.git(Verb::Reject, &from_entry(entry), opts).await {
                Ok(run) if run.code == Some(0) => done.push(entry.clone()),
                Err(e) if is_stop(e.code()) => {
                    stop = Some(e);
                    break;
                }
                outcome => {
                    failed.push(host_key(&entry.protocol, &entry.host));
                    if first_cause.is_none() {
                        first_cause = Some(match outcome {
                            Ok(run) => failure(Verb::Reject, &run),
                            Err(e) => e,
                        });
                    }
                }
            }
        }
        if !done.is_empty() {
            self.remembered
                .remove(|e| done.contains(e), &CallOptions::default())
                .await?;
        }
        if let Some(stop) = stop {
            return Err(stop);
        }
        if failed.is_empty() {
            return Ok(());
        }
        let mut error = AppError::new(
            ErrorCode::Io,
            Message::new(
                "error.credentials.forgetFailed",
                "Could not forget the credentials of {count} host(s).",
            )
            .with_param("count", failed.len()),
        )
        .with_detail("hosts", failed);
        if let Some(cause) = first_cause {
            error = error.with_cause(&cause);
        }
        Err(error)
    }
}

impl CredentialStorePort for GitCredentialStore {
    fn fill<'a>(
        &'a self,
        url: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitCredential>>> {
        Box::pin(self.fill_impl(url, opts))
    }

    fn approve<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.approve_impl(credential, opts))
    }

    fn reject<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.reject_impl(credential, opts))
    }

    fn forget_all<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(self.forget_all_impl(opts))
    }
}

#[cfg(test)]
#[path = "git_credential_store_tests.rs"]
mod tests;
