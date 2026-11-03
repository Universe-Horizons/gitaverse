//! `check-test-egress`: no test may reach the real Anthropic API, run the user's real `claude`,
//! use the OS keychain or reach a real host (ADR-0007, testing.md). Test code is every file under a crate's `tests/`, every
//! `tests.rs`/`*_tests.rs` file, and the rest of a source file after its first `#[cfg(test)]`.
//!
//! Findings:
//!
//! - `KeyringSecretStore::new()` in test code (tests inject a builder with `with_builder`);
//! - the real HTTP client (`OsHttpClient`) in a test file that also builds a `ClaudeClient`;
//! - the real HTTP client in a test file that names a non-loopback `http(s)://` host;
//! - `ANTHROPIC_API_KEY` read or set through `std::env` in test code;
//! - `ClaudeCodeCli::new` in test code (it searches the user's real `PATH`; tests build it with
//!   `with_options` and a fake program on an injected `search_path`);
//! - a test file that runs `ClaudeCodeCli` over the real `OsProcessSpawner` without injecting a
//!   `search_path: Some(...)`, or with a bare `ClaudeCodeOptions::default()` (the real
//!   search path);
//! - `Command::new("claude")` in test code;
//! - a test file that overrides the core's `features.language_model` (the API backend) but not
//!   `features.claude_code` (the default backend, which would run the user's `claude`).
//!
//! The manual smoke examples (`examples/` directories, such as
//! `crates/gitaverse-adapter-claude/examples/smoke.rs` and
//! `crates/gitaverse-host/examples/smoke_cli.rs`) are not test code; [`ALLOWED`] lists the only
//! other exceptions.

use std::io::Write;
use std::path::{Path, PathBuf};

use gitaverse_kernel::Result;

use crate::{Args, io_error};

/// Files the check skips: its own tests, which hold the patterns as fixtures.
pub const ALLOWED: [&str; 1] = ["crates/gitaverse-xtask/src/test_egress/tests.rs"];

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Repository-relative path.
    pub path: String,
    /// 1-based line.
    pub line: usize,
    /// What is wrong.
    pub rule: &'static str,
}

/// True for a whole test file (as opposed to a source file with a test module).
fn is_test_file(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    rel.split('/').any(|seg| seg == "tests") || name == "tests.rs" || name.ends_with("_tests.rs")
}

/// True for a URL host that never leaves the machine: loopback, a reserved test domain, or a
/// single-label placeholder (`http://x/`).
fn is_local_host(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let authority = rest
        .split(['/', '?', '#', '"', '{', '}'])
        .next()
        .unwrap_or_default();
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = authority.split(':').next().unwrap_or_default();
    let tld = host
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    host.is_empty()
        || !host.contains('.')
        || host == "127.0.0.1"
        || host.starts_with('[')
        || matches!(tld.as_str(), "invalid" | "test" | "example" | "localhost")
}

/// The URL literals of `line` that name a remote host.
fn remote_urls(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for scheme in ["\"https://", "\"http://"] {
        let mut rest = line;
        while let Some(at) = rest.find(scheme) {
            let url = rest.get(at + 1..).unwrap_or_default();
            if !is_local_host(url) {
                out.push(url);
            }
            rest = rest.get(at + scheme.len()..).unwrap_or_default();
        }
    }
    out
}

/// The findings of one file's text.
pub fn scan(rel: &str, text: &str) -> Vec<Finding> {
    if ALLOWED.contains(&rel) {
        return Vec::new();
    }
    let whole = is_test_file(rel);
    let lines: Vec<&str> = text.lines().collect();
    let start = if whole {
        0
    } else {
        match lines
            .iter()
            .position(|l| l.trim_start().starts_with("#[cfg(test)]"))
        {
            Some(i) => i,
            None => return Vec::new(),
        }
    };
    let test = lines.get(start..).unwrap_or_default();
    let builds_claude = test.iter().any(|l| l.contains("ClaudeClient::new"));
    let real_http = test.iter().any(|l| l.contains("OsHttpClient"));
    let real_cli = test
        .iter()
        .any(|l| l.contains("ClaudeCodeCli::with_options"))
        && test.iter().any(|l| l.contains("OsProcessSpawner"));
    let injects_path = test.iter().any(|l| l.contains("search_path: Some("));
    let overrides_api = test
        .iter()
        .position(|l| l.contains("features.language_model ="));
    let overrides_cli = test.iter().any(|l| l.contains("features.claude_code ="));
    let mut out = Vec::new();
    for (i, line) in test.iter().enumerate() {
        let line_no = start + i + 1;
        let mut push = |rule| {
            out.push(Finding {
                path: rel.to_owned(),
                line: line_no,
                rule,
            });
        };
        if line.contains("KeyringSecretStore::new()") {
            push(
                "the OS keychain in a test: inject a builder with KeyringSecretStore::with_builder",
            );
        }
        if real_http && builds_claude && line.contains("OsHttpClient") {
            push(
                "the real HTTP client next to a ClaudeClient: use FakeHttpClient or a loopback server",
            );
        }
        if real_http && !remote_urls(line).is_empty() {
            push("the real HTTP client with a non-loopback host");
        }
        if line.contains("ANTHROPIC_API_KEY")
            && (line.contains("env::var") || line.contains("set_var") || line.contains("var_os"))
        {
            push("ANTHROPIC_API_KEY through std::env: tests use FakeEnv");
        }
        if line.contains("ClaudeCodeCli::new(") {
            push(
                "the user's real claude in a test: build ClaudeCodeCli::with_options with a fake program on search_path",
            );
        }
        if line.contains("Command::new(\"claude\")") {
            push("the real claude program in a test: use a fake script on an injected path");
        }
        if real_cli && line.contains("ClaudeCodeCli::with_options") && !injects_path {
            push(
                "ClaudeCodeCli over the real spawner without search_path: Some(...): the user's claude could run",
            );
        }
        if real_cli
            && line.contains("ClaudeCodeOptions::default()")
            && !line.contains("..ClaudeCodeOptions::default()")
        {
            push(
                "ClaudeCodeOptions::default() next to the real spawner searches the user's PATH: inject search_path",
            );
        }
        if overrides_api == Some(i) && !overrides_cli {
            push(
                "features.language_model without features.claude_code: the default backend would run the user's claude",
            );
        }
    }
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| io_error(&e, "read a directory"))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_error(&e, "read a directory entry"))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| io_error(&e, "read a file type"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if kind.is_dir() {
            if name != "target" && name != "examples" && !name.starts_with('.') {
                walk(&path, out)?;
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
        {
            out.push(path);
        }
    }
    Ok(())
}

/// Scans every crate under `root/crates`.
///
/// # Errors
///
/// `Io` when the tree cannot be read.
pub fn check(root: &Path) -> Result<Vec<Finding>> {
    let mut files = Vec::new();
    walk(&root.join("crates"), &mut files)?;
    files.sort();
    let mut findings = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(root)
            .unwrap_or(&f)
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(&f).map_err(|e| io_error(&e, "read a source file"))?;
        findings.extend(scan(&rel, &text));
    }
    Ok(findings)
}

/// `cargo xtask check-test-egress`.
///
/// # Errors
///
/// `Io` when the tree cannot be read.
pub fn command(_args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let findings = check(root)?;
    for f in &findings {
        writeln!(out, "{}:{}: {}", f.path, f.line, f.rule)
            .map_err(|e| io_error(&e, "write the report"))?;
    }
    writeln!(out, "test-egress: {} finding(s)", findings.len())
        .map_err(|e| io_error(&e, "write the report"))?;
    Ok(u8::from(!findings.is_empty()))
}

#[cfg(test)]
mod tests;
