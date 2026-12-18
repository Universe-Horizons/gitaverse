//! Test code is not read: in `externals/rust-test-code`, `src/watch/mod.rs` names a catalogue
//! import, a catalogue host, a connection-string scheme and a configuration name in production
//! code (after a one-line `#[cfg(test)] mod props;`, and after a `#[cfg(test)]` function in the
//! middle of an impl), in a `#[cfg(test)]` function and in `#[cfg(test)] mod tests { … }`; and
//! `src/watch/props.rs` names four more. Only the production code's facts come out, each on its
//! true line.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests read fixture files"
)]

mod support;

use std::collections::BTreeSet;
use std::fs;

use gitaverse_arch_model::UseVia;

#[test]
fn only_the_production_code_of_a_rust_file_is_read() {
    let case = support::cases("externals")
        .into_iter()
        .find(|c| c.name == "externals/rust-test-code")
        .unwrap();
    let text = fs::read_to_string(case.path("src/watch/mod.rs")).unwrap();
    let line_of = |needle: &str| -> u32 {
        let i = text.lines().position(|l| l.contains(needle)).unwrap();
        u32::try_from(i + 1).unwrap()
    };
    let facts = case.facts();

    let uses: BTreeSet<(String, UseVia, String, u32)> = facts
        .uses
        .iter()
        .map(|u| {
            (
                u.product.as_deref().unwrap_or("").to_owned(),
                u.via,
                u.evidence.path.to_string(),
                u.evidence.lines.unwrap().start,
            )
        })
        .collect();
    let file = "src/watch/mod.rs".to_owned();
    let expected: BTreeSet<(String, UseVia, String, u32)> = [
        ("redis", UseVia::Import, line_of("use redis::Client;")),
        ("stripe", UseVia::Url, line_of("const PAYMENTS")),
        (
            "postgresql",
            UseVia::ConnectionScheme,
            line_of("store: \"postgres:"),
        ),
        ("sendgrid", UseVia::EnvName, line_of("SENDGRID_API_KEY")),
    ]
    .into_iter()
    .map(|(p, via, line)| (p.to_owned(), via, file.clone(), line))
    .collect();
    assert_eq!(uses, expected);

    let names: Vec<(&str, u32)> = facts
        .env_names
        .iter()
        .map(|n| (n.name.as_ref(), n.evidence.lines.unwrap().start))
        .collect();
    assert_eq!(names, [("SENDGRID_API_KEY", line_of("SENDGRID_API_KEY"))]);
    assert!(
        facts
            .uses
            .iter()
            .all(|u| u.evidence.path.as_ref() != "src/watch/props.rs"),
        "props.rs is a test module"
    );
}
