//! Benchmark (B), port of `text/word-diff.bench.ts`: the word tokenizer on a 20k-line file with
//! 50 scattered edits (target < 100 ms). Prints one `gitaverse-bench` protocol line
//! (`cargo xtask bench -p gitaverse-domain`).

use std::time::Duration;

use gitaverse_domain::{WordDiffOptions, word_diff};
use gitaverse_test_support::bench::{Bench, selected};

fn main() -> std::io::Result<()> {
    let args = gitaverse_test_support::bench::args();
    let mut out = std::io::stdout().lock();
    let lines: Vec<String> = (0..20_000)
        .map(|i| format!("export function handler{i}(request, response) {{ return {i}; }}"))
        .collect();
    let mut edited = lines.clone();
    for i in (0..20_000).step_by(400) {
        edited[i] = format!("// edited {i}: {} /* changed */", lines[i]);
    }
    let a = lines.join("\n");
    let b = edited.join("\n");
    let name =
        "domain/wordDiff 20k-line file: word tokenizer, 50 scattered edits (target < 100 ms)";
    if selected(name, &args) {
        Bench::new(name)
            .target(Duration::from_millis(100))
            .run(&mut out, || {
                word_diff(&a, &b, WordDiffOptions::default()).len()
            })?;
    }
    Ok(())
}
