//! The baseline of the Export dialog's "What changed since …" (F-198, F-199; ui-spec.md section
//! 9, design.md sections 7.3 and 8): it is **pinned** to a tag or a commit, never "30 days ago",
//! so that exporting again writes the same text; it is remembered with the export choices
//! (`ExportPrefs::changes_since` holds its `rev`) and offered again.
//!
//! - [`pin_label`] is the one function that names a pin, wherever it comes from: a whole commit
//!   id reads "a1b2c3d, 9 Nov 2026" (the commit's date in UTC, never in the local time zone, so
//!   that two people write one heading for one commit), any other revision is its own label.
//! - [`pinned_baseline`] is what the view's Since pins; [`export_changes_choice`] is the
//!   dialog's choice when it opens.

use std::sync::Arc;

use super::{
    ArchModel, ArchView, BaselineState, ExportChangesChoice, PinnedBaseline, Since, day_text,
    short_oid,
};

/// The tooltip of the disabled check box "What changed since …".
pub const EXPORT_CHANGES_DISABLED: &str =
    "Choose a commit or a tag in Since to export what changed.";

/// Whether `rev` is a whole commit id: 40 (SHA-1) or 64 (SHA-256) hexadecimal characters.
pub fn is_commit_id(rev: &str) -> bool {
    matches!(rev.len(), 40 | 64) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// How a pinned baseline is named, in the dialog and in the document's heading: a whole commit
/// id is its first seven characters and, once its commit's time is known, the date in UTC
/// ("a1b2c3d, 9 Nov 2026"); any other revision (a tag, what the user typed) is its own label.
pub fn pin_label(rev: &str, time_ms: Option<i64>) -> String {
    if !is_commit_id(rev) {
        return rev.to_owned();
    }
    match time_ms {
        Some(t) => format!("{}, {}", short_oid(rev), day_text(t)),
        None => short_oid(rev).to_owned(),
    }
}

/// The pin of `rev` with the time of its commit when that is known.
fn pin(rev: &str, time_ms: Option<i64>) -> PinnedBaseline {
    PinnedBaseline {
        rev: rev.to_owned(),
        label: pin_label(rev, time_ms),
    }
}

/// What the view's Since pins (ui-spec.md section 9): a tag gives the tag; a typed revision the
/// text as typed (trimmed); a relative choice that is ready (the last commit, some commits or
/// days ago) the commit it resolves to now; the saved model and nothing the newest tag, when
/// there is one. `None` on a folder without git and when there is nothing to pin.
pub fn pinned_baseline(view: &ArchView) -> Option<PinnedBaseline> {
    if !view.repository {
        return None;
    }
    let ready = match &view.baseline {
        BaselineState::Ready { oid, time_ms, .. } => Some((oid.as_deref(), *time_ms)),
        _ => None,
    };
    let ready_time = ready.and_then(|(_, t)| t);
    match &view.since {
        Since::Tag(name) => Some(pin(name, ready_time)),
        Since::Rev(text) => {
            let rev = text.trim();
            (!rev.is_empty()).then(|| pin(rev, ready_time))
        }
        Since::LastCommit | Since::CommitsAgo(_) | Since::DaysAgo(_) => match ready {
            Some((Some(oid), time)) => Some(pin(oid, time)),
            _ => None,
        },
        Since::Auto | Since::Saved | Since::Nothing => {
            let tag = view.baselines.as_deref()?.tags.first()?;
            Some(pin(&tag.name, Some(tag.commit.time_ms)))
        }
    }
}

/// The view's own baseline model (as it was read, without the corrections) and its commit's
/// time, when the view's baseline is ready and is `rev`: its commit, or the tag or the revision
/// its Since names.
pub(crate) fn view_base(view: &ArchView, rev: &str) -> Option<(Arc<ArchModel>, Option<i64>)> {
    let BaselineState::Ready { oid, time_ms, .. } = &view.baseline else {
        return None;
    };
    let named = match &view.since {
        Since::Tag(t) => t == rev,
        Since::Rev(t) => t.trim() == rev,
        _ => false,
    };
    (named || oid.as_deref() == Some(rev))
        .then(|| view.baseline_model.clone().map(|m| (m, *time_ms)))
        .flatten()
}

/// The dialog's choice of "What changed since …" when it opens: the remembered pin, on, when
/// the saved choices hold one (its label written again by [`pin_label`], with the date when
/// the view's baseline is this commit); else what the view pins, off. The view's own pin is
/// offered as a link when it differs. On a folder without git, and with nothing to pin, the
/// check box is disabled with [`EXPORT_CHANGES_DISABLED`].
pub fn export_changes_choice(view: &ArchView) -> ExportChangesChoice {
    if !view.repository {
        return ExportChangesChoice {
            disabled: Some(EXPORT_CHANGES_DISABLED.to_owned()),
            ..ExportChangesChoice::default()
        };
    }
    let current = pinned_baseline(view);
    let (pinned, on) = match view.export_prefs.changes_since.as_deref() {
        Some(rev) => {
            let time = view_base(view, rev).and_then(|(_, t)| t);
            (Some(pin(rev, time)), true)
        }
        None => (current.clone(), false),
    };
    let view_choice = current.filter(|c| pinned.as_ref().is_none_or(|p| p.rev != c.rev));
    let disabled = pinned.is_none().then(|| EXPORT_CHANGES_DISABLED.to_owned());
    ExportChangesChoice {
        pinned,
        on,
        view_choice,
        disabled,
    }
}

/// The check box's label: "What changed since v1.4.0", or "What changed" with nothing pinned.
pub fn export_changes_text(choice: &ExportChangesChoice) -> String {
    match &choice.pinned {
        Some(p) => format!("What changed since {}", p.label),
        None => "What changed".to_owned(),
    }
}

/// The link button's label: "Use the view's: a1b2c3d, 9 Nov 2026".
pub fn export_view_choice_text(pin: &PinnedBaseline) -> String {
    format!("Use the view's: {}", pin.label)
}

#[cfg(test)]
#[path = "pins_tests.rs"]
mod tests;
