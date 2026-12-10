//! Architecture, a second view of a repository or folder tab (Rust addition, F-197, F-198;
//! ADR-0009): showing and hiding it, discovery through the bridge with its progress and
//! cancellation per tab, the diagram, the selection and the options, the layout of the shown
//! diagram, zoom and menus, the evidence's excerpts, Save and Export.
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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gitaverse_kernel::{CallOptions, CancellationToken};

use super::AppStore;
use crate::architecture::{
    ArchDiscovery, ArchExportRequest, ArchMenu, ArchModel, ArchPhase, ArchStatus, ArchView,
    DEMO_EXCERPT_TEXT, DEMO_EXPORT_TEXT, DEMO_KEY, DEMO_SAVE_TEXT, Diagram, ElementId,
    ExcerptState, ExportChoice, ExportDialog, ExportPrefs, LayoutOptions, NEEDS_A_FOLDER,
    SAVE_REFUSED_TEXT, SAVED_TEXT, SavedFile, arch_layout, demo_model, diagram_of, document_of,
    evidence_copy_text, evidence_of, exported_text, failed_text, is_canvas, phase_text, ready_text,
    shown_model,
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

/// What a layout was computed from.
#[derive(Clone)]
struct LayoutInputs {
    model: Arc<ArchModel>,
    diagram: Diagram,
    options: LayoutOptions,
}

impl LayoutInputs {
    /// The inputs of `view`'s layout: `None` without a model or for a diagram with no canvas.
    fn of(view: &ArchView) -> Option<Self> {
        let model = view.model.as_ref()?;
        is_canvas(view.diagram).then(|| Self {
            model: Arc::clone(model),
            diagram: view.diagram,
            options: LayoutOptions::of(view),
        })
    }

    fn same(a: Option<&Self>, b: Option<&Self>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                Arc::ptr_eq(&a.model, &b.model) && a.diagram == b.diagram && a.options == b.options
            }
            _ => false,
        }
    }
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
}

impl ArchInner {
    /// Every token, for `dispose`.
    pub(super) fn take_tokens(&mut self) -> Vec<CancellationToken> {
        let mut out: Vec<CancellationToken> = self.discover.drain().map(|(_, t)| t).collect();
        out.extend(self.export.drain().map(|(_, t)| t));
        out.extend(self.excerpt.drain().map(|(_, t)| t));
        out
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
    fn arch_key(&self) -> Option<String> {
        self.state().architecture_key()
    }

    /// Whether the view of `key` is the demo's (no bridge, nothing written).
    fn arch_demo(&self, key: &str) -> bool {
        key == DEMO_KEY || self.deps.bridge.is_none()
    }

    /// Edits the view of `key`; `f` returns whether it changed something.
    fn edit_arch(&self, key: &str, f: impl FnOnce(&mut ArchView) -> bool) -> bool {
        self.update(|s| s.architecture.views.get_mut(key).is_some_and(f))
    }

    /// Edits the active tab's view; returns its key when `f` changed something.
    fn edit_active_arch(&self, f: impl FnOnce(&mut ArchView) -> bool) -> Option<String> {
        let key = self.arch_key()?;
        self.edit_arch(&key, f).then_some(key)
    }

    /// How many layouts the store has computed (tests read it: a hover, a selection, the filter
    /// and the zoom never compute one).
    pub fn arch_layouts_built(&self) -> usize {
        self.inner().arch.built
    }

    /// Computes the layout of the view of `key` off the state lock when what it depends on (the
    /// shown model, the diagram, the options that change what is drawn) changed; identical
    /// inputs keep the same `Arc`.
    fn relayout(&self, key: &str) {
        for _ in 0..3 {
            let s = self.state();
            let Some(view) = s.architecture.views.get(key) else {
                return;
            };
            let inputs = LayoutInputs::of(view);
            let has_layout = view.layout.is_some();
            drop(s);
            let current = self.inner().arch.layouts.get(key).cloned();
            if LayoutInputs::same(inputs.as_ref(), current.as_ref())
                && has_layout == inputs.is_some()
            {
                return;
            }
            let layout = inputs
                .as_ref()
                .map(|i| Arc::new(arch_layout(&i.model, None, i.diagram, &i.options)));
            let mut relaid = Relaid::Retry;
            self.update_with_inner(|s, inner| {
                let Some(view) = s.architecture.views.get_mut(key) else {
                    relaid = Relaid::Gone;
                    return false;
                };
                if !LayoutInputs::same(LayoutInputs::of(view).as_ref(), inputs.as_ref()) {
                    // The view changed while the layout was computed: compute again.
                    return false;
                }
                view.layout = layout;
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
            if relaid != Relaid::Retry {
                return;
            }
        }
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
            self.refresh_architecture();
        }
    }

    /// Goes back to the active tab's usual content.
    pub fn hide_architecture(&self) {
        self.edit_active_arch(|v| {
            if !v.shown {
                return false;
            }
            v.shown = false;
            v.menu = None;
            true
        });
    }

    // ------------------------------------------------------------------ discovery

    /// Reads the active tab's folder again (Refresh, Try again, Read the architecture): a new
    /// discovery that cancels a running one of this tab only.
    pub fn refresh_architecture(&self) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let repo_id = s.active_tab().and_then(|t| t.repo_id.clone());
        drop(s);
        self.discover_architecture(&key, repo_id);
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

    fn discover_architecture(&self, key: &str, repo_id: Option<String>) {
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
        self.relayout(key);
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
        for key in keys {
            self.edit_arch(&key, |v| {
                if v.raw.is_none() || v.stale {
                    return false;
                }
                v.stale = true;
                true
            });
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
            self.refresh_architecture();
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
        let tokens = {
            let mut inner = self.inner();
            inner.arch.layouts.remove(key);
            inner.arch.refreshed_ms.remove(key);
            inner.arch.refresh_armed.remove(key);
            [
                inner.arch.discover.remove(key),
                inner.arch.export.remove(key),
                inner.arch.excerpt.remove(key),
            ]
        };
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        for token in tokens.into_iter().flatten() {
            token.cancel();
        }
        self.update(|s| s.architecture.views.remove(key).is_some());
    }

    // ------------------------------------------------------------------ what is shown

    /// Shows the diagram tab `diagram`.
    pub fn set_arch_diagram(&self, diagram: Diagram) {
        let changed = self.edit_active_arch(|v| {
            if v.diagram == diagram {
                return false;
            }
            v.diagram = diagram;
            v.menu = None;
            true
        });
        if let Some(key) = changed {
            self.relayout(&key);
        }
    }

    /// Selects the element `id` (a part or a relation), or nothing; its excerpts are dropped.
    pub fn select_arch_element(&self, id: Option<ElementId>) {
        let changed = self.edit_active_arch(|v| {
            if v.selection == id {
                return false;
            }
            v.selection = id;
            v.excerpts.clear();
            true
        });
        if let Some(key) = changed {
            self.cancel_arch_excerpts(&key);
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
        let changed = self.edit_active_arch(|v| {
            new_selection = v.selection.as_ref() != Some(&id);
            if !new_selection && v.diagram == diagram {
                return false;
            }
            if new_selection {
                v.selection = Some(id);
                v.excerpts.clear();
            }
            v.diagram = diagram;
            true
        });
        if let Some(key) = changed {
            if new_selection {
                self.cancel_arch_excerpts(&key);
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

    /// Sets the diagram's zoom, clamped to [`ARCH_ZOOM_MIN`]..[`ARCH_ZOOM_MAX`].
    pub fn set_arch_zoom(&self, zoom: f64) {
        if zoom.is_nan() {
            return;
        }
        let zoom = zoom.clamp(ARCH_ZOOM_MIN, ARCH_ZOOM_MAX);
        self.edit_active_arch(|v| {
            if (v.zoom - zoom).abs() < 1e-9 {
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

    // ------------------------------------------------------------------ evidence

    fn cancel_arch_excerpts(&self, key: &str) {
        let token = self.inner().arch.excerpt.remove(key);
        // Outside the lock: cancellation runs the tokens' callbacks synchronously.
        if let Some(token) = token {
            token.cancel();
        }
    }

    /// Reads the cited lines of the selection's evidence row `index` (once: the excerpt is kept
    /// until the selection changes).
    pub fn load_arch_excerpt(&self, index: usize) {
        let s = self.state();
        let Some(key) = s.architecture_key() else {
            return;
        };
        let Some(view) = s.architecture.views.get(&key) else {
            return;
        };
        let (Some(model), Some(selection)) = (view.model.clone(), view.selection.clone()) else {
            return;
        };
        if view.excerpts.contains_key(&index) {
            return;
        }
        let Some(e) = evidence_of(&model, &selection).into_iter().nth(index) else {
            return;
        };
        drop(s);
        let bridge = self.deps.bridge.clone().filter(|_| !self.arch_demo(&key));
        let Some(bridge) = bridge else {
            self.edit_arch(&key, |v| {
                v.excerpts
                    .insert(index, ExcerptState::Failed(DEMO_EXCERPT_TEXT.to_owned()));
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
        let pending = bridge.architecture_excerpt(
            key.clone(),
            e.path.to_string(),
            start,
            lines,
            CallOptions::with_cancel(token.clone()),
        );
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

    /// Opens the Export dialog on the remembered target and sections, and asks for its plan.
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
        drop(s);
        let dialog = request.clone();
        self.update(|s| {
            let Some(v) = s.architecture.views.get_mut(&key) else {
                return false;
            };
            v.export = Some((dialog, ExportDialog::Preparing));
            v.menu = None;
            s.modal = Some(Modal::ArchExport);
            true
        });
        self.preview_arch_export(&key, request);
    }

    /// Changes the Export dialog's target or sections and asks for the plan again, cancelling
    /// the earlier one.
    pub fn set_arch_export(&self, request: ArchExportRequest) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let dialog = request.clone();
        let open = self.edit_arch(&key, |v| {
            if v.export.is_none() {
                return false;
            }
            v.export = Some((dialog, ExportDialog::Preparing));
            true
        });
        if open {
            self.preview_arch_export(&key, request);
        }
    }

    /// A new token for the export of `key`, the earlier one cancelled.
    fn arch_export_token(&self, key: &str) -> CancellationToken {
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

    fn preview_arch_export(&self, key: &str, request: ArchExportRequest) {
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
    /// "Show changes" on a repository tab) and the target and sections are remembered for the
    /// next Save. A failure stays in the dialog.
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
                        v.export_prefs.target = Some(Arc::from(target.as_str()));
                        v.export_prefs.sections = request.sections;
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
            if let Some(v) = key.as_ref().and_then(|k| s.architecture.views.get_mut(k))
                && v.export.take().is_some()
            {
                changed = true;
            }
            if s.modal == Some(Modal::ArchExport) {
                s.modal = None;
                changed = true;
            }
            changed
        });
    }
}
