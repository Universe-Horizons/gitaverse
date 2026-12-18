//! Flows with Claude on the Flows tab (Rust addition, F-200; ADR-0007 and ADR-0009): the run
//! with its consent dialog and cards, the result found earlier, the flow shown, the selected
//! and the keyboard's message, and the sequence's layout as state.
//!
//! Nothing is sent before the user presses Send in the consent dialog: [`AppStore::find_flows`]
//! only prepares (local) and opens the dialog with the exact prompt already loaded (local); the
//! run starts at once only when the cache answers it, which sends nothing (flows ask before
//! every request that sends, ADR-0009).
//! A second Find while one runs does nothing. Flows are offered for git repositories only; on
//! a folder tab Find only says why. The demo shows its two hand-written flows
//! ([`demo_flows`]) without a bridge call. A result found earlier is looked up when the Flows
//! tab first shows a repository's model ([`GitBridge::architecture_flows_cached`]: nothing is
//! sent), and it shows with its date.
//!
//! The flows of a result join the shown model ([`shown_model`]), so the diagrams, the outline,
//! Save and Export see them, and a new discovery keeps those whose parts still exist.
//!
//! Only one consent dialog is open at a time: Find while the analysis waits for consent, and
//! Analyse while flows wait for it, are refused with a toast.
//!
//! [`GitBridge::architecture_flows_cached`]: crate::GitBridge::architecture_flows_cached

use std::sync::Arc;

use gitaverse_kernel::{CallOptions, CancellationToken};

use super::AppStore;
use crate::analysis::{AnalysisError, AnalysisErrorKind, AnalysisSettingChange, Move, Phase};
use crate::architecture::{
    ArchAges, ArchFlows, ArchFlowsPlan, ArchModel, ArchView, CANCELLED_SENT_TEXT,
    CANCELLED_UNSENT_TEXT, Diagram, FLOWS_NEEDS_GIT_TEXT, FlowLayout, FlowRow, FlowsStatus,
    ModelDiff, ONE_CONSENT_TEXT, demo_flows, flow_layout, flows_phase_label, found_flows,
    shown_flow, shown_model, tab_flows,
};
use crate::state::{AnalysisStatus, AppState, Modal, ToastOptions};

/// What a sequence's layout was computed from: the shown model, the comparison and its label,
/// the history that dates the parts, and the flow shown.
#[derive(Clone)]
pub(super) struct FlowInputs {
    model: Arc<ArchModel>,
    diff: Option<Arc<ModelDiff>>,
    label: Option<String>,
    head: Option<Arc<ArchModel>>,
    ages: Option<Arc<ArchAges>>,
    flow: usize,
}

fn same_arc<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

impl FlowInputs {
    /// The inputs of `view`'s sequence: `None` off the Flows tab and without a model.
    fn of(view: &ArchView) -> Option<Self> {
        if view.diagram != Diagram::Flows {
            return None;
        }
        Some(Self {
            model: Arc::clone(view.model.as_ref()?),
            diff: view.diff.clone(),
            label: view.diff_label.clone(),
            head: view.head_model.clone(),
            ages: view.ages.clone(),
            flow: view.flows.flow,
        })
    }

    fn same(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                Arc::ptr_eq(&a.model, &b.model)
                    && same_arc(a.diff.as_ref(), b.diff.as_ref())
                    && same_arc(a.head.as_ref(), b.head.as_ref())
                    && same_arc(a.ages.as_ref(), b.ages.as_ref())
                    && a.label == b.label
                    && a.flow == b.flow
            }
            _ => false,
        }
    }
}

/// Why flows are turned off by the settings `s` holds, when it holds them.
fn turned_off(s: &AppState) -> Option<&'static str> {
    crate::architecture::flows_turned_off(s)
}

/// "Flows ready: 2 flows, 3 dropped".
fn flows_ready_text(r: &ArchFlows) -> String {
    let n = r.flows.len();
    let dropped = r.dropped.total();
    format!(
        "Flows ready: {n} {}{}",
        if n == 1 { "flow" } else { "flows" },
        if dropped > 0 {
            format!(", {dropped} dropped")
        } else {
            String::new()
        }
    )
}

impl AppStore {
    // ------------------------------------------------------------------ plumbing

    /// A new token for the flows run of `key` (prepare or send), the earlier one cancelled;
    /// `None` once disposed.
    fn flows_token(&self, key: &str) -> Option<CancellationToken> {
        let token = CancellationToken::new();
        let previous = {
            let mut inner = self.inner();
            if inner.disposed {
                return None;
            }
            inner.arch.flows.insert(key.to_owned(), token.clone())
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(previous) = previous {
            previous.cancel();
        }
        Some(token)
    }

    /// Cancels the flows run of `key`.
    fn cancel_flows_token(&self, key: &str) {
        let token = self.inner().arch.flows.remove(key);
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(token) = token {
            token.cancel();
        }
    }

    /// Whether the flows consent dialog of `key` may open in `s`: its tab is the active one and
    /// no other dialog is open.
    fn flows_dialog_may_open(s: &AppState, key: &str) -> bool {
        s.modal.is_none() && s.architecture_key().as_deref() == Some(key)
    }

    /// The shown model of `key` again, after the flows it shows changed: the discovered model,
    /// the saved document's cited flows, the flows found, then the corrections. Compared and
    /// laid out again when it differs.
    fn refresh_shown_model(&self, key: &str) {
        let s = self.state();
        let Some(v) = s.architecture.views.get(key) else {
            return;
        };
        let Some(raw) = v.raw.clone() else {
            return;
        };
        let (model, orphans) = shown_model(
            &raw,
            v.saved_document.as_ref().map(|d| &d.model),
            found_flows(v),
            &v.overrides,
        );
        if v.model.as_deref() == Some(&model) {
            return;
        }
        drop(s);
        let model = Arc::new(model);
        self.edit_arch(key, |v| {
            v.model = Some(model);
            v.orphans = orphans;
            true
        });
        self.arch_recompare(key);
        self.relayout(key);
    }

    /// Computes the sequence of the flow `key` shows on its Flows tab, off the state lock, when
    /// what it depends on changed ([`FlowInputs`]); identical inputs keep the same `Arc`, and a
    /// layout equal to the shown one keeps it too. Off the Flows tab there is none. A hover or
    /// a keyboard part that is no participant of the new sequence is let go of, and so is a
    /// selected or keyboard message that is no message of it.
    pub(super) fn reflow(&self, key: &str) {
        for _ in 0..3 {
            let s = self.state();
            let Some(v) = s.architecture.views.get(key) else {
                return;
            };
            let inputs = FlowInputs::of(v);
            let same = FlowInputs::same(inputs.as_ref(), self.inner().arch.flow_inputs.get(key));
            if same && v.flows.layout.is_some() == inputs.is_some() {
                return;
            }
            let now = self.now_ms();
            let layout = inputs
                .as_ref()
                .and_then(|_| shown_flow(v))
                .map(|f| flow_layout(v, f, now));
            drop(s);
            let mut done = false;
            self.update_with_inner(|s, inner| {
                let Some(v) = s.architecture.views.get_mut(key) else {
                    done = true;
                    return false;
                };
                if !FlowInputs::same(FlowInputs::of(v).as_ref(), inputs.as_ref()) {
                    // The view changed while the sequence was laid out: lay it out again.
                    return false;
                }
                let layout: Option<Arc<FlowLayout>> = match (layout, &v.flows.layout) {
                    (Some(new), Some(old)) if **old == new => Some(Arc::clone(old)),
                    (new, _) => new.map(Arc::new),
                };
                if v.diagram == Diagram::Flows {
                    let drawn = |id: &_| {
                        layout
                            .as_ref()
                            .is_some_and(|l| l.participant_of(id).is_some())
                    };
                    if v.hover.as_ref().is_some_and(|h| !drawn(h)) {
                        v.hover = None;
                    }
                    if v.cursor.as_ref().is_some_and(|c| !drawn(c)) {
                        v.cursor = None;
                    }
                }
                let message = |r: &usize| {
                    layout
                        .as_ref()
                        .is_some_and(|l| l.rows.get(*r).is_some_and(FlowRow::is_message))
                };
                v.flows.step = v.flows.step.filter(message);
                v.flows.step_cursor = v.flows.step_cursor.filter(message);
                v.flows.layout = layout;
                match inputs {
                    Some(ref i) => {
                        inner.arch.flow_inputs.insert(key.to_owned(), i.clone());
                        inner.arch.flows_built += 1;
                    }
                    None => {
                        inner.arch.flow_inputs.remove(key);
                    }
                }
                done = true;
                true
            });
            if done {
                return;
            }
        }
    }

    /// How many sequences the store has laid out (tests read it: a hover, a selected message and
    /// the keyboard never lay one out).
    pub fn flow_layouts_built(&self) -> usize {
        self.inner().arch.flows_built
    }

    // ------------------------------------------------------------------ the run

    /// "Find flows with Claude" (and "Find flows again", "Try again"): prepares what would be
    /// sent (local), then opens the consent dialog with the exact prompt, or starts the run when
    /// the cache answers it (nothing is sent then; flows ask before every request that sends). Does nothing while a run is prepared or sent; on a folder without git, and
    /// while the analysis waits for its own consent, a toast says why. The demo shows its two
    /// hand-written flows at once, without the bridge.
    pub fn find_flows(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let s = self.state();
        let Some(v) = s.architecture.views.get(&key) else {
            return;
        };
        if !v.repository {
            drop(s);
            self.toast(FLOWS_NEEDS_GIT_TEXT, ToastOptions::with_icon("info"));
            return;
        }
        if v.flows.busy() {
            return;
        }
        if matches!(v.flows.status, FlowsStatus::Review(_)) {
            drop(s);
            self.open_flows_consent();
            return;
        }
        if matches!(s.analysis.status, AnalysisStatus::Consent(_)) {
            drop(s);
            self.toast(ONE_CONSENT_TEXT, ToastOptions::with_icon("block"));
            return;
        }
        let Some(model) = v.model.clone() else {
            return;
        };
        if let Some(reason) = turned_off(&s) {
            drop(s);
            self.toast(reason, ToastOptions::with_icon("block"));
            return;
        }
        let excluded: Vec<String> = v.flows.excluded.iter().map(ToString::to_string).collect();
        let keep = v.flows.shown().cloned();
        drop(s);
        if self.arch_demo(&key) {
            self.show_flows(&key, Arc::new(demo_flows()), None, 0);
            return;
        }
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let Some(token) = self.flows_token(&key) else {
            return;
        };
        self.edit_arch(&key, |v| {
            v.flows.status = FlowsStatus::Preparing;
            v.flows.previous = keep;
            v.flows.cancelled_after_send = false;
            v.flows.preview = None;
            "Preparing what will be sent".clone_into(&mut v.announce);
            v.announce_error = false;
            true
        });
        let pending = bridge.architecture_flows_prepare(
            key.clone(),
            model,
            excluded,
            CallOptions::with_cancel(token.clone()),
        );
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            store.on_flows_prepared(&key, result);
        });
    }

    /// A plan arrived: a failure card when flows are off, the consent dialog when consent is
    /// needed, opened with the exact prompt already loaded (local), else the run (a cached
    /// answer, which sends nothing).
    fn on_flows_prepared(&self, key: &str, result: Result<ArchFlowsPlan, AnalysisError>) {
        let plan = match result {
            Ok(plan) => Arc::new(plan),
            Err(e) => {
                self.fail_flows(key, e);
                return;
            }
        };
        if let Some(reason) = plan.enabled.reason() {
            self.fail_flows(key, AnalysisError::new(AnalysisErrorKind::Disabled, reason));
            return;
        }
        let consent = plan.consent.required();
        let mut waiting = false;
        self.update(|s| {
            let open = consent && Self::flows_dialog_may_open(s, key);
            let Some(v) = s.architecture.views.get_mut(key) else {
                return false;
            };
            if v.flows.status != FlowsStatus::Preparing {
                return false;
            }
            waiting = true;
            v.flows.plan = Some(Arc::clone(&plan));
            v.flows.preview = None;
            if consent {
                v.flows.status = FlowsStatus::Review(Arc::clone(&plan));
                "Review what will be sent".clone_into(&mut v.announce);
                v.announce_error = false;
                if open {
                    s.modal = Some(Modal::FlowsConsent);
                }
            }
            true
        });
        if waiting && consent {
            self.load_flows_preview(key, &plan.plan_id);
        }
        if waiting && !consent {
            self.start_flows_run(key, &plan, false);
        }
    }

    /// Sends `plan` for `key` (`accept` records the consent).
    fn start_flows_run(&self, key: &str, plan: &Arc<ArchFlowsPlan>, accept: bool) {
        let Some(bridge) = self.deps.bridge.clone().filter(|_| !self.arch_demo(key)) else {
            return;
        };
        let Some(token) = self.flows_token(key) else {
            return;
        };
        let plan = Arc::clone(plan);
        self.update(|s| {
            if s.modal == Some(Modal::FlowsConsent) && s.architecture_key().as_deref() == Some(key)
            {
                s.modal = None;
            }
            let Some(v) = s.architecture.views.get_mut(key) else {
                return false;
            };
            v.flows.status = FlowsStatus::Running {
                plan: Arc::clone(&plan),
                phase: None,
            };
            v.flows.plan = Some(Arc::clone(&plan));
            v.flows.cancelled_after_send = false;
            v.flows.preview = None;
            "Finding flows".clone_into(&mut v.announce);
            v.announce_error = false;
            true
        });
        let pending = bridge.architecture_flows_run(
            plan.plan_id.to_string(),
            accept,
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
                Ok(r) => store.show_flows(&key, Arc::new(r), None, 0),
                Err(e) if e.kind() == AnalysisErrorKind::ConsentRequired => {
                    // The cache no longer answers it, so it would send: ask, with the prompt.
                    let mut waiting = false;
                    store.update(|s| {
                        let open = Self::flows_dialog_may_open(s, &key);
                        let Some(v) = s.architecture.views.get_mut(&key) else {
                            return false;
                        };
                        v.flows.status = FlowsStatus::Review(Arc::clone(&plan));
                        waiting = true;
                        if open {
                            s.modal = Some(Modal::FlowsConsent);
                        }
                        true
                    });
                    if waiting {
                        store.load_flows_preview(&key, &plan.plan_id);
                    }
                }
                Err(e) => store.fail_flows(&key, e),
            }
        });
    }

    /// Shows the flows `r` on the Flows tab of `key`, from its first flow: found now, or found
    /// earlier at `found_at_ms` with `left_out` flows left out. They join the shown model.
    fn show_flows(&self, key: &str, r: Arc<ArchFlows>, found_at_ms: Option<i64>, left_out: u32) {
        let text = flows_ready_text(&r);
        self.edit_arch(key, |v| {
            v.flows.status = FlowsStatus::Ready(r);
            v.flows.previous = None;
            v.flows.found_at_ms = found_at_ms;
            v.flows.left_out = left_out;
            v.flows.flow = 0;
            v.flows.step = None;
            v.flows.step_cursor = None;
            v.flows.cancelled_after_send = false;
            v.flows.preview = None;
            v.announce = text;
            v.announce_error = false;
            true
        });
        self.refresh_shown_model(key);
        self.reflow(key);
    }

    /// The run of `key` failed: its card, announced as an error; the dialog closes.
    fn fail_flows(&self, key: &str, error: AnalysisError) {
        self.update(|s| {
            if s.modal == Some(Modal::FlowsConsent) && s.architecture_key().as_deref() == Some(key)
            {
                s.modal = None;
            }
            let Some(v) = s.architecture.views.get_mut(key) else {
                return false;
            };
            v.announce.clone_from(&error.message);
            v.announce_error = true;
            v.flows.status = FlowsStatus::Failed(Arc::new(error));
            v.flows.preview = None;
            true
        });
    }

    /// "Review" on the card: opens the consent dialog again while the active tab's flows wait
    /// for consent (refused with a toast while another dialog asks for the analysis's).
    pub fn open_flows_consent(&self) {
        let s = self.state();
        let waiting = s
            .active_architecture()
            .is_some_and(|v| matches!(v.flows.status, FlowsStatus::Review(_)));
        if !waiting {
            return;
        }
        if s.modal == Some(Modal::AnalysisConsent) {
            drop(s);
            self.toast(ONE_CONSENT_TEXT, ToastOptions::with_icon("block"));
            return;
        }
        drop(s);
        self.update(|s| {
            if s.modal == Some(Modal::FlowsConsent) {
                return false;
            }
            s.modal = Some(Modal::FlowsConsent);
            true
        });
    }

    /// "Send" in the flows consent dialog: records the consent and sends the previewed plan.
    pub fn confirm_flows_consent(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let plan = match self.state().active_architecture().map(|v| &v.flows.status) {
            Some(FlowsStatus::Review(plan)) => Arc::clone(plan),
            _ => return,
        };
        self.start_flows_run(&key, &plan, true);
    }

    /// Flips whether `path` is sent, and prepares again (local). The dialog keeps showing the
    /// previous plan until the new one arrives.
    pub fn toggle_flows_exclude(&self, path: &str) {
        let Some(key) = self.arch_key() else {
            return;
        };
        if self.arch_demo(&key) {
            return;
        }
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let s = self.state();
        let Some(v) = s.active_architecture() else {
            return;
        };
        if !matches!(v.flows.status, FlowsStatus::Review(_)) {
            return;
        }
        let Some(model) = v.model.clone() else {
            return;
        };
        let mut excluded = (*v.flows.excluded).clone();
        let path: Arc<str> = Arc::from(path);
        if !excluded.remove(&path) {
            excluded.insert(path);
        }
        drop(s);
        let list: Vec<String> = excluded.iter().map(ToString::to_string).collect();
        let excluded = Arc::new(excluded);
        self.edit_arch(&key, |v| {
            v.flows.excluded = excluded;
            true
        });
        let Some(token) = self.flows_token(&key) else {
            return;
        };
        let pending = bridge.architecture_flows_prepare(
            key.clone(),
            model,
            list,
            CallOptions::with_cancel(token.clone()),
        );
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            match result {
                Ok(plan) => {
                    let plan = Arc::new(plan);
                    let mut shown = false;
                    store.edit_arch(&key, |v| {
                        if !matches!(v.flows.status, FlowsStatus::Review(_)) {
                            return false;
                        }
                        shown = v.flows.preview.is_some();
                        v.flows.status = FlowsStatus::Review(Arc::clone(&plan));
                        v.flows.plan = Some(Arc::clone(&plan));
                        v.flows.preview = None;
                        true
                    });
                    // The prompt shown is always the new plan's.
                    if shown {
                        store.load_flows_preview(&key, &plan.plan_id);
                    }
                }
                Err(e) => store.fail_flows(&key, e),
            }
        });
    }

    /// "Preview exact prompt" in the flows consent dialog (after "Hide prompt"): loads the
    /// prepared prompt's text (local). The dialog opens with it already loaded.
    pub fn preview_flows_prompt(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let plan_id = match self.state().active_architecture().map(|v| &v.flows.status) {
            Some(FlowsStatus::Review(plan)) => Arc::clone(&plan.plan_id),
            _ => return,
        };
        self.load_flows_preview(&key, &plan_id);
    }

    /// Loads the prompt of `key`'s plan `plan_id` while that plan waits for consent: the local
    /// bridge call, nothing is sent. Nothing in the demo.
    fn load_flows_preview(&self, key: &str, plan_id: &str) {
        let Some(bridge) = self.deps.bridge.clone().filter(|_| !self.arch_demo(key)) else {
            return;
        };
        let key = key.to_owned();
        let plan_id = plan_id.to_owned();
        let pending = bridge.architecture_flows_preview(plan_id.clone(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(text) => {
                    store.edit_arch(&key, |v| match &v.flows.status {
                        FlowsStatus::Review(p) if *p.plan_id == plan_id => {
                            v.flows.preview = Some(text);
                            true
                        }
                        _ => false,
                    });
                }
                Err(e) => store.toast(e.message, ToastOptions::error()),
            }
        });
    }

    /// Closes the flows prompt preview.
    pub fn close_flows_preview(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        self.edit_arch(&key, |v| v.flows.preview.take().is_some());
    }

    /// Closes the flows consent dialog without sending: the active tab's flows no longer wait
    /// for consent, and nothing was sent.
    pub(super) fn cancel_flows_consent(&self) {
        let key = self.arch_key();
        if let Some(key) = &key {
            self.cancel_flows_token(key);
        }
        self.update(|s| {
            let open = s.modal == Some(Modal::FlowsConsent);
            if open {
                s.modal = None;
            }
            let review = key
                .as_ref()
                .and_then(|k| s.architecture.views.get_mut(k))
                .filter(|v| matches!(v.flows.status, FlowsStatus::Review(_)))
                .map(|v| {
                    v.flows.status = FlowsStatus::Idle;
                    v.flows.preview = None;
                    "Nothing was sent".clone_into(&mut v.announce);
                    v.announce_error = false;
                })
                .is_some();
            open || review
        });
    }

    /// Cancels the active tab's flows run. Once the request is sent the card says it may still
    /// be charged.
    pub fn cancel_flows(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        self.cancel_flows_token(&key);
        self.update(|s| {
            if s.modal == Some(Modal::FlowsConsent) {
                s.modal = None;
            }
            let Some(v) = s.architecture.views.get_mut(&key) else {
                return false;
            };
            let sent = match &v.flows.status {
                FlowsStatus::Running { phase, .. } => phase.is_some_and(Phase::sent),
                FlowsStatus::Preparing | FlowsStatus::Review(_) => false,
                _ => return false,
            };
            v.flows.status = FlowsStatus::Idle;
            v.flows.preview = None;
            v.flows.cancelled_after_send = sent;
            if sent {
                CANCELLED_SENT_TEXT
            } else {
                CANCELLED_UNSENT_TEXT
            }
            .clone_into(&mut v.announce);
            v.announce_error = false;
            true
        });
    }

    /// "Retry at lower effort" on a failure card: lowers `analysis.effort` one level (saved, and
    /// said in a toast) and finds flows again, which asks for consent again. Never automatic.
    pub fn retry_flows_lower_effort(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let s = self.state();
        let current = match s
            .active_architecture()
            .map(|v| (&v.flows.status, &v.flows.plan))
        {
            Some((FlowsStatus::Failed(_), plan)) => plan
                .as_ref()
                .map(|p| p.effort)
                .or_else(|| s.analysis.settings.as_ref().map(|x| x.effort))
                .unwrap_or_default(),
            _ => return,
        };
        drop(s);
        let Some(lower) = current.lower() else {
            self.info("The effort is already at its lowest.");
            return;
        };
        let change = AnalysisSettingChange::Effort(lower);
        self.set(|s| change.apply(s.analysis.settings.get_or_insert_with(Default::default)));
        self.edit_arch(&key, |v| {
            v.flows.status = FlowsStatus::Idle;
            true
        });
        self.toast(
            format!("Effort set to {}", lower.label()),
            ToastOptions::with_icon("tune"),
        );
        let Some(bridge) = self.deps.bridge.clone().filter(|_| !self.arch_demo(&key)) else {
            self.find_flows();
            return;
        };
        // The core prepares with the saved effort: find once it is saved.
        let repo_id = self.real().map(|r| r.repo_id);
        let pending = bridge.set_analysis_setting(repo_id, change, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let saved = pending.await;
            let Some(store) = me.upgrade() else { return };
            match saved {
                Ok(()) => store.find_flows(),
                Err(e) => store.toast(e.message, ToastOptions::error()),
            }
        });
    }

    /// A flows run reached `phase`: shown on the running card and announced.
    pub(super) fn architecture_flows_progress(&self, plan_id: &str, phase: Phase) {
        self.update(|s| {
            let mut changed = false;
            for v in s.architecture.views.values_mut() {
                if let FlowsStatus::Running { plan, phase: p } = &mut v.flows.status
                    && *plan.plan_id == *plan_id
                    && *p != Some(phase)
                {
                    *p = Some(phase);
                    flows_phase_label(phase).clone_into(&mut v.announce);
                    v.announce_error = false;
                    changed = true;
                }
            }
            changed
        });
    }

    /// Looks up the result found earlier for `key` when its Flows tab shows a repository's model
    /// for the first time and nothing is shown yet: nothing is sent, no file is read. The
    /// result shows with its date and what was left out.
    pub(super) fn lookup_arch_flows(&self, key: &str) {
        let s = self.state();
        let Some(v) = s.architecture.views.get(key) else {
            return;
        };
        if v.diagram != Diagram::Flows
            || !v.repository
            || v.flows.status != FlowsStatus::Idle
            || v.flows.shown().is_some()
        {
            return;
        }
        let Some(model) = v.model.clone() else {
            return;
        };
        drop(s);
        if self.arch_demo(key) {
            return;
        }
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        if !self.inner().arch.flows_looked.insert(key.to_owned()) {
            return;
        }
        let Some(token) = self.flows_token(key) else {
            return;
        };
        let pending = bridge.architecture_flows_cached(
            key.to_owned(),
            model,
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
            let Ok(Some(found)) = result else { return };
            let idle =
                store.state().architecture.views.get(&key).is_some_and(|v| {
                    v.flows.status == FlowsStatus::Idle && v.flows.shown().is_none()
                });
            if idle {
                store.show_flows(
                    &key,
                    Arc::new(found.result),
                    Some(found.made_at_ms),
                    found.left_out,
                );
            }
        });
    }

    // ------------------------------------------------------------------ the flow shown

    /// Shows the flow `index` of the Flows tab's picker ([`tab_flows`]); the selected and the
    /// keyboard's message are cleared.
    pub fn set_arch_flow(&self, index: usize) {
        let changed = self.touch_active_arch(|v| {
            let n = v.model.as_deref().map_or(0, |m| tab_flows(m).len());
            let index = index.min(n.saturating_sub(1));
            if v.flows.flow == index && v.flows.step.is_none() && v.flows.step_cursor.is_none() {
                return false;
            }
            v.flows.flow = index;
            v.flows.step = None;
            v.flows.step_cursor = None;
            true
        });
        if let Some(key) = changed {
            self.reflow(&key);
        }
    }

    /// Selects the message in row `row` of the shown sequence, or nothing; a block's row is not
    /// a message and is passed over. A touch of the diagram: the dots run again.
    pub fn select_flow_step(&self, row: Option<usize>) {
        self.touch_active_arch(|v| {
            let message = |r: &usize| {
                v.flows
                    .layout
                    .as_ref()
                    .is_some_and(|l| l.rows.get(*r).is_some_and(FlowRow::is_message))
            };
            if row.is_some_and(|r| !message(&r)) || v.flows.step == row {
                return false;
            }
            v.flows.step = row;
            true
        });
    }

    /// Moves the keyboard's message up or down the shown sequence, passing over the blocks'
    /// rows: from none to the first message, and it stops at the ends. One keyboard place at a
    /// time: the keyboard's participant is let go of. A touch of the diagram.
    pub fn move_flow_step(&self, dir: Move) {
        self.touch_active_arch(|v| {
            let Some(layout) = v.flows.layout.clone() else {
                return false;
            };
            let messages: Vec<usize> = layout.messages().collect();
            let at = v
                .flows
                .step_cursor
                .and_then(|c| messages.iter().position(|m| *m == c));
            let next = match (at, dir) {
                (None, _) => messages.first().copied(),
                (Some(i), Move::Up | Move::Left) => messages.get(i.saturating_sub(1)).copied(),
                (Some(i), Move::Down | Move::Right) => {
                    messages.get(i + 1).or_else(|| messages.get(i)).copied()
                }
            };
            let Some(next) = next else {
                return false;
            };
            if v.flows.step_cursor == Some(next) {
                return false;
            }
            v.flows.step_cursor = Some(next);
            v.cursor = None;
            true
        });
    }
}
