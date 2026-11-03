//! Local estimates and prices. Every cost shown is labelled "estimate"; a model missing from
//! the table (a fallback model included) has an unknown cost, and its token counts still show.

use gitaverse_ports::{Effort, ModelUsage};

use crate::model::{AnalysisBackend, CostEstimate};

/// When the prices below were checked (Anthropic's model table).
pub const PRICES_AS_OF: &str = "2026-10-31";

/// Bytes per token of the local estimate (no network before consent).
pub const BYTES_PER_TOKEN: f64 = 3.5;

/// The smallest output the estimate assumes: a short answer plus some thinking.
pub const MIN_OUTPUT_TOKENS: u64 = 3_000;

/// Cache writes cost the input price times this (5-minute entries).
pub const CACHE_WRITE_MULTIPLIER: f64 = 1.25;

/// The input price multiple of a Claude Code CLI run: its structured output takes two turns, so
/// the input is written to the prompt cache once (1.25) and read back once (0.1).
pub const CLI_INPUT_FACTOR: f64 = CACHE_WRITE_MULTIPLIER + 0.1;

/// Dollars per million tokens of one model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    /// Uncached input.
    pub input: f64,
    /// Output (thinking included).
    pub output: f64,
    /// Cache reads.
    pub cache_read: f64,
}

/// The price of `model`, `None` when it is not in the table.
pub fn price_of(model: &str) -> Option<Price> {
    match model {
        "claude-opus-5-5" => Some(Price {
            input: 4.0,
            output: 20.0,
            cache_read: 0.20,
        }),
        _ => None,
    }
}

/// The output cap of `effort` (thinking counts toward it).
pub const fn max_tokens_for(effort: Effort) -> u32 {
    match effort {
        Effort::Low => 8_000,
        Effort::Medium => 16_000,
        Effort::High => 24_000,
        Effort::XHigh | Effort::Max => 32_000,
    }
}

/// The local input estimate of a prompt of `bytes`.
pub fn estimate_input_tokens(bytes: u64) -> u64 {
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "an estimate of at most a few million tokens"
    )]
    let tokens = (bytes as f64 / BYTES_PER_TOKEN).ceil() as u64;
    tokens
}

/// The output range of `effort`: from [`MIN_OUTPUT_TOKENS`] to the cap.
pub fn estimate_output_tokens(effort: Effort) -> (u64, u64) {
    let cap = u64::from(max_tokens_for(effort));
    (MIN_OUTPUT_TOKENS.min(cap), cap)
}

#[expect(clippy::cast_precision_loss, reason = "token counts far below 2^52")]
fn dollars(tokens: u64, per_million: f64) -> f64 {
    tokens as f64 * per_million / 1_000_000.0
}

/// The cost range of a send of `input` tokens with output in `output`.
pub fn estimate_cost(model: &str, input: u64, output: (u64, u64)) -> CostEstimate {
    match price_of(model) {
        None => CostEstimate::UNKNOWN,
        Some(p) => CostEstimate {
            low_usd: Some(dollars(input, p.input) + dollars(output.0, p.output)),
            high_usd: Some(dollars(input, p.input) + dollars(output.1, p.output)),
        },
    }
}

/// [`estimate_cost`] for `backend`: a Claude Code CLI run prices its input at
/// [`CLI_INPUT_FACTOR`] times the input price.
pub fn estimate_cost_for(
    backend: AnalysisBackend,
    model: &str,
    input: u64,
    output: (u64, u64),
) -> CostEstimate {
    let est = estimate_cost(model, input, output);
    match (backend, price_of(model)) {
        (AnalysisBackend::ClaudeCode, Some(p)) => {
            let extra = dollars(input, p.input) * (CLI_INPUT_FACTOR - 1.0);
            CostEstimate {
                low_usd: est.low_usd.map(|c| c + extra),
                high_usd: est.high_usd.map(|c| c + extra),
            }
        }
        _ => est,
    }
}

/// The cost of a finished (or failed) request, `None` for an unknown model.
pub fn cost_of(model: &str, usage: &ModelUsage) -> Option<f64> {
    let p = price_of(model)?;
    Some(
        dollars(usage.input, p.input)
            + dollars(usage.cache_creation, p.input * CACHE_WRITE_MULTIPLIER)
            + dollars(usage.cache_read, p.cache_read)
            + dollars(usage.output, p.output),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn estimates_use_bytes_over_three_and_a_half_and_the_effort_cap() {
        assert_eq!(estimate_input_tokens(7), 2);
        assert_eq!(estimate_input_tokens(8), 3);
        assert_eq!(estimate_input_tokens(0), 0);
        assert_eq!(estimate_output_tokens(Effort::Medium), (3_000, 16_000));
        assert_eq!(estimate_output_tokens(Effort::Max), (3_000, 32_000));
        let c = estimate_cost("claude-opus-5-5", 100_000, (3_000, 16_000));
        assert!(close(c.low_usd.unwrap(), 0.4 + 0.06));
        assert!(close(c.high_usd.unwrap(), 0.4 + 0.32));
    }

    #[test]
    fn real_costs_price_cache_writes_and_reads_and_unknown_models_are_unknown() {
        let usage = ModelUsage {
            input: 1_000_000,
            output: 1_000_000,
            cache_creation: 1_000_000,
            cache_read: 1_000_000,
        };
        assert!(close(
            cost_of("claude-opus-5-5", &usage).unwrap(),
            4.0 + 5.0 + 0.2 + 20.0
        ));
        assert_eq!(cost_of("claude-opus-4-8", &usage), None);
        assert!(!estimate_cost("claude-opus-4-8", 1, (1, 2)).is_known());
        let cli = estimate_cost_for(
            AnalysisBackend::ClaudeCode,
            "claude-opus-5-5",
            1_000_000,
            (0, 0),
        );
        assert!(close(cli.high_usd.unwrap(), 4.0 * 1.35));
        let api = estimate_cost_for(
            AnalysisBackend::ApiKey,
            "claude-opus-5-5",
            1_000_000,
            (0, 0),
        );
        assert!(close(api.high_usd.unwrap(), 4.0));
        assert!(!estimate_cost_for(AnalysisBackend::ClaudeCode, "x-model", 1, (1, 2)).is_known());
    }
}
