//! Unit tests of `plan`: splicing and appending keep every byte outside the markers.

use super::*;

const REGION: &str =
    "<!-- gitaverse:architecture:start -->\nnew\n<!-- gitaverse:architecture:end -->";

#[test]
fn a_region_is_replaced_between_its_markers() {
    let text = "# T\n\nbefore\n<!-- gitaverse:architecture:start -->\nold\n<!-- gitaverse:architecture:end -->\nafter\n";
    let out = splice(text, START_MARKER, END_MARKER, REGION, "README.md")
        .unwrap()
        .unwrap();
    assert_eq!(out, format!("# T\n\nbefore\n{REGION}\nafter\n"));
}

#[test]
fn a_crlf_file_keeps_its_line_ends() {
    let text = "a\r\n<!-- gitaverse:architecture:start -->\r\nold\r\n<!-- gitaverse:architecture:end -->\r\nb\r\n";
    let out = splice(text, START_MARKER, END_MARKER, REGION, "README.md")
        .unwrap()
        .unwrap();
    assert_eq!(
        out,
        format!("a\r\n{}\r\nb\r\n", REGION.replace('\n', "\r\n"))
    );
    assert_eq!(append("x\r\n", "r\ns"), "x\r\n\r\nr\r\ns\r\n");
}

#[test]
fn no_markers_is_none_and_unbalanced_markers_are_refused() {
    assert_eq!(
        splice("plain", START_MARKER, END_MARKER, REGION, "a.md").unwrap(),
        None
    );
    for text in [
        "<!-- gitaverse:architecture:start -->\n",
        "<!-- gitaverse:architecture:end -->\n",
        "<!-- gitaverse:architecture:end -->\n<!-- gitaverse:architecture:start -->\n",
        "<!-- gitaverse:architecture:start -->\n<!-- gitaverse:architecture:end -->\n<!-- gitaverse:architecture:start -->\n",
    ] {
        let err = splice(text, START_MARKER, END_MARKER, REGION, "docs/a.md").unwrap_err();
        assert_eq!(err.code(), ErrorCode::InvalidArgument, "{text:?}");
    }
}

#[test]
fn appending_leaves_one_blank_line() {
    assert_eq!(append("", "r"), "r\n");
    assert_eq!(append("a\n", "r"), "a\n\nr\n");
    assert_eq!(append("a", "r"), "a\n\nr\n");
}
