//! Port of `terminal/cwd.test.ts`.

use crate::cwd::{CwdReportKind, CwdTracker, MAX_CWD_LENGTH, parse_cwd_payload};

const BEL: &str = "\x07";
const ST: &str = "\x1b\\";

fn osc7(p: &str) -> String {
    osc7_with(p, BEL)
}

fn osc7_with(p: &str, end: &str) -> String {
    format!("\x1b]7;{p}{end}")
}

fn parse(kind: CwdReportKind, payload: &str) -> Option<String> {
    parse_cwd_payload(kind, payload).map(|p| p.as_str().to_owned())
}

fn feed(t: &mut CwdTracker, chunk: &str) -> Option<String> {
    t.feed(chunk).map(|p| p.as_str().to_owned())
}

// parseCwdPayload

#[test]
fn decodes_osc_7_file_uris() {
    assert_eq!(
        parse(CwdReportKind::Osc7, "file://host/home/me/a%20b").as_deref(),
        Some("/home/me/a b")
    );
    assert_eq!(
        parse(CwdReportKind::Osc7, "file:///home/%C3%BC").as_deref(),
        Some("/home/ü")
    );
}

#[test]
fn understands_windows_drive_uris_and_osc_9_9_paths() {
    assert_eq!(
        parse(CwdReportKind::Osc7, "file:///C:/Users/me").as_deref(),
        Some("C:/Users/me")
    );
    assert_eq!(
        parse(CwdReportKind::Osc99, "\"C:\\Users\\me\"").as_deref(),
        Some("C:\\Users\\me")
    );
    assert_eq!(
        parse(CwdReportKind::Osc99, "/tmp/x").as_deref(),
        Some("/tmp/x")
    );
}

#[test]
fn rejects() {
    let cases = [
        (CwdReportKind::Osc7, ""),
        (CwdReportKind::Osc7, "http://host/x"),
        (CwdReportKind::Osc7, "file://host"),
        (CwdReportKind::Osc7, "file:///bad%zz"),
        (CwdReportKind::Osc7, "file:///a%00b"),
        (CwdReportKind::Osc7, "file:///a%0Ab"),
        (CwdReportKind::Osc7, "file://host/relative/../x%00"),
        (CwdReportKind::Osc99, "relative/path"),
        (CwdReportKind::Osc99, ""),
    ];
    for (kind, payload) in cases {
        assert_eq!(parse(kind, payload), None, "{kind:?} {payload:?}");
    }
}

/// Rust addition: malformed percent-encoding that is not hex, truncated escapes and invalid
/// UTF-8 bytes, which `decodeURIComponent` rejects too.
#[test]
fn rejects_truncated_escapes_and_invalid_utf8() {
    for payload in [
        "file:///a%2",
        "file:///a%",
        "file:///%C3",
        "file:///%FF",
        "file:///%C3x",
    ] {
        assert_eq!(parse(CwdReportKind::Osc7, payload), None, "{payload:?}");
    }
    assert_eq!(
        parse(CwdReportKind::Osc7, "file:///a%2Fb").as_deref(),
        Some("/a/b")
    );
}

#[test]
fn rejects_over_long_paths() {
    let long = format!("/{}", "a".repeat(MAX_CWD_LENGTH));
    assert_eq!(parse(CwdReportKind::Osc99, &long), None);
    let fits = format!("/{}", "a".repeat(MAX_CWD_LENGTH - 1));
    assert_eq!(parse(CwdReportKind::Osc99, &fits), Some(fits.clone()));
}

// CwdTracker

#[test]
fn finds_a_sequence_with_either_terminator_and_keeps_the_last_one() {
    let mut t = CwdTracker::new();
    let text = format!("x{}y{}z", osc7("file:///a"), osc7_with("file:///b", ST));
    assert_eq!(feed(&mut t, &text).as_deref(), Some("/b"));
}

#[test]
fn reassembles_a_sequence_split_at_any_point() {
    let seq = format!("pre{}post", osc7("file://h/dir/sub"));
    for i in 1..seq.len() {
        let mut t = CwdTracker::new();
        let a = feed(&mut t, &seq[..i]);
        let b = feed(&mut t, &seq[i..]);
        assert_eq!(a.or(b).as_deref(), Some("/dir/sub"), "split at {i}");
    }
}

#[test]
fn reassembles_an_st_terminator_split_between_esc_and_backslash() {
    let mut t = CwdTracker::new();
    assert_eq!(feed(&mut t, "\x1b]7;file:///a\x1b"), None);
    assert_eq!(feed(&mut t, "\\").as_deref(), Some("/a"));
}

#[test]
fn ignores_other_osc_sequences_and_plain_text() {
    let mut t = CwdTracker::new();
    assert_eq!(
        feed(&mut t, "\x1b]0;title\x07 hello \x1b[31mred\x1b[0m"),
        None
    );
}

#[test]
fn drops_an_unterminated_sequence_that_grows_without_bound() {
    let mut t = CwdTracker::new();
    feed(
        &mut t,
        &format!("\x1b]7;file://h/{}", "a".repeat(MAX_CWD_LENGTH * 2)),
    );
    assert_eq!(feed(&mut t, &format!("/ok{BEL}")), None);
    assert_eq!(
        feed(&mut t, &osc7("file:///fine")).as_deref(),
        Some("/fine")
    );
}

#[test]
fn is_not_confused_by_a_stray_esc_followed_by_text() {
    let mut t = CwdTracker::new();
    assert_eq!(feed(&mut t, "\x1b"), None);
    assert_eq!(
        feed(&mut t, &format!("[0m{}", osc7("file:///x"))).as_deref(),
        Some("/x")
    );
}

/// The TS 2 s time budget is not asserted (gating tests make no timing assertions,
/// rust-coding-standards.md §10); the scan is linear by construction.
#[test]
fn handles_very_large_output_quickly() {
    let mut t = CwdTracker::new();
    let big = "x".repeat(2_000_000);
    assert_eq!(
        feed(&mut t, &format!("{big}{}", osc7("file:///end"))).as_deref(),
        Some("/end")
    );
}

/// Rust addition: an open OSC payload ending in ESC is held from its start, so the ST
/// terminator completes it (the leftmost-match rule of the TS `partial` expression).
#[test]
fn holds_an_open_payload_that_ends_in_esc_from_its_start() {
    let mut t = CwdTracker::new();
    assert_eq!(feed(&mut t, "noise \x1b[0m \x1b]9;9;/w\x1b"), None);
    assert_eq!(feed(&mut t, "\\").as_deref(), Some("/w"));
    let mut u = CwdTracker::new();
    assert_eq!(feed(&mut u, "\x1b]9;9;\"/q\""), None);
    assert_eq!(feed(&mut u, BEL).as_deref(), Some("/q"));
}
