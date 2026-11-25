//! "What's new" (Rust addition, F-148): what the user last saw, in the core's app state
//! (`appstate/whats-new`), through `appstate.get` and `appstate.set`.
//!
//! The view model keeps hashes as numbers; the app state keeps them as 16 lowercase hex
//! digits (64-bit numbers do not survive JavaScript-compatible JSON tools). An id that does not
//! read back is dropped.

use std::collections::BTreeMap;

use gitaverse_api::methods::{AppstateGet, AppstateSet};
use gitaverse_api::{AppstateGetParams, AppstateGetResult, AppstateSetParams, WhatsNewOp};
use gitaverse_application::{SEEN_ENTRIES_CAP, SeenEntry, WhatsNewSeen};
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::whats_new::parse_hash;
use gitaverse_ui_model::{BridgeResult, EntryId, SeenNotes};

use super::{RepoService, bridge_error};

/// The record as the app state keeps it.
pub fn whats_new_seen_of(seen: &SeenNotes) -> WhatsNewSeen {
    WhatsNewSeen {
        build: seen.build.chars().take(256).collect(),
        recorded_at: u64::try_from(seen.recorded_at_ms).unwrap_or(0),
        entries: seen
            .entries
            .iter()
            .take(SEEN_ENTRIES_CAP)
            .map(|(id, content)| SeenEntry {
                id: id.to_hex(),
                content: format!("{content:016x}"),
            })
            .collect(),
        last_shown: seen
            .last_shown
            .iter()
            .take(SEEN_ENTRIES_CAP)
            .map(|id| id.to_hex())
            .collect(),
    }
}

/// The record as the view model keeps it; ids and hashes that do not read back are dropped.
pub fn seen_notes_of(seen: &WhatsNewSeen) -> SeenNotes {
    let entries: BTreeMap<EntryId, u64> = seen
        .entries
        .iter()
        .filter_map(|e| Some((EntryId::from_hex(&e.id)?, parse_hash(&e.content)?)))
        .collect();
    SeenNotes {
        build: seen.build.clone(),
        recorded_at_ms: i64::try_from(seen.recorded_at).unwrap_or(i64::MAX),
        entries,
        last_shown: seen
            .last_shown
            .iter()
            .filter_map(|id| EntryId::from_hex(id))
            .collect(),
    }
}

impl RepoService {
    /// What the user last saw in "What's new" (Rust addition, F-148); `Ok(None)` when nothing
    /// was ever recorded.
    ///
    /// # Errors
    ///
    /// The core's error when the app state cannot be read.
    pub async fn whats_new_seen(&self, o: &CallOptions) -> BridgeResult<Option<SeenNotes>> {
        let s = self.scoped(None, o);
        let result = self
            .client
            .call::<AppstateGet>(AppstateGetParams::WhatsNew {}, &s.opts)
            .await
            .map_err(|e| bridge_error(&e))?;
        Ok(match result {
            AppstateGetResult::WhatsNew { value } => value.as_ref().map(seen_notes_of),
            _ => None,
        })
    }

    /// Records what the user saw in "What's new" (Rust addition, F-148).
    ///
    /// # Errors
    ///
    /// The core's error when the record cannot be written (for example a document written by
    /// a newer version of the app, which is left alone).
    pub async fn record_whats_new(&self, seen: &SeenNotes, o: &CallOptions) -> BridgeResult<()> {
        let s = self.scoped(None, o);
        self.client
            .call::<AppstateSet>(
                AppstateSetParams::WhatsNew {
                    op: WhatsNewOp::Record,
                    value: whats_new_seen_of(seen),
                },
                &s.opts,
            )
            .await
            .map_err(|e| bridge_error(&e))
    }
}
