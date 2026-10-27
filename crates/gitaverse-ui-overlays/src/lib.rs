//! Gitaverse UI: the command palette, menus, screens, toasts and dialogs.
//!
//! Port of the React components below (rust-port-plan.md §2, wave 6). The views render from
//! `gitaverse_ui_model::AppState` through `gitaverse_ui_theme::StoreHandle`, call the store's
//! actions, and take every colour, font and metric from `gitaverse_ui_theme`
//! (rust-coding-standards.md §15); the few sizes the TSX set inline are in [`metrics`].
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `src/components/overlays/CommandPalette.tsx` | [`CommandPalette`] (combo box and list box), [`command_palette::palette_rows`] |
//! | `src/components/overlays/Menus.tsx` | [`ContextMenu`] (commit and branch menus, demo and real) and [`DropMenu`]; the entries as data in [`menus`] |
//! | `src/components/overlays/Screens.tsx` | [`LoadingScreen`] and [`StartScreen`] (recent and favourite repositories, open folder, clone, the demo) |
//! | `src/components/overlays/Toasts.tsx` | [`Toasts`] (status and alert roles; Undo, fix actions, errors that stay) |
//! | `src/components/modals/Modals.tsx` | [`Modals`]: confirm, interactive rebase, force push, credential, push upstream, reset, checkout, branch, shortcuts, clone and create-PR dialogs |
//! | `src/App.tsx` (the overlay part of the window) | [`Overlays`] |
//!
//! **Placement.** Render [`Overlays`] as the last child of the window's root element, which is
//! relative and fills the window; the screens cover the window below the title bar, menus,
//! the palette and dialogs float above everything (GPUI `deferred`), toasts sit in the
//! bottom-right corner. The pull options menu is not an overlay: `gitaverse-ui-panels`' toolbar
//! draws it under its Pull split button.
//!
//! **Keyboard.** While an overlay holds focus it passes key presses to the window's keyboard map
//! (`gitaverse_ui_model::handle_key`, [`keys`]) and stops the ones it handled, so the window's
//! own handler in `gitaverse-desktop` sees each key once. Dialogs keep Tab inside themselves;
//! menus move with the arrow keys; every overlay gives focus back when it closes ([`focus`]).
//!
//! **Closing menus on a click elsewhere** is the window's job for the pull menu (TS `App`
//! `onClick={store.closeMenus}`; the toolbar button that toggles it is outside the menu); the
//! context and drop menus also close themselves on a press outside them.

pub mod command_palette;
pub mod focus;
pub mod keys;
pub mod menus;
pub mod metrics;
pub mod modals;
mod overlays;
pub mod screens;
pub mod toasts;
pub mod widgets;

pub use crate::command_palette::CommandPalette;
pub use crate::menus::{ContextMenu, DropMenu};
pub use crate::modals::{Dialog, Modals, dialog_title};
pub use crate::overlays::Overlays;
pub use crate::screens::{LoadingScreen, StartScreen};
pub use crate::toasts::Toasts;
