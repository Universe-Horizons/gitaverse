//! One consent dialog for two purposes (Rust addition, ADR-0007 and ADR-0009): "Send this
//! change to Claude?" for "Analyse with Claude" and "Send these lines to Claude?" for flows.
//!
//! [`consent_request`] computes what the dialog shows from whichever state machine waits for
//! consent: the analysis in [`AnalysisStatus::Consent`] behind [`Modal::AnalysisConsent`], or
//! the active tab's flows in [`FlowsStatus::Review`] behind [`Modal::FlowsConsent`]. The store's
//! dialog actions ([`AppStore::confirm_consent`](crate::AppStore::confirm_consent),
//! [`toggle_exclude`](crate::AppStore::toggle_exclude),
//! [`preview_prompt`](crate::AppStore::preview_prompt),
//! [`close_preview`](crate::AppStore::close_preview), and closing the dialog) act on the
//! purpose shown. Only one consent is open at a time.

use std::sync::Arc;

use crate::analysis::{AnalysisPlan, ConsentReason, ExcludedFile, plan_facts, thousands};
use crate::architecture::{ArchFlowsPlan, FLOWS_CONSENT_TITLE, FlowsStatus};
use crate::state::{AnalysisStatus, AppState, Modal};

/// The consent dialog's title for "Analyse with Claude".
pub const CHANGE_CONSENT_TITLE: &str = "Send this change to Claude?";

/// What a consent is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConsentPurpose {
    /// "Analyse with Claude": the hunks of a change.
    Change,
    /// Flows with Claude: numbered windows of the cited lines.
    Flows,
}

impl ConsentPurpose {
    /// The dialog that asks for it.
    pub const fn modal(self) -> Modal {
        match self {
            Self::Change => Modal::AnalysisConsent,
            Self::Flows => Modal::FlowsConsent,
        }
    }

    /// The purpose of the dialog `modal`, when it is a consent dialog.
    pub const fn of(modal: Modal) -> Option<Self> {
        match modal {
            Modal::AnalysisConsent => Some(Self::Change),
            Modal::FlowsConsent => Some(Self::Flows),
            _ => None,
        }
    }

    /// The dialog's title.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Change => CHANGE_CONSENT_TITLE,
            Self::Flows => FLOWS_CONSENT_TITLE,
        }
    }

    /// The label of the button that sends ("Analyse", "Send").
    pub const fn send_label(self) -> &'static str {
        match self {
            Self::Change => "Analyse",
            Self::Flows => "Send",
        }
    }

    /// The id of the button that sends (`consent-analyse`, `consent-send`).
    pub const fn send_id(self) -> &'static str {
        match self {
            Self::Change => "consent-analyse",
            Self::Flows => "consent-send",
        }
    }

    /// The sentence under the files: nothing is sent before the send button.
    pub const fn nothing_sent_text(self) -> &'static str {
        match self {
            Self::Change => {
                "Nothing is sent until you press Analyse. Cancelling after that may still be charged."
            }
            Self::Flows => {
                "Nothing is sent until you press Send. Cancelling after that may still be charged."
            }
        }
    }
}

/// A file that goes, with what of it goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConsentFile {
    /// The repository-relative path (unchecking it flips this path).
    pub path: Arc<str>,
    /// What goes: the layer and the tokens for a change ("Other · about 343 tokens"); the line
    /// ranges of its windows and the tokens for flows ("lines 12-30, 41-58 · about 343
    /// tokens").
    pub detail: String,
}

impl ConsentFile {
    /// The check box's label: the path and the detail.
    pub fn label(&self) -> String {
        format!("{} · {}", self.path, self.detail)
    }
}

/// What a consent dialog shows, for either purpose.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsentRequest {
    /// What it is for.
    pub purpose: ConsentPurpose,
    /// The prepared prompt's id.
    pub plan_id: Arc<str>,
    /// The title ("Send this change to Claude?", "Send these lines to Claude?").
    pub title: &'static str,
    /// How it is sent, the model, the effort, the files and their bytes, the estimate.
    pub facts: Vec<(&'static str, String)>,
    /// The files that go, each with its details.
    pub files: Vec<ConsentFile>,
    /// The files that do not, with why; those the user may send anyway are overridable.
    pub excluded: Vec<ExcludedFile>,
    /// Why consent is asked.
    pub reasons: Vec<ConsentReason>,
    /// "Why you are seeing this again", when it is not the first time.
    pub again: Option<String>,
    /// The exact prompt, once "Preview exact prompt" loaded it.
    pub preview: Option<Arc<str>>,
}

impl ConsentRequest {
    /// The request of the analysis's `plan`.
    pub fn of_change(plan: &AnalysisPlan, preview: Option<Arc<str>>) -> Self {
        Self {
            purpose: ConsentPurpose::Change,
            plan_id: Arc::clone(&plan.plan_id),
            title: ConsentPurpose::Change.title(),
            facts: plan_facts(plan),
            files: plan
                .included
                .iter()
                .map(|f| ConsentFile {
                    path: Arc::clone(&f.path),
                    detail: format!("{} · about {} tokens", f.layer, thousands(f.est_tokens)),
                })
                .collect(),
            excluded: plan.excluded.clone(),
            reasons: plan.consent.reasons.clone(),
            again: plan.consent.again_text(),
            preview,
        }
    }

    /// The request of the flows' `plan`: each file with the line ranges of its windows, and
    /// "the whole file" when a window covers it whole.
    pub fn of_flows(plan: &ArchFlowsPlan, preview: Option<Arc<str>>) -> Self {
        Self {
            purpose: ConsentPurpose::Flows,
            plan_id: Arc::clone(&plan.plan_id),
            title: ConsentPurpose::Flows.title(),
            facts: plan.facts(),
            files: plan
                .included
                .iter()
                .map(|f| {
                    let mut ranges = plan.ranges_text(&f.path);
                    if plan.whole_file(&f.path) {
                        ranges.push_str(", the whole file");
                    }
                    let tokens = format!("about {} tokens", thousands(f.est_tokens));
                    ConsentFile {
                        path: Arc::clone(&f.path),
                        detail: if ranges.is_empty() {
                            tokens
                        } else {
                            format!("{ranges} · {tokens}")
                        },
                    }
                })
                .collect(),
            excluded: plan.excluded.clone(),
            reasons: plan.consent.reasons.clone(),
            again: plan.consent.again_text(),
            preview,
        }
    }

    /// The heading above the files ("Sent: 2 files (uncheck to leave one out)").
    pub fn files_heading(&self) -> String {
        format!(
            "Sent: {} files (uncheck to leave one out)",
            self.files.len()
        )
    }

    /// Whether the send button is enabled: something goes.
    pub fn can_send(&self) -> bool {
        !self.files.is_empty()
    }
}

/// What the consent dialog of `purpose` shows in `s`; `None` while its plan is being prepared
/// (the dialog then says so) and when nothing of that purpose waits for consent.
pub fn consent_request_for(s: &AppState, purpose: ConsentPurpose) -> Option<ConsentRequest> {
    match purpose {
        ConsentPurpose::Change => match &s.analysis.status {
            AnalysisStatus::Consent(plan) => {
                Some(ConsentRequest::of_change(plan, s.analysis.preview.clone()))
            }
            _ => None,
        },
        ConsentPurpose::Flows => {
            let flows = &s.active_architecture()?.flows;
            match &flows.status {
                FlowsStatus::Review(plan) => {
                    Some(ConsentRequest::of_flows(plan, flows.preview.clone()))
                }
                _ => None,
            }
        }
    }
}

/// What the open consent dialog of `s` shows: the purpose of [`AppState::modal`]; `None` when
/// no consent dialog is open or its plan is being prepared.
pub fn consent_request(s: &AppState) -> Option<ConsentRequest> {
    consent_request_for(s, ConsentPurpose::of(s.modal?)?)
}

#[cfg(test)]
#[path = "consent_tests.rs"]
mod tests;
