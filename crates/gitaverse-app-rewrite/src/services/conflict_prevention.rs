//! `ConflictPreventionService` (F-098): checks HEAD against target branches with
//! `git merge-tree --write-tree` (nothing but objects is written) and reports which targets
//! would conflict, so the host can offer a rebase or merge early. `attach` re-checks after
//! every ref change (a fetch), debounced. Port of `rewrite/services/conflict-prevention.ts`.

use std::collections::HashMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_lite::future;
use gitaverse_app_session::{RepoEvent, RepositorySession};
use gitaverse_domain::{ChangeArea, Oid, Ref, RefName, Revspec};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Priority, Release, Result, TimerSource,
};
use gitaverse_ports::RefListOptions;
use serde::Serialize;

use super::facade::{RewriteFacade, RewriteServiceDeps};
use super::notify::Notify;
use crate::internal::support::{is_abort, rewrite_error, short_ref};
use crate::ports::RewritePorts;

/// The verdict for one target (TS `PreventionStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PreventionStatus {
    /// The target is contained in HEAD: nothing to merge.
    UpToDate,
    /// HEAD is contained in the target: a fast-forward, no conflicts possible.
    FastForward,
    /// The merge would be clean.
    Clean,
    /// The merge would conflict on `conflicts`.
    Conflicts,
    /// No common history.
    Unrelated,
    /// The check failed (`error` holds the code).
    Error,
}

/// One checked target (TS `PreventionTarget`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreventionTarget {
    /// Full ref name of the target (TS `ref`).
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Short display name.
    pub name: String,
    /// The target's commit.
    pub oid: Oid,
    /// The verdict.
    pub status: PreventionStatus,
    /// Conflicted paths (status `conflicts`).
    pub conflicts: Vec<String>,
    /// The error code (status `error`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorCode>,
}

/// The result of a check (TS `PreventionReport`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreventionReport {
    /// The checked commit (HEAD).
    pub source: Oid,
    /// The checked targets.
    pub targets: Vec<PreventionTarget>,
    /// True when any target would conflict.
    pub conflicted: bool,
}

/// Options of [`ConflictPreventionService::check`] (TS `PreventionOptions`, which extends
/// `CallOptions`).
#[derive(Debug, Clone, Default)]
pub struct PreventionOptions {
    /// Target patterns over local and remote branch names (`main`, `origin/main`,
    /// `origin/*`, `refs/heads/release/*`); `*` matches within one path segment, `**` across
    /// segments, `?` one character; a leading `!` excludes. Default: the upstream of the
    /// checked-out branch.
    pub targets: Option<Vec<String>>,
    /// Most targets checked (default 20).
    pub max_targets: Option<usize>,
    /// Cancellation and priority.
    pub call: CallOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Literal(char),
    /// `*`: anything within a segment.
    Star,
    /// `**`: anything.
    DoubleStar,
    /// `?`: one character other than `/`.
    One,
}

fn tokens_of(pattern: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                out.push(Token::DoubleStar);
            }
            '*' => out.push(Token::Star),
            '?' => out.push(Token::One),
            other => out.push(Token::Literal(other)),
        }
    }
    out
}

/// Whether `name` matches the whole pattern (the TS regular expression `^...$`).
fn glob_matches(pattern: &[Token], name: &str) -> bool {
    let text: Vec<char> = name.chars().collect();
    // reachable[j]: the pattern prefix processed so far matches text[..j].
    let mut reachable = vec![false; text.len() + 1];
    if let Some(first) = reachable.first_mut() {
        *first = true;
    }
    for token in pattern {
        let mut next = vec![false; text.len() + 1];
        match token {
            Token::Literal(c) => {
                for (j, ch) in text.iter().enumerate() {
                    if reachable.get(j) == Some(&true) && ch == c {
                        next[j + 1] = true;
                    }
                }
            }
            Token::One => {
                for (j, ch) in text.iter().enumerate() {
                    if reachable.get(j) == Some(&true) && *ch != '/' {
                        next[j + 1] = true;
                    }
                }
            }
            Token::Star | Token::DoubleStar => {
                let across = *token == Token::DoubleStar;
                let mut carry = false;
                for j in 0..=text.len() {
                    carry = carry || reachable[j];
                    next[j] = carry;
                    if j < text.len() && !across && text[j] == '/' {
                        carry = false;
                    }
                }
            }
        }
        reachable = next;
    }
    reachable.last() == Some(&true)
}

/// The refs matching `patterns` (in pattern order, each ref once): a ref matches a pattern by
/// its full name or its short name (`main`, `origin/main`); `!` patterns remove earlier
/// matches; `.../HEAD` refs never match (TS `matchTargets`).
pub fn match_targets(patterns: &[String], refs: &[RefName]) -> Vec<String> {
    // Insertion order with O(1) membership: linear in refs × patterns.
    let mut order: Vec<String> = Vec::new();
    let mut position: HashMap<String, usize> = HashMap::new();
    let mut alive: Vec<bool> = Vec::new();
    for raw in patterns {
        let exclude = raw.starts_with('!');
        let tokens = tokens_of(if exclude { &raw[1..] } else { raw });
        for r in refs {
            let n = r.as_str();
            if n.ends_with("/HEAD")
                || !(glob_matches(&tokens, n) || glob_matches(&tokens, short_ref(n)))
            {
                continue;
            }
            if exclude {
                if let Some(i) = position.remove(n)
                    && let Some(a) = alive.get_mut(i)
                {
                    *a = false;
                }
            } else if !position.contains_key(n) {
                position.insert(n.to_owned(), order.len());
                order.push(n.to_owned());
                alive.push(true);
            }
        }
    }
    order
        .into_iter()
        .zip(alive)
        .filter_map(|(n, a)| a.then_some(n))
        .collect()
}

/// Called with each report.
pub type ReportListener = Arc<dyn Fn(&PreventionReport) + Send + Sync>;
/// Called when a check fails (other than by cancellation).
pub type ErrorListener = Arc<dyn Fn(&AppError) + Send + Sync>;

/// Options of [`ConflictPreventionService::attach`] (TS `PreventionWatchOptions`).
#[derive(Clone)]
pub struct PreventionWatchOptions {
    /// Target patterns (see [`PreventionOptions::targets`]).
    pub targets: Option<Vec<String>>,
    /// Quiet time after the last ref change before checking (default 1500 ms).
    pub debounce: Option<Duration>,
    /// Called with each report.
    pub on_report: ReportListener,
    /// Called when a check fails (other than by cancellation).
    pub on_error: Option<ErrorListener>,
}

impl fmt::Debug for PreventionWatchOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreventionWatchOptions")
            .field("targets", &self.targets)
            .field("debounce", &self.debounce)
            .finish_non_exhaustive()
    }
}

/// Dependencies of [`ConflictPreventionService`] (TS `ConflictPreventionDeps`).
#[derive(Clone)]
pub struct ConflictPreventionDeps {
    /// The common dependencies.
    pub base: RewriteServiceDeps,
    /// Debounce timers of `attach`.
    pub clock: Option<Arc<dyn TimerSource>>,
}

impl fmt::Debug for ConflictPreventionDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConflictPreventionDeps")
            .field("base", &self.base)
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

struct AttachShared {
    notify: Notify,
    running: Mutex<Option<CancellationToken>>,
    timer: Mutex<Option<Release>>,
    subscription: Mutex<Option<Release>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A conflict-prevention watch (TS `attach` returned a `Release` and checked in the
/// background): the host runs [`run`](Self::run) and calls [`release`](Self::release) to
/// stop; dropping the watch stops it too.
pub struct PreventionWatch {
    service: ConflictPreventionService,
    session: Arc<RepositorySession>,
    options: PreventionWatchOptions,
    shared: Arc<AttachShared>,
}

impl fmt::Debug for PreventionWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreventionWatch")
            .field("stopped", &self.shared.notify.is_closed())
            .finish_non_exhaustive()
    }
}

impl PreventionWatch {
    /// Checks now and again after every ref change (debounced; a running check is cancelled
    /// when a new one starts). A panicking `on_report` / `on_error` is logged (`conflict
    /// prevention listener threw`) and the watch goes on.
    ///
    /// Returns once released, or when `cancel` is cancelled (a running check is cancelled; the
    /// watch stays attached and can be run again).
    pub async fn run(&self, cancel: CancellationToken) {
        if cancel.is_cancelled() {
            return;
        }
        future::or(self.watch_loop(), async {
            cancel.cancelled().await;
        })
        .await;
        if let Some(running) = lock(&self.shared.running).take() {
            running.cancel();
        }
    }

    async fn watch_loop(&self) {
        while self.shared.notify.wait().await {
            let token = CancellationToken::new();
            if let Some(previous) = lock(&self.shared.running).replace(token.clone()) {
                previous.cancel();
            }
            let o = PreventionOptions {
                targets: self.options.targets.clone(),
                max_targets: None,
                call: CallOptions {
                    priority: Some(Priority::Background),
                    ..CallOptions::with_cancel(token.clone())
                },
            };
            let raced = future::or(
                async { Some(self.service.check(&self.session, &o).await) },
                async {
                    self.shared.notify.peek().await;
                    None
                },
            )
            .await;
            lock(&self.shared.running).take();
            let Some(r) = raced else {
                // A newer trigger (or the release) supersedes this check.
                token.cancel();
                continue;
            };
            if self.shared.notify.is_closed() || token.is_cancelled() {
                continue;
            }
            // A listener boundary (rust-coding-standards.md §5.6): TS catches a throwing
            // listener and logs it.
            let notified = catch_unwind(AssertUnwindSafe(|| match r {
                Ok(report) => (self.options.on_report)(&report),
                Err(e) if !is_abort(&e) => {
                    if let Some(on_error) = &self.options.on_error {
                        on_error(&e);
                    }
                }
                Err(_) => {}
            }));
            if notified.is_err() {
                tracing::error!("conflict prevention listener threw");
            }
        }
    }

    /// Stops watching (idempotent): the timer and a running check are cancelled and
    /// [`run`](Self::run) returns.
    pub fn release(&self) {
        stop(&self.shared);
    }
}

fn stop(shared: &AttachShared) {
    if shared.notify.is_closed() {
        return;
    }
    shared.notify.close();
    let timer = lock(&shared.timer).take();
    drop(timer);
    if let Some(running) = lock(&shared.running).take() {
        running.cancel();
    }
    let sub = lock(&shared.subscription).take();
    drop(sub);
}

impl Drop for PreventionWatch {
    fn drop(&mut self) {
        stop(&self.shared);
    }
}

/// Early conflict detection against target branches.
#[derive(Clone)]
pub struct ConflictPreventionService {
    facade: RewriteFacade,
    clock: Option<Arc<dyn TimerSource>>,
}

impl fmt::Debug for ConflictPreventionService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConflictPreventionService")
            .field("facade", &self.facade)
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

impl ConflictPreventionService {
    /// A service over `deps`.
    pub fn new(deps: &ConflictPreventionDeps) -> Self {
        Self {
            facade: RewriteFacade::new(&deps.base),
            clock: deps.clock.clone(),
        }
    }

    /// Checks HEAD against every target (sequentially, cancellable between and during
    /// checks). A target that fails is reported with status `error`; cancellation is
    /// returned.
    ///
    /// # Errors
    ///
    /// `Unsupported` without rewrite ports, `PreconditionFailed` for an unborn HEAD, the
    /// engine's errors reading HEAD and refs, `Cancelled`/`Timeout`.
    pub async fn check(
        &self,
        session: &Arc<RepositorySession>,
        o: &PreventionOptions,
    ) -> Result<PreventionReport> {
        let ports = self.facade.ports(session)?;
        let repo = &session.info;
        let engine = &session.engine;
        let head = engine.discovery.head(repo, &o.call).await?;
        let Some(source) = head.oid.clone() else {
            return Err(rewrite_error(
                ErrorCode::PreconditionFailed,
                "rewrite.unbornHead",
                "The repository has no commits yet.",
            ));
        };
        let refs = engine
            .refs
            .list(
                repo,
                &RefListOptions {
                    patterns: vec!["refs/heads/".to_owned(), "refs/remotes/".to_owned()],
                },
                &o.call,
            )
            .await?;
        let mut names: Vec<String> = match &o.targets {
            None => refs
                .iter()
                .find(|r| Some(&r.name) == head.ref_name.as_ref())
                .and_then(|r| r.upstream.as_ref())
                .map(|u| vec![u.as_str().to_owned()])
                .unwrap_or_default(),
            Some(targets) => {
                let all: Vec<RefName> = refs.iter().map(|r| r.name.clone()).collect();
                match_targets(targets, &all)
            }
        };
        names.retain(|n| head.ref_name.as_ref().is_none_or(|h| h.as_str() != n));
        names.truncate(o.max_targets.unwrap_or(20));
        let by_name: HashMap<&str, &Ref> = refs.iter().map(|r| (r.name.as_str(), r)).collect();
        let mut out = Vec::new();
        for name in &names {
            o.call.cancel.check()?;
            let Some(r) = by_name.get(name.as_str()) else {
                continue;
            };
            out.push(self.check_one(session, &ports, &source, r, &o.call).await?);
        }
        let conflicted = out.iter().any(|t| t.status == PreventionStatus::Conflicts);
        Ok(PreventionReport {
            source,
            targets: out,
            conflicted,
        })
    }

    async fn check_one(
        &self,
        session: &RepositorySession,
        ports: &RewritePorts,
        source: &Oid,
        r: &Ref,
        o: &CallOptions,
    ) -> Result<PreventionTarget> {
        let repo = &session.info;
        let log = &session.engine.log;
        let base = |status: PreventionStatus| PreventionTarget {
            ref_name: r.name.as_str().to_owned(),
            name: short_ref(r.name.as_str()).to_owned(),
            oid: r.oid.clone(),
            status,
            conflicts: Vec::new(),
            error: None,
        };
        let failed = |e: AppError| -> Result<PreventionTarget> {
            if is_abort(&e) {
                return Err(e);
            }
            Ok(PreventionTarget {
                error: Some(e.code()),
                ..base(PreventionStatus::Error)
            })
        };
        let ours = Revspec::from(source.clone());
        let theirs = Revspec::from(r.oid.clone());
        match log.is_ancestor(repo, &theirs, &ours, o).await {
            Err(e) => return failed(e),
            Ok(true) => return Ok(base(PreventionStatus::UpToDate)),
            Ok(false) => {}
        }
        match log.is_ancestor(repo, &ours, &theirs, o).await {
            Err(e) => return failed(e),
            Ok(true) => return Ok(base(PreventionStatus::FastForward)),
            Ok(false) => {}
        }
        match ports.merge.preview(repo, None, &ours, &theirs, o).await {
            Err(e) if e.code() == ErrorCode::UnrelatedHistories => {
                Ok(base(PreventionStatus::Unrelated))
            }
            Err(e) => failed(e),
            Ok(preview) => Ok(PreventionTarget {
                conflicts: preview
                    .conflicts
                    .iter()
                    .map(|c| c.path.as_str().to_owned())
                    .collect(),
                ..base(if preview.clean {
                    PreventionStatus::Clean
                } else {
                    PreventionStatus::Conflicts
                })
            }),
        }
    }

    /// A watch that checks now and again after every ref change, debounced by `w.debounce`
    /// on the service's clock (immediately without a clock); the host runs
    /// [`PreventionWatch::run`].
    pub fn attach(
        &self,
        session: &Arc<RepositorySession>,
        w: PreventionWatchOptions,
    ) -> PreventionWatch {
        let debounce = w.debounce.unwrap_or(Duration::from_millis(1500));
        let shared = Arc::new(AttachShared {
            notify: Notify::pending(),
            running: Mutex::new(None),
            timer: Mutex::new(None),
            subscription: Mutex::new(None),
        });
        let weak = Arc::downgrade(&shared);
        let clock = self.clock.clone();
        let off = session.events.on(move |e| {
            let RepoEvent::Changed(c) = e else { return };
            if !(c.areas.contains(&ChangeArea::Refs) || c.areas.contains(&ChangeArea::Head)) {
                return;
            }
            let Some(shared) = weak.upgrade() else { return };
            if shared.notify.is_closed() {
                return;
            }
            let old = lock(&shared.timer).take();
            drop(old);
            match &clock {
                Some(clock) if !debounce.is_zero() => {
                    let fire = Arc::downgrade(&shared);
                    let timer = clock.set_timeout(
                        debounce,
                        Box::new(move || {
                            if let Some(s) = fire.upgrade() {
                                if let Some(t) = lock(&s.timer).take() {
                                    t.detach();
                                }
                                s.notify.notify();
                            }
                        }),
                    );
                    *lock(&shared.timer) = Some(timer);
                }
                _ => shared.notify.notify(),
            }
        });
        *lock(&shared.subscription) = Some(off);
        PreventionWatch {
            service: self.clone(),
            session: Arc::clone(session),
            options: w,
            shared,
        }
    }
}
