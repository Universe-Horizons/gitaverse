//! Architecture, a second view of a repository or folder tab (Rust addition, F-197, F-198;
//! ADR-0009): showing and hiding it, discovery through the bridge with its progress and
//! cancellation per tab, the diagram, the selection and the options, the layout of the shown
//! diagram, zoom and menus, the evidence's excerpts, Save and Export (its section "What changed
//! since …" is in `architecture_export`).
//!
//! Each tab's view is kept under the tab's folder path ([`AppState::architecture_key`]); the
//! demo repository's tab under [`DEMO_KEY`], whose model is [`demo_model`] and which writes
//! nothing. Discoveries, previews, writes and excerpts keep a cancellation token per tab key, so
//! that one tab's work never cancels another's; closing a tab cancels its work and drops its
//! view.
//!
//! The layout is state: [`ArchView::layout`] is computed by [`AppStore::relayout`] (off the
//! state lock) when the shown model, the diagram or an option that changes what is drawn
//! changes, and at no other time; identical inputs keep the same `Arc`.
//!
//! What answers and what moves (ui-spec.md sections 15.6 to 15.8): hover, the keyboard's part,
//! the canvas's focus, a legend entry, the labels, the legend and the Motion switch are state,
//! and an action that changes nothing publishes nothing. Every action that changes what is
//! highlighted or what is drawn is a touch ([`touch`]): it starts the fade of the highlight
//! and notes the time, so the dots run again. A new layout of the same diagram moves to its
//! place through a transition ([`ArchTransition`]) that a timer of the store's clock ends. With
//! motion off (the switch, or the system's reduced motion) no fade and no transition is made.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gitaverse_kernel::{CallOptions, CancellationToken, Release};

use super::AppStore;
use crate::analysis::Move;
use crate::architecture::{
    ArchAges, ArchDiscovery, ArchExportRequest, ArchLayout, ArchMenu, ArchModel, ArchPhase,
    ArchStatus, ArchTransition, ArchView, BaselineState, DEMO_EXCERPT_TEXT, DEMO_EXPORT_TEXT,
    DEMO_KEY, DEMO_SAVE_TEXT, Diagram, ElementId, ExcerptState, ExportChoice, ExportDialog,
    ExportPrefs, LayoutOptions, LegendKey, ModelDiff, NEEDS_A_FOLDER, ONLY_SAVED_TEXT,
    SAVE_REFUSED_TEXT, SAVED_TEXT, SavedFile, Status, TRANSITION_MS, arch_layout_of, arch_move,
    demo_excerpt, demo_model, diagram_of, document_of, evidence_copy_text, evidence_of,
    export_changes_choice, exported_text, failed_text, found_flows, is_canvas, is_drawn,
    is_drawn_part, phase_text, ready_text, shown_model, shown_status, touch,
};
use crate::bridge::{BridgeResult, ChangedAreas};
use crate::state::{Modal, TabKind, ToastAction, ToastOptions};

/// The quickest a shown view refreshes again after a change of its repository's files.
pub const ARCH_REFRESH_MS: u64 = 2_000;
/// The smallest zoom of a diagram.
pub const ARCH_ZOOM_MIN: f64 = 0.25;
/// The largest zoom of a diagram.
pub const ARCH_ZOOM_MAX: f64 = 2.0;
/// One step of the zoom buttons and keys.
pub const ARCH_ZOOM_STEP: f64 = 0.1;

/// What a layout was computed from: the shown model, the comparison and the model drawn with
/// it, the baseline's name, the history that dates the parts, the diagram and its options.
#[derive(Clone)]
struct LayoutInputs {
    model: Arc<ArchModel>,
    merged: Option<Arc<ArchModel>>,
    diff: Option<Arc<ModelDiff>>,
    label: Option<String>,
    head: Option<Arc<ArchModel>>,
    ages: Option<Arc<ArchAges>>,
    diagram: Diagram,
    options: LayoutOptions,
}

/// Whether two optional `Arc`s are the same allocation (or both absent).
fn same_arc<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

impl LayoutInputs {
    /// The inputs of `view`'s layout: `None` without a model or for a diagram with no canvas.
    fn of(view: &ArchView) -> Option<Self> {
        let model = view.model.as_ref()?;
        is_canvas(view.diagram).then(|| Self {
            model: Arc::clone(model),
            merged: view.merged.clone(),
            diff: view.diff.clone(),
            label: view.diff_label.clone(),
            head: view.head_model.clone(),
            ages: view.ages.clone(),
            diagram: view.diagram,
            options: LayoutOptions::of(view),
        })
    }

    fn same(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                Arc::ptr_eq(&a.model, &b.model)
                    && same_arc(a.merged.as_ref(), b.merged.as_ref())
                    && same_arc(a.diff.as_ref(), b.diff.as_ref())
                    && same_arc(a.head.as_ref(), b.head.as_ref())
                    && same_arc(a.ages.as_ref(), b.ages.as_ref())
                    && a.label == b.label
                    && a.diagram == b.diagram
                    && a.options == b.options
            }
            _ => false,
        }
    }
}

/// The keys of the parts of `to` that are new there and were not new in `from`: they pulse once.
fn pulses_of(from: &ArchLayout, to: &ArchLayout) -> BTreeSet<String> {
    let was_new: HashSet<&str> = from
        .nodes
        .iter()
        .filter(|n| n.status == Some(Status::New))
        .map(|n| n.key.as_str())
        .collect();
    to.nodes
        .iter()
        .filter(|n| n.status == Some(Status::New) && !was_new.contains(n.key.as_str()))
        .map(|n| n.key.clone())
        .collect()
}

/// Architecture's part of the store's inner state.
#[derive(Default)]
pub(super) struct ArchInner {
    /// The running discovery of each tab key.
    discover: HashMap<String, CancellationToken>,
    /// The running export preview or write of each tab key.
    export: HashMap<String, CancellationToken>,
    /// The excerpts being read for each tab key's selection.
    excerpt: HashMap<String, CancellationToken>,
    /// What each tab key's layout was computed from.
    layouts: HashMap<String, LayoutInputs>,
    /// Layouts computed so far.
    built: usize,
    /// When each tab key's last discovery started (the store's clock).
    refreshed_ms: HashMap<String, i64>,
    /// The tab keys with a refresh waiting for [`ARCH_REFRESH_MS`] to pass.
    refresh_armed: HashSet<String>,
    /// The timer that ends each tab key's transition, with the transition's id (dropping it
    /// cancels it).
    transitions: HashMap<String, (u64, Release)>,
    /// The diagram each tab key showed the last time its layout was considered with a model:
    /// a new layout of the same diagram moves, a first model arrives, another diagram does
    /// neither.
    seen: HashMap<String, Diagram>,
    /// The running load of each tab key's history: the Since menu's commits, the model of HEAD
    /// and the ages (a newer discovery or a change of HEAD supersedes it).
    pub(super) history: HashMap<String, CancellationToken>,
    /// The running read of each tab key's baseline (a newer choice supersedes it).
    pub(super) baseline: HashMap<String, CancellationToken>,
    /// The running search of the commits that removed each tab key's removed parts (a newer
    /// one supersedes it).
    pub(super) removals: HashMap<String, CancellationToken>,
    /// The baseline's commit and the removed parts each tab key last asked about: the store asks
    /// once for each.
    pub(super) removals_asked: HashMap<String, (String, Vec<ElementId>)>,
    /// What each tab key's comparison was computed from.
    pub(super) compared: HashMap<String, super::architecture_since::CompareInputs>,
    /// The running flows work of each tab key: a prepare, a send or the cached lookup (a newer
    /// one supersedes it).
    pub(super) flows: HashMap<String, CancellationToken>,
    /// The tab keys whose result found earlier was looked up.
    pub(super) flows_looked: HashSet<String>,
    /// What each tab key's sequence was laid out from.
    pub(super) flow_inputs: HashMap<String, super::architecture_flows::FlowInputs>,
    /// Sequences laid out so far.
    pub(super) flows_built: usize,
}

impl ArchInner {
    /// Every token, for `dispose`.
    pub(super) fn take_tokens(&mut self) -> Vec<CancellationToken> {
        let mut out: Vec<CancellationToken> = self.discover.drain().map(|(_, t)| t).collect();
        out.extend(self.export.drain().map(|(_, t)| t));
        out.extend(self.excerpt.drain().map(|(_, t)| t));
        out.extend(self.history.drain().map(|(_, t)| t));
        out.extend(self.baseline.drain().map(|(_, t)| t));
        out.extend(self.removals.drain().map(|(_, t)| t));
        out.extend(self.flows.drain().map(|(_, t)| t));
        out
    }

    /// Every transition timer, for `dispose` (dropped outside the lock).
    pub(super) fn take_timers(&mut self) -> Vec<Release> {
        self.transitions.drain().map(|(_, (_, t))| t).collect()
    }
}

/// The shown diagram of `v` comes back at the zoom the user chose for it, when they chose one;
/// otherwise the zoom stays, and the view fits the diagram.
fn restore_user_zoom(v: &mut ArchView) {
    if let Some(zoom) = v.user_zoom.get(&v.diagram) {
        v.zoom = *zoom;
    }
}

/// The first drawn part with an element (lanes in order), or the last with `last`: the
/// keyboard's part is an element, so a group node or a trigger is passed over.
fn cursor_end(layout: &ArchLayout, last: bool) -> Option<ElementId> {
    let mut order = layout.lanes.iter().flat_map(|l| l.nodes.iter().copied());
    let found = if last {
        order.rev().find(|i| has_id(layout, *i))
    } else {
        order.find(|i| has_id(layout, *i))
    };
    found.and_then(|i| layout.nodes.get(i)?.id.clone())
}

fn has_id(layout: &ArchLayout, i: usize) -> bool {
    layout.nodes.get(i).is_some_and(|n| n.id.is_some())
}

/// The nearest part with an element from `from` in the direction of `dir`, passing over group
/// nodes and triggers on the way.
fn cursor_step(layout: &ArchLayout, from: usize, dir: Move) -> Option<ElementId> {
    let mut at = from;
    for _ in 0..layout.nodes.len() {
        at = arch_move(layout, at, dir)?;
        if let Some(id) = layout.nodes.get(at).and_then(|n| n.id.clone()) {
            return Some(id);
        }
    }
    None
}

/// Whether `view` draws `id`: on the Flows tab, as a participant of its sequence; elsewhere as a
/// part of its layout or, unless `part_only`, as a relation's link.
fn draws(view: &ArchView, id: &ElementId, part_only: bool) -> bool {
    if view.diagram == Diagram::Flows {
        return view
            .flows
            .layout
            .as_ref()
            .is_some_and(|l| l.participant_of(id).is_some());
    }
    let layout = view.layout.as_deref();
    if part_only {
        is_drawn_part(layout, id)
    } else {
        is_drawn(layout, id)
    }
}

/// How a relayout went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relaid {
    Stored,
    Gone,
    Retry,
}

/// The request an export starts from: the remembered target and sections.
fn request_of(prefs: &ExportPrefs) -> ArchExportRequest {
    ArchExportRequest {
        choice: prefs.target.as_deref().map(|t| match t {
            "README.md" => ExportChoice::Readme,
            "docs/architecture.md" => ExportChoice::Docs,
            other => ExportChoice::Other(other.to_owned()),
        }),
        sections: prefs.sections,
        changes: None,
    }
}

/// The path a target is remembered as.
fn target_of(choice: &ExportChoice) -> String {
    match choice {
        ExportChoice::Readme => "README.md".to_owned(),
        ExportChoice::Docs => "docs/architecture.md".to_owned(),
        ExportChoice::Other(p) => p.clone(),
    }
}

impl AppStore {
    // ------------------------------------------------------------------ plumbing

    /// The key of the active tab's Architecture.
    pub(super) fn arch_key(&self) -> Option<String> {
        self.state().architecture_key()
    }

    /// Whether the view of `key` is the demo's (no bridge, nothing written).
    pub(super) fn arch_demo(&self, key: &str) -> bool {
        key == DEMO_KEY || self.deps.bridge.is_none()
    }

    /// Edits the view of `key`; `f` returns whether it changed something.
    pub(super) fn edit_arch(&self, key: &str, f: impl FnOnce(&mut ArchView) -> bool) -> bool {
        self.update(|s| s.architecture.views.get_mut(key).is_some_and(f))
    }

    /// Edits the active tab's view; returns its key when `f` changed something.
    fn edit_active_arch(&self, f: impl FnOnce(&mut ArchView) -> bool) -> Option<String> {
        let key = self.arch_key()?;
        self.edit_arch(&key, f).then_some(key)
    }

    /// Edits the active tab's view as a touch of its diagram ([`touch`]): when `f` changed
    /// something, the time is noted (the dots run again) and a change of highlight fades.
    /// Returns the view's key when `f` changed something.
    pub(super) fn touch_active_arch(
        &self,
        f: impl FnOnce(&mut ArchView) -> bool,
    ) -> Option<String> {
        let key = self.arch_key()?;
        let now = self.now_ms();
        self.update(|s| {
            let reduce = s.reduce_motion;
            s.architecture
                .views
                .get_mut(&key)
                .is_some_and(|v| touch(v, reduce, now, f))
        })
        .then_some(key)
    }

    /// How many layouts the store has computed (tests read it: a hover, a selection, the filter
    /// and the zoom never compute one).
    pub fn arch_layouts_built(&self) -> usize {
        self.inner().arch.built
    }

    /// Computes the layout of the view of `key` off the state lock when what it depends on (the
    /// shown model, the diagram, the options that change what is drawn) changed; identical
    /// inputs keep the same `Arc`.
    ///
    /// A new layout is a touch of its own kind: it notes the time (the dots run again), clears
    /// the fade (its indexes are new), and lets go of a hover or a keyboard part it no longer
    /// draws. When it replaces the layout of the diagram that stays shown (a different model, a
    /// group opening or closing, an option) and motion is on, it moves there through a
    /// transition, which a timer of the store's clock ends; the first model a shown diagram gets
    /// arrives from an empty layout. A change of diagram moves nothing. The parts that have just
    /// become new pulse once ([`ArchTransition::pulses`]); the transition then lasts until the
    /// pulse is over.
    ///
    /// The Flows tab has no canvas layout: its sequence is laid out by [`AppStore::reflow`],
    /// which this calls last, and its hover and keyboard part are kept while they are
    /// participants of the sequence it draws.
    pub(super) fn relayout(&self, key: &str) {
        self.relayout_canvas(key);
        self.reflow(key);
    }

    /// The canvas half of [`relayout`](Self::relayout).
    fn relayout_canvas(&self, key: &str) {
        for _ in 0..3 {
            let s = self.state();
            let Some(view) = s.architecture.views.get(key) else {
                return;
            };
            let inputs = LayoutInputs::of(view);
            let has_layout = view.layout.is_some();
            let seen = view.model.is_some().then_some(view.diagram);
            {
                let mut inner = self.inner();
                let current = inner.arch.layouts.get(key);
                if LayoutInputs::same(inputs.as_ref(), current) && has_layout == inputs.is_some() {
                    if let Some(d) = seen {
                        inner.arch.seen.insert(key.to_owned(), d);
                    }
                    return;
                }
            }
            let now = self.now_ms();
            // Computed from the state's snapshot, off the lock.
            let layout = inputs
                .as_ref()
                .and_then(|_| arch_layout_of(view, now))
                .map(Arc::new);
            drop(s);
            let id = self.next_seq();
            let mut relaid = Relaid::Retry;
            let mut armed: Option<(u64, u32)> = None;
            let mut released: Option<(u64, Release)> = None;
            self.update_with_inner(|s, inner| {
                let reduce = s.reduce_motion;
                let Some(view) = s.architecture.views.get_mut(key) else {
                    relaid = Relaid::Gone;
                    return false;
                };
                if !LayoutInputs::same(LayoutInputs::of(view).as_ref(), inputs.as_ref()) {
                    // The view changed while the layout was computed: compute again.
                    return false;
                }
                let previous = inner.arch.seen.get(key).copied();
                if view.model.is_some() {
                    inner.arch.seen.insert(key.to_owned(), view.diagram);
                }
                let old = view.layout.take();
                let moving = view.shown && view.motion && !reduce;
                let transition = layout
                    .as_ref()
                    .filter(|_| moving)
                    .and_then(|new| {
                        let from = match previous {
                            None => Some(Arc::new(ArchLayout {
                                diagram: new.diagram,
                                ..ArchLayout::default()
                            })),
                            Some(d) if d == new.diagram => old.clone(),
                            Some(_) => None,
                        };
                        from.filter(|f| **f != **new)
                            .map(|from| (from, Arc::clone(new)))
                    })
                    .map(|(from, to)| {
                        let pulses = pulses_of(&from, &to);
                        Arc::new(ArchTransition {
                            id,
                            started_ms: now,
                            duration_ms: TRANSITION_MS,
                            from,
                            to,
                            pulses,
                        })
                    });
                armed = transition.as_ref().map(|t| (t.id, t.lasts_ms()));
                if transition.is_none() {
                    released = inner.arch.transitions.remove(key);
                }
                view.transition = transition;
                let lay = layout.as_deref();
                // On the Flows tab the sequence decides what is drawn (`reflow`).
                let canvas = view.diagram != Diagram::Flows;
                if canvas && view.hover.as_ref().is_some_and(|h| !is_drawn(lay, h)) {
                    view.hover = None;
                }
                if canvas && view.cursor.as_ref().is_some_and(|c| !is_drawn_part(lay, c)) {
                    view.cursor = None;
                }
                view.layout = layout;
                view.fade = None;
                view.flow_since_ms = now;
                match inputs {
                    Some(i) => {
                        inner.arch.layouts.insert(key.to_owned(), i);
                        inner.arch.built += 1;
                    }
                    None => {
                        inner.arch.layouts.remove(key);
                    }
                }
                relaid = Relaid::Stored;
                true
            });
            // Outside the lock: a timer's handle is dropped here.
            drop(released);
            if let Some((id, ms)) = armed {
                self.arm_arch_transition(key, id, ms);
            }
            if relaid != Relaid::Retry {
                return;
            }
        }
    }

    /// The tab keys whose transition has a timer armed (tests: hiding, closing and motion off
    /// drop it).
    #[cfg(test)]
    pub(super) fn arch_transition_timers(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.inner().arch.transitions.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// Arms the timer that ends the transition `id` of `key` after `ms`, replacing (and so
    /// cancelling) the timer of an earlier transition.
    fn arm_arch_transition(&self, key: &str, id: u64, ms: u32) {
        let me = self.me.clone();
        let release = self.deps.clock.set_timeout(
            Duration::from_millis(u64::from(ms)),
            Box::new(move || {
                if let Some(store) = me.upgrade() {
                    store.finish_arch_transition(id);
                }
            }),
        );
        let replaced = {
            let mut inner = self.inner();
            if inner.disposed {
                Some((id, release))
            } else {
                inner.arch.transitions.insert(key.to_owned(), (id, release))
            }
        };
        // Outside the lock: dropping a handle cancels its timer.
        drop(replaced);
    }

    /// Ends the transition `id`: the view draws its layout as it is. A transition that a newer
    /// one replaced is left alone.
    pub fn finish_arch_transition(&self, id: u64) {
        let mut released = None;
        self.update_with_inner(|s, inner| {
            let Some((key, view)) = s
                .architecture
                .views
                .iter_mut()
                .find(|(_, v)| v.transition.as_ref().is_some_and(|t| t.id == id))
            else {
                return false;
            };
            view.transition = None;
            if inner
                .arch
                .transitions
                .get(key)
                .is_some_and(|(t, _)| *t == id)
            {
                released = inner.arch.transitions.remove(key);
            }
            true
        });
        // Outside the lock: dropping a handle cancels its timer.
        drop(released);
    }

    /// Ends the transition of `key` at once and drops its timer (Architecture hidden, motion
    /// turned off).
    fn end_arch_transition(&self, key: &str) {
        let released = self.inner().arch.transitions.remove(key);
        drop(released);
        self.edit_arch(key, |v| v.transition.take().is_some());
    }

    // ------------------------------------------------------------------ showing

    /// Shows Architecture on the active tab, or goes back to its usual content.
    pub fn toggle_architecture(&self) {
        if self.state().architecture_shown() {
            self.hide_architecture();
        } else {
            self.show_architecture();
        }
    }

    /// Shows Architecture on the active repository or folder tab (and the demo's). The first
    /// time it reads the folder; shown again with files that changed since, it reads them again.
    /// On a start, loading or Imagination tab a toast says what it needs.
    pub fn show_architecture(&self) {
        let Some(key) = self.arch_key() else {
            self.toast(NEEDS_A_FOLDER, ToastOptions::with_icon("account_tree"));
            return;
        };
        let mut read = false;
        self.update(|s| {
            let v = s.architecture.views.entry(key.clone()).or_default();
            let loading = matches!(v.status, ArchStatus::Loading { .. });
            read = v.status == ArchStatus::Idle || (v.stale && !loading);
            if v.shown {
                return false;
            }
            v.shown = true;
            true
        });
        if read {
            self.read_architecture(false);
        }
    }

    /// Goes back to the active tab's usual content. Nothing of the hidden view moves: its
    /// transition ends and its timer is dropped.
    pub fn hide_architecture(&self) {
        if let Some(key) = self.edit_active_arch(|v| {
            if !v.shown {
                return false;
            }
            v.shown = false;
            v.menu = None;
            v.hover = None;
            v.canvas_focus = false;
            v.legend_hover = None;
            v.fade = None;
            true
        }) {
            self.end_arch_transition(&key);
        }
    }

    // ------------------------------------------------------------------ discovery

    /// Reads the active tab's folder again (Refresh, Try again, Read the architecture): a new
    /// discovery that cancels a running one of this tab only and reads every file again, so a
    /// model the core kept for the folder is never answered.
    pub fn refresh_architecture(&self) {
        self.read_architecture(true);
    }

    /// A new discovery of the active tab's folder that cancels a running one of this tab only.
    /// `fresh` reads every file again; otherwise a folder whose files did not change answers the
    /// model the core kept for it at once (showing the view, the automatic refresh).
    fn read_architecture(&self, fresh: bool) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let repo_id = s.active_tab().and_then(|t| t.repo_id.clone());
        drop(s);
        self.discover_architecture(&key, repo_id, fresh);
    }

    /// Stops the active tab's discovery: the view goes back to its model, or to the first-time
    /// card without one.
    pub fn stop_architecture(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let token = self.inner().arch.discover.remove(&key);
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(token) = token {
            token.cancel();
        }
        self.edit_arch(&key, |v| {
            if !matches!(v.status, ArchStatus::Loading { .. }) {
                return false;
            }
            v.status = if v.model.is_some() {
                ArchStatus::Ready
            } else {
                ArchStatus::Idle
            };
            true
        });
    }

    fn discover_architecture(&self, key: &str, repo_id: Option<String>, fresh: bool) {
        let bridge = self.deps.bridge.clone().filter(|_| !self.arch_demo(key));
        let Some(bridge) = bridge else {
            self.update(|s| {
                s.architecture.views.entry(key.to_owned()).or_default();
                true
            });
            self.apply_discovery(
                key,
                ArchDiscovery {
                    model: Arc::new(demo_model()),
                    saved: SavedFile::Missing,
                    saved_document: None,
                },
            );
            return;
        };
        let now = self.now_ms();
        let token = CancellationToken::new();
        let (previous, disposed) = {
            let mut inner = self.inner();
            if inner.disposed {
                (None, true)
            } else {
                inner.arch.refreshed_ms.insert(key.to_owned(), now);
                (
                    inner.arch.discover.insert(key.to_owned(), token.clone()),
                    false,
                )
            }
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(previous) = previous {
            previous.cancel();
        }
        if disposed {
            token.cancel();
            return;
        }
        self.update(|s| {
            let v = s.architecture.views.entry(key.to_owned()).or_default();
            v.status = ArchStatus::Loading {
                phase: ArchPhase::Listing,
                files: 0,
            };
            v.announce = phase_text(ArchPhase::Listing, 0);
            v.announce_error = false;
            true
        });
        let pending = bridge.architecture_discover(
            key.to_owned(),
            repo_id,
            fresh,
            CallOptions::with_cancel(token.clone()),
        );
        let me = self.me.clone();
        let key = key.to_owned();
        self.spawn(async move {
            let result = pending.await;
            if let Some(store) = me.upgrade() {
                store.end_discovery(&key, &token, result);
            }
        });
    }

    fn end_discovery(
        &self,
        key: &str,
        token: &CancellationToken,
        result: BridgeResult<ArchDiscovery>,
    ) {
        {
            let mut inner = self.inner();
            if inner
                .arch
                .discover
                .get(key)
                .is_some_and(|t| t.same_as(token))
            {
                inner.arch.discover.remove(key);
            }
        }
        // Stopped, superseded by a newer discovery, or its tab closed.
        if token.is_cancelled() {
            return;
        }
        match result {
            Ok(d) => self.apply_discovery(key, d),
            Err(e) if e.code == "Cancelled" => {
                self.edit_arch(key, |v| {
                    v.status = if v.model.is_some() {
                        ArchStatus::Ready
                    } else {
                        ArchStatus::Idle
                    };
                    true
                });
            }
            Err(e) => {
                let text = failed_text(&e.message);
                self.edit_arch(key, |v| {
                    v.status = ArchStatus::Failed(e.message);
                    v.announce = text;
                    v.announce_error = true;
                    true
                });
            }
        }
    }

    /// Shows what a discovery of `key` answered: the model as discovered, the saved file, and
    /// the model shown (computed here, off the state lock). The first answer takes the
    /// corrections and export choices from the saved file; a later one only when the view had
    /// nothing unsaved and the file changed. An answer equal to what is shown keeps the same
    /// `Arc`s, so nothing is laid out again.
    fn apply_discovery(&self, key: &str, answer: ArchDiscovery) {
        let state = self.state();
        let Some(v) = state.architecture.views.get(key) else {
            return;
        };
        let first = v.raw.is_none();
        let raw = match &v.raw {
            Some(old) if **old == *answer.model => Arc::clone(old),
            _ => answer.model,
        };
        let saved_document = match (&v.saved_document, &answer.saved_document) {
            (Some(old), Some(new)) if **old == **new => Some(Arc::clone(old)),
            (_, new) => new.clone(),
        };
        let file_changed = v.saved_file != answer.saved
            || v.saved_document.as_deref() != saved_document.as_deref();
        let (old_overrides, old_prefs) =
            crate::architecture::saved_choices(v.saved_document.as_deref());
        let unsaved = *v.overrides != old_overrides || v.export_prefs != old_prefs;
        let (overrides, export_prefs) = if first || (!unsaved && file_changed) {
            let (saved, prefs) = crate::architecture::saved_choices(saved_document.as_deref());
            let saved = if saved == *v.overrides {
                Arc::clone(&v.overrides)
            } else {
                Arc::new(saved)
            };
            (saved, prefs)
        } else {
            (Arc::clone(&v.overrides), v.export_prefs.clone())
        };
        let same_saved = match (&v.saved_document, &saved_document) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        let kept = v.model.clone().filter(|_| {
            v.raw.as_ref().is_some_and(|r| Arc::ptr_eq(r, &raw))
                && same_saved
                && Arc::ptr_eq(&overrides, &v.overrides)
        });
        let (model, orphans) = if let Some(m) = kept {
            (m, v.orphans.clone())
        } else {
            let (m, orphans) = shown_model(
                &raw,
                saved_document.as_ref().map(|doc| &doc.model),
                found_flows(v),
                &overrides,
            );
            let m = match &v.model {
                Some(old) if **old == m => Arc::clone(old),
                _ => Arc::new(m),
            };
            (m, orphans)
        };
        drop(state);
        let text = ready_text(&model);
        let selection_gone = |v: &ArchView| {
            v.selection
                .as_ref()
                .is_some_and(|id| crate::architecture::details(&model, None, id).is_none())
        };
        self.edit_arch(key, |v| {
            if selection_gone(v) {
                v.selection = None;
                v.excerpts.clear();
            }
            v.raw = Some(raw);
            v.saved_file = answer.saved;
            v.saved_document = saved_document;
            v.overrides = overrides;
            v.export_prefs = export_prefs;
            v.model = Some(Arc::clone(&model));
            v.orphans = orphans;
            v.status = ArchStatus::Ready;
            v.stale = false;
            v.announce = text;
            v.announce_error = false;
            true
        });
        self.arch_recompare(key);
        self.relayout(key);
        self.arch_after_discovery(key);
        self.lookup_arch_flows(key);
    }

    /// A running discovery of `root` got further.
    pub(super) fn architecture_progress(&self, root: &str, phase: ArchPhase, files: u32) {
        self.edit_arch(root, |v| {
            let ArchStatus::Loading {
                phase: old_phase,
                files: old_files,
            } = v.status
            else {
                return false;
            };
            if old_phase == phase && old_files == files {
                return false;
            }
            v.status = ArchStatus::Loading { phase, files };
            if old_phase != phase {
                v.announce = phase_text(phase, files);
                v.announce_error = false;
            }
            true
        });
    }

    /// The repository `repo_id` changed: its views' models are stale, and the shown one reads
    /// again (at most once every [`ARCH_REFRESH_MS`], while the window is active).
    pub(super) fn architecture_repo_changed(&self, repo_id: &str, areas: ChangedAreas) {
        let files = ChangedAreas::WORKTREE
            .union(ChangedAreas::INDEX)
            .union(ChangedAreas::HEAD);
        if !areas.intersects(files) {
            return;
        }
        let keys: Vec<String> = self
            .state()
            .tabs
            .iter()
            .filter(|t| t.kind == TabKind::Repo && t.repo_id.as_deref() == Some(repo_id))
            .filter_map(|t| t.path.clone())
            .collect();
        for key in &keys {
            self.edit_arch(key, |v| {
                if v.raw.is_none() || v.stale {
                    return false;
                }
                v.stale = true;
                true
            });
        }
        if areas.intersects(ChangedAreas::HEAD) {
            for key in &keys {
                let read = self
                    .state()
                    .architecture
                    .views
                    .get(key)
                    .is_some_and(|v| v.model.is_some());
                if read {
                    self.load_arch_history(key);
                }
            }
        }
        self.arch_auto_refresh();
    }

    /// Reads the active tab's folder again when its view is shown and stale and the window is
    /// active, at most once every [`ARCH_REFRESH_MS`] (a later one waits for its turn).
    pub(super) fn arch_auto_refresh(&self) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let due = s
            .active_architecture()
            .is_some_and(|v| v.shown && v.stale && !matches!(v.status, ArchStatus::Loading { .. }));
        drop(s);
        if !due {
            return;
        }
        let now = self.now_ms();
        let wait = {
            let inner = self.inner();
            if !inner.window_active || inner.disposed {
                return;
            }
            let step = i64::try_from(ARCH_REFRESH_MS).unwrap_or(i64::MAX);
            inner
                .arch
                .refreshed_ms
                .get(&key)
                .map_or(0, |last| (last.saturating_add(step) - now).max(0))
        };
        if wait == 0 {
            self.read_architecture(false);
            return;
        }
        if !self.inner().arch.refresh_armed.insert(key.clone()) {
            return;
        }
        self.after(u64::try_from(wait).unwrap_or(0), move |store| {
            store.inner().arch.refresh_armed.remove(&key);
            store.arch_auto_refresh();
        });
    }

    /// Forgets the view of `key` (its tab closed): its work is cancelled.
    pub(super) fn forget_architecture(&self, key: &str) {
        let (tokens, timer) = {
            let mut inner = self.inner();
            inner.arch.layouts.remove(key);
            inner.arch.refreshed_ms.remove(key);
            inner.arch.refresh_armed.remove(key);
            inner.arch.seen.remove(key);
            inner.arch.compared.remove(key);
            inner.arch.flows_looked.remove(key);
            inner.arch.flow_inputs.remove(key);
            inner.arch.removals_asked.remove(key);
            (
                [
                    inner.arch.discover.remove(key),
                    inner.arch.export.remove(key),
                    inner.arch.excerpt.remove(key),
                    inner.arch.history.remove(key),
                    inner.arch.baseline.remove(key),
                    inner.arch.removals.remove(key),
                    inner.arch.flows.remove(key),
                ],
                inner.arch.transitions.remove(key),
            )
        };
        // Outside the lock: dropping a handle cancels its timer.
        drop(timer);
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        for token in tokens.into_iter().flatten() {
            token.cancel();
        }
        self.update(|s| s.architecture.views.remove(key).is_some());
    }

    // ------------------------------------------------------------------ what is shown

    /// Shows the diagram tab `diagram`, at the zoom the user chose for it when there is one
    /// ([`ArchView::user_zoom`]); without one the view fits it to its canvas. The Flows tab,
    /// shown for the first time on a repository, looks up the flows found earlier (nothing is
    /// sent).
    pub fn set_arch_diagram(&self, diagram: Diagram) {
        let changed = self.touch_active_arch(|v| {
            if v.diagram == diagram {
                return false;
            }
            v.diagram = diagram;
            v.menu = None;
            restore_user_zoom(v);
            true
        });
        if let Some(key) = changed {
            self.relayout(&key);
            self.lookup_arch_flows(&key);
        }
    }

    /// Selects the element `id` (a part or a relation), or nothing; its excerpts are dropped and
    /// the first evidence row's lines are read at once.
    pub fn select_arch_element(&self, id: Option<ElementId>) {
        let changed = self.touch_active_arch(|v| {
            if v.selection == id {
                return false;
            }
            v.selection = id;
            v.excerpts.clear();
            true
        });
        if let Some(key) = changed {
            self.cancel_arch_excerpts(&key);
            self.load_arch_excerpt(0);
        }
    }

    /// Selects the element `id` and shows the diagram tab that draws it.
    pub fn open_arch_element(&self, id: ElementId) {
        let Some(model) = self
            .state()
            .active_architecture()
            .and_then(|v| v.model.clone())
        else {
            return;
        };
        let diagram = diagram_of(&model, &id);
        let mut new_selection = false;
        let changed = self.touch_active_arch(|v| {
            new_selection = v.selection.as_ref() != Some(&id);
            if !new_selection && v.diagram == diagram {
                return false;
            }
            if new_selection {
                v.selection = Some(id);
                v.excerpts.clear();
            }
            if v.diagram != diagram {
                v.diagram = diagram;
                restore_user_zoom(v);
            }
            true
        });
        if let Some(key) = changed {
            if new_selection {
                self.cancel_arch_excerpts(&key);
                self.load_arch_excerpt(0);
            }
            self.relayout(&key);
        }
    }

    /// Components: the container whose parts are drawn (`None`: every part).
    pub fn set_arch_focus_container(&self, id: Option<ElementId>) {
        let changed = self.edit_active_arch(|v| {
            if v.focus_container == id {
                return false;
            }
            v.focus_container = id;
            v.menu = None;
            true
        });
        if let Some(key) = changed {
            self.relayout(&key);
        }
    }

    /// Containers: the environment that dims what is not deployed there (`None`: all).
    pub fn set_arch_environment(&self, id: Option<ElementId>) {
        let changed = self.edit_active_arch(|v| {
            if v.environment == id {
                return false;
            }
            v.environment = id;
            true
        });
        if let Some(key) = changed {
            self.relayout(&key);
        }
    }

    /// Components: whether development dependencies are drawn.
    pub fn set_arch_show_dev(&self, on: bool) {
        let changed = self.edit_active_arch(|v| {
            if v.show_dev == on {
                return false;
            }
            v.show_dev = on;
            true
        });
        if let Some(key) = changed {
            self.relayout(&key);
        }
    }

    /// The outline's filter.
    pub fn set_arch_filter(&self, filter: &str) {
        self.edit_active_arch(|v| {
            if v.filter == filter {
                return false;
            }
            filter.clone_into(&mut v.filter);
            true
        });
    }

    /// Collapses or opens the outline's section `name`.
    pub fn toggle_arch_section(&self, name: &str) {
        self.edit_active_arch(|v| {
            if !v.collapsed.remove(name) {
                v.collapsed.insert(name.to_owned());
            }
            true
        });
    }

    /// Opens or closes the group node `key` of the Components tab.
    pub fn toggle_arch_group(&self, key: &str) {
        let changed = self.edit_active_arch(|v| {
            if !v.expanded_groups.remove(key) {
                v.expanded_groups.insert(key.to_owned());
            }
            true
        });
        if let Some(key) = changed {
            self.relayout(&key);
        }
    }

    /// Hides the "Not everything was read" line.
    pub fn dismiss_arch_cuts(&self) {
        self.edit_active_arch(|v| {
            if v.cuts_dismissed {
                return false;
            }
            v.cuts_dismissed = true;
            true
        });
    }

    // ------------------------------------------------------------------ zoom and menus

    /// Sets the diagram's zoom, clamped to [`ARCH_ZOOM_MIN`]..[`ARCH_ZOOM_MAX`], as the zoom the
    /// user chose for the shown diagram ([`ArchView::user_zoom`]).
    pub fn set_arch_zoom(&self, zoom: f64) {
        if zoom.is_nan() {
            return;
        }
        let zoom = zoom.clamp(ARCH_ZOOM_MIN, ARCH_ZOOM_MAX);
        self.touch_active_arch(|v| {
            let recorded = v
                .user_zoom
                .insert(v.diagram, zoom)
                .is_some_and(|old| (old - zoom).abs() < 1e-9);
            if (v.zoom - zoom).abs() < 1e-9 && recorded {
                return false;
            }
            v.zoom = zoom;
            true
        });
    }

    /// Sets the zoom at which the shown diagram fits its canvas (Fit, `0`, and the view's own
    /// fit), clamped as [`set_arch_zoom`](Self::set_arch_zoom) clamps it: the diagram is no
    /// longer at a zoom the user chose, so its entry of [`ArchView::user_zoom`] goes.
    pub fn fit_arch_zoom(&self, zoom: f64) {
        if zoom.is_nan() {
            return;
        }
        let zoom = zoom.clamp(ARCH_ZOOM_MIN, ARCH_ZOOM_MAX);
        self.touch_active_arch(|v| {
            let had = v.user_zoom.remove(&v.diagram).is_some();
            if (v.zoom - zoom).abs() < 1e-9 && !had {
                return false;
            }
            v.zoom = zoom;
            true
        });
    }

    /// One step closer.
    pub fn arch_zoom_in(&self) {
        self.step_arch_zoom(ARCH_ZOOM_STEP);
    }

    /// One step further.
    pub fn arch_zoom_out(&self) {
        self.step_arch_zoom(-ARCH_ZOOM_STEP);
    }

    /// 100 %.
    pub fn reset_arch_zoom(&self) {
        self.set_arch_zoom(1.0);
    }

    fn step_arch_zoom(&self, step: f64) {
        let Some(zoom) = self.state().active_architecture().map(|v| v.zoom) else {
            return;
        };
        // Steps land on hundredths, so that ten steps in and out come back to the same zoom.
        self.set_arch_zoom(((zoom + step) * 100.0).round() / 100.0);
    }

    /// Opens one of the view's menus.
    pub fn open_arch_menu(&self, menu: ArchMenu) {
        self.edit_active_arch(|v| {
            if v.menu == Some(menu) {
                return false;
            }
            v.menu = Some(menu);
            true
        });
    }

    /// Closes the view's menu.
    pub fn close_arch_menu(&self) {
        self.edit_active_arch(|v| v.menu.take().is_some());
    }

    // ------------------------------------------------------------------ highlight and motion

    /// What the pointer is on: a part (on the canvas or through its outline row) or a relation
    /// (through a relation row of Details), or nothing. Only what the diagram draws is kept: on
    /// the Flows tab a participant of the sequence it draws.
    pub fn set_arch_hover(&self, id: Option<ElementId>) {
        self.touch_active_arch(|v| {
            let id = id.filter(|id| draws(v, id, false));
            if v.hover == id {
                return false;
            }
            v.hover = id;
            true
        });
    }

    /// The keyboard's part on the canvas, or none. Only a drawn part is kept: on the Flows tab a
    /// participant of the sequence it draws, and then the keyboard's message is let go of (one
    /// keyboard place at a time).
    pub fn set_arch_cursor(&self, id: Option<ElementId>) {
        self.touch_active_arch(|v| {
            let id = id.filter(|id| draws(v, id, true));
            if v.cursor == id {
                return false;
            }
            if id.is_some() {
                v.flows.step_cursor = None;
            }
            v.cursor = id;
            true
        });
    }

    /// Moves the keyboard's part to the nearest part in the direction of `dir` (within a lane,
    /// then across lanes); from no part, to the first. Group nodes and triggers, which are not
    /// elements, are passed over.
    pub fn move_arch_cursor(&self, dir: Move) {
        let next = {
            let s = self.state();
            let Some(v) = s.active_architecture() else {
                return;
            };
            let Some(layout) = v.layout.as_deref() else {
                return;
            };
            match v.cursor.as_ref().and_then(|c| layout.node_of(c)) {
                Some(at) => cursor_step(layout, at, dir),
                None => cursor_end(layout, false),
            }
        };
        if next.is_some() {
            self.set_arch_cursor(next);
        }
    }

    /// Moves the keyboard's part to the first part (Home).
    pub fn arch_cursor_first(&self) {
        self.arch_cursor_end(false);
    }

    /// Moves the keyboard's part to the last part (End).
    pub fn arch_cursor_last(&self) {
        self.arch_cursor_end(true);
    }

    fn arch_cursor_end(&self, last: bool) {
        let next = self
            .state()
            .active_architecture()
            .and_then(|v| v.layout.as_deref().and_then(|l| cursor_end(l, last)));
        if next.is_some() {
            self.set_arch_cursor(next);
        }
    }

    /// Whether the diagram's canvas has the keyboard focus (the view reports it).
    pub fn set_arch_canvas_focus(&self, focused: bool) {
        self.touch_active_arch(|v| {
            if v.canvas_focus == focused {
                return false;
            }
            v.canvas_focus = focused;
            true
        });
    }

    /// The legend entry under the pointer or focused, or none.
    pub fn set_arch_legend_hover(&self, key: Option<LegendKey>) {
        self.touch_active_arch(|v| {
            if v.legend_hover == key {
                return false;
            }
            v.legend_hover = key;
            true
        });
    }

    /// The **Labels** chip: every link's label, or only those of the highlighted part.
    pub fn set_arch_labels_always(&self, on: bool) {
        self.touch_active_arch(|v| {
            if v.labels_always == on {
                return false;
            }
            v.labels_always = on;
            true
        });
    }

    /// Opens or closes the legend (a closed legend has no entry under the pointer).
    pub fn toggle_arch_legend(&self) {
        self.touch_active_arch(|v| {
            v.legend_open = !v.legend_open;
            if !v.legend_open {
                v.legend_hover = None;
            }
            true
        });
    }

    /// Opens or closes the outline of the active tab's Architecture ([`AppStore::toggle_panel`] of
    /// the left panel while Architecture is shown). Each tab keeps its choice while the app
    /// runs; the repository's left panel is not touched.
    pub fn toggle_arch_outline(&self) {
        self.edit_active_arch(|v| {
            v.outline_open = !v.outline_open;
            true
        });
    }

    /// The canvas was first used on the active tab (a press on it, the wheel, a pinch or a
    /// key): its hint goes for good on that tab.
    pub fn dismiss_arch_hint(&self) {
        self.edit_active_arch(|v| {
            if v.hint_dismissed {
                return false;
            }
            v.hint_dismissed = true;
            true
        });
    }

    /// The **Motion** chip. Turned off, a running transition ends at once and no fade is kept.
    pub fn set_arch_motion(&self, on: bool) {
        let changed = self.touch_active_arch(|v| {
            if v.motion == on {
                return false;
            }
            v.motion = on;
            true
        });
        if let Some(key) = changed.filter(|_| !on) {
            self.end_arch_transition(&key);
        }
    }

    /// The window came to the front, or a pan ended: a touch of the diagram, so the dots run
    /// again for [`FLOW_REST_MS`](crate::architecture::FLOW_REST_MS).
    pub fn wake_arch_flow(&self) {
        let now = self.now_ms();
        self.edit_active_arch(|v| {
            if v.flow_since_ms == now {
                return false;
            }
            v.flow_since_ms = now;
            true
        });
    }

    /// Whether the system asks for reduced motion (the window reads it when it starts and when
    /// it becomes active). Asked for, nothing in Architecture moves: every transition ends at
    /// once and no fade is kept.
    pub fn set_reduce_motion(&self, on: bool) {
        let mut released = Vec::new();
        self.update_with_inner(|s, inner| {
            if s.reduce_motion == on {
                return false;
            }
            s.reduce_motion = on;
            if on {
                for v in s.architecture.views.values_mut() {
                    v.fade = None;
                    v.transition = None;
                }
                released = inner.arch.take_timers();
            }
            true
        });
        // Outside the lock: dropping a handle cancels its timer.
        drop(released);
    }

    // ------------------------------------------------------------------ evidence

    fn cancel_arch_excerpts(&self, key: &str) {
        let token = self.inner().arch.excerpt.remove(key);
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(token) = token {
            token.cancel();
        }
    }

    /// Reads the cited lines of the selection's evidence row `index` (once: the excerpt is kept
    /// until the selection changes). A removed part's evidence is read from the baseline's
    /// commit; with the saved model as the baseline there is no commit to read it from.
    pub fn load_arch_excerpt(&self, index: usize) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let Some(view) = s.architecture.views.get(&key) else {
            return;
        };
        let removed = view
            .selection
            .as_ref()
            .is_some_and(|id| shown_status(view.diff.as_deref(), id) == Some(Status::Removed));
        let model = if removed {
            view.merged.clone()
        } else {
            view.model.clone()
        };
        let (Some(model), Some(selection)) = (model, view.selection.clone()) else {
            return;
        };
        if view.excerpts.contains_key(&index) {
            return;
        }
        let Some(e) = evidence_of(&model, &selection).into_iter().nth(index) else {
            return;
        };
        // A removed part's evidence: the baseline's commit, or none for the saved model.
        let at = match &view.baseline {
            BaselineState::Ready { oid, .. } if removed => Some(oid.clone()),
            _ => None,
        };
        drop(s);
        if matches!(at, Some(None)) {
            self.edit_arch(&key, |v| {
                v.excerpts
                    .insert(index, ExcerptState::Failed(ONLY_SAVED_TEXT.to_owned()));
                true
            });
            return;
        }
        let bridge = self.deps.bridge.clone().filter(|_| !self.arch_demo(&key));
        let Some(bridge) = bridge else {
            // The demo repository: the text of the files its evidence cites.
            let (start, lines) = e.lines.map_or((1, 1), |l| (l.start, l.lines));
            let state = demo_excerpt(&e.path, start, lines, removed).map_or_else(
                || ExcerptState::Failed(DEMO_EXCERPT_TEXT.to_owned()),
                |x| ExcerptState::Ready(Arc::new(x)),
            );
            self.edit_arch(&key, |v| {
                v.excerpts.insert(index, state);
                true
            });
            return;
        };
        let token = {
            let mut inner = self.inner();
            inner.arch.excerpt.entry(key.clone()).or_default().clone()
        };
        self.edit_arch(&key, |v| {
            v.excerpts.insert(index, ExcerptState::Loading);
            true
        });
        let (start, lines) = e.lines.map_or((1, 1), |l| (l.start, l.lines));
        let opts = CallOptions::with_cancel(token.clone());
        let pending = match at.flatten() {
            Some(rev) => bridge.architecture_excerpt_at(
                key.clone(),
                rev,
                e.path.to_string(),
                start,
                lines,
                opts,
            ),
            None => {
                bridge.architecture_excerpt(key.clone(), e.path.to_string(), start, lines, opts)
            }
        };
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            if token.is_cancelled() {
                return;
            }
            let state = match result {
                Ok(x) => ExcerptState::Ready(Arc::new(x)),
                Err(e) => ExcerptState::Failed(e.message),
            };
            store.edit_arch(&key, |v| {
                if v.selection.as_ref() != Some(&selection)
                    || v.excerpts.get(&index) != Some(&ExcerptState::Loading)
                {
                    return false;
                }
                v.excerpts.insert(index, state);
                true
            });
        });
    }

    /// Copies "path:line" of the selection's evidence row `index`.
    pub fn copy_arch_evidence(&self, index: usize) {
        let s = self.state();
        let Some(view) = s.active_architecture() else {
            return;
        };
        let (Some(model), Some(selection)) = (&view.model, &view.selection) else {
            return;
        };
        let Some(e) = evidence_of(model, selection).into_iter().nth(index) else {
            return;
        };
        drop(s);
        let text = evidence_copy_text(&e);
        self.copy_text(&text, &text);
    }

    // ------------------------------------------------------------------ save

    /// Writes the model as discovered (plus the carried flows), the corrections and the export
    /// choices to `.gitaverse/architecture.json`. Refused for a file from a newer Gitaverse; the
    /// demo writes nothing.
    pub fn save_architecture(&self) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let Some(view) = s.architecture.views.get(&key) else {
            return;
        };
        if self.arch_demo(&key) {
            drop(s);
            self.toast(DEMO_SAVE_TEXT, ToastOptions::with_icon("info"));
            return;
        }
        if view.saved_file == SavedFile::Newer {
            drop(s);
            self.toast(SAVE_REFUSED_TEXT, ToastOptions::with_icon("block"));
            return;
        }
        let Some(document) = document_of(view) else {
            return;
        };
        drop(s);
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let pending = bridge.architecture_save(key.clone(), document.clone(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            let result = pending.await;
            let Some(store) = me.upgrade() else { return };
            match result {
                Ok(()) => {
                    store.edit_arch(&key, |v| {
                        v.saved_document = Some(Arc::new(document));
                        v.saved_file = SavedFile::Present;
                        SAVED_TEXT.clone_into(&mut v.announce);
                        v.announce_error = false;
                        true
                    });
                }
                Err(e) if e.code == "Cancelled" => {}
                Err(e) => {
                    let message = e.message.clone();
                    store.edit_arch(&key, |v| {
                        v.announce = message;
                        v.announce_error = true;
                        true
                    });
                    store.error(e.message, ToastOptions::default());
                }
            }
        });
    }

    // ------------------------------------------------------------------ export

    /// Opens the Export dialog on the remembered target, sections and pinned baseline of "What
    /// changed since …" ([`export_changes_choice`]), and asks for its plan.
    pub fn open_arch_export(&self) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let Some(view) = s.architecture.views.get(&key) else {
            return;
        };
        if view.model.is_none() {
            return;
        }
        if self.arch_demo(&key) {
            drop(s);
            self.toast(DEMO_EXPORT_TEXT, ToastOptions::with_icon("info"));
            return;
        }
        let request = request_of(&view.export_prefs);
        let choice = export_changes_choice(view);
        drop(s);
        self.update(|s| {
            let Some(v) = s.architecture.views.get_mut(&key) else {
                return false;
            };
            v.export = Some((request, ExportDialog::Preparing));
            v.export_changes = Some(choice);
            v.menu = None;
            s.modal = Some(Modal::ArchExport);
            true
        });
        self.arch_export_refresh(&key);
    }

    /// Changes the Export dialog's target or sections and asks for the plan again, cancelling
    /// the earlier one. The section "What changed since …" stays as the dialog's choice says,
    /// whatever `request.changes` holds.
    pub fn set_arch_export(&self, request: ArchExportRequest) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let open = self.edit_arch(&key, |v| {
            let Some((current, _)) = &v.export else {
                return false;
            };
            let request = ArchExportRequest {
                changes: current.changes.clone(),
                ..request
            };
            v.export = Some((request, ExportDialog::Preparing));
            true
        });
        if open {
            self.arch_export_refresh(&key);
        }
    }

    /// A new token for the export of `key`, the earlier one cancelled.
    pub(super) fn arch_export_token(&self, key: &str) -> CancellationToken {
        let token = CancellationToken::new();
        let (previous, disposed) = {
            let mut inner = self.inner();
            if inner.disposed {
                (None, true)
            } else {
                (
                    inner.arch.export.insert(key.to_owned(), token.clone()),
                    false,
                )
            }
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(previous) = previous {
            previous.cancel();
        }
        if disposed {
            token.cancel();
        }
        token
    }

    /// Asks for the plan of `request`, which the dialog of `key` holds; its answer is shown
    /// while the dialog still holds that request and is preparing.
    pub(super) fn preview_arch_export(&self, key: &str, request: ArchExportRequest) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let Some(model) = self
            .state()
            .architecture
            .views
            .get(key)
            .and_then(|v| v.model.clone())
        else {
            return;
        };
        let token = self.arch_export_token(key);
        let pending = bridge.architecture_export_preview(
            key.to_owned(),
            model,
            request.clone(),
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
            let dialog = match result {
                Ok(plan) => ExportDialog::Ready(Arc::new(plan)),
                Err(e) => ExportDialog::Failed(e.message),
            };
            store.edit_arch(&key, |v| match &mut v.export {
                Some((r, state)) if *r == request && *state == ExportDialog::Preparing => {
                    *state = dialog;
                    true
                }
                _ => false,
            });
        });
    }

    /// Writes the planned export: the dialog closes, a toast names the files written (with
    /// "Show changes" on a repository tab) and the target, the sections and the pinned baseline
    /// of "What changed since …" (its `rev`, or `None` when the section is off) are remembered
    /// for the next Save. A failure stays in the dialog.
    pub fn confirm_arch_export(&self) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let repo_tab = s.active_tab().is_some_and(|t| t.kind == TabKind::Repo);
        let Some(view) = s.architecture.views.get(&key) else {
            return;
        };
        let Some((request, ExportDialog::Ready(plan))) = view.export.clone() else {
            return;
        };
        let Some(model) = view.model.clone() else {
            return;
        };
        let changes_since = view
            .export_changes
            .as_ref()
            .filter(|c| c.on && request.changes.is_some())
            .and_then(|c| c.pinned.as_ref())
            .map(|p| Arc::<str>::from(p.rev.as_str()));
        drop(s);
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        self.edit_arch(&key, |v| {
            v.export = Some((request.clone(), ExportDialog::Writing));
            true
        });
        let token = self.arch_export_token(&key);
        let pending = bridge.architecture_export_write(
            key.clone(),
            model,
            request.clone(),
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
                Ok(paths) => {
                    let text = exported_text(&paths);
                    let target = request
                        .choice
                        .as_ref()
                        .map_or_else(|| target_of(&plan.recommended), target_of);
                    let announce = text.clone();
                    store.update(|s| {
                        let Some(v) = s.architecture.views.get_mut(&key) else {
                            return false;
                        };
                        v.export = None;
                        v.export_changes = None;
                        v.export_prefs.target = Some(Arc::from(target.as_str()));
                        v.export_prefs.sections = request.sections;
                        v.export_prefs.changes_since = changes_since;
                        v.announce = announce;
                        v.announce_error = false;
                        if s.modal == Some(Modal::ArchExport) {
                            s.modal = None;
                        }
                        true
                    });
                    let mut options = ToastOptions::with_icon("download");
                    if repo_tab {
                        options.actions.push(ToastAction {
                            label: "Show changes".to_owned(),
                            run: store.callback(|store| {
                                store.hide_architecture();
                                store.select_wip();
                            }),
                        });
                    }
                    store.toast(text, options);
                }
                Err(e) => {
                    store.edit_arch(&key, |v| {
                        v.export = Some((request, ExportDialog::Failed(e.message)));
                        true
                    });
                }
            }
        });
    }

    /// Closes the Export dialog without writing anything (Cancel, Escape, a click outside).
    pub fn cancel_arch_export(&self) {
        let key = self.arch_key();
        if let Some(key) = &key {
            let token = self.inner().arch.export.remove(key);
            // Outside the lock: cancellation runs the tokens' callbacks synchronously.
            if let Some(token) = token {
                token.cancel();
            }
        }
        self.update(|s| {
            let mut changed = false;
            if let Some(v) = key.as_ref().and_then(|k| s.architecture.views.get_mut(k)) {
                changed |= v.export.take().is_some();
                changed |= v.export_changes.take().is_some();
            }
            if s.modal == Some(Modal::ArchExport) {
                s.modal = None;
                changed = true;
            }
            changed
        });
    }
}
