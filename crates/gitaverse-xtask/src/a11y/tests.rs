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
                "lanes",
                node(
                    &json!({ "role": "List", "label": "Branch lanes", "size_of_set": 2 }),
                    &["l0", "l1"],
                ),
            ),
            ("l0", item("main", 0, false)),
            ("l1", item("develop", 1, true)),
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
        &["graph", "lanes", "u", "s"],
        Some("graph"),
    )
}

/// "Show merged work": the branch bar with the merged branch's row.
fn merged_lanes() -> Value {
    tree(
        &[
            (
                "lanes",
                node(
                    &json!({ "role": "List", "label": "Branch lanes", "size_of_set": 2 }),
                    &["l0", "l1"],
                ),
            ),
            ("l0", item("develop", 0, true)),
            ("l1", item("feature/word-diff", 1, false)),
        ],
        &["lanes"],
        Some("l0"),
    )
}

/// Go to branch: the palette's dialog, its query and the branches.
fn palette_branches() -> Value {
    tree(
        &[
            (
                "d",
                node(
                    &json!({ "role": "Dialog", "label": "Go to branch" }),
                    &["q", "list"],
                ),
            ),
            (
                "q",
                node(
                    &json!({ "role": "ComboBox", "label": "Go to a branch, tag or merged work", "on_action": ["Focus"] }),
                    &[],
                ),
            ),
            (
                "list",
                node(&json!({ "role": "ListBox", "label": "Results" }), &["o"]),
            ),
            (
                "o",
                node(
                    &json!({ "role": "ListBoxOption", "label": "main", "on_action": ["Click"] }),
                    &[],
                ),
            ),
        ],
        &["d"],
        Some("q"),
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

/// The menu of a worktree, "New worktree" with a new or an existing branch, and the question
/// before one is removed.
fn worktree_screen(screen: &str) -> Value {
    let name = match screen {
        "worktree-menu" => "Actions for gitaverse-demo-oauth",
        "dialog-remove-worktree" => "Remove the worktree gitaverse-demo-oauth?",
        _ => "New worktree",
    };
    let top = if screen == "worktree-menu" {
        "Menu"
    } else {
        "Dialog"
    };
    let children = match screen {
        "worktree-menu" => vec![control("MenuItem", "Remove…")],
        "dialog-new-worktree" => vec![
            control("TextInput", "Branch name"),
            control("ComboBox", "Starts at"),
            control("TextInput", "Folder"),
            node(
                &json!({ "role": "Alert", "label": "Enter a branch name." }),
                &[],
            ),
        ],
        "dialog-new-worktree-existing" => vec![
            control("ComboBox", "Filter branches"),
            control(
                "ListBoxOption",
                "feature/oauth-login, checked out in gitaverse-demo-oauth",
            ),
        ],
        _ => vec![
            node(
                &json!({ "role": "Label", "label": "1 changed file: src/auth/oauth.ts" }),
                &[],
            ),
            control("CheckBox", "Also delete the branch feature/oauth-login"),
            button("Lose the changes and remove"),
        ],
    };
    let ids: Vec<String> = (0..children.len()).map(|i| format!("n{i}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut nodes = vec![("d", node(&json!({ "role": top, "label": name }), &ids))];
    nodes.extend(ids.iter().copied().zip(children));
    tree(&nodes, &["d"], ids.last().copied())
}

/// The profile editor over the dump's fictional profile, with the title bar's profile button;
/// `error` adds the alert under the email.
fn profile_dialog(error: bool) -> Value {
    profile_dialog_with(
        error.then_some("Enter an email address like name@example.com."),
        false,
    )
}

/// The profile editor with the alert `error`, and with the GPG key id field when `gpg`.
fn profile_dialog_with(error: Option<&str>, gpg: bool) -> Value {
    let field = |label: &str| {
        node(
            &json!({ "role": "TextInput", "label": label, "on_action": ["Focus", "SetValue"] }),
            &[],
        )
    };
    let combo = |label: &str| {
        node(
            &json!({ "role": "ComboBox", "label": label, "on_action": ["Click", "Focus"] }),
            &[],
        )
    };
    let mut children = vec![
        "name", "gname", "email", "keys", "private", "bprivate", "public", "bpublic", "signing",
    ];
    if gpg {
        children.push("gpg");
    }
    children.extend(["sync", "cancel", "save"]);
    let mut nodes = vec![
        (
            "d",
            node(
                &json!({ "role": "Dialog", "label": "Profile and git identity" }),
                &children,
            ),
        ),
        ("name", field("Display name")),
        ("gname", field("Name (user.name)")),
        ("email", field("Email (user.email)")),
        ("keys", combo("SSH key in ~/.ssh")),
        ("private", field("SSH private key")),
        ("bprivate", button("Browse for the SSH private key")),
        ("public", field("SSH public key (.pub)")),
        ("bpublic", button("Browse for the SSH public key")),
        ("signing", combo("Signing key")),
        ("gpg", field("GPG key id (user.signingkey)")),
        (
            "sync",
            node(
                &json!({
                    "role": "CheckBox",
                    "label": "Use this identity for git (writes your global git config)",
                    "on_action": ["Click", "Focus"]
                }),
                &[],
            ),
        ),
        ("cancel", button("Cancel")),
        ("save", button("Save")),
        ("profile", button("Alex Example, edit profile")),
    ];
    if let Some(message) = error {
        nodes.push((
            "err",
            node(&json!({ "role": "Alert", "label": message }), &[]),
        ));
    }
    if !gpg {
        nodes.retain(|(id, _)| *id != "gpg");
    }
    let mut top = vec!["profile", "d"];
    if error.is_some() {
        top.push("err");
    }
    tree(&nodes, &top, Some("name"))
}

/// A folder tab: the folder home's three cards and header, the toolbar's Initialize git and
/// the status bar's text and link.
fn folder_home() -> Value {
    tree(
        &[
            ("init", button("Initialize git")),
            (
                "header",
                node(
                    &json!({
                        "role": "Label",
                        "label": "/home/alex/art/sketches · not a git repository"
                    }),
                    &[],
                ),
            ),
            ("open", button("Open sketchbook")),
            ("card", button("Initialize git…")),
            ("reveal", button("Reveal folder")),
            (
                "status",
                node(
                    &json!({ "role": "Status", "label": "Not a git repository" }),
                    &[],
                ),
            ),
            ("link", button("Initialize…")),
            ("repos-header", button("Open all 2 repositories")),
            (
                "repos",
                node(
                    &json!({
                        "role": "List",
                        "label": "Repositories in sketches",
                        "size_of_set": 3
                    }),
                    &["repo-0", "repo-1", "repo-2"],
                ),
            ),
            (
                "repo-0",
                item(
                    "shop/api, branch main, 3 changed files, last commit fix login, 2 days ago, \
                     2 services, data stores PostgreSQL and Redis, external systems Stripe and \
                     SendGrid, from the saved model, 1 new and 1 gone since it was saved",
                    0,
                    false,
                ),
            ),
            (
                "repo-1",
                item(
                    "shop/api-hotfix, branch hotfix/1.2, clean, worktree of shop/api",
                    1,
                    false,
                ),
            ),
            ("repo-2", item("shop/site.git, bare repository", 2, false)),
        ],
        &[
            "init",
            "header",
            "open",
            "card",
            "reveal",
            "status",
            "link",
            "repos-header",
            "repos",
        ],
        None,
    )
}

/// "Initialize git repository" with its fields, focused in the branch field.
fn init_dialog() -> Value {
    let control = |role: &str, label: &str| {
        node(
            &json!({ "role": role, "label": label, "on_action": ["Click", "Focus"] }),
            &[],
        )
    };
    tree(
        &[
            (
                "d",
                node(
                    &json!({ "role": "Dialog", "label": "Initialize git repository" }),
                    &[
                        "folder", "branch", "ignore", "readme", "lic", "licid", "first", "cancel",
                        "ok",
                    ],
                ),
            ),
            (
                "folder",
                node(
                    &json!({ "role": "Label", "label": "Folder /home/alex/art/sketches" }),
                    &[],
                ),
            ),
            (
                "branch",
                node(
                    &json!({
                        "role": "TextInput",
                        "label": "Default branch",
                        "on_action": ["Focus", "SetValue"]
                    }),
                    &[],
                ),
            ),
            ("ignore", control("ComboBox", ".gitignore")),
            ("readme", control("CheckBox", "Add a README.md")),
            ("lic", control("CheckBox", "Add a licence")),
            ("licid", control("ComboBox", "Licence")),
            (
                "first",
                control("CheckBox", "Make a first commit (as Alex Example)"),
            ),
            ("cancel", button("Cancel")),
            ("ok", button("Initialize")),
        ],
        &["d"],
        Some("branch"),
    )
}

/// "What's new in Gitaverse": the New group (one note), the Improved group (one updated note)
/// and the Fixed group (one note with its button), the corner close button and Close, the
/// focus on the dialog.
fn whats_new_dialog() -> Value {
    let item = |label: &str, kids: &[&str]| {
        node(
            &json!({ "role": "ListItem", "label": label, "position_in_set": 1 }),
            kids,
        )
    };
    let list = |label: &str, kids: &[&str]| node(&json!({ "role": "List", "label": label }), kids);
    let heading = |label: &str| node(&json!({ "role": "Heading", "label": label }), &[]);
    tree(
        &[
            (
                "d",
                node(
                    &json!({ "role": "Dialog", "label": "What's new in Gitaverse" }),
                    &["x", "hn", "ln", "hi", "li", "hf", "lf", "close"],
                ),
            ),
            ("x", button("Close what's new")),
            ("hn", heading("New")),
            ("ln", list("New", &["i1"])),
            (
                "i1",
                item(
                    "Open any folder, even without git. A folder that is not a git repository \
                     opens in its own tab.",
                    &[],
                ),
            ),
            ("hi", heading("Improved")),
            ("li", list("Improved", &["i2"])),
            (
                "i2",
                item(
                    "Updated: Pages turn with the arrow keys. In Imagination, the arrow keys \
                     turn the pages.",
                    &[],
                ),
            ),
            ("hf", heading("Fixed")),
            ("lf", list("Fixed", &["i3"])),
            (
                "i3",
                item(
                    "The shortcuts sheet is readable. Long descriptions wrap instead of \
                     running into the next column.",
                    &["show"],
                ),
            ),
            (
                "show",
                button("See all shortcuts: The shortcuts sheet is readable"),
            ),
            ("close", button("Close")),
        ],
        &["d"],
        Some("d"),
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

fn tree_item(label: &str, level: u64, pos: u64, size: u64) -> Value {
    node(
        &json!({ "role": "TreeItem", "label": label, "level": level,
                 "position_in_set": pos, "size_of_set": size, "on_action": ["Click"] }),
        &[],
    )
}

/// A changed-files screen: the commit's tree (or the unstaged and staged trees) with rows, and
/// a composition bar segment.
fn changed_files(wip: bool) -> Value {
    let mut nodes = vec![
        ("seg", button("UI: 12 added lines, 100 percent")),
        (
            "r1",
            tree_item("src, folder, 1 file, 12 added, 0 deleted", 1, 0, 1),
        ),
        (
            "r2",
            tree_item("a.rs, modified, 12 added, 0 deleted", 2, 0, 1),
        ),
    ];
    let top = if wip {
        nodes.push((
            "u",
            node(
                &json!({ "role": "Tree", "label": "Unstaged changes", "size_of_set": 2 }),
                &["r1", "r2"],
            ),
        ));
        nodes.push(("r3", tree_item("b.rs, added, 1 added, 0 deleted", 1, 0, 1)));
        nodes.push((
            "s",
            node(
                &json!({ "role": "Tree", "label": "Staged changes", "size_of_set": 1 }),
                &["r3"],
            ),
        ));
        vec!["seg", "u", "s"]
    } else {
        nodes.push((
            "c",
            node(
                &json!({ "role": "Tree", "label": "Changed files in 1a2b3c4", "size_of_set": 2 }),
                &["r1", "r2"],
            ),
        ));
        vec!["seg", "c"]
    };
    tree(&nodes, &top, None)
}

/// A list named `name` with `n` items.
fn list_nodes(id: &str, name: &str, n: u64) -> Vec<(String, Value)> {
    let items: Vec<String> = (0..n).map(|i| format!("{id}-{i}")).collect();
    let refs: Vec<&str> = items.iter().map(String::as_str).collect();
    let mut out = vec![(
        id.to_owned(),
        node(
            &json!({ "role": "List", "label": name, "size_of_set": n }),
            &refs,
        ),
    )];
    for (i, item_id) in items.iter().enumerate() {
        out.push((item_id.clone(), item(&format!("item {i}"), i as u64, false)));
    }
    out
}

fn live() -> (String, Value) {
    (
        "live".to_owned(),
        node(&json!({ "role": "Status", "label": "Analysis ready" }), &[]),
    )
}

/// An analysis screen holding `nodes` and the live region.
fn analysis(mut nodes: Vec<(String, Value)>, focus: Option<&str>) -> Value {
    nodes.push(live());
    let top: Vec<String> = nodes
        .iter()
        .map(|(id, _)| id.clone())
        .filter(|id| !id.contains('-') || id.starts_with("top"))
        .collect();
    let top_refs: Vec<&str> = top.iter().map(String::as_str).collect();
    let refs: Vec<(&str, Value)> = nodes
        .iter()
        .map(|(id, n)| (id.as_str(), n.clone()))
        .collect();
    tree(&refs, &top_refs, focus)
}

fn analysis_impact() -> Value {
    let mut nodes = list_nodes("impactlist", "Impact list", 2);
    nodes.push((
        "cand".to_owned(),
        button("Candidate (text match): rank(results) in PaletteList"),
    ));
    nodes.push((
        "pop".to_owned(),
        node(
            &json!({ "role": "Dialog", "label": "Candidate src/PaletteList.tsx:88" }),
            &[],
        ),
    ));
    analysis(nodes, None)
}

fn analysis_ledger() -> Value {
    let mut nodes = list_nodes("ledgerlist", "Gained and lost", 3);
    nodes.push(("lr".to_owned(), button("Looks right")));
    nodes.push(("copy".to_owned(), button("Copy as PR notes")));
    nodes.push((
        "risk".to_owned(),
        node(
            &json!({ "role": "Label", "label": "AI opinion: medium risk" }),
            &[],
        ),
    ));
    analysis(nodes, None)
}

fn analysis_tour() -> Value {
    analysis(
        vec![
            (
                "p".to_owned(),
                node(
                    &json!({ "role": "ProgressIndicator", "label": "Step 1 of 4" }),
                    &[],
                ),
            ),
            ("next".to_owned(), button("Next")),
            ("prev".to_owned(), button("Previous")),
        ],
        None,
    )
}

fn analysis_dialog(name: &str, extra: Vec<(String, Value)>) -> Value {
    let mut children: Vec<String> = vec!["ok".to_owned()];
    children.extend(extra.iter().map(|(id, _)| id.clone()));
    let refs: Vec<&str> = children.iter().map(String::as_str).collect();
    let mut nodes = vec![
        (
            "d".to_owned(),
            node(&json!({ "role": "Dialog", "label": name }), &refs),
        ),
        ("ok".to_owned(), button("OK")),
    ];
    nodes.extend(extra);
    nodes.push(live());
    let all: Vec<(&str, Value)> = nodes
        .iter()
        .map(|(id, n)| (id.as_str(), n.clone()))
        .collect();
    tree(&all, &["d", "live"], Some("ok"))
}

fn analysis_consent() -> Value {
    analysis_dialog(
        "Send this change to Claude?",
        vec![(
            "cost".to_owned(),
            node(
                &json!({ "role": "Label", "label": "Cost: $0.070 to $0.330 (estimate)" }),
                &[],
            ),
        )],
    )
}

fn analysis_settings(value: Option<&str>) -> Value {
    let mut aria = json!({ "role": "TextInput", "label": "API key", "on_action": ["Focus"] });
    if let Some(v) = value {
        aria["value"] = json!(v);
    }
    analysis_dialog(
        "Claude analysis settings",
        vec![("key".to_owned(), node(&aria, &[]))],
    )
}

fn analysis_settings_cli() -> Value {
    analysis_dialog(
        "Claude analysis settings",
        vec![(
            "cli".to_owned(),
            node(
                &json!({ "role": "Label", "label": "Claude Code 2.1.316: logged in (claude.ai)" }),
                &[],
            ),
        )],
    )
}

fn analysis_running() -> Value {
    analysis(
        vec![(
            "run".to_owned(),
            node(
                &json!({ "role": "Status", "label": "Analysis running: Waiting for Claude" }),
                &[],
            ),
        )],
        None,
    )
}

/// Imagination's tab (Rust addition): the gallery or the editor below the repository tabs.
fn imagination(editor: bool) -> Value {
    let tab = node(
        &json!({ "role": "Tab", "label": "gitaverse-demo · Imagination", "on_action": ["Click"] }),
        &[],
    );
    let mut nodes = vec![("tab", tab)];
    if editor {
        nodes.extend([
            (
                "canvas",
                node(&json!({ "role": "Canvas", "label": "Drawing canvas" }), &[]),
            ),
            (
                "size",
                node(
                    &json!({ "role": "Slider", "label": "Size", "on_action": ["Click"] }),
                    &[],
                ),
            ),
            (
                "pen",
                node(
                    &json!({ "role": "Label", "label": "Pen pressure: simulated from speed" }),
                    &[],
                ),
            ),
            ("fill", button("Paint bucket (G)")),
            (
                "zoom-tool",
                button("Zoom: tap to zoom in, drag up or right; double-tap fits (Z)"),
            ),
            (
                "puck",
                node(
                    &json!({ "role": "Group", "label": "Navigation puck: drag the centre to pan" }),
                    &[],
                ),
            ),
            ("zoom-in", button("Zoom in")),
        ]);
    } else {
        nodes.extend([
            (
                "h",
                node(&json!({ "role": "Heading", "label": "Imagination" }), &[]),
            ),
            ("open", button("Open Moon base")),
        ]);
    }
    let top: Vec<&str> = nodes.iter().map(|(id, _)| *id).collect();
    tree(&nodes, &top, None)
}

/// Imagination's history, compare, fill and export screens (Rust addition): the tab and the
/// nodes their rules ask for.
fn imagination_step(screen: &str) -> Value {
    let tab = node(
        &json!({ "role": "Tab", "label": "gitaverse-demo · Imagination", "on_action": ["Click"] }),
        &[],
    );
    let mut nodes = vec![("tab", tab)];
    match screen {
        "imagination-history" => nodes.extend([
            (
                "list",
                node(&json!({ "role": "List", "label": "Versions of the drawing" }), &[]),
            ),
            (
                "entry",
                node(
                    &json!({ "role": "ListItem", "label": "Add stars, Ana · 2026-10-21 12:00", "on_action": ["Click"] }),
                    &[],
                ),
            ),
        ]),
        "imagination-compare" => nodes.extend([
            (
                "figure",
                node(
                    &json!({ "role": "Figure", "label": "Comparing “Add stars” with “Sketch”: 3 strokes added" }),
                    &[],
                ),
            ),
            ("restore", button("Restore this version")),
        ]),
        "imagination-navigation" => nodes.extend([
            ("back", button("Back to Ink pen")),
            ("out", button("Tap zooms out")),
        ]),
        "imagination-pen" => nodes.extend([
            (
                "group",
                node(&json!({ "role": "Group", "label": "Pen pressure" }), &[]),
            ),
            (
                "firmness",
                node(
                    &json!({ "role": "Slider", "label": "Soft … firm", "on_action": ["Click"] }),
                    &[],
                ),
            ),
            (
                "minimum",
                node(
                    &json!({ "role": "Slider", "label": "Minimum width", "on_action": ["Click"] }),
                    &[],
                ),
            ),
        ]),
        "imagination-new" => nodes.extend([
            (
                "group",
                node(&json!({ "role": "Group", "label": "New drawing" }), &[]),
            ),
            ("full-hd", button("Full HD · 1920 × 1080")),
            ("create", button("Create")),
        ]),
        "imagination-pages" => nodes.extend([
            (
                "list",
                node(&json!({ "role": "List", "label": "Pages" }), &[]),
            ),
            (
                "page",
                node(
                    &json!({ "role": "ListItem", "label": "Page 2: Page 2, current" }),
                    &[],
                ),
            ),
            ("open", button("Open page 2")),
            ("later", button("Move page later")),
            (
                "bar",
                node(&json!({ "role": "Toolbar", "label": "Page bar" }), &[]),
            ),
            ("of", button("Page 2 of 2: type a page number to go to")),
            ("add", button("Add page")),
        ]),
        "imagination-groups" => nodes.extend([
            ("group", button("Group “Group 1”, 2 layers, expanded")),
            ("ungroup", button("Ungroup (Ctrl+Shift+G)")),
        ]),
        "imagination-fill" => nodes.push((
            "tolerance",
            node(
                &json!({ "role": "Slider", "label": "Tolerance", "on_action": ["Click"] }),
                &[],
            ),
        )),
        _ => nodes.extend([
            (
                "group",
                node(&json!({ "role": "Group", "label": "Export PNG" }), &[]),
            ),
            ("transparent", button("Transparent background")),
        ]),
    }
    let top: Vec<&str> = nodes.iter().map(|(id, _)| *id).collect();
    tree(&nodes, &top, None)
}

/// The diff pane showing a changed drawing as pictures (Rust addition).
fn diff_drawing() -> Value {
    let nodes = vec![
        (
            "pictures",
            node(
                &json!({ "role": "Region", "label": "Versions of the drawing .imagination/a/drawing.json" }),
                &[],
            ),
        ),
        ("open", button("Open in Imagination")),
    ];
    let top: Vec<&str> = nodes.iter().map(|(id, _)| *id).collect();
    tree(&nodes, &top, None)
}

/// A labelled control of a fixture tree.
fn control(role: &str, label: &str) -> Value {
    node(
        &json!({ "role": role, "label": label, "on_action": ["Click", "Focus"] }),
        &[],
    )
}

/// The demo's Architecture: the toolbar's button, the diagram tabs and the outline; with
/// `containers`, the Containers canvas with its parts, the legend and the Motion chip.
fn architecture(containers: bool) -> Value {
    let tabs = [
        "Overview",
        "Context",
        "Containers",
        "Components",
        "Data",
        "Flows",
        "CI/CD",
    ];
    let tab_ids: Vec<String> = (0..tabs.len()).map(|i| format!("tab{i}")).collect();
    let tab_refs: Vec<&str> = tab_ids.iter().map(String::as_str).collect();
    let mut nodes: Vec<(String, Value)> = vec![
        ("toggle".to_owned(), control("Button", "Architecture")),
        (
            "tabs".to_owned(),
            node(
                &json!({ "role": "TabList", "label": "Architecture diagrams" }),
                &tab_refs,
            ),
        ),
        (
            "outline".to_owned(),
            node(
                &json!({ "role": "Tree", "label": "Outline", "size_of_set": 2 }),
                &["sec", "row"],
            ),
        ),
        ("sec".to_owned(), tree_item("Services, 2", 1, 0, 2)),
        ("row".to_owned(), tree_item("api, service", 2, 1, 2)),
    ];
    for (id, label) in tab_ids.iter().zip(tabs) {
        nodes.push((id.clone(), control("Tab", label)));
    }
    let mut top = vec!["toggle", "tabs", "outline"];
    if containers {
        nodes.extend([
            (
                "canvas".to_owned(),
                node(
                    &json!({
                        "role": "Group",
                        "label": "Containers diagram: 9 parts, 11 links",
                        "on_action": ["Focus"]
                    }),
                    &["api", "worker"],
                ),
            ),
            ("api".to_owned(), control("Button", "api, service")),
            (
                "worker".to_owned(),
                control("Button", "worker, worker, approximate"),
            ),
            ("legend".to_owned(), control("Button", "Legend")),
            (
                "kind".to_owned(),
                control("Button", "Service or API, 1 part, highlight"),
            ),
            ("motion".to_owned(), control("Button", "Motion")),
            ("back".to_owned(), control("Button", "Back to the changes")),
        ]);
        top.extend(["canvas", "legend", "kind", "motion", "back"]);
    }
    let refs: Vec<(&str, Value)> = nodes
        .iter()
        .map(|(id, n)| (id.as_str(), n.clone()))
        .collect();
    tree(&refs, &top, None)
}

/// The demo's Containers diagram against its baseline of 30 days ago: a new part (with its age),
/// a changed one and a removed one on the canvas, the Since button, the legend's New entry and
/// its Fairly new group.
fn architecture_changes() -> Value {
    let mut t = architecture(false);
    let nodes = t["nodes"].as_object_mut().unwrap();
    nodes.insert(
        "canvas".to_owned(),
        node(
            &json!({
                "role": "Group",
                "label": "Containers diagram: 10 parts, 11 links",
                "on_action": ["Focus"]
            }),
            &["new", "changed", "removed"],
        ),
    );
    let parts = [
        (
            "new",
            "worker, worker, new since 30 days ago, added 3 days ago, approximate",
        ),
        ("changed", "Redis, cache, changed since 30 days ago"),
        (
            "removed",
            "Mailgun, external system, removed since 30 days ago",
        ),
    ];
    for (id, label) in parts {
        nodes.insert(id.to_owned(), control("Button", label));
    }
    nodes.insert(
        "since".to_owned(),
        control("Button", "Since: 30 days ago \u{b7} 4 changes"),
    );
    nodes.insert(
        "status-new".to_owned(),
        control("Button", "New, 2 parts, show only these"),
    );
    nodes.insert(
        "ages".to_owned(),
        node(
            &json!({ "role": "Group", "label": "Fairly new" }),
            &["age-week", "age-quarter"],
        ),
    );
    for (id, label) in [
        ("age-week", "\u{2264} 7 d"),
        ("age-quarter", "\u{2264} 90 d"),
    ] {
        nodes.insert(
            id.to_owned(),
            node(
                &json!({ "role": "Label", "label": label, "value": label }),
                &[],
            ),
        );
    }
    let top = nodes["root"]["children"].as_array_mut().unwrap();
    for id in ["canvas", "since", "status-new", "ages"] {
        top.push(json!(id));
    }
    t
}

/// The demo's Flows tab with its flows found: the flow picker, the sequence of the first flow
/// with two participants, and its steps as a numbered list.
fn architecture_flows() -> Value {
    let mut t = architecture(false);
    let nodes = t["nodes"].as_object_mut().unwrap();
    nodes.insert(
        "picker".to_owned(),
        node(
            &json!({ "role": "Group", "label": "Flow" }),
            &["pick-checkout", "pick-emails"],
        ),
    );
    nodes.insert("pick-checkout".to_owned(), control("Button", "Checkout"));
    nodes.insert("pick-emails".to_owned(), control("Button", "Order emails"));
    nodes.insert(
        "sequence".to_owned(),
        node(
            &json!({
                "role": "Group",
                "label": "Checkout, sequence diagram",
                "on_action": ["Focus"]
            }),
            &["web", "api", "steps"],
        ),
    );
    nodes.insert("web".to_owned(), control("Button", "web, frontend"));
    nodes.insert("api".to_owned(), control("Button", "api, service"));
    nodes.insert(
        "steps".to_owned(),
        node(
            &json!({ "role": "List", "label": "Checkout, Steps" }),
            &["step1", "step2"],
        ),
    );
    for (id, label) in [
        ("step1", "1. user to web: place the order"),
        ("step2", "2. web to api: POST /checkout"),
    ] {
        nodes.insert(
            id.to_owned(),
            node(&json!({ "role": "ListItem", "label": label }), &[]),
        );
    }
    let top = nodes["root"]["children"].as_array_mut().unwrap();
    for id in ["picker", "sequence"] {
        top.push(json!(id));
    }
    t
}

/// "Send these lines to Claude?" over the Flows tab, in its review state: the files that go as
/// check boxes with their line ranges (the second whole), the exact prompt shown with Hide
/// prompt, Cancel and Send, the focus in the dialog.
fn architecture_flows_consent() -> Value {
    let mut t = architecture(false);
    let nodes = t["nodes"].as_object_mut().unwrap();
    nodes.insert(
        "dialog".to_owned(),
        node(
            &json!({ "role": "Dialog", "label": "Send these lines to Claude?" }),
            &["file1", "file2", "prompt", "preview", "cancel", "send"],
        ),
    );
    nodes.insert(
        "prompt".to_owned(),
        node(
            &json!({ "role": "Document", "label": "Exact prompt, read-only, 6 lines" }),
            &[],
        ),
    );
    for (id, label) in [
        (
            "file1",
            "services/api/src/routes/orders.ts \u{b7} lines 5-18 \u{b7} about 260 tokens",
        ),
        (
            "file2",
            "services/worker/src/index.ts \u{b7} lines 1-6, the whole file \u{b7} about 90 tokens",
        ),
    ] {
        nodes.insert(id.to_owned(), control("CheckBox", label));
    }
    for (id, label) in [
        ("preview", "Hide prompt"),
        ("cancel", "Cancel"),
        ("send", "Send"),
    ] {
        nodes.insert(id.to_owned(), control("Button", label));
    }
    let top = nodes["root"]["children"].as_array_mut().unwrap();
    top.push(json!("dialog"));
    t["gpui_focus"] = json!("send");
    t
}

/// "Export architecture diagrams" in its Ready state: the three targets, the seven sections,
/// Cancel and Export, the focus on the dialog.
fn arch_export_dialog() -> Value {
    let controls = [
        (
            "docs",
            "RadioButton",
            "docs/architecture.md, linked from README.md",
        ),
        ("readme", "RadioButton", "README.md, as a section"),
        ("other", "RadioButton", "Another file…"),
        ("context", "CheckBox", "System context"),
        ("containers", "CheckBox", "Containers"),
        ("components", "CheckBox", "Components"),
        ("data", "CheckBox", "Data model"),
        ("flows", "CheckBox", "Key flows"),
        ("pipelines", "CheckBox", "CI/CD"),
        ("evidence", "CheckBox", "Evidence tables"),
        ("cancel", "Button", "Cancel"),
        ("export", "Button", "Export"),
    ];
    let ids: Vec<&str> = controls.iter().map(|(id, _, _)| *id).collect();
    let mut nodes = vec![(
        "d",
        node(
            &json!({ "role": "Dialog", "label": "Export architecture diagrams" }),
            &ids,
        ),
    )];
    nodes.extend(
        controls
            .iter()
            .map(|(id, role, label)| (*id, control(role, label))),
    );
    tree(&nodes, &["d"], Some("d"))
}

/// A dump that passes every rule.
fn passing() -> Value {
    json!({
        "format": FORMAT,
        "screens": [
            { "name": "start", "tree": start() },
            { "name": "repository", "tree": repository() },
            { "name": "palette", "tree": dialog("Command palette") },
            { "name": "merged-lanes", "tree": merged_lanes() },
            { "name": "palette-branches", "tree": palette_branches() },
            { "name": "dialog-keys", "tree": dialog("Keyboard shortcuts") },
            { "name": "worktree-menu", "tree": worktree_screen("worktree-menu") },
            { "name": "dialog-new-worktree", "tree": worktree_screen("dialog-new-worktree") },
            {
                "name": "dialog-new-worktree-existing",
                "tree": worktree_screen("dialog-new-worktree-existing"),
            },
            { "name": "dialog-remove-worktree", "tree": worktree_screen("dialog-remove-worktree") },
            { "name": "dialog-profile", "tree": profile_dialog(false) },
            { "name": "dialog-profile-error", "tree": profile_dialog(true) },
            {
                "name": "dialog-profile-ssh-error",
                "tree": profile_dialog_with(
                    Some("This public key does not belong to the private key above."),
                    false,
                ),
            },
            { "name": "dialog-profile-gpg", "tree": profile_dialog_with(None, true) },
            { "name": "confirm", "tree": dialog("Discard changes to a.rs?") },
            { "name": "toast", "tree": toast() },
            { "name": "opening", "tree": opening() },
            { "name": "merged-work", "tree": merged_work() },
            { "name": "changed-files-commit", "tree": changed_files(false) },
            { "name": "changed-files-wip", "tree": changed_files(true) },
            { "name": "changed-files-commit-hc", "tree": changed_files(false) },
            { "name": "analysis-impact", "tree": analysis_impact() },
            { "name": "analysis-ledger", "tree": analysis_ledger() },
            { "name": "analysis-tour", "tree": analysis_tour() },
            { "name": "analysis-consent", "tree": analysis_consent() },
            { "name": "analysis-settings", "tree": analysis_settings_cli() },
            { "name": "analysis-settings-key", "tree": analysis_settings(None) },
            { "name": "analysis-running", "tree": analysis_running() },
            { "name": "architecture", "tree": architecture(false) },
            { "name": "architecture-containers", "tree": architecture(true) },
            { "name": "dialog-arch-export", "tree": arch_export_dialog() },
            { "name": "architecture-changes", "tree": architecture_changes() },
            { "name": "architecture-flows", "tree": architecture_flows() },
            { "name": "architecture-flows-consent", "tree": architecture_flows_consent() },
            { "name": "diff-drawing", "tree": diff_drawing() },
            { "name": "imagination-gallery", "tree": imagination(false) },
            { "name": "imagination-editor", "tree": imagination(true) },
            { "name": "imagination-history", "tree": imagination_step("imagination-history") },
            { "name": "imagination-compare", "tree": imagination_step("imagination-compare") },
            { "name": "imagination-fill", "tree": imagination_step("imagination-fill") },
            { "name": "imagination-export", "tree": imagination_step("imagination-export") },
            { "name": "imagination-navigation", "tree": imagination_step("imagination-navigation") },
            { "name": "imagination-pen", "tree": imagination_step("imagination-pen") },
            { "name": "imagination-new", "tree": imagination_step("imagination-new") },
            { "name": "imagination-pages", "tree": imagination_step("imagination-pages") },
            { "name": "imagination-groups", "tree": imagination_step("imagination-groups") },
            { "name": "folder-home", "tree": folder_home() },
            { "name": "dialog-init", "tree": init_dialog() },
            { "name": "dialog-whats-new", "tree": whats_new_dialog() },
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
    assert_eq!(dump.screens.len(), 49);
    let (name, tree) = &dump.screens[1];
    assert_eq!(name, "repository");
    assert_eq!(tree.root.as_deref(), Some("root"));
    assert_eq!(tree.focus.as_deref(), Some("graph"));
    let graph = &tree.nodes["graph"];
    assert_eq!(graph.role, "List");
    assert_eq!(graph.size_of_set, Some(40));
    assert_eq!(graph.children, ["c1", "c2", "wip"]);
    let lanes = &tree.nodes["lanes"];
    assert_eq!(lanes.size_of_set, Some(2));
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
    // opening, palette, dialogs, the thirteen of the worktrees' menu and dialogs, the seventeen
    // of the profile editor, confirm, toast, the three
    // of merged-work, the two of merged-lanes, the four of Go to branch, the five of the
    // changed-files screens, the seventeen of the analysis screens, the thirty-one of
    // Architecture's (eleven of its two screens, seven of its Containers diagram and thirteen
    // of its Export dialog), the six of its changes screen, the five of its Flows tab and the nine
    // of the dialog that asks before lines are sent, the thirty-four of Imagination's,
    // the two of the diff pane's drawing, the ten of the folder home, the ten of the init dialog
    // and the nine of "What's new".
    assert_eq!(f.len(), 181, "{f:?}");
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
            "check-a11y: 49 screens, 388 nodes, {} rules, 0 problems, 0 known gaps",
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

#[test]
fn a_changed_files_tree_reports_its_size_levels_positions_and_active_row() {
    assert_eq!(messages(&findings(&passing())), Vec::<String>::new());
    let mut bad = changed_files(false);
    bad["nodes"]["r2"]["aria"]["level"] = json!(0);
    bad["nodes"]["r1"]["aria"]["position_in_set"] = json!(3);
    bad["nodes"]["c"]["aria"]
        .as_object_mut()
        .unwrap()
        .remove("size_of_set");
    bad["nodes"]["r1"]["aria"]["selected"] = json!(true);
    bad["nodes"]["r2"]["aria"]["selected"] = json!(true);
    bad["active_descendant_focus"] = json!("gone");
    let f = messages(&findings(&with_tree(
        passing(),
        "changed-files-commit",
        bad,
    )));
    let has = |part: &str| f.iter().any(|m| m.contains(part));
    assert!(has("reports no size of set"), "{f:?}");
    assert!(has("has no level"), "{f:?}");
    assert!(has("past its set size"), "{f:?}");
    assert!(has("2 selected items"), "{f:?}");
    assert!(has("active descendant gone"), "{f:?}");
    let tree = parse_tree(&changed_files(true)).unwrap();
    assert_eq!(tree.nodes["r2"].level, Some(2));
    let mut no_tree = changed_files(false);
    no_tree["nodes"]["c"]["aria"]["label"] = json!("Files");
    let f = messages(&findings(&with_tree(
        passing(),
        "changed-files-commit",
        no_tree,
    )));
    assert!(f.iter().any(|m| m.contains("no Tree named")), "{f:?}");
}

#[test]
fn the_default_settings_state_the_claude_code_status() {
    let dump = with_tree(
        passing(),
        "analysis-settings",
        analysis_dialog("Claude analysis settings", vec![]),
    );
    let f = messages(&findings(&dump));
    assert_eq!(f.len(), 1, "{f:?}");
}

#[test]
fn the_masked_api_key_field_must_expose_no_value() {
    let dump = with_tree(
        passing(),
        "analysis-settings-key",
        analysis_settings(Some("sk-ant-x")),
    );
    let f = messages(&findings(&dump));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("exposes its value"), "{f:?}");
    let empty = with_tree(
        passing(),
        "analysis-settings-key",
        analysis_dialog("Claude analysis settings", vec![]),
    );
    let f = messages(&findings(&empty));
    assert!(
        f.iter()
            .any(|m| m.contains("no text input named \"API key\"")),
        "{f:?}"
    );
}

#[test]
fn analysis_boards_need_their_lists_and_controls() {
    let dump = with_tree(passing(), "analysis-tour", analysis(vec![], None));
    let f = messages(&findings(&dump));
    assert_eq!(f.len(), 3, "{f:?}");
    let dump = with_tree(passing(), "analysis-impact", analysis(vec![], None));
    let f = messages(&findings(&dump));
    assert!(
        f.iter()
            .any(|m| m.contains("no List named \"Impact list\"")),
        "{f:?}"
    );
}

#[test]
fn imagination_screens_need_their_tab_canvas_and_pen_status() {
    let dump = with_tree(passing(), "imagination-editor", imagination(false));
    let found = messages(&findings(&dump));
    assert!(
        found
            .iter()
            .any(|m| m.starts_with("imagination-editor:") && m.contains("Canvas")),
        "{found:?}"
    );
    assert!(
        found.iter().any(|m| m.contains("Pen pressure")),
        "{found:?}"
    );
}

#[test]
fn the_profile_editor_needs_its_fields_buttons_and_error() {
    // Without the dialog's content: every field, the check box and both buttons are missing.
    let bare = with_tree(
        passing(),
        "dialog-profile",
        dialog("Profile and git identity"),
    );
    let f = messages(&findings(&bare));
    for name in [
        "Display name",
        "Name (user.name)",
        "Email (user.email)",
        "SSH key in ~/.ssh",
        "SSH private key",
        "Browse for the SSH private key",
        "SSH public key (.pub)",
        "Browse for the SSH public key",
        "Signing key",
        "Use this identity for git (writes your global git config)",
        "Save",
        "Cancel",
        "Alex Example, edit profile",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("dialog-profile:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    // The error screen needs its alert.
    let quiet = with_tree(passing(), "dialog-profile-error", profile_dialog(false));
    let f = messages(&findings(&quiet));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].starts_with("dialog-profile-error:"), "{f:?}");
    assert!(f[0].contains("Alert"), "{f:?}");
    // The old single signing key field is gone from every profile screen.
    let f = messages(&findings(&passing()));
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn the_ssh_error_screen_needs_its_alert() {
    let quiet = with_tree(
        passing(),
        "dialog-profile-ssh-error",
        profile_dialog_with(None, false),
    );
    let f = messages(&findings(&quiet));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].starts_with("dialog-profile-ssh-error:"), "{f:?}");
    assert!(f[0].contains("This public key does not belong"), "{f:?}");
}

#[test]
fn the_gpg_screen_needs_its_field() {
    let without = with_tree(
        passing(),
        "dialog-profile-gpg",
        profile_dialog_with(None, false),
    );
    let f = messages(&findings(&without));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].starts_with("dialog-profile-gpg:"), "{f:?}");
    assert!(f[0].contains("GPG key id (user.signingkey)"), "{f:?}");
}

#[test]
fn the_worktree_screens_need_their_names() {
    for (screen, name) in [
        ("worktree-menu", "Remove…"),
        ("dialog-new-worktree", "Starts at"),
        ("dialog-new-worktree-existing", "checked out in"),
        ("dialog-remove-worktree", "1 changed file"),
    ] {
        let dump = with_tree(passing(), screen, dialog("Something else"));
        let found = messages(&findings(&dump));
        assert!(
            found
                .iter()
                .any(|m| m.starts_with(screen) && m.contains(name)),
            "{screen}: {found:?}"
        );
    }
}

#[test]
fn the_folder_home_needs_its_cards_header_and_status() {
    let bare = with_tree(passing(), "folder-home", start());
    let f = messages(&findings(&bare));
    for name in [
        "Open sketchbook",
        "Initialize git…",
        "Reveal folder",
        "not a git repository",
        "Not a git repository",
        "Initialize git\")",
        "Initialize…",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("folder-home:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
}

#[test]
fn the_folder_home_needs_its_repositories_list_row_name_and_open_button() {
    let bare = with_tree(passing(), "folder-home", start());
    let f = messages(&findings(&bare));
    for name in [
        "no List named \"Repositories in sketches\"",
        "last commit fix login, 2 days ago",
        "Open all ",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("folder-home:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
}

#[test]
fn the_repositories_list_needs_its_size_names_and_positions() {
    // A list that reports no size, a row without a name and two rows at one position.
    let mut tree = folder_home();
    let nodes = tree["nodes"].as_object_mut().unwrap();
    nodes["repos"]["aria"]
        .as_object_mut()
        .unwrap()
        .remove("size_of_set");
    nodes["repo-2"]["aria"]["label"] = json!("");
    nodes["repo-1"]["aria"]["position_in_set"] = json!(0);
    let f = messages(&findings(&with_tree(passing(), "folder-home", tree)));
    let f: Vec<_> = f.iter().filter(|m| m.starts_with("folder-home:")).collect();
    assert!(
        f.iter().any(|m| m.contains("reports no size of set")),
        "{f:?}"
    );

    let mut tree = folder_home();
    let nodes = tree["nodes"].as_object_mut().unwrap();
    nodes["repo-2"]["aria"]["label"] = json!("");
    nodes["repo-1"]["aria"]["position_in_set"] = json!(0);
    nodes["repo-0"]["aria"]["selected"] = json!(true);
    nodes["repo-1"]["aria"]["selected"] = json!(true);
    let f = messages(&findings(&with_tree(passing(), "folder-home", tree)));
    let f: Vec<_> = f.iter().filter(|m| m.starts_with("folder-home:")).collect();
    assert!(f.iter().any(|m| m.contains("unnamed")), "{f:?}");
    assert!(f.iter().any(|m| m.contains("repeats position 0")), "{f:?}");
    assert!(f.iter().any(|m| m.contains("selected")), "{f:?}");
}

#[test]
fn the_init_dialog_needs_its_fields_check_boxes_and_buttons() {
    let bare = with_tree(
        passing(),
        "dialog-init",
        dialog("Initialize git repository"),
    );
    let f = messages(&findings(&bare));
    for name in [
        "Folder ",
        "Default branch",
        ".gitignore",
        "Add a README.md",
        "Add a licence",
        "Licence",
        "Make a first commit (as ",
        "Initialize",
        "Cancel",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("dialog-init:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    // Not named as the init dialog.
    let other = with_tree(passing(), "dialog-init", {
        let mut t = init_dialog();
        t["nodes"]["d"]["aria"]["label"] = json!("Init");
        t
    });
    let f = messages(&findings(&other));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("Initialize git repository"), "{f:?}");
}

#[test]
fn the_architecture_screens_need_the_toolbar_button_the_diagram_tabs_and_the_outline() {
    for screen in [
        "architecture",
        "architecture-containers",
        "architecture-changes",
    ] {
        let bare = with_tree(passing(), screen, start());
        let f = messages(&findings(&bare));
        for name in [
            "no Button named Is(\"Architecture\")",
            "no TabList named Is(\"Architecture diagrams\")",
            "no Tab named Is(\"Overview\")",
            "no Tab named Is(\"Context\")",
            "no Tab named Is(\"Containers\")",
            "no Tab named Is(\"Components\")",
            "no Tab named Is(\"Data\")",
            "no Tab named Is(\"Flows\")",
            "no Tab named Is(\"CI/CD\")",
            "no Tree named Is(\"Outline\")",
            "no TreeItem named Is(\"api, service\")",
        ] {
            assert!(
                f.iter()
                    .any(|m| m.starts_with(&format!("{screen}:")) && m.contains(name)),
                "{screen}: {name}: {f:?}"
            );
        }
    }
}

#[test]
fn the_changes_screen_needs_statuses_ages_the_since_button_and_the_legend() {
    let bare = with_tree(passing(), "architecture-changes", architecture(false));
    let f = messages(&findings(&bare));
    for name in [
        "no Button named Contains(\"new since 30 days ago, added \")",
        "no Button named Contains(\"removed since 30 days ago\")",
        "no Button named Contains(\"changed since 30 days ago\")",
        "no Button named Is(\"Since: 30 days ago \u{b7} 4 changes\")",
        "no Button named Is(\"New, 2 parts, show only these\")",
        "no Label named Is(\"\u{2264} 90 d\")",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("architecture-changes:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    assert_eq!(f.len(), 6, "{f:?}");
}

#[test]
fn a_new_part_that_leaves_out_its_status_or_its_age_fails() {
    for (part, label, missing) in [
        (
            "new",
            "worker, worker, approximate",
            "new since 30 days ago, added ",
        ),
        (
            "new",
            "worker, worker, new since 30 days ago",
            "new since 30 days ago, added ",
        ),
        (
            "removed",
            "Mailgun, external system",
            "removed since 30 days ago",
        ),
        ("changed", "Redis, cache", "changed since 30 days ago"),
    ] {
        let mut t = architecture_changes();
        t["nodes"][part]["aria"]["label"] = json!(label);
        let f = messages(&findings(&with_tree(passing(), "architecture-changes", t)));
        assert_eq!(f.len(), 1, "{label}: {f:?}");
        assert!(f[0].contains(missing), "{label}: {f:?}");
    }
}

#[test]
fn a_since_button_or_a_legend_entry_that_loses_its_words_fails() {
    for (id, label, missing) in [
        ("since", "Since", "Since: 30 days ago"),
        ("since", "30 days ago, 4 changes", "Since: 30 days ago"),
        ("status-new", "New", "New, 2 parts, show only these"),
        (
            "status-new",
            "New, 2 parts, highlight",
            "New, 2 parts, show only these",
        ),
        ("age-quarter", "", "\u{2264} 90 d"),
    ] {
        let mut t = architecture_changes();
        t["nodes"][id]["aria"]["label"] = json!(label);
        let f = messages(&findings(&with_tree(passing(), "architecture-changes", t)));
        assert!(
            f.iter()
                .any(|m| m.starts_with("architecture-changes:") && m.contains(missing)),
            "{label}: {f:?}"
        );
    }
}

#[test]
fn the_containers_screen_needs_its_canvas_named_parts_legend_and_motion_chip() {
    let bare = with_tree(passing(), "architecture-containers", architecture(false));
    let f = messages(&findings(&bare));
    for name in [
        "no Group named StartsWith(\"Containers diagram: \")",
        "no Button named Is(\"api, service\")",
        "no Button named EndsWith(\", approximate\")",
        "no Button named Is(\"Legend\")",
        "no Button named Is(\"Service or API, 1 part, highlight\")",
        "no Button or ToggleButton named Is(\"Motion\")",
        "no Button named Is(\"Back to the changes\")",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("architecture-containers:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    assert_eq!(f.len(), 7, "{f:?}");
    // A part whose name leaves out its kind, and an inferred part that does not say so.
    let mut t = architecture(true);
    t["nodes"]["api"]["aria"]["label"] = json!("api");
    t["nodes"]["worker"]["aria"]["label"] = json!("worker, worker");
    let f = messages(&findings(&with_tree(
        passing(),
        "architecture-containers",
        t,
    )));
    assert_eq!(f.len(), 2, "{f:?}");
    assert!(f.iter().any(|m| m.contains("api, service")), "{f:?}");
    assert!(f.iter().any(|m| m.contains("approximate")), "{f:?}");
}

#[test]
fn the_details_of_a_selected_part_end_with_a_named_button_back_to_the_changes() {
    // The screen as the dump writes it passes.
    let f = messages(&findings(&with_tree(
        passing(),
        "architecture-containers",
        architecture(true),
    )));
    assert!(f.is_empty(), "{f:?}");
    // With a button that says something else, it fails.
    for label in ["Back", "Clear the selection"] {
        let mut t = architecture(true);
        t["nodes"]["back"]["aria"]["label"] = json!(label);
        let f = messages(&findings(&with_tree(
            passing(),
            "architecture-containers",
            t,
        )));
        assert_eq!(f.len(), 1, "{label}: {f:?}");
        assert!(
            f[0].starts_with("architecture-containers:")
                && f[0].contains("no Button named Is(\"Back to the changes\")"),
            "{label}: {f:?}"
        );
    }
}

#[test]
fn the_flows_screen_needs_its_sequence_numbered_steps_participants_and_picker() {
    // The screen as the dump writes it passes; without its flow, each name is asked for.
    let f = messages(&findings(&passing()));
    assert!(f.is_empty(), "{f:?}");
    let bare = with_tree(passing(), "architecture-flows", architecture(false));
    let f = messages(&findings(&bare));
    for name in [
        "no Group named Is(\"Checkout, sequence diagram\")",
        "no List named Is(\"Checkout, Steps\")",
        "no ListItem named Is(\"2. web to api: POST /checkout\")",
        "no Button named Is(\"api, service\")",
        "no Group named Is(\"Flow\")",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("architecture-flows:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    assert_eq!(f.len(), 5, "{f:?}");
}

#[test]
fn a_step_or_a_participant_that_loses_its_words_fails() {
    for (id, label, missing) in [
        ("steps", "Steps", "Checkout, Steps"),
        ("step2", "web to api: POST /checkout", "2. web to api"),
        ("step2", "2. POST /checkout", "2. web to api"),
        ("api", "api", "api, service"),
        ("picker", "Pick a flow", "Is(\"Flow\")"),
        ("sequence", "Checkout", "Checkout, sequence diagram"),
    ] {
        let mut t = architecture_flows();
        t["nodes"][id]["aria"]["label"] = json!(label);
        let f = messages(&findings(&with_tree(passing(), "architecture-flows", t)));
        assert_eq!(f.len(), 1, "{label}: {f:?}");
        assert!(
            f[0].starts_with("architecture-flows:") && f[0].contains(missing),
            "{label}: {f:?}"
        );
    }
    // An item of the list without a name is an interactive node without one.
    let mut t = architecture_flows();
    t["nodes"]["step1"]["aria"]["label"] = json!("");
    let f = messages(&findings(&with_tree(passing(), "architecture-flows", t)));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("unnamed ListItem"), "{f:?}");
}

#[test]
fn the_flows_consent_dialog_needs_its_title_files_and_buttons() {
    let f = messages(&findings(&passing()));
    assert!(f.is_empty(), "{f:?}");
    // Without the dialog.
    let bare = with_tree(passing(), "architecture-flows-consent", architecture(false));
    let f = messages(&findings(&bare));
    for name in [
        "no Dialog",
        "no Dialog named Is(\"Send these lines to Claude?\")",
        "no CheckBox named StartsWith(\"services/api/src/routes/orders.ts \u{b7} lines \")",
        "no CheckBox named Contains(\", the whole file \u{b7} \")",
        "no Document named StartsWith(\"Exact prompt, read-only, \")",
        "no Button named Is(\"Hide prompt\")",
        "no Button named Is(\"Cancel\")",
        "no Button named Is(\"Send\")",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("architecture-flows-consent:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    // The old dialog's title, a file that is not a check box, a button with another name.
    for (id, label, missing) in [
        (
            "dialog",
            "Send this change to Claude?",
            "Send these lines to Claude?",
        ),
        ("send", "Analyse", "Is(\"Send\")"),
        ("preview", "Preview exact prompt", "Is(\"Hide prompt\")"),
        ("prompt", "Prompt", "Exact prompt, read-only, "),
        (
            "file2",
            "services/worker/src/index.ts \u{b7} lines 1-6 \u{b7} about 90 tokens",
            "the whole file",
        ),
        ("cancel", "Close", "Is(\"Cancel\")"),
    ] {
        let mut t = architecture_flows_consent();
        t["nodes"][id]["aria"]["label"] = json!(label);
        let f = messages(&findings(&with_tree(
            passing(),
            "architecture-flows-consent",
            t,
        )));
        assert_eq!(f.len(), 1, "{label}: {f:?}");
        assert!(
            f[0].starts_with("architecture-flows-consent:") && f[0].contains(missing),
            "{label}: {f:?}"
        );
    }
    let mut t = architecture_flows_consent();
    t["nodes"]["file1"]["aria"]["role"] = json!("Button");
    let f = messages(&findings(&with_tree(
        passing(),
        "architecture-flows-consent",
        t,
    )));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("no CheckBox named"), "{f:?}");
    // The analysis' wording about whole files is never in the flows dialog.
    let mut t = architecture_flows_consent();
    t["nodes"]["dialog"]["children"]
        .as_array_mut()
        .unwrap()
        .push(json!("fact"));
    t["nodes"]["fact"] = node(
        &json!({ "role": "Group", "label": "Files sent: 2 (6.2 KiB of numbered lines, never whole files)" }),
        &[],
    );
    let f = messages(&findings(&with_tree(
        passing(),
        "architecture-flows-consent",
        t,
    )));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("never whole files"), "{f:?}");
    // The focus must be in the dialog.
    let mut t = architecture_flows_consent();
    t["gpui_focus"] = json!("toggle");
    let f = messages(&findings(&with_tree(
        passing(),
        "architecture-flows-consent",
        t,
    )));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("the focus is not in the dialog"), "{f:?}");
}

#[test]
fn the_export_dialog_needs_its_targets_sections_and_buttons() {
    let bare = with_tree(
        passing(),
        "dialog-arch-export",
        dialog("Export architecture diagrams"),
    );
    let f = messages(&findings(&bare));
    for name in [
        "docs/architecture.md, linked from README.md",
        "README.md, as a section",
        "Another file…",
        "System context",
        "Containers",
        "Components",
        "Data model",
        "Key flows",
        "CI/CD",
        "Evidence tables",
        "Cancel",
        "Export\")",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("dialog-arch-export:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    // Named otherwise, and without the focus.
    let mut t = arch_export_dialog();
    t["nodes"]["d"]["aria"]["label"] = json!("Export");
    t["gpui_focus"] = json!(null);
    let f = messages(&findings(&with_tree(passing(), "dialog-arch-export", t)));
    assert!(
        f.iter().any(|m| m.contains("Export architecture diagrams")),
        "{f:?}"
    );
    assert!(
        f.iter()
            .any(|m| m.contains("the focus is not in the dialog")),
        "{f:?}"
    );
}

#[test]
fn the_whats_new_dialog_needs_its_title_groups_items_and_close_buttons() {
    let bare = with_tree(
        passing(),
        "dialog-whats-new",
        dialog("What's new in Gitaverse"),
    );
    let f = messages(&findings(&bare));
    for name in [
        "Heading",
        "List",
        "\"New\"",
        "\"Fixed\"",
        "Open any folder, even without git. ",
        "Updated: ",
        "See all shortcuts: The shortcuts sheet is readable",
        "Close what's new",
        "\"Close\"",
    ] {
        assert!(
            f.iter()
                .any(|m| m.starts_with("dialog-whats-new:") && m.contains(name)),
            "{name}: {f:?}"
        );
    }
    // A group still headed by a changelog heading fails.
    let old = with_tree(passing(), "dialog-whats-new", {
        let mut t = whats_new_dialog();
        t["nodes"]["hn"]["aria"]["label"] = json!("Added");
        t
    });
    let f = messages(&findings(&old));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("\"New\""), "{f:?}");
    // Not named by its title.
    let other = with_tree(passing(), "dialog-whats-new", {
        let mut t = whats_new_dialog();
        t["nodes"]["d"]["aria"]["label"] = json!("Release notes");
        t
    });
    let f = messages(&findings(&other));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("What's new in Gitaverse"), "{f:?}");
}

#[test]
fn the_branch_bar_is_a_list_of_rows_named_after_their_branches() {
    let mut t = repository();
    t["nodes"]["lanes"]["aria"]["label"] = json!("Lanes");
    let f = messages(&findings(&with_tree(passing(), "repository", t)));
    assert!(
        f.iter()
            .any(|m| m.contains("no List named \"Branch lanes\"")),
        "{f:?}"
    );
    let mut t = repository();
    t["nodes"]["l1"]["aria"]["label"] = json!("lane 2");
    let f = messages(&findings(&with_tree(passing(), "repository", t)));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("no ListItem named Is(\"develop\")"), "{f:?}");
    let mut t = merged_lanes();
    t["nodes"]["l1"]["aria"]["label"] = json!("merged");
    let f = messages(&findings(&with_tree(passing(), "merged-lanes", t)));
    assert_eq!(f.len(), 1, "{f:?}");
}

#[test]
fn no_node_may_be_called_deleted_branch() {
    let mut t = merged_lanes();
    t["nodes"]["l1"]["aria"]["label"] = json!("deleted branch");
    let f = messages(&findings(&with_tree(passing(), "merged-lanes", t)));
    assert!(
        f.iter().any(
            |m| m.starts_with("merged-lanes: ListItem \"deleted branch\" (node l1)")
                && m.contains("is named Contains(\"deleted branch\")")
        ),
        "{f:?}"
    );
    let mut t = repository();
    t["nodes"]["b"]["aria"]["label"] = json!("Branch deleted branch");
    let f = messages(&findings(&with_tree(passing(), "repository", t)));
    assert!(f.iter().any(|m| m.contains("is named")), "{f:?}");
    // The rule itself: a tree without such a name passes, one with it fails.
    let clean = parse_dump(&passing().to_string()).unwrap();
    let (_, tree) = &clean.screens[1];
    let mut gaps = Vec::new();
    let clean_problems = check_tree(
        tree,
        Expect::NoNode(Name::Contains("deleted branch")),
        &mut gaps,
    );
    assert_eq!(clean_problems, Vec::<String>::new());
    let named_main = check_tree(tree, Expect::NoNode(Name::Is("main")), &mut gaps);
    assert_eq!(named_main.len(), 1, "{named_main:?}");
}

#[test]
fn go_to_branch_is_a_named_dialog_with_its_query_and_branches() {
    let mut t = palette_branches();
    t["nodes"]["d"]["aria"]["label"] = json!("Command palette");
    let f = messages(&findings(&with_tree(passing(), "palette-branches", t)));
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(
        f[0].contains("no Dialog named Is(\"Go to branch\")"),
        "{f:?}"
    );
    let mut t = palette_branches();
    t["nodes"]["q"]["aria"]["label"] = json!("Type a command, branch, file or setting");
    let f = messages(&findings(&with_tree(passing(), "palette-branches", t)));
    assert_eq!(f.len(), 1, "{f:?}");
    let mut t = palette_branches();
    t["nodes"]["o"]["aria"]["label"] = json!("develop");
    let f = messages(&findings(&with_tree(passing(), "palette-branches", t)));
    assert_eq!(f.len(), 1, "{f:?}");
}
