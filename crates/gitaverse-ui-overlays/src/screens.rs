//! The full-window screens (TS `components/overlays/Screens.tsx`): the loading screen of a very
//! large repository and the new-tab start screen (open, clone, init, recent and favourite
//! repositories, the demo), which shows the folder being opened while an open runs.
//!
//! Both cover the window below the title bar (`.cover`); render them inside the window's root,
//! which is relative and fills the window. The rows of the start screen are computed here as
//! data ([`start_rows`], [`shown_rows`]) and tested without a window.

use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::demo::recent_repos;
use gitaverse_ui_model::{AppState, AppStore, Modal, TabKind, ToastOptions, folder_name};
use gitaverse_ui_theme::metrics::{font, frame, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, Progress, bare_input, eyebrow, key_label, labelled, static_text,
    tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, fonts, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder as _, relative,
};
use gpui_component::input::{InputEvent, InputState};

use crate::metrics::screen;

/// The loading screen's eyebrow, title and progress texts (TS `LoadingScreen`).
pub const LOADING_TITLE: &str = "Reading a big history, progressively";

/// The start screen's heading (TS `<h1>`).
pub const START_HEADING: &str = "Open a repository";

/// The accessible name and placeholder of the start screen's search box.
pub const START_SEARCH: &str = "Search recent and favourite repositories";

/// The eyebrow of the start screen while a folder opens.
pub const OPENING_EYEBROW: &str = "Opening repository";

/// What the start screen says while `path` opens: `Opening <folder>…` (the title, and the name
/// of its progress bar).
pub fn opening_label(path: &str) -> String {
    format!("Opening {}…", folder_name(path))
}

/// How long ago, in words (TS `ago`): today, yesterday, `n days ago` (under two weeks),
/// `n weeks ago` (under 60 days), else `n months ago`.
pub fn ago(ms: i64, now: i64) -> String {
    let d = (now - ms).div_euclid(86_400_000);
    if d < 1 {
        return "today".to_owned();
    }
    if d < 2 {
        return "yesterday".to_owned();
    }
    if d < 14 {
        return format!("{d} days ago");
    }
    // JS `Math.round` of a positive quotient: halves round up.
    let round = |n: i64, by: i64| (2 * n + by).div_euclid(2 * by);
    if d < 60 {
        return format!("{} weeks ago", round(d, 7));
    }
    format!("{} months ago", round(d, 30))
}

/// What a start-screen row opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartAction {
    /// A real repository (`openRepository(path)`).
    Open(String),
    /// The in-memory demo (`openDemo`).
    Demo,
    /// A demo tab (the demo's `linux` row opens the loading tab).
    ActivateTab(usize),
    /// A demo row that only says what it would do.
    Toast(String),
}

/// A row of the start screen (TS `StartRow`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRow {
    /// Stable key (the path, or `demo`).
    pub key: String,
    /// Repository name.
    pub name: String,
    /// Path (or the demo's description).
    pub path: String,
    /// `missing`, `demo` or the demo's branch.
    pub detail: String,
    /// How long ago it was opened.
    pub when: String,
    /// Pinned as a favourite.
    pub favourite: bool,
    /// The folder no longer exists.
    pub missing: bool,
    /// What a click does.
    pub action: StartAction,
}

/// The rows of the start screen (TS `StartScreen` `rows`): in the desktop app the recent
/// repositories then the demo, in the browser prototype the demo's recent list. `now` is when
/// the screen opened (milliseconds since the Unix epoch).
pub fn start_rows(s: &AppState, desktop: bool, now: i64) -> Vec<StartRow> {
    if desktop {
        let mut rows: Vec<StartRow> = s
            .recents
            .iter()
            .flatten()
            .map(|r| StartRow {
                key: r.path.clone(),
                name: r.name.clone(),
                path: r.path.clone(),
                detail: if r.missing { "missing" } else { "" }.to_owned(),
                when: ago(r.last_opened_at, now),
                favourite: r.favourite,
                missing: r.missing,
                action: StartAction::Open(r.path.clone()),
            })
            .collect();
        rows.push(StartRow {
            key: "demo".to_owned(),
            name: "gitaverse-demo".to_owned(),
            path: "Sample repository from the design (in memory)".to_owned(),
            detail: "demo".to_owned(),
            when: String::new(),
            favourite: false,
            missing: false,
            action: StartAction::Demo,
        });
        return rows;
    }
    recent_repos()
        .into_iter()
        .map(|r| {
            let action = match r.name.as_str() {
                "gitaverse-demo" => StartAction::Demo,
                "linux" => StartAction::ActivateTab(1),
                _ => StartAction::Toast(format!("Opening {}…", r.path)),
            };
            StartRow {
                key: r.path.clone(),
                name: r.name,
                path: r.path,
                detail: r.branch,
                when: r.when,
                favourite: r.favourite,
                missing: false,
                action,
            }
        })
        .collect()
}

/// The rows the search box lets through (TS `shown`): name or path contains the query,
/// ignoring case.
pub fn shown_rows(rows: Vec<StartRow>, query: &str) -> Vec<StartRow> {
    let q = query.to_lowercase();
    rows.into_iter()
        .filter(|r| {
            q.is_empty() || r.name.to_lowercase().contains(&q) || r.path.to_lowercase().contains(&q)
        })
        .collect()
}

/// Runs a row's action on the store.
pub fn run_start_action(store: &Arc<AppStore>, action: &StartAction) {
    match action {
        StartAction::Open(path) => store.spawn(store.open_repository(path.clone())),
        StartAction::Demo => store.open_demo(),
        StartAction::ActivateTab(i) => store.activate_tab(*i),
        StartAction::Toast(msg) => store.toast(msg.clone(), ToastOptions::default()),
    }
}

/// A card of the start screen (TS `cards`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartCard {
    /// Open folder (`pickRepository`).
    OpenFolder,
    /// Clone (`openModal('clone')`).
    Clone,
    /// Init new (a demo toast).
    InitNew,
}

impl StartCard {
    /// The three cards in order.
    pub const ALL: [StartCard; 3] = [Self::OpenFolder, Self::Clone, Self::InitNew];

    /// Stable id.
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenFolder => "open-folder",
            Self::Clone => "clone",
            Self::InitNew => "init",
        }
    }

    /// Icon.
    pub fn icon(self) -> IconName {
        match self {
            Self::OpenFolder => IconName::FolderOpen,
            Self::Clone => IconName::Download,
            Self::InitNew => IconName::AddBox,
        }
    }

    /// Title.
    pub fn title(self) -> &'static str {
        match self {
            Self::OpenFolder => "Open folder",
            Self::Clone => "Clone",
            Self::InitNew => "Init new",
        }
    }

    /// The second line.
    pub fn sub(self) -> &'static str {
        match self {
            Self::OpenFolder => "Ctrl O",
            Self::Clone => "Ctrl Shift O",
            Self::InitNew => ".gitignore · licence · README",
        }
    }

    /// Runs the card on the store.
    pub fn run(self, store: &Arc<AppStore>) {
        match self {
            Self::OpenFolder => store.spawn(store.pick_repository()),
            Self::Clone => store.open_modal(Modal::Clone),
            Self::InitNew => store.toast(
                "Init: choose folder, .gitignore template, licence, README",
                ToastOptions::default(),
            ),
        }
    }
}

/// The `.cover` container: the window below the title bar, opaque, above the panels.
fn cover(id: &'static str, label: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Region)
        .aria_label(label)
        .absolute()
        .left_0()
        .right_0()
        .top(frame::TITLEBAR)
        .bottom_0()
        .bg(t.bg)
        .text_color(t.text)
        .font_family(fonts::SANS)
        .text_size(font::BODY)
        .occlude()
}

/// The start screen while `path` opens: the folder's name and path over an indeterminate bar
/// (opening reads the repository's status, refs and newest commits before its tab shows).
fn opening(path: &str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    let label = opening_label(path);
    cover("opening-screen", OPENING_EYEBROW, cx)
        .flex()
        .items_center()
        .justify_center()
        .p(space::PX24)
        .child(
            div()
                .w_full()
                .max_w(screen::LOADING_WIDTH)
                .flex()
                .flex_col()
                .gap(space::PX16)
                .child(
                    labelled("opening-eyebrow", OPENING_EYEBROW).child(eyebrow(OPENING_EYEBROW, t)),
                )
                .child(
                    static_text("opening-title", label.clone())
                        .debug_selector(|| "opening-title".to_owned())
                        .text_size(screen::LOADING_TITLE)
                        .font_weight(font::SEMIBOLD)
                        .truncate(),
                )
                .child(
                    Progress::fill("opening-progress", None)
                        .label(label)
                        .height(screen::LOADING_PROGRESS),
                )
                .child(
                    static_text("opening-path", path.to_owned())
                        .text_color(t.muted)
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::CODE)
                        .truncate(),
                ),
        )
}

/// Opening a very large repository: history streams in while the newest commits are browsable
/// (TS `LoadingScreen`). Shown while the active tab is a loading tab.
pub struct LoadingScreen {
    store: Entity<StoreHandle>,
}

impl LoadingScreen {
    /// The screen over the store.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

impl Render for LoadingScreen {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        if s.active_tab().map(|t| t.kind) != Some(TabKind::Loading) {
            return div().into_any_element();
        }
        let store = Arc::clone(self.store.read(cx).store());
        let t = *theme(cx);
        let browse = Arc::clone(&store);
        cover("loading-screen", "Loading history", cx)
            .flex()
            .items_center()
            .justify_center()
            .p(space::PX24)
            .child(
                div()
                    .w_full()
                    .max_w(screen::LOADING_WIDTH)
                    .flex()
                    .flex_col()
                    .gap(space::PX16)
                    .child(labelled("loading-repo", "Opening ~/src/linux").child(eyebrow(
                        "Opening ~/src/linux",
                        &t,
                    )))
                    .child(
                        static_text("loading-title", LOADING_TITLE)
                            .text_size(screen::LOADING_TITLE)
                            .font_weight(font::SEMIBOLD),
                    )
                    .child(
                        div()
                            .id("loading-progress")
                            .role(Role::ProgressIndicator)
                            .aria_label("Loading history")
                            .aria_numeric_value(f64::from(screen::LOADING_PERCENT))
                            .aria_min_numeric_value(0.0)
                            .aria_max_numeric_value(100.0)
                            .h(screen::LOADING_PROGRESS)
                            .rounded(radius::RUN)
                            .bg(t.line)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(screen::LOADING_PERCENT / 100.0))
                                    .bg(t.accent),
                            ),
                    )
                    .child(
                        labelled(
                            "loading-counts",
                            "412,000 of 1,268,113 commits, commit-graph: present",
                        )
                            .flex()
                            .justify_between()
                            .text_color(t.muted)
                            .font_family(fonts::MONO)
                            .font_weight(font::MEDIUM)
                            .text_size(font::CODE)
                            .child("412,000 of 1,268,113 commits")
                            .child("commit-graph: present"),
                    )
                    .child(
                        static_text(
                            "loading-note",
                            "The newest 2,000 commits are already browsable — the rest keeps loading in the background. Nothing is blocked.",
                        )
                        .text_color(t.muted)
                        .text_size(font::BODY)
                        .line_height(relative(gitaverse_ui_theme::metrics::line_height::PROSE))
                        .whitespace_normal(),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(space::PX8)
                            .child(
                                Button::new("loading-browse", "Browse what's loaded")
                                    .medium()
                                    .primary()
                                    .on_click(move |_, _, _| {
                                        browse.toast(
                                            "Browsing the newest 2,000 commits of linux",
                                            ToastOptions::default(),
                                        );
                                    }),
                            )
                            .child(
                                Button::new("loading-cancel", "Cancel")
                                    .medium()
                                    .ghost()
                                    .on_click(move |_, _, _| store.activate_tab(0)),
                            ),
                    ),
            )
            .into_any_element()
    }
}

/// Reads the wall clock in milliseconds since the Unix epoch.
pub type NowFn = Rc<dyn Fn() -> i64>;

fn system_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The new-tab start screen: open, clone, init, recent and favourite repositories (TS
/// `StartScreen`). Shown while the active tab is a start tab.
pub struct StartScreen {
    store: Entity<StoreHandle>,
    search: Entity<InputState>,
    now: NowFn,
    opened_at: Option<i64>,
    _search_changes: Subscription,
}

impl StartScreen {
    /// The screen over the store; "how long ago" is measured from when it opens (the system
    /// clock).
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self::with_clock(store, Rc::new(system_now), window, cx)
    }

    /// The screen with its own clock (tests).
    pub fn with_clock(
        store: Entity<StoreHandle>,
        now: NowFn,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(START_SEARCH));
        let handle = store.clone();
        let subscription = cx.subscribe_in(&search, window, move |_, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let q = input.read(cx).value().to_string();
                handle.read(cx).store().update(|s| {
                    if s.start_q == q {
                        return false;
                    }
                    s.start_q = q;
                    true
                });
            }
        });
        Self {
            store,
            search,
            now,
            opened_at: None,
            _search_changes: subscription,
        }
    }

    /// The search box's input (tests type into it).
    pub fn search_input(&self) -> &Entity<InputState> {
        &self.search
    }
}

impl Render for StartScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        if s.active_tab().map(|t| t.kind) != Some(TabKind::Start) {
            self.opened_at = None;
            return div().into_any_element();
        }
        if let Some(path) = &s.opening {
            return opening(path, cx).into_any_element();
        }
        let now = *self.opened_at.get_or_insert_with(|| (self.now)());
        let store = Arc::clone(self.store.read(cx).store());
        if self.search.read(cx).value().as_ref() != s.start_q {
            let q = s.start_q.clone();
            self.search
                .update(cx, |input, cx| input.set_value(q, window, cx));
        }
        let t = *theme(cx);
        let desktop = store.has_bridge();
        let rows = shown_rows(start_rows(&s, desktop, now), &s.start_q);
        let cards = StartCard::ALL.into_iter().map(|card| {
            let store = Arc::clone(&store);
            let id = card.id();
            div()
                .id(ElementId::Name(format!("start-card-{id}").into()))
                .debug_selector(move || format!("start-card-{id}"))
                .role(Role::Button)
                .aria_label(card.title())
                .aria_description(card.sub())
                .flex_1()
                .min_w(screen::CARD_MIN)
                .flex()
                .flex_col()
                .items_start()
                .gap(space::PX8)
                .p(space::PX16)
                .rounded(radius::CARD)
                .border_1()
                .border_color(t.line2)
                .bg(t.panel)
                .cursor_pointer()
                .hover(|st| st.border_color(t.accent))
                .tab_index(0)
                .focus_ring(&t)
                .child(
                    Icon::new(card.icon())
                        .size(screen::CARD_ICON)
                        .color(t.accent),
                )
                .child(
                    div()
                        .text_size(screen::LEAD)
                        .font_weight(font::SEMIBOLD)
                        .child(card.title()),
                )
                .child(
                    div()
                        .text_color(t.muted)
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::LABEL)
                        // The shortcut as this platform writes it; the init card's detail
                        // has no modifiers and stays as is.
                        .child(key_label(card.sub())),
                )
                .on_click(move |_, _, _| card.run(&store))
                .into_any_element()
        });
        let empty = desktop && s.recents.as_ref().is_some_and(Vec::is_empty);
        let rows: Vec<AnyElement> = rows.into_iter().map(|r| start_row(r, &store, &t)).collect();
        cover("start-screen", START_HEADING, cx)
            .overflow_y_scroll()
            .px(space::PX24)
            .py(screen::START_PADDING_Y)
            .child(
                div()
                    .max_w(screen::START_WIDTH)
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(space::PX24)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::PX6)
                            .child(
                                div()
                                    .id("start-heading")
                                    .role(Role::Heading)
                                    .aria_level(1)
                                    .aria_label(START_HEADING)
                                    .text_size(screen::HEADING)
                                    .font_weight(font::SEMIBOLD)
                                    .child(START_HEADING),
                            )
                            .child(
                                static_text(
                                    "start-lead",
                                    "Drop a folder anywhere on this window, or pick one below.",
                                )
                                .text_color(t.muted)
                                .text_size(screen::LEAD),
                            ),
                    )
                    .child(div().flex().flex_wrap().gap(space::PX10).children(cards))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::PX8)
                            .child(
                                div()
                                    .debug_selector(|| "start-search".to_owned())
                                    .flex()
                                    .items_center()
                                    .gap(space::PX8)
                                    .h(screen::SEARCH_HEIGHT)
                                    .px(space::PX12)
                                    .rounded(radius::BOX)
                                    .border_1()
                                    .border_color(t.line2)
                                    .bg(t.panel)
                                    .child(
                                        Icon::new(IconName::Search)
                                            .size(screen::ROW_ICON)
                                            .color(t.faint),
                                    )
                                    .child(
                                        bare_input(&self.search, START_SEARCH, &t, window, cx)
                                            .text_size(font::BODY),
                                    ),
                            )
                            .when(empty, |d| {
                                d.child(
                                    static_text(
                                        "start-no-recents",
                                        "No recent repositories yet. Open a folder to start.",
                                    )
                                    .debug_selector(|| "start-no-recents".to_owned())
                                    .px(space::PX12)
                                    .py(space::PX10)
                                    .text_color(t.muted)
                                    .text_size(font::UI),
                                )
                            })
                            .children(rows),
                    ),
            )
            .into_any_element()
    }
}

/// One repository row (`.repo-row`).
fn start_row(r: StartRow, store: &Arc<AppStore>, t: &gitaverse_ui_theme::Theme) -> AnyElement {
    let store = Arc::clone(store);
    let demo = r.detail == "demo";
    let icon = if demo {
        IconName::AutoAwesome
    } else if r.favourite {
        IconName::Star
    } else {
        IconName::StarOutline
    };
    let color = if r.favourite || demo { t.warn } else { t.faint };
    let title: SharedString = if r.missing {
        "This folder no longer exists".into()
    } else {
        r.path.clone().into()
    };
    let key = r.key.clone();
    let description = [r.path.as_str(), r.detail.as_str(), r.when.as_str()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let action = r.action.clone();
    div()
        .id(ElementId::Name(format!("repo-row-{}", r.key).into()))
        .debug_selector(move || format!("repo-row-{key}"))
        .role(Role::Button)
        .aria_label(r.name.clone())
        .aria_description(description)
        .flex()
        .items_center()
        .gap(space::PX12)
        .w_full()
        .px(space::PX12)
        .py(space::PX10)
        .rounded(radius::BOX)
        .text_color(t.text)
        .cursor_pointer()
        .hover(|st| st.bg(t.surface))
        .tab_index(0)
        .focus_ring(t)
        .when(r.missing, |d| d.opacity(screen::MISSING_OPACITY))
        .child(
            Icon::new(icon)
                .size(screen::ROW_ICON)
                .color(color)
                .fill(true),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(space::PX2)
                .child(
                    div()
                        .text_size(screen::LEAD)
                        .font_weight(font::MEDIUM)
                        .child(r.name),
                )
                .child(
                    div()
                        .text_color(t.muted)
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::SMALL)
                        .truncate()
                        .child(r.path),
                ),
        )
        .child(
            div()
                .text_color(t.muted)
                .font_family(fonts::MONO)
                .font_weight(font::MEDIUM)
                .text_size(font::SMALL)
                .child(r.detail),
        )
        .child(
            div()
                .w(screen::WHEN_WIDTH)
                .flex_none()
                .text_right()
                .text_size(font::CODE)
                .text_color(t.faint)
                .child(r.when),
        )
        .tooltip(tooltip(title))
        .on_click(move |_, _, _| run_start_action(&store, &action))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gitaverse_ui_model::RecentRepository;
    use gitaverse_ui_model::demo::DEMO_NOW;

    use super::*;

    const DAY: i64 = 86_400_000;

    #[test]
    fn ago_says_how_long_ago_in_words() {
        let now = DEMO_NOW;
        assert_eq!(ago(now - 3_600_000, now), "today");
        assert_eq!(ago(now - DAY, now), "yesterday");
        assert_eq!(ago(now - 2 * DAY, now), "2 days ago");
        assert_eq!(ago(now - 13 * DAY, now), "13 days ago");
        assert_eq!(ago(now - 14 * DAY, now), "2 weeks ago");
        // 24 / 7 = 3.43, rounds to 3; 25 / 7 = 3.57, rounds to 4.
        assert_eq!(ago(now - 24 * DAY, now), "3 weeks ago");
        assert_eq!(ago(now - 25 * DAY, now), "4 weeks ago");
        assert_eq!(ago(now - 59 * DAY, now), "8 weeks ago");
        assert_eq!(ago(now - 60 * DAY, now), "2 months ago");
        // 75 / 30 = 2.5: JS rounds halves up.
        assert_eq!(ago(now - 75 * DAY, now), "3 months ago");
        assert_eq!(ago(now - 400 * DAY, now), "13 months ago");
    }

    #[test]
    fn the_browser_prototype_lists_the_demo_recents() {
        let s = AppState::start_screen();
        let rows = start_rows(&s, false, DEMO_NOW);
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "~/code/gitaverse-demo",
                "~/src/linux",
                "~/code/electron-shell",
                "~/dotfiles",
                "~/code/design-tokens"
            ]
        );
        assert_eq!(rows[0].action, StartAction::Demo);
        assert_eq!(rows[1].action, StartAction::ActivateTab(1));
        assert_eq!(rows[1].detail, "master");
        assert_eq!(
            rows[3].action,
            StartAction::Toast("Opening ~/dotfiles…".to_owned())
        );
        let shown = shown_rows(rows, "DOT");
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].path, "~/dotfiles");
    }

    #[test]
    fn the_desktop_app_lists_recent_repositories_then_the_demo() {
        let mut s = AppState::start_screen();
        s.recents = Some(vec![
            RecentRepository {
                path: "/home/ana/code/shop".to_owned(),
                name: "shop".to_owned(),
                last_opened_at: DEMO_NOW - DAY,
                missing: false,
                favourite: true,
            },
            RecentRepository {
                path: "/gone".to_owned(),
                name: "gone".to_owned(),
                last_opened_at: DEMO_NOW - 3 * DAY,
                missing: true,
                favourite: false,
            },
        ]);
        let rows = start_rows(&s, true, DEMO_NOW);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].when, "yesterday");
        assert_eq!(
            rows[0].action,
            StartAction::Open("/home/ana/code/shop".to_owned())
        );
        assert_eq!(rows[1].detail, "missing");
        assert!(rows[1].missing);
        assert_eq!(rows[2].key, "demo");
        assert_eq!(
            rows[2].path,
            "Sample repository from the design (in memory)"
        );
        assert_eq!(rows[2].action, StartAction::Demo);
        // The search matches names and paths.
        assert_eq!(shown_rows(rows.clone(), "memory").len(), 1);
        assert_eq!(shown_rows(rows, "").len(), 3);
    }

    #[test]
    fn the_opening_label_names_the_folder() {
        assert_eq!(opening_label("/home/ana/code/shop"), "Opening shop…");
        assert_eq!(opening_label("/home/ana/code/shop/"), "Opening shop…");
        assert_eq!(opening_label(r"C:\src\linux"), "Opening linux…");
        assert_eq!(opening_label("/"), "Opening /…");
    }

    #[test]
    fn the_cards_open_clone_and_init() {
        let titles: Vec<&str> = StartCard::ALL.iter().map(|c| c.title()).collect();
        assert_eq!(titles, ["Open folder", "Clone", "Init new"]);
        assert_eq!(StartCard::Clone.sub(), "Ctrl Shift O");
        assert_eq!(StartCard::OpenFolder.icon(), IconName::FolderOpen);
    }
}
