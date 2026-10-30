//! The accessibility rules over small fixture dumps, and the command over a dump file.

use serde_json::{Value, json};

use super::*;

/// A node of a fixture tree: its aria object and children.
fn node(aria: &Value, children: &[&str]) -> Value {
    if children.is_empty() {
        json!({ "aria": aria })
    } else {
        json!({ "aria": aria, "children": children })
    }
}

/// A tree under a `Window` named Gitaverse (node `root`) holding `top`, with `focus`.
fn tree(nodes: &[(&str, Value)], top: &[&str], focus: Option<&str>) -> Value {
    let mut map = serde_json::Map::new();
    map.insert(
        "root".to_owned(),
        node(&json!({ "role": "Window", "label": "Gitaverse" }), top),
    );
    for (id, n) in nodes {
        map.insert((*id).to_owned(), n.clone());
    }
    json!({ "root": "root", "gpui_focus": focus, "nodes": map })
}

fn button(label: &str) -> Value {
    node(
        &json!({ "role": "Button", "label": label, "on_action": ["Click", "Focus"] }),
        &[],
    )
}

fn start() -> Value {
    tree(
        &[
            (
                "h",
                node(
                    &json!({ "role": "Heading", "label": "Open a repository" }),
                    &[],
                ),
            ),
            (
                "tabs",
                node(
                    &json!({ "role": "TabList", "label": "Repositories" }),
                    &["t"],
                ),
            ),
            (
                "t",
                node(
                    &json!({ "role": "Tab", "label": "New tab", "on_action": ["Click"] }),
                    &[],
                ),
            ),
            ("open", button("Open folder")),
        ],
        &["h", "tabs", "open"],
        Some("open"),
    )
}

fn opening() -> Value {
    tree(
        &[
            (
                "r",
                node(
                    &json!({ "role": "Region", "label": "Opening repository" }),
                    &["p"],
                ),
            ),
            (
                "p",
                node(
                    &json!({ "role": "ProgressIndicator", "label": "Opening shop…" }),
                    &[],
                ),
            ),
        ],
        &["r"],
        None,
    )
}

fn item(label: &str, pos: u64, selected: bool) -> Value {
    node(
        &json!({
            "role": "ListItem",
            "label": label,
            "on_action": ["Click"],
            "position_in_set": pos,
            "selected": selected,
        }),
        &[],
    )
}

fn repository() -> Value {
    tree(
        &[
            (
                "graph",
                node(
                    &json!({ "role": "List", "label": "Commit graph", "size_of_set": 40 }),
                    &["c1", "c2", "wip"],
                ),
            ),
            (
                "c1",
                item("Fix login, Ana, 2 days ago, lane main", 38, false),
            ),
            ("c2", item("Add tests, Ana, 1 day ago, lane main", 39, true)),
            ("wip", button("Working changes")),
            (
                "u",
                node(&json!({ "role": "Heading", "label": "Unstaged 5" }), &[]),
            ),
            (
                "s",
                node(&json!({ "role": "ContentInfo", "label": "Status" }), &["b"]),
            ),
            (
                "b",
                node(
                    &json!({ "role": "Label", "label": "Branch main, ↑1 ↓0", "value": "Branch main, ↑1 ↓0" }),
                    &[],
                ),
            ),
        ],
        &["graph", "u", "s"],
        Some("graph"),
    )
}

/// The demo's merge c11 with its chip, and its folded commits in the details panel.
fn merged_work() -> Value {
    tree(
        &[
            (
                "graph",
                node(
                    &json!({ "role": "List", "label": "Commit graph", "size_of_set": 27 }),
                    &["c11"],
                ),
            ),
            (
                "c11",
                item(
                    "Merge branch 'feature/word-diff' into develop, Omar Haddad, 5 months ago, merged feature/word-diff, 3 commits, lane develop",
                    11,
                    true,
                ),
            ),
            (
                "chip",
                button("Show 3 commits merged from feature/word-diff"),
            ),
            (
                "w1",
                button("Word diff: tokenise lines, Omar Haddad, 1a2b3c4"),
            ),
        ],
        &["graph", "chip", "w1"],
        Some("graph"),
    )
}

fn dialog(name: &str) -> Value {
    tree(
        &[
            (
                "d",
                node(&json!({ "role": "Dialog", "label": name }), &["ok"]),
            ),
            ("ok", button("OK")),
        ],
        &["d"],
        Some("ok"),
    )
}

fn toast() -> Value {
    tree(
        &[(
            "t",
            node(
                &json!({ "role": "Status", "label": "Discarded changes to a.rs" }),
                &[],
            ),
        )],
        &["t"],
        None,
    )
}

/// A dump that passes every rule.
fn passing() -> Value {
    json!({
        "format": FORMAT,
        "screens": [
            { "name": "start", "tree": start() },
            { "name": "repository", "tree": repository() },
            { "name": "palette", "tree": dialog("Command palette") },
            { "name": "dialog-keys", "tree": dialog("Keyboard shortcuts") },
            { "name": "confirm", "tree": dialog("Discard changes to a.rs?") },
            { "name": "toast", "tree": toast() },
            { "name": "opening", "tree": opening() },
            { "name": "merged-work", "tree": merged_work() },
        ]
    })
}

fn findings(v: &Value) -> Vec<Finding> {
    check(&parse_dump(&v.to_string()).unwrap(), RULES)
}

/// Replaces the tree of `screen` in `dump`.
fn with_tree(mut dump: Value, screen: &str, tree: Value) -> Value {
    let screens = dump["screens"].as_array_mut().unwrap();
    let s = screens.iter_mut().find(|s| s["name"] == screen).unwrap();
    s["tree"] = tree;
    dump
}

fn messages(f: &[Finding]) -> Vec<String> {
    f.iter()
        .map(|f| format!("{}: {}", f.screen, f.message))
        .collect()
}

#[test]
fn a_complete_dump_passes_every_rule() {
    assert_eq!(messages(&findings(&passing())), Vec::<String>::new());
}

#[test]
fn reads_gpui_trees_with_roles_names_sets_and_focus() {
    let dump = parse_dump(&passing().to_string()).unwrap();
    assert_eq!(dump.screens.len(), 8);
    let (name, tree) = &dump.screens[1];
    assert_eq!(name, "repository");
    assert_eq!(tree.root.as_deref(), Some("root"));
    assert_eq!(tree.focus.as_deref(), Some("graph"));
    let graph = &tree.nodes["graph"];
    assert_eq!(graph.role, "List");
    assert_eq!(graph.size_of_set, Some(40));
    assert_eq!(graph.children, ["c1", "c2", "wip"]);
    let c2 = &tree.nodes["c2"];
    assert_eq!(c2.position_in_set, Some(39));
    assert_eq!(c2.selected, Some(true));
    assert!(c2.clickable);
    assert!(!tree.nodes["u"].clickable);
}

#[test]
fn refuses_files_that_are_not_a_dump() {
    let err = |text: &str| parse_dump(text).unwrap_err().code();
    assert_eq!(err("not json"), ErrorCode::ParseError);
    assert_eq!(
        err("{\"root\": \"a\", \"nodes\": {}}"),
        ErrorCode::ParseError
    );
    assert_eq!(
        err(&json!({ "format": "other/1", "screens": [] }).to_string()),
        ErrorCode::ParseError
    );
    assert_eq!(
        err(&json!({ "format": FORMAT, "screens": [{ "name": "start" }] }).to_string()),
        ErrorCode::ParseError
    );
    assert_eq!(
        err(&json!({ "format": FORMAT, "screens": [{ "name": "s", "tree": { "nodes": { "a": {} } } }] }).to_string()),
        ErrorCode::ParseError
    );
}

#[test]
fn an_unnamed_button_or_clickable_container_fails_on_any_screen() {
    let mut start_tree = start();
    start_tree["nodes"]["open"]["aria"]["label"] = json!("  ");
    start_tree["nodes"]["g"] = node(
        &json!({ "role": "GenericContainer", "on_action": ["Click"] }),
        &[],
    );
    let f = messages(&findings(&with_tree(passing(), "start", start_tree)));
    assert_eq!(f.len(), 2, "{f:?}");
    assert!(
        f[0].starts_with("start: unnamed GenericContainer \"\" (node g)"),
        "{f:?}"
    );
    assert!(
        f[1].starts_with("start: unnamed Button \"  \" (node open)"),
        "{f:?}"
    );
    assert!(f[1].ends_with("(every interactive element has an accessible name (§15.5))"));
}

#[test]
fn a_static_node_needs_no_name() {
    let mut start_tree = start();
    start_tree["nodes"]["x"] = node(&json!({ "role": "GenericContainer" }), &[]);
    assert_eq!(findings(&with_tree(passing(), "start", start_tree)), []);
}

#[test]
fn the_root_must_be_the_gitaverse_window() {
    let mut t = toast();
    t["nodes"]["root"]["aria"]["label"] = json!("Other");
    let f = messages(&findings(&with_tree(passing(), "toast", t)));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("not a Window named \"Gitaverse\""), "{f:?}");
}

#[test]
fn the_commit_list_must_report_its_size_and_each_item_its_own_position() {
    let check_with = |edit: &dyn Fn(&mut Value)| {
        let mut t = repository();
        edit(&mut t);
        messages(&findings(&with_tree(passing(), "repository", t)))
    };
    let f = check_with(&|t| {
        t["nodes"]["graph"]["aria"]
            .as_object_mut()
            .unwrap()
            .remove("size_of_set");
    });
    assert!(f[0].contains("reports no size of set"), "{f:?}");

    let f = check_with(&|t| t["nodes"]["c1"]["aria"]["position_in_set"] = json!(39));
    assert!(f.iter().any(|m| m.contains("repeats position 39")), "{f:?}");

    let f = check_with(&|t| t["nodes"]["c1"]["aria"]["position_in_set"] = json!(40));
    assert!(
        f.iter().any(|m| m.contains("past the size of set 40")),
        "{f:?}"
    );

    let f = check_with(&|t| {
        t["nodes"]["c1"]["aria"]
            .as_object_mut()
            .unwrap()
            .remove("position_in_set");
    });
    assert!(
        f.iter().any(|m| m.contains("has no position in set")),
        "{f:?}"
    );

    let f = check_with(&|t| t["nodes"]["c1"]["aria"]["selected"] = json!(true));
    assert!(
        f.iter().any(|m| m.contains("has 2 selected items")),
        "{f:?}"
    );

    let f = check_with(&|t| t["nodes"]["graph"]["aria"]["size_of_set"] = json!(1));
    assert!(
        f.iter()
            .any(|m| m.contains("has 2 items but a size of set of 1")),
        "{f:?}"
    );

    let f = check_with(&|t| t["nodes"]["graph"]["children"] = json!(["wip"]));
    assert!(f.iter().any(|m| m.contains("has no items")), "{f:?}");

    let f = check_with(&|t| t["nodes"]["graph"]["aria"]["label"] = json!("Graph"));
    assert!(
        f.iter()
            .any(|m| m.contains("no List named \"Commit graph\"")),
        "{f:?}"
    );
}

#[test]
fn the_repository_needs_its_unstaged_heading_and_status_text() {
    let mut t = repository();
    t["nodes"]["u"]["aria"]["label"] = json!("Staged 2");
    t["nodes"]["s"]["aria"]["label"] = json!("");
    t["nodes"]["b"]["aria"]["label"] = json!("main");
    let f = messages(&findings(&with_tree(passing(), "repository", t)));
    assert_eq!(
        f,
        [
            "repository: no Heading named StartsWith(\"Unstaged\") (the working changes have their Unstaged heading)",
            "repository: no ContentInfo named Is(\"Status\") (the status bar is a named region)",
            "repository: no Label named StartsWith(\"Branch \") (the status bar's text (branch, ahead and behind) is exposed)",
        ]
    );
}

#[test]
fn a_dialog_needs_the_dialog_role_a_name_and_the_focus() {
    let mut no_role = dialog("Keyboard shortcuts");
    no_role["nodes"]["d"]["aria"]["role"] = json!("GenericContainer");
    let f = messages(&findings(&with_tree(passing(), "dialog-keys", no_role)));
    assert_eq!(
        f,
        ["dialog-keys: no Dialog (every dialog has the Dialog role, a name and the focus)"]
    );

    let mut outside = dialog("Discard changes to a.rs?");
    outside["gpui_focus"] = json!("root");
    let f = messages(&findings(&with_tree(passing(), "confirm", outside)));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].starts_with("confirm: the focus is not in the dialog (it is on Window \"Gitaverse\""),
        "{f:?}"
    );

    let mut nothing = dialog("Command palette");
    nothing["gpui_focus"] = Value::Null;
    nothing["nodes"]["d"]["aria"]["label"] = json!("");
    let f = messages(&findings(&with_tree(passing(), "palette", nothing)));
    assert_eq!(f.len(), 2, "{f:?}");
    assert!(f[0].starts_with("palette: unnamed Dialog"), "{f:?}");
    assert!(f[1].contains("(it is on nothing)"), "{f:?}");
}

/// GPUI Kit's `Input` reports no focused node while it has the focus: a dialog with a text
/// field and no reported focus is a known gap, not a failure; without a field it fails.
#[test]
fn a_dialog_focused_in_its_text_field_is_a_known_gap() {
    let mut branch = dialog("Create branch at develop");
    branch["nodes"]["d"]["children"] = json!(["name", "ok"]);
    branch["nodes"]["name"] = node(
        &json!({ "role": "TextInput", "label": "Branch name", "on_action": ["Focus", "SetValue"] }),
        &[],
    );
    branch["gpui_focus"] = Value::Null;
    let dump = with_tree(passing(), "dialog-keys", branch.clone());
    let f = findings(&dump);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].known_gap);
    assert!(
        f[0].message.starts_with(
            "the focus in TextInput \"Branch name\" (node name) is not reported (known gap: "
        ),
        "{f:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gap.json");
    std::fs::write(&file, dump.to_string()).unwrap();
    let mut out = Vec::new();
    let code = command(
        &mut Args::new(vec!["--dump".to_owned(), file.display().to_string()]),
        dir.path(),
        &mut out,
    )
    .unwrap();
    assert_eq!(code, 0);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains(", 0 problems, 1 known gaps ("), "{text}");
    assert!(
        text.contains("\n  dialog-keys (known gap): the focus in TextInput"),
        "{text}"
    );

    // Focus on a node outside the dialog is a failure even with a field inside.
    branch["gpui_focus"] = json!("root");
    let f = findings(&with_tree(passing(), "dialog-keys", branch));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(!f[0].known_gap);
}

#[test]
fn a_toast_is_a_status_or_an_alert() {
    let mut t = toast();
    t["nodes"]["t"]["aria"]["role"] = json!("Alert");
    assert_eq!(findings(&with_tree(passing(), "toast", t.clone())), []);
    t["nodes"]["t"]["aria"]["role"] = json!("Label");
    let f = messages(&findings(&with_tree(passing(), "toast", t)));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].starts_with("toast: no Status or Alert named"), "{f:?}");
}

#[test]
fn the_opening_screen_needs_a_named_progress_indicator() {
    let mut t = opening();
    t["nodes"]["p"]["aria"]["label"] = json!("");
    let f = messages(&findings(&with_tree(passing(), "opening", t)));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].starts_with("opening: no ProgressIndicator named"),
        "{f:?}"
    );
}

#[test]
fn a_dump_that_stopped_early_fails() {
    let mut dump = passing();
    dump["screens"].as_array_mut().unwrap().truncate(2);
    let f = messages(&findings(&dump));
    // opening, palette, dialogs, confirm, toast and the three of merged-work.
    assert_eq!(f.len(), 8, "{f:?}");
    assert!(
        f.iter().all(|m| m.starts_with("dump: no screen for ")),
        "{f:?}"
    );
    assert!(f.iter().any(|m| m.contains("Prefix(\"dialog-\")")), "{f:?}");
}

#[test]
fn rule_screens_match_by_name_or_prefix() {
    assert!(Screens::All.matches("anything"));
    assert!(Screens::Named("start").matches("start"));
    assert!(!Screens::Named("start").matches("started"));
    assert!(Screens::Prefix("dialog-").matches("dialog-reset"));
    assert!(!Screens::Prefix("dialog-").matches("confirm"));
    assert!(Name::NonEmpty.matches("x") && !Name::NonEmpty.matches(" "));
    assert!(Name::Is("a").matches("a") && !Name::Is("a").matches("ab"));
    assert!(Name::StartsWith("a").matches("ab") && !Name::StartsWith("b").matches("ab"));
}

#[test]
fn the_run_is_isolated_from_the_users_session() {
    let dir = Path::new("/repo/target/a11y");
    let env = isolated_env(dir);
    let vars: Vec<&str> = env.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        vars,
        [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR"
        ]
    );
    assert!(env.iter().all(|(_, p)| p.starts_with(dir)));
    for var in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "AT_SPI_BUS_ADDRESS",
    ] {
        assert!(CLEARED_ENV.contains(&var), "{var}");
    }
    // The session script turns accessibility on in its own bus and runs the app headless.
    assert!(SESSION_SCRIPT.contains("org.a11y.Status IsEnabled \"<true>\""));
    assert!(SESSION_SCRIPT.contains("xvfb-run -a"));
    assert!(SESSION_SCRIPT.contains("--dump-a11y \"$out\""));
}

#[test]
fn find_in_returns_the_first_directory_that_has_the_file() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    std::fs::write(b.path().join("tool"), "").unwrap();
    std::fs::create_dir(a.path().join("dir-not-file")).unwrap();
    let dirs = [a.path().to_path_buf(), b.path().to_path_buf()];
    assert_eq!(find_in(&dirs, "tool"), Some(b.path().join("tool")));
    assert_eq!(find_in(&dirs, "dir-not-file"), None);
    assert_eq!(find_in(&dirs, "missing"), None);
}

#[test]
fn the_command_checks_a_given_dump_and_reports_its_problems() {
    let dir = tempfile::tempdir().unwrap();
    let good = dir.path().join("good.json");
    std::fs::write(&good, passing().to_string()).unwrap();
    let mut out = Vec::new();
    let code = command(
        &mut Args::new(vec!["--dump".to_owned(), good.display().to_string()]),
        dir.path(),
        &mut out,
    )
    .unwrap();
    assert_eq!(code, 0);
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.starts_with(&format!(
            "check-a11y: 8 screens, 32 nodes, {} rules, 0 problems, 0 known gaps",
            RULES.len()
        )),
        "{text}"
    );

    let mut t = start();
    t["nodes"]["open"]["aria"]["label"] = json!("");
    let bad = dir.path().join("bad.json");
    std::fs::write(&bad, with_tree(passing(), "start", t).to_string()).unwrap();
    let mut out = Vec::new();
    let code = command(
        &mut Args::new(vec![format!("--dump={}", bad.display())]),
        dir.path(),
        &mut out,
    )
    .unwrap();
    assert_eq!(code, 1);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains(", 1 problems, 0 known gaps ("), "{text}");
    assert!(
        text.contains("\n  start: unnamed Button \"\" (node open)"),
        "{text}"
    );

    let err = command(
        &mut Args::new(vec![
            "--dump".to_owned(),
            good.display().to_string(),
            "x".to_owned(),
        ]),
        dir.path(),
        &mut Vec::new(),
    )
    .unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
}

#[test]
fn a_merge_with_folded_work_needs_its_name_its_chip_and_the_folded_commits() {
    let mut t = merged_work();
    t["nodes"]["chip"]["aria"]["label"] = json!("feature/word-diff");
    t["nodes"]["c11"]["aria"]["label"] = json!("Merge, Omar Haddad, lane develop");
    t["nodes"]["w1"]["aria"]["role"] = json!("Label");
    let f = messages(&findings(&with_tree(passing(), "merged-work", t)));
    assert_eq!(f.len(), 3, "{f:?}");
    assert!(f.iter().all(|m| m.starts_with("merged-work: ")), "{f:?}");
}
