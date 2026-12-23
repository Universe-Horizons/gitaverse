//! The in-progress banner (TS `components/RebaseBanner.tsx`): the demo's scripted rebase
//! (`RebaseBanner`) or a real repository's merge, rebase, cherry-pick or revert
//! (`OperationBanner`), with Skip, Abort and Continue. In a tab whose worktree was removed by
//! another program it says so and opens the main folder (Rust addition, F-066).

use gitaverse_ui_model::{BottomPane, Selection, ToastOptions};
use gitaverse_ui_theme::metrics::{font, icon, space};
use gitaverse_ui_theme::widgets::Button;
use gitaverse_ui_theme::{Icon, IconName, StoreHandle, Theme, fonts, theme};
use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};

use crate::chrome::{
    BannerModel, CONTINUE_BLOCKED, banner_model, demo_banner_detail, demo_continue_title,
};
use crate::elements::{GhostButton, SoftDisabledButton};
use crate::sizes;

/// The banner view (TS `RebaseBanner`); it renders nothing while no operation is in progress.
pub struct RebaseBanner {
    store: Entity<StoreHandle>,
}

impl RebaseBanner {
    /// The banner over the store; it re-renders on every store change.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

/// The banner row (`.banner`, `role="status"`) with its glyph and two lines of text.
fn banner(
    t: &Theme,
    glyph: IconName,
    label: String,
    title: AnyElement,
    detail: String,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("banner")
        .debug_selector(|| "banner".to_owned())
        .role(Role::Status)
        .aria_label(label)
        .flex()
        .flex_none()
        .items_center()
        .gap(sizes::BANNER_GAP)
        .py(space::PX9)
        .px(space::PX14)
        .bg(t.warn_bg)
        .border_b_1()
        .border_color(t.line)
        .text_color(t.text)
        .font_family(fonts::SANS)
        .child(Icon::new(glyph).size(icon::DIALOG).color(t.warn))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::PX1)
                .min_w_0()
                .child(title)
                .child({
                    let text = detail.clone();
                    div()
                        .debug_selector(move || format!("banner-detail:{text}"))
                        .text_size(font::CODE)
                        .text_color(t.muted)
                        .child(detail)
                }),
        )
        .child(div().flex_1())
}

fn mono(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div().font_family(fonts::MONO).child(text.into())
}

impl Render for RebaseBanner {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let handle = self.store.read(cx);
        let s = handle.state();
        let store = handle.store().clone();
        let t = *theme(cx);
        match banner_model(&s) {
            BannerModel::Hidden => div().into_any_element(),
            BannerModel::Removed(removed) => {
                let title = div()
                    .font_weight(font::SEMIBOLD)
                    .text_size(font::BODY)
                    .child(removed.title.clone())
                    .into_any_element();
                let open = removed.main.map(|(name, path)| {
                    Button::new("banner-open-main", format!("Open {name}"))
                        .medium()
                        .on_click(move |_, _, _| store.open_worktree(&path))
                });
                banner(
                    &t,
                    IconName::Warning,
                    format!("{}. {}", removed.title, removed.detail),
                    title,
                    removed.detail.to_owned(),
                )
                .children(open)
                .into_any_element()
            }
            BannerModel::Operation(op) => {
                let ready = op.ready();
                let heading = format!("{} {}{}", op.verb(), op.head_name, op.step);
                let title = div()
                    .flex()
                    .font_weight(font::SEMIBOLD)
                    .text_size(font::BODY)
                    .child(format!("{} ", op.verb()))
                    .child(mono(op.head_name.clone()))
                    .child(op.step.clone())
                    .into_any_element();
                let (skip, abort, cont) = (store.clone(), store.clone(), store);
                banner(
                    &t,
                    if op.is_merge() {
                        IconName::CallMerge
                    } else {
                        IconName::AltRoute
                    },
                    heading,
                    title,
                    op.detail(),
                )
                .when(op.can_skip(), |d| {
                    d.child(
                        Button::new("banner-skip", "Skip commit")
                            .ghost()
                            .medium()
                            .on_click(move |_, _, _| skip.skip_rebase()),
                    )
                })
                .child(abort_button(&t, move || abort.abort_rebase()))
                .child(
                    SoftDisabledButton::new(
                        "banner-continue",
                        "Continue",
                        !ready,
                        op.continue_title(),
                    )
                    .on_click(move |_, _, _| {
                        if ready {
                            cont.continue_rebase();
                        } else {
                            cont.toast(CONTINUE_BLOCKED, ToastOptions::default());
                        }
                    }),
                )
                .into_any_element()
            }
            BannerModel::Demo { resolved } => {
                let title = div()
                    .flex()
                    .font_weight(font::SEMIBOLD)
                    .text_size(font::BODY)
                    .child("Rebasing ")
                    .child(mono("fix/crlf-diff"))
                    .child(" onto ")
                    .child(mono("main"))
                    .child(" — 3 of 3")
                    .into_any_element();
                let (merge, skip, abort, cont) =
                    (store.clone(), store.clone(), store.clone(), store);
                banner(
                    &t,
                    IconName::AltRoute,
                    "Rebasing fix/crlf-diff onto main — 3 of 3".to_owned(),
                    title,
                    demo_banner_detail(resolved).to_owned(),
                )
                .child(
                    Button::new("banner-merge-tool", "Open merge tool")
                        .medium()
                        .on_click(move |_, _, _| {
                            merge.update(|s| {
                                s.bottom = BottomPane::Merge;
                                s.sel = Selection::Wip;
                                true
                            });
                        }),
                )
                .child(
                    Button::new("banner-skip", "Skip commit")
                        .ghost()
                        .medium()
                        .on_click(move |_, _, _| skip.skip_rebase()),
                )
                .child(abort_button(&t, move || abort.abort_rebase()))
                .child(
                    SoftDisabledButton::new(
                        "banner-continue",
                        "Continue",
                        !resolved,
                        demo_continue_title(resolved),
                    )
                    .on_click(move |_, _, _| cont.continue_rebase()),
                )
                .into_any_element()
            }
        }
    }
}

/// The Abort button: ghost, in the deletion colour.
fn abort_button(t: &Theme, abort: impl Fn() + 'static) -> impl IntoElement {
    GhostButton::new("banner-abort", "Abort", t.del).on_click(move |_, _, _| abort())
}
