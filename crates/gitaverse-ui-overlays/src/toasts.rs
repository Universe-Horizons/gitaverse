//! Bottom-right notifications (TS `components/overlays/Toasts.tsx`). Errors stay until closed
//! and may offer fixes; most actions offer Undo.
//!
//! The cards are the theme's [`ToastCard`]s in a [`ToastStack`]; an error toast has the alert
//! role, the others the status role, so screen readers announce them (TS `aria-live="polite"`).
//! Render the view inside the window's root, which is relative and fills the window.

use std::sync::Arc;

use gitaverse_ui_model::ToastKind;
use gitaverse_ui_theme::widgets::{ToastCard, ToastKindStyle, ToastStack};
use gitaverse_ui_theme::{IconName, StoreHandle};
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, Render, Window, div};

/// The toast stack over the store's `toasts`.
pub struct Toasts {
    store: Entity<StoreHandle>,
}

impl Toasts {
    /// The view over the store.
    pub fn new(store: Entity<StoreHandle>, cx: &mut Context<'_, Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store }
    }
}

impl Render for Toasts {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let s = self.store.read(cx).state();
        if s.toasts.is_empty() {
            return div().into_any_element();
        }
        let store = Arc::clone(self.store.read(cx).store());
        let cards: Vec<AnyElement> = s
            .toasts
            .iter()
            .map(|t| {
                let error = t.kind == Some(ToastKind::Error);
                let mut card = ToastCard::new(t.id.clone(), t.msg.clone())
                    .kind(if error {
                        ToastKindStyle::Error
                    } else {
                        ToastKindStyle::Info
                    })
                    .icon(t.icon.as_deref().and_then(IconName::from_name));
                if let Some(fix) = &t.fix {
                    card = card.fix(fix.clone());
                }
                if t.undo {
                    let store = Arc::clone(&store);
                    let id = t.id.clone();
                    card = card.on_undo(move |_, _, cx| {
                        cx.stop_propagation();
                        store.dismiss_toast(&id);
                        store.undo();
                    });
                }
                for action in &t.actions {
                    let store = Arc::clone(&store);
                    let id = t.id.clone();
                    let run = action.run.clone();
                    card = card.action(action.label.clone(), move |_, _, cx| {
                        cx.stop_propagation();
                        store.dismiss_toast(&id);
                        run.run();
                    });
                }
                let store = Arc::clone(&store);
                let id = t.id.clone();
                card.on_dismiss(move |_, _, cx| {
                    cx.stop_propagation();
                    store.dismiss_toast(&id);
                })
                .into_any_element()
            })
            .collect();
        ToastStack::new().children(cards).into_any_element()
    }
}
