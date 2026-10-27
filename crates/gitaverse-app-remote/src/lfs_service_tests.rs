//! Port of the pure half of `remote/lfs-service.test.ts` ("LFS pattern editing (pure)"); the
//! service half is in `tests/proxy_lfs.rs`.

use proptest::prelude::*;

use super::*;

fn v(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn appends_missing_patterns_with_git_lfs_track_attributes() {
    assert_eq!(
        add_lfs_patterns("", &v(&["*.psd", "assets/**"])),
        LfsPatternsAdded {
            text: format!("*.psd {LFS_ATTRIBUTES}\nassets/** {LFS_ATTRIBUTES}\n"),
            added: v(&["*.psd", "assets/**"]),
        }
    );
}

#[test]
fn keeps_crlf_files_crlf_and_adds_a_missing_final_newline() {
    let r = add_lfs_patterns("*.txt text\r\n*.bin binary", &v(&["*.zip"]));
    assert_eq!(
        r.text,
        format!("*.txt text\r\n*.bin binary\r\n*.zip {LFS_ATTRIBUTES}\r\n")
    );
}

#[test]
fn skips_patterns_already_routed_through_lfs_and_duplicates_in_the_request() {
    let text = format!("*.psd {LFS_ATTRIBUTES}\n");
    assert_eq!(
        add_lfs_patterns(&text, &v(&["*.psd", "*.mp4", "*.mp4"])),
        LfsPatternsAdded {
            text: format!("{text}*.mp4 {LFS_ATTRIBUTES}\n"),
            added: v(&["*.mp4"]),
        }
    );
}

#[test]
fn adds_lfs_for_a_pattern_that_has_other_attributes_only() {
    let r = add_lfs_patterns("*.psd binary\n", &v(&["*.psd"]));
    assert_eq!(r.added, v(&["*.psd"]));
}

#[test]
fn removes_only_lfs_lines_of_the_given_patterns_byte_identical_elsewhere() {
    let text = format!("# comment\r\n*.psd {LFS_ATTRIBUTES}\r\n*.psd binary\n*.mp4 filter=lfs\n");
    assert_eq!(
        remove_lfs_patterns(&text, &v(&["*.psd", "*.nope"])),
        LfsPatternsRemoved {
            text: "# comment\r\n*.psd binary\n*.mp4 filter=lfs\n".to_owned(),
            removed: v(&["*.psd"]),
        }
    );
    assert_eq!(
        remove_lfs_patterns(&format!("*.a {LFS_ATTRIBUTES}"), &v(&["*.a"])).text,
        ""
    );
    assert_eq!(
        remove_lfs_patterns("", &v(&["*.a"])),
        LfsPatternsRemoved {
            text: String::new(),
            removed: Vec::new(),
        }
    );
}

#[test]
fn refuses_invalid_patterns() {
    let long = "x".repeat(1025);
    for p in [
        "",
        "#x",
        "!x",
        "\"x\"",
        "a b",
        "a\tb",
        "a\u{0}",
        long.as_str(),
    ] {
        assert!(!is_valid_lfs_pattern(p), "{p:?}");
    }
}

#[test]
fn accepts_valid_patterns() {
    let long = "x".repeat(1024);
    for p in [
        "*.psd",
        "assets/**/*.bin",
        "résumé.pdf",
        "图片/*.png",
        long.as_str(),
    ] {
        assert!(is_valid_lfs_pattern(p), "{p:?}");
    }
}

fn pattern() -> impl Strategy<Value = String> {
    "[A-Za-z0-9*./_é图-]{1,12}".prop_filter("a valid pattern", |p| is_valid_lfs_pattern(p))
}

fn line() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("# comment".to_owned()),
        Just("*.txt text".to_owned()),
        Just(String::new()),
        pattern().prop_map(|p| format!("{p} binary")),
    ]
}

proptest! {
    #[test]
    fn removing_what_was_added_restores_the_original_text(
        lines in proptest::collection::vec(line(), 0..=6),
        eol in prop_oneof![Just("\n"), Just("\r\n")],
        patterns in proptest::collection::hash_set(pattern(), 1..=5),
    ) {
        let patterns: Vec<String> = patterns.into_iter().collect();
        let text = if lines.is_empty() {
            String::new()
        } else {
            format!("{}{eol}", lines.join(eol))
        };
        let added = add_lfs_patterns(&text, &patterns);
        prop_assert_eq!(&added.added, &patterns);
        let removed = remove_lfs_patterns(&added.text, &patterns);
        prop_assert_eq!(&removed.text, &text);
        let mut got = removed.removed.clone();
        got.sort();
        let mut want = patterns.clone();
        want.sort();
        prop_assert_eq!(got, want);
    }
}
