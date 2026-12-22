//! The bottom pane's tabs (Rust addition, ADR-0007): Diff, Impact, Gained / lost and Review
//! tour, the "Analyse with Claude" button, the live region, the status cards and the footer.
//!
//! - [`AnalysisPane`] shows the diff view on the Diff tab and one of boards B, C and D
//!   ([`impact`], [`ledger`], [`tour`]) on the others; without a result a board shows a status
//!   card (no key, disabled, running, cut off, refused, unreachable, too large, secret in the
//!   prompt).
//! - Every claim is a button that reveals its evidence; claims resting on approximate evidence
//!   carry a chip, the verdict's risk is labelled "AI opinion" beside deterministic signals, and
//!   the footer names the model that answered, the tokens, the cost (an estimate), the dropped
//!   claims and every coverage cut.
//! - One live region (`Role::Status`, an `Alert` for errors) in the pane head announces the
//!   phases, completion and failures.
//!
//! Model text is plain text only. Board frames are memoised on the result's identity, so hover
//! and focus changes rebuild nothing.

mod cards;
mod impact;
mod ledger;
mod tour;

use std::sync::Arc;

use gitaverse_ui_model::analysis::{Analysis, footer_lines};
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::{AnalysisStatus, AppState, AppStore, Board};
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::{
    Button, IconButton, MeasuredWidth, Tab, announced, hide_panel_button, labelled, pane_head,
    tab_list,
};
use gitaverse_ui_theme::{IconName, StoreHandle, Theme, theme};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::FluentBuilder as _,
};

use crate::{DiffView, sizes};

pub use self::impact::{EDGE_PATHS_NOTE, EdgePath, ImpactBoard, edge_paths};
pub use self::ledger::{LEDGER_LIST, REMOVED_SHOWN};
pub use self::tour::tour_key;

/// The Analyse button's label.
pub const ANALYSE_LABEL: &str = "Analyse with Claude";
/// The Analyse button's tooltip while a run is prepared or sent.
pub const RUNNING_TIP: &str = "Analysis running";

/// The bottom pane with its tabs: the diff, or a board of "Analyse with Claude".
pub struct AnalysisPane {
    store: Entity<StoreHandle>,
    diff: Entity<DiffView>,
    impact: Entity<ImpactBoard>,
    focus: FocusHandle,
    /// The tab row's own width, which its words follow.
    width: MeasuredWidth,
}

impl AnalysisPane {
    /// The pane over `store`, holding the window's diff view for the Diff tab.
    pub fn new(
        store: Entity<StoreHandle>,
        diff: Entity<DiffView>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let impact = cx.new(|cx| ImpactBoard::new(store.clone(), cx));
        Self {
            store,
            diff,
            impact,
            focus: cx.focus_handle().tab_stop(true),
            width: MeasuredWidth::default(),
        }
    }

    /// The impact board (tests read its counters).
    pub fn impact(&self) -> &Entity<ImpactBoard> {
        &self.impact
    }

    fn app_store(&self, cx: &App) -> Arc<AppStore> {
        Arc::clone(self.store.read(cx).store())
    }
}

/// The text of the live region: the latest announcement, else what the pane shows.
pub fn live_text(s: &AppState) -> String {
    if !s.analysis.announce.is_empty() {
        return s.analysis.announce.clone();
    }
    match &s.analysis.status {
        AnalysisStatus::Ready(_) => "Analysis ready".to_owned(),
        _ => "Analysis idle".to_owned(),
    }
}

/// The icon of a board where the tab row has no room for its word.
fn board_icon(b: Board) -> IconName {
    match b {
        Board::Diff => IconName::Difference,
        Board::Impact => IconName::AltRoute,
        Board::Ledger => IconName::AddBox,
        Board::Tour => IconName::Visibility,
    }
}

/// The boards' tabs. Without room for the words only the open tab keeps its own.
fn tabs(s: &AppState, words: bool, store: &Arc<AppStore>) -> impl IntoElement {
    let current = s.analysis.board;
    tab_list("bottom-tabs", "Bottom pane").children(Board::ALL.map(|b| {
        let store = Arc::clone(store);
        Tab::new(
            SharedString::from(format!("bottom-tab-{}", b.name())),
            b.label(),
        )
        .active(current == b)
        .icon((!words && current != b).then(|| board_icon(b)))
        .on_click(move |_, _, _| store.set_board(b))
    }))
}

fn analyse_button(s: &AppState, words: bool, store: &Arc<AppStore>) -> Button {
    let busy = s.analysis.busy();
    let tip = if busy {
        RUNNING_TIP.to_owned()
    } else {
        s.analysis.plan.as_ref().map_or_else(
            || {
                "Sends this change to Claude after you confirm what goes (estimate first)"
                    .to_owned()
            },
            |p| format!("Last estimate: {}", p.tooltip()),
        )
    };
    let store = Arc::clone(store);
    Button::new("analyse", if words { ANALYSE_LABEL } else { "" })
        .aria_label(ANALYSE_LABEL)
        .small()
        .primary()
        .icon(IconName::AutoAwesome)
        .disabled(busy)
        .title(tip)
        .on_click(move |_, _, _| store.analyse())
}

/// The live region: polite for phases and completion, an assertive `Alert` for errors.
fn live_region(s: &AppState, t: &Theme) -> impl IntoElement {
    let text = live_text(s);
    let error = s.analysis.announce_error;
    let node = labelled("analysis-live", text.clone())
        .role(if error { Role::Alert } else { Role::Status })
        .min_w_0()
        .overflow_hidden()
        .truncate()
        .text_size(font::SMALL)
        .text_color(if error { t.del } else { t.muted })
        .child(text);
    announced(node, error)
}

/// The footer of a result: who answered, tokens, cost, dropped claims, and one line per
/// coverage cut (expandable to its files).
pub(crate) fn footer(a: &Analysis, t: &Theme) -> impl IntoElement {
    let lines = footer_lines(a);
    let coverage = a.cuts.coverage(a.truncated_text);
    div()
        .id("analysis-footer")
        .debug_selector(|| "analysis-footer".to_owned())
        .role(Role::ContentInfo)
        .aria_label("Analysis details")
        .flex()
        .flex_none()
        .flex_wrap()
        .gap(space::PX12)
        .px(space::PX12)
        .py(space::PX6)
        .border_t_1()
        .border_color(t.line)
        .bg(t.panel)
        .text_size(font::SMALL)
        .text_color(t.muted)
        .children(lines.into_iter().enumerate().map(|(i, line)| {
            labelled(SharedString::from(format!("footer-{i}")), line.clone()).child(line)
        }))
        .children(coverage.into_iter().map(|c| {
            let name = if c.files.is_empty() {
                format!("Coverage: {}", c.text)
            } else {
                format!("Coverage: {}: {}", c.text, join_paths(&c.files))
            };
            labelled(SharedString::from(format!("coverage-{}", c.key)), name)
                .text_color(t.warn)
                .child(format!("Coverage: {}", c.text))
        }))
}

fn join_paths(files: &[Arc<str>]) -> String {
    const SHOWN: usize = 20;
    let mut out: Vec<&str> = files.iter().take(SHOWN).map(|f| &**f).collect();
    let more = files.len().saturating_sub(SHOWN);
    let tail = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    out.dedup();
    format!("{}{tail}", out.join(", "))
}

impl Render for AnalysisPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        let store = self.app_store(cx);
        let t = *theme(cx);
        let width = self.width.get();
        let head = pane_head(&t)
            .id("bottom-head")
            .relative()
            .child(self.width.probe(cx))
            .gap(space::PX8)
            .child(tabs(&s, width >= sizes::TAB_WORDS_FROM, &store))
            .child(div().flex_1().min_w_0().child(live_region(&s, &t)))
            .child(analyse_button(
                &s,
                width >= sizes::ANALYSE_WORDS_FROM,
                &store,
            ))
            .child({
                let store = Arc::clone(&store);
                IconButton::new(
                    "analysis-settings",
                    IconName::Tune,
                    "Claude analysis settings",
                )
                .on_click(move |_, _, _| store.open_analysis_settings())
            })
            .child(hide_panel_button(&store, Panel::Bottom, &t));
        let body: AnyElement = match s.analysis.board {
            Board::Diff => self.diff.clone().into_any_element(),
            board => match s.analysis.shown().cloned() {
                Some(a) => {
                    let content: AnyElement = match board {
                        Board::Impact => self.impact.clone().into_any_element(),
                        Board::Ledger => ledger::ledger(&s, &a, &store, &t).into_any_element(),
                        _ => tour::tour(&s, &a, &store, &self.focus, &t).into_any_element(),
                    };
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .child(div().flex_1().min_h_0().flex().flex_col().child(content))
                        .child(footer(&a, &t))
                        .into_any_element()
                }
                None => cards::status_card(&s, &store, board, &t).into_any_element(),
            },
        };
        div()
            .id("bottom-pane")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .child(head)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(s.analysis.board != Board::Diff, |d| d.bg(t.code))
                    .child(body),
            )
    }
}
