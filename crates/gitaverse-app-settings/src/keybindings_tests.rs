//! Port of `settings/keybindings.test.ts`.

use gitaverse_kernel::{ErrorCode, MessageParam};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;

fn chord_on(c: &str, p: Platform) -> String {
    match normalise_chord(c, p) {
        Ok(v) => v,
        Err(e) => format!("ERR:{}", reason_of(&e, "")),
    }
}

fn chord(c: &str) -> String {
    chord_on(c, Platform::Linux)
}

fn kb(key: &str, command: &str, when: Option<&str>) -> Keybinding {
    Keybinding {
        key: key.into(),
        command: command.into(),
        when: when.map(Into::into),
        args: None,
    }
}

mod normalise_chord_ {
    use super::*;

    #[test]
    fn orders_modifiers_ctrl_alt_shift_meta_and_lowercases_the_key() {
        assert_eq!(chord("Shift+Ctrl+P"), "ctrl+shift+p");
        assert_eq!(chord("meta+alt+shift+ctrl+X"), "ctrl+alt+shift+meta+x");
    }

    #[test]
    fn resolves_aliases() {
        assert_eq!(chord("Control+Option+Esc"), "ctrl+alt+escape");
        assert_eq!(chord("cmd+Return"), "meta+enter");
        assert_eq!(chord("super+pgup"), "meta+pageup");
        assert_eq!(chord("ctrl+ArrowLeft"), "ctrl+left");
    }

    #[test]
    fn maps_mod_to_ctrl_or_meta_by_platform() {
        assert_eq!(chord_on("mod+s", Platform::Linux), "ctrl+s");
        assert_eq!(chord_on("mod+s", Platform::Win32), "ctrl+s");
        assert_eq!(chord_on("mod+s", Platform::Darwin), "meta+s");
    }

    #[test]
    fn collapses_duplicate_modifiers() {
        assert_eq!(chord("ctrl+ctrl+a"), "ctrl+a");
        assert_eq!(chord("mod+ctrl+a"), "ctrl+a");
    }

    #[test]
    fn supports_the_plus_key_and_punctuation() {
        assert_eq!(chord("ctrl++"), "ctrl++");
        assert_eq!(chord("ctrl+plus"), "ctrl++");
        assert_eq!(chord("+"), "+");
        assert_eq!(chord("mod+,"), "ctrl+,");
        assert_eq!(chord("ctrl+\\"), "ctrl+\\");
    }

    #[test]
    fn supports_function_keys_1_to_24_only() {
        assert_eq!(chord("F5"), "f5");
        assert_eq!(chord("ctrl+f24"), "ctrl+f24");
        assert!(chord("f25").starts_with("ERR"));
        assert!(chord("f0").starts_with("ERR"));
    }

    #[test]
    fn accepts_a_single_unicode_character_key() {
        assert_eq!(chord("alt+é"), "alt+é");
        assert_eq!(chord("ctrl+\u{1F600}"), "ctrl+\u{1F600}");
    }

    #[test]
    fn rejects() {
        for c in [
            "",
            "   ",
            "ctrl",
            "ctrl+",
            "foo+a",
            "ctrl+shift",
            "ctrl+nokey",
            "a b",
        ] {
            assert!(chord(c).starts_with("ERR"), "{c:?}");
        }
    }

    #[test]
    fn does_not_echo_a_long_invalid_key() {
        let e = normalise_chord(&format!("ctrl+{}", "x".repeat(500)), Platform::Linux).unwrap_err();
        assert!(serde_json::to_string(&e).unwrap().len() < 400);
    }
}

mod normalise_chord_sequence_ {
    use super::*;

    #[test]
    fn normalises_each_chord_of_a_sequence() {
        assert_eq!(
            normalise_chord_sequence("Ctrl+K   Ctrl+C", Platform::Linux).unwrap(),
            "ctrl+k ctrl+c"
        );
    }

    #[test]
    fn limits_the_length() {
        let ok = ["a"; MAX_CHORDS].join(" ");
        assert!(normalise_chord_sequence(&ok, Platform::Linux).is_ok());
        assert!(normalise_chord_sequence(&format!("{ok} a"), Platform::Linux).is_err());
        assert!(normalise_chord_sequence("  ", Platform::Linux).is_err());
    }

    #[test]
    fn reports_a_bad_chord_inside_a_sequence() {
        assert!(normalise_chord_sequence("ctrl+k bogus+x", Platform::Linux).is_err());
    }
}

mod defaults {
    use super::*;

    #[test]
    fn are_valid_and_conflict_free_on_every_platform() {
        for platform in [Platform::Linux, Platform::Darwin, Platform::Win32] {
            let r = resolve_keybindings(&default_keybindings(), &[], platform);
            assert!(r.issues.is_empty());
            assert!(r.conflicts.is_empty(), "{platform:?}: {:?}", r.conflicts);
            assert_eq!(r.bindings.len(), default_keybindings().len());
        }
    }

    #[test]
    fn cover_the_staging_committing_panel_and_tab_shortcuts() {
        let defaults = default_keybindings();
        let commands: HashSet<&str> = defaults.iter().map(|b| b.command.as_str()).collect();
        for c in [
            "stage.all",
            "unstage.all",
            "commit.commit",
            "palette.open",
            "tab.new",
            "tab.close",
            "terminal.toggle",
        ] {
            assert!(commands.contains(c), "{c}");
        }
        assert!(defaults.len() >= 35);
    }

    #[test]
    fn use_alt_t_and_alt_o_for_the_external_terminal_and_file_manager_f137() {
        let defaults = default_keybindings();
        let find = |k: &str| {
            defaults
                .iter()
                .find(|b| b.key == k)
                .map(|b| b.command.clone())
        };
        assert_eq!(find("alt+t").as_deref(), Some("files.open-terminal"));
        assert_eq!(find("alt+o").as_deref(), Some("files.open-file-manager"));
    }
}

mod resolve_keybindings_ {
    use super::*;

    fn defaults() -> Vec<Keybinding> {
        vec![
            kb("ctrl+s", "a.save", None),
            kb("ctrl+o", "a.open", None),
            kb("ctrl+p", "a.palette", Some("focus")),
        ]
    }

    fn summary(r: &KeybindingResolution) -> Vec<String> {
        r.bindings
            .iter()
            .map(|b| {
                let source = match b.source {
                    KeybindingSource::Default => "default",
                    KeybindingSource::User => "user",
                };
                format!("{}:{}:{source}", b.chord, b.command)
            })
            .collect()
    }

    fn commands(list: &[ResolvedKeybinding]) -> Vec<&str> {
        list.iter().map(|b| b.command.as_str()).collect()
    }

    #[test]
    fn user_bindings_replace_default_bindings_for_the_same_chord_and_when() {
        let r = resolve_keybindings(
            &defaults(),
            &[json!({"key": "Ctrl+S", "command": "b.save"})],
            Platform::Linux,
        );
        assert_eq!(
            summary(&r),
            [
                "ctrl+o:a.open:default",
                "ctrl+p:a.palette:default",
                "ctrl+s:b.save:user"
            ]
        );
        assert_eq!(commands(&r.overridden), ["a.save"]);
        assert!(r.conflicts.is_empty());
    }

    #[test]
    fn a_different_when_does_not_override() {
        let r = resolve_keybindings(
            &defaults(),
            &[json!({"key": "ctrl+p", "command": "b.p", "when": "other"})],
            Platform::Linux,
        );
        assert_eq!(r.bindings.len(), 4);
        assert!(r.overridden.is_empty());
    }

    #[test]
    fn minus_command_removes_the_default_binding_of_that_command_and_chord() {
        let r = resolve_keybindings(
            &defaults(),
            &[json!({"key": "ctrl+s", "command": "-a.save"})],
            Platform::Linux,
        );
        assert_eq!(commands(&r.bindings), ["a.open", "a.palette"]);
        assert_eq!(commands(&r.overridden), ["a.save"]);
    }

    #[test]
    fn minus_command_with_another_chord_removes_nothing() {
        let r = resolve_keybindings(
            &defaults(),
            &[json!({"key": "ctrl+q", "command": "-a.save"})],
            Platform::Linux,
        );
        assert_eq!(r.bindings.len(), 3);
    }

    #[test]
    fn minus_command_can_remove_an_earlier_user_binding() {
        let r = resolve_keybindings(
            &[],
            &[
                json!({"key": "ctrl+k", "command": "x.y"}),
                json!({"key": "ctrl+k", "command": "-x.y"}),
            ],
            Platform::Linux,
        );
        assert!(r.bindings.is_empty());
        assert!(r.overridden.is_empty());
    }

    #[test]
    fn reports_invalid_entries_and_keeps_the_valid_ones() {
        let r = resolve_keybindings(
            &defaults(),
            &[
                json!({"key": "ctrl+t", "command": "ok.cmd"}),
                json!({"key": "ctrl+", "command": "bad.chord"}),
                json!({"key": "ctrl+u"}),
                json!("nonsense"),
                json!({"key": "ctrl+w", "command": "-"}),
                json!({"key": "ctrl+y", "command": "x", "extra": 1}),
            ],
            Platform::Linux,
        );
        let indices: Vec<usize> = r.issues.iter().map(|i| i.index).collect();
        assert_eq!(indices, [1, 2, 3, 4, 5]);
        assert!(r.bindings.iter().any(|b| b.command == "ok.cmd"));
    }

    #[test]
    fn detects_duplicate_chords_between_user_entries() {
        let r = resolve_keybindings(
            &[],
            &[
                json!({"key": "ctrl+k", "command": "a"}),
                json!({"key": "ctrl+k", "command": "b"}),
                json!({"key": "ctrl+k", "command": "b"}),
            ],
            Platform::Linux,
        );
        assert_eq!(
            r.conflicts,
            [KeybindingConflict {
                chord: "ctrl+k".into(),
                when: None,
                kind: KeybindingConflictKind::Duplicate,
                commands: vec!["a".into(), "b".into()],
                with: None,
            }]
        );
    }

    #[test]
    fn does_not_report_the_same_command_twice_for_a_chord_as_a_conflict() {
        let r = resolve_keybindings(
            &[],
            &[
                json!({"key": "ctrl+k", "command": "a"}),
                json!({"key": "ctrl+k", "command": "a"}),
            ],
            Platform::Linux,
        );
        assert!(r.conflicts.is_empty());
    }

    #[test]
    fn different_when_clauses_do_not_conflict_equal_ones_after_trimming_do() {
        let user = [
            json!({"key": "ctrl+k", "command": "a", "when": "x  &&  y"}),
            json!({"key": "ctrl+k", "command": "b", "when": " x && y "}),
            json!({"key": "ctrl+k", "command": "c", "when": "z"}),
        ];
        let r = resolve_keybindings(&[], &user, Platform::Linux);
        assert_eq!(
            r.conflicts,
            [KeybindingConflict {
                chord: "ctrl+k".into(),
                when: Some("x && y".into()),
                kind: KeybindingConflictKind::Duplicate,
                commands: vec!["a".into(), "b".into()],
                with: None,
            }]
        );
    }

    #[test]
    fn detects_prefix_conflicts_between_sequences() {
        let r = resolve_keybindings(
            &[],
            &[
                json!({"key": "ctrl+k", "command": "short"}),
                json!({"key": "ctrl+k ctrl+c", "command": "long"}),
            ],
            Platform::Linux,
        );
        assert_eq!(
            r.conflicts,
            [KeybindingConflict {
                chord: "ctrl+k".into(),
                when: None,
                kind: KeybindingConflictKind::Prefix,
                commands: vec!["short".into(), "long".into()],
                with: Some("ctrl+k ctrl+c".into()),
            }]
        );
    }

    #[test]
    fn allows_several_sequences_sharing_a_prefix_that_is_not_bound_itself() {
        let r = resolve_keybindings(
            &[],
            &[
                json!({"key": "ctrl+k ctrl+c", "command": "a"}),
                json!({"key": "ctrl+k ctrl+u", "command": "b"}),
            ],
            Platform::Linux,
        );
        assert!(r.conflicts.is_empty());
    }

    #[test]
    fn resolves_mod_per_platform_for_defaults_and_user_entries_alike() {
        let r = resolve_keybindings(
            &[kb("mod+s", "a", None)],
            &[json!({"key": "mod+q", "command": "b"})],
            Platform::Darwin,
        );
        let chords: Vec<&str> = r.bindings.iter().map(|b| b.chord.as_str()).collect();
        assert_eq!(chords, ["meta+s", "meta+q"]);
    }

    #[test]
    fn keeps_args() {
        let r = resolve_keybindings(
            &[],
            &[json!({"key": "ctrl+k", "command": "a", "args": {"n": 1}})],
            Platform::Linux,
        );
        assert_eq!(r.bindings[0].args, Some(json!({"n": 1})));
    }

    #[test]
    fn a_default_shadowed_by_minus_and_re_added_by_the_user_is_not_a_conflict() {
        let r = resolve_keybindings(
            &defaults(),
            &[
                json!({"key": "ctrl+s", "command": "-a.save"}),
                json!({"key": "ctrl+s", "command": "my.save"}),
            ],
            Platform::Linux,
        );
        assert!(r.conflicts.is_empty());
        let on_s: Vec<&str> = r
            .bindings
            .iter()
            .filter(|b| b.chord == "ctrl+s")
            .map(|b| b.command.as_str())
            .collect();
        assert_eq!(on_s, ["my.save"]);
    }
}

mod validate_user_keybindings_ {
    use super::*;

    #[test]
    fn accepts_valid_entries_including_removals() {
        let r = validate_user_keybindings(
            &[
                json!({"key": "ctrl+k", "command": "x"}),
                json!({"key": "ctrl+s", "command": "-y"}),
            ],
            Platform::Linux,
        );
        assert_eq!(r.unwrap().len(), 2);
    }

    #[test]
    fn rejects_the_first_bad_entry_with_its_index() {
        let e = validate_user_keybindings(
            &[
                json!({"key": "ctrl+k", "command": "x"}),
                json!({"key": "nope+", "command": "y"}),
            ],
            Platform::Linux,
        )
        .unwrap_err();
        assert_eq!(e.message().param("index"), Some(&MessageParam::Number(1)));
        let e2 = validate_user_keybindings(&[json!(42)], Platform::Linux).unwrap_err();
        assert_eq!(e2.code(), ErrorCode::InvalidArgument);
    }

    #[test]
    fn accepts_a_removal_with_an_unparsable_chord_it_then_matches_by_command() {
        assert!(
            validate_user_keybindings(&[json!({"key": "bogus", "command": "-x"})], Platform::Linux)
                .is_ok()
        );
    }
}

mod detect_keybinding_conflicts_ {
    use super::*;

    fn b(chord: &str, command: &str, when: Option<&str>) -> ResolvedKeybinding {
        ResolvedKeybinding {
            chord: chord.into(),
            command: command.into(),
            when: when.map(Into::into),
            args: None,
            source: KeybindingSource::User,
        }
    }

    #[test]
    fn is_empty_for_no_bindings() {
        assert!(detect_keybinding_conflicts(&[]).is_empty());
    }

    #[test]
    fn finds_every_conflicting_group() {
        let c = detect_keybinding_conflicts(&[
            b("a", "1", None),
            b("a", "2", None),
            b("b", "3", None),
            b("b", "4", None),
            b("c", "5", None),
        ]);
        let chords: Vec<&str> = c.iter().map(|x| x.chord.as_str()).collect();
        assert_eq!(chords, ["a", "b"]);
    }

    #[test]
    fn finds_prefix_conflicts_of_every_length_per_when_clause() {
        let c = detect_keybinding_conflicts(&[
            b("ctrl+k", "short", None),
            b("ctrl+k ctrl+c", "two", None),
            b("ctrl+k ctrl+c ctrl+d", "three", None),
            b("ctrl+k", "short-in-editor", Some("editor")),
            b("ctrl+x ctrl+y", "other", None),
        ]);
        let prefix = |chord: &str, commands: [&str; 2], with: &str| KeybindingConflict {
            chord: chord.into(),
            when: None,
            kind: KeybindingConflictKind::Prefix,
            commands: commands.iter().map(|s| (*s).to_owned()).collect(),
            with: Some(with.into()),
        };
        assert_eq!(
            c,
            [
                prefix("ctrl+k", ["short", "two"], "ctrl+k ctrl+c"),
                prefix("ctrl+k", ["short", "three"], "ctrl+k ctrl+c ctrl+d"),
                prefix("ctrl+k ctrl+c", ["two", "three"], "ctrl+k ctrl+c ctrl+d"),
            ]
        );
    }

    #[test]
    fn stays_fast_for_thousands_of_bindings() {
        let mut many: Vec<ResolvedKeybinding> = (0..5000)
            .map(|i| {
                let letter = char::from(b'a' + u8::try_from(i % 26).unwrap());
                b(
                    &format!("ctrl+{letter} f{}", (i % 24) + 1),
                    &format!("cmd{i}"),
                    None,
                )
            })
            .collect();
        many.push(b("ctrl+a", "prefix", None));
        // The TS time budget (1 s) is a bench concern in Rust (rust-coding-standards.md §10);
        // the scan is linear by construction (prefix index).
        let c = detect_keybinding_conflicts(&many);
        // i ≡ 0 (mod 26) gives 12 distinct function keys (26k mod 24 is even).
        assert_eq!(
            c.iter()
                .filter(|x| x.kind == KeybindingConflictKind::Prefix)
                .count(),
            12
        );
    }
}

fn modifier() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "ctrl", "alt", "shift", "meta", "cmd", "mod", "control", "option",
    ])
}

fn key() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::sample::select(vec![
            "a", "z", "1", "enter", "esc", "tab", "space", "f1", "f12", ",", ".", "up", "pgdn",
        ])
        .prop_map(str::to_owned),
        (1u32..=24).prop_map(|n| format!("f{n}")),
    ]
}

fn chord_text() -> impl Strategy<Value = String> {
    (prop::collection::vec(modifier(), 0..=4), key()).prop_map(|(m, k)| {
        let mut parts: Vec<String> = m.into_iter().map(str::to_owned).collect();
        parts.push(k);
        parts.join("+")
    })
}

fn platform() -> impl Strategy<Value = Platform> {
    prop::sample::select(vec![Platform::Linux, Platform::Darwin, Platform::Win32])
}

mod properties {
    use super::*;

    proptest! {
        #[test]
        fn normalisation_is_idempotent_and_order_independent(c in chord_text(), p in platform()) {
            let once = normalise_chord(&c, p).unwrap();
            prop_assert_eq!(normalise_chord(&once, p).unwrap(), once.clone());
            let parts: Vec<&str> = c.split('+').collect();
            let (last, mods) = parts.split_last().unwrap();
            let mut shuffled: Vec<&str> = mods.iter().rev().copied().collect();
            shuffled.push(last);
            prop_assert_eq!(normalise_chord(&shuffled.join("+"), p).unwrap(), once.clone());
            prop_assert_eq!(normalise_chord(&c.to_uppercase(), p).unwrap(), once);
        }

        #[test]
        fn never_throws_on_arbitrary_input(s in ".{0,60}") {
            let _ = normalise_chord_sequence(&s, Platform::Linux);
        }

        #[test]
        fn resolution_never_reports_a_conflict_among_bindings_with_unique_chords(
            chords in prop::collection::hash_set(chord_text(), 0..15),
        ) {
            let user: Vec<Value> = chords
                .iter()
                .enumerate()
                .map(|(i, c)| json!({"key": c, "command": format!("cmd.{i}")}))
                .collect();
            let r = resolve_keybindings(&[], &user, Platform::Linux);
            let unique: HashSet<&str> = r.bindings.iter().map(|x| x.chord.as_str()).collect();
            prop_assume!(unique.len() == r.bindings.len());
            prop_assert!(r.conflicts.is_empty());
        }
    }

    #[test]
    fn object_prototype_names_are_not_treated_as_keys_or_modifiers() {
        for s in [
            "__proto__",
            "ctrl+__proto__",
            "__proto__+k",
            "constructor",
            "toString+k",
        ] {
            assert!(normalise_chord_sequence(s, Platform::Linux).is_err(), "{s}");
        }
    }
}
