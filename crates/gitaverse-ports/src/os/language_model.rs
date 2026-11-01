//! Language-model port: one structured request to a hosted model ("Analyse with Claude",
//! ADR-0007). Rust addition; no TypeScript counterpart.
//!
//! The request type has no field for sampling parameters, a thinking configuration or an
//! assistant prefill: the default model rejects all three, so they cannot be sent by accident.

use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use serde::{Deserialize, Serialize};

/// How much the model thinks and writes (`output_config.effort`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    /// `low`.
    Low,
    /// `medium` (the default).
    #[default]
    Medium,
    /// `high`.
    High,
    /// `xhigh`.
    #[serde(rename = "xhigh")]
    XHigh,
    /// `max`.
    Max,
}

impl Effort {
    /// Every level, lowest first.
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::XHigh, Self::Max];

    /// The wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// The level called `text`.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == text)
    }

    /// The next lower level (`Low` stays `Low`).
    #[must_use]
    pub const fn lower(self) -> Self {
        match self {
            Self::Low | Self::Medium => Self::Low,
            Self::High => Self::Medium,
            Self::XHigh => Self::High,
            Self::Max => Self::XHigh,
        }
    }
}

/// One text block of the system prompt or the user turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextBlock {
    /// The text.
    pub text: String,
    /// Marks the end of the cacheable prefix (`cache_control: {"type": "ephemeral"}`).
    pub cache: bool,
}

impl TextBlock {
    /// A block that is not a cache breakpoint.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            cache: false,
        }
    }
}

/// A single-turn request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRequest {
    /// Model id (`claude-opus-5-5`).
    pub model: String,
    /// Thinking depth.
    pub effort: Effort,
    /// Output cap; thinking counts toward it.
    pub max_tokens: u32,
    /// System blocks, stable first.
    pub system: Vec<TextBlock>,
    /// The user turn's blocks.
    pub user: Vec<TextBlock>,
    /// A JSON schema the answer must follow (`output_config.format`), as raw JSON text.
    pub output_schema: Option<Arc<str>>,
    /// Let the service answer a refusal with its recommended fallback model.
    pub fallback: bool,
}

/// Why the model stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ModelStopReason {
    /// A complete answer.
    EndTurn,
    /// The output cap was reached: the answer is incomplete and must not be used.
    MaxTokens,
    /// The request was declined.
    Refusal {
        /// The policy category, when the service names one.
        category: Option<String>,
    },
    /// A stop sequence matched.
    StopSequence,
    /// A reason this port does not know.
    Other {
        /// The wire value.
        reason: String,
    },
}

/// Token counts of one response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUsage {
    /// Uncached input tokens.
    pub input: u64,
    /// Output tokens (thinking included).
    pub output: u64,
    /// Input tokens written to the prompt cache.
    pub cache_creation: u64,
    /// Input tokens read from the prompt cache.
    pub cache_read: u64,
}

/// A response. Incomplete and declined answers are responses too, so the caller can show what
/// they cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelResponse {
    /// The service's message id.
    pub id: String,
    /// The model that answered (differs from the request's after a fallback).
    pub served_model: String,
    /// Why it stopped; check before reading `text`.
    pub stop: ModelStopReason,
    /// The text blocks joined (thinking blocks skipped).
    pub text: String,
    /// Token counts.
    pub usage: ModelUsage,
}

/// A hosted language model.
///
/// Errors carry the detail `maybeCharged: true` when the request may have reached the service
/// before the failure (a timeout or a dropped connection after sending): such a request is never
/// retried automatically.
pub trait LanguageModelPort: Send + Sync {
    /// Sends `req` and waits for the whole answer.
    ///
    /// # Errors
    ///
    /// `AuthFailed` for a rejected key, `InvalidArgument` for a request the service refused,
    /// `NotFound` for an unknown model, `Io` or `Timeout` when the service could not be
    /// reached, `Cancelled`.
    fn messages<'a>(
        &'a self,
        req: &'a ModelRequest,
        key: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ModelResponse>>;

    /// The input tokens `req` would use (the service's own count; uploads the prompt).
    ///
    /// # Errors
    ///
    /// As [`messages`](Self::messages).
    fn count_tokens<'a>(
        &'a self,
        req: &'a ModelRequest,
        key: &'a Secret,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u64>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efforts_use_the_wire_names_and_lower_one_step() {
        for e in Effort::ALL {
            assert_eq!(serde_json::to_value(e).unwrap(), e.as_str());
            assert_eq!(Effort::parse(e.as_str()), Some(e));
        }
        assert_eq!(Effort::default(), Effort::Medium);
        assert_eq!(Effort::Max.lower(), Effort::XHigh);
        assert_eq!(Effort::Low.lower(), Effort::Low);
        assert_eq!(Effort::parse("extreme"), None);
    }

    #[test]
    fn stop_reasons_serialise_with_a_kind_tag() {
        let r = ModelStopReason::Refusal {
            category: Some("cyber".into()),
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["kind"], "refusal");
        assert_eq!(serde_json::from_value::<ModelStopReason>(v).unwrap(), r);
        assert!(!TextBlock::new("a").cache);
    }
}
