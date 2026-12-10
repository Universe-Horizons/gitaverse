use proptest::prelude::*;

use super::*;

fn strings(text: &str, lang: Lang) -> Vec<String> {
    let l = lex(text, lang);
    l.strings
        .iter()
        .map(|&(a, b)| text.get(a..b).unwrap_or("").to_owned())
        .collect()
}

#[test]
fn js_comments_are_blanked_and_strings_recorded() {
    let text =
        "import a from 'pkg'; // import b from 'gone'\n/* 'not a string' */ const s = \"x\";\n";
    let l = lex(text, Lang::Js);
    assert!(!l.no_comments.contains("gone"));
    assert!(!l.no_comments.contains("not a string"));
    assert!(l.no_comments.contains("'pkg'"));
    assert!(l.code.contains("import a from '   '"));
    assert_eq!(strings(text, Lang::Js), ["pkg", "x"]);
}

#[test]
fn js_template_expressions_stay_code() {
    let text = "const u = `https://api.x.io/${process.env.HOST_NAME}/v1`;";
    let l = lex(text, Lang::Js);
    assert!(l.code.contains("process.env.HOST_NAME"));
    assert_eq!(strings(text, Lang::Js), ["https://api.x.io/", "/v1"]);
    let nested = "f(`a${ {b: `c${d}`} }e`); g('h');";
    assert_eq!(strings(nested, Lang::Js), ["a", "c", "", "e", "h"]);
}

#[test]
fn js_regular_expressions_are_not_comments_or_strings() {
    let text = "const re = /\\/\\/ 'x' [/]/g; const n = a / b; // c\nconst s = 'y';";
    let l = lex(text, Lang::Js);
    assert_eq!(strings(text, Lang::Js), ["y"]);
    assert!(l.code.contains("a / b"));
    assert!(!l.code.contains("'x'"));
    let division = "const half = total / 2; const t = 'z'; const q = x / y;";
    assert_eq!(strings(division, Lang::Js), ["z"]);
}

#[test]
fn rust_strings_comments_and_characters() {
    let text = "let a = \"s1\"; /* outer /* inner */ still */ let b = r#\"raw \"q\" \"#;\n\
                let c = b\"bytes\"; let d = '{'; fn f<'a>(x: &'a str) {} // line\n";
    let l = lex(text, Lang::Rust);
    assert_eq!(strings(text, Lang::Rust), ["s1", "raw \"q\" ", "bytes"]);
    assert!(!l.no_comments.contains("still"));
    assert!(
        !l.code.contains("'{'"),
        "a character's contents are blanked"
    );
    assert!(l.code.contains("fn f<'a>(x: &'a str) {}"), "lifetimes stay");
    assert!(!l.no_comments.contains("line"));
}

#[test]
fn is_code_tells_code_from_literals() {
    let text = "x = \"y\";";
    let l = lex(text, Lang::Js);
    assert!(l.is_code(0));
    assert!(!l.is_code(5));
    assert!(!l.is_code(100));
}

proptest! {
    #[test]
    fn masking_keeps_lengths_and_line_breaks(text in any::<String>(), rust in any::<bool>()) {
        let lang = if rust { Lang::Rust } else { Lang::Js };
        let l = lex(&text, lang);
        for masked in [&l.no_comments, &l.code] {
            prop_assert_eq!(masked.len(), text.len());
            let breaks = |s: &str| s.match_indices('\n').map(|(i, _)| i).collect::<Vec<_>>();
            prop_assert_eq!(breaks(masked), breaks(&text));
        }
        for &(a, b) in &l.strings {
            prop_assert!(a <= b && b <= text.len());
            prop_assert!(text.get(a..b).is_some());
        }
    }
}

#[test]
fn python_comments_and_docstrings_are_blanked() {
    let text = "\"\"\"Module doc with 'quotes'.\"\"\"\nimport os  # import stripe\nx = f\"a{b}\" + rb'c' + '''multi\nline'''\ndef f():\n    'doc'\n    return \"s\"\n";
    let l = lex(text, Lang::Python);
    assert!(!l.no_comments.contains("Module doc"));
    assert!(!l.no_comments.contains("import stripe"));
    assert!(!l.no_comments.contains("'doc'"));
    assert_eq!(
        strings(text, Lang::Python),
        ["a{b}", "c", "multi\nline", "s"]
    );
    // A string inside brackets or after code is no docstring.
    assert_eq!(strings("call(\n    \"x\"\n)\n", Lang::Python), ["x"]);
    assert_eq!(strings("y = \\\n    \"z\"\n", Lang::Python), ["z"]);
}

#[test]
fn go_raw_strings_and_runes_are_masked() {
    let text = "s := `raw \"q\" // no comment`\nr := '\"'\n/* block */ t := \"x\" // line\n";
    let l = lex(text, Lang::Go);
    assert_eq!(strings(text, Lang::Go), ["raw \"q\" // no comment", "x"]);
    assert!(!l.no_comments.contains("block"));
    assert!(!l.no_comments.contains("line\n") || !l.no_comments.contains("// line"));
    assert!(l.code.contains("r := ' '"));
}

#[test]
fn java_text_blocks_kotlin_raw_strings_and_nested_comments() {
    let java = "String t = \"\"\"\n  a \\\"\"\" b\n  \"\"\";\nchar c = '\"';\n";
    assert_eq!(strings(java, Lang::Java), ["\n  a \\\"\"\" b\n  "]);
    let kotlin = "/* outer /* inner */ still */ val s = \"\"\"raw \"q\" \\\"\"\"\nval t = \"x\"\n";
    let l = lex(kotlin, Lang::Kotlin);
    assert!(!l.no_comments.contains("still"));
    assert_eq!(strings(kotlin, Lang::Kotlin), ["raw \"q\" \\", "x"]);
}

#[test]
fn csharp_verbatim_interpolated_and_raw_strings() {
    let text = "var a = @\"C:\\dir\\\"\"q\"\"\";\nvar b = $\"{x} y\";\nvar c = $@\"{z}\";\nvar d = \"\"\"\n  raw \"\" text\n  \"\"\";\nvar e = \"\";\n";
    assert_eq!(
        strings(text, Lang::CSharp),
        [
            "C:\\dir\\\"\"q\"\"",
            "{x} y",
            "{z}",
            "\n  raw \"\" text\n  ",
            ""
        ]
    );
}
