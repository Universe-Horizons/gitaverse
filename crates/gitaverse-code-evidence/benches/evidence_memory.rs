//! Benchmark (B) of the extractor's memory (plan §S2.6, testing.md §9.1): `extract_file` inside
//! this process on two synthetic Rust files (old and new, one body line in twenty functions
//! changed), each measured in a fresh child process so one scenario's freed memory does not
//! hide the next one's peak:
//!
//! - `512 KiB, syn`: the largest file syn parses (`Budget::max_parse_bytes`);
//! - `1 MiB, scanner`: the largest file read at all (`Budget::max_file_bytes`), which the token
//!   scanner reads.
//!
//! Metrics: `peak delta`, the peak RSS (`VmHWM`, reset through `/proc/self/clear_refs`) during
//! one extraction over the RSS before it (≤ 96 MB); `after drop`, the RSS once the facts are kept
//! and the syntax tree dropped (reported: glibc keeps freed pages for reuse, and returning them
//! needs `malloc_trim`, which is `unsafe`); `growth over 5 runs`, the RSS after five more
//! extractions over the RSS after the first (≤ 8 MB: proc-macro2's span source map is emptied
//! after every file, so nothing accumulates).
//!
//! Linux only (it reads `/proc`); prints one `gitaverse-bench` protocol line per scenario
//! (`cargo xtask bench -p gitaverse-code-evidence`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::cast_precision_loss,
    reason = "benchmark setup reads /proc and starts its own child processes"
)]

use std::fmt::Write as _;
use std::io::Write as _;

use gitaverse_change_map::LayerMap;
use gitaverse_code_evidence::{Budget, ChangedFile, extract_file};
use gitaverse_domain::{DiffLine, DiffLineKind, DiffStatus, Hunk, HunkHeader};
use gitaverse_test_support::bench::{Bench, resident_bytes, selected};

const MIB: f64 = 1024.0 * 1024.0;

/// `(name, file size)` of each scenario.
const SCENARIOS: [(&str, usize); 2] = [
    ("code-evidence/extract_file memory: 512 KiB, syn", 512 << 10),
    ("code-evidence/extract_file memory: 1 MiB, scanner", 1 << 20),
];

/// The old text (just under `size` bytes), and the line numbers the new text changes.
fn synthetic(size: usize) -> (String, Vec<usize>) {
    let mut text = String::with_capacity(size);
    let mut changed = Vec::new();
    let mut line = 1usize;
    let mut n = 0usize;
    loop {
        let block = format!(
            "/// Record {n}.\n#[derive(Debug, Clone)]\npub struct Record{n} {{\n    pub id: u64,\n    pub name: String,\n}}\n\nimpl Record{n} {{\n    /// Builds it.\n    pub fn new(id: u64) -> Self {{\n        Self {{ id, name: format!(\"record {{id}}\") }}\n    }}\n\n    /// Its weight.\n    pub fn weight(&self) -> u64 {{\n        self.id * {n} + helper_{n}(self.id)\n    }}\n}}\n\nfn helper_{n}(x: u64) -> u64 {{\n    x.wrapping_mul(31)\n}}\n\n"
        );
        // The new text is a few bytes longer per changed line; stay under the limit.
        if text.len() + block.len() + (changed.len() + 1) * 8 > size {
            break;
        }
        if n.is_multiple_of(20) {
            // The `self.id * n + …` line of `weight`.
            changed.push(line + 15);
        }
        line += block.matches('\n').count();
        text.push_str(&block);
        n += 1;
    }
    (text, changed)
}

fn peak_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

fn reset_peak() {
    // `5` resets the peak RSS (Linux 4.0+); without it the peak includes the setup.
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

/// Measures one scenario in this process and prints its protocol line.
fn measure(name: &str, size: usize) -> std::io::Result<()> {
    let (old, changed) = synthetic(size);
    let mut new = String::with_capacity(old.len() + changed.len() * 8);
    let mut hunks = Vec::new();
    for (i, l) in old.lines().enumerate() {
        let no = i + 1;
        if changed.binary_search(&no).is_ok() {
            let edited = format!("{l} + 1");
            writeln!(new, "{edited}").unwrap();
            let at = u32::try_from(no).unwrap();
            hunks.push(Hunk {
                header: HunkHeader {
                    old_start: at,
                    old_lines: 1,
                    new_start: at,
                    new_lines: 1,
                    section: None,
                },
                lines: vec![
                    DiffLine::new(DiffLineKind::Del, l),
                    DiffLine::new(DiffLineKind::Add, edited),
                ],
            });
        } else {
            writeln!(new, "{l}").unwrap();
        }
    }
    let file = ChangedFile {
        path: "crates/gitaverse-demo/src/records.rs",
        orig_path: None,
        status: DiffStatus::Modified,
        old_text: Some(&old),
        new_text: Some(&new),
        hunks: &hunks,
    };
    let layers = LayerMap::default_rules();
    let budget = Budget::default();

    let before = resident_bytes().unwrap_or(0);
    reset_peak();
    let started = std::time::Instant::now();
    let facts = extract_file(&file, &layers, &budget);
    let elapsed = started.elapsed();
    let peak = peak_bytes().unwrap_or(0);
    let after = resident_bytes().unwrap_or(0);
    for _ in 0..5 {
        std::hint::black_box(extract_file(&file, &layers, &budget));
    }
    let after_runs = resident_bytes().unwrap_or(0);
    std::hint::black_box(&facts);

    let mb = |b: u64| b as f64 / MIB;
    let record = Bench::new(name)
        .metric(
            "text bytes (old + new)",
            (old.len() + new.len()) as f64,
            "B",
            None,
        )
        .metric(
            "peak delta",
            mb(peak.saturating_sub(before)),
            "MB",
            Some(96.0),
        )
        .metric("after drop", mb(after.saturating_sub(before)), "MB", None)
        .metric(
            "growth over 5 runs",
            mb(after_runs.saturating_sub(after)),
            "MB",
            Some(8.0),
        )
        .record(&[elapsed]);
    Bench::emit(&mut std::io::stdout().lock(), &record)
}

fn main() -> std::io::Result<()> {
    let args = gitaverse_test_support::bench::args();
    if let Some(name) = args.iter().find_map(|a| a.strip_prefix("--scenario=")) {
        let (name, size) = SCENARIOS.iter().find(|(n, _)| *n == name).copied().unwrap();
        return measure(name, size);
    }
    let me = std::env::current_exe()?;
    for (name, _) in SCENARIOS {
        if !selected(name, &args) {
            continue;
        }
        let out = std::process::Command::new(&me)
            .arg(format!("--scenario={name}"))
            .output()?;
        std::io::stdout().write_all(&out.stdout)?;
        std::io::stderr().write_all(&out.stderr)?;
    }
    Ok(())
}
