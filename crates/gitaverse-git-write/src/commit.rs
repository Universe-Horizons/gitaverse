//! `CommitCli`: `git commit -F -` (message on stdin, never in argv) and `git verify-commit
//! --raw` (F-043, F-044, F-047). Port of `write/commit.ts`.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{Oid, RepositoryInfo, SignatureState, SignatureStatus};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, DetailValue, ErrorCode, MessageParam, Result,
};
use gitaverse_ports::{CommitOptions, CommitPort, SignMode};
use regex::Regex;

use crate::hooks::HooksCli;
use crate::internal::{
    Refinement, WriteContext, engine_error, invalid_argument, oid_rev, recode, stderr_of,
};

static COMMIT_RULES: LazyLock<[Refinement; 2]> = LazyLock::new(|| {
    [
        Refinement::new(
            "error.git.amendWouldBeEmpty",
            r"You asked to amend the most recent commit, but doing so would make\s+it empty",
            false,
            ErrorCode::NothingToCommit,
            "Amending would leave the commit empty.",
        ),
        Refinement::new(
            "error.git.emptyMessage",
            r"^Aborting commit due to empty commit message",
            true,
            ErrorCode::InvalidArgument,
            "The commit message is empty.",
        ),
    ]
});

/// Hooks that can refuse `git commit` (skipped by `--no-verify`, except `prepare-commit-msg`).
const COMMIT_HOOKS: [&str; 3] = ["pre-commit", "prepare-commit-msg", "commit-msg"];
const VERIFIED_HOOKS: [&str; 2] = ["pre-commit", "commit-msg"];

struct Patterns {
    gpg_status: Regex,
    verify_missing_object: Regex,
    ssh_good: Regex,
    ssh_good_no_principal: Regex,
    ssh_bad: Regex,
}

static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| {
    let js = gitaverse_git_exec::js_regex;
    Some(Patterns {
        gpg_status: js(r"^\[GNUPG:\] ([A-Z_]+)(?: (.*))?$", false).ok()?,
        // `verify-commit` output when the object itself is missing (not a signature problem).
        verify_missing_object: js(
            r"unable to read file|Failed to resolve|bad object|Not a valid object name|missing object",
            false,
        )
        .ok()?,
        ssh_good: js(r#"^Good "git" signature for (.+) with (\S+) key (\S+)$"#, true).ok()?,
        ssh_good_no_principal: js(r#"^Good "git" signature with (\S+) key (\S+)$"#, true).ok()?,
        ssh_bad: js(
            r"^Could not verify signature|Signature verification failed|^ssh-keygen: .*incorrect signature",
            true,
        )
        .ok()?,
    })
});

fn status(state: SignatureState, key: Option<String>, signer: Option<String>) -> SignatureStatus {
    SignatureStatus { state, signer, key }
}

/// Interprets `git verify-commit --raw` (or `verify-tag --raw`): GnuPG/gpgsm status lines
/// (`[GNUPG:] GOODSIG ...`) or the text of `ssh-keygen -Y verify`.
///
/// Returns the status, or `None` when the output is not recognised (and the exit code is not
/// 0): e.g. the signing program is missing.
pub(crate) fn parse_verify_output(exit_code: i32, stderr: &str) -> Option<SignatureStatus> {
    let p = PATTERNS.as_ref()?;
    let mut status_lines: BTreeMap<String, String> = BTreeMap::new();
    for line in stderr.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(c) = p.gpg_status.captures(line)
            && let Some(kw) = c.get(1)
        {
            status_lines
                .entry(kw.as_str().to_owned())
                .or_insert_with(|| c.get(2).map_or("", |m| m.as_str()).to_owned());
        }
    }
    if !status_lines.is_empty() {
        return Some(from_gpg_status(&status_lines));
    }
    if let Some(ssh) = from_ssh_text(p, stderr) {
        return Some(ssh);
    }
    if exit_code == 0 {
        return Some(status(SignatureState::Good, None, None));
    }
    if stderr.trim().is_empty() {
        return Some(status(SignatureState::None, None, None));
    }
    None
}

/// `<keyid> <user id...>` of GOODSIG/BADSIG/EXPKEYSIG/...
fn key_and_user(rest: Option<&String>) -> (Option<String>, Option<String>) {
    let Some(rest) = rest.filter(|r| !r.is_empty()) else {
        return (None, None);
    };
    let (key, signer) = match rest.split_once(' ') {
        Some((k, s)) => (k, s.trim()),
        None => (rest.as_str(), ""),
    };
    let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    (non_empty(key), non_empty(signer))
}

fn from_gpg_status(s: &BTreeMap<String, String>) -> SignatureStatus {
    let fingerprint = s
        .get("VALIDSIG")
        .and_then(|v| v.split(' ').next())
        .filter(|f| !f.is_empty())
        .map(str::to_owned);
    let with_fingerprint =
        |(key, signer): (Option<String>, Option<String>)| (fingerprint.clone().or(key), signer);
    if s.contains_key("BADSIG") {
        let (key, signer) = key_and_user(s.get("BADSIG"));
        return status(SignatureState::Bad, key, signer);
    }
    if s.contains_key("ERRSIG") || s.contains_key("NO_PUBKEY") {
        let key = s
            .get("NO_PUBKEY")
            .cloned()
            .or_else(|| {
                s.get("ERRSIG")
                    .and_then(|v| v.split(' ').next())
                    .map(str::to_owned)
            })
            .filter(|k| !k.is_empty());
        return status(SignatureState::MissingKey, key, None);
    }
    for (kw, state) in [
        ("REVKEYSIG", SignatureState::Revoked),
        ("EXPKEYSIG", SignatureState::ExpiredKey),
        ("EXPSIG", SignatureState::Expired),
    ] {
        if s.contains_key(kw) {
            let (key, signer) = with_fingerprint(key_and_user(s.get(kw)));
            return status(state, key, signer);
        }
    }
    if s.contains_key("GOODSIG") {
        let (key, signer) = with_fingerprint(key_and_user(s.get("GOODSIG")));
        let untrusted = s.contains_key("TRUST_UNDEFINED") || s.contains_key("TRUST_NEVER");
        let state = if untrusted {
            SignatureState::Untrusted
        } else {
            SignatureState::Good
        };
        return status(state, key, signer);
    }
    status(SignatureState::Bad, None, None)
}

fn from_ssh_text(p: &Patterns, stderr: &str) -> Option<SignatureStatus> {
    if let Some(good) = p.ssh_good.captures(stderr) {
        return Some(status(
            SignatureState::Good,
            good.get(3).map(|m| m.as_str().to_owned()),
            good.get(1).map(|m| m.as_str().to_owned()),
        ));
    }
    if let Some(anon) = p.ssh_good_no_principal.captures(stderr) {
        return Some(status(
            SignatureState::Untrusted,
            anon.get(2).map(|m| m.as_str().to_owned()),
            None,
        ));
    }
    if stderr.contains("No principal matched") {
        return Some(status(SignatureState::Untrusted, None, None));
    }
    if stderr.contains("gpg.ssh.allowedSignersFile needs to be configured") {
        return Some(status(SignatureState::MissingKey, None, None));
    }
    if p.ssh_bad.is_match(stderr) {
        return Some(status(SignatureState::Bad, None, None));
    }
    None
}

/// Git CLI implementation of [`CommitPort`].
#[derive(Debug, Clone)]
pub(crate) struct CommitCli {
    ctx: Arc<WriteContext>,
    hooks: HooksCli,
}

impl CommitCli {
    pub(crate) fn new(ctx: Arc<WriteContext>, hooks: HooksCli) -> Self {
        Self { ctx, hooks }
    }

    /// `git commit -F - [--amend] [--no-verify] [-S|--no-gpg-sign] [--allow-empty]
    /// [--author=...] [--reset-author] [--date=...]`, then `rev-parse HEAD`.
    ///
    /// A failure that git does not explain while a `pre-commit`, `prepare-commit-msg` or
    /// `commit-msg` hook is enabled is `HookRejected`, with the hook output (git forwards it to
    /// stderr) in `details.hookOutput` and the candidate hooks in `details.hooks`. A signing
    /// failure is `AuthFailed`.
    async fn commit_impl(
        &self,
        repo: &RepositoryInfo,
        commit: &CommitOptions,
        opts: &CallOptions,
    ) -> Result<Oid> {
        if commit.message.trim().is_empty() {
            return Err(invalid_argument(
                "error.write.commitMessageEmpty",
                "The commit message is empty.",
                &[],
            ));
        }
        if commit.message.contains('\0') {
            return Err(invalid_argument(
                "error.write.commitMessageNul",
                "A commit message must not contain NUL.",
                &[],
            ));
        }
        if commit.reset_author && !commit.amend {
            return Err(invalid_argument(
                "error.write.resetAuthorWithoutAmend",
                "Resetting the author needs amend.",
                &[],
            ));
        }
        let mut b = self.ctx.git(repo).sub("commit").opt("-F", "-");
        if commit.amend {
            b = b.flag("--amend");
        }
        if commit.no_verify {
            b = b.flag("--no-verify");
        }
        match commit.sign {
            SignMode::Sign => b = b.flag("-S"),
            SignMode::NoSign => b = b.flag("--no-gpg-sign"),
            SignMode::Default => {}
        }
        if commit.allow_empty {
            b = b.flag("--allow-empty");
        }
        if let Some(author) = &commit.author {
            b = b.opt("--author", &author.to_string());
        }
        if commit.reset_author {
            b = b.flag("--reset-author");
        }
        if let Some(date) = &commit.date {
            b = b.opt("--date", date);
        }
        b = b.stdin(commit.message.as_str());
        if let Err(e) = self.ctx.run(b, opts, &*COMMIT_RULES).await {
            return Err(self.explain(repo, e, commit, opts).await);
        }
        match self.ctx.head_oid(repo, opts).await? {
            Some(oid) => Ok(oid),
            None => Err(engine_error(
                ErrorCode::Internal,
                "error.write.commitNoHead",
                "HEAD has no commit after committing.",
                Vec::new(),
                &[],
            )),
        }
    }

    async fn explain(
        &self,
        repo: &RepositoryInfo,
        error: AppError,
        commit: &CommitOptions,
        opts: &CallOptions,
    ) -> AppError {
        if error.details().get("reason").and_then(DetailValue::as_str) == Some("signingFailed") {
            return recode(
                &error,
                ErrorCode::AuthFailed,
                "error.git.signingFailed",
                "Signing the commit failed.",
                Vec::new(),
            );
        }
        if error.code() != ErrorCode::GitFailed {
            return error;
        }
        let Ok(hooks) = self.hooks.list_impl(repo, opts).await else {
            return error;
        };
        let candidates: Vec<String> = hooks
            .into_iter()
            .filter(|h| h.enabled && COMMIT_HOOKS.contains(&h.name.as_str()))
            .filter(|h| !commit.no_verify || !VERIFIED_HOOKS.contains(&h.name.as_str()))
            .map(|h| h.name)
            .collect();
        if candidates.is_empty() {
            return error;
        }
        let output = stderr_of(&error).to_owned();
        recode(
            &error,
            ErrorCode::HookRejected,
            "error.git.commitHookRejected",
            "A commit hook rejected the commit.",
            vec![
                ("hooks", DetailValue::from(candidates)),
                ("hookOutput", DetailValue::from(output)),
            ],
        )
    }

    /// `git verify-commit --raw <oid>`; `SignatureState::None` for an unsigned commit.
    async fn verify_impl(
        &self,
        repo: &RepositoryInfo,
        oid: &Oid,
        opts: &CallOptions,
    ) -> Result<SignatureStatus> {
        let out = self
            .ctx
            .run(
                self.ctx
                    .git(repo)
                    .sub("verify-commit")
                    .flag("--raw")
                    .rev(&oid_rev(oid))
                    .expect_exit(&[0, 1]),
                opts,
                &[],
            )
            .await?;
        if let Some(s) = parse_verify_output(out.exit_code, &out.stderr) {
            return Ok(s);
        }
        let details = || {
            vec![
                ("stderrTail", DetailValue::from(out.stderr.as_str())),
                ("exitCode", DetailValue::from(out.exit_code)),
            ]
        };
        let missing = PATTERNS
            .as_ref()
            .is_some_and(|p| p.verify_missing_object.is_match(&out.stderr));
        if missing {
            return Err(engine_error(
                ErrorCode::NotFound,
                "error.write.verifyMissingObject",
                "The commit {oid} does not exist.",
                details(),
                &[("oid", MessageParam::from(oid.as_str()))],
            ));
        }
        Err(engine_error(
            ErrorCode::GitFailed,
            "error.write.verifyUnreadable",
            "The signature of the commit could not be checked.",
            details(),
            &[],
        ))
    }
}

impl CommitPort for CommitCli {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        commit: &'a CommitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(self.commit_impl(repo, commit, opts))
    }

    fn verify<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SignatureStatus>> {
        Box::pin(self.verify_impl(repo, oid, opts))
    }
}
