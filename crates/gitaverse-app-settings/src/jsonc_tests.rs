//! Port of `settings/jsonc.test.ts`.

use gitaverse_kernel::{ErrorCode, MessageParam};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;

fn parse(t: &str) -> Result<Value> {
    parse_jsonc(t, "test")
}

mod parse_jsonc_ {
    use super::*;

    #[test]
    fn accepts_plain_json() {
        assert_eq!(
            parse(r#"{"a":[1,2,{"b":null}]}"#).unwrap(),
            json!({"a": [1, 2, {"b": null}]})
        );
    }

    #[test]
    fn strips_line_and_block_comments() {
        let r = parse("// head\n{ /* inline */ \"a\": 1, // tail\n \"b\": /* x */ 2 }\n/* end */");
        assert_eq!(r.unwrap(), json!({"a": 1, "b": 2}));
    }

    #[test]
    fn keeps_comment_markers_inside_strings() {
        assert_eq!(
            parse(r#"{"url":"http://x/*y*/","c":"// not a comment"}"#).unwrap(),
            json!({"url": "http://x/*y*/", "c": "// not a comment"})
        );
    }

    #[test]
    fn handles_escaped_quotes_inside_strings() {
        assert_eq!(
            parse(r#"{"a":"he said \"//hi\" // x"} // c"#).unwrap(),
            json!({"a": "he said \"//hi\" // x"})
        );
    }

    #[test]
    fn accepts_trailing_commas_in_arrays_and_objects_also_before_comments() {
        assert_eq!(parse("[1,2,3,]").unwrap(), json!([1, 2, 3]));
        assert_eq!(parse("{\"a\":1,\n // c\n}").unwrap(), json!({"a": 1}));
        assert_eq!(
            parse(r#"[[1,],{"a":[],},]"#).unwrap(),
            json!([[1], {"a": []}])
        );
    }

    #[test]
    fn rejects_double_commas_and_leading_commas() {
        assert!(parse("[1,,2]").is_err());
        assert!(parse("[,1]").is_err());
        assert!(parse("{,}").is_err());
    }

    #[test]
    fn strips_a_bom_and_accepts_crlf() {
        assert_eq!(
            parse("\u{feff}{\r\n\"a\":1\r\n}\r\n").unwrap(),
            json!({"a": 1})
        );
    }

    #[test]
    fn reports_unterminated_comments_and_strings_without_echoing_content() {
        for text in [
            "{\"a\":1 /* x",
            "{\"a\":\"secret-token-123",
            "{\"a\":1} /* abc",
        ] {
            let e = parse(text).unwrap_err();
            assert_eq!(e.code(), ErrorCode::ParseError);
            let json = serde_json::to_string(&e).unwrap();
            assert!(!json.contains("secret-token-123"));
        }
    }

    #[test]
    fn reports_syntax_errors_with_an_offset_only() {
        let e = parse(r#"{"a": tru}"#).unwrap_err();
        let Some(MessageParam::Text(reason)) = e.message().param("reason") else {
            panic!("no reason");
        };
        assert!(reason.starts_with("syntax error"), "{reason}");
        assert!(reason.contains("offset"), "{reason}");
    }

    #[test]
    fn rejects_huge_inputs() {
        let text = format!("\"{}\"", "a".repeat(MAX_JSONC_LENGTH));
        assert!(parse(&text).is_err());
    }

    #[test]
    fn handles_unicode_content() {
        assert_eq!(
            parse("{\"名前\":\"値 \u{1F600}\"} // コメント").unwrap(),
            json!({"名前": "値 \u{1F600}"})
        );
    }

    #[test]
    fn empty_input_is_a_parse_error() {
        assert!(parse("").is_err());
        assert!(parse("// only a comment").is_err());
    }
}

mod strip_jsonc_ {
    use super::*;

    #[test]
    fn turns_a_block_comment_into_whitespace_so_tokens_stay_separate() {
        assert_eq!(strip_jsonc("[1/**/2]", "x").unwrap(), "[1 2]");
    }
}

fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        (-1.0e9f64..1.0e9).prop_map(Value::from),
        ".{0,12}".prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 48, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::btree_map(".{0,8}", inner, 0..6)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

mod properties {
    use super::*;

    proptest! {
        #[test]
        fn json_stringify_output_round_trips_with_or_without_pretty_printing(
            v in json_value(),
            pretty in any::<bool>(),
        ) {
            let text = if pretty {
                serde_json::to_string_pretty(&v).unwrap()
            } else {
                serde_json::to_string(&v).unwrap()
            };
            let expected: Value = serde_json::from_str(&text).unwrap();
            prop_assert_eq!(parse(&text).unwrap(), expected);
        }

        #[test]
        fn adding_comments_and_trailing_commas_never_changes_the_value(
            nums in prop::collection::vec(any::<i32>(), 0..20),
        ) {
            let body = nums.iter().map(|n| format!("/*x*/{n}")).collect::<Vec<_>>().join(",");
            let trailing = if nums.is_empty() { "" } else { "," };
            let text = format!("// c\n[{body}{trailing}] // end");
            prop_assert_eq!(parse(&text).unwrap(), json!(nums));
        }

        #[test]
        fn never_throws_on_arbitrary_text(text in ".{0,200}") {
            let _ = parse(&text);
        }
    }
}
