//! "Analyse with Claude" (Rust addition, ADR-0007): the bottom pane's boards, the run with its
//! consent dialog and status cards, reviewer marks, revealing a claim, and the analysis
//! settings.
//!
//! Nothing is sent before the user presses Analyse in the consent dialog: [`AppStore::analyse`]
//! only prepares (local), and the run starts at once only when the recorded consent covers it.
//! A second Analyse while one runs does nothing. In the demo every board comes from
//! [`crate::demo::analysis_for`] and the store never calls the bridge for analysis.
//!
//! The consent dialog serves flows too ([`crate::consent`]): its actions here (confirm, toggle,
//! preview, close the preview) act on the purpose shown, and only one consent waits at a time.
//!
//! A commit's cached result is looked up when it is selected (a pointer read, no git work); the
//! working copy's only when a board tab opens or Analyse is pressed, debounced, never on
//! watcher events. The API key never enters the state: the settings dialog passes it straight
//! to [`AppStore::save_api_key`] as a [`Secret`].

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, Secret};

use super::{AppStore, Load};
use crate::analysis::{
    Analysis, AnalysisError, AnalysisErrorKind, AnalysisPlan, AnalysisSettingChange,
    AnalysisTarget, ClaimTarget, CliLogin, CliStatus, Effort, Enabled, KeyBackend, KeySource,
    KeyStatus, Mark, Phase, Side, TourPos, claim_target, pr_notes, tour_flat, tour_next, tour_prev,
    tour_step,
};
use crate::architecture::{FlowsStatus, ONE_CONSENT_TEXT};
use crate::demo::{analysis_for, files_for};
use crate::state::{
    AnalysisStatus, AppState, Board, FileArea, FileSource, Modal, Reveal, Selection, ToastOptions,
};
use crate::types::{FileChange, StageState};

/// The debounce of the working copy's cached lookup, in milliseconds.
pub const WIP_LOOKUP_MS: u64 = 500;

fn ready() -> BoxFuture<'static, ()> {
    Box::pin(std::future::ready(()))
}

/// FNV-1a over 64 bits (the working-copy probe; no cryptographic claim).
fn fnv64(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The working-copy probe of `area`: a hash of the status list and the line counts the store
/// already holds (no diff, no file read). A change that keeps every path, status and count is
/// missed by it; Analyse still prepares exactly and the core's cache key covers the content.
pub fn wip_probe(s: &AppState, area: FileArea) -> String {
    let mut text = String::new();
    for f in &s.wip {
        let on_side = match f.st {
            StageState::Partial => true,
            StageState::Staged => area == FileArea::Staged,
            StageState::Unstaged => area == FileArea::Unstaged,
        };
        if on_side {
            text.push_str(&f.p);
            text.push('\u{0}');
            text.push(f.s.letter());
            text.push('\u{0}');
        }
    }
    let stats = match area {
        FileArea::Staged => s.wip_stats.staged.as_ref(),
        FileArea::Unstaged => s.wip_stats.unstaged.as_ref(),
    };
    for st in stats.iter().flat_map(|v| v.iter()) {
        let _ = write!(text, "{}:{}:{};", st.path, st.add, st.del);
    }
    let side = match area {
        FileArea::Staged => "staged",
        FileArea::Unstaged => "unstaged",
    };
    format!("wip-{side}-{:016x}", fnv64(&text))
}

/// The target of the analysis action in `s`: the selected commit, or the working copy's side
/// of the selected file (else the bar's scope; unstaged by default, staged when only staged
/// files exist).
pub fn analysis_target(s: &AppState) -> Option<AnalysisTarget> {
    match &s.sel {
        Selection::Commit(id) => Some(AnalysisTarget::Commit(id.clone())),
        Selection::Wip => {
            if s.wip.is_empty() {
                return None;
            }
            let from_file = s
                .sel_file
                .as_ref()
                .filter(|f| f.src == FileSource::Wip)
                .and_then(|f| f.area);
            let area = from_file.unwrap_or_else(|| match s.tree_ui.wip_scope {
                crate::state::WipScope::Staged => FileArea::Staged,
                _ if s.wip.iter().all(|f| f.st == StageState::Staged) => FileArea::Staged,
                _ => FileArea::Unstaged,
            });
            Some(AnalysisTarget::Wip(area))
        }
    }
}

/// The demo's files of `target`.
fn demo_files(s: &AppState, target: &AnalysisTarget) -> Vec<FileChange> {
    match target {
        AnalysisTarget::Commit(id) => s
            .commit(id)
            .map(|c| files_for(&s.detailed(c)))
            .unwrap_or_default(),
        AnalysisTarget::Wip(area) => s
            .wip
            .iter()
            .filter(|f| match f.st {
                StageState::Partial => true,
                StageState::Staged => *area == FileArea::Staged,
                StageState::Unstaged => *area == FileArea::Unstaged,
            })
            .map(|f| FileChange {
                p: f.p.clone(),
                s: f.s,
            })
            .collect(),
    }
}

/// "Analysis ready: 12 claims, 2 dropped".
fn ready_text(a: &Analysis) -> String {
    let n = a.claim_count();
    let dropped = a.dropped.total();
    format!(
        "Analysis ready: {n} {}{}",
        if n == 1 { "claim" } else { "claims" },
        if dropped > 0 {
            format!(", {dropped} dropped")
        } else {
            String::new()
        }
    )
}

impl AppStore {
    /// The demo's analysis of `target`.
    fn demo_analysis(&self, target: &AnalysisTarget) -> Option<Arc<Analysis>> {
        let s = self.state();
        analysis_for(&demo_files(&s, target), target.clone()).map(Arc::new)
    }

    /// Shows result `a` for target `key`: the boards open on the impact map when the diff was
    /// shown, the tour starts at its first step, and the live region announces it.
    fn show_analysis(&self, key: &str, a: &Arc<Analysis>, announce: bool) {
        let text = ready_text(a);
        self.update(|s| {
            if s.analysis.target_key.as_deref() != Some(key) {
                return false;
            }
            s.analysis.status = AnalysisStatus::Ready(Arc::clone(a));
            s.analysis.previous = None;
            s.analysis.tour_pos = TourPos::default();
            s.analysis.chain = None;
            s.analysis.candidate = None;
            s.analysis.marks = Arc::default();
            if announce {
                s.analysis.announce = text;
                s.analysis.announce_error = false;
                if s.analysis.board == Board::Diff {
                    s.analysis.board = Board::Impact;
                }
            }
            true
        });
        self.spawn(self.load_marks(a));
        self.show_tour_file();
    }

    fn load_marks(&self, a: &Analysis) -> BoxFuture<'static, ()> {
        let Some((real, bridge)) = self.real_bridge() else {
            return ready();
        };
        let key = Arc::clone(&a.result_key);
        let pending = bridge.analysis_marks(real.repo_id, key.to_string(), self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let Ok(marks) = pending.await else { return };
            let Some(store) = me.upgrade() else { return };
            store.update(|s| match s.analysis.shown() {
                Some(a) if a.result_key == key && !marks.is_empty() => {
                    s.analysis.marks = Arc::new(marks);
                    true
                }
                _ => false,
            });
        })
    }

    fn fail_analysis(&self, key: &str, error: AnalysisError) {
        self.update(|s| {
            if s.analysis.target_key.as_deref() != Some(key) {
                return false;
            }
            s.analysis.announce.clone_from(&error.message);
            s.analysis.announce_error = true;
            s.analysis.status = AnalysisStatus::Failed(Arc::new(error));
            if s.modal == Some(Modal::AnalysisConsent) {
                s.modal = None;
            }
            true
        });
    }

    /// "Analyse with Claude": prepares the selected change (local), then opens the consent
    /// dialog, or starts the run when the recorded consent covers it. Does nothing while a run
    /// is being prepared or sent; a disabled analysis says why. The demo shows its analysis at
    /// once, without the bridge.
    pub fn analyse(&self) {
        let s = self.state();
        if s.analysis.busy() {
            self.show_boards();
            return;
        }
        let flows_waiting = s
            .architecture
            .views
            .values()
            .any(|v| matches!(v.flows.status, FlowsStatus::Review(_)));
        if flows_waiting {
            drop(s);
            self.toast(ONE_CONSENT_TEXT, ToastOptions::with_icon("block"));
            return;
        }
        let Some(target) = analysis_target(&s) else {
            self.toast(
                "Select a commit or the working changes to analyse.",
                ToastOptions::with_icon("info"),
            );
            return;
        };
        let key = target.key();
        let Some((real, bridge)) = self.real_bridge() else {
            self.set(|s| {
                s.bottom_open = true;
                s.analysis.target_key = Some(key.clone());
                s.analysis.cancelled_after_send = false;
            });
            match self.demo_analysis(&target) {
                Some(a) => self.show_analysis(&key, &a, true),
                None => self.fail_analysis(
                    &key,
                    AnalysisError::new(AnalysisErrorKind::Other, "This change has no files."),
                ),
            }
            return;
        };
        if let Some(settings) = &s.analysis.settings {
            let off = if !settings.enabled_global {
                Enabled::OffGlobal.reason()
            } else if settings.enabled_repo == Some(false) {
                Enabled::OffRepo.reason()
            } else {
                None
            };
            if let Some(reason) = off {
                self.toast(reason, ToastOptions::with_icon("block"));
                return;
            }
        }
        let excluded: Vec<String> = s
            .analysis
            .excluded
            .iter()
            .map(ToString::to_string)
            .collect();
        let probe = match &target {
            AnalysisTarget::Wip(area) => Some(wip_probe(&s, *area)),
            AnalysisTarget::Commit(_) => None,
        };
        let keep_previous = s.analysis.shown().cloned();
        self.set(|s| {
            s.bottom_open = true;
            if s.analysis.target_key.as_deref() != Some(key.as_str()) {
                s.analysis.excluded = Arc::default();
            }
            s.analysis.target_key = Some(key.clone());
            s.analysis.status = AnalysisStatus::Preparing;
            s.analysis.previous = keep_previous;
            s.analysis.cancelled_after_send = false;
            "Preparing the analysis".clone_into(&mut s.analysis.announce);
            s.analysis.announce_error = false;
        });
        let opts = self.superseding(Load::AnalysisPrepare);
        let token = opts.cancel.clone();
        let pending = bridge.analysis_prepare(real.repo_id, target, excluded, probe, opts);
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            store.on_prepared(&key, result);
        });
    }

    /// A plan arrived: a stated reason when analysis is off or there is no key, the consent
    /// dialog when consent is needed, else the run.
    fn on_prepared(&self, key: &str, result: Result<AnalysisPlan, AnalysisError>) {
        let plan = match result {
            Ok(plan) => Arc::new(plan),
            Err(e) => {
                self.fail_analysis(key, e);
                return;
            }
        };
        if self.state().analysis.target_key.as_deref() != Some(key) {
            return;
        }
        if let Some(reason) = plan.enabled.reason() {
            self.fail_analysis(key, AnalysisError::new(AnalysisErrorKind::Disabled, reason));
            return;
        }
        if let Some(k) = plan.key.as_ref().filter(|k| !k.has_key()) {
            self.update(|s| {
                s.analysis.key_status = Some(k.clone());
                false
            });
            self.fail_analysis(
                key,
                AnalysisError::new(
                    AnalysisErrorKind::NoKey,
                    "Add an Anthropic API key in the analysis settings, or set ANTHROPIC_API_KEY.",
                ),
            );
            return;
        }
        let consent = plan.consent.required() && !plan.cached;
        self.set(|s| {
            s.analysis.plan = Some(Arc::clone(&plan));
            s.analysis.preview = None;
            if consent {
                s.analysis.status = AnalysisStatus::Consent(Arc::clone(&plan));
                "Review what will be sent".clone_into(&mut s.analysis.announce);
                s.modal = Some(Modal::AnalysisConsent);
            }
        });
        if !consent {
            self.start_run(key, &plan, false);
        }
    }

    fn start_run(&self, key: &str, plan: &Arc<AnalysisPlan>, accept: bool) {
        let Some((real, bridge)) = self.real_bridge() else {
            return;
        };
        let plan = Arc::clone(plan);
        self.set(|s| {
            s.analysis.status = AnalysisStatus::Running {
                plan: Arc::clone(&plan),
                phase: None,
            };
            s.analysis.cancelled_after_send = false;
            "Analysis started".clone_into(&mut s.analysis.announce);
            s.analysis.announce_error = false;
            if s.modal == Some(Modal::AnalysisConsent) {
                s.modal = None;
            }
        });
        let opts = self.superseding(Load::AnalysisRun);
        let token = opts.cancel.clone();
        let pending = bridge.analysis_run(real.repo_id, plan.plan_id.to_string(), accept, opts);
        let me = self.me.clone();
        let key = key.to_owned();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            match result {
                Ok(a) => store.show_analysis(&key, &Arc::new(a), true),
                Err(e) if e.kind() == AnalysisErrorKind::ConsentRequired => {
                    // The recorded consent no longer covers it: ask.
                    store.set(|s| {
                        s.analysis.status = AnalysisStatus::Consent(Arc::clone(&plan));
                        s.modal = Some(Modal::AnalysisConsent);
                    });
                }
                Err(e) => store.fail_analysis(&key, e),
            }
        });
    }

    /// "Analyse" in the consent dialog: records the consent and sends the previewed plan. With
    /// the flows consent open, "Send" there ([`confirm_flows_consent`](Self::confirm_flows_consent)).
    pub fn confirm_consent(&self) {
        if self.state().modal == Some(Modal::FlowsConsent) {
            self.confirm_flows_consent();
            return;
        }
        let s = self.state();
        let (AnalysisStatus::Consent(plan), Some(key)) =
            (&s.analysis.status, s.analysis.target_key.clone())
        else {
            return;
        };
        let plan = Arc::clone(plan);
        self.start_run(&key, &plan, true);
    }

    /// Flips whether `path` is sent, and prepares again (local). The dialog keeps showing the
    /// previous plan until the new one arrives. With the flows consent open, it flips the path
    /// there ([`toggle_flows_exclude`](Self::toggle_flows_exclude)).
    pub fn toggle_exclude(&self, path: &str) {
        if self.state().modal == Some(Modal::FlowsConsent) {
            self.toggle_flows_exclude(path);
            return;
        }
        let Some((real, bridge)) = self.real_bridge() else {
            return;
        };
        let s = self.state();
        let (AnalysisStatus::Consent(plan), Some(key)) =
            (&s.analysis.status, s.analysis.target_key.clone())
        else {
            return;
        };
        let target = plan.target.clone();
        let mut excluded = (*s.analysis.excluded).clone();
        let path: Arc<str> = Arc::from(path);
        if !excluded.remove(&path) {
            excluded.insert(path);
        }
        let list: Vec<String> = excluded.iter().map(ToString::to_string).collect();
        self.set(|s| s.analysis.excluded = Arc::new(excluded));
        let probe = match &target {
            AnalysisTarget::Wip(area) => Some(wip_probe(&s, *area)),
            AnalysisTarget::Commit(_) => None,
        };
        let opts = self.superseding(Load::AnalysisPrepare);
        let token = opts.cancel.clone();
        let pending = bridge.analysis_prepare(real.repo_id, target, list, probe, opts);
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
                    store.update(|s| {
                        if s.analysis.target_key.as_deref() != Some(key.as_str())
                            || !matches!(s.analysis.status, AnalysisStatus::Consent(_))
                        {
                            return false;
                        }
                        s.analysis.status = AnalysisStatus::Consent(Arc::clone(&plan));
                        s.analysis.plan = Some(plan);
                        s.analysis.preview = None;
                        true
                    });
                }
                Err(e) => store.fail_analysis(&key, e),
            }
        });
    }

    /// "Preview exact prompt": loads the prepared prompt's text (local), of the flows' plan
    /// while their consent is open.
    pub fn preview_prompt(&self) {
        if self.state().modal == Some(Modal::FlowsConsent) {
            self.preview_flows_prompt();
            return;
        }
        let Some((_, bridge)) = self.real_bridge() else {
            return;
        };
        let s = self.state();
        let AnalysisStatus::Consent(plan) = &s.analysis.status else {
            return;
        };
        let plan_id = plan.plan_id.to_string();
        let pending = bridge.analysis_preview(plan_id.clone(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(text) => {
                    store.update(|s| match &s.analysis.status {
                        AnalysisStatus::Consent(p) if *p.plan_id == plan_id => {
                            s.analysis.preview = Some(text);
                            true
                        }
                        _ => false,
                    });
                }
                Err(e) => store.toast(e.message, ToastOptions::error()),
            }
        });
    }

    /// Closes the prompt preview (the flows' while their consent is open).
    pub fn close_preview(&self) {
        if self.state().modal == Some(Modal::FlowsConsent) {
            self.close_flows_preview();
            return;
        }
        self.update(|s| s.analysis.preview.take().is_some());
    }

    /// Closes the consent dialog without sending.
    pub(super) fn cancel_consent(&self) {
        self.update(|s| {
            let consent = matches!(s.analysis.status, AnalysisStatus::Consent(_));
            if consent {
                s.analysis.status = AnalysisStatus::Idle;
                s.analysis.preview = None;
                "Nothing was sent".clone_into(&mut s.analysis.announce);
                s.analysis.announce_error = false;
            }
            let open = s.modal == Some(Modal::AnalysisConsent);
            if open {
                s.modal = None;
            }
            consent || open
        });
    }

    /// Cancels the run. Once the request is sent the card says it may still be charged.
    pub fn cancel_analysis(&self) {
        self.cancel_load(Load::AnalysisPrepare);
        self.cancel_load(Load::AnalysisRun);
        self.update(|s| {
            let sent = match &s.analysis.status {
                AnalysisStatus::Running { phase, .. } => phase.is_some_and(Phase::sent),
                AnalysisStatus::Preparing => false,
                _ => return false,
            };
            s.analysis.status = AnalysisStatus::Idle;
            s.analysis.cancelled_after_send = sent;
            s.analysis.announce = if sent {
                "Cancelled. The request was already sent and may still be charged.".to_owned()
            } else {
                "Cancelled. Nothing was sent.".to_owned()
            };
            s.analysis.announce_error = false;
            true
        });
    }

    /// "Retry at lower effort" on a failure card: lowers `analysis.effort` one level (saved, and
    /// said in a toast) and analyses again, which asks for consent again. Never automatic.
    pub fn retry_lower_effort(&self) {
        let s = self.state();
        let current = match &s.analysis.status {
            AnalysisStatus::Failed(_) => s
                .analysis
                .plan
                .as_ref()
                .map(|p| p.effort)
                .or_else(|| s.analysis.settings.as_ref().map(|x| x.effort))
                .unwrap_or_default(),
            _ => return,
        };
        let Some(lower) = current.lower() else {
            self.info("The effort is already at its lowest.");
            return;
        };
        let change = AnalysisSettingChange::Effort(lower);
        self.set(|s| {
            change.apply(s.analysis.settings.get_or_insert_with(Default::default));
            s.analysis.status = AnalysisStatus::Idle;
        });
        self.toast(
            format!("Effort set to {}", lower.label()),
            ToastOptions::with_icon("tune"),
        );
        let Some(bridge) = self.deps.bridge.clone() else {
            self.analyse();
            return;
        };
        // The core prepares with the saved effort: analyse once it is saved.
        let repo_id = self.real().map(|r| r.repo_id);
        let pending = bridge.set_analysis_setting(repo_id, change, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let saved = pending.await;
            let Some(store) = me.upgrade() else { return };
            match saved {
                Ok(()) => store.analyse(),
                Err(e) => store.toast(e.message, ToastOptions::error()),
            }
        });
    }

    /// "Re-run excluding…" on a failure card: leaves `path` out and analyses again.
    pub fn rerun_excluding(&self, path: &str) {
        let path: Arc<str> = Arc::from(path);
        self.set(|s| {
            let mut set = (*s.analysis.excluded).clone();
            set.insert(path);
            s.analysis.excluded = Arc::new(set);
            s.analysis.status = AnalysisStatus::Idle;
        });
        self.analyse();
    }

    /// Brings a hidden bottom pane back for someone who asked for a board.
    fn show_boards(&self) {
        self.update(|s| !std::mem::replace(&mut s.bottom_open, true));
    }

    /// Shows board `b` in the bottom pane, which comes back if it was hidden. Opening a board
    /// for the working copy looks for a cached result (debounced).
    pub fn set_board(&self, b: Board) {
        self.show_boards();
        let changed = self.update(|s| {
            if s.analysis.board == b {
                return false;
            }
            s.analysis.board = b;
            s.analysis.candidate = None;
            true
        });
        if changed && b != Board::Diff {
            self.schedule_wip_lookup();
        }
        if changed {
            self.show_tour_file();
        }
    }

    /// Selects the file of the tour's current step while the tour shows, so its hunk loads.
    fn show_tour_file(&self) {
        let s = self.state();
        if s.analysis.board != Board::Tour {
            return;
        }
        let Some(a) = s.analysis.shown().cloned() else {
            return;
        };
        let flat = tour_flat(&a.tour);
        let pos = if flat.contains(&s.analysis.tour_pos) {
            s.analysis.tour_pos
        } else {
            match flat.first() {
                Some(p) => *p,
                None => return,
            }
        };
        let Some(step) = tour_step(&a, pos) else {
            return;
        };
        if let Some(ClaimTarget::Hunk { file, .. }) = claim_target(&a, &step.hunk)
            && s.sel_file.as_ref() != Some(&file)
        {
            self.show_file(&file.change(), file.src, file.area);
        }
    }

    /// The next step of the review tour.
    pub fn tour_next(&self) {
        self.update(|s| {
            let Some(a) = s.analysis.shown().cloned() else {
                return false;
            };
            let Some(next) = tour_next(&a.tour, s.analysis.tour_pos) else {
                return false;
            };
            let moved = next != s.analysis.tour_pos;
            s.analysis.tour_pos = next;
            moved
        });
        self.show_tour_file();
    }

    /// The previous step of the review tour.
    pub fn tour_prev(&self) {
        self.update(|s| {
            let Some(a) = s.analysis.shown().cloned() else {
                return false;
            };
            let Some(prev) = tour_prev(&a.tour, s.analysis.tour_pos) else {
                return false;
            };
            let moved = prev != s.analysis.tour_pos;
            s.analysis.tour_pos = prev;
            moved
        });
        self.show_tour_file();
    }

    /// Jumps to a step of the review tour.
    pub fn tour_goto(&self, pos: TourPos) {
        self.update(|s| std::mem::replace(&mut s.analysis.tour_pos, pos) != pos);
        self.show_tour_file();
    }

    /// Opens or closes a skim chapter of the tour.
    pub fn toggle_chapter(&self, chapter: usize) {
        self.set(|s| {
            let mut open = (*s.analysis.opened_chapters).clone();
            if !open.remove(&chapter) {
                open.insert(chapter);
            }
            s.analysis.opened_chapters = Arc::new(open);
        });
    }

    /// Reveals evidence `id`: a record of the change selects its file and scrolls the diff to
    /// the stored lines; a `D` candidate (unchanged code) opens its popover on the impact map
    /// and leaves the diff selection alone.
    pub fn reveal_claim(&self, id: &str) {
        let s = self.state();
        let Some(a) = s.analysis.shown().cloned() else {
            return;
        };
        let target = claim_target(&a, id);
        if target.is_some() {
            self.show_boards();
        }
        match target {
            Some(ClaimTarget::Hunk { file, range, side }) => {
                let change = file.change();
                let (src, area) = (file.src, file.area);
                let seq = self.next_seq();
                self.set(|s| {
                    s.analysis.board = Board::Diff;
                    s.analysis.candidate = None;
                    s.analysis.reveal = Some(Reveal {
                        seq,
                        path: Arc::from(file.p.as_str()),
                        side,
                        start: range.start,
                        end: range.end(),
                    });
                });
                let same = s.sel_file.as_ref().is_some_and(|f| *f == file);
                if !same {
                    self.show_file(&change, src, area);
                }
            }
            Some(ClaimTarget::Unchanged { .. }) => {
                let id: Arc<str> = Arc::from(id);
                self.set(|s| {
                    s.analysis.board = Board::Impact;
                    s.analysis.candidate = Some(id);
                });
            }
            None => {}
        }
    }

    /// Closes the candidate popover.
    pub fn close_candidate(&self) {
        self.update(|s| s.analysis.candidate.take().is_some());
    }

    /// Highlights a chain of effect on the impact map (`None` clears it).
    pub fn highlight_chain(&self, chain: Option<usize>) {
        self.update(|s| std::mem::replace(&mut s.analysis.chain, chain) != chain);
    }

    /// Shows or hides the removed public symbols of the ledger.
    pub fn toggle_removed_public(&self) {
        self.set(|s| s.analysis.show_removed = !s.analysis.show_removed);
    }

    /// Sets the reviewer's mark on claim `claim_id` (pressing the current mark clears it). Saved
    /// with the result in a real repository; never set unless the user sets it.
    pub fn set_mark(&self, claim_id: &str, mark: Mark) {
        let s = self.state();
        let Some(a) = s.analysis.shown().cloned() else {
            return;
        };
        let current = s.analysis.marks.get(claim_id).copied().unwrap_or_default();
        let next = if current == mark { Mark::None } else { mark };
        self.set(|s| {
            let mut marks: BTreeMap<String, Mark> = (*s.analysis.marks).clone();
            if next == Mark::None {
                marks.remove(claim_id);
            } else {
                marks.insert(claim_id.to_owned(), next);
            }
            s.analysis.marks = Arc::new(marks);
        });
        if let Some((real, bridge)) = self.real_bridge() {
            let pending = bridge.analysis_set_mark(
                real.repo_id,
                a.result_key.to_string(),
                claim_id.to_owned(),
                next,
                self.call_options(),
            );
            let me = self.me.clone();
            self.spawn(async move {
                if let Err(e) = pending.await
                    && let Some(store) = me.upgrade()
                {
                    store.toast(e.message, ToastOptions::error());
                }
            });
        }
    }

    /// "Copy as PR notes": the ledger as escaped Markdown on the clipboard.
    pub fn copy_pr_notes(&self) {
        let s = self.state();
        if let Some(a) = s.analysis.shown() {
            self.copy_text(&pr_notes(a), "PR notes");
        }
    }

    /// Opens "Claude analysis settings", reads the settings and the key status, and checks the
    /// Claude Code CLI.
    pub fn open_analysis_settings(&self) {
        self.show_analysis_settings();
        self.check_claude_code();
    }

    /// Opens "Claude analysis settings" and reads the settings and the key status, without
    /// checking the Claude Code CLI (the accessibility dump, which must not run the user's
    /// `claude`, shows a fixed status instead).
    pub fn show_analysis_settings(&self) {
        self.set(|s| {
            s.modal = Some(Modal::AnalysisSettings);
            s.analysis.key_saved = false;
        });
        self.spawn(self.load_analysis_settings());
    }

    /// Checks the Claude Code CLI (installed, version, logged in): only when the settings dialog
    /// opens and on its "Check" button. Runs `claude --version` and `claude auth status`; no
    /// prompt is sent.
    pub fn check_claude_code(&self) {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.update(|s| {
                let demo = CliStatus::Found {
                    version: Some(Arc::from("demo")),
                    login: CliLogin::LoggedIn,
                    auth_method: None,
                };
                if s.analysis.cli_status == demo {
                    return false;
                }
                s.analysis.cli_status = demo;
                true
            });
            return;
        };
        if self.state().analysis.cli_status == CliStatus::Checking {
            return;
        }
        self.set(|s| s.analysis.cli_status = CliStatus::Checking);
        let pending = bridge.analysis_cli_status(self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            store.set(|s| {
                s.analysis.cli_status = match result {
                    Ok(status) => status,
                    Err(e) => CliStatus::Failed(Arc::from(e.message.as_str())),
                };
            });
        });
    }

    /// Reads the analysis settings and the key status into the state.
    pub fn load_analysis_settings(&self) -> BoxFuture<'static, ()> {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.update(|s| {
                let demo = KeyStatus {
                    source: KeySource::Demo,
                    backend: KeyBackend::Unavailable(Arc::from("demo")),
                };
                if s.analysis.key_status.as_ref() == Some(&demo) {
                    return false;
                }
                s.analysis.key_status = Some(demo);
                s.analysis.settings.get_or_insert_with(Default::default);
                true
            });
            return ready();
        };
        let repo_id = self.real().map(|r| r.repo_id);
        let settings = bridge.analysis_settings(repo_id, self.call_options());
        let key = bridge.analysis_key_status(self.call_options());
        let me = self.me.clone();
        Box::pin(async move {
            let (settings, key) = (settings.await, key.await);
            let Some(store) = me.upgrade() else { return };
            store.update(|s| {
                let mut changed = false;
                if let Ok(v) = settings {
                    s.analysis.settings = Some(v);
                    changed = true;
                }
                if let Ok(k) = key {
                    s.analysis.key_status = Some(k);
                    changed = true;
                }
                changed
            });
        })
    }

    /// Changes one analysis setting (saved). Turning analysis off makes the core offer to clear
    /// the cache ([`BridgeEvent::AnalysisCacheOffer`](crate::BridgeEvent::AnalysisCacheOffer)).
    pub fn set_analysis_setting(&self, change: AnalysisSettingChange) {
        self.set(|s| {
            let settings = s.analysis.settings.get_or_insert_with(Default::default);
            change.apply(settings);
        });
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let repo_id = self.real().map(|r| r.repo_id);
        let pending = bridge.set_analysis_setting(repo_id, change, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            if let Err(e) = pending.await
                && let Some(store) = me.upgrade()
            {
                store.toast(e.message, ToastOptions::error());
            }
        });
    }

    /// Stores the API key in the keychain. The key goes from the dialog straight to the
    /// bridge; the state only learns that it was saved.
    pub fn save_api_key(&self, key: Secret) {
        let Some(bridge) = self.deps.bridge.clone() else {
            self.info("The demo needs no API key.");
            return;
        };
        let pending = bridge.analysis_set_key(key, self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(()) => {
                    store.set(|s| s.analysis.key_saved = true);
                    store.toast(
                        "API key saved in the keychain",
                        ToastOptions::with_icon("key"),
                    );
                    store.spawn(store.load_analysis_settings());
                }
                Err(e) => store.toast(e.message, ToastOptions::error()),
            }
        });
    }

    /// Removes the stored API key.
    pub fn clear_api_key(&self) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let pending = bridge.analysis_clear_key(self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(()) => {
                    store.toast("API key removed", ToastOptions::with_icon("key_off"));
                    store.spawn(store.load_analysis_settings());
                }
                Err(e) => store.toast(e.message, ToastOptions::error()),
            }
        });
    }

    /// Answers "Also delete N cached analyses?".
    pub fn answer_cache_offer(&self, delete: bool) {
        self.update(|s| s.analysis.cache_offer.take().is_some());
        if delete {
            self.clear_analysis_cache();
        }
    }

    /// Deletes every cached analysis.
    pub fn clear_analysis_cache(&self) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let pending = bridge.analysis_clear_cache(self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(()) => store.toast("Analysis cache cleared", ToastOptions::with_icon("delete")),
                Err(e) => store.toast(e.message, ToastOptions::error()),
            }
        });
    }

    /// A run reached `phase`: shown on the running card and announced.
    pub(super) fn analysis_progress(&self, repo_id: &str, plan_id: &str, phase: Phase) {
        self.update(|s| {
            let active = s
                .active_tab()
                .and_then(|t| t.repo_id.as_deref())
                .is_some_and(|r| r == repo_id);
            match &mut s.analysis.status {
                AnalysisStatus::Running { plan, phase: p }
                    if active && *plan.plan_id == *plan_id && *p != Some(phase) =>
                {
                    *p = Some(phase);
                    phase.label().clone_into(&mut s.analysis.announce);
                    s.analysis.announce_error = false;
                    true
                }
                _ => false,
            }
        });
    }

    /// Analysis was turned off: counts the cached results, and offers to delete them when there
    /// are any.
    pub(super) fn analysis_cache_offered(&self) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let pending = bridge.analysis_cache_count(self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let Ok(count) = pending.await else { return };
            let Some(store) = me.upgrade() else { return };
            if count > 0 {
                store.set(|s| s.analysis.cache_offer = Some(count));
            }
        });
    }

    /// The selection changed: the boards follow the new target. A commit's cached result is
    /// looked up at once (a pointer read); the working copy's only when a board opens.
    pub(super) fn analysis_selection_changed(&self) {
        let s = self.state();
        let target = analysis_target(&s);
        let key = target.as_ref().map(AnalysisTarget::key);
        if key == s.analysis.target_key {
            return;
        }
        self.cancel_load(Load::AnalysisPrepare);
        self.cancel_load(Load::AnalysisCached);
        let running = matches!(s.analysis.status, AnalysisStatus::Running { .. });
        self.set(|s| {
            s.analysis.target_key.clone_from(&key);
            if !running {
                s.analysis.status = AnalysisStatus::Idle;
            }
            s.analysis.previous = None;
            s.analysis.plan = None;
            s.analysis.tour_pos = TourPos::default();
            s.analysis.candidate = None;
            s.analysis.chain = None;
            s.analysis.cancelled_after_send = false;
            s.analysis.excluded = Arc::default();
            s.analysis.marks = Arc::default();
        });
        if running {
            // The run continues; its result belongs to the old target and is dropped.
            self.cancel_load(Load::AnalysisRun);
        }
        if let Some(AnalysisTarget::Commit(oid)) = target {
            self.spawn(self.lookup_cached_commit(oid));
        } else if s.analysis.board != Board::Diff {
            self.schedule_wip_lookup();
        }
    }

    fn lookup_cached_commit(&self, oid: String) -> BoxFuture<'static, ()> {
        let Some((real, bridge)) = self.real_bridge() else {
            return ready();
        };
        let key = AnalysisTarget::Commit(oid.clone()).key();
        let opts = self.superseding(Load::AnalysisCached);
        let token = opts.cancel.clone();
        let pending = bridge.analysis_cached_commit(real.repo_id, oid, opts);
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            if let Ok(Some(a)) = result
                && matches!(store.state().analysis.status, AnalysisStatus::Idle)
            {
                store.show_analysis(&key, &Arc::new(a), false);
            }
        })
    }

    /// Looks for the working copy's cached result after [`WIP_LOOKUP_MS`], when nothing is
    /// shown for it; a newer request replaces this one.
    fn schedule_wip_lookup(&self) {
        let s = self.state();
        let Some(AnalysisTarget::Wip(area)) = analysis_target(&s) else {
            return;
        };
        if self.real().is_none() || !matches!(s.analysis.status, AnalysisStatus::Idle) {
            return;
        }
        let ticket = {
            let mut inner = self.inner();
            inner.analysis_wip_lookup += 1;
            inner.analysis_wip_lookup
        };
        self.after(WIP_LOOKUP_MS, move |store| {
            if store.inner().analysis_wip_lookup != ticket {
                return;
            }
            store.spawn(store.lookup_cached_wip(area));
        });
    }

    fn lookup_cached_wip(&self, area: FileArea) -> BoxFuture<'static, ()> {
        let Some((real, bridge)) = self.real_bridge() else {
            return ready();
        };
        let s = self.state();
        let key = AnalysisTarget::Wip(area).key();
        if s.analysis.target_key.as_deref() != Some(key.as_str())
            || !matches!(s.analysis.status, AnalysisStatus::Idle)
        {
            return ready();
        }
        let probe = wip_probe(&s, area);
        let opts = self.superseding(Load::AnalysisCached);
        let token = opts.cancel.clone();
        let pending = bridge.analysis_cached_wip(real.repo_id, area, probe, opts);
        let me = self.me.clone();
        Box::pin(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            if let Ok(Some(a)) = result
                && matches!(store.state().analysis.status, AnalysisStatus::Idle)
            {
                store.show_analysis(&key, &Arc::new(a), false);
            }
        })
    }

    /// The effort of the next run (the plan's, else the setting's).
    pub fn analysis_effort(&self) -> Effort {
        let s = self.state();
        s.analysis
            .plan
            .as_ref()
            .map(|p| p.effort)
            .or_else(|| s.analysis.settings.as_ref().map(|x| x.effort))
            .unwrap_or_default()
    }

    /// The side of a revealed range, for tests.
    pub fn revealed(&self) -> Option<(Arc<str>, Side, u32, u32)> {
        self.state()
            .analysis
            .reveal
            .as_ref()
            .map(|r| (Arc::clone(&r.path), r.side, r.start, r.end))
    }
}
