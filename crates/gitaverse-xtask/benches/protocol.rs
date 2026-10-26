//! Smoke benchmark of the bench protocol: formats and parses 10,000 protocol lines. Run with
//! `cargo xtask bench -p gitaverse-xtask`; it shows the runner end to end.

use std::time::Duration;

use gitaverse_xtask::bench::harness::{Bench, selected};
use gitaverse_xtask::bench::{BenchRecord, format_line, parse_line};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout().lock();
    let record = BenchRecord {
        name: "xtask/sample".to_owned(),
        iterations: 3,
        mean_ns: 1_000,
        median_ns: 900,
        min_ns: 800,
        max_ns: 1_300,
        target_ns: Some(2_000),
        metrics: Vec::new(),
    };
    let name = "xtask/protocol: format and parse 10k lines";
    if selected(name, &args) {
        Bench::new(name)
            .iterations(5)
            .target(Duration::from_millis(500))
            .metric("lines", 10_000.0, "lines", None)
            .run(&mut out, || {
                (0..10_000)
                    .filter(|_| {
                        format_line(&record)
                            .ok()
                            .and_then(|line| parse_line(&line))
                            .is_some_and(|r| r.is_ok())
                    })
                    .count()
            })?;
    }
    Ok(())
}
