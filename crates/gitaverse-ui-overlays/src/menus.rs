//! The right-click menus on commits, branches and worktrees and the menu after dropping one branch
//! on another (TS `components/overlays/Menus.tsx`). The pull options menu of `Toolbar.tsx` is drawn
//! by `gitaverse-ui-panels`' toolbar.
//!
//! Which entries a menu has is computed here as data ([`MenuEntry`], [`DropRow`], with a
//! [`MenuAction`] each) and tested without a window; the views render the entries with the
//! theme's menu widgets and run the chosen action on the store.
//!
//! Keyboard: a menu takes focus when it opens; Up and Down move through its entries (wrapping),
//! Enter or Space run the focused one, Escape closes it (the window's keyboard map) and focus
//! goes back where it was. A context or drop menu also closes on a press outside it.

use std::path::Path;
use std::sync::Arc;

use gitaverse_ui_model::demo::{lane, short_sha};
use gitaverse_ui_model::graph::lane_commits;
use gitaverse_ui_model::{
    AppState, AppStore, BranchMenu, Callback, CheckoutPolicy, Confirm, LaneKind, ToastOptions,
    Worktree, WorktreeAction, folder_name,
};
use gitaverse_ui_theme::metrics::{font, radius};
use gitaverse_ui_theme::widgets::{
    ContextMenu as MenuSurface, MenuItem, RichMenuItem, key_label, menu, menu_separator, menu_title,
};
use gitaverse_ui_theme::{IconName, StoreHandle, theme};
use gpui::{
    AnyElement, App, Context, ElementId, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Pixels, Render, StatefulInteractiveElement, Styled,
    Window, anchored, deferred, div, point, px,
};

use crate::focus::{FocusKeeper, cycle_focus, trap_tab};
use crate::keys::dispatch_key;
use crate::metrics;

/// What a menu entry does (the TS closures of `commitMenu`, `realCommitMenu`, `branchMenu`,
/// `realBranchMenu` and `DropMenu`, as data).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Checkout a commit (TS demo: a toast; real: `checkoutCommit`).
    CheckoutCommit(String),
    /// Open the branch dialog at a commit (`openBranchAt`).
    BranchAt(String),
    /// Cherry-pick a commit onto HEAD (`cherryPick`).
    CherryPick(String),
    /// Revert a commit (`revert`).
    Revert(String),
    /// Open the reset dialog (`openReset`).
    Reset(String),
    /// Open the interactive rebase dialog (`openInteractiveRebase`).
    InteractiveRebase {
        /// Lane rebased.
        lane: usize,
        /// Lane rebased onto.
        onto: usize,
    },
    /// Drop a commit (`dropCommit`).
    DropCommit(String),
    /// Copy a commit's SHA (`copySha`).
    CopySha(String),
    /// Checkout a lane (`checkout`).
    Checkout(usize),
    /// Checkout a branch by name, as a double click in the left panel does (Rust addition).
    CheckoutBranch(String),
    /// Merge `src` into `dst` (`merge`).
    Merge {
        /// Merged lane.
        src: usize,
        /// Target lane.
        dst: usize,
    },
    /// Rebase `src` onto `dst` (`rebaseOnto`).
    RebaseOnto {
        /// Rebased lane.
        src: usize,
        /// New base.
        dst: usize,
    },
    /// Push HEAD (`push`).
    Push,
    /// Pull into HEAD (`pull`).
    Pull,
    /// Open the create-PR dialog (`openPullRequestForm`).
    PullRequest {
        /// Source lane.
        src: usize,
        /// Target lane, when chosen.
        dst: Option<usize>,
    },
    /// Hide or show a lane (`toggleHidden`).
    ToggleHidden(usize),
    /// Show only this lane (`set({ solo })`).
    Solo(usize),
    /// Copy a branch name (real: `copyText`).
    CopyText(String),
    /// Delete a branch of the demo after a confirmation (TS `branchMenu` `Delete branch…`).
    ConfirmDeleteDemo(String),
    /// Delete a real local branch (`deleteBranch`).
    DeleteBranch(String),
    /// Turn "Show merged work" on or off (Rust addition).
    ToggleMergedWork,
    /// Go to a commit, showing its lane if it is hidden (Rust addition: a branch on a row of
    /// branches without a lane of their own).
    GoToCommit(String),
    /// Open "New worktree" for a new branch that starts at a branch or commit (Rust addition,
    /// F-066).
    NewWorktreeAt(String),
    /// Open "New worktree" for an existing branch (`origin/x` for a remote one).
    NewWorktreeFor(String),
    /// Do something with the worktree in a folder.
    Worktree {
        /// What.
        action: WorktreeAction,
        /// Its folder.
        path: String,
    },
    /// Open the menu of a branch in place of this one (Rust addition: the way of the keyboard to
    /// what a branch's pill offers).
    BranchMenu(usize),
    /// A demo entry that only says what it would do (a toast).
    Toast {
        /// The message.
        msg: String,
        /// Its icon.
        icon: Option<&'static str>,
        /// It offers Undo.
        undo: bool,
    },
}

impl MenuAction {
    fn toast(msg: impl Into<String>) -> Self {
        Self::Toast {
            msg: msg.into(),
            icon: None,
            undo: false,
        }
    }
}

/// An entry of a context menu (TS `MenuEntry`: a label, a key hint and what it does, or `null`
/// for a separator).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A menu item.
    Item {
        /// Its text.
        label: String,
        /// Its shortcut hint (`Ctrl B`), empty for none.
        keys: &'static str,
        /// What it does.
        action: MenuAction,
        /// Why it is off (shown, but it can't be pressed); `None` when it can be used.
        off: Option<String>,
    },
    /// A separator.
    Separator,
}

impl MenuEntry {
    fn item(label: impl Into<String>, keys: &'static str, action: MenuAction) -> Self {
        Self::Item {
            label: label.into(),
            keys,
            action,
            off: None,
        }
    }

    /// This item, off for the reason `why`.
    fn off_because(mut self, why: Option<impl Into<String>>) -> Self {
        if let Self::Item { off, .. } = &mut self {
            *off = why.map(Into::into);
        }
        self
    }

    /// The label of an item, `None` for a separator.
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Item { label, .. } => Some(label),
            Self::Separator => None,
        }
    }

    /// Destructive entries are red (TS `/Drop|Delete|Reset/.test(label)`), "Remove…" of a
    /// worktree too.
    pub fn danger(&self) -> bool {
        self.label().is_some_and(|l| {
            ["Drop", "Delete", "Reset", "Remove"]
                .iter()
                .any(|word| l.contains(word))
        })
    }
}

/// "New worktree from here…": a new branch that starts at `start`.
fn new_worktree_from(start: impl Into<String>) -> MenuEntry {
    MenuEntry::item(
        "New worktree from here…",
        "",
        MenuAction::NewWorktreeAt(start.into()),
    )
}

/// The worktree entry of the branch menu of lane `li` (Rust addition, F-066): from the
/// checked-out branch a new one starts, a branch that another worktree has opens that one, and
/// any other branch can get a worktree. A row that is not one branch has none.
fn branch_worktree_entry(s: &AppState, li: usize) -> Option<MenuEntry> {
    let l = s.lanes.get(li)?;
    if matches!(l.kind, Some(LaneKind::Merged | LaneKind::Overflow)) {
        return None;
    }
    let detached = l.kind == Some(LaneKind::Detached);
    if li == s.head {
        return Some(new_worktree_from(if detached { "HEAD" } else { &l.name }));
    }
    if detached {
        return None;
    }
    Some(worktree_entry(s, lane_branch(s, li)?))
}

/// The branch that lane `li` stands for: a remote branch that has a local one stands for that.
fn lane_branch(s: &AppState, li: usize) -> Option<&str> {
    let l = s.lanes.get(li)?;
    let local = l
        .name
        .split_once('/')
        .map(|(_, rest)| rest)
        .filter(|short| l.kind == Some(LaneKind::Remote) && has_branch(s, short));
    Some(local.unwrap_or(&l.name))
}

/// The real repository has the local branch `name`.
fn has_branch(s: &AppState, name: &str) -> bool {
    s.repo
        .as_ref()
        .is_some_and(|r| r.branches.iter().any(|b| b.name == name))
}

/// Why the branch `name` can be neither checked out nor deleted here: another worktree uses it.
fn used_elsewhere(s: &AppState, name: &str) -> Option<String> {
    s.worktree_of_branch(name).map(Worktree::used_here_line)
}

/// "Open its worktree" of a branch that another worktree uses, else a new one for it.
fn worktree_entry(s: &AppState, name: &str) -> MenuEntry {
    match s.worktree_of_branch(name) {
        Some(w) => MenuEntry::item(
            "Open its worktree",
            "",
            MenuAction::Worktree {
                action: WorktreeAction::Open,
                path: w.path.clone(),
            },
        )
        .off_because(w.why_not_open()),
        None => MenuEntry::item(
            "Open in a new worktree…",
            "",
            MenuAction::NewWorktreeFor(name.to_owned()),
        ),
    }
}

/// The menu of a branch in the left panel, or of one without a line of its own in the graph (Rust
/// addition, F-066): check it out, its worktree, copy its name and delete it. The checked-out one
/// starts a new worktree.
pub fn branch_row_menu(s: &AppState, branch: &BranchMenu) -> Vec<MenuEntry> {
    let current = branch.remote.is_none()
        && s.repo.as_ref().is_some_and(|r| {
            r.branches
                .iter()
                .any(|b| b.current && b.name == branch.name)
        });
    // A remote branch that has a local one stands for it, like a double click does.
    let full = branch.full_name();
    let copy = MenuEntry::item("Copy branch name", "", MenuAction::CopyText(full.clone()));
    if current {
        return vec![new_worktree_from(&branch.name), copy];
    }
    let name = if has_branch(s, &branch.name) {
        &branch.name
    } else {
        &full
    };
    let used = used_elsewhere(s, name);
    let mut entries = vec![
        MenuEntry::item(
            format!("Checkout {full}"),
            "",
            MenuAction::CheckoutBranch(branch.name.clone()),
        )
        .off_because(used.clone()),
        worktree_entry(s, name),
        copy,
    ];
    if branch.remote.is_none() {
        let delete = MenuAction::DeleteBranch(branch.name.clone());
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::item("Delete branch…", "", delete).off_because(used));
    }
    entries
}

/// The menu of the worktree in the folder `path` (Rust addition, F-066).
pub fn worktree_menu(s: &AppState, path: &str) -> Vec<MenuEntry> {
    let groups = s
        .worktree_rows()
        .map(|rows| rows.menu(path))
        .unwrap_or_default();
    let mut entries = Vec::new();
    for group in groups {
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        entries.extend(group.into_iter().map(|e| {
            let action = MenuAction::Worktree {
                action: e.action,
                path: path.to_owned(),
            };
            MenuEntry::item(e.action.label(), "", action).off_because(e.off)
        }));
    }
    entries
}

/// The commit menu of the demo (TS `commitMenu`); empty when the commit is unknown.
pub fn commit_menu(s: &AppState, id: &str) -> Vec<MenuEntry> {
    let Some(c) = s.commit(id) else {
        return Vec::new();
    };
    let head = s.lane_name(s.head);
    let id = id.to_owned();
    vec![
        MenuEntry::item(
            "Checkout this commit",
            "",
            MenuAction::CheckoutCommit(id.clone()),
        ),
        MenuEntry::item(
            "Create branch here",
            "Ctrl B",
            MenuAction::BranchAt(id.clone()),
        ),
        new_worktree_from(id.clone()),
        MenuEntry::item(
            "Create tag here",
            "",
            MenuAction::toast("Tag dialog: lightweight or annotated"),
        ),
        MenuEntry::Separator,
        MenuEntry::item(
            format!("Cherry-pick onto {head}"),
            "",
            MenuAction::CherryPick(id.clone()),
        ),
        MenuEntry::item("Revert commit", "", MenuAction::Revert(id.clone())),
        MenuEntry::item(
            format!("Reset {head} to here…"),
            "",
            MenuAction::Reset(id.clone()),
        ),
        MenuEntry::Separator,
        MenuEntry::item(
            "Reword message",
            "R",
            MenuAction::toast(format!("Inline reword opened for \"{}\"", c.msg)),
        ),
        MenuEntry::item(
            "Interactive rebase from here",
            "",
            MenuAction::InteractiveRebase {
                lane: c.lane,
                onto: if c.lane == lane::DEVELOP {
                    lane::MAIN
                } else {
                    lane::DEVELOP
                },
            },
        ),
        MenuEntry::item("Drop commit", "", MenuAction::DropCommit(id.clone())),
        MenuEntry::Separator,
        MenuEntry::item("Copy SHA", "Ctrl Shift C", MenuAction::CopySha(id.clone())),
        MenuEntry::item(
            "Create patch",
            "",
            MenuAction::toast(format!("Saved {}.patch", short_sha(&id))),
        ),
    ]
}

/// The commit menu of a real repository: only what the core does today (TS `realCommitMenu`).
pub fn real_commit_menu(s: &AppState, id: &str) -> Vec<MenuEntry> {
    let head = s.repo.as_ref().map_or("", |r| r.head_name.as_str());
    let id = id.to_owned();
    vec![
        MenuEntry::item(
            "Checkout this commit",
            "",
            MenuAction::CheckoutCommit(id.clone()),
        ),
        MenuEntry::item(
            "Create branch here",
            "Ctrl B",
            MenuAction::BranchAt(id.clone()),
        ),
        new_worktree_from(id.clone()),
        MenuEntry::Separator,
        MenuEntry::item(
            format!("Cherry-pick onto {head}"),
            "",
            MenuAction::CherryPick(id.clone()),
        ),
        MenuEntry::item("Revert commit", "", MenuAction::Revert(id.clone())),
        MenuEntry::item(
            format!("Reset {head} to here…"),
            "",
            MenuAction::Reset(id.clone()),
        ),
        MenuEntry::Separator,
        MenuEntry::item("Copy SHA", "Ctrl Shift C", MenuAction::CopySha(id)),
    ]
}

/// The branch menu of a real repository (TS `realBranchMenu`).
pub fn real_branch_menu(s: &AppState, li: usize) -> Vec<MenuEntry> {
    let Some(l) = s.lanes.get(li) else {
        return Vec::new();
    };
    if l.kind == Some(LaneKind::Overflow) {
        return overflow_menu(s, li);
    }
    let head = s.repo.as_ref().map_or("", |r| r.head_name.as_str());
    let is_head = li == s.head;
    let merged = l.kind == Some(LaneKind::Merged);
    let used = lane_branch(s, li).and_then(|name| used_elsewhere(s, name));
    let branch = (l.kind == Some(LaneKind::Local)).then(|| l.name.clone());
    let mut entries = Vec::new();
    // A row of merged history holding several chains: "Go to" each one's newest commit.
    if merged && l.names.len() > 1 {
        for (name, tip) in l.names.iter().zip(&l.tips).take(OVERFLOW_MENU_BRANCHES) {
            entries.push(MenuEntry::item(
                format!("Go to {name}"),
                "",
                MenuAction::GoToCommit(tip.clone()),
            ));
        }
    }
    if !is_head && !merged {
        entries.push(
            MenuEntry::item(format!("Checkout {}", l.name), "", MenuAction::Checkout(li))
                .off_because(used.clone()),
        );
        entries.extend(branch_worktree_entry(s, li));
        entries.push(MenuEntry::item(
            format!("Merge {} into {head}", l.name),
            "",
            MenuAction::Merge {
                src: li,
                dst: s.head,
            },
        ));
        entries.push(MenuEntry::item(
            format!("Rebase {head} onto {}", l.name),
            "",
            MenuAction::RebaseOnto {
                src: s.head,
                dst: li,
            },
        ));
    }
    if is_head {
        entries.extend(branch_worktree_entry(s, li));
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::item("Push", "", MenuAction::Push));
        entries.push(MenuEntry::item("Pull", "", MenuAction::Pull));
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::item(
        if hidden(s, li) { "Show" } else { "Hide" },
        "",
        MenuAction::ToggleHidden(li),
    ));
    entries.push(MenuEntry::item("Solo", "", MenuAction::Solo(li)));
    // A shared row of merged history copies every name on it.
    let copied = if l.names.is_empty() {
        l.name.clone()
    } else {
        l.names.join(", ")
    };
    entries.push(MenuEntry::item(
        "Copy branch name",
        "",
        MenuAction::CopyText(copied),
    ));
    if let Some(branch) = branch.filter(|_| !is_head) {
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuEntry::item("Delete branch…", "", MenuAction::DeleteBranch(branch))
                .off_because(used),
        );
    }
    if merged && s.show_merged {
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::item(
            "Fold merged work into merge commits",
            "",
            MenuAction::ToggleMergedWork,
        ));
    }
    entries
}

/// Most "Go to" entries of a row of branches without a lane of their own (or of merged
/// history).
const OVERFLOW_MENU_BRANCHES: usize = 8;

/// The menu of a row of branches without a lane of their own (Rust addition): "Go to" each
/// branch (its tip), then Hide, Solo and "Copy branch names". It has no checkout, merge,
/// rebase or delete: the row is not one branch.
fn overflow_menu(s: &AppState, li: usize) -> Vec<MenuEntry> {
    let Some(l) = s.lanes.get(li) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for name in l.names.iter().take(OVERFLOW_MENU_BRANCHES) {
        if let Some(r) = s.refs.iter().find(|r| &r.name == name) {
            entries.push(MenuEntry::item(
                format!("Go to {name}"),
                "",
                MenuAction::GoToCommit(r.at.clone()),
            ));
        }
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::item(
        if hidden(s, li) { "Show" } else { "Hide" },
        "",
        MenuAction::ToggleHidden(li),
    ));
    entries.push(MenuEntry::item("Solo", "", MenuAction::Solo(li)));
    entries.push(MenuEntry::item(
        "Copy branch names",
        "",
        MenuAction::CopyText(l.names.join(", ")),
    ));
    entries
}

fn hidden(s: &AppState, li: usize) -> bool {
    s.hidden.get(&li).copied().unwrap_or(false)
}

/// The branch menu of the demo (TS `branchMenu`).
pub fn branch_menu(s: &AppState, li: usize) -> Vec<MenuEntry> {
    let Some(l) = s.lanes.get(li) else {
        return Vec::new();
    };
    let head = s.lane_name(s.head);
    let used = used_elsewhere(s, &l.name);
    let mut entries = vec![
        MenuEntry::item(format!("Checkout {}", l.name), "", MenuAction::Checkout(li))
            .off_because(used.clone()),
    ];
    entries.extend(branch_worktree_entry(s, li));
    entries.extend([
        MenuEntry::item(
            format!("Merge into {head}"),
            "",
            MenuAction::Merge {
                src: li,
                dst: s.head,
            },
        ),
        MenuEntry::item(
            format!("Rebase {} onto main", l.name),
            "",
            MenuAction::RebaseOnto {
                src: li,
                dst: lane::MAIN,
            },
        ),
        MenuEntry::item(
            "Interactive rebase onto develop…",
            "",
            MenuAction::InteractiveRebase {
                lane: li,
                onto: lane::DEVELOP,
            },
        ),
        MenuEntry::Separator,
        MenuEntry::item("Push", "", MenuAction::Push),
        MenuEntry::item("Pull", "", MenuAction::Pull),
        MenuEntry::item(
            "Set upstream…",
            "",
            MenuAction::toast("Set upstream: pick remote branch"),
        ),
        MenuEntry::Separator,
        MenuEntry::item(
            "Create pull request…",
            "",
            MenuAction::PullRequest { src: li, dst: None },
        ),
        MenuEntry::item(
            if hidden(s, li) { "Show" } else { "Hide" },
            "",
            MenuAction::ToggleHidden(li),
        ),
        MenuEntry::item("Solo", "", MenuAction::Solo(li)),
        MenuEntry::item(
            "Copy branch name",
            "",
            MenuAction::Toast {
                msg: format!("Copied {}", l.name),
                icon: Some("content_copy"),
                undo: false,
            },
        ),
        MenuEntry::Separator,
        MenuEntry::item(
            "Rename…",
            "",
            MenuAction::toast("Inline rename at the branch's name"),
        ),
        MenuEntry::item(
            "Delete branch…",
            "",
            MenuAction::ConfirmDeleteDemo(l.name.clone()),
        )
        .off_because(used),
    ]);
    entries
}

/// The entries of the open context menu (TS `ContextMenu`): the commit menu for a commit, the
/// branch menu for a lane, demo or real (a lane of merged history has the real one's entries),
/// a branch's of the left panel, or a worktree's.
pub fn context_entries(s: &AppState) -> Vec<MenuEntry> {
    let Some(ctx) = &s.ctx else {
        if let Some(branch) = &s.branch_menu {
            return branch_row_menu(s, branch);
        }
        return s
            .worktree_menu
            .as_ref()
            .map_or_else(Vec::new, |m| worktree_menu(s, &m.path));
    };
    let real = s.repo.is_some();
    match (&ctx.id, ctx.lane) {
        (Some(id), _) => {
            let mut entries = if real {
                real_commit_menu(s, id)
            } else {
                commit_menu(s, id)
            };
            entries.extend(branch_entry(s, id));
            entries
        }
        (None, Some(li)) if real || merged_lane(s, li) => real_branch_menu(s, li),
        (None, Some(li)) => branch_menu(s, li),
        (None, None) => Vec::new(),
    }
}

/// The last entry of a commit's menu: the menu of the branch it is on.
fn branch_entry(s: &AppState, id: &str) -> Vec<MenuEntry> {
    let Some(li) = s.commit(s.drawn_id(id)).map(|c| c.lane) else {
        return Vec::new();
    };
    vec![
        MenuEntry::Separator,
        MenuEntry::item(
            format!("More for {}…", s.lane_name(li)),
            "",
            MenuAction::BranchMenu(li),
        ),
    ]
}

/// Whether lane `li` holds merged history or branches without a lane of their own (the
/// demo's too: it has no checkout or merge).
fn merged_lane(s: &AppState, li: usize) -> bool {
    s.lanes
        .get(li)
        .is_some_and(|l| matches!(l.kind, Some(LaneKind::Merged | LaneKind::Overflow)))
}

/// The title (and accessible name) of the open context menu: `abc1234 · message` for a commit,
/// the branch name for a lane or a branch, the folder's name for a worktree.
pub fn context_title(s: &AppState) -> String {
    let Some(ctx) = &s.ctx else {
        if let Some(branch) = &s.branch_menu {
            return branch.full_name();
        }
        return s
            .worktree_menu
            .as_ref()
            .map_or_else(String::new, |m| folder_name(&m.path).to_owned());
    };
    if let Some(c) = ctx.id.as_deref().and_then(|id| s.commit(id)) {
        return format!("{} · {}", short_sha(&c.id), c.summary());
    }
    ctx.lane
        .map(|li| s.lane_name(li).to_owned())
        .unwrap_or_default()
}

/// Where the open context menu goes, in window pixels, and what tells it from another one.
fn context_place(s: &AppState) -> Option<(f64, f64, String)> {
    if let Some(c) = &s.ctx {
        let id = c.id.as_deref().unwrap_or("");
        let lane = c.lane.map_or(String::new(), |l| l.to_string());
        return Some((c.x, c.y, format!("{id}:{lane}:{}:{}", c.x, c.y)));
    }
    if let Some(b) = &s.branch_menu {
        return Some((b.x, b.y, format!("{}:{}:{}", b.full_name(), b.x, b.y)));
    }
    let m = s.worktree_menu.as_ref()?;
    Some((m.x, m.y, format!("{}:{}:{}", m.path, m.x, m.y)))
}

/// Runs the pressed entry: [`run_menu_action`], and what only the window can do.
fn run_entry(store: &Arc<AppStore>, action: &MenuAction, cx: &App) {
    match action {
        MenuAction::Worktree {
            action: WorktreeAction::Reveal,
            path,
        } => {
            if store.run_worktree_action(WorktreeAction::Reveal, path) {
                cx.open_with_system(Path::new(path));
            }
        }
        _ => run_menu_action(store, action),
    }
}

/// Runs a menu action on the store (the bodies of the TS menu closures).
pub fn run_menu_action(store: &Arc<AppStore>, action: &MenuAction) {
    tracing::debug!(action = ?action, "ui.menu.run");
    match action {
        MenuAction::CheckoutCommit(id) => store.checkout_commit(id),
        MenuAction::BranchAt(id) => store.open_branch_at(id),
        MenuAction::CherryPick(id) => store.cherry_pick(id),
        MenuAction::Revert(id) => store.revert(id),
        MenuAction::Reset(id) => store.open_reset(id),
        MenuAction::InteractiveRebase { lane, onto } => {
            store.open_interactive_rebase(*lane, *onto);
        }
        MenuAction::DropCommit(id) => store.drop_commit(id),
        MenuAction::CopySha(id) => store.copy_sha(id),
        MenuAction::Checkout(li) => store.checkout(*li),
        MenuAction::CheckoutBranch(name) => store.checkout_branch(name, CheckoutPolicy::Refuse),
        MenuAction::Merge { src, dst } => store.merge(*src, *dst),
        MenuAction::RebaseOnto { src, dst } => store.rebase_onto(*src, *dst),
        MenuAction::Push => store.push(),
        MenuAction::Pull => store.pull(),
        MenuAction::PullRequest { src, dst } => store.open_pull_request_form(*src, *dst),
        MenuAction::ToggleHidden(li) => store.toggle_hidden(*li),
        MenuAction::Solo(li) => {
            let li = *li;
            store.update(|s| {
                s.solo = Some(li);
                true
            });
        }
        MenuAction::CopyText(name) => store.copy_text(name, name),
        MenuAction::ConfirmDeleteDemo(name) => {
            let weak = Arc::downgrade(store);
            let deleted = name.clone();
            store.confirm(Confirm {
                title: format!("Delete {name}?"),
                body: "Choose where to delete it. Its commits stay reachable through Undo (Ctrl+Z) for this session.".to_owned(),
                lost: Vec::new(),
                label: "Delete local and remote".to_owned(),
                danger: true,
                undoable: true,
                run: Callback::new(move || {
                    if let Some(store) = weak.upgrade() {
                        store.toast(
                            format!("Deleted {deleted} (local + origin)"),
                            ToastOptions::default().and_undo(),
                        );
                    }
                }),
                alternative: None,
            });
        }
        MenuAction::DeleteBranch(name) => store.delete_branch(name),
        MenuAction::NewWorktreeAt(start) => store.open_new_worktree_at(start),
        MenuAction::NewWorktreeFor(branch) => store.open_new_worktree_for(branch),
        MenuAction::Worktree { action, path } => {
            store.run_worktree_action(*action, path);
        }
        MenuAction::ToggleMergedWork => store.toggle_merged_work(),
        MenuAction::GoToCommit(id) => store.go_to_commit(id),
        MenuAction::BranchMenu(li) => {
            store.update(|s| {
                let Some(ctx) = &mut s.ctx else {
                    return false;
                };
                ctx.id = None;
                ctx.lane = Some(*li);
                true
            });
        }
        MenuAction::Toast { msg, icon, undo } => store.toast(
            msg.clone(),
            ToastOptions {
                icon: icon.map(str::to_owned),
                undo: *undo,
                ..ToastOptions::default()
            },
        ),
    }
}

/// A row of the drop menu (TS `DropMenu` `rows`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropRow {
    /// Icon.
    pub icon: IconName,
    /// Title.
    pub label: String,
    /// Explanation.
    pub sub: String,
    /// What it does; `None` when the row is disabled (fast-forward of diverged branches).
    pub action: Option<MenuAction>,
}

/// The rows of the drop menu, `None` when no drop is pending or a lane is unknown (TS
/// `DropMenu`).
pub fn drop_rows(s: &AppState) -> Option<(String, Vec<DropRow>)> {
    let d = s.drop.as_ref()?;
    let a = &s.lanes.get(d.src)?.name;
    let b = &s.lanes.get(d.dst)?.name;
    let (src, dst) = (d.src, d.dst);
    // The branch that must be checked out for it can't be here: a click offers to open its folder.
    let real = s.active_tab().is_some_and(|t| t.repo_id.is_some());
    let held = |name: &str| used_elsewhere(s, name).filter(|_| real);
    let rows = vec![
        DropRow {
            icon: IconName::FastForward,
            label: format!("Fast-forward {b} to {a}"),
            sub: "Not possible — branches have diverged".to_owned(),
            action: None,
        },
        DropRow {
            icon: IconName::CallMerge,
            label: format!("Merge {a} into {b}"),
            sub: held(b).unwrap_or_else(|| format!("Creates a merge commit on {b}")),
            action: Some(MenuAction::Merge { src, dst }),
        },
        DropRow {
            icon: IconName::AltRoute,
            label: format!("Rebase {a} onto {b}"),
            sub: if src == lane::CRLF && dst == lane::MAIN {
                "Conflicts expected in 1 file".to_owned()
            } else {
                held(a).unwrap_or_else(|| {
                    format!("Replays {} commits", lane_commits(&s.commits, src).len())
                })
            },
            action: Some(MenuAction::RebaseOnto { src, dst }),
        },
        DropRow {
            icon: IconName::Reorder,
            label: format!("Interactive rebase {a} onto {b}"),
            sub: "Pick, squash, reword, reorder".to_owned(),
            action: Some(MenuAction::InteractiveRebase {
                lane: src,
                onto: dst,
            }),
        },
        DropRow {
            icon: IconName::CallMerge,
            label: format!("Create pull request {a} → {b}"),
            sub: "Opens on origin".to_owned(),
            action: Some(MenuAction::PullRequest {
                src,
                dst: Some(dst),
            }),
        },
    ];
    Some((format!("{a} → {b}"), rows))
}

/// The key handler of a focused menu: Up and Down move through the entries, Enter and Space
/// run the focused one (GPUI's click), everything else goes to the window's keyboard map
/// (Escape closes the menu).
fn menu_keys(
    store: &Arc<AppStore>,
    focus: &FocusHandle,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) {
    match event.keystroke.key.as_str() {
        "down" | "up" if !event.keystroke.modifiers.modified() => {
            cycle_focus(focus, event.keystroke.key == "down", window, cx);
            cx.stop_propagation();
        }
        "enter" | "space" if !event.keystroke.modifiers.modified() => {
            cx.stop_propagation();
        }
        _ => {
            dispatch_key(store, event, false, window, cx);
        }
    }
}

/// The right-click menu on a commit or a branch (TS `ContextMenu`) or a worktree, at the pointer.
pub struct ContextMenu {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    keeper: FocusKeeper,
}

impl ContextMenu {
    /// The menu over the store; it shows while `AppState::ctx`, `AppState::branch_menu` or
    /// `AppState::worktree_menu` is set.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            focus: cx.focus_handle(),
            keeper: FocusKeeper::new(),
        }
    }
}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Window coordinates of the view model (TS `clientX`/`clientY`) as GPUI pixels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "window coordinates fit an f32, which GPUI uses for pixels"
)]
fn pixels(v: f64) -> Pixels {
    px(v as f32)
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let store = Arc::clone(self.store.read(cx).store());
        let place = context_place(&s);
        let key = place.as_ref().map(|(_, _, key)| key.as_str());
        self.keeper.sync(key, &self.focus, window, cx);
        let Some((x, y, _)) = place else {
            return div().into_any_element();
        };
        let t = *theme(cx);
        let title = context_title(&s);
        let items: Vec<AnyElement> = context_entries(&s)
            .into_iter()
            .enumerate()
            .map(|(i, entry)| match entry {
                MenuEntry::Separator => {
                    menu_separator(ElementId::Name(format!("ctx-sep-{i}").into()), &t)
                        .into_any_element()
                }
                MenuEntry::Item {
                    ref label,
                    keys,
                    ref action,
                    ref off,
                } => {
                    let danger = entry.danger();
                    let label = label.clone();
                    let store = Arc::clone(&store);
                    let action = action.clone();
                    MenuItem::new(ElementId::Name(format!("ctx-{label}").into()), label)
                        .hint(key_label(keys))
                        .danger(danger)
                        .off_because(off.clone())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            // The menu of a branch takes the place of this one.
                            if !matches!(action, MenuAction::BranchMenu(_)) {
                                store.close_menus();
                            }
                            run_entry(&store, &action, cx);
                        })
                        .into_any_element()
                }
            })
            .collect();
        let focus = self.focus.clone();
        let keys_store = Arc::clone(&store);
        let out_store = Arc::clone(&store);
        MenuSurface::new("context-menu", title.clone(), point(pixels(x), pixels(y)))
            .child(trap_tab(
                div()
                    .id("context-menu-items")
                    .track_focus(&self.focus)
                    .flex()
                    .flex_col()
                    .on_key_down(move |event, window, cx| {
                        menu_keys(&keys_store, &focus, event, window, cx);
                    })
                    .on_mouse_down_out(move |_, _, _| out_store.close_menus())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(menu_title(title, &t))
                    .children(items),
                &self.focus,
            ))
            .into_any_element()
    }
}

/// Where the drop menu goes so it stays inside the window (TS `Math.min(x, innerWidth - 340)`,
/// `Math.min(y, innerHeight - 320)`).
pub fn drop_menu_origin(x: Pixels, y: Pixels, window: gpui::Size<Pixels>) -> gpui::Point<Pixels> {
    point(
        x.min(window.width - metrics::menu::DROP_EDGE_X),
        y.min(window.height - metrics::menu::DROP_EDGE_Y),
    )
}

/// The menu shown after dropping one branch onto another (TS `DropMenu`).
pub struct DropMenu {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    keeper: FocusKeeper,
}

impl DropMenu {
    /// The menu over the store; it shows while `AppState::drop` is set.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            focus: cx.focus_handle(),
            keeper: FocusKeeper::new(),
        }
    }
}

impl Focusable for DropMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DropMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let store = Arc::clone(self.store.read(cx).store());
        let rows = drop_rows(&s);
        let key = s
            .drop
            .as_ref()
            .filter(|_| rows.is_some())
            .map(|d| format!("{}:{}:{}:{}", d.src, d.dst, d.x, d.y));
        self.keeper.sync(key.as_deref(), &self.focus, window, cx);
        let (Some(d), Some((title, rows))) = (&s.drop, rows) else {
            return div().into_any_element();
        };
        let t = *theme(cx);
        let origin = drop_menu_origin(pixels(d.x), pixels(d.y), window.viewport_size());
        let items: Vec<AnyElement> = rows
            .into_iter()
            .map(|row| {
                let store = Arc::clone(&store);
                let disabled = row.action.is_none();
                RichMenuItem::new(
                    ElementId::Name(format!("drop-{}", row.label).into()),
                    row.icon,
                    row.label,
                    row.sub,
                )
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if let Some(action) = &row.action {
                        store.update(|s| {
                            s.drop = None;
                            true
                        });
                        run_menu_action(&store, action);
                    }
                })
                .into_any_element()
            })
            .collect();
        let focus = self.focus.clone();
        let keys_store = Arc::clone(&store);
        let out_store = Arc::clone(&store);
        deferred(
            anchored().position(origin).snap_to_window().child(
                menu("drop-menu", title.clone(), &t)
                    .debug_selector(|| "drop-menu".to_owned())
                    .w(metrics::menu::DROP_WIDTH)
                    .rounded(radius::CARD)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(trap_tab(
                        div()
                            .id("drop-menu-items")
                            .track_focus(&self.focus)
                            .flex()
                            .flex_col()
                            .on_key_down(move |event, window, cx| {
                                menu_keys(&keys_store, &focus, event, window, cx);
                            })
                            .on_mouse_down_out(move |_, _, _| out_store.close_menus())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(menu_title(title, &t).text_size(font::SMALL))
                            .children(items),
                        &self.focus,
                    )),
            ),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests;
