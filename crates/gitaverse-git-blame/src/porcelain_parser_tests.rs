//! Port of `blame/porcelain-parser.test.ts`.

use std::fmt::Write;

use gitaverse_git_parsers::StreamingParser;
use gitaverse_kernel::{AppError, DetailValue, ErrorCode};
use gitaverse_ports::{BlameHunk, BlamePrevious};

use crate::porcelain_parser::BlamePorcelainParser;
use crate::test_util::{one_byte_chunks, render_porcelain, split_at};

fn a() -> String {
    "a".repeat(40)
}
fn b() -> String {
    "b".repeat(40)
}
fn s() -> String {
    "c".repeat(64)
}

#[derive(Default)]
struct Meta<'a> {
    name: Option<&'a str>,
    mail: Option<&'a str>,
    time: Option<i64>,
    tz: Option<&'a str>,
    summary: Option<&'a str>,
}

fn meta(o: &Meta<'_>) -> String {
    let name = o.name.unwrap_or("Ann");
    let mail = o.mail.unwrap_or("<ann@example.com>");
    let time = o.time.unwrap_or(1_700_000_000);
    let tz = o.tz.unwrap_or("+0000");
    format!(
        "author {name}\nauthor-mail {mail}\nauthor-time {time}\nauthor-tz {tz}\n\
         committer {name}\ncommitter-mail {mail}\ncommitter-time {time}\ncommitter-tz {tz}\n\
         summary {}\n",
        o.summary.unwrap_or("subject")
    )
}

fn m() -> String {
    meta(&Meta::default())
}

fn one() -> String {
    format!("{} 1 1 1\n{}filename f.txt\n\tline\n", a(), m())
}

fn parse(text: &str) -> Result<Vec<BlameHunk>, ErrorCode> {
    BlamePorcelainParser::new()
        .parse_all(text.as_bytes())
        .map_err(|e| e.code())
}

fn hunks(text: &str) -> Vec<BlameHunk> {
    parse(text).unwrap()
}

fn first(text: &str) -> BlameHunk {
    hunks(text).into_iter().next().unwrap()
}

/// The `reason` detail of the parse error `text` produces.
fn failure(text: &str) -> String {
    let mut p = BlamePorcelainParser::new();
    p.push(text.as_bytes());
    let e = p.end().unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
    e.details()
        .get("reason")
        .and_then(DetailValue::as_str)
        .unwrap()
        .to_owned()
}

fn prev(oid: &str, path: &str) -> BlamePrevious {
    BlamePrevious {
        oid: oid.parse().unwrap(),
        path: path.parse().unwrap(),
    }
}

#[test]
fn parses_a_single_line_hunk() {
    let got = serde_json::to_value(hunks(&one())).unwrap();
    let expected = serde_json::json!([{
        "oid": a(),
        "finalStart": 1,
        "lineCount": 1,
        "origStart": 1,
        "path": "f.txt",
        "author": { "name": "Ann", "email": "ann@example.com", "time": 1_700_000_000, "offsetMinutes": 0 },
        "committer": { "name": "Ann", "email": "ann@example.com", "time": 1_700_000_000, "offsetMinutes": 0 },
        "summary": "subject",
        "boundary": false,
        "lines": ["line"],
    }]);
    assert_eq!(got, expected);
}

#[test]
fn groups_the_lines_of_an_entry_and_keeps_commit_headers_of_repeated_commits() {
    let (a, b) = (a(), b());
    let bob = meta(&Meta {
        name: Some("Bob"),
        summary: Some("second"),
        ..Meta::default()
    });
    let text = format!(
        "{a} 1 1 2\n{}filename f.txt\n\ta\n{a} 2 2\n\tb\n\
         {b} 7 3 1\n{bob}previous {a} f.txt\nfilename f.txt\n\tc\n\
         {a} 3 4 1\n\td\n",
        m()
    );
    let hs = hunks(&text);
    let shape: Vec<(String, u32, u32, u32, Vec<String>)> = hs
        .iter()
        .map(|h| {
            (
                h.oid.to_string(),
                h.final_start,
                h.line_count,
                h.orig_start,
                h.lines.clone(),
            )
        })
        .collect();
    let v = |x: &[&str]| x.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        shape,
        [
            (a.clone(), 1, 2, 1, v(&["a", "b"])),
            (b, 3, 1, 7, v(&["c"])),
            (a.clone(), 4, 1, 3, v(&["d"])),
        ]
    );
    assert_eq!(hs[1].author.name, "Bob");
    assert_eq!(hs[1].previous, Some(prev(&a, "f.txt")));
    assert_eq!(hs[2].author.name, "Ann");
    assert_eq!(hs[2].summary, "subject");
    assert_eq!(hs[2].previous, None);
}

#[test]
fn reads_time_zones_and_angle_bracketed_e_mails() {
    let a = a();
    let h = first(&format!(
        "{a} 1 1 1\n{}filename f\n\tx\n",
        meta(&Meta {
            tz: Some("-0530"),
            mail: Some("<>"),
            name: Some(""),
            ..Meta::default()
        })
    ));
    assert_eq!(
        (
            h.author.name.as_str(),
            h.author.email.as_str(),
            h.author.time,
            h.author.offset_minutes
        ),
        ("", "", 1_700_000_000, -330)
    );
    let plus = first(&format!(
        "{a} 1 1 1\n{}filename f\n\tx\n",
        meta(&Meta {
            tz: Some("+1245"),
            ..Meta::default()
        })
    ));
    assert_eq!(plus.author.offset_minutes, 765);
    let bare = first(&format!(
        "{a} 1 1 1\n{}filename f\n\tx\n",
        meta(&Meta {
            mail: Some("no-brackets"),
            ..Meta::default()
        })
    ));
    assert_eq!(bare.author.email, "no-brackets");
}

#[test]
fn marks_boundary_commits() {
    let h = first(&format!(
        "{} 1 1 1\n{}boundary\nfilename f\n\tx\n",
        a(),
        m()
    ));
    assert!(h.boundary);
}

#[test]
fn keeps_cr_tabs_bom_empty_lines_and_header_looking_content_verbatim() {
    let (a, b) = (a(), b());
    let text = format!(
        "{a} 1 1 4\n{}filename f\n\t\u{feff}bom\r\n{a} 2 2\n\t\n{a} 3 3\n\ta\tb  c\r\n\
         {a} 4 4\n\t{b} 9 9 9\n",
        m()
    );
    assert_eq!(
        first(&text).lines,
        [
            "\u{feff}bom\r".to_owned(),
            String::new(),
            "a\tb  c\r".to_owned(),
            format!("{b} 9 9 9")
        ]
    );
}

#[test]
fn decodes_unicode_content_names_and_summaries() {
    let text = format!(
        "{} 1 1 1\n{}filename f\n\t日本語 😀\n",
        a(),
        meta(&Meta {
            name: Some("Zoë 日本"),
            summary: Some("ünï ✓ 😀"),
            ..Meta::default()
        })
    );
    let h = first(&text);
    assert_eq!(h.author.name, "Zoë 日本");
    assert_eq!(h.summary, "ünï ✓ 😀");
    assert_eq!(h.lines, ["日本語 😀"]);
}

#[test]
fn replaces_invalid_utf_8_in_content_with_u_fffd_instead_of_failing() {
    let mut bytes = format!("{} 1 1 1\n{}filename f\n\t", a(), m()).into_bytes();
    bytes.extend_from_slice(&[0xff, 0xfe, 0x41, 0x0a]);
    let r = BlamePorcelainParser::new().parse_all(&bytes).unwrap();
    assert_eq!(r[0].lines, ["\u{fffd}\u{fffd}A"]);
}

#[test]
fn unquotes_c_quoted_file_names_filename_and_previous() {
    let text = format!(
        "{} 1 1 1\n{}previous {} \"d q/w\\\"x\\\\\\303\\251.txt\"\n\
         filename \"d q/w\\\"x\\\\\\303\\251.txt\"\n\tx\n",
        a(),
        m(),
        b()
    );
    let h = first(&text);
    assert_eq!(h.path, "d q/w\"x\\é.txt");
    assert_eq!(h.previous.unwrap().path, "d q/w\"x\\é.txt");
}

#[test]
fn keeps_file_names_with_spaces_and_shell_looking_characters() {
    let h = first(&format!(
        "{} 1 1 1\n{}filename -rf $(x) ;a b.txt\n\tx\n",
        a(),
        m()
    ));
    assert_eq!(h.path, "-rf $(x) ;a b.txt");
}

#[test]
fn uses_the_filename_repeated_for_a_commit_that_touched_several_paths() {
    let a = a();
    let text = format!(
        "{a} 1 1 1\n{}filename a.txt\n\tx\n{a} 5 2 1\nfilename b.txt\n\ty\n",
        m()
    );
    let paths: Vec<String> = hunks(&text).iter().map(|h| h.path.to_string()).collect();
    assert_eq!(paths, ["a.txt", "b.txt"]);
}

#[test]
fn takes_previous_per_path_of_a_multi_path_commit_git_2_43_c_output_shape() {
    // Recorded shape: commit B modified a.txt (has a parent version) and added c.txt (none);
    // git prints `previous` with `filename` for each path, and omits it for the added one.
    let (a, b) = (a(), b());
    let text = format!(
        "{b} 21 1 1\n{}previous {a} a.txt\nfilename a.txt\n\tx\n\
         {b} 1 2 1\nfilename c.txt\n\ty\n\
         {b} 22 3 1\nprevious {a} a.txt\nfilename a.txt\n\tz\n",
        m()
    );
    let hs = hunks(&text);
    let got: Vec<(String, Option<BlamePrevious>)> = hs
        .iter()
        .map(|h| (h.path.to_string(), h.previous.clone()))
        .collect();
    assert_eq!(
        got,
        [
            ("a.txt".to_owned(), Some(prev(&a, "a.txt"))),
            ("c.txt".to_owned(), None),
            ("a.txt".to_owned(), Some(prev(&a, "a.txt"))),
        ]
    );
    // TS `'previous' in hunk` is false: the key is absent from the JSON form.
    let json = serde_json::to_value(&hs[1]).unwrap();
    assert!(json.get("previous").is_none());
}

#[test]
fn accepts_sha256_object_ids() {
    let s = s();
    let h = first(&format!("{s} 1 1 1\n{}filename f\n\tx\n", m()));
    assert_eq!(h.oid, s.as_str());
}

#[test]
fn ignores_unknown_headers_ignored_unblamable_future_ones() {
    let hs = hunks(&format!(
        "{} 1 1 1\n{}ignored\nunblamable\nfuture-key value\nfilename f\n\tx\n",
        a(),
        m()
    ));
    assert_eq!(hs.len(), 1);
}

#[test]
fn returns_nothing_for_empty_output() {
    assert!(hunks("").is_empty());
    let mut p = BlamePorcelainParser::new();
    assert!(p.push(&[]).is_empty());
    assert!(p.end().unwrap().is_empty());
}

#[test]
fn emits_a_hunk_as_soon_as_its_last_line_is_read_not_at_the_end() {
    let (a, b) = (a(), b());
    let mut p = BlamePorcelainParser::new();
    let text = format!(
        "{a} 1 1 2\n{}filename f\n\ta\n{a} 2 2\n\tb\n{b} 1 3 1\n",
        m()
    );
    let got: Vec<Vec<String>> = p
        .push(text.as_bytes())
        .into_iter()
        .map(|h| h.lines)
        .collect();
    assert_eq!(got, [["a".to_owned(), "b".to_owned()]]);
}

#[test]
fn does_not_depend_on_chunking_1_byte_chunks_split_inside_multi_byte_characters() {
    let a = a();
    let text = format!(
        "{a} 1 1 2\n{}filename \"é.txt\"\n\t😀\r\n{a} 2 2\n\t日本\n",
        meta(&Meta {
            name: Some("Zoë"),
            summary: Some("日本"),
            ..Meta::default()
        })
    );
    let whole = BlamePorcelainParser::new()
        .parse_all(text.as_bytes())
        .unwrap();
    let mut p = BlamePorcelainParser::new();
    let mut got = Vec::new();
    for c in one_byte_chunks(text.as_bytes()) {
        got.extend(p.push(c));
    }
    got.extend(p.end().unwrap());
    assert_eq!(got, whole);
}

#[test]
fn copies_chunks_it_keeps_the_caller_may_reuse_its_buffer() {
    let text = one();
    let mut buf = text.clone().into_bytes();
    let mut p = BlamePorcelainParser::new();
    let mut got = p.push(&buf[..10]);
    buf.fill(0x78);
    got.extend(p.push(&text.as_bytes()[10..]));
    got.extend(p.end().unwrap());
    assert_eq!(got[0].oid, a().as_str());
}

// --- errors -----------------------------------------------------------------------------------

#[test]
fn errors_table() {
    let (a, b) = (a(), b());
    let m = m();
    let cases: Vec<(&str, String, &str)> = vec![
        ("garbage header", "hello\n".into(), "malformed entry header"),
        (
            "short oid",
            format!("{} 1 1 1\n", "a".repeat(39)),
            "malformed entry header",
        ),
        (
            "upper-case oid",
            format!("{} 1 1 1\n", "A".repeat(40)),
            "malformed entry header",
        ),
        (
            "zero line number",
            format!("{a} 0 1 1\n"),
            "invalid line number",
        ),
        (
            "zero final line",
            format!("{a} 1 0 1\n"),
            "invalid line number",
        ),
        ("zero count", format!("{a} 1 1 0\n"), "invalid line count"),
        (
            "unsafe count",
            format!("{a} 1 1 99999999999999999999\n"),
            "invalid line count",
        ),
        (
            "line header without entry",
            format!("{a} 1 1\n"),
            "line header without an entry",
        ),
        (
            "content without header",
            "\tx\n".into(),
            "malformed entry header",
        ),
        (
            "bad time zone",
            format!(
                "{a} 1 1 1\n{}filename f\n\tx\n",
                meta(&Meta {
                    tz: Some("+12"),
                    ..Meta::default()
                })
            ),
            "invalid time zone",
        ),
        (
            "bad time",
            format!(
                "{a} 1 1 1\n{}filename f\n\tx\n",
                meta(&Meta {
                    time: Some(-5),
                    ..Meta::default()
                })
            ),
            "invalid date",
        ),
        (
            "missing headers",
            format!("{a} 1 1 1\n\tx\n"),
            "entry without commit header",
        ),
        (
            "missing file name",
            format!("{a} 1 1 1\n{m}\tx\n"),
            "entry without file name",
        ),
        (
            "escaping file name",
            format!("{a} 1 1 1\n{m}filename ../x\n\tx\n"),
            "invalid file name",
        ),
        (
            "absolute file name",
            format!("{a} 1 1 1\n{m}filename /x\n\tx\n"),
            "invalid file name",
        ),
        (
            "bad previous",
            format!("{a} 1 1 1\n{m}previous nothex f\nfilename f\n\tx\n"),
            "invalid previous",
        ),
        (
            "previous without path",
            format!("{a} 1 1 1\n{m}previous {b} \nfilename f\n\tx\n"),
            "invalid previous",
        ),
        (
            "header after the first line",
            format!("{a} 1 1 2\n{m}filename f\n\ta\n{a} 2 2\nsummary x\n\tb\n"),
            "commit header after the first line of an entry",
        ),
        (
            "entry cut short by a new entry",
            format!("{a} 1 1 2\n{m}filename f\n\ta\n{b} 1 2 1\n"),
            "entry ended before its last line",
        ),
        (
            "non-consecutive final line",
            format!("{a} 1 1 2\n{m}filename f\n\ta\n{a} 2 5\n"),
            "line numbers are not consecutive",
        ),
        (
            "non-consecutive original line",
            format!("{a} 1 1 2\n{m}filename f\n\ta\n{a} 9 2\n"),
            "line numbers are not consecutive",
        ),
        (
            "continuation of another commit",
            format!("{a} 1 1 2\n{m}filename f\n\ta\n{b} 2 2\n"),
            "line header without an entry",
        ),
    ];
    assert_eq!(cases.len(), 22);
    for (name, text, reason) in cases {
        assert_eq!(failure(&text), reason, "{name}");
    }
}

#[test]
fn fails_when_the_output_ends_inside_an_entry() {
    let (a, m) = (a(), m());
    assert_eq!(
        failure(&format!("{a} 1 1 3\n{m}filename f\n\ta\n")),
        "output ends inside an entry"
    );
    assert_eq!(
        failure(&format!("{a} 1 1 1\n{m}")),
        "output ends inside an entry"
    );
}

#[test]
fn fails_when_the_output_ends_inside_a_line() {
    let one = one();
    assert_eq!(failure(&one[..one.len() - 1]), "output ends inside a line");
    assert_eq!(failure(&format!("{} 1", a())), "output ends inside a line");
}

#[test]
fn keeps_hunks_delivered_before_an_error_and_then_stops() {
    let mut p = BlamePorcelainParser::new();
    let before = p.push(format!("{}garbage\n", one()).as_bytes());
    assert_eq!(before.len(), 1);
    assert_eq!(p.error().map(AppError::code), Some(ErrorCode::ParseError));
    assert!(p.push(one().as_bytes()).is_empty());
    assert_eq!(p.end().unwrap_err().code(), ErrorCode::ParseError);
}

#[test]
fn latches_the_first_error() {
    let mut p = BlamePorcelainParser::new();
    p.push(b"bad\n");
    let first = p.error().cloned().unwrap();
    p.push(b"worse\n");
    assert_eq!(p.error(), Some(&first));
}

#[test]
fn records_the_line_number_and_a_bounded_excerpt() {
    let mut p = BlamePorcelainParser::new();
    p.push(format!("{}{}\n", one(), "x".repeat(500)).as_bytes());
    let e = p.error().unwrap();
    let details = e.details();
    assert_eq!(
        details.get("parser").and_then(DetailValue::as_str),
        Some("blame porcelain")
    );
    assert_eq!(
        details.get("record").and_then(DetailValue::as_i64),
        Some(13)
    );
    let near = details.get("near").and_then(DetailValue::as_str).unwrap();
    assert!(near.chars().count() < 100, "{near}");
}

#[test]
fn does_not_echo_more_than_the_excerpt_of_a_long_line() {
    assert_eq!(
        failure(&format!("{}\n", "x".repeat(10_000))),
        "malformed entry header"
    );
}

// --- misuse -----------------------------------------------------------------------------------

/// TS `rejects push after end, a second end and parseAll on a used parser`: `end` and
/// `parse_all` consume the parser, so the first two cannot be written; `parse_all` on a used
/// parser is `Internal`.
#[test]
fn rejects_parse_all_on_a_used_parser() {
    let mut q = BlamePorcelainParser::new();
    q.push(b"");
    assert_eq!(
        q.parse_all(one().as_bytes()).unwrap_err().code(),
        ErrorCode::Internal
    );
}

// --- large inputs -----------------------------------------------------------------------------

#[test]
fn parses_a_200k_line_file_in_many_small_hunks_quickly() {
    let base = first(&one());
    let list: Vec<BlameHunk> = (0..100_000u32)
        .map(|i| BlameHunk {
            final_start: 1 + 2 * i,
            orig_start: 1 + 2 * i,
            line_count: 2,
            lines: vec![format!("line {}", 2 * i), format!("line {}", 2 * i + 1)],
            ..base.clone()
        })
        .collect();
    let text = render_porcelain(&list);
    // TS also bounds the parse at 5 s; gating tests make no timing assertions (ADR-0003).
    let mut p = BlamePorcelainParser::new();
    let mut n = 0;
    let cuts: Vec<usize> = (0..2000).map(|i| i * 997).collect();
    for c in split_at(text.as_bytes(), &cuts) {
        n += p.push(c).len();
    }
    assert!(p.end().is_ok());
    assert_eq!(n, 100_000);
}

#[test]
fn handles_one_enormous_entry_without_quadratic_work() {
    let a = a();
    let lines: Vec<String> = (0..50_000).map(|i| format!("l{i}")).collect();
    let mut text = format!(
        "{a} 1 1 {}\n{}filename f\n\t{}\n",
        lines.len(),
        m(),
        lines[0]
    );
    for (i, l) in lines.iter().enumerate().skip(1) {
        write!(text, "{a} {} {}\n\t{l}\n", i + 1, i + 1).unwrap();
    }
    let r = BlamePorcelainParser::new()
        .parse_all(text.as_bytes())
        .unwrap();
    assert_eq!(r[0].lines.len(), 50_000);
}

#[test]
fn handles_a_very_long_single_line_split_across_chunks() {
    let long = "y".repeat(2_000_000);
    let bytes = format!("{} 1 1 1\n{}filename f\n\t{long}\n", a(), m()).into_bytes();
    let mut p = BlamePorcelainParser::new();
    let mut got = Vec::new();
    let cuts: Vec<usize> = (0..50).map(|i| i * 40_000 + 3).collect();
    for c in split_at(&bytes, &cuts) {
        got.extend(p.push(c));
    }
    assert!(p.end().is_ok());
    assert_eq!(got[0].lines[0].len(), 2_000_000);
}
