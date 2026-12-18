//! "Analyse with Claude" dialogs (Rust addition, ADR-0007).
//!
//! - **"Send this change to Claude?"** and, for flows, **"Send these lines to Claude?"**
//!   (consent; one dialog for both purposes, read from the view model's
//!   [`ConsentRequest`](gitaverse_ui_model::ConsentRequest)): how it is sent (the Claude Code CLI with the
//!   user's login and its spending cap, or the API key), the model, effort, file count, bytes,
//!   estimated input tokens, the output range (thinking included) and the cost range, all
//!   labelled "estimate"; why consent is asked again; the files that go (a virtual list of check
//!   boxes) and those that do not, with the reason and, for a content rule, the rule and line
//!   (never the text); final exclusions are disabled with an explanation. "Preview exact prompt"
//!   shows the prepared prompt read-only (local); the flows dialog opens with it shown. Its
//!   lines wrap at the preview's width (continuation rows indented, nothing added), so every
//!   character is reached by scrolling down only. Nothing is sent until Analyse (Send for flows,
//!   whose files each list the line ranges that go, and say when a short file goes whole).
//! - **"Claude analysis settings"**: the backend (Claude Code, the default, or an API key); for
//!   Claude Code, the CLI's status (found, version, logged in), checked when the dialog opens
//!   and on "Check"; for the API key only, where the key comes from (never the key) and a masked
//!   API key field with Save and Clear; then the model, the effort, the confirmation rules, the global and
//!   per-repository switches, and the cache. The key's draft lives only in this dialog's masked
//!   field, which exposes no accessible value; Save hands it to the store as a `Secret` and
//!   empties the field at once, so it never reaches the state, undo or a log.

use std::rc::Rc;
use std::sync::Arc;

use gitaverse_kernel::Secret;
use gitaverse_ui_model::analysis::{
    AnalysisPlan, AnalysisSettingChange, Backend, CliStatus, Effort, KeyBackend, plan_facts,
};
use gitaverse_ui_model::consent::{CHANGE_CONSENT_TITLE, ConsentPurpose, consent_request_for};
use gitaverse_ui_model::{AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, Seg, SegButton, field, labelled};
use gitaverse_ui_theme::{IconName, fonts, theme};
use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled, Window,
    div, font as gfont, prelude::FluentBuilder as _, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_virtual_list;

use super::Modals;
use super::dialogs::{cancel_button, modal_body};
use crate::widgets::{CheckBox, modal_actions, modal_text, modal_title};

/// The consent dialog's title for "Analyse with Claude", also its accessible name.
pub const CONSENT_TITLE: &str = CHANGE_CONSENT_TITLE;
/// The consent dialog's title for flows.
pub const FLOWS_CONSENT_TITLE: &str = gitaverse_ui_model::architecture::FLOWS_CONSENT_TITLE;
/// The settings dialog's title.
pub const SETTINGS_TITLE: &str = "Claude analysis settings";
/// The dialogs' width.
const WIDTH: Pixels = px(620.0);
/// The height of a file row in the consent dialog.
const FILE_ROW: Pixels = px(26.0);
/// The height of the included-files list.
const FILES_HEIGHT: Pixels = px(180.0);
/// The height of a prompt preview line.
const PREVIEW_ROW: Pixels = px(18.0);
/// The height of the prompt preview.
const PREVIEW_HEIGHT: Pixels = px(220.0);
/// The indent of a continuation row of the prompt preview, in characters (drawn as padding:
/// nothing is added to the text).
const PREVIEW_INDENT: usize = 2;
/// Room kept on the preview's right for its scrollbar.
const PREVIEW_SCROLLBAR: Pixels = px(12.0);

/// A row of the prompt preview: a piece of one prompt line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PreviewRow {
    /// Its text, exactly as in the prompt.
    pub(super) text: SharedString,
    /// True for the second and later rows of a line (drawn indented).
    pub(super) continued: bool,
}

/// The columns a character takes in the monospace preview: two for the wide East Asian
/// characters and emoji, four for a tab, else one. Generous on purpose: a row never overflows.
fn columns(c: char) -> usize {
    let u = u32::from(c);
    if c == '\t' {
        4
    } else if matches!(
        u,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        2
    } else {
        1
    }
}

/// `line` split into rows of at most `n` columns (at least one character a row), at
/// character boundaries: joined back they are `line`, byte for byte. An empty line is one
/// empty row.
pub(super) fn wrap_line(line: &str, n: usize) -> Vec<&str> {
    let n = n.max(1);
    let mut rows = Vec::new();
    let mut start = 0;
    let mut width = 0;
    for (i, c) in line.char_indices() {
        let w = columns(c);
        if i > start && width + w > n {
            rows.push(&line[start..i]);
            start = i;
            width = 0;
        }
        width += w;
    }
    rows.push(&line[start..]);
    rows
}

/// The rows of the prompt `text` at `n` columns: each line's rows, the later ones marked
/// continued.
pub(super) fn preview_rows(text: &str, n: usize) -> Vec<PreviewRow> {
    let mut out = Vec::new();
    for line in text.lines() {
        for (i, row) in wrap_line(line, n).into_iter().enumerate() {
            out.push(PreviewRow {
                text: SharedString::from(row.to_owned()),
                continued: i > 0,
            });
        }
    }
    out
}

/// The advance of one character of [`fonts::MONO`] at [`font::LABEL`], the preview's font.
/// Where the text system cannot measure (the headless test platform), 0.6 of the size.
fn preview_advance(window: &Window) -> Pixels {
    let ts = window.text_system();
    let id = ts.resolve_font(&gfont(fonts::MONO));
    ts.ch_advance(id, font::LABEL)
        .ok()
        .filter(|a| *a > px(0.0))
        .unwrap_or(font::LABEL * 0.6)
}

/// How many columns of the code font fit on a preview row of the dialog in `window`: the
/// preview's inner width (the dialog's, less its padding, the preview's padding and border and
/// the scrollbar) over [`preview_advance`], less the continuation indent.
fn preview_columns(window: &Window) -> usize {
    let advance = preview_advance(window);
    let dialog = WIDTH.min(window.viewport_size().width);
    let inner = dialog
        - gitaverse_ui_theme::metrics::overlay::MODAL_PADDING * 2.0
        - space::PX8 * 2.0
        - px(2.0)
        - PREVIEW_SCROLLBAR;
    let fit = (inner / advance).floor();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a small, non-negative count of columns"
    )]
    let fit = fit.max(0.0) as usize;
    fit.saturating_sub(PREVIEW_INDENT).max(8)
}

/// The analysis dialogs' own fields while one is open.
#[derive(Default)]
pub(super) struct AnalysisForm {
    /// The masked API key field (the draft lives only here).
    pub(super) key: Option<Entity<InputState>>,
    pub(super) model: Option<Entity<InputState>>,
    pub(super) threshold: Option<Entity<InputState>>,
    /// The preview's rows, split once per preview text and width (in columns).
    preview: Option<(Arc<str>, usize, Rc<Vec<PreviewRow>>)>,
}

/// The visible label above a field (the field carries the same accessible name, so the label
/// is drawn only).
fn field_label(text: &'static str, t: &gitaverse_ui_theme::Theme) -> Div {
    div().text_size(font::SMALL).text_color(t.muted).child(text)
}

/// A field with its visible label above it.
fn labelled_field(
    input: &Entity<InputState>,
    label: &'static str,
    t: &gitaverse_ui_theme::Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(space::PX4)
        .child(field_label(label, t))
        .child(field(input, label, t))
}

/// "1,234 bytes" as KiB or MiB.
pub fn bytes_text(n: u64) -> String {
    gitaverse_ui_model::analysis::bytes_text(n)
}

/// The facts the consent dialog lists before anything is sent (the view model's
/// [`plan_facts`], which the dialog reads through its request).
pub fn consent_facts(p: &AnalysisPlan) -> Vec<(&'static str, String)> {
    plan_facts(p)
}

impl Modals {
    /// The analysis fields for the dialog that just opened.
    pub(super) fn analysis_settings_form(
        &mut self,
        s: &AppState,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("sk-ant-…")
                .masked(true)
        });
        let settings = s.analysis.settings.clone().unwrap_or_default();
        let model = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("claude-opus-5-5")
                .default_value(settings.model.to_string())
        });
        let threshold = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0.50")
                .default_value(format!("{:.2}", settings.confirm_above_usd))
        });
        let enter = cx.subscribe_in(&key, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_key(window, cx);
            }
        });
        let model_enter = cx.subscribe(&model, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let value = input.read(cx).value().trim().to_owned();
                let store = Arc::clone(this.store.read(cx).store());
                let current = store.state().analysis.settings.clone().unwrap_or_default();
                if !value.is_empty() && *current.model != *value {
                    store.set_analysis_setting(AnalysisSettingChange::Model(value));
                }
            }
        });
        let threshold_enter = cx.subscribe(&threshold, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let value = input
                    .read(cx)
                    .value()
                    .trim()
                    .trim_start_matches('$')
                    .to_owned();
                let store = Arc::clone(this.store.read(cx).store());
                match value.parse::<f64>() {
                    Ok(v) if (0.0..=100.0).contains(&v) => {
                        let current = store.state().analysis.settings.clone().unwrap_or_default();
                        if (current.confirm_above_usd - v).abs() > f64::EPSILON {
                            store.set_analysis_setting(AnalysisSettingChange::ConfirmAboveUsd(v));
                        }
                    }
                    _ => store.toast(
                        "Enter an amount from 0 to 100 dollars.",
                        gitaverse_ui_model::ToastOptions::error(),
                    ),
                }
            }
        });
        self.forms
            .subscriptions
            .extend([enter, model_enter, threshold_enter]);
        self.forms.analysis = AnalysisForm {
            key: Some(key),
            model: Some(model),
            threshold: Some(threshold),
            preview: None,
        };
    }

    /// Save: the key goes to the store as a `Secret`, and the field is emptied at once.
    fn save_key(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(input) = self.forms.analysis.key.clone() else {
            return;
        };
        let value = input.read(cx).value().trim().to_owned();
        if value.is_empty() {
            return;
        }
        let store = Arc::clone(self.store.read(cx).store());
        store.save_api_key(Secret::new(value));
        self.clear_key_field(window, cx);
    }

    /// Empties the key field (after Save, Clear and when the dialog closes).
    fn clear_key_field(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(input) = self.forms.analysis.key.clone() else {
            return;
        };
        input.update(cx, |state, cx| state.set_value("", window, cx));
    }

    /// The key field (tests type into it).
    pub fn analysis_key_field(&self) -> Option<Entity<InputState>> {
        self.forms.analysis.key.clone()
    }

    /// The preview's rows at `n` columns, computed once per text and width.
    fn preview_lines(&mut self, text: &Arc<str>, n: usize) -> Rc<Vec<PreviewRow>> {
        if let Some((t, width, rows)) = &self.forms.analysis.preview
            && Arc::ptr_eq(t, text)
            && *width == n
        {
            return Rc::clone(rows);
        }
        let rows = Rc::new(preview_rows(text, n));
        self.forms.analysis.preview = Some((Arc::clone(text), n, Rc::clone(&rows)));
        rows
    }

    fn render_files(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let store = Arc::clone(self.store.read(cx).store());
        let s = store.state();
        let Some(request) = gitaverse_ui_model::consent_request(&s) else {
            return Vec::new();
        };
        range
            .filter_map(|i| {
                let f = request.files.get(i)?;
                let label = f.label();
                let store = Arc::clone(&store);
                let path = Arc::clone(&f.path);
                Some(
                    div()
                        .h(FILE_ROW)
                        .flex()
                        .items_center()
                        .child(
                            CheckBox::new(
                                SharedString::from(format!("consent-file-{i}")),
                                label,
                                true,
                            )
                            .on_toggle(move |_, _| store.toggle_exclude(&path)),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_preview(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let Some((_, _, rows)) = &self.forms.analysis.preview else {
            return Vec::new();
        };
        let rows = Rc::clone(rows);
        #[expect(clippy::cast_precision_loss, reason = "a two-character indent")]
        let indent = preview_advance(window) * PREVIEW_INDENT as f32;
        range
            .filter_map(|i| {
                let row = rows.get(i)?;
                Some(
                    div()
                        .h(PREVIEW_ROW)
                        .whitespace_nowrap()
                        .text_color(t.text)
                        .when(row.continued, |d| d.pl(indent))
                        .child(row.text.clone())
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// "Send this change to Claude?" for `purpose` [`ConsentPurpose::Change`], "Send these
    /// lines to Claude?" for [`ConsentPurpose::Flows`]: the same dialog, read from the view
    /// model's request.
    pub(super) fn consent_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        purpose: ConsentPurpose,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let Some(request) = consent_request_for(s, purpose) else {
            return modal_body(WIDTH)
                .child(modal_title(purpose.title()))
                .child(
                    modal_text("consent-wait", "Preparing what will be sent…", &t)
                        .child("Preparing what will be sent…"),
                )
                .child(modal_actions().child(cancel_button(store)))
                .into_any_element();
        };
        let again = request.again.clone().map(|text| {
            let name = format!("Why you are seeing this again: {text}");
            labelled("consent-again", name.clone())
                .px(space::PX10)
                .py(space::PX6)
                .rounded(radius::FIELD)
                .bg(t.warn_bg)
                .text_color(t.warn)
                .text_size(font::UI)
                .child(name)
        });
        let facts =
            div()
                .flex()
                .flex_col()
                .gap(space::PX4)
                .children(request.facts.iter().cloned().map(|(k, v)| {
                    let name = format!("{k}: {v}");
                    labelled(
                        SharedString::from(format!(
                            "consent-{}",
                            k.to_lowercase().replace(' ', "-")
                        )),
                        name,
                    )
                    .flex()
                    .gap(space::PX8)
                    .text_size(font::UI)
                    .child(div().w(px(120.0)).flex_none().text_color(t.muted).child(k))
                    .child(div().min_w_0().child(v))
                }));
        let n = request.files.len();
        let sizes = Rc::new(vec![size(WIDTH, FILE_ROW); n]);
        let files = div()
            .id("consent-files")
            .role(Role::List)
            .aria_label(format!("Files sent ({n})"))
            .aria_size_of_set(n)
            .h(FILES_HEIGHT.min(FILE_ROW * f32::from(u16::try_from(n.max(1)).unwrap_or(u16::MAX))))
            .rounded(radius::FIELD)
            .border_1()
            .border_color(t.line)
            .px(space::PX8)
            .child(
                v_virtual_list(
                    cx.entity(),
                    "consent-file-rows",
                    sizes,
                    |this: &mut Self, range, window, cx| this.render_files(range, window, cx),
                )
                .size_full(),
            );
        let excluded = div().flex().flex_col().gap(space::PX4).children(
            request.excluded.iter().enumerate().map(|(i, x)| {
                let label = format!("{} — {}", x.path, x.explanation());
                if x.overridable {
                    let store = Arc::clone(store);
                    let path = Arc::clone(&x.path);
                    CheckBox::new(
                        SharedString::from(format!("consent-excluded-{i}")),
                        label,
                        false,
                    )
                    .muted()
                    .on_toggle(move |_, _| store.toggle_exclude(&path))
                    .into_any_element()
                } else {
                    let name = format!("{label}. Never sent.");
                    labelled(SharedString::from(format!("consent-never-{i}")), name)
                        .flex()
                        .gap(space::PX6)
                        .text_size(font::UI)
                        .text_color(t.muted)
                        .child(div().flex_none().child("✕"))
                        .child(div().min_w_0().child(label))
                        .child(div().flex_none().text_color(t.faint).child("never sent"))
                        .into_any_element()
                }
            }),
        );
        let preview: Option<Div> = request.preview.clone().map(|text| {
            let rows = self.preview_lines(&text, preview_columns(window));
            let count = text.lines().count();
            let sizes = Rc::new(vec![size(WIDTH, PREVIEW_ROW); rows.len()]);
            div()
                .flex()
                .flex_col()
                .gap(space::PX4)
                .child(
                    div()
                        .id("consent-preview")
                        .role(Role::Document)
                        .aria_label(format!("Exact prompt, read-only, {count} lines"))
                        .h(PREVIEW_HEIGHT)
                        .rounded(radius::FIELD)
                        .border_1()
                        .border_color(t.line)
                        .bg(t.code)
                        .px(space::PX8)
                        .font_family(fonts::MONO)
                        .text_size(font::LABEL)
                        .child(
                            v_virtual_list(
                                cx.entity(),
                                "consent-preview-rows",
                                sizes,
                                |this: &mut Self, range, window, cx| {
                                    this.render_preview(range, window, cx)
                                },
                            )
                            .size_full(),
                        ),
                )
                .child({
                    let store = Arc::clone(store);
                    Button::new("consent-preview-close", "Hide prompt")
                        .small()
                        .on_click(move |_, _, _| store.close_preview())
                })
        });
        let show_preview = request.preview.is_none().then(|| {
            let store = Arc::clone(store);
            Button::new("consent-preview-open", "Preview exact prompt")
                .small()
                .icon(IconName::Description)
                .on_click(move |_, _, _| store.preview_prompt())
        });
        let analyse = {
            let store = Arc::clone(store);
            Button::new(purpose.send_id(), purpose.send_label())
                .primary()
                .medium()
                .disabled(!request.can_send())
                .on_click(move |_, _, _| store.confirm_consent())
        };
        let files_head = request.files_heading();
        let nothing_sent = purpose.nothing_sent_text();
        modal_body(WIDTH)
            .child(modal_title(request.title))
            .children(again)
            .child(facts)
            .child(modal_text("consent-files-head", files_head.clone(), &t).child(files_head))
            .child(files)
            .when(!request.excluded.is_empty(), |d| {
                d.child(
                    modal_text(
                        "consent-excluded-head",
                        format!("Not sent: {}", request.excluded.len()),
                        &t,
                    )
                    .child(format!("Not sent: {}", request.excluded.len())),
                )
                .child(excluded)
            })
            .child(div().flex().children(show_preview))
            .children(preview)
            .child(modal_text("consent-nothing-sent", nothing_sent, &t).child(nothing_sent))
            .child(modal_actions().child(cancel_button(store)).child(analyse))
            .into_any_element()
    }

    /// "Claude analysis settings".
    pub(super) fn analysis_settings_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let settings = s.analysis.settings.clone().unwrap_or_default();
        let api_key = settings.backend == Backend::ApiKey;
        let backend = Seg::new("analysis-backend", "Backend").children(Backend::ALL.map(|b| {
            let store = Arc::clone(store);
            SegButton::new(
                SharedString::from(format!("backend-{}", b.as_str())),
                b.label(),
            )
            .on(settings.backend == b)
            .on_click(move |_, _, _| {
                store.set_analysis_setting(AnalysisSettingChange::Backend(b));
            })
        }));
        let backend_hint = settings.backend.hint();
        let cli = (!api_key).then(|| {
            let line = s.analysis.cli_status.describe();
            let checking = s.analysis.cli_status == CliStatus::Checking;
            let tone = if s.analysis.cli_status.ready() {
                t.muted
            } else {
                t.warn
            };
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(
                    modal_text("analysis-cli-status", line.clone(), &t)
                        .flex_1()
                        .text_color(tone)
                        .child(line),
                )
                .child({
                    let store = Arc::clone(store);
                    Button::new("analysis-cli-check", "Check")
                        .small()
                        .disabled(checking)
                        .title("Check the Claude Code CLI again (runs claude --version and claude auth status; nothing is sent)".to_owned())
                        .on_click(move |_, _, _| store.check_claude_code())
                })
        });
        let key_status = s.analysis.key_status.clone().unwrap_or_default();
        let available = matches!(key_status.backend, KeyBackend::Keychain(_));
        let status = key_status.describe();
        let view = cx.entity().downgrade();
        let key_field = self
            .forms
            .analysis
            .key
            .clone()
            .filter(|_| api_key)
            .map(|input| {
                div()
                    .id("analysis-key")
                    .role(Role::Group)
                    .aria_label("Anthropic API key")
                    .flex()
                    .flex_col()
                    .gap(space::PX6)
                    .child(field_label("API key", &t))
                    .child(field(&input, "API key", &t))
                    .child(
                        div()
                            .flex()
                            .gap(space::PX8)
                            .child({
                                let view = view.clone();
                                Button::new("analysis-key-save", "Save")
                                    .primary()
                                    .icon(IconName::Key)
                                    .disabled(!available)
                                    .title(if available {
                                        "Store the key in the keychain".to_owned()
                                    } else {
                                        "No keychain: set ANTHROPIC_API_KEY instead".to_owned()
                                    })
                                    .on_click(move |_, window, cx| {
                                        let _ =
                                            view.update(cx, |this, cx| this.save_key(window, cx));
                                    })
                            })
                            .child({
                                let view = view.clone();
                                let store = Arc::clone(store);
                                Button::new("analysis-key-clear", "Clear").on_click(
                                    move |_, window, cx| {
                                        store.clear_api_key();
                                        let _ = view.update(cx, |this, cx| {
                                            this.clear_key_field(window, cx);
                                        });
                                    },
                                )
                            }),
                    )
            });
        let unavailable = (api_key && !available && key_status.source != gitaverse_ui_model::analysis::KeySource::Demo).then(|| {
            modal_text(
                "analysis-key-unavailable",
                "Save is off: no keychain is available. Set ANTHROPIC_API_KEY before starting Gitaverse; the key is never stored in plain text.",
                &t,
            )
            .child("Save is off: no keychain is available. Set ANTHROPIC_API_KEY before starting Gitaverse; the key is never stored in plain text.")
        });
        let effort = Seg::new("analysis-effort", "Effort").children(Effort::ALL.map(|e| {
            let store = Arc::clone(store);
            SegButton::new(
                SharedString::from(format!("effort-{}", e.as_str())),
                e.label(),
            )
            .on(settings.effort == e)
            .on_click(move |_, _, _| {
                store.set_analysis_setting(AnalysisSettingChange::Effort(e));
            })
        }));
        let check =
            |id: &'static str, label: &'static str, on: bool, change: AnalysisSettingChange| {
                let store = Arc::clone(store);
                CheckBox::new(id, label, on)
                    .on_toggle(move |_, _| store.set_analysis_setting(change.clone()))
            };
        let offer = s.analysis.cache_offer.map(|n| {
            let text = format!("Analysis is off. Also delete {n} cached analyses?");
            div()
                .flex()
                .items_center()
                .gap(space::PX8)
                .child(modal_text("analysis-cache-offer", text.clone(), &t).child(text))
                .child({
                    let store = Arc::clone(store);
                    Button::new("analysis-cache-delete", "Delete")
                        .danger()
                        .small()
                        .on_click(move |_, _, _| store.answer_cache_offer(true))
                })
                .child({
                    let store = Arc::clone(store);
                    Button::new("analysis-cache-keep", "Keep")
                        .small()
                        .on_click(move |_, _, _| store.answer_cache_offer(false))
                })
        });
        let saved = s.analysis.key_saved.then(|| {
            modal_text("analysis-key-saved", "Key saved in the keychain.", &t)
                .child("Key saved in the keychain.")
        });
        let key_line = api_key.then(|| {
            modal_text("analysis-key-status", format!("Key: {status}"), &t)
                .child(format!("Key: {status}"))
        });
        modal_body(WIDTH)
            .child(modal_title(SETTINGS_TITLE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .child(div().text_size(font::UI).child("Backend"))
                    .child(backend),
            )
            .child(modal_text("analysis-backend-hint", backend_hint, &t).child(backend_hint))
            .children(cli)
            .children(key_line)
            .children(key_field)
            .children(saved)
            .children(unavailable)
            .children(
                self.forms
                    .analysis
                    .model
                    .clone()
                    .map(|m| labelled_field(&m, "Model", &t)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .child(div().text_size(font::UI).child("Effort"))
                    .child(effort),
            )
            .child(check(
                "analysis-always-confirm",
                "Always confirm before sending",
                settings.always_confirm,
                AnalysisSettingChange::AlwaysConfirm(!settings.always_confirm),
            ))
            .children(
                self.forms.analysis.threshold.clone().map(|m| {
                    labelled_field(&m, "Confirm when the estimate is above (dollars)", &t)
                }),
            )
            .child(check(
                "analysis-enabled-global",
                "Enable for all repositories",
                settings.enabled_global,
                AnalysisSettingChange::EnabledGlobal(!settings.enabled_global),
            ))
            .children(settings.enabled_repo.map(|on| {
                check(
                    "analysis-enabled-repo",
                    "Enable for this repository",
                    on,
                    AnalysisSettingChange::EnabledRepo(!on),
                )
            }))
            .children(offer)
            .child(
                modal_actions()
                    .child({
                        let store = Arc::clone(store);
                        Button::new("analysis-clear-cache", "Clear analysis cache")
                            .icon(IconName::Delete)
                            .on_click(move |_, _, _| store.clear_analysis_cache())
                    })
                    .child(div().flex_1())
                    .child({
                        let store = Arc::clone(store);
                        Button::new("analysis-settings-close", "Close")
                            .primary()
                            .on_click(move |_, _, _| store.close_modal())
                    }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_row_is_longer_than_n_and_the_rows_give_the_line_back() {
        let lines = [
            "{\"window\":\"W1\",\"path\":\"services/api/src/routes/checkout.ts\",\"start\":1}",
            "12 const intent = await stripe.paymentIntents.create({ amount, currency: 'eur' });",
            "short",
            "exactly10!",
            "tab\there and wide 漢字漢字 and é accents",
        ];
        for n in [1, 3, 10, 17, 80] {
            for line in lines {
                let rows = wrap_line(line, n);
                assert_ne!(rows.len(), 0);
                assert_eq!(rows.concat(), line, "n {n}");
                for row in &rows {
                    let width: usize = row.chars().map(columns).sum();
                    assert!(
                        width <= n || row.chars().count() == 1,
                        "{row:?} is {width} columns at n {n}"
                    );
                    assert_ne!(*row, "", "no empty row inside a line");
                }
            }
        }
        assert_eq!(wrap_line("exactly10!", 10), ["exactly10!"]);
        assert_eq!(wrap_line("exactly10!", 4), ["exac", "tly1", "0!"]);
    }

    #[test]
    fn empty_lines_are_kept_and_the_rows_give_the_prompt_back() {
        assert_eq!(wrap_line("", 10), [""]);
        let prompt = "first line\n\nthird line, longer than ten\n";
        let rows = preview_rows(prompt, 10);
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_ref()).collect();
        assert_eq!(
            texts,
            ["first line", "", "third line", ", longer t", "han ten"]
        );
        let continued: Vec<bool> = rows.iter().map(|r| r.continued).collect();
        assert_eq!(continued, [false, false, false, true, true]);
        // Joined back, a line's rows (and the lines with their ends) are the prompt.
        let mut back = String::new();
        for r in &rows {
            if !r.continued && !back.is_empty() {
                back.push('\n');
            }
            back.push_str(&r.text);
        }
        back.push('\n');
        assert_eq!(back, prompt);
    }
}
