//! Manual smoke test against the real Anthropic API. **Not a test: it is charged.** Agents never
//! run it; the user runs it once after S3 (ADR-0007), with
//!
//! ```text
//! GITAVERSE_SMOKE=1 ANTHROPIC_API_KEY=... cargo run -p gitaverse-adapter-claude --example smoke -- <schema.json>
//! ```
//!
//! It sends one small request with the given output schema (the analysis schema,
//! `crates/gitaverse-app-analysis/src/schema.json`), effort `high`, `max_tokens` 32 000 and the
//! refusal fallback on, then prints the status, the stop reason, the usage and the size of the
//! stable prefix in tokens. The outcome decides whether the schema must be split per board,
//! whether `cache_control` stays, and whether the streaming follow-up (S5) is needed.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::exit,
    reason = "a command-line example"
)]

use std::sync::Arc;

use gitaverse_adapter_claude::{ClaudeClient, ClaudeOptions, DEFAULT_MODEL, max_tokens_for};
use gitaverse_adapter_os::{OsHttpClient, OsHttpClientOptions, SystemClock};
use gitaverse_kernel::{CallOptions, Secret};
use gitaverse_ports::{Effort, LanguageModelPort, ModelRequest, TextBlock};

fn main() {
    if std::env::var("GITAVERSE_SMOKE").as_deref() != Ok("1") {
        eprintln!("refusing to run: set GITAVERSE_SMOKE=1 (this request is charged)");
        std::process::exit(2);
    }
    let Ok(key) = std::env::var("ANTHROPIC_API_KEY") else {
        eprintln!("ANTHROPIC_API_KEY is not set");
        std::process::exit(2);
    };
    let Some(schema_path) = std::env::args().nth(1) else {
        eprintln!("usage: smoke <schema.json>");
        std::process::exit(2);
    };
    let schema = std::fs::read_to_string(&schema_path).unwrap_or_else(|e| {
        eprintln!("cannot read {schema_path}: {e}");
        std::process::exit(2);
    });
    let client = ClaudeClient::new(
        Arc::new(OsHttpClient::new(OsHttpClientOptions::new(
            "gitaverse-smoke",
        ))),
        Arc::new(SystemClock::new()),
        ClaudeOptions::default(),
    )
    .unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let request = ModelRequest {
        model: DEFAULT_MODEL.to_owned(),
        effort: Effort::High,
        max_tokens: max_tokens_for(Effort::Max),
        system: vec![
            TextBlock::new("You review a code change. Answer with the JSON the schema asks for."),
            TextBlock {
                text: "Boards: impact, ledger, tour. Keep every list empty for this smoke test."
                    .to_owned(),
                cache: true,
            },
        ],
        user: vec![TextBlock::new(
            "<gitaverse-data id=\"gv-smoke\">\n# change\n{\"kind\":\"smoke\"}\n</gitaverse-data id=\"gv-smoke\">",
        )],
        output_schema: Some(schema.into()),
        fallback: true,
        max_budget_micro_usd: None,
    };
    let secret = Secret::new(key);
    let opts = CallOptions::default();
    match smol::block_on(client.count_tokens(&request, &secret, &opts)) {
        Ok(n) => println!("count_tokens: {n} input tokens"),
        Err(e) => println!("count_tokens failed: {e}"),
    }
    match smol::block_on(client.messages(&request, &secret, &opts)) {
        Ok(r) => {
            println!("served model: {}", r.served_model);
            println!("stop: {:?}", r.stop);
            println!("usage: {:?}", r.usage);
            println!("answer bytes: {}", r.text.len());
        }
        Err(e) => println!("messages failed: {e} {:?}", e.details()),
    }
}
