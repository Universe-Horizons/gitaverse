use super::*;

#[test]
fn lines_are_numbered_from_one_without_carriage_returns() {
    let lines: Vec<(u32, &str)> = numbered_lines("a\r\nb\n").collect();
    assert_eq!(lines, [(1, "a"), (2, "b"), (3, "")]);
}

#[test]
fn quoted_strings_in_both_styles_stay_on_their_line() {
    let text = "x(\"a:b\", 'c') \"esc\\\"aped\" \"open\n'd'";
    let found: Vec<&str> = quoted_strings(text).into_iter().map(|(_, s)| s).collect();
    assert_eq!(found, ["a:b", "c", "esc\\\"aped", "d"]);
    let (at, s) = quoted_strings("  'x'").into_iter().next().unwrap();
    assert_eq!((at, s), (3, "x"));
}

#[test]
fn ini_entries_keep_sections_and_continuations() {
    let text = "[metadata]\nname = shop\n\n[options]\n# comment\ninstall_requires =\n    flask>=2\n    celery\nzip_safe: false\n";
    let entries = ini_entries(text);
    assert_eq!(entries.len(), 3);
    assert_eq!(
        (entries[0].section, entries[0].key, entries[0].line),
        ("metadata", "name", 2)
    );
    assert_eq!(entries[0].values, [(2, "shop")]);
    assert_eq!(entries[1].key, "install_requires");
    assert_eq!(entries[1].values, [(7, "flask>=2"), (8, "celery")]);
    assert_eq!(
        (entries[2].section, entries[2].key, entries[2].values[0].1),
        ("options", "zip_safe", "false")
    );
}
