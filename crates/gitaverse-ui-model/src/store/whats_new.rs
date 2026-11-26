//! "What's new in Gitaverse" in the store (Rust addition, F-148).
//!
//! [`AppStore::start`] reads what the user last saw at the same time as the other loads, and
//! once the restored tabs and the command-line folders are open it compares that record with
//! the release notes built into this binary ([`AppStore::set_release_notes`]):
//!
//! - nothing recorded and no sign of earlier use: the very first launch; the notes are
//!   recorded silently;
//! - nothing recorded but recent repositories or saved tabs: the first update that has this
//!   feature; the latest notes show;
//! - notes never seen or seen at another revision: those show, marked "Updated" when changed (a
//!   record written by a build that still showed the changelog names none of the notes' ids,
//!   so every note shows once);
//! - otherwise nothing shows, and the record is rewritten only when it changed.
//!
//! The dialog never covers one the user already has open: it waits until no dialog,
//! confirmation, palette or credential prompt is open. A dialog or credential prompt opened
//! over it (a shortcut, a sign-in) sends it back to waiting, so it opens again once that one
//! closes. Closing it records what was shown;
//! quitting while it is open does not, so it shows again on the next launch. "What's new" in
//! the palette opens it any time and records nothing. A note's "Show me"
//! ([`AppStore::whats_new_show_me`]) closes it as Close does and opens the feature.

use std::sync::Arc;

use gitaverse_kernel::BoxFuture;

use super::AppStore;
use crate::bridge::{BridgeResult, GitBridge};
use crate::state::{AppState, Modal};
use crate::whats_new::{
    BuildInfo, LATEST_PER_GROUP, ReleaseNotes, SeenNotes, ShowMe, WhatsNewView, last_shown, latest,
    new_since, record,
};

/// A dialog, confirmation, palette or credential prompt is open.
fn overlay_open(s: &AppState) -> bool {
    s.modal.is_some() || s.confirm.is_some() || s.palette || s.credential.is_some()
}

/// The dialog has a view but another dialog (or none) took its place.
fn replaced(s: &AppState) -> bool {
    s.whats_new.view.is_some() && s.modal != Some(Modal::WhatsNew)
}

fn has_entries(notes: &ReleaseNotes) -> bool {
    !notes.is_empty()
}

impl AppStore {
    /// The release notes and the build of this binary (the desktop, right after creating the
    /// store). Without them nothing is checked and the palette's "What's new" says the build
    /// has no release notes.
    pub fn set_release_notes(&self, notes: Arc<ReleaseNotes>, build: BuildInfo) {
        self.inner().release_notes = Some((notes, build));
    }

    /// Starts reading the record, when the check is on (a bridge, the session not turned off,
    /// release notes set).
    pub(super) fn begin_whats_new(
        &self,
        bridge: &Arc<dyn GitBridge>,
    ) -> Option<BoxFuture<'static, BridgeResult<Option<SeenNotes>>>> {
        {
            let mut inner = self.inner();
            let enabled = inner.session != super::session::SessionPhase::Disabled
                && inner.session_options.restore
                && inner.session_options.save
                && inner.release_notes.is_some();
            inner.whats_new_enabled = enabled;
            if !enabled {
                return None;
            }
        }
        Some(bridge.whats_new_seen(self.call_options()))
    }

    /// Compares the record with the built-in release notes once the tabs are open (see the module
    /// documentation). `had_use`: there were recent repositories or saved tabs.
    pub(super) fn check_whats_new(&self, seen: BridgeResult<Option<SeenNotes>>, had_use: bool) {
        let (notes, build) = {
            let inner = self.inner();
            if !inner.whats_new_enabled || inner.disposed {
                return;
            }
            let Some((notes, build)) = inner.release_notes.clone() else {
                return;
            };
            (notes, build)
        };
        let now = self.now_ms();
        match seen {
            Err(e) => {
                tracing::debug!(code = %e.code, "ui.store.whatsNewUnread");
            }
            Ok(None) => {
                let view = latest(&notes, LATEST_PER_GROUP);
                if had_use && !view.is_empty() {
                    let shown = record(&notes, &build, &view.ids(), now);
                    self.show_whats_new(Arc::new(view), shown);
                } else {
                    self.write_whats_new(record(&notes, &build, &[], now));
                }
            }
            Ok(Some(seen)) => {
                self.inner().whats_new_seen = Some(seen.clone());
                let view = new_since(&notes, &seen);
                if view.is_empty() {
                    let next = record(&notes, &build, &seen.last_shown, now);
                    if !next.same_as(&seen) {
                        self.write_whats_new(next);
                    }
                } else {
                    let shown = record(&notes, &build, &view.ids(), now);
                    self.show_whats_new(Arc::new(view), shown);
                }
            }
        }
    }

    /// Opens the dialog with `view` (closing it writes `record`), or keeps it until no overlay
    /// is open.
    fn show_whats_new(&self, view: Arc<WhatsNewView>, shown: SeenNotes) {
        self.inner().whats_new_pending = Some((view, shown));
        self.settle_whats_new();
        self.watch_whats_new();
    }

    /// Watches the store while the dialog of an update is open or waiting: another dialog or a
    /// credential prompt that replaces it (Ctrl+/, Ctrl+Shift+O, a sign-in) sends it back to
    /// waiting, and the waiting dialog opens the first time no overlay is open (after the change
    /// that closed the last one has finished: the work is spawned).
    fn watch_whats_new(&self) {
        if self.inner().whats_new_listener.is_some() {
            return;
        }
        let me = self.me.clone();
        let listener = self.subscribe(move || {
            let Some(store) = me.upgrade() else {
                return;
            };
            if !store.whats_new_unsettled(&store.state()) {
                return;
            }
            let me = store.me.clone();
            store.spawn(async move {
                if let Some(store) = me.upgrade() {
                    store.settle_whats_new();
                }
            });
        });
        let old = self.inner().whats_new_listener.replace(listener);
        drop(old);
    }

    /// The dialog was replaced by another one, or it waits and no overlay is open.
    fn whats_new_unsettled(&self, s: &AppState) -> bool {
        let pending = self.inner().whats_new_pending.is_some();
        replaced(s) || (pending && !overlay_open(s))
    }

    /// Sends a replaced dialog back to waiting (with its record; one the palette opened is
    /// dropped) and opens the waiting one when no overlay is open. Stops watching once nothing
    /// is open or waiting.
    fn settle_whats_new(&self) {
        let mut idle = false;
        self.update_with_inner(|s, inner| {
            let mut changed = false;
            if replaced(s) {
                let view = s.whats_new.view.take();
                s.whats_new.empty_notes = false;
                if let (Some(view), Some(shown)) = (view, inner.whats_new_record.take()) {
                    inner.whats_new_pending = Some((view, shown));
                }
                changed = true;
            }
            if !overlay_open(s)
                && let Some((view, shown)) = inner.whats_new_pending.take()
            {
                inner.whats_new_record = Some(shown);
                s.whats_new.view = Some(view);
                s.whats_new.empty_notes = false;
                s.modal = Some(Modal::WhatsNew);
                changed = true;
            }
            idle = inner.whats_new_pending.is_none() && s.whats_new.view.is_none();
            changed
        });
        if idle {
            let listener = self.inner().whats_new_listener.take();
            drop(listener);
        }
    }

    /// "What's new" in the palette: the notes shown at the last update if they are still in
    /// the release notes, else the latest entries. It records nothing (unless the dialog of an
    /// update was waiting or is open: that one shows instead).
    pub fn open_whats_new(&self) {
        let (release, seen) = {
            let inner = self.inner();
            (inner.release_notes.clone(), inner.whats_new_seen.clone())
        };
        let notes = release.map(|(notes, _)| notes).unwrap_or_default();
        let empty = !has_entries(&notes);
        let view = seen
            .as_ref()
            .and_then(|seen| last_shown(&notes, seen))
            .unwrap_or_else(|| latest(&notes, LATEST_PER_GROUP));
        self.update_with_inner(|s, inner| {
            s.palette = false;
            s.palette_mode = crate::state::PaletteMode::Commands;
            if s.modal == Some(Modal::WhatsNew) && inner.whats_new_record.is_some() {
                // The dialog of an update is already open: it stays, with its record.
                return true;
            }
            let view = if let Some((pending, shown)) = inner.whats_new_pending.take() {
                inner.whats_new_record = Some(shown);
                pending
            } else {
                inner.whats_new_record = None;
                Arc::new(view)
            };
            s.whats_new.view = Some(view);
            s.whats_new.empty_notes = empty;
            s.modal = Some(Modal::WhatsNew);
            true
        });
        self.watch_whats_new();
    }

    /// Closes the dialog and records what it showed after an update (Close, the corner X,
    /// Escape and the backdrop all come here). A failed write is only logged: the entries show
    /// again on the next launch.
    pub fn close_whats_new(&self) {
        let mut shown = None;
        self.update_with_inner(|s, inner| {
            shown = inner.whats_new_record.take();
            let open = s.modal == Some(Modal::WhatsNew) || s.whats_new.view.is_some();
            if s.modal == Some(Modal::WhatsNew) {
                s.modal = None;
            }
            s.whats_new.view = None;
            s.whats_new.empty_notes = false;
            open
        });
        let listener = {
            let mut inner = self.inner();
            if inner.whats_new_pending.is_none() {
                inner.whats_new_listener.take()
            } else {
                None
            }
        };
        drop(listener);
        if let Some(shown) = shown {
            self.write_whats_new(shown);
        }
    }

    /// A note's "Show me": closes the dialog and records it exactly as Close does (which also
    /// stops watching, so it does not come back when the feature's dialog closes), then opens
    /// the feature. The palette's "What's new" brings the list back.
    pub fn whats_new_show_me(&self, action: ShowMe) {
        self.close_whats_new();
        match action {
            ShowMe::Shortcuts => self.open_shortcuts(),
            ShowMe::Profile => self.open_profile_editor(),
            ShowMe::Imagination => self.open_imagination(),
            ShowMe::InitGit => self.init_active(),
            ShowMe::AnalysisSettings => self.open_analysis_settings(),
        }
    }

    /// Writes the record (and keeps it for the palette once written).
    fn write_whats_new(&self, seen: SeenNotes) {
        let Some(bridge) = self.deps.bridge.clone() else {
            return;
        };
        if !self.inner().whats_new_enabled {
            return;
        }
        let pending = bridge.record_whats_new(seen.clone(), self.call_options());
        let me = self.me.clone();
        self.spawn(async move {
            match pending.await {
                Ok(()) => {
                    if let Some(store) = me.upgrade() {
                        store.inner().whats_new_seen = Some(seen);
                    }
                }
                Err(e) => tracing::debug!(code = %e.code, "ui.store.whatsNewNotRecorded"),
            }
        });
    }
}
