//! "Analyse with Claude" dialogs (Rust addition, ADR-0007).
//!
//! - **"Send this change to Claude?"** (consent): how it is sent (the Claude Code CLI with the
//!   user's login and its spending cap, or the API key), the model, effort, file count, bytes,
//!   estimated input tokens, the output range (thinking included) and the cost range, all
//!   labelled "estimate"; why consent is asked again; the files that go (a virtual list of check
//!   boxes) and those that do not, with the reason and, for a content rule, the rule and line
//!   (never the text); final exclusions are disabled with an explanation. "Preview exact prompt"
//!   shows the prepared prompt read-only (local). Nothing is sent until Analyse.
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
    AnalysisPlan, AnalysisSettingChange, Backend, CliStatus, Effort, KeyBackend, thousands,
};
use gitaverse_ui_model::{AnalysisStatus, AppState, AppStore};
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, Seg, SegButton, field, labelled};
use gitaverse_ui_theme::{IconName, fonts, theme};
use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled, Window,
    div, prelude::FluentBuilder as _, px, size,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::v_virtual_list;

use super::Modals;
use super::dialogs::{cancel_button, modal_body};
use crate::widgets::{CheckBox, modal_actions, modal_text, modal_title};

/// The consent dialog's title, also its accessible name.
pub const CONSENT_TITLE: &str = "Send this change to Claude?";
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

/// The analysis dialogs' own fields while one is open.
#[derive(Default)]
pub(super) struct AnalysisForm {
    /// The masked API key field (the draft lives only here).
    pub(super) key: Option<Entity<InputState>>,
    pub(super) model: Option<Entity<InputState>>,
    pub(super) threshold: Option<Entity<InputState>>,
    /// The preview's lines, split once per preview.
    preview: Option<(Arc<str>, Rc<Vec<SharedString>>)>,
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
    #[expect(clippy::cast_precision_loss, reason = "a display size")]
    let f = n as f64;
    if n < 1024 {
        format!("{n} bytes")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", f / 1024.0)
    } else {
        format!("{:.1} MiB", f / (1024.0 * 1024.0))
    }
}

/// The facts the consent dialog lists before anything is sent.
pub fn consent_facts(p: &AnalysisPlan) -> Vec<(&'static str, String)> {
    vec![
        ("Sent with", p.backend_text()),
        ("Model", p.model.to_string()),
        ("Effort", p.effort.label().to_owned()),
        (
            "Files sent",
            format!(
                "{} ({} of hunks, never whole files)",
                p.included.len(),
                bytes_text(p.bytes)
            ),
        ),
        (
            "Input tokens",
            format!("about {} (estimate)", thousands(p.est_input_tokens)),
        ),
        (
            "Output tokens",
            format!(
                "{} to {}, thinking included (estimate)",
                thousands(p.est_output_tokens.0),
                thousands(p.est_output_tokens.1)
            ),
        ),
        ("Cost", p.cost_text()),
    ]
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

    fn preview_lines(&mut self, text: &Arc<str>) -> Rc<Vec<SharedString>> {
        if let Some((t, lines)) = &self.forms.analysis.preview
            && Arc::ptr_eq(t, text)
        {
            return Rc::clone(lines);
        }
        let lines: Rc<Vec<SharedString>> = Rc::new(
            text.lines()
                .map(|l| SharedString::from(l.to_owned()))
                .collect(),
        );
        self.forms.analysis.preview = Some((Arc::clone(text), Rc::clone(&lines)));
        lines
    }

    fn render_files(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let store = Arc::clone(self.store.read(cx).store());
        let s = store.state();
        let AnalysisStatus::Consent(plan) = &s.analysis.status else {
            return Vec::new();
        };
        range
            .filter_map(|i| {
                let f = plan.included.get(i)?;
                let label = format!(
                    "{} · {} · about {} tokens",
                    f.path,
                    f.layer,
                    thousands(f.est_tokens)
                );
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
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Vec<AnyElement> {
        let t = *theme(cx);
        let Some((_, lines)) = &self.forms.analysis.preview else {
            return Vec::new();
        };
        let lines = Rc::clone(lines);
        range
            .filter_map(|i| {
                Some(
                    div()
                        .h(PREVIEW_ROW)
                        .whitespace_nowrap()
                        .text_color(t.text)
                        .child(lines.get(i)?.clone())
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// "Send this change to Claude?".
    pub(super) fn consent_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let t = *theme(cx);
        let AnalysisStatus::Consent(plan) = &s.analysis.status else {
            return modal_body(WIDTH)
                .child(modal_title(CONSENT_TITLE))
                .child(
                    modal_text("consent-wait", "Preparing what will be sent…", &t)
                        .child("Preparing what will be sent…"),
                )
                .child(modal_actions().child(cancel_button(store)))
                .into_any_element();
        };
        let again = plan.consent.again_text().map(|text| {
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
                .children(consent_facts(plan).into_iter().map(|(k, v)| {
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
        let n = plan.included.len();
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
        let excluded =
            div()
                .flex()
                .flex_col()
                .gap(space::PX4)
                .children(plan.excluded.iter().enumerate().map(|(i, x)| {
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
                }));
        let preview: Option<Div> = s.analysis.preview.clone().map(|text| {
            let lines = self.preview_lines(&text);
            let count = lines.len();
            let sizes = Rc::new(vec![size(WIDTH, PREVIEW_ROW); count]);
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
        let show_preview = s.analysis.preview.is_none().then(|| {
            let store = Arc::clone(store);
            Button::new("consent-preview-open", "Preview exact prompt")
                .small()
                .icon(IconName::Description)
                .on_click(move |_, _, _| store.preview_prompt())
        });
        let analyse = {
            let store = Arc::clone(store);
            Button::new("consent-analyse", "Analyse")
                .primary()
                .medium()
                .disabled(plan.included.is_empty())
                .on_click(move |_, _, _| store.confirm_consent())
        };
        modal_body(WIDTH)
            .child(modal_title(CONSENT_TITLE))
            .children(again)
            .child(facts)
            .child(
                modal_text("consent-files-head", format!("Sent: {n} files (uncheck to leave one out)"), &t)
                    .child(format!("Sent: {n} files (uncheck to leave one out)")),
            )
            .child(files)
            .when(!plan.excluded.is_empty(), |d| {
                d.child(
                    modal_text("consent-excluded-head", format!("Not sent: {}", plan.excluded.len()), &t)
                        .child(format!("Not sent: {}", plan.excluded.len())),
                )
                .child(excluded)
            })
            .child(div().flex().children(show_preview))
            .children(preview)
            .child(
                modal_text(
                    "consent-nothing-sent",
                    "Nothing is sent until you press Analyse. Cancelling after that may still be charged.",
                    &t,
                )
                .child("Nothing is sent until you press Analyse. Cancelling after that may still be charged."),
            )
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
