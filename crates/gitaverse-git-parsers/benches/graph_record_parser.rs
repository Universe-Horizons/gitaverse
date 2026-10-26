//! Benchmark (B), port of `log/graph-record-parser.bench.ts`: parse 1M graph records (target
//! < 2 s) with flat memory: the input is streamed in chunks of 500 records (about 64 KiB) and
//! every emitted batch is dropped, as the graph source does after appending it to the store.
//! Prints one `gitaverse-bench` protocol line (`cargo xtask bench -p gitaverse-git-parsers`).

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a benchmark binary treats a broken setup as fatal"
)]

use std::fmt::Write as _;
use std::time::Duration;

use gitaverse_domain::ObjectFormat;
use gitaverse_git_parsers::{GraphRecordParser, GraphRecordParserOptions, StreamingParser};
use gitaverse_test_support::bench::{Bench, selected};

const RECORDS_PER_CHUNK: usize = 500;
const CHUNKS: usize = 2000;

fn chunk_of_records() -> Vec<u8> {
    let mut s = String::new();
    for i in 0..RECORDS_PER_CHUNK {
        let oid = format!("{i:040x}");
        let parent = format!("{:040x}", i + 1);
        let parents = if i % 10 == 0 {
            format!("{parent} {}", "f".repeat(40))
        } else {
            parent
        };
        write!(
            s,
            "\x1e{oid}\0{parents}\0{}\0Author {}\0a{}@example.com\0Commit subject number {i} \u{2713}\0",
            1_700_000_000 + i,
            i % 50,
            i % 50
        )
        .unwrap();
    }
    s.into_bytes()
}

fn main() -> std::io::Result<()> {
    let args = gitaverse_test_support::bench::args();
    let mut out = std::io::stdout().lock();
    let chunk = chunk_of_records();
    let name = format!(
        "git-parsers/parse {} records in {}-byte chunks (target < 2 s)",
        RECORDS_PER_CHUNK * CHUNKS,
        chunk.len()
    );
    if selected(&name, &args) {
        Bench::new(name)
            .iterations(3)
            .target(Duration::from_secs(2))
            .run(&mut out, || {
                let mut p =
                    GraphRecordParser::new(GraphRecordParserOptions::new(ObjectFormat::Sha1))
                        .unwrap();
                let mut count = 0;
                for _ in 0..CHUNKS {
                    count += p.push(&chunk).iter().map(|b| b.count).sum::<usize>();
                }
                count += p.end().unwrap().iter().map(|b| b.count).sum::<usize>();
                assert_eq!(count, RECORDS_PER_CHUNK * CHUNKS, "parsed {count} records");
                count
            })?;
    }
    Ok(())
}
