//! Board C, "Gained / lost": the verdict as an AI opinion beside the deterministic signals,
//! then what the change gained, lost (with what replaced it), changed (before → after) and what
//! needs a human look (with "Looks right" and "Open issue", never pre-pressed), then the
//! removed public symbols listed from the code, and "Copy as PR notes".
//!
//! The items are one list named "Gained and lost" that reports its size. It is not virtualised:
//! the prompt caps the model's items at 40 and the removed symbols shown at
//! [`REMOVED_SHOWN`].

use std::sync::Arc;

use gitaverse_ui_model::analysis::{Analysis, Claim, Mark, claim_caveat, thousands};
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, FocusRing as _, card, heading, labelled, scroll_area,
};
use gitaverse_ui_theme::{IconName, Theme, fonts};
use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement, ParentElement, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _,
};

/// Removed public symbols shown at most (the rest are counted).
pub const REMOVED_SHOWN: usize = 200;

/// The accessible name of the ledger's list.
pub const LEDGER_LIST: &str = "Gained and lost";

/// A small button that reveals evidence `id`.
pub(super) fn evidence_button(
    scope: &str,
    id: &Arc<str>,
    a: &Analysis,
    store: &Arc<AppStore>,
    t: &Theme,
) -> impl IntoElement {
    let path = a
        .catalogue
        .get(id)
        .map(|e| e.path().rsplit('/').next().unwrap_or("").to_owned())
        .unwrap_or_default();
    let name = if path.is_empty() {
        format!("Show evidence {id}")
    } else {
        format!("Show evidence {id} in {path}")
    };
    let store = Arc::clone(store);
    let target = Arc::clone(id);
    let debug = format!("ev-{scope}-{id}");
    div()
        .id(SharedString::from(format!("ev-{scope}-{id}")))
        .debug_selector(move || debug)
        .role(Role::Button)
        .aria_label(name)
        .tab_index(0)
        .focus_ring(t)
        .cursor_pointer()
        .px(space::PX6)
        .rounded(radius::XS)
        .border_1()
        .border_color(t.line)
        .font_family(fonts::MONO)
        .text_size(font::CAPTION)
        .text_color(t.accent)
        .hover(|s| s.bg(t.accent_soft))
        .on_click(move |_, _, _| store.reveal_claim(&target))
        .child(id.to_string())
}

/// The caveat chip of a claim citing `evidence`, if its evidence is approximate.
pub(super) fn caveat_chip(
    scope: &str,
    a: &Analysis,
    evidence: &[Arc<str>],
    t: &Theme,
) -> Option<impl IntoElement> {
    let c = claim_caveat(a, evidence)?;
    Some(
        labelled(SharedString::from(format!("caveat-{scope}")), c.label())
            .px(space::PX6)
            .rounded(radius::XS)
            .bg(t.warn_bg)
            .text_color(t.warn)
            .text_size(font::CAPTION)
            .child(c.label()),
    )
}

fn item(id: SharedString, name: String, pos: usize, size: usize, t: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::ListItem)
        .aria_label(name)
        .aria_position_in_set(pos)
        .aria_size_of_set(size)
        .flex()
        .flex_col()
        .gap(space::PX4)
        .px(space::PX12)
        .py(space::PX8)
        .border_b_1()
        .border_color(t.line)
}

/// Which section a claim is in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Gained,
    Lost,
    Changed,
    Review,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Gained => "Gained",
            Self::Lost => "Lost",
            Self::Changed => "Changed",
            Self::Review => "Needs a human look",
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "a row needs its section, place, the state, the result, the store and the theme"
)]
fn claim_item(
    section: Section,
    c: &Claim,
    pos: usize,
    size: usize,
    s: &AppState,
    a: &Analysis,
    store: &Arc<AppStore>,
    t: &Theme,
) -> AnyElement {
    let scope = format!("{}-{}", section.label(), c.claim_id);
    let body = match section {
        Section::Lost if !c.extra.is_empty() => format!("{} Replaced by {}.", c.detail, c.extra),
        Section::Changed => format!("Before: {} After: {}", c.detail, c.extra),
        Section::Gained | Section::Lost | Section::Review => c.detail.to_string(),
    };
    let name = format!("{}: {}. {body}", section.label(), c.title);
    let mut row = item(
        SharedString::from(format!("claim-{scope}")),
        name,
        pos,
        size,
        t,
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(space::PX6)
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.muted)
                    .child(section.label()),
            )
            .child(
                div()
                    .font_weight(font::SEMIBOLD)
                    .text_size(font::UI)
                    .child(c.title.to_string()),
            )
            .children(caveat_chip(&scope, a, &c.evidence, t)),
    );
    row = match section {
        Section::Changed => row
            .child(
                div()
                    .text_size(font::UI)
                    .text_color(t.muted)
                    .child(format!("Before: {}", c.detail)),
            )
            .child(
                div()
                    .text_size(font::UI)
                    .child(format!("After: {}", c.extra)),
            ),
        Section::Lost if !c.extra.is_empty() => row
            .child(div().text_size(font::UI).child(c.detail.to_string()))
            .child(
                div()
                    .text_size(font::UI)
                    .text_color(t.muted)
                    .child(format!("Replaced by {}", c.extra)),
            ),
        _ => row.child(div().text_size(font::UI).child(c.detail.to_string())),
    };
    let mut foot = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space::PX4)
        .children(
            c.evidence
                .iter()
                .map(|id| evidence_button(&scope, id, a, store, t)),
        );
    if section == Section::Review {
        let mark = s
            .analysis
            .marks
            .get(&*c.claim_id)
            .copied()
            .unwrap_or_default();
        let chip = |m: Mark, label: &'static str, icon: IconName| {
            let store = Arc::clone(store);
            let claim = c.claim_id.to_string();
            ChipButton::new(
                SharedString::from(format!("mark-{}-{}", m.as_str(), c.claim_id)),
                label,
            )
            .icon(icon)
            .on(mark == m)
            .on_click(move |_, _, _| store.set_mark(&claim, m))
        };
        foot = foot
            .child(div().flex_1())
            .child(chip(Mark::LooksRight, "Looks right", IconName::Check))
            .child(chip(Mark::OpenIssue, "Open issue", IconName::Error));
    }
    row.child(foot).into_any_element()
}

fn verdict(a: &Analysis, t: &Theme) -> impl IntoElement {
    let v = &a.verdict;
    let risk = format!("AI opinion: {} risk", v.ai_risk.as_str());
    let sig = v.signals;
    let n = |count: u32, one: &str, many: &str| {
        format!(
            "{} {}",
            thousands(u64::from(count)),
            if count == 1 { one } else { many }
        )
    };
    let signals = [
        n(
            sig.removed_public,
            "removed public symbol",
            "removed public symbols",
        ),
        n(
            sig.uncovered_hunks,
            "hunk not covered by the tour",
            "hunks not covered by the tour",
        ),
        format!("{}% approximate evidence", sig.approximate_permille / 10),
        n(
            sig.candidates,
            "unchanged-code candidate",
            "unchanged-code candidates",
        ),
    ];
    card(t)
        .m(space::PX12)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(
                    heading("verdict-head", "Verdict", 3)
                        .font_weight(font::SEMIBOLD)
                        .child("Verdict"),
                )
                .child(
                    labelled("verdict-risk", risk.clone())
                        .px(space::PX6)
                        .rounded(radius::XS)
                        .bg(t.accent_soft)
                        .text_size(font::CAPTION)
                        .child(risk),
                ),
        )
        .child(
            labelled("verdict-summary", v.summary.to_string())
                .text_size(font::UI)
                .child(v.summary.to_string()),
        )
        .child(
            labelled(
                "verdict-signals",
                format!("From the code: {}", signals.join(", ")),
            )
            .flex()
            .flex_wrap()
            .gap(space::PX12)
            .text_size(font::SMALL)
            .text_color(t.muted)
            .child("From the code:")
            .children(signals),
        )
}

/// Board C.
pub(super) fn ledger(
    s: &AppState,
    a: &Arc<Analysis>,
    store: &Arc<AppStore>,
    t: &Theme,
) -> impl IntoElement {
    let l = &a.ledger;
    let sections = [
        (Section::Gained, &l.gained),
        (Section::Lost, &l.lost),
        (Section::Changed, &l.changed),
        (Section::Review, &l.needs_review),
    ];
    let removed_shown = l.removed_public.len().min(REMOVED_SHOWN);
    let size: usize = sections.iter().map(|(_, v)| v.len()).sum::<usize>() + removed_shown;
    let mut items: Vec<AnyElement> = Vec::with_capacity(size);
    let mut pos = 0_usize;
    for (section, claims) in sections {
        for c in claims {
            items.push(claim_item(section, c, pos, size, s, a, store, t));
            pos += 1;
        }
    }
    for (i, r) in l.removed_public.iter().take(REMOVED_SHOWN).enumerate() {
        let note = if r.mentioned {
            "mentioned in Lost"
        } else {
            "not mentioned by the model"
        };
        let name = format!(
            "Removed public symbol (from the code): {} in {}, {note}",
            r.name, r.path
        );
        items.push(
            item(
                SharedString::from(format!("removed-{}", r.symbol)),
                name,
                pos + i,
                size,
                t,
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX6)
                    .child(
                        div()
                            .text_size(font::CAPTION)
                            .text_color(t.muted)
                            .child("Removed public symbol"),
                    )
                    .child(
                        div()
                            .font_family(fonts::MONO)
                            .text_size(font::CODE)
                            .child(r.name.to_string()),
                    )
                    .child(
                        div()
                            .text_size(font::SMALL)
                            .text_color(t.muted)
                            .child(r.path.to_string()),
                    )
                    .when(!r.mentioned, |d| {
                        d.child(
                            div()
                                .px(space::PX6)
                                .rounded(radius::XS)
                                .bg(t.warn_bg)
                                .text_color(t.warn)
                                .text_size(font::CAPTION)
                                .child("not mentioned by the model"),
                        )
                    })
                    .child(evidence_button("removed", &r.symbol, a, store, t)),
            )
            .into_any_element(),
        );
    }
    let more = l.removed_public.len() - removed_shown;
    let copy = {
        let store = Arc::clone(store);
        Button::new("copy-pr-notes", "Copy as PR notes")
            .small()
            .icon(IconName::ContentCopy)
            .on_click(move |_, _, _| store.copy_pr_notes())
    };
    scroll_area("ledger-scroll")
        .flex_1()
        .min_h_0()
        .child(verdict(a, t))
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .px(space::PX12)
                .child(
                    heading("ledger-head", "Gained and lost", 3)
                        .font_weight(font::SEMIBOLD)
                        .text_size(font::UI)
                        .child("Gained and lost"),
                )
                .child(div().flex_1())
                .child(copy),
        )
        .child(
            div()
                .id("ledger-list")
                .debug_selector(|| "ledger-list".to_owned())
                .role(Role::List)
                .aria_label(LEDGER_LIST)
                .aria_size_of_set(size)
                .flex()
                .flex_col()
                .children(items),
        )
        .when(more > 0, |d| {
            d.child(
                labelled(
                    "removed-more",
                    format!("{more} more removed public symbols"),
                )
                .px(space::PX12)
                .py(space::PX8)
                .text_color(t.muted)
                .child(format!("{more} more removed public symbols")),
            )
        })
}
