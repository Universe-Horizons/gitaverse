//! The Export dialog's section "What changed since …" in the store (F-198, F-199; ui-spec.md
//! section 9, design.md sections 7.3 and 8).
//!
//! The dialog's choice is [`ArchView::export_changes`](crate::architecture::ArchView): the
//! pinned baseline, whether the section is on, the view's own baseline when it differs, and why
//! the check box is disabled. The store, not a view, decides the request's `changes`:
//!
//! - With the section on, the request carries the pin's label and the baseline's model with the
//!   view's corrections applied, exactly as the comparison on screen applies them. The model is
//!   the view's own baseline when the pin is that baseline; otherwise it is read with
//!   `architecture_at(rev)` (the core caches it) while the dialog is preparing. A baseline that
//!   cannot be read is the dialog's reason, and the section is turned off.
//! - The label of a commit id is completed with its date by the time the base arrives (the
//!   commit's author time, by every route), and `since` is built only then: no preview and no
//!   write is ever asked for with a label that still lacks its date, so the remembered pin
//!   writes the same heading as the export before it.

use std::sync::Arc;

use gitaverse_kernel::CallOptions;

use super::AppStore;
use crate::architecture::{
    ArchExportChanges, ArchExportRequest, ArchModel, ExportDialog, is_commit_id, pin_label,
    view_base,
};

/// What the dialog's request needs next.
enum Next {
    /// Its plan.
    Preview(ArchExportRequest),
    /// The base of the pin `rev`, at hand: the view's baseline model and its commit's time.
    Build(String, Arc<ArchModel>, Option<i64>),
    /// The base of the pin `rev`, read from the history.
    Load(String),
}

impl AppStore {
    /// Turns the Export dialog's section "What changed since …" on or off and asks for the plan
    /// again (cancelling the earlier one). Nothing happens while the check box is disabled or
    /// the files are being written.
    pub fn toggle_arch_export_changes(&self, on: bool) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let changed = self.edit_arch(&key, |v| {
            let (Some((request, state)), Some(choice)) = (&mut v.export, &mut v.export_changes)
            else {
                return false;
            };
            if choice.on == on
                || choice.disabled.is_some()
                || choice.pinned.is_none()
                || *state == ExportDialog::Writing
            {
                return false;
            }
            choice.on = on;
            request.changes = None;
            *state = ExportDialog::Preparing;
            true
        });
        if changed {
            self.arch_export_refresh(&key);
        }
    }

    /// The link "Use the view's: …": pins the view's own baseline instead of the remembered
    /// one, turns the section on and asks for the plan again.
    pub fn use_view_baseline_for_export(&self) {
        let Some(key) = self.arch_key() else {
            return;
        };
        let changed = self.edit_arch(&key, |v| {
            let (Some((request, state)), Some(choice)) = (&mut v.export, &mut v.export_changes)
            else {
                return false;
            };
            if *state == ExportDialog::Writing {
                return false;
            }
            let Some(pin) = choice.view_choice.take() else {
                return false;
            };
            choice.pinned = Some(pin);
            choice.on = true;
            choice.disabled = None;
            request.changes = None;
            *state = ExportDialog::Preparing;
            true
        });
        if changed {
            self.arch_export_refresh(&key);
        }
    }

    /// Asks for the plan of the dialog of `key` as its choice of "What changed" says: without
    /// the section; with the section already built; or once its base is at hand (the view's
    /// baseline) or read.
    pub(super) fn arch_export_refresh(&self, key: &str) {
        let next = {
            let s = self.state();
            let Some(v) = s.architecture.views.get(key) else {
                return;
            };
            let Some((request, _)) = &v.export else {
                return;
            };
            let pin = v
                .export_changes
                .as_ref()
                .filter(|c| c.on && c.disabled.is_none())
                .and_then(|c| c.pinned.clone());
            match pin {
                None => Next::Preview(ArchExportRequest {
                    changes: None,
                    ..request.clone()
                }),
                Some(_) if request.changes.is_some() => Next::Preview(request.clone()),
                Some(pin) => match view_base(v, &pin.rev)
                    .filter(|(_, time)| time.is_some() || !is_commit_id(&pin.rev))
                {
                    Some((model, time)) => Next::Build(pin.rev, model, time),
                    None => Next::Load(pin.rev),
                },
            }
        };
        match next {
            Next::Preview(request) => {
                let held = self.edit_arch(key, |v| match &mut v.export {
                    Some((r, ExportDialog::Preparing)) => {
                        r.clone_from(&request);
                        true
                    }
                    _ => false,
                });
                if held {
                    self.preview_arch_export(key, request);
                }
            }
            Next::Build(rev, model, time) => {
                if let Some(request) = self.arch_export_with_base(key, &rev, &model, time) {
                    self.preview_arch_export(key, request);
                }
            }
            Next::Load(rev) => self.load_arch_export_base(key, rev),
        }
    }

    /// Reads the base of the pin `rev` for the dialog of `key` (the dialog stays preparing),
    /// then asks for the plan with it; a failure is the dialog's reason and turns the section
    /// off.
    fn load_arch_export_base(&self, key: &str, rev: String) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        let token = self.arch_export_token(key);
        let pending = bridge.architecture_at(
            key.to_owned(),
            rev.clone(),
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
                Ok(b) => {
                    if let Some(request) =
                        store.arch_export_with_base(&key, &rev, &b.model, Some(b.time_ms))
                    {
                        store.preview_arch_export(&key, request);
                    }
                }
                Err(e) if e.code == "Cancelled" => {}
                Err(e) => {
                    store.edit_arch(&key, |v| {
                        let (Some((_, state)), Some(choice)) =
                            (&mut v.export, &mut v.export_changes)
                        else {
                            return false;
                        };
                        let current = choice.on
                            && *state == ExportDialog::Preparing
                            && choice.pinned.as_ref().is_some_and(|p| p.rev == rev);
                        if !current {
                            return false;
                        }
                        choice.on = false;
                        *state = ExportDialog::Failed(e.message);
                        true
                    });
                }
            }
        });
    }

    /// Completes the pin `rev` of the dialog of `key` with its commit's time and puts the
    /// section into the request: the label ([`pin_label`]) and `model` with the view's
    /// corrections applied. Returns the request to preview; `None` when the dialog has moved on
    /// (closed, the section off, another pin).
    fn arch_export_with_base(
        &self,
        key: &str,
        rev: &str,
        model: &ArchModel,
        time_ms: Option<i64>,
    ) -> Option<ArchExportRequest> {
        let overrides = {
            let s = self.state();
            Arc::clone(&s.architecture.views.get(key)?.overrides)
        };
        let (base, _) = gitaverse_arch_model::apply_overrides(model, &overrides);
        let label = pin_label(rev, time_ms);
        let changes = ArchExportChanges {
            since: label.clone(),
            base: Arc::new(base),
        };
        let mut out = None;
        self.edit_arch(key, |v| {
            let (Some((request, ExportDialog::Preparing)), Some(choice)) =
                (&mut v.export, &mut v.export_changes)
            else {
                return false;
            };
            if !choice.on {
                return false;
            }
            let Some(pin) = choice.pinned.as_mut().filter(|p| p.rev == rev) else {
                return false;
            };
            pin.label = label;
            request.changes = Some(changes);
            out = Some(request.clone());
            true
        });
        out
    }
}
