//! The right panel (TS `components/panels/RightPanel.tsx`): one of four modes
//! ([`crate::details::right_mode`]): the selected commit's details, the working changes with
//! the commit form, the demo rebase's conflict summary, or the pull request.
//!
//! The view owns what React kept in components: the commit form's summary and description inputs
//! (kept in step with `AppState::summary` and `desc`), the pull request's reply (local, as the
//! TS `useState`), the bounds of the "More actions" button that its menu opens under, and (Rust
//! addition, board A of the change map) the three changed-files trees (the commit's, the
//! unstaged and the staged files), their composition bars and their filters (kept in step with
//! `AppState::tree_ui`).

mod commit_details;
mod conflict_panel;
mod pull_request_panel;
mod working_changes;

use std::cell::Cell;
use std::rc::Rc;

use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::file_tree::TreeSide;
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_theme::metrics::radius;
use gitaverse_ui_theme::widgets::hide_panel_button;
use gitaverse_ui_theme::{StoreHandle, fonts, theme};
use gpui::{
    AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Render, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};

use crate::changed_files::ChangedFiles;
use crate::composition_bar::BarMemo;
use crate::details::{RightMode, right_mode};
use crate::elements::{VirtualRows, arrow};
use crate::sizes;

pub use self::commit_details::CommitItem;
pub use self::working_changes::WipItem;

/// Where the panel takes "now" for relative dates and the local time zone for dates.
#[derive(Clone)]
pub struct PanelClock {
    now: Rc<dyn Fn() -> i64>,
    utc_offset_minutes: i64,
}

impl PanelClock {
    /// A clock reading `now` (milliseconds since the epoch) at `utc_offset_minutes` from UTC.
    pub fn new(now: impl Fn() -> i64 + 'static, utc_offset_minutes: i64) -> Self {
        Self {
            now: Rc::new(now),
            utc_offset_minutes,
        }
    }

    /// The demo's clock: the prototype's fixed "now" (TS `relativeDate` defaulted to
    /// `DEMO_NOW`), in UTC.
    pub fn demo() -> Self {
        Self::new(|| DEMO_NOW, 0)
    }

    /// Now, in milliseconds since the epoch.
    pub fn now(&self) -> i64 {
        (self.now)()
    }

    /// The offset of local time from UTC, in minutes.
    pub fn utc_offset_minutes(&self) -> i64 {
        self.utc_offset_minutes
    }
}

impl std::fmt::Debug for PanelClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PanelClock")
            .field("utc_offset_minutes", &self.utc_offset_minutes)
            .finish_non_exhaustive()
    }
}

/// The commit's changed files: the tree, its bar's memo and its filter.
pub(crate) struct FilesParts<'a> {
    /// The tree.
    pub(crate) tree: &'a Entity<ChangedFiles>,
    /// The composition bar.
    pub(crate) bar: &'a mut BarMemo,
    /// The filter.
    pub(crate) filter: &'a Entity<InputState>,
}

/// The right panel view (TS `RightPanel`).
pub struct RightPanel {
    store: Entity<StoreHandle>,
    summary: Entity<InputState>,
    desc: Entity<TextareaState>,
    reply: Entity<InputState>,
    commit_rows: VirtualRows<CommitItem>,
    commit_files: Entity<ChangedFiles>,
    unstaged_files: Entity<ChangedFiles>,
    staged_files: Entity<ChangedFiles>,
    commit_bar: BarMemo,
    wip_bar: BarMemo,
    commit_filter: Entity<InputState>,
    wip_filter: Entity<InputState>,
    more_bounds: Rc<Cell<Bounds<Pixels>>>,
    clock: PanelClock,
    _subscriptions: Vec<Subscription>,
}

impl RightPanel {
    /// The panel over the store; it re-renders on every store change. Dates are relative to the
    /// demo's fixed "now" until [`RightPanel::set_clock`].
    pub fn new(
        store: Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let state = store.read(cx).state();
        let (summary_text, desc_text) = (state.summary.clone(), state.desc.clone());
        let summary = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Summary")
                .default_value(summary_text)
        });
        // No Kit placeholder: Kit draws one line only, so the commit form draws
        // `DESCRIPTION_PLACEHOLDER` itself, wrapping as the TS `<textarea>` placeholder did.
        let desc = cx.new(|cx| TextareaState::new(window, cx).default_value(desc_text));
        let reply = cx.new(|cx| InputState::new(window, cx).placeholder("Reply…"));
        let commit_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter files  (layer:UI)"));
        let wip_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter files  (layer:UI)"));
        let typed_filters = [
            (commit_filter.clone(), TreeSide::Commit),
            (wip_filter.clone(), TreeSide::Unstaged),
        ]
        .map(|(input, side)| {
            cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.store.read(cx).store().set_tree_filter(side, &value);
                }
            })
        });
        let typed_summary = cx.subscribe_in(&summary, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.store.read(cx).store().update(|s| {
                    if s.summary == value {
                        return false;
                    }
                    s.summary = value;
                    true
                });
            }
        });
        let typed_desc = cx.subscribe_in(&desc, window, |this, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.store.read(cx).store().update(|s| {
                    if s.desc == value {
                        return false;
                    }
                    s.desc = value;
                    true
                });
            }
        });
        let synced = cx.observe_in(&store, window, |this, store, window, cx| {
            let state = store.read(cx).state();
            if this.summary.read(cx).value() != state.summary.as_str() {
                let value = state.summary.clone();
                this.summary
                    .update(cx, |input, cx| input.set_value(value, window, cx));
            }
            if this.desc.read(cx).value() != state.desc.as_str() {
                let value = state.desc.clone();
                this.desc
                    .update(cx, |input, cx| input.set_value(value, window, cx));
            }
            // A segment click sets the filter in the store.
            for (input, filter) in [
                (&this.commit_filter, &state.tree_ui.commit.filter),
                (&this.wip_filter, &state.tree_ui.wip.filter),
            ] {
                if input.read(cx).value() != **filter {
                    let value = filter.to_string();
                    input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
            }
            cx.notify();
        });
        let commit_files = cx.new(|cx| ChangedFiles::new(store.clone(), TreeSide::Commit, cx));
        let unstaged_files = cx.new(|cx| ChangedFiles::new(store.clone(), TreeSide::Unstaged, cx));
        let staged_files = cx.new(|cx| ChangedFiles::new(store.clone(), TreeSide::Staged, cx));
        let mut subscriptions = vec![typed_summary, typed_desc, synced];
        subscriptions.extend(typed_filters);
        Self {
            store,
            summary,
            desc,
            reply,
            commit_rows: VirtualRows::new(),
            commit_files,
            unstaged_files,
            staged_files,
            commit_bar: BarMemo::default(),
            wip_bar: BarMemo::default(),
            commit_filter,
            wip_filter,
            more_bounds: Rc::new(Cell::new(Bounds::default())),
            clock: PanelClock::demo(),
            _subscriptions: subscriptions,
        }
    }

    /// Sets where relative dates take "now" and the local time zone (the desktop passes the
    /// system clock and the local offset).
    pub fn set_clock(&mut self, clock: PanelClock, cx: &mut Context<'_, Self>) {
        self.clock = clock;
        cx.notify();
    }

    /// Moves keyboard focus to the commit summary.
    pub fn focus_summary(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.summary.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Moves keyboard focus to the commit description.
    pub fn focus_description(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.desc.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Moves keyboard focus to the pull request's reply.
    pub fn focus_reply(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.reply.update(cx, |input, cx| input.focus(window, cx));
    }

    /// The summary input.
    pub fn summary_input(&self) -> &Entity<InputState> {
        &self.summary
    }

    /// The description input.
    pub fn description_input(&self) -> &Entity<TextareaState> {
        &self.desc
    }

    /// The pull request's reply input.
    pub fn reply_input(&self) -> &Entity<InputState> {
        &self.reply
    }

    /// The changed-files tree of `side` (the commit's, the unstaged or the staged files).
    pub fn changed_files(&self, side: TreeSide) -> &Entity<ChangedFiles> {
        match side {
            TreeSide::Commit => &self.commit_files,
            TreeSide::Unstaged => &self.unstaged_files,
            TreeSide::Staged => &self.staged_files,
        }
    }

    /// The filter input of the commit's files (`Commit`) or of the working copy's.
    pub fn files_filter(&self, side: TreeSide) -> &Entity<InputState> {
        match side {
            TreeSide::Commit => &self.commit_filter,
            TreeSide::Staged | TreeSide::Unstaged => &self.wip_filter,
        }
    }

    /// How many times the composition bars were computed (tests: renders reuse them).
    pub fn bars_built(&self) -> usize {
        self.commit_bar.built() + self.wip_bar.built()
    }
}

impl Render for RightPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = handle.store().clone();
        let t = *theme(cx);
        let (mode, commit) = right_mode(&s);
        let body = match (mode, commit) {
            (RightMode::PullRequest, _) => {
                pull_request_panel::render(&s, &store, &self.reply, &t).into_any_element()
            }
            (RightMode::Conflict, _) => conflict_panel::render(&s, &store, &t).into_any_element(),
            (RightMode::Commit, Some(c)) => {
                let id = c.id.clone();
                commit_details::render(
                    &s,
                    &id,
                    &store,
                    &mut self.commit_rows,
                    &self.more_bounds,
                    &self.clock,
                    &mut FilesParts {
                        tree: &self.commit_files,
                        bar: &mut self.commit_bar,
                        filter: &self.commit_filter,
                    },
                    &t,
                    window,
                    cx,
                )
                .into_any_element()
            }
            (RightMode::Commit | RightMode::Wip, _) => working_changes::render(
                &s,
                &store,
                &mut working_changes::WipTrees {
                    unstaged: &self.unstaged_files,
                    staged: &self.staged_files,
                    bar: &mut self.wip_bar,
                    filter: &self.wip_filter,
                },
                &working_changes::CommitFormInputs {
                    summary: &self.summary,
                    desc: &self.desc,
                },
                &t,
                window,
                cx,
            )
            .into_any_element(),
        };
        div()
            .id("right-panel")
            .relative()
            .debug_selector(|| "right-panel".to_owned())
            .role(Role::Complementary)
            .aria_label("Details")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .text_color(t.text)
            .font_family(fonts::SANS)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if let Some(down) = arrow(event)
                    && this.commit_rows.move_focus(down, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(body)
            // Over the first row of every mode, which leaves room for it; it stays in its
            // corner while the row scrolls.
            .child(
                div()
                    .absolute()
                    .top(sizes::HIDE_BUTTON_TOP)
                    .right(sizes::HIDE_BUTTON_RIGHT)
                    .rounded(radius::XS)
                    .bg(t.panel)
                    .child(hide_panel_button(&store, Panel::Right, &t)),
            )
    }
}
