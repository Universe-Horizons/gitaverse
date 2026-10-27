//! The credential prompt (TS `CredentialDialog`): git asks for a user name, a password or
//! token, a key passphrase, or whether to trust a host key.
//!
//! The fields are the dialog's own (TS component state); the password stays in its masked
//! field until the answer is sent, and is never logged (rust-coding-standards.md §7).

use std::sync::Arc;

use gitaverse_ui_model::{
    AppState, AppStore, CredentialAnswer, CredentialKind, CredentialPrompt, Remember,
};
use gitaverse_ui_theme::metrics::{font, icon, space};
use gitaverse_ui_theme::widgets::{Button, field};
use gitaverse_ui_theme::{Icon, IconName, theme};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement, Styled, Window, div,
};
use gpui_component::input::{InputEvent, InputState};

use super::Modals;
use super::dialogs::modal_body;
use crate::metrics::dialog;
use crate::widgets::{CheckBox, modal_actions, modal_text, modal_title};

/// Which fields a prompt asks for (TS `askUser`, `askSecret`, `hostKey`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialFields {
    /// A host-key confirmation: no fields, Trust or Reject.
    pub host_key: bool,
    /// Ask for the user name (a user-name prompt, or a password prompt without a known user).
    pub ask_user: bool,
    /// Ask for a secret (password, passphrase or anything else).
    pub ask_secret: bool,
}

/// The fields of `p` (TS `CredentialDialog`).
pub fn credential_fields(p: &CredentialPrompt) -> CredentialFields {
    let known_user = p.username.as_deref().is_some_and(|u| !u.is_empty());
    CredentialFields {
        host_key: p.kind == CredentialKind::HostKey,
        ask_user: p.kind == CredentialKind::Username
            || (p.kind == CredentialKind::Password && !known_user),
        ask_secret: matches!(
            p.kind,
            CredentialKind::Password | CredentialKind::Passphrase | CredentialKind::Other
        ),
    }
}

/// The answer the dialog sends on Continue (TS `submit`): a host key is accepted; otherwise the
/// user name when asked for or filled in, the secret when asked for, and how long to remember
/// it.
pub fn credential_answer(
    p: &CredentialPrompt,
    username: &str,
    secret: &str,
    remember: bool,
) -> CredentialAnswer {
    let f = credential_fields(p);
    if f.host_key {
        return CredentialAnswer::HostKey { accept: true };
    }
    CredentialAnswer::Credentials {
        username: (f.ask_user || !username.is_empty()).then(|| username.to_owned()),
        password: f.ask_secret.then(|| secret.to_owned()),
        remember: Some(if remember {
            Remember::Session
        } else {
            Remember::Never
        }),
    }
}

/// The dialog's own state while it is open.
pub(super) struct CredentialForm {
    pub(super) username: Option<Entity<InputState>>,
    pub(super) secret: Option<Entity<InputState>>,
    pub(super) remember: bool,
    _subscriptions: Vec<gpui::Subscription>,
}

impl CredentialForm {
    /// The fields for `p`: the user name starts as the known one (TS `useState(p.username)`).
    pub(super) fn new(
        p: &CredentialPrompt,
        window: &mut Window,
        cx: &mut Context<'_, Modals>,
    ) -> Self {
        let f = credential_fields(p);
        let username = f.ask_user.then(|| {
            let known = p.username.clone().unwrap_or_default();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("User name")
                    .default_value(known)
            })
        });
        let secret_label = secret_label(p.kind);
        let secret = f.ask_secret.then(|| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(secret_label)
                    .masked(true)
            })
        });
        // Enter in a field submits the form (TS `<form onSubmit>`).
        let mut subscriptions = Vec::new();
        for input in username.iter().chain(secret.iter()) {
            let subscription = cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    let store = Arc::clone(this.store.read(cx).store());
                    this.submit_credential(&store, cx);
                }
            });
            subscriptions.push(subscription);
        }
        Self {
            username,
            secret,
            remember: false,
            _subscriptions: subscriptions,
        }
    }
}

/// The secret field's name: `Passphrase` for a key passphrase, else `Password or token`.
fn secret_label(kind: CredentialKind) -> &'static str {
    if kind == CredentialKind::Passphrase {
        "Passphrase"
    } else {
        "Password or token"
    }
}

impl Modals {
    /// Sends the answer of the open prompt (TS `submit`).
    fn submit_credential(&self, store: &Arc<AppStore>, cx: &gpui::App) {
        let s = store.state();
        let (Some(p), Some(form)) = (&s.credential, &self.forms.credential) else {
            return;
        };
        let read = |input: &Option<Entity<InputState>>| {
            input
                .as_ref()
                .map(|i| i.read(cx).value().to_string())
                .unwrap_or_default()
        };
        let answer =
            credential_answer(p, &read(&form.username), &read(&form.secret), form.remember);
        // Only the kind of prompt is logged, never what was typed.
        tracing::debug!(kind = ?p.kind, remember = form.remember, "ui.credential.answered");
        store.spawn(store.respond_credential(answer));
    }

    /// TS `CredentialDialog`.
    pub(super) fn credential_dialog(
        &mut self,
        s: &AppState,
        store: &Arc<AppStore>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Some(p) = &s.credential else {
            return div().into_any_element();
        };
        let t = *theme(cx);
        let f = credential_fields(p);
        let title = if f.host_key {
            "Trust this host?".to_owned()
        } else {
            match p.host.as_deref() {
                Some(host) if !host.is_empty() => format!("Sign in to {host}"),
                _ => "Sign in".to_owned(),
            }
        };
        let view = cx.entity().downgrade();
        let Some(form) = &self.forms.credential else {
            return div().into_any_element();
        };
        let username = form
            .username
            .clone()
            .map(|input| field(&input, "User name", &t));
        let secret = form
            .secret
            .clone()
            .map(|input| field(&input, secret_label(p.kind), &t));
        let remember = form.remember;
        let toggle = view.clone();
        let check = (!f.host_key).then(|| {
            CheckBox::new(
                "credential-remember",
                "Remember until Gitaverse closes",
                remember,
            )
            .muted()
            .on_toggle(move |_, cx| {
                toggle
                    .update(cx, |this, cx| {
                        if let Some(form) = &mut this.forms.credential {
                            form.remember = !form.remember;
                        }
                        cx.notify();
                    })
                    .ok();
            })
        });
        let cancel = Arc::clone(store);
        let host_key = f.host_key;
        let submit = Arc::clone(store);
        let submit_view = view;
        modal_body(dialog::CREDENTIAL)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX8)
                    .child(
                        Icon::new(if host_key {
                            IconName::Fingerprint
                        } else {
                            IconName::Key
                        })
                        .size(icon::DIALOG)
                        .color(t.accent),
                    )
                    .child(modal_title(title)),
            )
            .child(modal_text("credential-prompt", p.prompt.clone(), &t).child(p.prompt.clone()))
            .children(username)
            .children(secret)
            .children(check.map(|c| div().text_size(font::UI).child(c)))
            .child(
                modal_actions()
                    .child(
                        Button::new(
                            "credential-cancel",
                            if host_key { "Reject" } else { "Cancel" },
                        )
                        .medium()
                        .ghost()
                        .on_click(move |_, _, _| {
                            let answer = if host_key {
                                CredentialAnswer::HostKey { accept: false }
                            } else {
                                CredentialAnswer::Decline
                            };
                            cancel.spawn(cancel.respond_credential(answer));
                        }),
                    )
                    .child(
                        Button::new(
                            "credential-submit",
                            if host_key {
                                "Trust and continue"
                            } else {
                                "Continue"
                            },
                        )
                        .medium()
                        .primary()
                        .on_click(move |_, _, cx| {
                            submit_view
                                .update(cx, |this, cx| this.submit_credential(&submit, cx))
                                .ok();
                        }),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(kind: CredentialKind, username: Option<&str>) -> CredentialPrompt {
        CredentialPrompt {
            request_id: "q1".to_owned(),
            kind,
            prompt: "Password for https://ana@git.example.com".to_owned(),
            host: Some("git.example.com".to_owned()),
            username: username.map(str::to_owned),
        }
    }

    #[test]
    fn a_password_prompt_without_a_user_asks_for_both() {
        let p = prompt(CredentialKind::Password, None);
        assert_eq!(
            credential_fields(&p),
            CredentialFields {
                host_key: false,
                ask_user: true,
                ask_secret: true
            }
        );
        assert_eq!(
            credential_answer(&p, "ana", "tok", false),
            CredentialAnswer::Credentials {
                username: Some("ana".to_owned()),
                password: Some("tok".to_owned()),
                remember: Some(Remember::Never),
            }
        );
    }

    #[test]
    fn a_known_user_is_sent_back_and_remember_lasts_the_session() {
        let p = prompt(CredentialKind::Password, Some("ana"));
        assert!(!credential_fields(&p).ask_user);
        // The field is not shown, so its value is empty: no user name is sent.
        assert_eq!(
            credential_answer(&p, "", "tok", true),
            CredentialAnswer::Credentials {
                username: None,
                password: Some("tok".to_owned()),
                remember: Some(Remember::Session),
            }
        );
    }

    #[test]
    fn user_name_passphrase_and_other_prompts() {
        let user = prompt(CredentialKind::Username, None);
        assert_eq!(
            credential_fields(&user),
            CredentialFields {
                host_key: false,
                ask_user: true,
                ask_secret: false
            }
        );
        assert_eq!(
            credential_answer(&user, "", "", false),
            CredentialAnswer::Credentials {
                username: Some(String::new()),
                password: None,
                remember: Some(Remember::Never),
            }
        );
        let pass = prompt(CredentialKind::Passphrase, None);
        assert!(credential_fields(&pass).ask_secret && !credential_fields(&pass).ask_user);
        assert_eq!(secret_label(CredentialKind::Passphrase), "Passphrase");
        assert_eq!(secret_label(CredentialKind::Other), "Password or token");
        assert!(credential_fields(&prompt(CredentialKind::Other, None)).ask_secret);
    }

    #[test]
    fn a_host_key_is_trusted_or_rejected() {
        let p = prompt(CredentialKind::HostKey, None);
        let f = credential_fields(&p);
        assert!(f.host_key && !f.ask_user && !f.ask_secret);
        assert_eq!(
            credential_answer(&p, "x", "y", true),
            CredentialAnswer::HostKey { accept: true }
        );
    }
}
