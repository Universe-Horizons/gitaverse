//! Every window-level overlay in the TS order of `App.tsx`: the loading and start screens, the
//! context and drop menus, the palette, the dialogs and the toasts.

use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div,
};

use crate::command_palette::CommandPalette;
use crate::menus::{ContextMenu, DropMenu};
use crate::modals::Modals;
use crate::screens::{LoadingScreen, StartScreen};
use crate::toasts::Toasts;

/// The overlays of one window, each its own view over the store. `gitaverse-desktop` renders
/// it as the last child of the window's root (relative, full window): it takes no room and
/// lets the pointer through where nothing shows. The pull options menu is not here: the
/// toolbar of `gitaverse-ui-panels` draws it under its Pull button.
pub struct Overlays {
    loading: Entity<LoadingScreen>,
    start: Entity<StartScreen>,
    context_menu: Entity<ContextMenu>,
    drop_menu: Entity<DropMenu>,
    palette: Entity<CommandPalette>,
    modals: Entity<Modals>,
    toasts: Entity<Toasts>,
}

impl Overlays {
    /// The overlays over the store.
    pub fn new(
        store: &Entity<StoreHandle>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self {
            loading: cx.new(|cx| LoadingScreen::new(store.clone(), cx)),
            start: cx.new(|cx| StartScreen::new(store.clone(), window, cx)),
            context_menu: cx.new(|cx| ContextMenu::new(store.clone(), cx)),
            drop_menu: cx.new(|cx| DropMenu::new(store.clone(), cx)),
            palette: cx.new(|cx| CommandPalette::new(store.clone(), window, cx)),
            modals: cx.new(|cx| Modals::new(store.clone(), cx)),
            toasts: cx.new(|cx| Toasts::new(store.clone(), cx)),
        }
    }

    /// The start screen.
    pub fn start_screen(&self) -> &Entity<StartScreen> {
        &self.start
    }

    /// The command palette.
    pub fn palette(&self) -> &Entity<CommandPalette> {
        &self.palette
    }

    /// The right-click menu.
    pub fn context_menu(&self) -> &Entity<ContextMenu> {
        &self.context_menu
    }

    /// The modal layer.
    pub fn modals(&self) -> &Entity<Modals> {
        &self.modals
    }
}

impl Render for Overlays {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(self.loading.clone())
            .child(self.start.clone())
            .child(self.context_menu.clone())
            .child(self.drop_menu.clone())
            .child(self.palette.clone())
            .child(self.modals.clone())
            .child(self.toasts.clone())
    }
}
