//! The Repositories section of a folder tab's home (Rust addition, F-195): the git
//! repositories found below the folder, each with its branch, its uncommitted changes and its
//! last commit, opened one at a time or many at once.
//!
//! [`FolderRepoList`] lays out what `gitaverse_ui_model::folder_repos` writes: the header line
//! (a live region) with the link buttons Stop, "Scan deeper" and "Try again" right after its
//! text, then the filter, "Scan again" and the open button; and the list. Nothing is drawn under
//! the list. Every text that depends on the state comes from the view model; the fixed labels
//! and names here ([`HEADING`], the row menu's entries, the names of a row's check box and menu
//! button) are the view's own.
//!
//! The list keeps a frame of rows (the visible rows and what each one shows), rebuilt only
//! when the rows, the filter, the folder or the open tabs change: the selection, the cursor
//! and hovering are read while the rows draw, so they never rebuild it
//! ([`FolderRepoList::frames_built`]). Above [`VIRTUALISE_ABOVE`] rows the list is virtualised
//! (GPUI Kit's `v_virtual_list`) and tells the store how far it shows, so the summaries further
//! down load as it scrolls.
//!
//! A row lays out in columns of fixed width (`sizes::FOLDER_REPO_*_STEPS`), so every row puts
//! its path, chips, branch, state and age at the same x; the last commit takes what is left and
//! ends with an ellipsis. The chips' column is always there, sized for `open` and the widest
//! kind's chip of any row listed ([`chips_steps`]), so it never moves when a tab opens; `open`
//! comes first, so the open chips line up, and every chip is one word in a pill as high as the
//! branch's. Only on a row with three chips (`open`, a kind, `link`) does the kind's chip give
//! way. Every state starts with a dot, so the words line up. GPUI draws a tooltip at the
//! pointer, so each of a row's tooltips belongs to the part it explains, never the whole row:
//! the last commit and its age (its full summary, author and date), the state (said in full
//! whenever it is not `clean`, or why it could not be read) and the chips (the kind in full, or
//! why a bare repository has nothing to show). None shows while a menu or overlay is open.
//!
//! A tick means "Open selected will open this": the check box of a bare row and of a row a tab
//! shows is drawn disabled (a faint border, no pointer, no click action, and its accessible
//! description says why; GPUI 0.3.9 has no accessible disabled state), and Space and Ctrl+A
//! leave those rows out.
//!
//! Keyboard: the list is one tab stop (`Role::List`); Up, Down, Home, End, Page Up and Page
//! Down move the cursor (the active descendant, scrolled into view), Enter opens its
//! repository, Space selects it, Ctrl+A (Cmd+A on macOS) selects every visible row that can be
//! ticked, Escape
//! selects none and Shift+F10 opens the cursor row's menu. A right click or the row's
//! `MoreHoriz` button (shown on hover and on the cursor row) opens the same menu.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::folder_repos::{
    FILTER_PLACEHOLDER, FolderRepo, FolderRepoKind, FolderRepoRow, FolderRepos, HeaderText,
    ListMove, RowChip, RowText, SCAN_AGAIN, SCAN_DEEPER, SCAN_FOR_REPOSITORIES, STATE_DOT, STOP,
    ScanStatus, ServicesLine, ServicesState, TRY_AGAIN, TooltipOn, check_note, header_text,
    kind_chips, list_name, open_button, row_aria, row_text, selectable, selected_paths,
    visible_rows,
};
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{control, font, icon, radius, row, space};
use gitaverse_ui_theme::widgets::{
    Button, ContextMenu, FocusRing as _, IconButton, MenuItem, announced, bare_input,
    eyebrow_heading, filter_box, static_text, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, fonts, palette, theme};
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, CursorStyle, Div, Entity, FocusHandle,
    FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, Rgba, Role, ScrollHandle, ScrollStrategy,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, Subscription, Toggled,
    Window, div, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{VirtualListScrollHandle, v_virtual_list};

use crate::sizes;

/// The section's heading (an eyebrow, upper-cased on screen).
pub const HEADING: &str = "Repositories";
/// The filter's accessible name.
pub const FILTER_LABEL: &str = "Filter repositories";
/// The row menu's entry that opens the repository.
pub const MENU_OPEN: &str = "Open";
/// The row menu's entry that opens the repository and shows its Architecture.
pub const MENU_ARCHITECTURE: &str = "Architecture";
/// The row menu's entry that opens a terminal in the repository's folder.
pub const MENU_TERMINAL: &str = "Open in terminal";
/// The row menu's entry that shows the folder in the system's file browser.
pub const MENU_REVEAL: &str = "Reveal in file browser";
/// The row menu's entry that copies the repository's path.
pub const MENU_COPY_PATH: &str = "Copy path";
/// Between the groups of a row's services line, before its source and before its drift.
const SERVICES_SEPARATOR: &str = " · ";
/// Above this many visible rows the list is virtualised.
pub const VIRTUALISE_ABOVE: usize = 50;

/// The accessible name of a row's check box: `Select shop/api`.
pub fn check_name(rel: &str) -> String {
    format!("Select {rel}")
}

/// The accessible name of a row's menu button: `More actions for shop/api`.
pub fn more_name(rel: &str) -> String {
    format!("More actions for {rel}")
}

/// The accessible name of a row's menu: `Actions for shop/api`.
pub fn menu_name(rel: &str) -> String {
    format!("Actions for {rel}")
}

/// An entry of a row's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction {
    /// Opens the repository (its tab).
    Open,
    /// Opens the repository and shows its Architecture.
    Architecture,
    /// Opens a terminal in its folder.
    Terminal,
    /// Shows its folder in the system's file browser.
    Reveal,
    /// Copies its path.
    CopyPath,
}

impl RowAction {
    /// The entry's label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => MENU_OPEN,
            Self::Architecture => MENU_ARCHITECTURE,
            Self::Terminal => MENU_TERMINAL,
            Self::Reveal => MENU_REVEAL,
            Self::CopyPath => MENU_COPY_PATH,
        }
    }

    /// The entry's element id (its debug selector is `menu-item-<id>`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "folder-repo-menu-open",
            Self::Architecture => "folder-repo-menu-architecture",
            Self::Terminal => "folder-repo-menu-terminal",
            Self::Reveal => "folder-repo-menu-reveal",
            Self::CopyPath => "folder-repo-menu-copy",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Open => IconName::OpenInNew,
            Self::Architecture => IconName::AccountTree,
            Self::Terminal => IconName::Terminal,
            Self::Reveal => IconName::FolderOpen,
            Self::CopyPath => IconName::ContentCopy,
        }
    }
}

/// The entries of a row's menu: a bare repository has no working folder to open.
pub fn menu_actions(bare: bool) -> Vec<RowAction> {
    let mut actions = Vec::with_capacity(5);
    if !bare {
        actions.extend([RowAction::Open, RowAction::Architecture]);
    }
    actions.extend([RowAction::Terminal, RowAction::Reveal, RowAction::CopyPath]);
    actions
}

/// The glyph before a row's path (ui-spec §0): `ForkRight` for a linked worktree,
/// `OpenInNew` for a repository reached through a symbolic link, else `Folder`.
pub fn kind_icon(repo: &FolderRepo) -> IconName {
    if matches!(repo.kind, FolderRepoKind::LinkedWorktree { .. }) {
        IconName::ForkRight
    } else if repo.via_symlink {
        IconName::OpenInNew
    } else {
        IconName::Folder
    }
}

// ------------------------------------------------------------------ the columns

/// The widths of a row's columns, the same on every row so each column starts at the same x
/// (`sizes::FOLDER_REPO_*_STEPS`). The last commit takes what is left between the state and
/// the age.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Columns {
    /// The check box and the kind's glyph.
    lead: Pixels,
    /// The relative path.
    path: Pixels,
    /// The chips ([`chips_steps`]).
    chips: Pixels,
    /// The branch.
    branch: Pixels,
    /// The changes, then ahead and behind.
    state: Pixels,
    /// The last commit's age, right-aligned.
    age: Pixels,
    /// The menu button at the end.
    more: Pixels,
    /// Between two columns.
    gap: Pixels,
}

impl Columns {
    /// The columns of a list whose chips' column is `chips_steps` steps wide ([`chips_steps`]).
    fn new(chips_steps: f32) -> Self {
        let step = |n: f32| sizes::FOLDER_REPO_COLUMN_STEP * n;
        Self {
            lead: space::PX14 + space::PX8 + icon::SMALL,
            path: step(sizes::FOLDER_REPO_PATH_STEPS),
            chips: step(chips_steps),
            branch: step(sizes::FOLDER_REPO_BRANCH_STEPS),
            state: step(sizes::FOLDER_REPO_STATE_STEPS),
            age: step(sizes::FOLDER_REPO_AGE_STEPS),
            more: icon::BUTTON + control::ICON_BUTTON_PADDING * 2.0,
            gap: space::PX8,
        }
    }

    /// What the last commit gets in a row `inner` wide (inside its padding and border).
    #[cfg(test)]
    fn last_commit(&self, inner: Pixels) -> Pixels {
        let fixed = [
            self.lead,
            self.path,
            self.chips,
            self.branch,
            self.state,
            self.age,
            self.more,
        ];
        let widths: Pixels = fixed.iter().copied().sum();
        // Eight columns, seven gaps.
        inner - widths - self.gap * 7.0
    }
}

/// How wide a chip draws (`sizes::FOLDER_REPO_CHIP_*`).
fn chip_width(chip: RowChip) -> Pixels {
    match chip {
        RowChip::Open => sizes::FOLDER_REPO_CHIP_OPEN,
        RowChip::Worktree => sizes::FOLDER_REPO_CHIP_WORKTREE,
        RowChip::Submodule => sizes::FOLDER_REPO_CHIP_SUBMODULE,
        RowChip::Bare => sizes::FOLDER_REPO_CHIP_BARE,
        RowChip::Link => sizes::FOLDER_REPO_CHIP_LINK,
    }
}

/// How wide `chips` draw side by side.
fn chips_width(chips: &[RowChip]) -> Pixels {
    let gaps = chips.len().saturating_sub(1);
    chips.iter().map(|c| chip_width(*c)).sum::<Pixels>()
        + sizes::FOLDER_REPO_CHIP_GAP * f32::from(u8::try_from(gaps).unwrap_or(u8::MAX))
}

/// The chips' column of `rows`, in steps: `open` and the widest kind's chip of any row listed,
/// whether a tab shows that row now or not, so the column never moves when a tab opens (and
/// is `open` alone when no row has a kind's chip). A row with a kind and `link` fits whole too;
/// only one that also has `open` lets its kind's chip give way.
fn chips_steps(rows: &[FolderRepoRow]) -> f32 {
    let open = chip_width(RowChip::Open);
    let need = rows
        .iter()
        .map(|row| {
            let kinds = kind_chips(&row.repo);
            let widest = kinds
                .iter()
                .map(|c| chip_width(*c))
                .fold(Pixels::ZERO, |a, b| if b > a { b } else { a });
            let with_open = if kinds.is_empty() {
                open
            } else {
                open + sizes::FOLDER_REPO_CHIP_GAP + widest
            };
            let together = chips_width(&kinds);
            if together > with_open {
                together
            } else {
                with_open
            }
        })
        .fold(open, |a, b| if b > a { b } else { a });
    (need / sizes::FOLDER_REPO_COLUMN_STEP).ceil()
}

/// How a chip is drawn: `open` is filled in the accent with a check (a tab shows the
/// repository), the others are outlined; the branch pill ([`branch_pill_look`]) is outlined
/// and mono, so the two never look alike, in any theme.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ChipLook {
    border: Rgba,
    bg: Rgba,
    text: Rgba,
    check: bool,
    mono: bool,
}

fn chip_look(t: &Theme, open: bool) -> ChipLook {
    if open {
        ChipLook {
            border: t.accent,
            bg: t.accent,
            text: t.ink,
            check: true,
            mono: false,
        }
    } else {
        ChipLook {
            border: t.line2,
            bg: palette::TRANSPARENT,
            text: t.muted,
            check: false,
            mono: false,
        }
    }
}

/// The border of a row's check box: the accent when ticked, the faint line when it cannot be
/// ticked (a bare row, or one a tab shows), else the stronger line.
fn check_border(t: &Theme, can_tick: bool, ticked: bool) -> Rgba {
    if ticked {
        t.accent
    } else if can_tick {
        t.line2
    } else {
        t.line
    }
}

/// The pointer over a row's check box: a hand when it can be ticked, else the arrow. It is set
/// either way, as the row under it shows a hand and the box would otherwise inherit it.
fn check_cursor(can_tick: bool) -> CursorStyle {
    if can_tick {
        CursorStyle::PointingHand
    } else {
        CursorStyle::Arrow
    }
}

/// The branch pill: the graph's ref pills, outlined in the accent, mono.
fn branch_pill_look(t: &Theme) -> ChipLook {
    ChipLook {
        border: t.accent,
        bg: t.accent_soft,
        text: t.text,
        check: false,
        mono: true,
    }
}

/// How the state is drawn: the dot's colour, the words' colour and weight.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StateLook {
    dot: Rgba,
    words: Rgba,
    weight: FontWeight,
}

/// The state's look; every state starts with a dot. "● 3 changed" is in the warning colour;
/// where the theme's warning colour is its accent (high contrast: the selected row's tint, the
/// branch pill and the open chip are that colour too), the dot keeps it and the words are in
/// the text colour, semibold. "● clean" has its dot in the added colour and its word muted,
/// "● could not be read" is in the error colour and "● reading…" is faint.
fn state_look(t: &Theme, text: &RowText) -> StateLook {
    let plain = |c: Rgba| StateLook {
        dot: c,
        words: c,
        weight: FontWeight::NORMAL,
    };
    if text.state_error {
        plain(t.del)
    } else if text.state_warn {
        if t.warn == t.accent {
            StateLook {
                dot: t.warn,
                words: t.text,
                weight: font::SEMIBOLD,
            }
        } else {
            plain(t.warn)
        }
    } else if text.state_faint {
        plain(t.faint)
    } else {
        StateLook {
            dot: t.add,
            words: t.muted,
            weight: FontWeight::NORMAL,
        }
    }
}

// ------------------------------------------------------------------ the frame

/// What the rows are laid out from (never the selection or the cursor).
struct FrameKey {
    folder: String,
    rows: Vec<FolderRepoRow>,
    filter: String,
    open: BTreeSet<String>,
}

impl FrameKey {
    fn matches(&self, folder: &str, r: &FolderRepos, open: &BTreeSet<String>) -> bool {
        self.folder == folder
            && self.filter == r.filter
            && self.open == *open
            && self.rows == r.rows
    }
}

/// A visible row of the frame.
struct FrameRow {
    /// Its index in `FolderRepos::rows`.
    index: usize,
    /// Its repository's path.
    path: String,
    /// What it shows.
    text: RowText,
    /// A tab shows its repository.
    open: bool,
    /// Its services line is ready: the row is [`sizes::FOLDER_REPO_LINE_HEIGHT`] taller.
    has_line: bool,
}

/// What a row's services line says, groups and source: the end of its debug selector.
fn line_text(line: &ServicesLine) -> String {
    let words = line.groups.iter().map(|g| g.text.as_str());
    words
        .chain((!line.source.is_empty()).then_some(line.source.as_str()))
        .collect::<Vec<_>>()
        .join(SERVICES_SEPARATOR)
}

/// How high a row is: [`row::FILE`], plus the services line's height when it has one.
fn row_height(has_line: bool) -> Pixels {
    if has_line {
        row::FILE + sizes::FOLDER_REPO_LINE_HEIGHT
    } else {
        row::FILE
    }
}

/// The rows of the last render.
#[derive(Default)]
struct Frame {
    key: Option<FrameKey>,
    rows: Vec<FrameRow>,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// The chips' column, in steps ([`chips_steps`] of every row listed, filtered out or not).
    chips_steps: f32,
}

impl Frame {
    fn position(&self, path: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.path == path)
    }

    fn virtualised(&self) -> bool {
        self.rows.len() > VIRTUALISE_ABOVE
    }
}

/// A row menu that is open.
struct RowMenu {
    path: String,
    rel: String,
    bare: bool,
    at: Point<Pixels>,
    /// The highlighted entry (Up, Down, Enter).
    active: usize,
}

// ------------------------------------------------------------------ the view

/// The Repositories section of the active folder tab's home; the folder home builds it with
/// `cx.new(|cx| FolderRepoList::new(store, cx))` and draws it under its cards.
pub struct FolderRepoList {
    store: Entity<StoreHandle>,
    focus: FocusHandle,
    menu_focus: FocusHandle,
    plain_scroll: ScrollHandle,
    virtual_scroll: VirtualListScrollHandle,
    /// The filter input and its subscription, made on first use (it needs the window).
    filter: Option<(Entity<InputState>, Subscription)>,
    frame: Rc<Frame>,
    menu: Option<RowMenu>,
    /// The last row index the list told the store it shows.
    noted: Option<usize>,
    frames_built: usize,
    rows_drawn: usize,
}

impl FolderRepoList {
    /// The section over the store; it re-renders on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            // A tracked handle carries its own tab-stop flag (GPUI ignores the element's).
            focus: cx.focus_handle().tab_stop(true),
            menu_focus: cx.focus_handle(),
            plain_scroll: ScrollHandle::new(),
            virtual_scroll: VirtualListScrollHandle::new(),
            filter: None,
            frame: Rc::new(Frame::default()),
            menu: None,
            noted: None,
            frames_built: 0,
            rows_drawn: 0,
        }
    }

    /// The list's focus handle (its one tab stop).
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// How many times the rows were laid out (tests: hovering, the cursor and the selection
    /// reuse them).
    pub fn frames_built(&self) -> usize {
        self.frames_built
    }

    /// How many row elements the last draw of the list built (tests: a long list builds only
    /// what it shows).
    pub fn rows_drawn(&self) -> usize {
        self.rows_drawn
    }

    /// The path of the row whose menu is open, if one is (tests).
    pub fn menu_path(&self) -> Option<&str> {
        self.menu.as_ref().map(|m| m.path.as_str())
    }

    fn app_store(&self, cx: &gpui::App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }

    /// Lays out the rows again when what they are made from changed.
    fn build(&mut self, folder: &str, r: &FolderRepos, s: &AppState, now: i64) {
        let open = s.open_repo_paths();
        if self
            .frame
            .key
            .as_ref()
            .is_some_and(|k| k.matches(folder, r, &open))
        {
            return;
        }
        let rows: Vec<FrameRow> = visible_rows(r)
            .into_iter()
            .filter_map(|index| {
                let row = r.rows.get(index)?;
                let is_open = open.contains(&row.repo.path);
                Some(FrameRow {
                    index,
                    path: row.repo.path.clone(),
                    text: row_text(row, is_open, now),
                    open: is_open,
                    has_line: matches!(row.services, ServicesState::Ready(_)),
                })
            })
            .collect();
        let sizes = Rc::new(
            rows.iter()
                .map(|fr| size(px(0.0), row_height(fr.has_line)))
                .collect(),
        );
        self.frame = Rc::new(Frame {
            chips_steps: chips_steps(&r.rows),
            key: Some(FrameKey {
                folder: folder.to_owned(),
                rows: r.rows.clone(),
                filter: r.filter.clone(),
                open,
            }),
            rows,
            sizes,
        });
        self.noted = None;
        self.frames_built += 1;
    }

    /// How many rows a page holds: what the list's viewport shows.
    fn page_rows(&self) -> usize {
        let height = if self.frame.virtualised() {
            self.virtual_scroll.base_handle().bounds().size.height
        } else {
            self.plain_scroll.bounds().size.height
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole number of rows of a viewport a few hundred pixels high"
        )]
        let rows = (height / row::FILE).floor().max(0.0) as usize;
        if rows == 0 {
            sizes::FOLDER_REPOS_LIST_ROWS
        } else {
            rows
        }
    }

    /// Scrolls the visible row `ix` into view.
    fn scroll_to(&self, ix: usize) {
        if self.frame.virtualised() {
            self.virtual_scroll
                .scroll_to_item(ix, ScrollStrategy::Nearest);
        } else {
            self.plain_scroll.scroll_to_item(ix);
        }
    }

    /// Scrolls the cursor row into view.
    fn reveal_cursor(&self, store: &AppStore) {
        let s = store.state();
        let ix = s
            .active_folder_repos()
            .and_then(|r| r.cursor.as_deref())
            .and_then(|c| self.frame.position(c));
        if let Some(ix) = ix {
            self.scroll_to(ix);
        }
    }

    /// The list's keys (see the module docs).
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let ks = &event.keystroke;
        let m = ks.modifiers;
        let plain = !m.modified();
        let store = self.app_store(cx);
        let s = store.state();
        let Some(r) = s.active_folder_repos() else {
            return;
        };
        let cursor = r.cursor.clone();
        let mv = match ks.key.as_str() {
            "up" => Some(ListMove::Up),
            "down" => Some(ListMove::Down),
            "home" => Some(ListMove::Home),
            "end" => Some(ListMove::End),
            "pageup" => Some(ListMove::PageUp),
            "pagedown" => Some(ListMove::PageDown),
            _ => None,
        };
        match (ks.key.as_str(), mv) {
            (_, Some(mv)) if plain => {
                store.move_folder_repo_cursor(mv, self.page_rows());
                self.reveal_cursor(&store);
            }
            ("enter" | "space", _) if plain => {
                if let Some(path) = cursor {
                    if ks.key == "enter" {
                        store.open_folder_repo(&path);
                    } else {
                        store.toggle_folder_repo(&path);
                    }
                } else {
                    // No cursor yet: the first row gets it.
                    store.move_folder_repo_cursor(ListMove::Home, 1);
                    self.reveal_cursor(&store);
                }
            }
            ("a", _) if m.secondary() && !m.shift && !m.alt => store.select_all_folder_repos(),
            ("escape", _) if plain && !r.selected.is_empty() => {
                store.clear_folder_repo_selection();
            }
            ("f10", _) if m.shift && !m.control && !m.alt && !m.platform => {
                let Some(path) = cursor else {
                    return;
                };
                let Some(row) = r.row(&path) else {
                    return;
                };
                let at = self.row_anchor(&path);
                self.open_menu(row, at, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    /// Where a menu opened from the keyboard goes: under the row `path` when it is drawn, else
    /// at the list's corner.
    fn row_anchor(&self, path: &str) -> Point<Pixels> {
        let offset = point(space::PX24, row::FILE);
        let list = if self.frame.virtualised() {
            self.virtual_scroll.base_handle().bounds()
        } else {
            self.plain_scroll.bounds()
        };
        let item = self.frame.position(path).and_then(|ix| {
            if self.frame.virtualised() {
                None
            } else {
                self.plain_scroll.bounds_for_item(ix)
            }
        });
        item.unwrap_or(list).origin + offset
    }

    /// Opens the menu of `row` at `at`.
    fn open_menu(
        &mut self,
        row: &FolderRepoRow,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.menu = Some(RowMenu {
            path: row.repo.path.clone(),
            rel: row.repo.rel.clone(),
            bare: row.is_bare(),
            at,
            active: 0,
        });
        self.menu_focus.focus(window, cx);
        cx.notify();
    }

    /// Opens the menu of the row `path` (a right click or its menu button).
    fn open_menu_of(
        &mut self,
        path: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let s = self.store.read(cx).state();
        let Some(row) = s.active_folder_repos().and_then(|r| r.row(path)).cloned() else {
            return;
        };
        self.open_menu(&row, at, window, cx);
    }

    /// Closes the menu; `refocus` gives the focus back to the list (Escape, an entry run).
    fn close_menu(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.menu.take().is_some() {
            if refocus {
                self.focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    /// Runs `action` on the repository at `path` and closes the menu.
    fn run_action(
        &mut self,
        action: RowAction,
        path: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.close_menu(true, window, cx);
        let store = self.app_store(cx);
        match action {
            RowAction::Open => store.open_folder_repo(path),
            RowAction::Architecture => store.open_folder_repo_architecture(path),
            RowAction::Terminal => store.open_folder_repo_terminal(path),
            RowAction::Reveal => cx.open_with_system(&PathBuf::from(path)),
            RowAction::CopyPath => store.copy_folder_repo_path(path),
        }
    }

    /// The menu's keys: Up and Down move the highlight, Enter and Space run it, Escape closes.
    fn on_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let actions = menu_actions(menu.bare);
        let last = actions.len().saturating_sub(1);
        match event.keystroke.key.as_str() {
            "down" => menu.active = (menu.active + 1).min(last),
            "up" => menu.active = menu.active.saturating_sub(1),
            "home" => menu.active = 0,
            "end" => menu.active = last,
            "enter" | "space" => {
                let path = menu.path.clone();
                if let Some(action) = actions.get(menu.active).copied() {
                    self.run_action(action, &path, window, cx);
                }
            }
            "escape" => self.close_menu(true, window, cx),
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    /// The rows `range` of the frame, as list items.
    fn draw_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let frame = Rc::clone(&self.frame);
        let s = self.store.read(cx).state();
        let store = self.app_store(cx);
        let now = store.now_ms();
        let Some(r) = s.active_folder_repos() else {
            return Vec::new();
        };
        let total = frame.rows.len();
        if frame.virtualised() && range.end > 0 && self.noted != Some(range.end) {
            self.noted = Some(range.end);
            store.note_folder_rows_shown(range.end - 1);
        }
        let look = RowLook {
            total,
            focused: self.focus.contains_focused(window, cx),
            keyboard: window.last_input_was_keyboard(),
            now,
            tips: self.menu.is_none() && !s.menu_or_overlay_open(),
            columns: Columns::new(frame.chips_steps),
        };
        let rows: Vec<AnyElement> = range
            .filter_map(|ix| {
                let fr = frame.rows.get(ix)?;
                let row = r
                    .rows
                    .get(fr.index)
                    .filter(|row| row.repo.path == fr.path)
                    .or_else(|| r.row(&fr.path))?;
                Some(Self::row_element(ix, fr, row, r, look, &t, cx))
            })
            .collect();
        self.rows_drawn = rows.len();
        rows
    }

    /// One row.
    fn row_element(
        pos: usize,
        fr: &FrameRow,
        row: &FolderRepoRow,
        r: &FolderRepos,
        look: RowLook,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let path = row.repo.path.clone();
        let rel = row.repo.rel.clone();
        let text = &fr.text;
        // A tick means "Open selected will open this": never on a bare row or an open one.
        let can_tick = selectable(row, fr.open);
        let selected = can_tick && r.selected.contains(&path);
        let active = look.focused && r.cursor.as_deref() == Some(path.as_str());
        let name = row_aria(row, fr.open, selected, look.now);
        let group = SharedString::from(format!("folder-repo-row-{path}"));

        let check = {
            let p = path.clone();
            let debug = format!("folder-repo-check:{rel}");
            div()
                .id(SharedString::from(format!("folder-repo-check-{path}")))
                .debug_selector(move || debug)
                .role(Role::CheckBox)
                .aria_label(check_name(&rel))
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(space::PX14)
                .rounded(radius::HAIRLINE)
                .border_1()
                .border_color(check_border(t, can_tick, selected))
                .bg(if selected {
                    t.accent
                } else {
                    palette::TRANSPARENT
                })
                .when(selected, |d| {
                    d.child(Icon::new(IconName::Check).size(space::PX12).color(t.ink))
                })
                // Set on the box itself either way: the row's own pointer would show through.
                .cursor(check_cursor(can_tick))
                .map(|d| {
                    if can_tick {
                        d.on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.focus.focus(window, cx);
                                this.app_store(cx).toggle_folder_repo(&p);
                            },
                        ))
                    } else {
                        // Disabled: no click action, and a click on it does not open the row.
                        d.aria_description(check_note(row, fr.open).unwrap_or_default())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    }
                })
        };
        let cols = look.columns;
        let tip = |part: TooltipOn, d: gpui::Stateful<Div>| {
            let said = text.tooltip(part);
            if look.tips && !said.is_empty() {
                d.tooltip(tooltip(said.to_owned()))
            } else {
                d
            }
        };
        // A column: fixed width, its content clipped.
        let column = |width: Pixels| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .w(width)
                .min_w_0()
                .overflow_hidden()
        };
        let lead = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::PX8)
            .w(cols.lead)
            .child(check)
            .child(
                Icon::new(kind_icon(&row.repo))
                    .size(icon::SMALL)
                    .color(t.muted),
            );
        let rel_path = {
            let debug = format!("folder-repo-path:{rel}");
            column(cols.path)
                .debug_selector(move || debug)
                .text_size(font::UI)
                .when(!text.parent.is_empty(), |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(t.faint)
                            .child(text.parent.clone()),
                    )
                })
                .child(
                    // The name shrinks only once its parent folders are gone.
                    div()
                        .flex_none()
                        .max_w_full()
                        .truncate()
                        .font_weight(font::SEMIBOLD)
                        .text_color(t.text)
                        .child(text.name.clone()),
                )
        };
        let chips = {
            // `open` first; only a row with three chips lets its kind's chip (the second) give
            // way, its tooltip saying it in full.
            let three = text.chips.len() == 3;
            let items = text.chips.iter().enumerate().map(|(i, chip)| {
                let look = chip_look(t, *chip == RowChip::Open);
                let word = chip.word();
                let debug = format!("folder-repo-chip:{rel}:{word}");
                let gives_way = three && i == 1;
                div()
                    .debug_selector(move || debug)
                    .flex()
                    .map(|d| {
                        if gives_way {
                            d.min_w_0()
                        } else {
                            d.flex_none()
                        }
                    })
                    .items_center()
                    .gap(space::PX2)
                    .h(sizes::BRANCH_PILL_HEIGHT)
                    .px(space::PX5)
                    .rounded(radius::XS)
                    .border_1()
                    .border_color(look.border)
                    .bg(look.bg)
                    .text_color(look.text)
                    .text_size(font::PILL)
                    .when(look.check, |d| {
                        d.font_weight(font::SEMIBOLD)
                            .child(Icon::new(IconName::Check).size(font::PILL).color(look.text))
                    })
                    .child(div().min_w_0().truncate().child(word))
            });
            let debug = format!("folder-repo-chips-col:{rel}");
            tip(
                TooltipOn::Kind,
                column(cols.chips)
                    .id(SharedString::from(format!("folder-repo-chips-{path}")))
                    .debug_selector(move || debug)
                    .gap(sizes::FOLDER_REPO_CHIP_GAP)
                    .children(items),
            )
        };
        let branch = {
            let debug = format!("folder-repo-branch-col:{rel}");
            let inner = (!text.branch.is_empty()).then(|| {
                let debug = format!("folder-repo-branch:{rel}:{}", text.branch);
                if text.branch_pill {
                    // The graph's ref pills (`.ref-pill`): 15 px high, mono 9.5 px, 4 px corners,
                    // outlined.
                    let look = branch_pill_look(t);
                    div()
                        .debug_selector(move || debug)
                        .flex()
                        .min_w_0()
                        .items_center()
                        .h(sizes::BRANCH_PILL_HEIGHT)
                        .px(space::PX5)
                        .rounded(radius::XS)
                        .border_1()
                        .border_color(look.border)
                        .bg(look.bg)
                        .text_color(look.text)
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::PILL)
                        .child(div().min_w_0().truncate().child(text.branch.clone()))
                } else {
                    div()
                        .debug_selector(move || debug)
                        .min_w_0()
                        .truncate()
                        .text_size(font::SMALL)
                        .text_color(t.muted)
                        .child(text.branch.clone())
                }
            });
            column(cols.branch)
                .debug_selector(move || debug)
                .children(inner)
        };
        let state = {
            let debug = format!("folder-repo-state-col:{rel}");
            let st = state_look(t, text);
            // Every state starts with a dot, so the words of every row line up.
            let words = (!text.state.is_empty()).then(|| {
                let debug = format!("folder-repo-state:{rel}:{}", text.state);
                let dot = format!("folder-repo-dot:{rel}");
                let said = format!("folder-repo-words:{rel}");
                div()
                    .debug_selector(move || debug)
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::PX4)
                    .text_size(font::SMALL)
                    .child(
                        div()
                            .debug_selector(move || dot)
                            .flex_none()
                            .text_color(st.dot)
                            .child(STATE_DOT),
                    )
                    .child(
                        div()
                            .debug_selector(move || said)
                            .min_w_0()
                            .truncate()
                            .font_weight(st.weight)
                            .text_color(st.words)
                            .child(text.state.clone()),
                    )
            });
            let sync = (!text.sync.is_empty()).then(|| {
                let debug = format!("folder-repo-sync:{rel}:{}", text.sync);
                div()
                    .debug_selector(move || debug)
                    .flex_none()
                    .font_family(fonts::MONO)
                    .text_size(font::LABEL)
                    .text_color(t.muted)
                    .child(text.sync.clone())
            });
            tip(
                TooltipOn::State,
                column(cols.state)
                    .id(SharedString::from(format!("folder-repo-state-{path}")))
                    .debug_selector(move || debug)
                    .gap(space::PX5)
                    .children(words)
                    .children(sync),
            )
        };
        let last = {
            let debug = format!("folder-repo-last:{rel}:{}", text.last);
            tip(
                TooltipOn::LastCommit,
                div()
                    .id(SharedString::from(format!("folder-repo-last-{path}")))
                    .debug_selector(move || debug)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .child(text.last.clone()),
            )
        };
        let age = {
            let debug = format!("folder-repo-age:{rel}:{}", text.age);
            tip(
                TooltipOn::LastCommit,
                div()
                    .id(SharedString::from(format!("folder-repo-age-{path}")))
                    .debug_selector(move || debug)
                    .flex_none()
                    .w(cols.age)
                    .truncate()
                    .text_right()
                    .text_size(font::SMALL)
                    .text_color(t.muted)
                    .child(text.age.clone()),
            )
        };
        let more = {
            let p = path.clone();
            let debug = format!("folder-repo-more:{rel}");
            div()
                .id(SharedString::from(format!("folder-repo-more-{path}")))
                .debug_selector(move || debug)
                .role(Role::Button)
                .aria_label(more_name(&rel))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .p(control::ICON_BUTTON_PADDING)
                .rounded(radius::XS)
                .cursor_pointer()
                .hover(|st| st.bg(t.surface))
                .when(!active, |d| {
                    d.invisible()
                        .group_hover(group.clone(), gpui::Styled::visible)
                })
                .child(
                    Icon::new(IconName::MoreHoriz)
                        .size(icon::BUTTON)
                        .color(t.muted),
                )
                .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_menu_of(&p, ev.position(), window, cx);
                }))
        };
        let open = {
            let p = path.clone();
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.app_store(cx).open_folder_repo(&p);
            })
        };
        let right = {
            let p = path.clone();
            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.open_menu_of(&p, ev.position, window, cx);
            })
        };
        let line = match &row.services {
            ServicesState::Ready(line) => Some(Self::services_line(&rel, line, cols, t)),
            _ => None,
        };
        let main = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(look.columns.gap)
            .w_full()
            // The row's own height inside its top and bottom border.
            .h(row::FILE - sizes::FOLDER_REPO_BORDERS)
            .child(lead)
            .child(rel_path)
            .child(chips)
            .child(branch)
            .child(state)
            .child(last)
            .child(age)
            .child(more);
        let debug = format!("folder-repo:{rel}");
        div()
            .id(SharedString::from(format!("folder-repo-{path}")))
            .debug_selector(move || debug)
            .group(group)
            .role(Role::ListItem)
            .aria_label(name)
            .aria_position_in_set(pos)
            .aria_size_of_set(look.total)
            .when(
                active,
                gpui::StatefulInteractiveElement::aria_active_descendant,
            )
            .flex()
            .flex_col()
            .flex_none()
            .justify_center()
            .w_full()
            .h(row_height(line.is_some()))
            .px(space::PX10)
            .rounded(radius::ROW)
            .border_1()
            .border_color(if active && look.keyboard {
                t.focus
            } else {
                palette::TRANSPARENT
            })
            .cursor_pointer()
            .map(|d| {
                if selected {
                    d.bg(t.accent_soft)
                } else if active {
                    d.bg(t.surface)
                } else {
                    d.hover(|st| st.bg(t.surface))
                }
            })
            .child(main)
            .children(line)
            .on_click(open)
            .on_mouse_down(MouseButton::Right, right)
            .into_any_element()
    }

    /// A row's second line: a square in the colour of each group's kind and its words, then the
    /// source, then the drift with its indicator. It starts under the path column. The squares
    /// are decoration (the words name each group), so they have no role.
    fn services_line(rel: &str, line: &ServicesLine, cols: Columns, t: &Theme) -> AnyElement {
        let sep = || div().flex_none().child(SERVICES_SEPARATOR);
        let mut parts: Vec<AnyElement> = Vec::new();
        for group in &line.groups {
            if !parts.is_empty() {
                parts.push(sep().into_any_element());
            }
            let square = format!("folder-repo-services-square:{rel}:{}", group.tone.name());
            parts.push(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(space::PX4)
                    .child(
                        div()
                            .debug_selector(move || square)
                            .flex_none()
                            .size(sizes::FOLDER_REPO_SQUARE)
                            .rounded(radius::HAIRLINE)
                            .bg(t.arch_color(group.tone)),
                    )
                    .child(group.text.clone())
                    .into_any_element(),
            );
        }
        if !line.source.is_empty() {
            if !parts.is_empty() {
                parts.push(sep().into_any_element());
            }
            parts.push(
                div()
                    .flex_none()
                    .child(line.source.clone())
                    .into_any_element(),
            );
        }
        let drift = line.drift.as_ref().map(|text| {
            let debug = format!("folder-repo-services-drift:{rel}:{text}");
            div()
                .debug_selector(move || debug)
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PX4)
                .text_color(t.warn)
                .child(
                    Icon::new(IconName::Difference)
                        .size(font::CAPTION)
                        .color(t.warn),
                )
                .child(text.clone())
        });
        let said = line_text(line);
        let debug = format!("folder-repo-services:{rel}:{said}");
        div()
            .debug_selector(move || debug)
            .flex()
            .flex_none()
            .items_center()
            .h(sizes::FOLDER_REPO_LINE_HEIGHT)
            .pl(cols.lead + cols.gap)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(font::CAPTION)
            .text_color(t.muted)
            .children(parts)
            .children(drift.map(|d| div().flex().flex_none().child(SERVICES_SEPARATOR).child(d)))
            .into_any_element()
    }

    /// The filter input, made on first use (it needs the window).
    fn filter_input(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = &self.filter {
            if input.read(cx).value() != value {
                let wanted = value.to_owned();
                input.update(cx, |input, cx| input.set_value(wanted, window, cx));
            }
            return input.clone();
        }
        let initial = value.to_owned();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(FILTER_PLACEHOLDER)
                .default_value(initial)
        });
        let typed = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.app_store(cx).set_folder_repo_filter(value);
            }
        });
        self.filter = Some((input.clone(), typed));
        input
    }

    /// The header line: the heading, the state (a live region, wrapped onto more lines when
    /// the line has no room for it, never cut short), Stop, Scan deeper, Try again or "Scan
    /// for repositories…", then the filter, "Scan again" and the open button.
    fn header(
        &mut self,
        r: &FolderRepos,
        h: &HeaderText,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let store = self.app_store(cx);
        let text = h.text.clone();
        let status = announced(
            static_text("folder-repos-header", h.text.clone())
                .role(if h.alert { Role::Alert } else { Role::Status })
                .debug_selector(move || format!("folder-repos-header:{text}"))
                .min_w_0()
                .text_size(font::SMALL)
                .text_color(if h.alert { t.del } else { t.muted })
                // Wraps rather than cut short: with the filter, the link buttons and "Open
                // selected (12)" on the line, "· 3 folders could not be read" would be lost.
                .whitespace_normal(),
            h.alert,
        );
        // The link buttons right after the text: Stop, Scan deeper, Try again.
        let stop = h.scanning.then(|| {
            let store = Arc::clone(&store);
            Button::new("folder-repos-stop", STOP)
                .link()
                .small()
                .on_click(move |_, _, _| store.stop_folder_scan())
        });
        let deeper = h.scan_deeper.then(|| {
            let store = Arc::clone(&store);
            Button::new("folder-repos-deeper", SCAN_DEEPER)
                .link()
                .small()
                .on_click(move |_, _, _| store.scan_folder_deeper())
        });
        let retry = h.try_again.then(|| {
            let store = Arc::clone(&store);
            Button::new("folder-repos-retry", TRY_AGAIN)
                .link()
                .small()
                .on_click(move |_, _, _| store.rescan_folder_repos())
        });
        let ask = h.ask.then(|| {
            let store = Arc::clone(&store);
            Button::new("folder-repos-scan", SCAN_FOR_REPOSITORIES)
                .small()
                .primary()
                .on_click(move |_, _, _| store.rescan_folder_repos())
        });
        let filter = (r.rows.len() > gitaverse_ui_model::folder_repos::FILTER_ABOVE).then(|| {
            let input = self.filter_input(&r.filter, window, cx);
            filter_box(IconName::FilterList, &t)
                .debug_selector(|| "folder-repos-filter".to_owned())
                .flex_none()
                .w(sizes::FOLDER_REPOS_FILTER_WIDTH)
                .child(bare_input(&input, FILTER_LABEL, &t, window, cx))
        });
        let rescan =
            (!matches!(r.status, ScanStatus::Ask | ScanStatus::Idle) && !h.scanning).then(|| {
                let store = Arc::clone(&store);
                IconButton::new("folder-repos-rescan", IconName::Sync, SCAN_AGAIN)
                    .title(SCAN_AGAIN)
                    .on_click(move |_, _, _| store.rescan_folder_repos())
            });
        let open = (!r.rows.is_empty()).then(|| {
            let tabs = self.store.read(cx).state().open_repo_paths();
            // Primary when something ticked will open: the label then counts it.
            let primary = !selected_paths(r, &tabs).is_empty();
            let (label, name) = open_button(r, &tabs);
            let store = Arc::clone(&store);
            let debug = format!("folder-repos-open:{label}");
            let button = Button::new("folder-repos-open", label)
                .small()
                .aria_label(name)
                .on_click(move |_, _, _| store.open_folder_repos());
            let button = if primary { button.primary() } else { button };
            div()
                .debug_selector(move || debug)
                .flex_none()
                .child(button)
        });
        div()
            .flex()
            .items_center()
            .gap(space::PX10)
            .min_w_0()
            .child(eyebrow_heading("folder-repos-heading", HEADING, &t).flex_none())
            .child(status)
            .children(stop)
            .children(deeper)
            .children(retry)
            .children(ask)
            .child(div().flex_1())
            .children(filter)
            .children(rescan)
            .children(open)
            .into_any_element()
    }

    /// The list of the frame's rows: all of them up to [`VIRTUALISE_ABOVE`], else only the
    /// visible ones.
    fn list(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let n = self.frame.rows.len();
        let rows_height: Pixels = self.frame.rows.iter().map(|r| row_height(r.has_line)).sum();
        let height = rows_height.min(sizes::FOLDER_REPOS_LIST_HEIGHT) + space::PX2;
        // The border is the frame's, so the list's own box is exactly what it shows (a scroll
        // container's border would hide the last pixel of the row scrolled into view).
        let frame = div()
            .flex_none()
            .w_full()
            .h(height)
            .rounded(radius::FIELD)
            .border_1()
            .border_color(t.line)
            .bg(t.panel);
        let base = div()
            .id("folder-repos-list")
            .debug_selector(|| "folder-repos-list".to_owned())
            .role(Role::List)
            .aria_label(list_name(folder))
            .aria_size_of_set(n)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .focus_ring(&t)
            .size_full()
            .rounded(radius::FIELD);
        let list = if self.frame.virtualised() {
            base.child(
                v_virtual_list(
                    cx.entity(),
                    "folder-repos-rows",
                    Rc::clone(&self.frame.sizes),
                    |this: &mut Self, range, window, cx| this.draw_rows(range, window, cx),
                )
                .track_scroll(&self.virtual_scroll)
                .size_full(),
            )
        } else {
            let rows = self.draw_rows(0..n, window, cx);
            base.flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&self.plain_scroll)
                .children(rows)
        };
        frame.child(list).into_any_element()
    }

    /// The menu of a row, at the pointer.
    fn menu_element(&self, menu: &RowMenu, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let items = menu_actions(menu.bare)
            .into_iter()
            .enumerate()
            .map(|(i, action)| {
                let path = menu.path.clone();
                let highlighted = i == menu.active;
                div()
                    .rounded(radius::ROW)
                    .when(highlighted, |d| d.bg(t.accent_soft))
                    .child(
                        MenuItem::new(action.id(), action.label())
                            .icon(action.icon())
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.run_action(action, &path, window, cx);
                            })),
                    )
            });
        ContextMenu::new("folder-repo-menu", menu_name(&menu.rel), menu.at)
            .title(menu.rel.clone())
            .child(
                div()
                    .id("folder-repo-menu-items")
                    .track_focus(&self.menu_focus)
                    .flex()
                    .flex_col()
                    .on_key_down(cx.listener(Self::on_menu_key))
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                        this.close_menu(false, window, cx);
                    }))
                    .children(items),
            )
            .into_any_element()
    }
}

/// What every row of one draw shares.
#[derive(Clone, Copy)]
struct RowLook {
    /// The visible rows.
    total: usize,
    /// The list has focus (its cursor row is the active descendant).
    focused: bool,
    /// Focus came from the keyboard (the cursor row's ring shows).
    keyboard: bool,
    /// Now, for the relative dates of the accessible names.
    now: i64,
    /// Tooltips may show: no menu or overlay is open (one would draw over it).
    tips: bool,
    /// The columns' widths.
    columns: Columns,
}

impl Render for FolderRepoList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let t = *theme(cx);
        let Some(folder) = s.active_folder().map(str::to_owned) else {
            return div().into_any_element();
        };
        let Some(r) = s.folder_repos.get(&folder) else {
            return div().into_any_element();
        };
        if r.status == ScanStatus::Idle && r.rows.is_empty() {
            return div().into_any_element();
        }
        let now = self.app_store(cx).now_ms();
        self.build(&folder, r, &s, now);
        if self.menu.as_ref().is_some_and(|m| r.row(&m.path).is_none()) {
            self.menu = None;
        }
        let h = header_text(r, &folder);
        let header = self.header(r, &h, window, cx);
        let list = (!r.rows.is_empty()).then(|| self.list(&folder, window, cx));
        let menu = self.menu.as_ref().map(|m| self.menu_element(m, &t, cx));
        div()
            .id("folder-repos")
            .debug_selector(|| "folder-repos".to_owned())
            .flex()
            .flex_col()
            .gap(space::PX8)
            .w_full()
            .pt(space::PX10)
            .child(header)
            .children(list)
            .children(menu)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
