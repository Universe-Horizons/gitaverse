//! The left panel's tree, computed from the state without GPUI (TS `LeftPanel.tsx`:
//! `buildSections`, `buildRealSections`, `grouped`, `branchRow` and the filter).
//!
//! A [`Section`] is a collapsible group (Worktrees, Local, Remote, Pull requests, Tags, Stashes
//! and, in the demo, Submodules) of [`Row`]s. What a click does is data ([`RowAction`]),
//! resolved against the state when the tree is built, as the TS closures captured it; the view
//! runs it on the store ([`crate::left_panel`]).

use std::cmp::Ordering;
use std::collections::HashSet;

use gitaverse_ui_model::demo::lane;
use gitaverse_ui_model::graph::head_of;
use gitaverse_ui_model::worktrees::{MAIN_FOLDER_SECTION, WORKTREES_SECTION};
use gitaverse_ui_model::{AppState, BranchRef, Worktree};
use gitaverse_ui_theme::IconName;

/// The indent of a top-level row, in pixels (TS `paddingLeft: 14`).
pub const INDENT: u16 = 14;
/// The extra indent of a row inside a folder (TS `base + 16`).
pub const INDENT_STEP: u16 = 16;

/// What the Worktrees section says while the repository has only its main folder.
pub const NO_WORKTREES: &str = "Work on two branches at once, each in its own folder.";
/// The link under it.
pub const NEW_WORKTREE_LINK: &str = "New worktree…";
/// What a branch without an upstream says after its name.
const ONLY_LOCAL: &str = "local";

/// The CSS colour strings the rows use (the view resolves them with
/// `gitaverse_ui_theme::css_color`).
pub mod color {
    /// `var(--faint)`.
    pub const FAINT: &str = "var(--faint)";
    /// `var(--muted)`.
    pub const MUTED: &str = "var(--muted)";
    /// `var(--warn)`.
    pub const WARN: &str = "var(--warn)";
    /// `var(--accent)`.
    pub const ACCENT: &str = "var(--accent)";
    /// `var(--del)`.
    pub const DEL: &str = "var(--del)";
}

/// What clicking a row, a row tool or a section action does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowAction {
    /// Select a commit (TS `store.select`).
    Select(String),
    /// Check out a demo lane (TS `store.checkout`).
    Checkout(usize),
    /// Check out a branch of a real repository by name (TS `store.checkoutBranch`).
    CheckoutBranch(String),
    /// Show the pull request in the right panel (TS `set({ rp: 'pr', rightOpen: true })`).
    OpenPullRequest,
    /// Show a toast (TS `store.toast(msg, { icon })`).
    Toast {
        /// The message.
        msg: String,
        /// A Material Symbols icon name.
        icon: Option<String>,
    },
    /// Hide or show a lane in the graph.
    ToggleHidden(usize),
    /// Show only this lane, or every lane again.
    ToggleSolo(usize),
    /// Pop a stash.
    Pop(usize),
    /// Drop a stash.
    DropStash(usize),
    /// Open the create-branch dialog at the selection.
    NewBranchHere,
    /// Fetch all remotes.
    Fetch,
    /// Stash all changes.
    Stash,
    /// Open the worktree in this folder in its tab (Rust addition, F-066).
    OpenWorktree(String),
    /// Open the "New worktree" dialog.
    NewWorktree,
}

impl RowAction {
    fn toast(msg: impl Into<String>, icon: Option<&str>) -> Self {
        Self::Toast {
            msg: msg.into(),
            icon: icon.map(str::to_owned),
        }
    }
}

/// The menu of a row: a right click or Shift+F10 opens it (Rust addition, F-066).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowMenu {
    /// Of the worktree in this folder.
    Worktree(String),
    /// Of a branch of a real repository.
    Branch {
        /// Its name, without its remote's.
        name: String,
        /// Its remote; `None` for a local one.
        remote: Option<String>,
    },
    /// Of a branch lane of the demo.
    Lane(usize),
}

/// A small button at the end of a row (hide, solo, pop, drop).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowTool {
    /// The glyph.
    pub icon: IconName,
    /// Its tooltip; the accessible name is `<title>: <row label>`.
    pub title: String,
    /// Its colour (a CSS colour string).
    pub color: String,
    /// It has changed the graph (a hidden or a solo branch): it shows also where the panel has
    /// room for the name only.
    pub on: bool,
    /// What it does.
    pub action: RowAction,
}

/// The marks of a worktree's row (Rust addition, F-066); the row's tooltip says them in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeMarks {
    /// The tab in front shows it.
    pub shown: bool,
    /// Its changed files.
    pub changes: u32,
    /// It is locked.
    pub locked: bool,
    /// Its folder can't be used.
    pub missing: bool,
}

/// A row of the tree (TS `Row`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the TS row's flags, field for field (rust-coding-standards.md §15.3)"
)]
pub struct Row {
    /// Stable key (element id).
    pub key: String,
    /// Left padding in pixels.
    pub indent: u16,
    /// The glyph.
    pub icon: IconName,
    /// The filled glyph variant.
    pub fill: bool,
    /// The glyph colour (a CSS colour string: a lane colour or a token).
    pub icon_color: String,
    /// The text.
    pub label: String,
    /// The length in bytes of the start of a worktree's name that is the main folder's name: it
    /// tells no rows apart, so it is drawn quiet and cut first. 0 on every other row.
    pub shared_start: usize,
    /// Bold (the checked-out branch).
    pub bold: bool,
    /// Text on the right (`↑1 ↓0`, `local`, `#42`).
    pub meta: String,
    /// The colour of `meta` (a CSS colour string).
    pub meta_color: String,
    /// Drawn faded (a lane hidden from the graph).
    pub dim: bool,
    /// The tooltip; the label when absent.
    pub title: Option<String>,
    /// A folder heading (not focusable, not counted).
    pub folder: bool,
    /// The buttons at the end.
    pub tools: Vec<RowTool>,
    /// Click (and Enter).
    pub on_click: Option<RowAction>,
    /// Double-click.
    pub on_double: Option<RowAction>,
    /// The lane highlighted in the graph while the pointer is over the row.
    pub hover_lane: Option<usize>,
    /// Its menu.
    pub menu: Option<RowMenu>,
    /// A branch that another worktree uses: a small worktree mark.
    pub elsewhere: bool,
    /// A worktree's marks; `None` on every other row.
    pub worktree: Option<WorktreeMarks>,
}

impl Row {
    /// The tooltip (TS `title ?? label`).
    pub fn tooltip(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.label)
    }

    /// The accessible name of one of its tools (TS `aria-label`).
    pub fn tool_label(&self, tool: &RowTool) -> String {
        format!("{}: {}", tool.title, self.label)
    }
}

/// A collapsible group of rows (TS `Section`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The title.
    pub title: &'static str,
    /// The key in `AppState::collapsed`: the title, unless the section says otherwise.
    pub key: &'static str,
    /// The glyph of its action button.
    pub action: IconName,
    /// The action's tooltip and accessible name.
    pub action_title: &'static str,
    /// What the action does.
    pub on_action: RowAction,
    /// The rows, unfiltered.
    pub rows: Vec<Row>,
}

impl Section {
    /// The count next to the title: rows that are not folders, before filtering.
    pub fn count(&self) -> usize {
        self.rows.iter().filter(|r| !r.folder).count()
    }

    /// Whether the section is open (TS `!s.collapsed[title]`). Until the user opens or closes it,
    /// that of the worktrees is open when there is more than the main folder: above dozens of
    /// branches it takes no more than a line for nothing.
    pub fn is_open(&self, s: &AppState) -> bool {
        match s.collapsed.get(self.key) {
            Some(collapsed) => !collapsed,
            None => self.key != MAIN_FOLDER_SECTION,
        }
    }

    /// The rows matching the panel filter (case-insensitive substring of the label, or of the
    /// branch of a worktree; TS `toLowerCase().includes`), all of them when the filter is empty.
    pub fn visible_rows(&self, filter: &str) -> Vec<&Row> {
        let fl = filter.to_lowercase();
        self.rows
            .iter()
            .filter(|r| {
                r.label.to_lowercase().contains(&fl)
                    || (r.worktree.is_some() && r.meta.to_lowercase().contains(&fl))
            })
            .collect()
    }
}

fn row(key: impl Into<String>, icon: IconName, label: impl Into<String>) -> Row {
    Row {
        key: key.into(),
        indent: INDENT,
        icon,
        fill: false,
        icon_color: color::MUTED.to_owned(),
        label: label.into(),
        shared_start: 0,
        bold: false,
        meta: String::new(),
        meta_color: color::MUTED.to_owned(),
        dim: false,
        title: None,
        folder: false,
        tools: Vec::new(),
        on_click: None,
        on_double: None,
        hover_lane: None,
        menu: None,
        elsewhere: false,
        worktree: None,
    }
}

/// The mark of a branch row, and its words, when another worktree uses the branch. The
/// mark takes the place of "local", so that the name keeps its width in a narrow panel.
fn mark_elsewhere(s: &AppState, branch: &str, mut row: Row) -> Row {
    if let Some(w) = s.worktree_of_branch(branch) {
        row.elsewhere = true;
        if row.meta == ONLY_LOCAL {
            row.meta.clear();
        }
        row.title = Some(format!("{}\nIt is {}", row.tooltip(), w.used_here()));
    }
    row
}

/// The row of a worktree: its folder's name, the branch or commit at the right, and its marks.
/// `main` is the name of the main folder, with which those of the others often begin.
fn worktree_row(w: &Worktree, main: &str) -> Row {
    let rest = w.name().strip_prefix(main);
    let marks = WorktreeMarks {
        shown: w.is_current,
        changes: w.changes.unwrap_or_default(),
        locked: w.locked,
        missing: w.missing.is_some(),
    };
    Row {
        shared_start: if rest.is_some_and(|rest| !rest.is_empty()) {
            main.len()
        } else {
            0
        },
        bold: marks.shown,
        meta: w.place(),
        title: Some(w.tooltip()),
        on_click: Some(RowAction::OpenWorktree(w.path.clone())),
        menu: Some(RowMenu::Worktree(w.path.clone())),
        worktree: Some(marks),
        ..row(worktree_key(&w.path), IconName::Worktree, w.name())
    }
}

/// The key of the row of the worktree in the folder `path`.
pub(crate) fn worktree_key(path: &str) -> String {
    format!("wt:{path}")
}

/// The section of the repository's worktrees: a row for each, the main folder first. It is the
/// first section, since below dozens of branches nobody would see it.
fn worktrees_section(s: &AppState) -> Section {
    let rows = s.worktree_rows().unwrap_or_default().list;
    let main = rows.iter().find(|w| w.is_main).map_or("", Worktree::name);
    Section {
        title: "Worktrees",
        key: if rows.len() > 1 {
            WORKTREES_SECTION
        } else {
            MAIN_FOLDER_SECTION
        },
        action: IconName::Add,
        action_title: "New worktree",
        on_action: RowAction::NewWorktree,
        rows: rows.iter().map(|w| worktree_row(w, main)).collect(),
    }
}

/// A folder heading (TS `folder`).
fn folder(name: &str, indent: u16) -> Row {
    Row {
        indent,
        icon_color: color::FAINT.to_owned(),
        folder: true,
        ..row(format!("f-{name}"), IconName::Folder, name)
    }
}

/// The hide and solo buttons of a branch row with a lane.
fn lane_tools(s: &AppState, li: usize) -> Vec<RowTool> {
    let hidden = s.hidden.get(&li) == Some(&true);
    let solo = s.solo == Some(li);
    vec![
        RowTool {
            icon: if hidden {
                IconName::VisibilityOff
            } else {
                IconName::Visibility
            },
            title: if hidden {
                "Show in graph"
            } else {
                "Hide in graph"
            }
            .to_owned(),
            color: if hidden { color::WARN } else { color::FAINT }.to_owned(),
            on: hidden,
            action: RowAction::ToggleHidden(li),
        },
        RowTool {
            icon: IconName::MyLocation,
            title: if solo {
                "Unsolo"
            } else {
                "Solo — show only this branch"
            }
            .to_owned(),
            color: if solo { color::ACCENT } else { color::FAINT }.to_owned(),
            on: solo,
            action: RowAction::ToggleSolo(li),
        },
    ]
}

/// `↑a ↓b` when the branch has an upstream and differs from it, empty when even, `local`
/// without an upstream.
fn ahead_behind_meta(has_upstream: bool, ahead: u32, behind: u32) -> String {
    if !has_upstream {
        ONLY_LOCAL.to_owned()
    } else if ahead > 0 || behind > 0 {
        format!("↑{ahead} ↓{behind}")
    } else {
        String::new()
    }
}

/// The row of demo lane `li` (TS `branchRow`).
fn branch_row(s: &AppState, li: usize, indent: u16) -> Row {
    let Some(l) = s.lanes.get(li) else {
        return Row {
            indent,
            icon_color: String::new(),
            meta_color: String::new(),
            ..row(format!("b{li}"), IconName::FiberManualRecord, "")
        };
    };
    let is_head = li == s.head;
    let label = l.name.rsplit('/').next().unwrap_or(&l.name);
    let conflict = if l.conflict.is_some() {
        " — conflicts with main in 1 file"
    } else {
        ""
    };
    let r = Row {
        indent,
        fill: true,
        icon_color: l.color.clone(),
        bold: is_head,
        meta: ahead_behind_meta(l.up.is_some(), l.ahead, l.behind),
        meta_color: if l.behind > 0 {
            color::WARN
        } else {
            color::MUTED
        }
        .to_owned(),
        dim: s.hidden.get(&li) == Some(&true),
        title: Some(format!("{}{conflict}", l.name)),
        tools: lane_tools(s, li),
        on_click: head_of(&s.commits, li).map(|c| RowAction::Select(c.id.clone())),
        on_double: Some(RowAction::Checkout(li)),
        menu: Some(RowMenu::Lane(li)),
        hover_lane: Some(li),
        ..row(
            format!("b{li}"),
            if is_head {
                IconName::CheckCircle
            } else {
                IconName::FiberManualRecord
            },
            label,
        )
    };
    mark_elsewhere(s, &l.name, r)
}

/// The stash rows (the same in the demo and real repositories, apart from the click).
fn stash_rows(s: &AppState, select: impl Fn(&str) -> RowAction) -> Vec<Row> {
    s.stashes
        .iter()
        .enumerate()
        .map(|(i, st)| Row {
            title: Some(format!("stash@{{{i}}}")),
            on_click: Some(select(&st.base)),
            tools: vec![
                RowTool {
                    icon: IconName::Unarchive,
                    title: "Pop".to_owned(),
                    color: color::FAINT.to_owned(),
                    on: false,
                    action: RowAction::Pop(i),
                },
                RowTool {
                    icon: IconName::Delete,
                    title: "Drop".to_owned(),
                    color: color::FAINT.to_owned(),
                    on: false,
                    action: RowAction::DropStash(i),
                },
            ],
            ..row(format!("s{i}-{}", st.msg), IconName::Inventory2, &st.msg)
        })
        .collect()
}

/// The sections of the demo repository (TS `buildSections`).
pub fn demo_sections(s: &AppState) -> Vec<Section> {
    let remote_branch = |li: usize| Row {
        indent: INDENT + INDENT_STEP,
        on_click: s
            .lanes
            .get(li)
            .and_then(|l| l.remote.as_ref())
            .filter(|id| s.commit(id).is_some())
            .map(|id| RowAction::Select(id.clone())),
        menu: Some(RowMenu::Lane(li)),
        ..row(format!("r{li}"), IconName::Cloud, s.lane_name(li))
    };
    let sub = INDENT + INDENT_STEP;
    let mut remote_rows = vec![folder("origin", INDENT)];
    remote_rows.extend(
        [
            lane::MAIN,
            lane::DEVELOP,
            lane::MINIMAP,
            lane::OAUTH,
            lane::RELEASE,
        ]
        .map(remote_branch),
    );
    remote_rows.push(folder("upstream", INDENT));
    remote_rows.push(Row {
        indent: sub,
        meta: "↓0".to_owned(),
        on_click: Some(RowAction::Select("c19".to_owned())),
        ..row("up-main", IconName::Cloud, "main")
    });
    vec![
        worktrees_section(s),
        Section {
            title: "Local",
            key: "Local",
            action: IconName::Add,
            action_title: "Create branch (Ctrl+B)",
            on_action: RowAction::NewBranchHere,
            rows: vec![
                branch_row(s, lane::DEVELOP, INDENT),
                branch_row(s, lane::MAIN, INDENT),
                folder("feature", INDENT),
                branch_row(s, lane::MINIMAP, sub),
                branch_row(s, lane::OAUTH, sub),
                folder("fix", INDENT),
                branch_row(s, lane::CRLF, sub),
                folder("release", INDENT),
                branch_row(s, lane::RELEASE, sub),
            ],
        },
        Section {
            title: "Remote",
            key: "Remote",
            action: IconName::Add,
            action_title: "Add remote",
            on_action: RowAction::toast("Add remote: paste a URL or pick a fork", None),
            rows: remote_rows,
        },
        Section {
            title: "Pull requests",
            key: "Pull requests",
            action: IconName::Tune,
            action_title: "Filters: Mine · All · Needs review",
            on_action: RowAction::toast("PR filters: Mine, All, Needs my review", None),
            rows: vec![
                Row {
                    icon_color: color::DEL.to_owned(),
                    meta: "#42".to_owned(),
                    title: Some("CI failing · 1 approval, 1 change request".to_owned()),
                    on_click: Some(RowAction::OpenPullRequest),
                    ..row(
                        "pr42",
                        IconName::CallMerge,
                        "Add OAuth login for GitHub and GitLab",
                    )
                },
                Row {
                    icon_color: color::FAINT.to_owned(),
                    meta: "#44".to_owned(),
                    on_click: Some(RowAction::toast("#44 is a draft by Priya Nair", None)),
                    ..row("pr44", IconName::CallMerge, "Draft: Graph minimap")
                },
            ],
        },
        Section {
            title: "Tags",
            key: "Tags",
            action: IconName::Add,
            action_title: "Create tag",
            on_action: RowAction::toast("Create tag at selected commit", None),
            rows: ["v0.3.0-rc.1", "v0.2.0", "v0.1.0"]
                .into_iter()
                .map(|t| Row {
                    on_click: s
                        .commits
                        .iter()
                        .find(|c| c.tags.iter().any(|x| x == t))
                        .map(|c| RowAction::Select(c.id.clone())),
                    ..row(format!("t-{t}"), IconName::Sell, t)
                })
                .collect(),
        },
        Section {
            title: "Stashes",
            key: "Stashes",
            action: IconName::Inventory2,
            action_title: "Stash all changes",
            on_action: RowAction::Stash,
            rows: stash_rows(s, |base| RowAction::Select(base.to_owned())),
        },
        Section {
            title: "Submodules",
            key: "Submodules",
            action: IconName::Add,
            action_title: "Add submodule",
            on_action: RowAction::toast("Add submodule", None),
            rows: vec![Row {
                meta: "a41c2e0".to_owned(),
                ..row("sm", IconName::Widgets, "vendor/git-fixtures")
            }],
        },
    ]
}

/// Compares like `String.prototype.localeCompare` in the default locale, closely enough for
/// branch and folder names: case-insensitively first, then lower case before upper case.
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

/// Compares like `localeCompare(b, undefined, { numeric: true })`: runs of digits compare as
/// numbers, everything else as [`locale_cmp`] (`v0.10.0` after `v0.9.0`).
pub fn numeric_cmp(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (chunks(a), chunks(b));
    loop {
        match (left.next(), right.next()) {
            (None, None) => return locale_cmp(a, b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(mine), Some(theirs)) => {
                let order = match (mine.parse::<u128>(), theirs.parse::<u128>()) {
                    (Ok(m), Ok(n)) => m.cmp(&n),
                    _ => mine.to_lowercase().cmp(&theirs.to_lowercase()),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// Splits `s` into alternating runs of ASCII digits and other characters.
fn chunks(s: &str) -> impl Iterator<Item = &str> {
    let mut rest = s;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let digit = first.is_ascii_digit();
        let end = rest
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit() != digit)
            .map_or(rest.len(), |(i, _)| i);
        let (chunk, tail) = rest.split_at(end);
        rest = tail;
        Some(chunk)
    })
}

/// Rows of names grouped by their folder prefix (`feature/x` under `feature`, TS `grouped`):
/// names without a folder first, then each folder in [`locale_cmp`] order with its rows
/// indented one step.
pub fn grouped<T>(
    items: &[T],
    name: impl Fn(&T) -> &str,
    mut make: impl FnMut(&T, &str, u16) -> Row,
    base: u16,
) -> Vec<Row> {
    let mut folders: Vec<(&str, Vec<&T>)> = Vec::new();
    for it in items {
        let n = name(it);
        let dir = n.rfind('/').map_or("", |i| &n[..i]);
        match folders.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, list)) => list.push(it),
            None => folders.push((dir, vec![it])),
        }
    }
    let mut out = Vec::new();
    if let Some((_, top)) = folders.iter().find(|(d, _)| d.is_empty()) {
        for it in top {
            out.push(make(it, name(it), base));
        }
    }
    let mut named: Vec<&(&str, Vec<&T>)> = folders.iter().filter(|(d, _)| !d.is_empty()).collect();
    named.sort_by(|(a, _), (b, _)| locale_cmp(a, b));
    for (dir, list) in named {
        out.push(folder(dir, base));
        for it in list {
            let n = name(it);
            out.push(make(it, &n[dir.len() + 1..], base + INDENT_STEP));
        }
    }
    out
}

/// The message when a ref points at a commit outside the loaded history.
pub const OLDER_THAN_LOADED: &str =
    "That commit is older than the loaded history — use \"Load older\".";

/// The sections of a real repository: its worktrees, branches, remotes, tags and stashes (TS
/// `buildRealSections`); empty without one.
pub fn real_sections(s: &AppState) -> Vec<Section> {
    let Some(repo) = &s.repo else {
        return Vec::new();
    };
    let known: HashSet<&str> = s.commits.iter().map(|c| c.id.as_str()).collect();
    let select_at = |at: &str| {
        if known.contains(at) {
            RowAction::Select(at.to_owned())
        } else {
            RowAction::toast(OLDER_THAN_LOADED, Some("history"))
        }
    };
    let local = grouped(
        &repo.branches,
        |b| b.name.as_str(),
        |b, label, indent| {
            let lane = b.lane.and_then(|li| s.lanes.get(li));
            let hidden = b.lane.is_some_and(|li| s.hidden.get(&li) == Some(&true));
            let r = Row {
                indent,
                fill: true,
                icon_color: lane.map_or_else(|| color::FAINT.to_owned(), |l| l.color.clone()),
                bold: b.current,
                meta: ahead_behind_meta(b.upstream.is_some(), b.ahead, b.behind),
                meta_color: if b.behind > 0 {
                    color::WARN
                } else {
                    color::MUTED
                }
                .to_owned(),
                dim: hidden,
                title: Some(match &b.upstream {
                    Some(up) => format!("{} → {up}", b.name),
                    None => format!("{} (no upstream)", b.name),
                }),
                on_click: Some(select_at(&b.at)),
                on_double: (!b.current).then(|| RowAction::CheckoutBranch(b.name.clone())),
                menu: Some(RowMenu::Branch {
                    name: b.name.clone(),
                    remote: None,
                }),
                hover_lane: b.lane,
                tools: b.lane.map(|li| lane_tools(s, li)).unwrap_or_default(),
                ..row(
                    format!("b:{}", b.name),
                    if b.current {
                        IconName::CheckCircle
                    } else {
                        IconName::FiberManualRecord
                    },
                    label,
                )
            };
            mark_elsewhere(s, &b.name, r)
        },
        INDENT,
    );
    let mut remotes = Vec::new();
    for r in &repo.remotes {
        remotes.push(folder(&r.remote, INDENT));
        let branches: Vec<BranchRef> = r
            .branches
            .iter()
            .map(|b| BranchRef {
                name: b
                    .name
                    .get(r.remote.len() + 1..)
                    .unwrap_or_default()
                    .to_owned(),
                at: b.at.clone(),
            })
            .collect();
        remotes.extend(grouped(
            &branches,
            |b| b.name.as_str(),
            |b, label, indent| Row {
                indent,
                title: Some(format!(
                    "{}/{} · double-click to check out",
                    r.remote, b.name
                )),
                on_click: Some(select_at(&b.at)),
                on_double: Some(RowAction::CheckoutBranch(b.name.clone())),
                menu: Some(RowMenu::Branch {
                    name: b.name.clone(),
                    remote: Some(r.remote.clone()),
                }),
                ..row(format!("r:{}/{}", r.remote, b.name), IconName::Cloud, label)
            },
            INDENT + INDENT_STEP,
        ));
    }
    let mut tags: Vec<&BranchRef> = repo.tags.iter().collect();
    tags.sort_by(|a, b| numeric_cmp(&b.name, &a.name));
    vec![
        worktrees_section(s),
        Section {
            title: "Local",
            key: "Local",
            action: IconName::Add,
            action_title: "Create branch (Ctrl+B)",
            on_action: RowAction::NewBranchHere,
            rows: local,
        },
        Section {
            title: "Remote",
            key: "Remote",
            action: IconName::Sync,
            action_title: "Fetch all remotes",
            on_action: RowAction::Fetch,
            rows: remotes,
        },
        Section {
            title: "Pull requests",
            key: "Pull requests",
            action: IconName::OpenInNew,
            action_title: "Connect a hosting account",
            on_action: RowAction::toast(
                "Pull requests need a GitHub, GitLab or Bitbucket account; connecting one isn't available yet.",
                Some("construction"),
            ),
            rows: Vec::new(),
        },
        Section {
            title: "Tags",
            key: "Tags",
            action: IconName::Sell,
            action_title: "Tags",
            on_action: RowAction::toast(
                "Create a tag from a commit’s right-click menu.",
                Some("info"),
            ),
            rows: tags
                .into_iter()
                .map(|tg| Row {
                    on_click: Some(select_at(&tg.at)),
                    ..row(format!("t:{}", tg.name), IconName::Sell, &tg.name)
                })
                .collect(),
        },
        Section {
            title: "Stashes",
            key: "Stashes",
            action: IconName::Inventory2,
            action_title: "Stash all changes",
            on_action: RowAction::Stash,
            rows: stash_rows(s, select_at),
        },
    ]
}

/// The sections of the left panel: the real repository's, or the demo's (TS `LeftPanel`).
pub fn sections(s: &AppState) -> Vec<Section> {
    if s.repo.is_some() {
        real_sections(s)
    } else {
        demo_sections(s)
    }
}

/// One line of the flattened tree: a section header or a row (what the view's virtual list
/// renders).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeItem {
    /// A section header.
    Head {
        /// The section's index in [`sections`].
        section: usize,
        /// Its title.
        title: &'static str,
        /// Its key in `AppState::collapsed`.
        key: &'static str,
        /// Its count.
        count: usize,
        /// Open or collapsed.
        open: bool,
        /// Its action glyph.
        action: IconName,
        /// Its action's tooltip and name.
        action_title: &'static str,
        /// Its action.
        on_action: RowAction,
    },
    /// A row of an open section, after filtering.
    Row(Box<Row>),
    /// A quiet line in an open section: what it is for.
    Note(&'static str),
    /// A line that does what its text says.
    Link(&'static str, RowAction),
}

/// The tree as the panel shows it: each section's header followed by its filtered rows when it
/// is open.
pub fn tree_items(s: &AppState) -> Vec<TreeItem> {
    let mut out = Vec::new();
    for (i, sec) in sections(s).into_iter().enumerate() {
        let open = sec.is_open(s);
        let main_only =
            open && sec.key == MAIN_FOLDER_SECTION && s.filter.is_empty() && sec.rows.len() == 1;
        let rows: Vec<Row> = if open {
            sec.visible_rows(&s.filter).into_iter().cloned().collect()
        } else {
            Vec::new()
        };
        out.push(TreeItem::Head {
            section: i,
            title: sec.title,
            key: sec.key,
            count: sec.count(),
            open,
            action: sec.action,
            action_title: sec.action_title,
            on_action: sec.on_action,
        });
        out.extend(rows.into_iter().map(|r| TreeItem::Row(Box::new(r))));
        if main_only {
            out.push(TreeItem::Note(NO_WORKTREES));
            out.push(TreeItem::Link(NEW_WORKTREE_LINK, RowAction::NewWorktree));
        }
    }
    out
}

#[cfg(test)]
mod tests;
