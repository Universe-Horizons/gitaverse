//! The drawing's pages, kept like a notebook: the page bar under the canvas, the page turn
//! and the page overview.
//!
//! - **Page bar**: "Page 3 / 12" (a tap types a page number to go to), the previous and next
//!   arrows (Page Up, Page Down; Home and End go to the first and last page), "Add page" and
//!   the button that opens the overview. Its targets are large enough for a pen.
//! - **Page turn**: going to the next or previous page slides the old page aside over the new
//!   one (forward to the left, backward to the right) for [`PAGE_TURN`]; a jump farther away
//!   (the overview, the page number, Home, End) fades it out for [`PAGE_FADE`]. The overlay
//!   is a picture of the last frame of the old page with no hitbox: the canvas under it shows
//!   the new page at once and takes the pen, so nothing waits for the animation. It is off
//!   when the View menu's "Page-turn animation" is off or GPUI asks for reduced motion.
//! - **Page overview** (the bar's button, Ctrl+Shift+P): a grid of page cards over the canvas
//!   with every page operation as a button (pen-only use): open (a tap), add, rename (a
//!   double tap or the pencil), duplicate, move earlier or later (or drag a card onto
//!   another) and delete (confirmed; Ctrl+Z brings it back).
//! - **Page spread** (`view::spread`): the pages before and after the current one, drawn
//!   beside it in the canvas pane, smaller, dimmed and blurred; a tap turns to one (the page
//!   turn above plays), and a + card after the last page adds one.
//!
//! The current page's thumbnail is drawn from the layer cache when the overview opens and,
//! while it is open, a moment after the last edit (with the overview closed nothing shows it);
//! the other pages' are drawn without it on GPUI's background executor, again whenever a
//! page's revision moves on ([`crate::editor::Editor::page_revision`]). The page spread's
//! blurred pictures are made from these thumbnails.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "thumbnail sizes are small positive values"
)]

use std::sync::Arc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, AppContext as _, ClickEvent, Context, ElementId,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render, RenderImage, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div,
    ease_in_out, img, px, relative,
};

use gitaverse_ui_theme::metrics::{font, icon, radius, space};
use gitaverse_ui_theme::widgets::{
    Button, FocusRing as _, IconButton, eyebrow, field, scroll_area, tooltip,
};
use gitaverse_ui_theme::{Icon, IconName, Theme, theme};

use super::canvas::straight_image;
use super::{DeleteTarget, ImaginationView, Mode, RenameTarget};
use crate::keys::Command;
use crate::model::PageId;

/// A page card's thumbnail box in the overview.
const THUMB_BOX: (f32, f32) = (160.0, 120.0);
/// The current page's thumbnail waits this long after the last edit.
pub(super) const PAGE_THUMB_DELAY: Duration = Duration::from_millis(500);
/// The page bar's height.
pub(super) const PAGE_BAR_HEIGHT: f32 = 48.0;
/// The side of a page bar button: a target a pen hits easily.
const BAR_BUTTON: f32 = 36.0;
/// The side of a page card's buttons: five fit the card's width, each a pen target.
const CARD_BUTTON: f32 = 32.0;
/// How long turning to the next or previous page takes.
pub const PAGE_TURN: Duration = Duration::from_millis(200);
/// How long the fade of a far jump takes.
pub const PAGE_FADE: Duration = Duration::from_millis(140);

/// The pixel size of a thumbnail of a `width` × `height` canvas: it fits the card's box at
/// 2× (sharp on a high-density screen).
pub(crate) fn thumb_size(width: u32, height: u32) -> (u32, u32) {
    let (bw, bh) = (THUMB_BOX.0 * 2.0, THUMB_BOX.1 * 2.0);
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (bw / w).min(bh / h);
    (
        (w * scale).round().max(1.0) as u32,
        (h * scale).round().max(1.0) as u32,
    )
}

/// How the old page leaves when the page changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnKind {
    /// To the next page: the old page slides away to the left.
    Forward,
    /// To the previous page: the old page slides away to the right.
    Backward,
    /// A jump farther away: the old page fades out.
    Fade,
}

impl TurnKind {
    /// The turn from page `from` to page `to`; `far` (a jump from the overview, the page
    /// number, Home or End) always fades.
    pub fn between(from: usize, to: usize, far: bool) -> Self {
        if far || from.abs_diff(to) != 1 {
            Self::Fade
        } else if to > from {
            Self::Forward
        } else {
            Self::Backward
        }
    }

    /// How long it takes.
    pub fn duration(self) -> Duration {
        match self {
            Self::Forward | Self::Backward => PAGE_TURN,
            Self::Fade => PAGE_FADE,
        }
    }
}

/// The page turn playing: the old page's last frame and how it leaves.
pub(crate) struct PageTurn {
    /// The last frame of the old page.
    pub(crate) image: Arc<RenderImage>,
    /// How it leaves.
    pub(crate) kind: TurnKind,
    /// The turn's number (its animation's element id).
    pub(crate) id: u64,
}

/// The page index a typed page number means (`"3"` is index 2), `None` when it is not a page
/// of a notebook of `count` pages.
pub(crate) fn parse_page_number(text: &str, count: usize) -> Option<usize> {
    let n: usize = text.trim().parse().ok()?;
    (1..=count).contains(&n).then(|| n - 1)
}

/// A page card being dragged in the overview (onto another card: the page moves there).
#[derive(Debug, Clone, Copy)]
struct PageDrag {
    from: usize,
}

/// What follows the pen while a page card is dragged.
struct PageDragPreview(SharedString);

impl Render for PageDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px(space::PX8)
            .py(space::PX4)
            .rounded(radius::FIELD)
            .border_1()
            .border_color(t.accent)
            .bg(t.raised)
            .text_color(t.text)
            .text_size(font::UI)
            .child(self.0.clone())
    }
}

impl ImaginationView {
    /// Draws the page thumbnails that are out of date: the current page from the layer cache
    /// a moment after the last edit, the others in the background.
    pub(crate) fn sync_page_thumbs(&mut self, cx: &mut Context<'_, Self>) {
        let mut retired = Vec::new();
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &pane.editor;
        // Forget the pages that are gone.
        let ids: Vec<PageId> = e.notebook().pages.iter().map(|p| p.id).collect();
        pane.page_thumbs.retain(|id, (_, image)| {
            let keep = ids.contains(id);
            if !keep {
                retired.push(image.clone());
            }
            keep
        });
        let current = e.page();
        let stale: Vec<(PageId, u64, crate::model::Drawing)> = e
            .notebook()
            .pages
            .iter()
            .enumerate()
            .filter(|&(i, p)| {
                i != current
                    && pane
                        .page_thumbs
                        .get(&p.id)
                        .is_none_or(|(rev, _)| *rev != e.page_revision(i))
            })
            .map(|(i, p)| (p.id, e.page_revision(i), p.drawing.clone()))
            .collect();
        let current_stale = e.notebook().page(current).is_some_and(|p| {
            pane.page_thumbs
                .get(&p.id)
                .is_none_or(|(rev, _)| *rev != e.page_revision(current))
        });
        // At once for a page never drawn; else, while the overview shows the card, after the
        // edits settle. With the overview closed nothing shows the current page's card (the
        // spread shows only the other pages), so it is not drawn after every edit (4 to 10 ms
        // on the foreground): the overview opening draws it ([`Self::draw_current_thumb_if_stale`]),
        // and a page turn leaves it stale, to be drawn with the other pages below.
        let first = e
            .notebook()
            .page(current)
            .is_none_or(|p| !pane.page_thumbs.contains_key(&p.id));
        if current_stale && (first || pane.overview) {
            pane.page_thumb_timer = Some(cx.spawn(async move |this, cx| {
                if !first {
                    cx.background_executor().timer(PAGE_THUMB_DELAY).await;
                }
                this.update(cx, Self::draw_current_thumb).ok();
            }));
        } else if current_stale {
            pane.page_thumb_timer = None;
        }
        if !stale.is_empty() {
            pane.page_thumb_task = Some(cx.spawn(async move |this, cx| {
                for (id, rev, drawing) in stale {
                    let image = cx
                        .background_spawn(async move {
                            let (w, h) = thumb_size(drawing.width, drawing.height);
                            let pixmap = crate::export::thumbnail(&drawing, w.max(h))?;
                            straight_image(&pixmap)
                        })
                        .await;
                    let Some(image) = image else { continue };
                    let alive = this.update(cx, |view, cx| {
                        let mut old = None;
                        if let Some(p) = view.pane_mut() {
                            old = p.page_thumbs.insert(id, (rev, image));
                        }
                        view.retired.extend(old.map(|(_, i)| i));
                        // The spread's blurred picture follows the new thumbnail.
                        view.sync_page_blurs(cx);
                        cx.notify();
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            }));
        }
        self.retired.extend(retired);
        // The layers panel's thumbnails follow the same edits.
        self.sync_layer_thumbs(cx);
        // So do the page spread's blurred pictures.
        self.sync_page_blurs(cx);
    }

    /// Whether page `index`'s thumbnail is drawn and shows the page's last edit.
    pub fn page_thumbnail_is_current(&self, index: usize) -> bool {
        let Mode::Editor(pane) = &self.mode else {
            return false;
        };
        let e = &pane.editor;
        e.notebook().page(index).is_some_and(|p| {
            pane.page_thumbs
                .get(&p.id)
                .is_some_and(|(rev, _)| *rev == e.page_revision(index))
        })
    }

    /// Draws the current page's thumbnail at once when it is older than the page's last edit
    /// (the page overview opening right after a stroke), unless a stroke is being drawn.
    pub(super) fn draw_current_thumb_if_stale(&mut self, cx: &mut Context<'_, Self>) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &pane.editor;
        let index = e.page();
        let stale = e.notebook().page(index).is_some_and(|p| {
            pane.page_thumbs
                .get(&p.id)
                .is_none_or(|(rev, _)| *rev != e.page_revision(index))
        });
        if stale && !e.is_drawing() {
            self.draw_current_thumb(cx);
        }
    }

    /// Draws the current page's thumbnail from the layer cache.
    fn draw_current_thumb(&mut self, cx: &mut Context<'_, Self>) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        pane.page_thumb_timer = None;
        let e = &mut pane.editor;
        if e.is_drawing() {
            // Not while a stroke is being drawn: after the next edit.
            return;
        }
        e.ensure_cache();
        let index = e.page();
        let Some(id) = e.notebook().page(index).map(|p| p.id) else {
            return;
        };
        let rev = e.page_revision(index);
        let d = e.drawing();
        let (w, h) = thumb_size(d.width, d.height);
        let Some(image) = e
            .cache()
            .flatten_scaled(d, w, h)
            .and_then(|p| straight_image(&p))
        else {
            return;
        };
        let old = pane.page_thumbs.insert(id, (rev, image));
        self.retired.extend(old.map(|(_, i)| i));
        cx.notify();
    }
}

/// A page card's button: a [`CARD_BUTTON`] square, so a pen tap does not hit its neighbour.
struct CardButton {
    id: String,
    glyph: IconName,
    label: &'static str,
    enabled: bool,
    danger: bool,
}

impl CardButton {
    /// A destructive button (red under the pointer).
    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    fn on_click(
        self,
        handler: impl Fn(
            &mut ImaginationView,
            &ClickEvent,
            &mut Window,
            &mut Context<'_, ImaginationView>,
        ) + 'static,
        t: &Theme,
        cx: &mut Context<'_, ImaginationView>,
    ) -> AnyElement {
        let Self {
            id,
            glyph,
            label,
            enabled,
            danger,
        } = self;
        let debug = format!("icon-button-{id}");
        let hover = if danger && enabled {
            t.del_bg
        } else {
            t.surface
        };
        div()
            .id(ElementId::Name(id.into()))
            .debug_selector(move || debug)
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(CARD_BUTTON))
            .rounded(radius::CONTROL)
            .cursor_pointer()
            .focus_ring(t)
            .hover(move |s| s.bg(hover))
            .child(
                Icon::new(glyph)
                    .size(px(18.0))
                    .color(if enabled { t.text } else { t.faint }),
            )
            .tooltip(tooltip(label))
            .on_click(cx.listener(handler))
            .into_any_element()
    }
}

/// A page bar button.
#[derive(Clone, Copy)]
struct BarButton {
    id: &'static str,
    icon: IconName,
    label: &'static str,
    title: &'static str,
    shortcut: &'static str,
    enabled: bool,
    selected: Option<bool>,
    command: Command,
}

impl ImaginationView {
    /// The page turn playing over the canvas, if any.
    pub fn page_turn(&self) -> Option<TurnKind> {
        match &self.mode {
            Mode::Editor(p) => p.turn.as_ref().map(|t| t.kind),
            Mode::Gallery => None,
        }
    }

    /// Starts a page turn when the page shown changed since the last render (whatever changed
    /// it: a key, a button, adding or deleting a page, undo). The old page's last frame is
    /// still the pane's image here: the canvas paints the new page after this render.
    pub(super) fn track_page_turn(&mut self, cx: &mut Context<'_, Self>) {
        let animate = self.prefs.page_turn && !cx.reduce_motion();
        let mut retired = None;
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &pane.editor;
        let now = e.notebook().page(e.page()).map(|p| (p.id, e.page()));
        let far = std::mem::take(&mut pane.far_jump);
        let before = std::mem::replace(&mut pane.shown_page, now);
        let (Some((from_id, _)), Some((to_id, to))) = (before, now) else {
            return;
        };
        if from_id == to_id {
            return;
        }
        // Not under the compare view or the overview, which cover the canvas.
        let comparing = pane.history.as_ref().is_some_and(|h| h.compare.is_some());
        let Some(image) = pane
            .image
            .clone()
            .filter(|_| animate && !comparing && !pane.overview)
        else {
            return;
        };
        // Where the old page is now (it may have been deleted: a fade).
        let kind = match e.notebook().index_of(from_id) {
            Some(from) => TurnKind::between(from, to, far),
            None => TurnKind::Fade,
        };
        pane.turns += 1;
        let id = pane.turns;
        if let Some(old) = pane.turn.replace(PageTurn { image, kind, id })
            && !pane
                .image
                .as_ref()
                .is_some_and(|i| Arc::ptr_eq(i, &old.image))
        {
            retired = Some(old.image);
        }
        pane.turn_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(kind.duration()).await;
            this.update(cx, |view, cx| view.end_page_turn(id, cx)).ok();
        }));
        self.retired.extend(retired);
    }

    /// Ends page turn `id` (a newer turn is left alone) and frees its picture.
    fn end_page_turn(&mut self, id: u64, cx: &mut Context<'_, Self>) {
        let Some(pane) = self.pane_mut() else {
            return;
        };
        if pane.turn.as_ref().is_none_or(|t| t.id != id) {
            return;
        }
        let Some(turn) = pane.turn.take() else {
            return;
        };
        // Still the canvas's frame (nothing was painted since): the canvas frees it.
        if !pane
            .image
            .as_ref()
            .is_some_and(|i| Arc::ptr_eq(i, &turn.image))
        {
            self.retired.push(turn.image);
        }
        cx.notify();
    }

    /// The old page leaving over the canvas: a picture without a hitbox, so the pen draws on
    /// the new page under it at once.
    pub(super) fn turn_overlay(turn: &PageTurn) -> AnyElement {
        let kind = turn.kind;
        div()
            .debug_selector(|| "page-turn".to_owned())
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(img(turn.image.clone()).size_full())
            .with_animation(
                ElementId::NamedInteger("page-turn".into(), turn.id),
                Animation::new(kind.duration()).with_easing(ease_in_out),
                move |el, delta| match kind {
                    TurnKind::Forward => el.left(relative(-delta)).opacity(1.0 - 0.5 * delta),
                    TurnKind::Backward => el.left(relative(delta)).opacity(1.0 - 0.5 * delta),
                    TurnKind::Fade => el.opacity(1.0 - delta),
                },
            )
            .into_any_element()
    }

    /// The canvas (or the compare view) with the page overview over it and the page bar under
    /// it. The bar is outside the canvas, so the canvas, and the puck kept inside it, end
    /// above the bar.
    pub(super) fn canvas_column(
        &mut self,
        t: &Theme,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let area = self.canvas_area(t, window, cx);
        let overview = self.page_overview(t, cx);
        let bar = self.page_bar(t, cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(area)
                    .children(overview),
            )
            .children(bar)
            .into_any_element()
    }

    /// Asks to confirm deleting page `index` (the only page cannot be deleted).
    pub fn ask_delete_page(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let id = self
            .editor()
            .filter(|e| e.page_count() > 1)
            .and_then(|e| e.notebook().page(index))
            .map(|p| p.id);
        if let Some(id) = id {
            self.ask_delete(DeleteTarget::Page(id), cx);
        }
    }

    fn page_bar_button(b: BarButton, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let BarButton {
            id,
            icon: glyph,
            label,
            title,
            shortcut,
            enabled,
            selected,
            command,
        } = b;
        div()
            .id(id)
            .debug_selector(move || format!("icon-button-{id}"))
            .role(Role::Button)
            .aria_label(label)
            .when(!shortcut.is_empty(), |d| d.aria_keyshortcuts(shortcut))
            .when_some(selected, |d, on| {
                d.aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
            })
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(BAR_BUTTON))
            .rounded(radius::CONTROL)
            .cursor_pointer()
            .when(selected == Some(true), |d| {
                d.bg(t.accent_soft).border_1().border_color(t.accent)
            })
            .when(selected != Some(true), |d| d.hover(|s| s.bg(t.surface)))
            .child(
                Icon::new(glyph)
                    .size(px(22.0))
                    .color(if enabled { t.text } else { t.faint }),
            )
            .tooltip(tooltip(title))
            .on_click(cx.listener(move |this, _, window, cx| this.run(command, window, cx)))
            .into_any_element()
    }

    /// The page bar under the canvas.
    fn page_bar(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let Mode::Editor(pane) = &self.mode else {
            return None;
        };
        let e = &pane.editor;
        let (page, n) = (e.page(), e.page_count());
        let name = e
            .notebook()
            .page(page)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let typing = self
            .rename
            .as_ref()
            .filter(|r| r.target == RenameTarget::PageNumber)
            .map(|r| r.input.clone());
        let number: AnyElement = match typing {
            Some(input) => div()
                .w(px(96.0))
                .child(field(&input, "Go to page number", t))
                .into_any_element(),
            None => div()
                .id("page-number")
                .debug_selector(|| "page-number".to_owned())
                .role(Role::Button)
                .aria_label(format!(
                    "Page {} of {n}: type a page number to go to",
                    page + 1
                ))
                .tab_index(0)
                .flex()
                .items_center()
                .justify_center()
                .h(px(BAR_BUTTON))
                .min_w(px(96.0))
                .px(space::PX10)
                .rounded(radius::CONTROL)
                .border_1()
                .border_color(t.line)
                .text_size(font::CODE)
                .text_color(t.text)
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(|s| s.bg(t.surface))
                .child(format!("Page {} / {n}", page + 1))
                .tooltip(tooltip("Go to a page: tap and type its number"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let current = (page + 1).to_string();
                    this.start_rename(RenameTarget::PageNumber, &current, window, cx);
                }))
                .into_any_element(),
        };
        let buttons = [
            BarButton {
                id: "page-previous",
                icon: IconName::ChevronLeft,
                label: "Previous page",
                title: "Previous page (PgUp; Home: the first page)",
                shortcut: "PageUp",
                enabled: page > 0,
                selected: None,
                command: Command::PreviousPage,
            },
            BarButton {
                id: "page-next",
                icon: IconName::ChevronRight,
                label: "Next page",
                title: "Next page (PgDn; End: the last page)",
                shortcut: "PageDown",
                enabled: page + 1 < n,
                selected: None,
                command: Command::NextPage,
            },
            BarButton {
                id: "page-add",
                icon: IconName::Add,
                label: "Add page",
                title: "Add a page after this one (Ctrl+Enter)",
                shortcut: "Control+Enter",
                enabled: n < crate::model::MAX_PAGES,
                selected: None,
                command: Command::NewPage,
            },
            BarButton {
                id: "pages-overview",
                icon: IconName::Widgets,
                label: "Page overview",
                title: "All the pages: open, add, rename, reorder, delete (Ctrl+Shift+P)",
                shortcut: "Control+Shift+P",
                enabled: true,
                selected: Some(pane.overview),
                command: Command::TogglePages,
            },
        ];
        let [previous, next, add, overview] = buttons.map(|b| Self::page_bar_button(b, t, cx));
        Some(
            div()
                .id("page-bar")
                .debug_selector(|| "page-bar".to_owned())
                .role(Role::Toolbar)
                .aria_label("Page bar")
                .flex()
                .flex_none()
                .items_center()
                .gap(space::PX8)
                .h(px(PAGE_BAR_HEIGHT))
                .px(space::PX10)
                .border_t_1()
                .border_color(t.line)
                .bg(t.panel)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(font::SMALL)
                        .text_color(t.muted)
                        .child(name),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::PX6)
                        .child(previous)
                        .child(number)
                        .child(next),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .justify_end()
                        .items_center()
                        .gap(space::PX6)
                        .child(add)
                        .child(overview),
                )
                .into_any_element(),
        )
    }

    /// The page overview over the canvas, while it is open.
    fn page_overview(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let Mode::Editor(pane) = &self.mode else {
            return None;
        };
        if !pane.overview {
            return None;
        }
        let e = &pane.editor;
        let n = e.page_count();
        let mut grid = div()
            .id("page-list")
            .debug_selector(|| "page-list".to_owned())
            .role(Role::List)
            .aria_label("Pages")
            .flex()
            .flex_wrap()
            .gap(space::PX12)
            .p(space::PX16);
        for (i, page) in e.notebook().pages.iter().enumerate() {
            grid = grid.child(self.page_card(i, n, i == e.page(), page, t, cx));
        }
        let confirming = match &self.confirm_delete {
            Some(DeleteTarget::Page(id)) => e.notebook().index_of(*id).map(|i| {
                e.notebook()
                    .page(i)
                    .map(|p| p.name.clone())
                    .unwrap_or_default()
            }),
            _ => None,
        };
        Some(
            div()
                .id("page-overview")
                .debug_selector(|| "page-overview".to_owned())
                .role(Role::Group)
                .aria_label("Page overview")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .flex_col()
                .bg(t.bg)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::PX10)
                        .px(space::PX16)
                        .py(space::PX10)
                        .border_b_1()
                        .border_color(t.line)
                        .bg(t.panel)
                        .child(eyebrow("Pages", t))
                        .child(
                            div()
                                .text_size(font::SMALL)
                                .text_color(t.muted)
                                .child(if n == 1 {
                                    "1 page".to_owned()
                                } else {
                                    format!("{n} pages")
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(font::CAPTION)
                                .text_color(t.faint)
                                .truncate()
                                .child(
                                    "Tap a page to open it; drag a page onto another to move it",
                                ),
                        )
                        .child(
                            Button::new("overview-add", "Add page")
                                .icon(IconName::Add)
                                .ghost()
                                .title("Add a page after the current one (Ctrl+Enter)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.run(Command::NewPage, window, cx);
                                })),
                        )
                        .child(
                            IconButton::new(
                                "pages-overview-close",
                                IconName::Close,
                                "Close the page overview",
                            )
                            .title("Close the page overview (Esc, Ctrl+Shift+P)")
                            .size(icon::TOOLBAR)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.toggle_page_overview(cx);
                                    window.focus(&this.focus, cx);
                                },
                            )),
                        ),
                )
                .when_some(confirming, |d, name| {
                    d.child(
                        div()
                            .px(space::PX16)
                            .pt(space::PX10)
                            .child(Self::page_confirm(&name, t, cx)),
                    )
                })
                .child(
                    scroll_area("imagination-page-overview")
                        .flex_1()
                        .min_h_0()
                        .child(grid),
                )
                .into_any_element(),
        )
    }

    /// A page's card in the overview: its thumbnail, name and number (a tap opens it, a double
    /// tap renames it) and its buttons; the card drags onto another to move the page there.
    fn page_card(
        &self,
        i: usize,
        n: usize,
        is_current: bool,
        page: &crate::model::Page,
        t: &Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Mode::Editor(pane) = &self.mode else {
            return div().into_any_element();
        };
        let id = page.id;
        let name = page.name.clone();
        let picture: AnyElement = match pane.page_thumbs.get(&id) {
            Some((_, image)) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => Icon::new(IconName::HourglassTop)
                .size(icon::DEFAULT)
                .color(t.faint)
                .into_any_element(),
        };
        let renaming = self
            .rename
            .as_ref()
            .filter(|r| r.target == RenameTarget::Page(id))
            .map(|r| r.input.clone());
        let label = format!(
            "Page {}: {}{}",
            i + 1,
            name,
            if is_current { ", current" } else { "" }
        );
        let accent = t.accent;
        let surface = t.surface;
        let preview = SharedString::from(format!("Page {}: {name}", i + 1));
        let selector = format!("page-{i}");
        let rename_name = name.clone();
        let open = div()
            .id(("page-open", i))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(format!("Open page {}", i + 1))
            .tab_index(0)
            .flex()
            .flex_col()
            .gap(space::PX4)
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(THUMB_BOX.0))
                    .h(px(THUMB_BOX.1))
                    .rounded(radius::XS)
                    .overflow_hidden()
                    .border_1()
                    .border_color(t.line)
                    .bg(t.surface)
                    .child(picture),
            )
            .when(renaming.is_none(), |d| {
                d.child(
                    div()
                        .truncate()
                        .text_size(font::SMALL)
                        .when(is_current, |d| d.font_weight(font::SEMIBOLD))
                        .child(name.clone()),
                )
            })
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.faint)
                    .child(format!("{} / {n}", i + 1)),
            )
            .tooltip(tooltip("Tap to open, double-tap to rename"))
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if ev.click_count() >= 2 {
                    this.start_rename(RenameTarget::Page(id), &rename_name, window, cx);
                } else {
                    this.jump_to_page(i, cx);
                    window.focus(&this.focus, cx);
                }
            }));
        let small = |key: &str, glyph: IconName, label: &'static str, enabled: bool| CardButton {
            id: format!("page-{key}-{i}"),
            glyph,
            label,
            enabled,
            danger: false,
        };
        let rename_with = name.clone();
        let actions = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                small("rename", IconName::Edit, "Rename page", true).on_click(
                    move |this, _, window, cx| {
                        this.start_rename(RenameTarget::Page(id), &rename_with, window, cx);
                    },
                    t,
                    cx,
                ),
            )
            .child(
                small(
                    "duplicate",
                    IconName::ContentCopy,
                    "Duplicate page",
                    n < crate::model::MAX_PAGES,
                )
                .on_click(
                    move |this, _, _, cx| {
                        this.with_editor(cx, |e| e.duplicate_page(i).is_some());
                    },
                    t,
                    cx,
                ),
            )
            .child(
                small("earlier", IconName::ChevronLeft, "Move page earlier", i > 0).on_click(
                    move |this, _, _, cx| {
                        this.with_editor(cx, |e| i > 0 && e.move_page(i, i - 1));
                    },
                    t,
                    cx,
                ),
            )
            .child(
                small(
                    "later",
                    IconName::ChevronRight,
                    "Move page later",
                    i + 1 < n,
                )
                .on_click(
                    move |this, _, _, cx| {
                        this.with_editor(cx, |e| i + 1 < n && e.move_page(i, i + 1));
                    },
                    t,
                    cx,
                ),
            )
            .child(
                small(
                    "delete",
                    IconName::Delete,
                    if n > 1 {
                        "Delete page"
                    } else {
                        "The only page cannot be deleted"
                    },
                    n > 1,
                )
                .danger()
                .on_click(move |this, _, _, cx| this.ask_delete_page(i, cx), t, cx),
            );
        div()
            .id(("page-card", i))
            .debug_selector(move || format!("page-card-{i}"))
            .role(Role::ListItem)
            .aria_label(label)
            .aria_selected(is_current)
            .flex()
            .flex_col()
            .gap(space::PX6)
            .w(px(THUMB_BOX.0 + 14.0))
            .p(space::PX6)
            .rounded(radius::ROW)
            .border_1()
            .border_color(if is_current { t.accent } else { t.line })
            .bg(if is_current { t.accent_soft } else { t.panel })
            .on_drag(PageDrag { from: i }, move |_, _, _, cx| {
                cx.new(|_| PageDragPreview(preview.clone()))
            })
            .drag_over::<PageDrag>(move |style, _, _, _| style.border_color(accent).bg(surface))
            .on_drop(cx.listener(move |this, drag: &PageDrag, _, cx| {
                let from = drag.from;
                if from != i {
                    this.with_editor(cx, |e| e.move_page(from, i));
                }
            }))
            .child(open)
            .when_some(renaming, |d, input| d.child(field(&input, "Page name", t)))
            .child(actions)
            .into_any_element()
    }

    fn page_confirm(name: &str, t: &Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let question = format!("Delete page “{name}”? Its layers go too (Ctrl+Z brings it back).");
        div()
            .id("confirm-page")
            .role(Role::Group)
            .aria_label(SharedString::from(question.clone()))
            .flex()
            .flex_col()
            .gap(space::PX4)
            .child(
                div()
                    .text_size(font::CAPTION)
                    .text_color(t.del)
                    .child(question),
            )
            .child(
                div()
                    .flex()
                    .gap(space::PX4)
                    .child(
                        Button::new("confirm-delete-page", "Delete")
                            .danger()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_delete(cx);
                                // The button goes away with the question: keep the keys
                                // (Ctrl+Z) on the sketchbook.
                                window.focus(&this.focus, cx);
                            })),
                    )
                    .child(
                        Button::new("cancel-delete-page", "Cancel")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_delete = None;
                                window.focus(&this.focus, cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_fit_the_card_box_at_twice_its_size() {
        assert_eq!(thumb_size(2560, 1600), (320, 200));
        assert_eq!(thumb_size(2480, 3508), (170, 240));
        assert_eq!(thumb_size(2048, 2048), (240, 240));
        assert_eq!(thumb_size(0, 0), (240, 240));
    }

    #[test]
    fn neighbours_turn_and_far_jumps_fade() {
        assert_eq!(TurnKind::between(2, 3, false), TurnKind::Forward);
        assert_eq!(TurnKind::between(3, 2, false), TurnKind::Backward);
        assert_eq!(TurnKind::between(0, 5, false), TurnKind::Fade);
        assert_eq!(TurnKind::between(2, 3, true), TurnKind::Fade);
        assert_eq!(TurnKind::Forward.duration(), PAGE_TURN);
        assert_eq!(TurnKind::Fade.duration(), PAGE_FADE);
        assert!(PAGE_TURN <= Duration::from_millis(250));
    }

    #[test]
    fn a_typed_page_number_is_a_page_or_nothing() {
        assert_eq!(parse_page_number("3", 12), Some(2));
        assert_eq!(parse_page_number(" 12 ", 12), Some(11));
        assert_eq!(parse_page_number("1", 1), Some(0));
        for bad in ["0", "13", "-1", "two", "", "2.5"] {
            assert_eq!(parse_page_number(bad, 12), None, "{bad}");
        }
    }
}
