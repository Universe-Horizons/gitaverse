//! The `.expected.json` writer and the recorder's helpers (the recording itself runs real git:
//! `tests/golden_record_int.rs`).

use serde_json::json;

use super::ordered::{OrderedJson, arrange, expected_json_text};
use super::*;

#[test]
fn the_text_is_two_space_json_with_a_final_newline_like_json_stringify() {
    let value = json!({"b": [], "a": {}, "c": [1, {"x": null}], "d": "é\u{1}\"\\/"});
    let text = expected_json_text(&value, None).unwrap();
    assert_eq!(
        text,
        "{\n  \"b\": [],\n  \"a\": {},\n  \"c\": [\n    1,\n    {\n      \"x\": null\n    }\n  ],\n  \
         \"d\": \"é\\u0001\\\"\\\\/\"\n}\n"
    );
}

#[test]
fn keys_follow_the_template_and_new_keys_come_after_it_in_their_own_order() {
    let template = OrderedJson::parse(r#"{"zeta": 1, "alpha": {"y": 1, "x": 2}, "gone": 3}"#);
    let value = json!({"alpha": {"x": 1, "y": 2}, "zeta": 0, "new2": 1, "new1": 1});
    let text = expected_json_text(&value, template.as_ref()).unwrap();
    let keys: Vec<&str> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"')?.split_once('"').map(|(k, _)| k))
        .collect();
    assert_eq!(keys, vec!["zeta", "alpha", "y", "x", "new2", "new1"]);
}

#[test]
fn array_items_follow_the_template_item_at_their_index_or_the_last_one() {
    let template = OrderedJson::parse(r#"[{"b": 1, "a": 1}, {"a": 1, "b": 1}]"#).unwrap();
    let value = json!([{"a": 0, "b": 0}, {"a": 0, "b": 0}, {"a": 0, "b": 0}]);
    let OrderedJson::Array(items) = arrange(&value, Some(&template)) else {
        panic!("not an array");
    };
    let first_keys: Vec<Vec<&str>> = items
        .iter()
        .map(|i| match i {
            OrderedJson::Object(e) => e.iter().map(|(k, _)| k.as_str()).collect(),
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(
        first_keys,
        vec![vec!["b", "a"], vec!["a", "b"], vec!["a", "b"]]
    );
}

#[test]
fn integral_doubles_are_written_without_a_fraction() {
    assert_eq!(
        expected_json_text(&json!([3.0, 1.5, -0.0, 12]), None).unwrap(),
        "[\n  3,\n  1.5,\n  0,\n  12\n]\n"
    );
}

#[test]
fn ordered_json_keeps_document_order_and_the_last_duplicate_value() {
    let parsed = OrderedJson::parse(r#"{"b": true, "a": [null, 1.5, -2, "s"], "b": false}"#);
    assert_eq!(
        parsed,
        Some(OrderedJson::Object(vec![
            ("b".to_owned(), OrderedJson::Bool(false)),
            (
                "a".to_owned(),
                OrderedJson::Array(vec![
                    OrderedJson::Null,
                    OrderedJson::Number(serde_json::Number::from_f64(1.5).unwrap()),
                    OrderedJson::Number((-2).into()),
                    OrderedJson::String("s".to_owned()),
                ])
            ),
        ]))
    );
    assert_eq!(OrderedJson::parse("{"), None);
}

#[test]
fn re_writing_a_checked_in_expectation_with_itself_as_template_is_byte_identical() {
    let dir = gitaverse_git_fixtures::parsers_corpus::corpus_dir("status").join("git-2.43.0");
    let mut checked = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(".expected.json") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let template = OrderedJson::parse(&text);
        assert_eq!(
            expected_json_text(&value, template.as_ref()).unwrap(),
            text,
            "{}",
            path.display()
        );
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn the_key_order_template_falls_back_to_the_checked_in_case() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("status-empty.expected.json");
    let from_corpus = key_order_template(&dest, "status", "git-2.43.0", "status-empty");
    assert!(matches!(from_corpus, Some(OrderedJson::Object(_))));
    // A version without a folder of its own uses the newest folder that has the case.
    assert_eq!(
        key_order_template(&dest, "status", "git-9.9.9", "status-empty"),
        from_corpus
    );
    fs::write(&dest, "[1]").unwrap();
    assert_eq!(
        key_order_template(&dest, "status", "git-2.43.0", "status-empty"),
        OrderedJson::parse("[1]")
    );
    assert_eq!(
        key_order_template(dir.path(), "status", "git-2.43.0", "nope"),
        None
    );
}

#[test]
fn extra_inputs_are_named_after_their_key() {
    assert_eq!(input_file("case", "stdout"), "case.input");
    assert_eq!(input_file("case", "head"), "case.head.input");
}

#[test]
fn the_tests_part_runs_the_golden_test_targets_with_golden_record() {
    let cmd = tests_command(
        Path::new("/repo"),
        Some(Path::new("/opt/git/bin/git")),
        &["--".to_owned(), "--nocapture".to_owned()],
    );
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec![
            "test",
            "--workspace",
            "--exclude",
            "gitaverse-xtask",
            "--test",
            "*golden*",
            "--",
            "--nocapture"
        ]
    );
    let envs: Vec<(String, String)> = cmd
        .get_envs()
        .filter_map(|(k, v)| {
            Some((
                k.to_string_lossy().into_owned(),
                v?.to_string_lossy().into_owned(),
            ))
        })
        .collect();
    assert!(envs.contains(&("GOLDEN_RECORD".to_owned(), "1".to_owned())));
    assert!(envs.contains(&(
        "GITAVERSE_TEST_GIT".to_owned(),
        "/opt/git/bin/git".to_owned()
    )));
    assert_eq!(cmd.get_current_dir(), Some(Path::new("/repo")));
}

#[test]
fn only_takes_parsers_or_tests() {
    let mut args = Args::new(vec!["--only".to_owned(), "both".to_owned()]);
    let mut out = Vec::new();
    let err = command(&mut args, Path::new("/nonexistent"), &mut out).unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
}
