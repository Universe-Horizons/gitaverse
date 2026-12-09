//! The clone dialog (TS `CloneDialog`): a hosting account, the URL and folder, the clone
//! options and the progress.

use std::sync::Arc;

use gitaverse_ui_model::demo::js_round;
use gitaverse_ui_model::graph::fmt_thousands;
use gitaverse_ui_model::{AppState, AppStore, CloneForm, ToastOptions};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, FocusRing as _, field};
use gitaverse_ui_theme::{fonts, theme};
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement, Role,
    StatefulInteractiveElement as _, Styled, Window, div, relative,
};

use super::dialogs::{cancel_button, modal_body, sub_id};
use super::{Modals, sync_input};
use crate::metrics::dialog;
use crate::widgets::{CheckBox, modal_actions, modal_title};

/// A clone option: which flag of [`CloneForm`] it sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneOption {
    /// `depth`: shallow.
    Depth,
    /// `single`: single branch.
    Single,
    /// `blobless`: partial clone.
    Blobless,
    /// `sparse`: sparse checkout.
    Sparse,
}

impl CloneOption {
    /// The flag in `form`.
    pub fn get(self, form: &CloneForm) -> bool {
        match self {
            Self::Depth => form.depth,
            Self::Single => form.single,
            Self::Blobless => form.blobless,
            Self::Sparse => form.sparse,
        }
    }

    /// Flips the flag in `form`.
    pub fn toggle(self, form: &mut CloneForm) {
        let flag = match self {
            Self::Depth => &mut form.depth,
            Self::Single => &mut form.single,
            Self::Blobless => &mut form.blobless,
            Self::Sparse => &mut form.sparse,
        };
        *flag = !*flag;
    }
}

/// The options with their labels and explanations (TS `CLONE_OPTIONS`).
pub const CLONE_OPTIONS: [(CloneOption, &str, &str); 4] = [
    (
        CloneOption::Depth,
        "Shallow clone",
        "Only the last 50 commits",
    ),
    (
        CloneOption::Single,
        "Single branch",
        "Only the default branch",
    ),
    (
        CloneOption::Blobless,
        "Blobless (partial clone)",
        "Fetch file contents on demand",
    ),
    (
        CloneOption::Sparse,
        "Sparse checkout",
        "Only selected folders",
    ),
];

/// The example address the empty URL field shows as its hint: the project's own repository.
pub const CLONE_URL_HINT: &str = "https://github.com/Universe-Horizons/gitaverse.git";

/// The hosting accounts offered at the top (TS: GitHub, GitLab, Gitea with their detail).
pub const CLONE_PROVIDERS: [(&str, &str); 3] = [
    ("GitHub", "3 accounts"),
    ("GitLab", "gitlab.com"),
    ("Gitea", "git.home.lan"),
];

/// The progress line while cloning (TS `Receiving objects {pct}% · {n} objects`, with
/// `Math.round(pct * 182.4)` in en-US grouping).
pub fn clone_progress(pct: i32) -> String {
    let objects = js_round(f64::from(pct) * 182.4);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a rounded non-negative count well inside u64"
    )]
    let objects = objects.max(0.0) as u64;
    format!(
        "Receiving objects {pct}% · {} objects",
        fmt_thousands(objects)
    )
}

impl Modals {
    /// TS `CloneDialog`.
    pub(super) fn clone_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let c = &s.clone;
        if let Some(input) = &self.forms.clone_url {
            sync_input(input, &c.url, window, cx);
        }
        if let Some(input) = &self.forms.clone_dest {
            sync_input(input, &c.dest, window, cx);
        }
        let providers = CLONE_PROVIDERS.iter().map(|&(name, sub)| {
            let store = Arc::clone(store);
            div()
                .id(sub_id("clone-provider", name))
                .debug_selector(move || format!("clone-provider-{name}"))
                .role(Role::Button)
                .aria_label(name)
                .aria_description(sub)
                .flex_1()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::PX2)
                .px(space::PX10)
                .py(space::PX8)
                .rounded(radius::FIELD)
                .border_1()
                .border_color(t.line2)
                .bg(t.surface)
                .text_size(font::UI)
                .font_weight(font::MEDIUM)
                .cursor_pointer()
                .hover(|st| st.border_color(t.muted))
                .tab_index(0)
                .focus_ring(&t)
                .child(name)
                .child(
                    div()
                        .text_size(font::LABEL)
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(t.muted)
                        .child(sub),
                )
                .on_click(move |_, _, _| {
                    store.toast(
                        format!("Pick a repository from {name}"),
                        ToastOptions::default(),
                    );
                })
        });
        let labelled =
            |label: &'static str,
             input: Option<&gpui::Entity<gpui_component::input::InputState>>| {
                div()
                    .flex()
                    .flex_col()
                    .gap(space::PX5)
                    .text_size(font::CODE)
                    .text_color(t.muted)
                    .child(label)
                    .children(input.map(|i| field(i, label, &t).font_family(fonts::MONO)))
            };
        let options = CLONE_OPTIONS.iter().map(|&(option, label, sub)| {
            let store = Arc::clone(store);
            div().flex_1().min_w(relative(0.45)).child(
                CheckBox::new(
                    ElementId::Name(format!("clone-{label}").into()),
                    label,
                    option.get(c),
                )
                .detail(sub)
                .boxed()
                .on_toggle(move |_, _| {
                    store.update(|s| {
                        option.toggle(&mut s.clone);
                        true
                    });
                }),
            )
        });
        let progress = c.pct.map(|pct| {
            div()
                .id("clone-progress")
                .role(Role::Status)
                .aria_label(clone_progress(pct))
                .flex()
                .flex_col()
                .gap(space::PX6)
                .child(
                    div()
                        .h(dialog::CLONE_PROGRESS)
                        .rounded(radius::RUN)
                        .bg(t.line)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(
                                    f32::from(u8::try_from(pct.clamp(0, 100)).unwrap_or(0)) / 100.0,
                                ))
                                .bg(t.accent),
                        ),
                )
                .child(
                    div()
                        .text_color(t.muted)
                        .font_family(fonts::MONO)
                        .font_weight(font::MEDIUM)
                        .text_size(font::SMALL)
                        .child(clone_progress(pct)),
                )
        });
        let start = Arc::clone(store);
        let idle = c.pct.is_none();
        modal_body(dialog::CLONE)
            .child(modal_title("Clone a repository"))
            .child(div().flex().gap(space::PX6).children(providers))
            .child(labelled("URL", self.forms.clone_url.as_ref()))
            .child(labelled("Into", self.forms.clone_dest.as_ref()))
            .child(div().flex().flex_wrap().gap(space::PX8).children(options))
            .children(progress)
            .child(
                modal_actions()
                    .child(cancel_button(store))
                    .children(idle.then(|| {
                        Button::new("clone-start", "Clone")
                            .medium()
                            .primary()
                            .on_click(move |_, _, _| start.start_clone())
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_counts_objects_in_en_us_grouping() {
        assert_eq!(clone_progress(0), "Receiving objects 0% · 0 objects");
        assert_eq!(clone_progress(50), "Receiving objects 50% · 9,120 objects");
        assert_eq!(
            clone_progress(100),
            "Receiving objects 100% · 18,240 objects"
        );
        // 33 × 182.4 = 6019.2 rounds down.
        assert_eq!(clone_progress(33), "Receiving objects 33% · 6,019 objects");
    }

    #[test]
    fn options_read_and_flip_their_flag() {
        let mut form = AppState::start_screen().clone;
        let flags: Vec<bool> = CLONE_OPTIONS.iter().map(|(o, ..)| o.get(&form)).collect();
        assert_eq!(flags, [false, false, true, false]);
        for (option, ..) in CLONE_OPTIONS {
            option.toggle(&mut form);
        }
        assert!(form.depth && form.single && !form.blobless && form.sparse);
        assert_eq!(CLONE_PROVIDERS[0], ("GitHub", "3 accounts"));
    }
}
