use super::*;

const PACKAGE: &str = "{\n  \"name\": \"@shop/api\",\n  \"scripts\": {\n    \"start\": \"node dist/server.js\"\n  },\n  \"dependencies\": {\n    \"express\": \"^4.19.0\",\n    \"we\\\"ird\": \"1\"\n  },\n  \"workspaces\": [\n    \"services/*\",\n    \"packages/*\"\n  ]\n}\n";

#[test]
fn every_key_path_has_its_lines() {
    let doc = parse(PACKAGE).unwrap();
    assert_eq!(doc.value["name"], "@shop/api");
    assert_eq!(doc.lines(&[]), Some((1, 14)));
    assert_eq!(doc.lines(&["name"]), Some((2, 2)));
    assert_eq!(doc.lines(&["scripts"]), Some((3, 5)));
    assert_eq!(doc.lines(&["scripts", "start"]), Some((4, 4)));
    assert_eq!(doc.lines(&["dependencies", "express"]), Some((7, 7)));
    assert_eq!(
        doc.lines(&["dependencies", "we\"ird"]),
        Some((8, 8)),
        "escaped keys are decoded"
    );
    assert_eq!(doc.lines(&["workspaces", "1"]), Some((12, 12)));
    assert_eq!(doc.lines(&["missing"]), None);
    assert_eq!(doc.lines_or_parent(&["scripts", "missing"]), (3, 5));
}

#[test]
fn a_byte_order_mark_is_ignored() {
    let doc = parse("\u{feff}{\"a\": 1}").unwrap();
    assert_eq!(doc.lines(&["a"]), Some((1, 1)));
}

#[test]
fn text_that_is_not_json_gives_an_error_with_its_line() {
    assert_eq!(
        parse("{\n  \"a\": 1,\n  oops\n}").err().map(|e| e.line),
        Some(3)
    );
}
