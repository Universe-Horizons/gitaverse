//! Port of `remote/progress-parser.test.ts`.

use gitaverse_kernel::{REDACTED, Secret};

use super::*;

fn parse(bytes: &[u8]) -> Vec<ProgressEvent> {
    ProgressParser::new().parse_all(bytes).expect("never fails")
}

fn meter(e: Option<ProgressEvent>) -> ProgressUpdate {
    match e {
        Some(ProgressEvent::Progress(u)) => u,
        other => panic!("not a meter: {other:?}"),
    }
}

fn message(source: ProgressSource, text: &str) -> ProgressEvent {
    ProgressEvent::Message(ProgressMessage {
        source,
        text: text.to_owned(),
    })
}

fn local(text: &str) -> ProgressEvent {
    message(ProgressSource::Local, text)
}

#[test]
fn every_constant_pattern_compiles() {
    assert!(ANSI_SEQUENCE.is_some() && PERCENT_METER.is_some() && COUNT_METER.is_some());
}

// parseProgressLine

#[test]
fn parses_a_percentage_meter_with_counts() {
    assert_eq!(
        parse_progress_line("Receiving objects:  40% (2/5)"),
        Some(ProgressEvent::Progress(ProgressUpdate {
            source: ProgressSource::Local,
            phase: ProgressPhase::Receiving,
            title: "Receiving objects".to_owned(),
            current: 2,
            total: Some(5),
            percent: Some(40),
            bytes: None,
            bytes_per_second: None,
            done: false,
        }))
    );
}

#[test]
fn parses_throughput_and_the_done_marker() {
    let e = meter(parse_progress_line(
        "Receiving objects: 100% (604/604), 39.97 KiB | 1.82 MiB/s, done.",
    ));
    assert_eq!(e.phase, ProgressPhase::Receiving);
    assert_eq!((e.current, e.total, e.percent), (604, Some(604), Some(100)));
    assert_eq!(e.bytes, round_to_u64(39.97 * 1024.0));
    assert_eq!(e.bytes_per_second, round_to_u64(1.82 * 1024.0 * 1024.0));
    assert_eq!(e.bytes, Some(40_929));
    assert!(e.done);
}

#[test]
fn parses_size_without_rate_and_every_unit() {
    assert_eq!(
        meter(parse_progress_line(
            "Writing objects: 100% (3/3), 205 bytes, done."
        ))
        .bytes,
        Some(205)
    );
    let big = meter(parse_progress_line(
        "Receiving objects:  5% (1/20), 2.00 GiB | 1.00 TiB/s",
    ));
    assert_eq!(big.bytes, Some(2 * 1024 * 1024 * 1024));
    assert_eq!(big.bytes_per_second, Some(1024_u64.pow(4)));
    let unpack = meter(parse_progress_line(
        "Unpacking objects: 100% (3/3), 270 bytes | 270.00 KiB/s, done.",
    ));
    assert_eq!(unpack.phase, ProgressPhase::Unpacking);
    assert_eq!(unpack.bytes, Some(270));
    assert_eq!(unpack.bytes_per_second, Some(270 * 1024));
    assert!(unpack.done);
}

#[test]
fn parses_count_only_meters_of_known_titles() {
    let e = meter(parse_progress_line("Enumerating objects: 5, done."));
    assert_eq!(e.phase, ProgressPhase::Enumerating);
    assert_eq!((e.current, e.total, e.percent), (5, None, None));
    assert!(e.done);
    assert_eq!(
        meter(parse_progress_line("Checking connectivity: 1234, done.")).phase,
        ProgressPhase::Connectivity
    );
    assert!(!meter(parse_progress_line("Counting objects: 3")).done);
}

#[test]
fn maps_every_title_to_its_phase() {
    let cases = [
        ("Enumerating objects", ProgressPhase::Enumerating),
        ("Counting objects", ProgressPhase::Counting),
        ("Compressing objects", ProgressPhase::Compressing),
        ("Receiving objects", ProgressPhase::Receiving),
        ("Resolving deltas", ProgressPhase::Resolving),
        ("Unpacking objects", ProgressPhase::Unpacking),
        ("Writing objects", ProgressPhase::Writing),
        ("Updating files", ProgressPhase::CheckingOut),
        ("Checking out files", ProgressPhase::CheckingOut),
        ("Checking connectivity", ProgressPhase::Connectivity),
        ("Filtering content", ProgressPhase::Filtering),
        ("Something else", ProgressPhase::Other),
    ];
    for (title, phase) in cases {
        assert_eq!(
            meter(parse_progress_line(&format!("{title}:  50% (1/2)"))).phase,
            phase,
            "{title}"
        );
    }
}

#[test]
fn marks_sideband_lines_as_remote_and_strips_padding_and_ansi_erase() {
    let e = meter(parse_progress_line(
        "remote: Counting objects:  20% (1/5)        ",
    ));
    assert_eq!(
        (e.source, e.phase, e.current),
        (ProgressSource::Remote, ProgressPhase::Counting, 1)
    );
    let e = meter(parse_progress_line(
        "remote: Compressing objects: 100% (2/2), done.\u{1b}[K",
    ));
    assert_eq!(e.source, ProgressSource::Remote);
    assert!(e.done);
    assert_eq!(
        parse_progress_line("remote:Total 3 (delta 0)"),
        Some(message(ProgressSource::Remote, "Total 3 (delta 0)"))
    );
}

#[test]
fn keeps_other_lines_as_messages_and_skips_blank_ones() {
    assert_eq!(parse_progress_line("From ../r"), Some(local("From ../r")));
    assert_eq!(
        parse_progress_line(" * [new branch]      main       -> origin/main"),
        Some(local(" * [new branch]      main       -> origin/main"))
    );
    assert!(matches!(
        parse_progress_line("Total: 3"),
        Some(ProgressEvent::Message(_))
    ));
    assert!(matches!(
        parse_progress_line("Delta compression using up to 8 threads"),
        Some(ProgressEvent::Message(_))
    ));
    assert_eq!(parse_progress_line("   "), None);
    assert_eq!(parse_progress_line("remote:        "), None);
    assert_eq!(parse_progress_line(""), None);
}

#[test]
fn caps_the_percentage_at_100() {
    assert_eq!(
        meter(parse_progress_line("Receiving objects: 120% (12/10)")).percent,
        Some(100)
    );
}

#[test]
fn redacts_credentials_in_messages() {
    let token = Secret::new("ghp_fakeTokenForTests0123456789");
    assert_eq!(
        parse_progress_line("From https://user:pass@example.com/r.git"),
        Some(local(&format!("From https://{REDACTED}@example.com/r.git")))
    );
    assert_eq!(
        parse_progress_line(&format!("remote: token {} leaked", token.expose())),
        Some(message(
            ProgressSource::Remote,
            &format!("token {REDACTED} leaked")
        ))
    );
}

// ProgressParser

fn summary(e: &ProgressEvent) -> String {
    match e {
        ProgressEvent::Progress(u) => format!(
            "{}:{}:{}",
            serde_json::to_value(u.phase)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            u.current,
            u.done
        ),
        ProgressEvent::Message(m) => m.text.clone(),
    }
}

#[test]
fn splits_on_cr_and_lf_and_treats_crlf_as_one_terminator() {
    let events = parse(
        b"Counting objects:  50% (1/2)\rCounting objects: 100% (2/2)\rCounting objects: 100% (2/2), done.\nFrom x\r\nTo y\r\n",
    );
    assert_eq!(
        events.iter().map(summary).collect::<Vec<_>>(),
        [
            "counting:1:false",
            "counting:2:false",
            "counting:2:true",
            "From x",
            "To y"
        ]
    );
}

#[test]
fn keeps_a_sideband_message_that_interrupts_a_local_meter() {
    let events = parse(
        b"Receiving objects:  50% (302/604)\rremote: Total 604 (delta 528), reused 0 (delta 0)        \nReceiving objects:  51% (309/604)\r",
    );
    assert_eq!(events.len(), 3);
    assert_eq!(
        events[1],
        message(
            ProgressSource::Remote,
            "Total 604 (delta 528), reused 0 (delta 0)"
        )
    );
}

#[test]
fn flushes_an_unterminated_last_line_at_end() {
    let mut p = ProgressParser::new();
    assert_eq!(p.push(b"Resolving deltas:  10% (1/10)"), Vec::new());
    let tail = p.end().expect("never fails");
    assert!(matches!(tail.as_slice(), [ProgressEvent::Progress(_)]));
}

#[test]
fn produces_the_same_events_for_any_chunking_bytes_split_anywhere_incl_inside_utf_8() {
    let text =
        "remote: Größe überprüfen… 50%\rremote: Counting objects:  50% (1/2)\r\nFrom ./ünï\r\n";
    let bytes = text.as_bytes();
    let whole = parse(bytes);
    for size in 1..=7 {
        let mut p = ProgressParser::new();
        let mut got = Vec::new();
        for chunk in bytes.chunks(size) {
            got.extend(p.push(chunk));
        }
        got.extend(p.end().expect("never fails"));
        assert_eq!(got, whole, "chunk {size}");
    }
    assert_eq!(
        whole[0],
        message(ProgressSource::Remote, "Größe überprüfen… 50%")
    );
}

#[test]
fn treats_a_cr_at_a_chunk_end_followed_by_lf_in_the_next_chunk_as_one_terminator() {
    let mut p = ProgressParser::new();
    let mut all = p.push(b"From x\r");
    all.extend(p.push(b"\nTo y"));
    all.extend(p.end().expect("never fails"));
    assert_eq!(all, [local("From x"), local("To y")]);
}

#[test]
fn bounds_a_huge_line_and_resumes_after_its_terminator() {
    let huge = "x".repeat(MAX_PROGRESS_LINE_BYTES * 3);
    let events = parse(format!("{huge}\nFrom y\n").as_bytes());
    assert_eq!(events.len(), 2);
    match &events[0] {
        ProgressEvent::Message(m) => assert_eq!(m.text.len(), MAX_PROGRESS_LINE_BYTES),
        other => panic!("{other:?}"),
    }
    assert_eq!(events[1], local("From y"));
    // Also when the huge line arrives in many chunks and is never terminated.
    let mut p = ProgressParser::new();
    for _ in 0..10 {
        p.push("y".repeat(MAX_PROGRESS_LINE_BYTES).as_bytes());
    }
    match p.end().expect("never fails").first() {
        Some(ProgressEvent::Message(m)) => assert_eq!(m.text.len(), MAX_PROGRESS_LINE_BYTES),
        other => panic!("{other:?}"),
    }
}

#[test]
fn decodes_invalid_utf_8_lossily() {
    assert_eq!(
        parse(&[0x46, 0xff, 0xfe, 0x0a]),
        [local("F\u{fffd}\u{fffd}")]
    );
}

#[test]
fn ignores_empty_chunks_and_is_single_use() {
    let mut p = ProgressParser::new();
    assert_eq!(p.push(&[]), Vec::new());
    assert_eq!(p.end().expect("never fails"), Vec::new());
    // TS also checks that `push`/`end` after `end` throw: `end(self)` consumes the parser, so
    // the compiler rules both out.
}
