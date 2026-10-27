//! Port of `settings/command-template.test.ts`.

use gitaverse_kernel::{ErrorCode, MessageParam};
use proptest::prelude::*;

use super::*;

fn parsed(t: &str) -> ParsedTemplate {
    parse_command_template(t).unwrap()
}

fn build(template: &str, ctx: LaunchContext) -> Result<LaunchCommand> {
    LaunchCommandBuilder::new()
        .template(template)
        .context(ctx)
        .build()
}

fn file(f: &str) -> LaunchContext {
    LaunchContext {
        file: Some(f.into()),
        ..LaunchContext::default()
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

mod parse_command_template_ {
    use super::*;

    #[test]
    fn splits_on_whitespace_and_honours_quotes() {
        assert_eq!(
            parsed("code --wait --diff \"{local}\" '{remote}'"),
            ParsedTemplate {
                executable: "code".into(),
                args: s(&["--wait", "--diff", "{local}", "{remote}"]),
            }
        );
    }

    #[test]
    fn keeps_spaces_inside_quotes_and_joins_adjacent_quoted_parts() {
        assert_eq!(parsed("tool \"a b\"c d").args, s(&["a bc", "d"]));
        assert_eq!(parsed("tool \"\"").args, s(&[""]));
    }

    #[test]
    fn supports_quoted_executables_with_spaces() {
        assert_eq!(
            parsed("\"C:\\Program Files\\App\\app.exe\" \"{file}\""),
            ParsedTemplate {
                executable: "C:\\Program Files\\App\\app.exe".into(),
                args: s(&["{file}"]),
            }
        );
    }

    #[test]
    fn handles_escapes_only_for_quote_and_backslash_inside_double_quotes() {
        assert_eq!(
            parsed("t \"a\\\"b\" \"c\\\\d\" \"e\\fg\"").args,
            s(&["a\"b", "c\\d", "e\\fg"])
        );
    }

    #[test]
    fn treats_tabs_and_newlines_as_separators() {
        assert_eq!(parsed("t\ta\nb\r\nc").args, s(&["a", "b", "c"]));
    }

    #[test]
    fn allows_several_placeholders_and_literal_text_in_one_argument() {
        assert_eq!(
            parsed("t --goto={file}:{line}").args,
            s(&["--goto={file}:{line}"])
        );
    }

    #[test]
    fn rejects() {
        for (name, t) in [
            ("empty", ""),
            ("blank", "   "),
            ("unterminated quote", "t \"abc"),
            ("unterminated single quote", "t 'abc"),
            ("placeholder in program", "{file} --x"),
            ("partial placeholder in program", "my{repo}tool x"),
            ("unknown placeholder", "t {nope}"),
            ("stray brace", "t {file"),
            ("stray closing brace", "t file}"),
            ("control character", "t a\u{0}b"),
            ("escape character", "t \u{1b}[31m"),
            ("empty program", "\"\" x"),
        ] {
            let e = parse_command_template(t).unwrap_err();
            assert_eq!(e.code(), ErrorCode::InvalidArgument, "{name}");
        }
    }

    #[test]
    fn rejects_oversized_templates_and_too_many_arguments() {
        assert!(parse_command_template(&format!("t {}", "a".repeat(MAX_TEMPLATE_LENGTH))).is_err());
        assert!(
            parse_command_template(&format!("t {}", vec!["a"; MAX_TEMPLATE_ARGS + 1].join(" ")))
                .is_err()
        );
        assert!(
            parse_command_template(&format!("t {}", vec!["a"; MAX_TEMPLATE_ARGS].join(" ")))
                .is_ok()
        );
    }

    #[test]
    fn knows_exactly_the_documented_placeholders() {
        let names: Vec<&str> = TEMPLATE_PLACEHOLDERS.iter().map(|p| p.as_str()).collect();
        assert_eq!(
            names,
            ["file", "repo", "line", "local", "remote", "base", "merged"]
        );
        for p in TEMPLATE_PLACEHOLDERS {
            assert!(parse_command_template(&format!("t {{{}}}", p.as_str())).is_ok());
        }
    }
}

mod launch_command_builder {
    use super::*;

    #[test]
    fn substitutes_values_as_single_arguments_spaces_and_quotes_included() {
        let r = build(
            "editor \"{file}\" --line {line}",
            LaunchContext {
                line: Some(7),
                ..file("/tmp/my \"odd\" dir/a b.txt")
            },
        );
        assert_eq!(
            r.unwrap(),
            LaunchCommand {
                executable: "editor".into(),
                args: s(&["/tmp/my \"odd\" dir/a b.txt", "--line", "7"]),
                cwd: None,
            }
        );
    }

    #[test]
    fn uses_the_repo_as_working_directory() {
        let r = build(
            "open \"{repo}\"",
            LaunchContext {
                repo: Some("/work/repo".into()),
                ..LaunchContext::default()
            },
        );
        assert_eq!(r.unwrap().cwd.as_deref(), Some("/work/repo"));
    }

    #[test]
    fn line_defaults_to_1() {
        assert_eq!(
            build("e +{line}", LaunchContext::default()).unwrap().args,
            s(&["+1"])
        );
    }

    #[test]
    fn rejects_line() {
        // TS also rejected 1.5 and NaN: `line` is an integer in Rust, so those cannot be
        // expressed (PARITY.md, type-level).
        for line in [0, -1, 1_000_000_000] {
            let ctx = LaunchContext {
                line: Some(line),
                ..LaunchContext::default()
            };
            assert!(build("e {line}", ctx).is_err(), "{line}");
        }
    }

    #[test]
    fn requires_the_values_the_template_uses() {
        let e = build(
            "diff \"{local}\" \"{remote}\"",
            LaunchContext {
                local: Some("/a".into()),
                ..LaunchContext::default()
            },
        )
        .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(
            e.message().param("name"),
            Some(&MessageParam::Text("remote".into()))
        );
    }

    #[test]
    fn does_not_require_values_it_does_not_use() {
        let ctx = LaunchContext {
            base: Some("/b".into()),
            ..file("/a")
        };
        assert!(build("x \"{file}\"", ctx).is_ok());
    }

    #[test]
    fn refuses_a_whole_argument_value_that_starts_with_a_dash_option_injection() {
        assert!(build("x {file}", file("--output=/etc/passwd")).is_err());
        assert!(build("x \"{file}\"", file("-rf")).is_err());
    }

    #[test]
    fn refuses_a_leading_value_that_starts_with_a_dash_even_inside_a_larger_argument() {
        let with_line = |f: &str, line: i64| LaunchContext {
            line: Some(line),
            ..file(f)
        };
        assert!(
            build(
                "code --goto \"{file}:{line}\"",
                with_line("--inspect=0.0.0.0", 3)
            )
            .is_err()
        );
        assert!(build("subl {file}:{line}", with_line("-n", 1)).is_err());
        let fine = build("subl \"{file}:{line}\"", with_line("/a/-b", 2)).unwrap();
        assert_eq!(fine.args, s(&["/a/-b:2"]));
    }

    #[test]
    fn a_dash_inside_a_larger_argument_is_fine() {
        assert!(build("x --file={file}", file("-weird")).is_ok());
    }

    #[test]
    fn refuses_unsafe_path_value() {
        for f in ["", "a\u{0}b", "a\nb", "a\rb"] {
            assert!(build("x \"{file}\"", file(f)).is_err(), "{f:?}");
        }
    }

    #[test]
    fn never_re_expands_placeholders_contained_in_values() {
        let ctx = LaunchContext {
            repo: Some("/r".into()),
            ..file("/a/{repo}")
        };
        assert_eq!(
            build("x {file} {repo}", ctx).unwrap().args,
            s(&["/a/{repo}", "/r"])
        );
    }

    #[test]
    fn fails_on_a_bad_template_and_when_none_was_set() {
        assert!(build("\"oops", LaunchContext::default()).is_err());
        assert!(LaunchCommandBuilder::new().build().is_err());
    }

    #[test]
    fn a_valid_template_after_an_invalid_one_recovers() {
        let b = LaunchCommandBuilder::new()
            .template("\"oops")
            .template("x a");
        assert!(b.build().is_ok());
    }

    #[test]
    fn accepts_a_pre_parsed_template_and_lists_used_placeholders() {
        let b = LaunchCommandBuilder::new().parsed(ParsedTemplate {
            executable: "/bin/x".into(),
            args: s(&["{file}:{line}", "{repo}"]),
        });
        let mut used = b.used_placeholders();
        used.sort_by_key(|p| p.as_str());
        assert_eq!(
            used,
            [
                TemplatePlaceholder::File,
                TemplatePlaceholder::Line,
                TemplatePlaceholder::Repo
            ]
        );
        let ctx = LaunchContext {
            repo: Some("/r".into()),
            ..file("/f")
        };
        assert_eq!(
            b.context(ctx).build().unwrap(),
            LaunchCommand {
                executable: "/bin/x".into(),
                args: s(&["/f:1", "/r"]),
                cwd: Some("/r".into()),
            }
        );
    }

    #[test]
    fn the_executable_is_never_taken_from_a_context_value() {
        assert_eq!(
            build("prog {file}", file("/bin/sh")).unwrap().executable,
            "prog"
        );
    }
}

fn shellish() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "; rm -rf /",
        "$(id)",
        "`id`",
        "| cat",
        "&& x",
        "\"; x; \"",
        "' x '",
        "\\",
        "*",
        "{file}",
        "{repo}",
        "\u{0}x",
    ])
    .prop_map(|s| format!("/p/{s}"))
}

fn value() -> impl Strategy<Value = String> {
    prop_oneof![".{0,40}".prop_map(|s| format!("/base {s}")), shellish()]
}

mod injection_properties {
    use super::*;

    proptest! {
        #[test]
        fn each_substituted_value_becomes_exactly_one_argument_unchanged(
            values in prop::collection::vec(value(), 1..=4),
        ) {
            let pick = |i: usize, d: &str| values.get(i).cloned().unwrap_or_else(|| d.to_owned());
            let ctx = LaunchContext {
                local: Some(pick(0, "/x")),
                remote: Some(pick(1, "/y")),
                base: Some(pick(2, "/z")),
                merged: Some(pick(3, "/w")),
                ..LaunchContext::default()
            };
            let strings = [&ctx.local, &ctx.remote, &ctx.base, &ctx.merged]
                .map(|v| v.clone().unwrap_or_default());
            let r = build("tool \"{local}\" \"{remote}\" \"{base}\" \"{merged}\"", ctx);
            if strings.iter().any(|v| v.contains(['\0', '\r', '\n'])) {
                prop_assert!(r.is_err());
            } else {
                prop_assert_eq!(r.unwrap().args, strings.to_vec());
            }
        }

        #[test]
        fn parse_then_build_never_throws_on_arbitrary_templates(t in ".{0,120}") {
            let ctx = LaunchContext {
                file: Some("/f".into()),
                repo: Some("/r".into()),
                line: None,
                local: Some("/l".into()),
                remote: Some("/m".into()),
                base: Some("/b".into()),
                merged: Some("/g".into()),
            };
            let _ = build(&t, ctx);
        }
    }
}
