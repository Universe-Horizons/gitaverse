//! Change over time in the store (F-199; ui-spec.md section 8, design.md section 8): the
//! history of a repository's Architecture, the Since choice and its baseline, the comparison,
//! the status filter and "Show removed".
//!
//! - **History.** Once a model is ready on a tab with a repository, the store asks for the
//!   commits the Since menu offers ([`GitBridge::architecture_baselines`]), the model of HEAD
//!   ([`GitBridge::architecture_at`] with `HEAD`: a part it lacks is not committed yet) and,
//!   when HEAD's commit is less than 90 days old, the ages of the young parts
//!   ([`GitBridge::architecture_ages`]). A newer discovery and a change of HEAD supersede that
//!   load; none of it holds the diagrams back, and a failure is logged, never toasted.
//! - **Since.** [`Since::Auto`] becomes the saved model when one is saved, else 30 days ago
//!   when the history is that old, else nothing. A choice loads its baseline (superseding a
//!   running one) while the diagrams stay usable; a failure says why in a toast.
//! - **The comparison** ([`compare`]) applies the view's corrections to the baseline too, is
//!   computed off the store's lock, and only when the baseline or the shown model changed (the
//!   same inputs keep the same `Arc`s). The new picture is laid out through `relayout`, so a
//!   change of baseline is a transition in which the parts that have just become new pulse.
//! - **Removed by.** A comparison with a commit that has removed parts asks once which commit
//!   removed each ([`GitBridge::architecture_removals`]), for the line of Details.
//!
//! [`GitBridge::architecture_baselines`]: crate::bridge::GitBridge::architecture_baselines
//! [`GitBridge::architecture_at`]: crate::bridge::GitBridge::architecture_at
//! [`GitBridge::architecture_ages`]: crate::bridge::GitBridge::architecture_ages
//! [`GitBridge::architecture_removals`]: crate::bridge::GitBridge::architecture_removals

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_kernel::{CallOptions, CancellationToken};

use super::AppStore;
use crate::architecture::{
    AGE_WINDOW_DAYS, ArchAges, ArchBaseline, ArchBaselines, ArchModel, ArchRemovals, BaselineState,
    CHANGES_HIDDEN, DAY_MS, ElementId, Override, Since, Status, StatusFilter, compare, demo_ages,
    demo_baseline, demo_baselines, demo_head_model, demo_removals, resolve_auto, rev_of,
    since_sentence, since_text,
};
use crate::bridge::BridgeResult;
use crate::state::{TabKind, ToastOptions};

/// The sentence of a saved-model baseline in a folder where nothing is saved.
const NOTHING_SAVED: &str = "Nothing is saved in this folder's .gitaverse/architecture.json.";

/// What a comparison was computed from.
#[derive(Clone)]
pub(super) struct CompareInputs {
    base: Arc<ArchModel>,
    model: Arc<ArchModel>,
    overrides: Arc<BTreeMap<ElementId, Override>>,
}

impl CompareInputs {
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.base, &other.base)
            && Arc::ptr_eq(&self.model, &other.model)
            && Arc::ptr_eq(&self.overrides, &other.overrides)
    }
}

/// Which of a tab's tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    History,
    Baseline,
    Removals,
}

/// The most removed parts one search of the history asks about (`architecture.removals` takes
/// at most 2,000 ids).
const MAX_REMOVAL_IDS: usize = 2_000;

/// The commit a choice stands for in the Since menu's commits, when they say.
fn commit_of(since: &Since, b: Option<&ArchBaselines>) -> Option<(String, i64)> {
    let b = b?;
    let c = match since {
        Since::LastCommit => b.head.as_ref(),
        Since::CommitsAgo(n) => b.commits_ago.get(n),
        Since::DaysAgo(n) => b.days_ago.get(n),
        Since::Tag(t) => b.tags.iter().find(|x| x.name == *t).map(|x| &x.commit),
        _ => None,
    }?;
    Some((c.oid.clone(), c.time_ms))
}

/// `new` unless it equals `old`, which is then kept (the same `Arc`).
fn keep<T: PartialEq>(old: Option<&Arc<T>>, new: T) -> Arc<T> {
    match old {
        Some(o) if **o == new => Arc::clone(o),
        _ => Arc::new(new),
    }
}

impl AppStore {
    // ------------------------------------------------------------------ plumbing

    /// A new token for the `work` of `key`, the earlier one cancelled; `None` once disposed.
    fn arch_work_token(&self, key: &str, work: Work) -> Option<CancellationToken> {
        let token = CancellationToken::new();
        let previous = {
            let mut inner = self.inner();
            if inner.disposed {
                return None;
            }
            let map = match work {
                Work::History => &mut inner.arch.history,
                Work::Baseline => &mut inner.arch.baseline,
                Work::Removals => &mut inner.arch.removals,
            };
            map.insert(key.to_owned(), token.clone())
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(previous) = previous {
            previous.cancel();
        }
        Some(token)
    }

    /// Cancels the running `work` of `key`.
    fn cancel_arch_work(&self, key: &str, work: Work) {
        let token = {
            let mut inner = self.inner();
            match work {
                Work::History => inner.arch.history.remove(key),
                Work::Baseline => inner.arch.baseline.remove(key),
                Work::Removals => inner.arch.removals.remove(key),
            }
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(token) = token {
            token.cancel();
        }
    }

    /// Whether the folder of `key` is a repository a tab shows (the demo's is one too).
    fn arch_is_repository(&self, key: &str) -> bool {
        self.arch_demo(key)
            || self
                .state()
                .tabs
                .iter()
                .any(|t| t.kind == TabKind::Repo && t.path.as_deref() == Some(key))
    }

    // ------------------------------------------------------------------ history

    /// A model of `key` is ready: notes whether it is a repository, loads its history (the
    /// demo's is written by hand), and decides the default baseline when it can.
    pub(super) fn arch_after_discovery(&self, key: &str) {
        let repository = self.arch_is_repository(key);
        self.edit_arch(key, |v| {
            if v.repository == repository {
                return false;
            }
            v.repository = repository;
            true
        });
        if self.arch_demo(key) {
            self.arch_demo_history(key);
        } else if repository {
            self.load_arch_history(key);
        }
        self.arch_resolve_auto(key, false);
    }

    /// The demo's history at the store's time: the menu's commits, HEAD's model and the ages.
    fn arch_demo_history(&self, key: &str) {
        let now = self.now_ms();
        let baselines = demo_baselines(now);
        let head = demo_head_model();
        let ages = demo_ages(now);
        self.edit_arch(key, |v| {
            v.baselines = Some(keep(v.baselines.as_ref(), baselines));
            v.head_model = Some(keep(v.head_model.as_ref(), head));
            v.ages = Some(keep(v.ages.as_ref(), ages));
            true
        });
        self.relayout(key);
    }

    /// Loads the history of the repository of `key`: the menu's commits (then the ages, when
    /// HEAD is young enough) and the model of HEAD, superseding a running load.
    pub(super) fn load_arch_history(&self, key: &str) {
        let Some(bridge) = self.deps.bridge.clone().filter(|_| !self.arch_demo(key)) else {
            return;
        };
        let Some(token) = self.arch_work_token(key, Work::History) else {
            return;
        };
        let baselines =
            bridge.architecture_baselines(key.to_owned(), CallOptions::with_cancel(token.clone()));
        let head = bridge.architecture_at(
            key.to_owned(),
            "HEAD".to_owned(),
            CallOptions::with_cancel(token.clone()),
        );
        let me = self.me.clone();
        let (k, t) = (key.to_owned(), token.clone());
        self.spawn(async move {
            let result = baselines.await;
            if let Some(store) = me.upgrade() {
                store.arch_baselines_arrived(&k, &t, result);
            }
        });
        let me = self.me.clone();
        let k = key.to_owned();
        self.spawn(async move {
            let result = head.await;
            if let Some(store) = me.upgrade() {
                store.arch_head_arrived(&k, &token, result);
            }
        });
    }

    /// The menu's commits of `key` arrived: they are kept, the default baseline is decided, and
    /// the ages are asked for when HEAD's commit is less than 90 days old.
    fn arch_baselines_arrived(
        &self,
        key: &str,
        token: &CancellationToken,
        result: BridgeResult<ArchBaselines>,
    ) {
        if token.is_cancelled() {
            return;
        }
        let young = match result {
            Ok(b) => {
                let now = self.now_ms();
                let young = b.head.as_ref().is_some_and(|h| {
                    now.saturating_sub(h.time_ms) < AGE_WINDOW_DAYS.saturating_mul(DAY_MS)
                });
                self.edit_arch(key, |v| {
                    let kept = keep(v.baselines.as_ref(), b);
                    let changed = !v.baselines.as_ref().is_some_and(|o| Arc::ptr_eq(o, &kept));
                    v.baselines = Some(kept);
                    changed
                });
                young
            }
            Err(e) => {
                tracing::debug!(code = %e.code, "ui.store.archBaselinesUnread");
                false
            }
        };
        self.arch_resolve_auto(key, true);
        if young {
            self.load_arch_ages(key, token);
        }
    }

    /// The model of HEAD of `key` arrived: a part it lacks is not committed yet.
    fn arch_head_arrived(
        &self,
        key: &str,
        token: &CancellationToken,
        result: BridgeResult<ArchBaseline>,
    ) {
        if token.is_cancelled() {
            return;
        }
        match result {
            Ok(b) => {
                let model = b.model;
                let changed = self.edit_arch(key, |v| {
                    let same = v
                        .head_model
                        .as_ref()
                        .is_some_and(|o| Arc::ptr_eq(o, &model) || **o == *model);
                    if same {
                        return false;
                    }
                    v.head_model = Some(Arc::clone(&model));
                    true
                });
                if changed {
                    self.relayout(key);
                }
            }
            Err(e) => tracing::debug!(code = %e.code, "ui.store.archHeadUnread"),
        }
    }

    /// Asks for the ages of the young parts of `key` (part of the history load `token`).
    fn load_arch_ages(&self, key: &str, token: &CancellationToken) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let pending =
            bridge.architecture_ages(key.to_owned(), CallOptions::with_cancel(token.clone()));
        let me = self.me.clone();
        let (key, token) = (key.to_owned(), token.clone());
        self.spawn(async move {
            let result = pending.await;
            if let Some(store) = me.upgrade() {
                store.arch_ages_arrived(&key, &token, result);
            }
        });
    }

    /// The ages of `key` arrived (a failure leaves none and is logged).
    fn arch_ages_arrived(
        &self,
        key: &str,
        token: &CancellationToken,
        result: BridgeResult<ArchAges>,
    ) {
        if token.is_cancelled() {
            return;
        }
        match result {
            Ok(ages) => {
                let changed = self.edit_arch(key, |v| {
                    if v.ages.as_deref() == Some(&ages) {
                        return false;
                    }
                    v.ages = Some(Arc::new(ages));
                    true
                });
                if changed {
                    self.relayout(key);
                }
            }
            Err(e) => tracing::warn!(code = %e.code, "ui.store.archAgesUnread"),
        }
    }

    /// Decides [`Since::Auto`] of `key` when it can: the saved model when one is saved, nothing
    /// in a folder without a repository, else once the menu's commits are `known` (answered, or
    /// failed) 30 days ago when the history is that old, else nothing.
    fn arch_resolve_auto(&self, key: &str, known: bool) {
        let s = self.state();
        let Some(v) = s.architecture.views.get(key) else {
            return;
        };
        if v.since != Since::Auto || v.model.is_none() {
            return;
        }
        let saved = v.saved_document.is_some();
        let waiting = !saved && v.repository && v.baselines.is_none() && !known;
        if waiting && !self.arch_demo(key) {
            return;
        }
        let since = resolve_auto(saved, v.baselines.as_deref());
        drop(s);
        self.choose_arch_since(key, since, false);
    }

    // ------------------------------------------------------------------ Since

    /// The Since choice of the active tab's Architecture (ui-spec.md section 8): the saved model,
    /// the last commit, some commits or days back, a tag, a typed revision, or nothing. Its
    /// baseline is read (superseding a running read) while the diagrams stay usable; the live
    /// region then says what changed ("Since 7 days ago: 1 new, 1 changed, 1 removed.").
    pub fn set_arch_since(&self, since: Since) {
        let Some(key) = self.arch_key() else {
            return;
        };
        self.choose_arch_since(&key, since, true);
    }

    /// Chooses `since` for `key`; `explicit` when the user chose it (the live region speaks).
    fn choose_arch_since(&self, key: &str, since: Since, explicit: bool) {
        let s = self.state();
        let Some(v) = s.architecture.views.get(key) else {
            return;
        };
        let since = if since == Since::Auto {
            resolve_auto(v.saved_document.is_some(), v.baselines.as_deref())
        } else {
            since
        };
        let baselines = v.baselines.clone();
        let head = v.head_model.clone();
        let saved = v.saved_document.clone();
        let old_base = v.baseline_model.clone();
        drop(s);
        let label = since_text(&since);
        match &since {
            Since::Auto | Since::Nothing => {
                self.cancel_arch_work(key, Work::Baseline);
                self.inner().arch.compared.remove(key);
                self.edit_arch(key, |v| {
                    v.since = Since::Nothing;
                    v.baseline = BaselineState::None;
                    v.baseline_model = None;
                    v.diff = None;
                    v.merged = None;
                    v.diff_label = None;
                    v.status_filter = StatusFilter::All;
                    v.menu = None;
                    if explicit {
                        CHANGES_HIDDEN.clone_into(&mut v.announce);
                        v.announce_error = false;
                    }
                    true
                });
                self.relayout(key);
            }
            Since::Saved => {
                self.cancel_arch_work(key, Work::Baseline);
                match saved {
                    Some(doc) => {
                        let model = keep(old_base.as_ref(), doc.model.clone());
                        self.arch_baseline_ready(key, &since, label, None, None, model, explicit);
                    }
                    None => self.arch_baseline_unavailable(key, &since, NOTHING_SAVED),
                }
            }
            Since::LastCommit if head.is_some() => {
                self.cancel_arch_work(key, Work::Baseline);
                let commit = commit_of(&since, baselines.as_deref());
                let (oid, time) = commit.map_or((None, None), |(o, t)| (Some(o), Some(t)));
                if let Some(model) = head {
                    self.arch_baseline_ready(key, &since, label, oid, time, model, explicit);
                }
            }
            _ => match rev_of(&since, baselines.as_deref()) {
                Err(why) => {
                    self.cancel_arch_work(key, Work::Baseline);
                    self.arch_baseline_unavailable(key, &since, why);
                }
                Ok(None) => {}
                Ok(Some(rev)) => self.read_arch_baseline(key, since, rev, explicit),
            },
        }
    }

    /// Reads the baseline `rev` of `key` for the choice `since` (the demo's is written by hand).
    fn read_arch_baseline(&self, key: &str, since: Since, rev: String, explicit: bool) {
        let label = since_text(&since);
        if self.arch_demo(key) || self.deps.bridge.is_none() {
            let commit = commit_of(&since, Some(&demo_baselines(self.now_ms())));
            let (oid, time) = commit.map_or((None, None), |(o, t)| (Some(o), Some(t)));
            let model = if since == Since::LastCommit {
                demo_head_model()
            } else {
                demo_baseline()
            };
            let model = {
                let s = self.state();
                let old = s
                    .architecture
                    .views
                    .get(key)
                    .and_then(|v| v.baseline_model.clone());
                keep(old.as_ref(), model)
            };
            self.arch_baseline_ready(key, &since, label, oid, time, model, explicit);
            return;
        }
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let Some(token) = self.arch_work_token(key, Work::Baseline) else {
            return;
        };
        self.edit_arch(key, |v| {
            v.since = since.clone();
            v.baseline = BaselineState::Loading;
            v.menu = None;
            true
        });
        let pending =
            bridge.architecture_at(key.to_owned(), rev, CallOptions::with_cancel(token.clone()));
        let me = self.me.clone();
        let key = key.to_owned();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            let current = store
                .state()
                .architecture
                .views
                .get(&key)
                .is_some_and(|v| v.since == since);
            if !current {
                return;
            }
            match result {
                Ok(b) => {
                    let model = {
                        let s = store.state();
                        let old = s
                            .architecture
                            .views
                            .get(&key)
                            .and_then(|v| v.baseline_model.clone());
                        match old {
                            Some(o) if Arc::ptr_eq(&o, &b.model) || *o == *b.model => o,
                            _ => b.model,
                        }
                    };
                    store.arch_baseline_ready(
                        &key,
                        &since,
                        label,
                        Some(b.oid),
                        Some(b.time_ms),
                        model,
                        explicit,
                    );
                }
                Err(e) if e.code == "Cancelled" => {}
                Err(e) => store.arch_baseline_unavailable(&key, &since, &e.message),
            }
        });
    }

    /// The baseline of `key` for `since` is `model`: it is compared and laid out (a transition).
    #[expect(
        clippy::too_many_arguments,
        reason = "the parts of a baseline as the bridge answers them, kept apart for the view"
    )]
    fn arch_baseline_ready(
        &self,
        key: &str,
        since: &Since,
        label: String,
        oid: Option<String>,
        time_ms: Option<i64>,
        model: Arc<ArchModel>,
        explicit: bool,
    ) {
        self.edit_arch(key, |v| {
            v.since = since.clone();
            v.baseline = BaselineState::Ready {
                label: label.clone(),
                oid,
                time_ms,
            };
            v.baseline_model = Some(model);
            v.diff_label = Some(label);
            v.menu = None;
            true
        });
        self.arch_recompare(key);
        if explicit {
            self.edit_arch(key, |v| {
                v.announce = since_sentence(v);
                v.announce_error = false;
                true
            });
        }
        self.relayout(key);
    }

    /// The baseline of `key` for `since` cannot be read: the reason is shown and spoken, and the
    /// changes are hidden.
    fn arch_baseline_unavailable(&self, key: &str, since: &Since, why: &str) {
        self.inner().arch.compared.remove(key);
        self.edit_arch(key, |v| {
            v.since = since.clone();
            v.baseline = BaselineState::Unavailable(why.to_owned());
            v.baseline_model = None;
            v.diff = None;
            v.merged = None;
            v.diff_label = None;
            v.status_filter = StatusFilter::All;
            v.menu = None;
            why.clone_into(&mut v.announce);
            v.announce_error = true;
            true
        });
        self.relayout(key);
        self.error(why.to_owned(), ToastOptions::with_icon("history"));
    }

    /// Compares the baseline of `key` with its shown model when either (or the corrections)
    /// changed since the last comparison, off the store's lock; the same inputs, or a result
    /// equal to the last, keep the same `Arc`s. Returns whether the comparison changed. Then,
    /// for the comparison as it stands, asks which commits removed its removed parts when that
    /// was not asked yet ([`arch_ask_removals`](Self::arch_ask_removals)).
    pub(super) fn arch_recompare(&self, key: &str) -> bool {
        let changed = self.arch_compare(key);
        self.arch_ask_removals(key);
        changed
    }

    /// The comparison of [`arch_recompare`](Self::arch_recompare).
    fn arch_compare(&self, key: &str) -> bool {
        let s = self.state();
        let Some(v) = s.architecture.views.get(key) else {
            return false;
        };
        let (Some(base), Some(model)) = (v.baseline_model.clone(), v.model.clone()) else {
            return false;
        };
        let inputs = CompareInputs {
            base,
            model,
            overrides: Arc::clone(&v.overrides),
        };
        let same = v.diff.is_some()
            && self
                .inner()
                .arch
                .compared
                .get(key)
                .is_some_and(|c| c.same(&inputs));
        if same {
            return false;
        }
        let (diff, merged) = compare(&inputs.base, &inputs.overrides, &inputs.model);
        let diff = keep(v.diff.as_ref(), diff);
        let merged = keep(v.merged.as_ref(), merged);
        drop(s);
        let mut changed = false;
        self.update_with_inner(|s, inner| {
            let Some(v) = s.architecture.views.get_mut(key) else {
                return false;
            };
            let current = v
                .baseline_model
                .as_ref()
                .is_some_and(|b| Arc::ptr_eq(b, &inputs.base))
                && v.model
                    .as_ref()
                    .is_some_and(|m| Arc::ptr_eq(m, &inputs.model));
            if !current {
                return false;
            }
            inner.arch.compared.insert(key.to_owned(), inputs);
            changed = !v.diff.as_ref().is_some_and(|d| Arc::ptr_eq(d, &diff))
                || !v.merged.as_ref().is_some_and(|m| Arc::ptr_eq(m, &merged));
            v.diff = Some(diff);
            v.merged = Some(merged);
            changed
        });
        changed
    }

    // ------------------------------------------------------------------ removed by

    /// With a comparison of `key` with a commit on a repository tab that has removed parts, asks
    /// once for that commit and those parts which commit removed each one
    /// ([`GitBridge::architecture_removals`], the owner's decision D8 of 2026-12-17; the demo
    /// answers from its own history). Never on a folder tab, never with the saved model as the
    /// baseline (it has no commit). A newer question supersedes a running one; a failure is
    /// logged and changes nothing.
    ///
    /// [`GitBridge::architecture_removals`]: crate::bridge::GitBridge::architecture_removals
    fn arch_ask_removals(&self, key: &str) {
        let asked = {
            let s = self.state();
            let Some(v) = s.architecture.views.get(key) else {
                return;
            };
            let base = match (&v.since, &v.baseline) {
                (Since::Saved, _) => None,
                (_, BaselineState::Ready { oid: Some(oid), .. }) => Some(oid.clone()),
                _ => None,
            };
            let Some(base) = base.filter(|_| v.repository) else {
                return;
            };
            let Some(diff) = v.diff.as_deref() else {
                return;
            };
            let ids: Vec<ElementId> = diff
                .changes
                .iter()
                .filter(|(_, c)| c.status == Status::Removed)
                .map(|(id, _)| id.clone())
                .take(MAX_REMOVAL_IDS)
                .collect();
            if ids.is_empty() {
                return;
            }
            (base, ids)
        };
        {
            let mut inner = self.inner();
            if inner.arch.removals_asked.get(key) == Some(&asked) {
                return;
            }
            inner
                .arch
                .removals_asked
                .insert(key.to_owned(), asked.clone());
        }
        let (base, ids) = asked;
        if self.arch_demo(key) {
            let answer = demo_removals(&base, &ids, self.now_ms());
            self.arch_removals_ready(key, answer);
            return;
        }
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let Some(token) = self.arch_work_token(key, Work::Removals) else {
            return;
        };
        let pending = bridge.architecture_removals(
            key.to_owned(),
            base,
            ids,
            CallOptions::with_cancel(token.clone()),
        );
        let me = self.me.clone();
        let key = key.to_owned();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            match result {
                Ok(answer) => store.arch_removals_ready(&key, answer),
                Err(e) if e.code == "Cancelled" => {}
                Err(e) => tracing::warn!(code = %e.code, "ui.store.archRemovalsUnread"),
            }
        });
    }

    /// The commits that removed the removed parts of `key` arrived (the same answer keeps the
    /// same `Arc`).
    fn arch_removals_ready(&self, key: &str, answer: ArchRemovals) {
        self.edit_arch(key, |v| {
            if v.removals.as_deref() == Some(&answer) {
                return false;
            }
            v.removals = Some(Arc::new(answer));
            true
        });
    }

    // ------------------------------------------------------------------ status

    /// The outline's status chips (and the legend's status entries): what the diagram shows at
    /// full strength. It lays nothing out: it only changes the highlight, which fades.
    pub fn set_arch_status_filter(&self, filter: StatusFilter) {
        self.touch_active_arch(|v| {
            if v.status_filter == filter {
                return false;
            }
            v.status_filter = filter;
            true
        });
    }

    /// The legend's **Show removed**: removed parts are drawn in their places, or left out and
    /// the others close the gap (a transition).
    pub fn set_arch_show_removed(&self, on: bool) {
        let changed = self.touch_active_arch(|v| {
            if v.show_removed == on {
                return false;
            }
            v.show_removed = on;
            true
        });
        if let Some(key) = changed {
            self.relayout(&key);
        }
    }

    /// `]` and `[`: moves the keyboard's part to the next (or previous) drawn part that is new,
    /// changed or removed, in the layout's order, wrapping; from no part, to the first (or
    /// last).
    pub fn arch_next_change(&self, forward: bool) {
        let next = {
            let s = self.state();
            let Some(v) = s.active_architecture() else {
                return;
            };
            let Some(layout) = v.layout.as_deref() else {
                return;
            };
            let order: Vec<usize> = layout
                .lanes
                .iter()
                .flat_map(|l| l.nodes.iter().copied())
                .collect();
            let changed: Vec<usize> = order
                .iter()
                .enumerate()
                .filter(|(_, i)| {
                    layout
                        .nodes
                        .get(**i)
                        .is_some_and(|n| n.id.is_some() && n.status.is_some())
                })
                .map(|(pos, _)| pos)
                .collect();
            let at = v
                .cursor
                .as_ref()
                .and_then(|c| layout.node_of(c))
                .and_then(|i| order.iter().position(|x| *x == i));
            let pick = if forward {
                at.and_then(|a| changed.iter().find(|p| **p > a))
                    .or_else(|| changed.first())
            } else {
                at.and_then(|a| changed.iter().rev().find(|p| **p < a))
                    .or_else(|| changed.last())
            };
            pick.and_then(|p| order.get(*p))
                .and_then(|i| layout.nodes.get(*i))
                .and_then(|n| n.id.clone())
        };
        if next.is_some() {
            self.set_arch_cursor(next);
        }
    }
}
