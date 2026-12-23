//! What the window chrome shows, computed from the state without GPUI: the tab titles of the
//! title bar (`TitleBar.tsx`), the toolbar's tooltips and counts (`Toolbar.tsx`), the status
//! bar's texts (`StatusBar.tsx`) and the in-progress banner (`RebaseBanner.tsx`), and the
//! profile button's name, avatar and accessible name (from the active profile).
//!
//! The TS components computed these inline; they live here as pure functions so the views
//! only lay them out (rust-coding-standards.md §15.1). Every string is the TS text.

use gitaverse_ui_model::{AppState, OperationKind, PullMode, Tab, TabKind, ThemeKind};
use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::palette::css_color;
use gpui::Rgba;

// ------------------------------------------------------------------ title bar

/// The tooltip of a tab (TS `title`): `~/code/<name>` for a repository, the name otherwise.
pub fn tab_title(tab: &Tab) -> String {
    match tab.kind {
        TabKind::Repo => format!("~/code/{}", tab.name),
        TabKind::Folder => tab.path.clone().unwrap_or_else(|| tab.name.clone()),
        TabKind::Loading | TabKind::Start | TabKind::Imagination => tab.name.clone(),
    }
}

/// The tooltip of a tab that shows a linked worktree of `repository` (Rust addition): its
/// folder, and which repository it belongs to.
pub fn worktree_tab_title(tab: &Tab, repository: &str) -> String {
    let folder = tab.path.as_deref().unwrap_or(&tab.name);
    format!("{folder}\n{}", worktree_of(repository))
}

/// What a tab says of a linked worktree.
pub fn worktree_of(repository: &str) -> String {
    format!("worktree of {repository}")
}

/// The shortcut hint of the tab at `index` (`Ctrl 1` to `Ctrl 9`, nothing after the ninth).
pub fn tab_key(index: usize) -> String {
    if index < 9 {
        format!("Ctrl {}", index + 1)
    } else {
        String::new()
    }
}

/// The accessible name of a tab's close button.
pub fn close_tab_label(tab: &Tab) -> String {
    format!("Close {}", tab.name)
}

/// The name on the profile button when no profile is loaded (no bridge, or not read yet).
pub const PROFILE_FALLBACK_NAME: &str = "Profile";
/// The avatar's initials when no profile is loaded.
pub const PROFILE_FALLBACK_INITIALS: &str = "?";

/// The name shown on the profile button: the active profile's display name.
pub fn profile_name(s: &AppState) -> String {
    s.profile.view.as_ref().map_or_else(
        || PROFILE_FALLBACK_NAME.to_owned(),
        |v| v.display_name.clone(),
    )
}

/// The initials of the profile avatar (computed by the bridge from the display name).
pub fn profile_initials(s: &AppState) -> String {
    s.profile.view.as_ref().map_or_else(
        || PROFILE_FALLBACK_INITIALS.to_owned(),
        |v| v.initials.clone(),
    )
}

/// The colour of the profile avatar: the colour of the user's own commits in the graph, or the
/// muted colour without a profile (or with a colour the theme cannot read).
pub fn profile_color(s: &AppState, t: &Theme) -> Rgba {
    s.profile
        .view
        .as_ref()
        .and_then(|v| css_color(&v.color, t))
        .unwrap_or(t.muted)
}

/// The profile's git name or email is missing (only with a loaded profile).
pub fn profile_incomplete(s: &AppState) -> bool {
    s.profile
        .view
        .as_ref()
        .is_some_and(|v| !v.identity_complete())
}

/// The accessible name of the profile button.
pub fn profile_label(s: &AppState) -> String {
    let name = profile_name(s);
    if profile_incomplete(s) {
        format!("{name}, git name and email not set, edit profile")
    } else {
        format!("{name}, edit profile")
    }
}

/// The tooltip of the profile button.
pub fn profile_title(s: &AppState) -> &'static str {
    if profile_incomplete(s) {
        "Set your git name and email"
    } else {
        "Edit profile and git identity"
    }
}

// ------------------------------------------------------------------ toolbar

/// The tooltip of the toolbar's Imagination button (Rust addition): it opens the repository's
/// sketchbook tab, or focuses it.
pub const IMAGINATION_TITLE: &str = "Open Imagination (Ctrl+Shift+D)";

/// The pull modes of the toolbar's split button, with their menu title and subtitle (TS
/// `PULL_MODES`).
pub const PULL_MODES: [(PullMode, &str, &str); 3] = [
    (
        PullMode::Ff,
        "Fast-forward if possible",
        "Falls back to a merge commit",
    ),
    (
        PullMode::FfOnly,
        "Fast-forward only",
        "Refuses if the branches diverged",
    ),
    (
        PullMode::Rebase,
        "Rebase",
        "Replays your commits on top · autostash",
    ),
];

/// How the pull button describes a mode in its tooltip (TS `PULL_TITLES`).
pub fn pull_mode_title(mode: PullMode) -> &'static str {
    match mode {
        PullMode::Ff => "fast-forward if possible",
        PullMode::FfOnly => "fast-forward only",
        PullMode::Rebase => "rebase with autostash",
    }
}

/// The pull button's tooltip: `Pull · fast-forward if possible`.
pub fn pull_title(mode: PullMode) -> String {
    format!("Pull · {}", pull_mode_title(mode))
}

/// The undo button's tooltip and whether it is greyed out (`tb-btn off`).
pub fn undo_title(s: &AppState) -> (String, bool) {
    match s.hist.last() {
        Some(h) => (format!("Undo: {} (Ctrl+Z)", h.label), false),
        None => ("Nothing to undo".to_owned(), true),
    }
}

/// The redo button's tooltip and whether it is greyed out.
pub fn redo_title(s: &AppState) -> (String, bool) {
    match s.fut.last() {
        Some(h) => (format!("Redo: {} (Ctrl+Shift+Z)", h.label), false),
        None => ("Nothing to redo".to_owned(), true),
    }
}

/// The count on the pull button: `↓3` when the checked-out branch is behind, else empty.
pub fn pull_count(s: &AppState) -> String {
    match s.lanes.get(s.head) {
        Some(l) if l.behind > 0 => format!("↓{}", l.behind),
        _ => String::new(),
    }
}

/// The count on the push button: `↑2` when the checked-out branch is ahead, else empty.
pub fn push_count(s: &AppState) -> String {
    match s.lanes.get(s.head) {
        Some(l) if l.ahead > 0 => format!("↑{}", l.ahead),
        _ => String::new(),
    }
}

/// The placeholder text of the command-palette trigger.
pub const PALETTE_TRIGGER_TEXT: &str = "Run a command, find a branch or file";

// ------------------------------------------------------------------ status bar

/// The label of the theme switch (TS `THEME_LABEL`).
pub fn theme_label(kind: ThemeKind) -> &'static str {
    match kind {
        ThemeKind::Dark => "Dark",
        ThemeKind::Light => "Light",
        ThemeKind::HighContrast => "High contrast",
    }
}

/// The status bar's description of an operation in progress (TS `OPERATION`).
pub fn operation_text(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::None => NO_OPERATION,
        OperationKind::Merge => "Merge in progress",
        OperationKind::Rebase => "Rebase in progress",
        OperationKind::CherryPick => "Cherry-pick in progress",
        OperationKind::Revert => "Revert in progress",
        OperationKind::Bisect => "Bisect in progress",
    }
}

/// The status bar text when nothing is in progress.
pub const NO_OPERATION: &str = "No operation in progress";

/// A running operation in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationProgress {
    /// What runs (`Fetching origin, upstream`).
    pub label: String,
    /// Percent done; `None` while the progress is unknown (an indeterminate bar, no number).
    pub pct: Option<i32>,
    /// Offers Cancel (the demo's simulated operations; real ones run in git).
    pub cancellable: bool,
}

/// Everything the status bar shows (TS `StatusBar`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusModel {
    /// The checked-out branch (a real repository's HEAD name, or the demo lane).
    pub branch: String,
    /// `↑1 ↓0`, shown when the branch has an upstream (always in the demo).
    pub ahead_behind: Option<String>,
    /// What is in progress, or [`NO_OPERATION`].
    pub operation: &'static str,
    /// An operation is in progress (the text is drawn in the warning colour).
    pub busy: bool,
    /// The running operation.
    pub progress: Option<OperationProgress>,
    /// A real repository's path (shown on the right, with itself as tooltip).
    pub path: Option<String>,
    /// The demo's auto-fetch note and LFS line.
    pub demo_notes: Option<(String, &'static str)>,
    /// A real repository's last fetch.
    pub last_fetch: Option<String>,
    /// The active real repository's live updates are degraded (Rust addition): a short note
    /// and its tooltip.
    pub live_note: Option<(&'static str, String)>,
    /// The theme switch label.
    pub theme: &'static str,
}

/// The status bar of `s` (TS `StatusBar`).
pub fn status_model(s: &AppState) -> StatusModel {
    let lane = s.lanes.get(s.head);
    let real = s.repo.as_ref();
    let kind = real.map_or(OperationKind::None, |r| r.operation.kind);
    let busy = match real {
        Some(_) => kind != OperationKind::None,
        None => s.rebase.is_some(),
    };
    let operation = match real {
        Some(_) => operation_text(kind),
        None if s.rebase.is_some() => operation_text(OperationKind::Rebase),
        None => NO_OPERATION,
    };
    let branch = match real {
        Some(r) => r.head_name.clone(),
        None => lane.map(|l| l.name.clone()).unwrap_or_default(),
    };
    let has_upstream = lane.is_some_and(|l| l.up.is_some());
    let ahead_behind = (has_upstream || real.is_none()).then(|| {
        format!(
            "↑{} ↓{}",
            lane.map_or(0, |l| l.ahead),
            lane.map_or(0, |l| l.behind)
        )
    });
    let progress = s.op.as_ref().map(|op| OperationProgress {
        label: op.label.clone(),
        pct: (op.pct >= 0).then_some(op.pct),
        cancellable: real.is_none(),
    });
    StatusModel {
        branch,
        ahead_behind,
        operation,
        busy,
        progress,
        path: real.map(|r| r.path.clone()),
        demo_notes: real.is_none().then(|| {
            (
                format!("Auto-fetch every 5 min · last {}", s.last_fetch),
                "LFS · 3 objects",
            )
        }),
        last_fetch: real.map(|_| format!("Last fetch · {}", s.last_fetch)),
        live_note: s
            .active_tab()
            .and_then(|t| t.repo_id.as_deref())
            .and_then(|id| s.degraded.get(id))
            .filter(|reasons| !reasons.is_empty())
            .map(|reasons| live_note(reasons)),
        theme: theme_label(s.theme),
    }
}

/// The status bar's note on degraded live updates and its tooltip, from the core's
/// `repo.degraded` reasons.
fn live_note(reasons: &[String]) -> (&'static str, String) {
    let watch = reasons.iter().any(|r| r != "untrackedFilesOverThreshold");
    let text = if watch {
        "Live updates limited"
    } else {
        "Untracked files hidden"
    };
    let tip: Vec<&str> = reasons
        .iter()
        .map(|r| match r.as_str() {
            "worktreeWatchUnavailable" => {
                "File changes are not watched (the system's file watch limit may be reached); \
                 they are checked every 5 s while the window has focus."
            }
            "watchUnavailable" => {
                "This repository is not watched; changes are checked every 5 s while the window \
                 has focus."
            }
            "untrackedFilesOverThreshold" => {
                "Too many untracked files to list; they are counted again every 5 minutes."
            }
            _ => "Live updates are degraded.",
        })
        .collect();
    (text, tip.join(" "))
}

/// The text of the shortcuts link.
pub const SHORTCUTS_LINK: &str = "Ctrl / shortcuts";

// ------------------------------------------------------------------ banner

/// The verb of an operation's banner (TS `OPERATION_NAMES`).
pub fn operation_verb(kind: OperationKind) -> &'static str {
    match kind {
        OperationKind::None => "",
        OperationKind::Merge => "Merging",
        OperationKind::Rebase => "Rebasing",
        OperationKind::CherryPick => "Cherry-picking",
        OperationKind::Revert => "Reverting",
        OperationKind::Bisect => "Bisecting",
    }
}

/// The banner of a real repository in the middle of an operation (TS `OperationBanner`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationBanner {
    /// What is in progress (never `None`).
    pub kind: OperationKind,
    /// The checked-out branch.
    pub head_name: String,
    /// ` — 2 of 5` while git reports steps, else empty.
    pub step: String,
    /// Conflicted files left.
    pub conflicts: usize,
}

impl OperationBanner {
    /// The bold first line before the branch name (`Merging`).
    pub fn verb(&self) -> &'static str {
        operation_verb(self.kind)
    }

    /// No conflicted file is left, so Continue is enabled.
    pub fn ready(&self) -> bool {
        self.conflicts == 0
    }

    /// The second line.
    pub fn detail(&self) -> String {
        if self.ready() {
            return "No conflicts left — continue to finish".to_owned();
        }
        let n = self.conflicts;
        let (noun, pronoun) = if n == 1 {
            ("file", "it")
        } else {
            ("files", "them")
        };
        format!("{n} conflicted {noun}: resolve in your editor, then stage {pronoun}")
    }

    /// Offers "Skip commit" (rebase, cherry-pick and revert).
    pub fn can_skip(&self) -> bool {
        matches!(
            self.kind,
            OperationKind::Rebase | OperationKind::CherryPick | OperationKind::Revert
        )
    }

    /// Shows the merge icon (`call_merge`) rather than the branch icon (`alt_route`).
    pub fn is_merge(&self) -> bool {
        self.kind == OperationKind::Merge
    }

    /// The Continue button's tooltip.
    pub fn continue_title(&self) -> &'static str {
        if self.ready() {
            "Continue"
        } else {
            CONTINUE_BLOCKED
        }
    }
}

/// The Continue tooltip, and the toast, while conflicted files are left.
pub const CONTINUE_BLOCKED: &str = "Resolve and stage every conflicted file first";

/// The demo's scripted rebase: the second line of its banner.
pub fn demo_banner_detail(resolved: bool) -> &'static str {
    if resolved {
        "All conflicts resolved — continue to finish"
    } else {
        "Stopped at \"Handle mixed line endings in one file\" · 1 conflicted file: src/diff/eol.ts"
    }
}

/// The demo's Continue tooltip.
pub fn demo_continue_title(resolved: bool) -> &'static str {
    if resolved {
        "Continue rebase"
    } else {
        "Resolve all conflicts first"
    }
}

/// What the in-progress banner shows (TS `RebaseBanner`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerModel {
    /// Nothing in progress.
    Hidden,
    /// The demo's scripted rebase, stopped on its conflict.
    Demo {
        /// The conflict is resolved (Continue enabled).
        resolved: bool,
    },
    /// A real repository's operation.
    Operation(OperationBanner),
    /// The folder of the tab's worktree was removed by another program (F-066).
    Removed(RemovedBanner),
}

/// The banner of a tab whose worktree was removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedBanner {
    /// "The worktree shop-login was removed".
    pub title: String,
    /// What can still be done in the tab.
    pub detail: &'static str,
    /// The button and the folder it opens: where the worktree is now when it was moved, else the
    /// main folder, when it can be opened.
    pub open: Option<(String, String)>,
}

fn removed_banner(s: &AppState) -> Option<RemovedBanner> {
    let list = s.active_worktrees()?;
    let typed = !s.summary.trim().is_empty() || !s.desc.trim().is_empty();
    let removed = list.removed.as_ref()?;
    let moved = removed
        .moved_to
        .clone()
        .map(|to| ("Open it".to_owned(), to));
    Some(RemovedBanner {
        title: removed.removed_words(),
        detail: if typed {
            "What you see is how it was before. Your commit message is still here: copy it before you \
             close this tab."
        } else {
            "What you see is how it was before. This tab closes when you go to another one."
        },
        open: moved.or_else(|| {
            let main = list.main_to_open()?;
            Some((format!("Open {}", main.name()), main.path.clone()))
        }),
    })
}

/// The banner of `s`: a removed worktree, a real repository's operation, the demo's rebase, or
/// nothing.
pub fn banner_model(s: &AppState) -> BannerModel {
    if let Some(removed) = removed_banner(s) {
        return BannerModel::Removed(removed);
    }
    let tab = s.active_tab();
    if tab.is_some_and(|t| t.repo_id.is_some()) {
        let Some(repo) = &s.repo else {
            return BannerModel::Hidden;
        };
        let op = &repo.operation;
        if op.kind == OperationKind::None {
            return BannerModel::Hidden;
        }
        let step = match (op.current, op.total) {
            (Some(current), Some(total)) => format!(" — {current} of {total}"),
            _ => String::new(),
        };
        return BannerModel::Operation(OperationBanner {
            kind: op.kind,
            head_name: repo.head_name.clone(),
            step,
            conflicts: repo.conflicted.len(),
        });
    }
    match (&s.rebase, tab) {
        (Some(rebase), Some(t)) if t.kind == TabKind::Repo => BannerModel::Demo {
            resolved: rebase.resolved,
        },
        _ => BannerModel::Hidden,
    }
}

#[cfg(test)]
mod tests;
