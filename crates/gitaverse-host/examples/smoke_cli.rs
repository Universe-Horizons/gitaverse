//! Manual smoke test of "Analyse with Claude" through the Claude Code CLI backend, end to end:
//! a real core (`create_core` with its default wiring), the user's real `claude` and its login.
//! **Not a test: the request may be charged or count toward a subscription's usage.** Agents and
//! `cargo test` never run it; a person does, with
//!
//! ```text
//! GITAVERSE_SMOKE=1 cargo run -p gitaverse-host --example smoke_cli -- <repo> <commit> [effort]
//! ```
//!
//! It boots a core with a throwaway app data directory (default settings: backend
//! `claude-code`, model `claude-opus-5-5`; effort `low` unless given), opens `<repo>`, prepares
//! the analysis of `<commit>` against its first parent, prints the plan, accepts consent, runs
//! it, and prints the validated boards, the drop counts, the usage and the cost the CLI reported.
//! The throwaway directory is deleted at the end; the user's own settings and cache are never
//! touched.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::exit,
    reason = "a command-line example"
)]

use std::sync::Arc;

use gitaverse_api::{ApiCallOptions, ApiClient, ErrorDto, Method, Spawner};
use gitaverse_host::methods::{
    AnalysisCliStatus, AnalysisPrepare, AnalysisRun, ReposOpen, SettingsSet,
};
use gitaverse_host::{CoreOptions, LogThreshold, create_core};
use serde_json::{Value, json};

async fn call<M: Method>(client: &ApiClient, params: Value) -> Result<Value, ErrorDto> {
    let p: M::Params = serde_json::from_value(params).unwrap_or_else(|e| {
        eprintln!("{}: bad parameters: {e}", M::NAME);
        std::process::exit(2);
    });
    client
        .call::<M>(p, &ApiCallOptions::default())
        .await
        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
}

fn fail(what: &str, e: &ErrorDto) -> ! {
    eprintln!(
        "{what} failed: {} {}\n  details: {:?}",
        e.code.as_str(),
        e.message.fallback,
        e.details
    );
    std::process::exit(1);
}

/// `commit` as a full object id (`HEAD`, a branch or a short id are resolved with git).
fn full_oid(repo: &str, commit: &str) -> String {
    let out = std::process::Command::new("git")
        .args(["-C", repo, "rev-parse", "--verify", "--end-of-options"])
        .arg(format!("{commit}^{{commit}}"))
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_owned(),
        _ => {
            eprintln!("cannot resolve {commit} in {repo}");
            std::process::exit(2);
        }
    }
}

fn len(v: &Value, path: &[&str]) -> usize {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_array().map_or(0, Vec::len)
}

async fn smoke(spawn: Spawner, repo: String, commit: String, effort: String) {
    let data = std::env::temp_dir().join(format!("gitaverse-smoke-cli-{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&data) {
        eprintln!("cannot create {}: {e}", data.display());
        std::process::exit(2);
    }
    let mut o = CoreOptions::new(spawn);
    o.app_data_dir = Some(data.clone());
    o.log_level = Some(LogThreshold::At(gitaverse_kernel::LogLevel::Warn));
    let core = match create_core(o).await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("create_core failed: {e}");
            std::process::exit(1);
        }
    };
    let client = core.client.clone();

    let status = call::<AnalysisCliStatus>(&client, json!({}))
        .await
        .unwrap_or_else(|e| fail("analysis.cli.status", &e));
    println!("Claude Code: {status}");
    if let Err(e) = call::<SettingsSet>(
        &client,
        json!({ "key": "analysis.effort", "value": effort }),
    )
    .await
    {
        fail("settings.set analysis.effort", &e);
    }
    let opened = call::<ReposOpen>(&client, json!({ "path": repo }))
        .await
        .unwrap_or_else(|e| fail("repos.open", &e));
    let repo_id = opened["repoId"].as_str().unwrap_or_default().to_owned();

    let plan = call::<AnalysisPrepare>(
        &client,
        json!({ "repoId": repo_id, "spec": { "kind": "commit", "oid": commit } }),
    )
    .await
    .unwrap_or_else(|e| fail("analysis.prepare", &e));
    println!("\n== plan");
    println!("backend:         {}", plan["backend"]);
    println!("model / effort:  {} / {}", plan["model"], plan["effort"]);
    println!("files included:  {}", len(&plan, &["included"]));
    println!("files excluded:  {}", len(&plan, &["excluded"]));
    println!("prompt bytes:    {}", plan["bytes"]);
    println!(
        "est. input tok:  {} (local estimate)",
        plan["estInputTokens"]
    );
    println!("est. output tok: {}", plan["estOutputTokens"]);
    println!("est. cost (USD): {}", plan["estCost"]);
    println!("spending cap:    ${}", plan["budgetUsd"]);
    println!("consent:         {}", plan["consent"]);
    let plan_id = plan["planId"].as_str().unwrap_or_default().to_owned();

    println!("\nRunning `claude -p` (this can take a few minutes)…");
    let started = std::time::Instant::now();
    let result = call::<AnalysisRun>(
        &client,
        json!({ "repoId": repo_id, "planId": plan_id, "acceptConsent": true }),
    )
    .await
    .unwrap_or_else(|e| fail("analysis.run", &e));
    println!("\n== result ({:.1} s)", started.elapsed().as_secs_f64());
    println!("backend:        {}", result["backend"]);
    println!(
        "served model:   {} (fallback {})",
        result["servedModel"], result["fallbackUsed"]
    );
    println!("verdict risk:   {}", result["verdict"]["aiRisk"]);
    println!("verdict:        {}", result["verdict"]["summary"]);
    println!(
        "impact:         {} dependents, {} chains",
        len(&result, &["impact", "dependents"]),
        len(&result, &["impact", "chains"])
    );
    println!(
        "ledger:         {} gained, {} lost, {} changed, {} needs review, {} removed public",
        len(&result, &["ledger", "gained"]),
        len(&result, &["ledger", "lost"]),
        len(&result, &["ledger", "changed"]),
        len(&result, &["ledger", "needsReview"]),
        len(&result, &["ledger", "removedPublic"])
    );
    let steps: usize = result["tour"]["chapters"]
        .as_array()
        .map_or(0, |c| c.iter().map(|ch| len(ch, &["steps"])).sum());
    println!(
        "tour:           {} chapters, {steps} steps, {} uncovered hunks",
        len(&result, &["tour", "chapters"]),
        len(&result, &["tour", "uncovered"])
    );
    println!("dropped:        {}", result["dropped"]);
    println!("truncated text: {}", result["truncatedText"]);
    println!("usage:          {}", result["usage"]);
    println!("exact input:    {}", result["exactInputTokens"]);
    let cost = result["costUsd"].as_f64();
    if result["costReported"] == Value::Bool(true) {
        println!(
            "cost:           ${:.5} reported by Claude Code (may be covered by your subscription)",
            cost.unwrap_or(0.0)
        );
    } else {
        println!("cost:           {cost:?} (estimate)");
    }
    core.dispose().await;
    let _ = std::fs::remove_dir_all(&data);
}

fn main() {
    if std::env::var("GITAVERSE_SMOKE").as_deref() != Ok("1") {
        eprintln!(
            "refusing to run: set GITAVERSE_SMOKE=1 (this runs your real `claude`, which may be charged)"
        );
        std::process::exit(2);
    }
    let mut args = std::env::args().skip(1);
    let (Some(repo), Some(commit)) = (args.next(), args.next()) else {
        eprintln!("usage: smoke_cli <repo> <commit> [low|medium|high|xhigh|max]");
        std::process::exit(2);
    };
    let effort = args.next().unwrap_or_else(|| "low".to_owned());
    let commit = full_oid(&repo, &commit);
    let ex = Arc::new(smol::Executor::new());
    let spawn: Spawner = {
        let ex = Arc::clone(&ex);
        Arc::new(move |fut| ex.spawn(fut).detach())
    };
    smol::block_on(ex.run(smoke(spawn, repo, commit, effort)));
}
