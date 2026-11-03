//! The status cards a board shows without a result: what to do next, a run's phase with
//! Cancel, or a failure with its facts and its next actions. A charged failure shows its real
//! cost; a secret hit names its source and rule, never the text.

use std::sync::Arc;

use gitaverse_ui_model::analysis::{
    AnalysisError, AnalysisErrorKind, Backend, Phase, thousands, usd,
};
use gitaverse_ui_model::{AnalysisStatus, AppState, AppStore, Board, Modal};
use gitaverse_ui_theme::metrics::{font, space};
use gitaverse_ui_theme::widgets::{Button, Progress, card, heading, labelled};
use gitaverse_ui_theme::{IconName, Theme};
use gpui::{
    Div, InteractiveElement as _, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement as _, Styled, div, px,
};

/// The width of a status card.
const CARD_WIDTH: gpui::Pixels = px(460.0);

/// What each board shows once analysed.
fn board_intro(board: Board) -> &'static str {
    match board {
        Board::Impact => {
            "The impact map shows how the changed files affect each other and which unchanged code may behave differently."
        }
        Board::Ledger => {
            "Gained and lost lists what the change adds, retires and changes, with items that need a human look."
        }
        Board::Tour | Board::Diff => {
            "The review tour walks through the change in a reading order, one hunk and one question at a time."
        }
    }
}

fn frame(title: &str, t: &Theme) -> Div {
    card(t)
        .w(CARD_WIDTH)
        .max_w_full()
        .text_left()
        .text_color(t.text)
        .child(
            heading("analysis-card-title", title, 3)
                .text_size(font::BODY)
                .child(title.to_owned()),
        )
}

fn text(id: &str, value: impl Into<SharedString>, t: &Theme) -> impl IntoElement {
    let value = value.into();
    labelled(SharedString::from(id.to_owned()), value.clone())
        .text_size(font::UI)
        .text_color(t.muted)
        .child(value)
}

fn row() -> Div {
    div().flex().flex_wrap().gap(space::PX8)
}

/// The card of `board` for the current status, at the top of the board (it scrolls when the
/// pane is short).
pub(super) fn status_card(
    s: &AppState,
    store: &Arc<AppStore>,
    board: Board,
    t: &Theme,
) -> impl IntoElement {
    div()
        .id("analysis-card")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .justify_center()
        .p(space::PX16)
        .child(card_for(s, store, board, t))
}

fn card_for(s: &AppState, store: &Arc<AppStore>, board: Board, t: &Theme) -> Div {
    let analyse = {
        let store = Arc::clone(store);
        Button::new("card-analyse", super::ANALYSE_LABEL)
            .primary()
            .icon(IconName::AutoAwesome)
            .on_click(move |_, _, _| store.analyse())
    };
    match &s.analysis.status {
        AnalysisStatus::Idle if s.analysis.cancelled_after_send => frame("Cancelled", t)
            .child(text(
                "card-text",
                "Cancelled. The request was already sent and may still be charged.",
                t,
            ))
            .child(row().child(analyse)),
        AnalysisStatus::Idle => frame("Analyse with Claude", t)
            .child(text("card-text", board_intro(board), t))
            .child(text(
                "card-privacy",
                "Nothing is sent until you confirm what goes. Secrets, binaries and ignored files are never sent.",
                t,
            ))
            .child(row().child(analyse)),
        AnalysisStatus::Preparing => frame("Preparing", t)
            .child(text(
                "card-text",
                "Reading the change and estimating the cost. Nothing has been sent.",
                t,
            ))
            .child(row().child(cancel(store))),
        AnalysisStatus::Consent(_) => {
            let store = Arc::clone(store);
            frame("Review what will be sent", t)
                .child(text(
                    "card-text",
                    "Confirm the files and the estimate in the dialog. Nothing has been sent.",
                    t,
                ))
                .child(row().child(Button::new("card-review", "Review").primary().on_click(
                    move |_, _, _| store.open_modal(Modal::AnalysisConsent),
                )))
        }
        AnalysisStatus::Running { phase, plan } => {
            let label = phase.map_or("Starting", Phase::label);
            let sent = phase.is_some_and(Phase::sent);
            let status = format!("Analysis running: {label}");
            frame("Analysing", t)
                .child(
                    labelled("analysis-running", status.clone())
                        .debug_selector(|| "analysis-running".to_owned())
                        .role(Role::Status)
                        .text_size(font::UI)
                        .child(status),
                )
                .child(
                    Progress::fill("analysis-progress", phase.map(Phase::percent))
                        .label(format!("Analysis progress: {label}")),
                )
                .child(text(
                    "card-text",
                    format!(
                        "{} with {}, effort {}.",
                        plan.included.len().to_string() + " files",
                        plan.model,
                        plan.effort.label()
                    ),
                    t,
                ))
                .child(text(
                    "card-charge",
                    if sent {
                        "The request is sent: if you cancel now it may still be charged."
                    } else {
                        "Nothing is charged before the request is sent."
                    },
                    t,
                ))
                .child(row().child(cancel(store)))
        }
        AnalysisStatus::Failed(e) => failure(e, s, store, t),
        AnalysisStatus::Ready(_) => frame("Analysis ready", t),
    }
}

fn cancel(store: &Arc<AppStore>) -> Button {
    let store = Arc::clone(store);
    Button::new("card-cancel", "Cancel").on_click(move |_, _, _| store.cancel_analysis())
}

/// The line of a charged failure; a Claude Code run's cost is the one the CLI reported.
fn charged(e: &AnalysisError, backend: Option<Backend>) -> Option<String> {
    let u = e.usage?;
    let cost = e.cost_usd.map_or_else(
        || "cost unknown".to_owned(),
        |c| match backend {
            Some(Backend::ClaudeCode) => format!(
                "cost {} reported by Claude Code (may be covered by your subscription)",
                usd(c)
            ),
            _ => format!("cost {} (estimate)", usd(c)),
        },
    );
    Some(format!(
        "This run used {} input and {} output tokens; {cost}.",
        thousands(u.input + u.cache_creation + u.cache_read),
        thousands(u.output)
    ))
}

fn failure(e: &AnalysisError, s: &AppState, store: &Arc<AppStore>, t: &Theme) -> Div {
    let kind = e.kind();
    let title = match kind {
        AnalysisErrorKind::NoKey => "Add an API key",
        AnalysisErrorKind::CliNotFound => "Claude Code CLI not found",
        AnalysisErrorKind::CliNotLoggedIn => "Log in to Claude Code",
        AnalysisErrorKind::Disabled => "Analysis is turned off",
        AnalysisErrorKind::CutOff => "The answer was cut off",
        AnalysisErrorKind::Refused => "Claude declined",
        AnalysisErrorKind::Unreachable => "Claude could not be reached",
        AnalysisErrorKind::TooLarge => "Too large to analyse",
        AnalysisErrorKind::SecretInPrompt => "Not sent: a secret was found",
        AnalysisErrorKind::Cancelled => "Cancelled",
        _ => "Analysis failed",
    };
    let mut card = frame(title, t).child(
        labelled("analysis-error", e.message.clone())
            .debug_selector(|| "analysis-error".to_owned())
            .role(Role::Alert)
            .text_size(font::UI)
            .text_color(t.del)
            .child(e.message.clone()),
    );
    if let Some(line) = charged(e, s.analysis.plan.as_ref().map(|p| p.backend)) {
        card = card.child(text("card-cost", line, t));
    }
    if kind == AnalysisErrorKind::Refused
        && let Some(c) = &e.category
    {
        card = card.child(text("card-category", format!("Category: {c}"), t));
    }
    if kind == AnalysisErrorKind::Unreachable && e.maybe_charged {
        card = card.child(text(
            "card-maybe-charged",
            "The request may have been charged.",
            t,
        ));
    }
    if kind == AnalysisErrorKind::SecretInPrompt {
        let source = e.source.clone().unwrap_or_else(|| "text".to_owned());
        let rule = e.rule.clone().unwrap_or_else(|| "unknown".to_owned());
        card = card.child(text(
            "card-secret",
            format!("Found in the {source} (rule {rule}). The text is not shown."),
            t,
        ));
    }
    let mut actions = row();
    match kind {
        AnalysisErrorKind::NoKey => {
            let store = Arc::clone(store);
            actions = actions.child(
                Button::new("card-add-key", "Add an API key")
                    .primary()
                    .icon(IconName::Key)
                    .on_click(move |_, _, _| store.open_analysis_settings()),
            );
        }
        AnalysisErrorKind::Disabled => {
            let store = Arc::clone(store);
            actions = actions.child(
                Button::new("card-settings", "Claude analysis settings")
                    .on_click(move |_, _, _| store.open_analysis_settings()),
            );
        }
        AnalysisErrorKind::CliNotFound | AnalysisErrorKind::CliNotLoggedIn => {
            let settings = Arc::clone(store);
            let retry = Arc::clone(store);
            actions = actions
                .child(
                    Button::new("card-retry", "Try again")
                        .primary()
                        .on_click(move |_, _, _| retry.analyse()),
                )
                .child(
                    Button::new("card-settings", "Claude analysis settings")
                        .on_click(move |_, _, _| settings.open_analysis_settings()),
                );
        }
        AnalysisErrorKind::CutOff => {
            let store = Arc::clone(store);
            actions = actions.child(
                Button::new("card-lower-effort", "Retry at lower effort")
                    .primary()
                    .on_click(move |_, _, _| store.retry_lower_effort()),
            );
        }
        _ => {
            let store = Arc::clone(store);
            actions = actions.child(
                Button::new("card-retry", "Try again").on_click(move |_, _, _| store.analyse()),
            );
        }
    }
    // "Re-run excluding…" the largest included file of the last plan.
    if matches!(
        kind,
        AnalysisErrorKind::CutOff | AnalysisErrorKind::Refused | AnalysisErrorKind::TooLarge
    ) && let Some(path) = s
        .analysis
        .plan
        .as_ref()
        .and_then(|p| p.included.iter().max_by_key(|f| f.bytes))
        .map(|f| Arc::clone(&f.path))
    {
        let store = Arc::clone(store);
        let label = format!("Re-run excluding {path}");
        actions = actions.child(
            Button::new("card-exclude", label)
                .on_click(move |_, _, _| store.rerun_excluding(&path)),
        );
    }
    card.child(actions)
}
