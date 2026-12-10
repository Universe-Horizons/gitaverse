use super::*;

fn numbered(n: u32) -> String {
    (1..=n)
        .map(|i| format!("line {i}\n"))
        .collect::<Vec<_>>()
        .concat()
}

#[test]
fn the_cited_lines_come_with_three_lines_of_context() {
    let e = excerpt_of("src/a.ts", &numbered(20), 10, 2);
    assert_eq!(e.path, "src/a.ts");
    assert_eq!(e.first_line, 7);
    assert_eq!(e.cited_start, 10);
    assert_eq!(e.cited_lines, 2);
    assert_eq!(e.lines.first().map(String::as_str), Some("line 7"));
    assert_eq!(e.lines.last().map(String::as_str), Some("line 14"));
    assert_eq!(e.lines.len(), 8);
    assert!(!e.masked);
}

#[test]
fn the_context_stops_at_the_ends_of_the_file() {
    let e = excerpt_of("a.txt", &numbered(4), 1, 1);
    assert_eq!((e.first_line, e.cited_start, e.cited_lines), (1, 1, 1));
    assert_eq!(e.lines, ["line 1", "line 2", "line 3", "line 4"]);
    let e = excerpt_of("a.txt", &numbered(4), 4, 5);
    assert_eq!((e.first_line, e.cited_start, e.cited_lines), (1, 4, 1));
    assert_eq!(e.lines.len(), 4);
}

#[test]
fn a_range_past_the_end_is_clamped_to_the_file() {
    let e = excerpt_of("a.txt", &numbered(5), 40, 2);
    assert_eq!(e.cited_start, 5);
    assert_eq!(e.cited_lines, 1);
    assert_eq!(e.lines.last().map(String::as_str), Some("line 5"));
    let e = excerpt_of("a.txt", "", 3, 1);
    assert_eq!((e.first_line, e.cited_start, e.cited_lines), (1, 1, 0));
    assert_eq!(e.lines, Vec::<String>::new());
    let e = excerpt_of("a.txt", &numbered(3), 0, 0);
    assert_eq!((e.cited_start, e.cited_lines), (1, 1));
}

#[test]
fn long_lines_are_cut_at_400_characters_and_crlf_is_dropped() {
    let text = format!("{}\r\nshort\r\n", "é".repeat(1000));
    let e = excerpt_of("a.txt", &text, 1, 2);
    assert_eq!(
        e.lines.first().map(|l| l.chars().count()),
        Some(MAX_LINE_CHARS)
    );
    assert_eq!(e.lines.get(1).map(String::as_str), Some("short"));
}

#[test]
fn env_files_and_secret_paths_are_masked() {
    let text = "# comment\nexport API_TOKEN=placeholder-value\nPORT=placeholder-value\n";
    for path in [
        ".env",
        "services/api/.env.local",
        ".env.example",
        "deploy/.envrc",
        "conf/.npmrc",
    ] {
        let e = excerpt_of(path, text, 2, 1);
        assert!(e.masked, "{path}");
        assert!(
            e.lines.iter().all(|l| !l.contains("placeholder-value")),
            "{path}: {:?}",
            e.lines
        );
    }
    let e = excerpt_of(".env", text, 2, 2);
    assert_eq!(e.lines, ["", "API_TOKEN=", "PORT="]);
    assert!(!masks("src/env.ts"));
    let e = excerpt_of("src/env.ts", text, 2, 1);
    assert!(!e.masked);
    assert!(e.lines.iter().any(|l| l.contains("placeholder-value")));
}
