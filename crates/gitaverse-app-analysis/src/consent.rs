//! Consent per repository: what the user agreed to send, and when to ask again.
//!
//! The record lives in `analysis-consent/<repoKey>` of the document store (outside `analysis/`,
//! so clearing the cache keeps it) and holds the prompt version, model, effort, byte count and a
//! hashed path set: never a path in clear, never content. It also names the backend, so
//! switching between the Claude Code CLI and the API key asks again.

use serde::{Deserialize, Serialize};

use crate::model::{ConsentNeed, ConsentReason, CostEstimate, PROMPT_VERSION};
use crate::sha256::sha256_hex;

/// What the user consented to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsentRecord {
    /// When (ms since the epoch).
    pub at_ms: u64,
    /// The prompt version.
    pub prompt_version: u32,
    /// The model.
    pub model: String,
    /// The effort (wire name).
    pub effort: String,
    /// Bytes of the prompt.
    pub bytes: u64,
    /// Sorted 16-hex-digit SHA-256 prefixes of the included paths.
    pub paths: Vec<String>,
    /// The backend (`claude-code` or `api-key`); records written before the setting existed
    /// were for the API.
    #[serde(default = "legacy_backend")]
    pub backend: String,
}

fn legacy_backend() -> String {
    "api-key".to_owned()
}

/// The document of a repository's consent.
pub fn document_name(repo_key: &str) -> String {
    consent_document("analysis-consent", repo_key)
}

/// The consent document of a repository under `prefix` (`analysis-consent` for "Analyse with
/// Claude"), so another feature keeps its own records apart from the analysis'.
pub fn consent_document(prefix: &str, repo_key: &str) -> String {
    format!("{prefix}/{repo_key}")
}

/// The hashed form of a path.
pub fn path_hash(path: &str) -> String {
    sha256_hex(path.as_bytes())
        .get(..16)
        .unwrap_or_default()
        .to_owned()
}

/// The facts of a send that consent depends on.
#[derive(Debug, Clone, PartialEq)]
pub struct SendFacts<'a> {
    /// The backend (`claude-code` or `api-key`).
    pub backend: &'a str,
    /// The model.
    pub model: &'a str,
    /// The effort (wire name).
    pub effort: &'a str,
    /// Bytes of the prompt.
    pub bytes: u64,
    /// Included paths.
    pub paths: &'a [&'a str],
    /// The cost estimate.
    pub cost: CostEstimate,
    /// `analysis.alwaysConfirm`.
    pub always_confirm: bool,
    /// `analysis.confirmAboveUsd`.
    pub confirm_above_usd: f64,
}

impl SendFacts<'_> {
    /// The record that consents to exactly this send of the analysis prompt
    /// ([`PROMPT_VERSION`]).
    pub fn record(&self, at_ms: u64) -> ConsentRecord {
        self.record_with_version(at_ms, PROMPT_VERSION)
    }

    /// The record that consents to exactly this send of a prompt of `prompt_version`, for a
    /// feature whose prompt is versioned on its own.
    pub fn record_with_version(&self, at_ms: u64, prompt_version: u32) -> ConsentRecord {
        let mut paths: Vec<String> = self.paths.iter().map(|p| path_hash(p)).collect();
        paths.sort();
        paths.dedup();
        ConsentRecord {
            at_ms,
            prompt_version,
            model: self.model.to_owned(),
            effort: self.effort.to_owned(),
            bytes: self.bytes,
            paths,
            backend: self.backend.to_owned(),
        }
    }
}

/// Whether `facts` needs the user's confirmation, given the recorded consent, for the analysis
/// prompt ([`PROMPT_VERSION`]).
pub fn need(record: Option<&ConsentRecord>, facts: &SendFacts<'_>) -> ConsentNeed {
    need_with_version(record, facts, PROMPT_VERSION)
}

/// Whether `facts` needs the user's confirmation, given the recorded consent, for a prompt of
/// `prompt_version`: a record of another version asks again ([`ConsentReason::PromptChanged`]).
pub fn need_with_version(
    record: Option<&ConsentRecord>,
    facts: &SendFacts<'_>,
    prompt_version: u32,
) -> ConsentNeed {
    let mut reasons = Vec::new();
    let mut new_paths = 0_u32;
    match record {
        None => reasons.push(ConsentReason::First),
        Some(r) => {
            if r.prompt_version != prompt_version {
                reasons.push(ConsentReason::PromptChanged);
            }
            if r.backend != facts.backend {
                reasons.push(ConsentReason::BackendChanged);
            }
            if r.model != facts.model {
                reasons.push(ConsentReason::ModelChanged);
            }
            if r.effort != facts.effort {
                reasons.push(ConsentReason::EffortChanged);
            }
            if facts.bytes > r.bytes.saturating_mul(2) {
                reasons.push(ConsentReason::BytesDoubled);
            }
            new_paths = u32::try_from(
                facts
                    .paths
                    .iter()
                    .filter(|p| r.paths.binary_search(&path_hash(p)).is_err())
                    .count(),
            )
            .unwrap_or(u32::MAX);
        }
    }
    match facts.cost.high_usd {
        None => reasons.push(ConsentReason::UnknownCost),
        Some(high) if high > facts.confirm_above_usd => reasons.push(ConsentReason::OverThreshold),
        Some(_) => {}
    }
    if facts.always_confirm {
        reasons.push(ConsentReason::AlwaysConfirm);
    }
    if reasons.is_empty() {
        ConsentNeed::NotNeeded
    } else {
        ConsentNeed::Required { reasons, new_paths }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(paths: &'a [&'a str]) -> SendFacts<'a> {
        SendFacts {
            backend: "claude-code",
            model: "claude-opus-5-5",
            effort: "medium",
            bytes: 10_000,
            paths,
            cost: CostEstimate {
                low_usd: Some(0.01),
                high_usd: Some(0.30),
            },
            always_confirm: false,
            confirm_above_usd: 0.5,
        }
    }

    fn reasons(n: &ConsentNeed) -> Vec<ConsentReason> {
        match n {
            ConsentNeed::NotNeeded => Vec::new(),
            ConsentNeed::Required { reasons, .. } => reasons.clone(),
        }
    }

    #[test]
    fn asks_the_first_time_then_not_for_the_same_send() {
        let paths = ["a.rs", "b.rs"];
        let f = facts(&paths);
        assert_eq!(reasons(&need(None, &f)), [ConsentReason::First]);
        let rec = f.record(1);
        assert_eq!(need(Some(&rec), &f), ConsentNeed::NotNeeded);
        assert!(
            rec.paths
                .iter()
                .all(|p| p.len() == 16 && !p.contains(".rs"))
        );
    }

    #[test]
    fn asks_again_when_spend_changes_and_counts_new_paths() {
        let paths = ["a.rs"];
        let rec = facts(&paths).record(1);
        let more = ["a.rs", "c.rs", "d.rs"];
        let mut f = facts(&more);
        f.model = "claude-sonnet-5-5";
        f.effort = "high";
        f.bytes = 20_001;
        f.cost.high_usd = Some(0.75);
        f.always_confirm = true;
        let n = need(Some(&rec), &f);
        assert_eq!(
            reasons(&n),
            [
                ConsentReason::ModelChanged,
                ConsentReason::EffortChanged,
                ConsentReason::BytesDoubled,
                ConsentReason::OverThreshold,
                ConsentReason::AlwaysConfirm
            ]
        );
        assert!(matches!(n, ConsentNeed::Required { new_paths: 2, .. }));
        let mut unknown = facts(&paths);
        unknown.cost = CostEstimate::UNKNOWN;
        assert_eq!(
            reasons(&need(Some(&rec), &unknown)),
            [ConsentReason::UnknownCost]
        );
        let mut api = facts(&paths);
        api.backend = "api-key";
        assert_eq!(
            reasons(&need(Some(&rec), &api)),
            [ConsentReason::BackendChanged]
        );
        let legacy: ConsentRecord = serde_json::from_value(serde_json::json!({
            "atMs": 1, "promptVersion": 1, "model": "m", "effort": "medium", "bytes": 1,
            "paths": []
        }))
        .unwrap();
        assert_eq!(
            legacy.backend, "api-key",
            "records before the setting were for the API"
        );
        let mut old = rec.clone();
        old.prompt_version = 0;
        assert_eq!(
            reasons(&need(Some(&old), &facts(&paths))),
            [ConsentReason::PromptChanged]
        );
    }

    #[test]
    fn a_versioned_record_answers_only_for_its_own_prompt_version() {
        let paths = ["a.rs", "b.rs"];
        let f = facts(&paths);
        let other = PROMPT_VERSION + 100;
        let rec = f.record_with_version(7, other);
        assert_eq!(rec.prompt_version, other);
        assert_eq!(rec.at_ms, 7);
        assert_eq!(
            need_with_version(Some(&rec), &f, other),
            ConsentNeed::NotNeeded
        );
        assert_eq!(
            reasons(&need_with_version(Some(&rec), &f, other + 1)),
            [ConsentReason::PromptChanged]
        );
        assert_eq!(
            reasons(&need(Some(&rec), &f)),
            [ConsentReason::PromptChanged],
            "the analysis prompt never accepts another prompt's consent"
        );
        assert_eq!(
            reasons(&need_with_version(None, &f, other)),
            [ConsentReason::First]
        );
    }

    #[test]
    fn the_unversioned_functions_answer_for_the_analysis_prompt() {
        let paths = ["a.rs"];
        let f = facts(&paths);
        let rec = f.record(3);
        assert_eq!(rec, f.record_with_version(3, PROMPT_VERSION));
        assert_eq!(need(Some(&rec), &f), ConsentNeed::NotNeeded);
        assert_eq!(
            need(Some(&rec), &f),
            need_with_version(Some(&rec), &f, PROMPT_VERSION)
        );
        assert_eq!(
            reasons(&need_with_version(Some(&rec), &f, PROMPT_VERSION + 1)),
            [ConsentReason::PromptChanged],
            "another prompt never accepts the analysis prompt's consent"
        );
    }

    #[test]
    fn the_every_request_reason_is_for_flows_only() {
        assert_eq!(
            serde_json::to_value(ConsentReason::EveryRequest).unwrap(),
            serde_json::json!("everyRequest")
        );
        let paths = ["a.rs"];
        let f = facts(&paths);
        for record in [None, Some(f.record(1))] {
            if let ConsentNeed::Required { reasons, .. } = need(record.as_ref(), &f) {
                assert!(
                    !reasons.contains(&ConsentReason::EveryRequest),
                    "the analysis never asks for this reason"
                );
            }
        }
    }

    #[test]
    fn consent_documents_are_kept_apart_by_prefix() {
        assert_eq!(document_name("abc"), "analysis-consent/abc");
        assert_eq!(
            consent_document("analysis-consent", "abc"),
            document_name("abc")
        );
        assert_eq!(
            consent_document("architecture-consent", "abc"),
            "architecture-consent/abc"
        );
    }
}
