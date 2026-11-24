//! The page spread: the pages before and after the current one drawn beside it in the canvas
//! pane, smaller, dimmed, blurred and tucked behind it, and a + card after the last page. A tap
//! turns to that page (the page turn plays); the + card adds a page. They sit only in the room
//! outside the page's box (never over it) and leave a gutter by its edge, so the pen always
//! draws on the page.
//!
//! - **Where**: beside the page's on-screen box, laid out every render from the view's
//!   transform, so they follow zoom and pan. Only the room between the page box and the pane
//!   edge is used; a side with less than [`MIN_STRIP`] + [`GUTTER`] of room shows nothing. A
//!   card that would run out of the pane is pulled back under the page, so its outer edge (and
//!   a strip of the card behind it) stays visible at the pane edge.
//! - **Depth**: up to two cards per side, at [`SCALES`] of the page's size; the second sits
//!   behind the first and shows only when there is room for both.
//! - **Hidden** while the view is rotated (the room beside a rotated page is triangles), before
//!   the pane is sized, under the page overview and the compare view, and when the View menu's
//!   "Page spread" is off (`prefs` `"page_spread"`).
//! - **Behind the page**: the canvas paints one opaque frame, so "behind" is made by clipping:
//!   each card is drawn whole but only its part outside the page box (and outside the card in
//!   front of it) shows. A scrim of the theme's background dims it ([`DIM`], lighter under the
//!   pointer) and a short shadow at its page-side edge reads as the page lying on it.
//! - **Blur**: GPUI has no blur filter, so each neighbour's page thumbnail is blurred on the
//!   background executor ([`crate::blur::box_blur_rgba8`]) and kept by the thumbnail's revision
//!   for the pages within [`KEEP_BLURS_WITHIN`] of the current one. Until it is ready the card
//!   shows the bare paper (never the sharp thumbnail, which would flash).
//! - **The + card**: the right card next to the last page (never at depth two) runs "Add page"
//!   (a blank page after this one), and the usual forward turn plays.
//! - **Selecting**: a tap turns to the page: a neighbour slides like Page Up or Page Down, two pages
//!   away fades, as the page turn always does; the page-turn setting and reduced motion apply.
//!   A press that moves more than [`TAP_SLOP`] is not a tap.
//! - **Pen safety**: no card ever covers the page; a depth-one card's hit area starts
//!   [`GUTTER`] away from the page edge, so a stroke started just off the paper still reaches
//!   the canvas. The hit areas block presses (no stroke starts there) but not the wheel or a
//!   pinch, which still pan and zoom the canvas. The brush's hover ring hides over them.
//! - **Fit** leaves [`fit_room`] free at each side, so a fitted page always has its neighbours.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "view and thumbnail sizes are small positive values"
)]

use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, RenderImage, Rgba, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, img, linear_color_stop,
    linear_gradient, px,
};

use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{FocusRing as _, tooltip};
use gitaverse_ui_theme::{Icon, IconName, Theme};

use super::{ImaginationView, Mode};
use crate::keys::Command;
use crate::model::PageId;
use crate::transform::ViewTransform;

/// A card's size as a share of the page's, by depth (one: next to the page; two: behind it).
pub(crate) const SCALES: [f32; 2] = [0.82, 0.68];
/// The share of a card's width that sits behind the card in front (natural layout).
pub(crate) const TUCK: f32 = 0.12;
/// The smallest hit width and height of a card: a pen target (the page bar's are 36).
pub(crate) const MIN_STRIP: f32 = 40.0;
/// The band between the page edge and a depth-one card's hit area that still reaches the
/// canvas (a stroke started just off the paper).
pub(crate) const GUTTER: f32 = 12.0;
/// The scrim's opacity over a card, by depth.
pub(crate) const DIM: [f32; 2] = [0.22, 0.40];
/// The scrim's opacity under the pointer, by depth.
pub(crate) const HOVER_DIM: [f32; 2] = [0.12, 0.30];
/// The width of the shadow at a card's page-side edge.
pub(crate) const SHADOW_WIDTH: f32 = 16.0;
/// The shadow's opacity at that edge, by depth.
pub(crate) const SHADOW_ALPHA: [f32; 2] = [0.22, 0.18];
/// A press that moves farther than this (view pixels) before it is released is not a tap.
pub(crate) const TAP_SLOP: f32 = 10.0;
/// The blur's box radius in thumbnail pixels, per pass.
pub(crate) const BLUR_RADIUS: u32 = 1;
/// Blurred pictures are kept for the pages this close to the current one.
pub(crate) const KEEP_BLURS_WITHIN: usize = 3;
/// The side room Fit leaves: this share of the pane width, clamped to
/// [`FIT_ROOM_MIN`]..=[`FIT_ROOM_MAX`].
pub(crate) const FIT_ROOM_SHARE: f32 = 0.10;
/// The least side room Fit leaves (enough for a depth-one card and its gutter).
pub(crate) const FIT_ROOM_MIN: f32 = 56.0;
/// The most side room Fit leaves.
pub(crate) const FIT_ROOM_MAX: f32 = 180.0;

/// The spread's blurring in flight: the pictures it makes (page and thumbnail revision) and its
/// task.
pub(crate) type BlurTask = (Vec<(PageId, u64)>, gpui::Task<()>);

/// A rectangle in the canvas pane's view pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
}

impl Rect {
    pub(crate) fn right(&self) -> f32 {
        self.x + self.w
    }

    pub(crate) fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub(crate) fn centre_y(&self) -> f32 {
        self.y + self.h * 0.5
    }

    /// The overlap of the two, `None` when it has no width or height.
    pub(crate) fn intersect(&self, o: &Rect) -> Option<Rect> {
        let (x0, y0) = (self.x.max(o.x), self.y.max(o.y));
        let (x1, y1) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        (x1 > x0 && y1 > y0).then_some(Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }

    pub(crate) fn contains(&self, p: (f32, f32)) -> bool {
        p.0 >= self.x && p.0 < self.right() && p.1 >= self.y && p.1 < self.bottom()
    }

    /// The rectangle mirrored left to right in a pane `pane_w` wide.
    pub(crate) fn mirrored(&self, pane_w: f32) -> Rect {
        Rect {
            x: pane_w - self.x - self.w,
            ..*self
        }
    }
}

/// The side of the page a card is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

/// What a card is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotKind {
    /// The page at this index.
    Page(usize),
    /// The + card: adds a page.
    Add,
}

/// A card of the spread.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Slot {
    pub(crate) kind: SlotKind,
    pub(crate) side: Side,
    /// 1 next to the page, 2 behind that.
    pub(crate) depth: usize,
    /// The whole card (it may reach under the page and out of the pane).
    pub(crate) card: Rect,
    /// What is drawn: the card within the room beside the page (and beside the depth-one
    /// card) and within the pane.
    pub(crate) visible: Rect,
    /// What takes the pen: `visible`, less [`GUTTER`] on the page side at depth one.
    pub(crate) hit: Rect,
}

/// What the spread is laid out from.
pub(crate) struct SpreadInput {
    /// The pane's size.
    pub(crate) pane: (f32, f32),
    /// The page's box in the pane.
    pub(crate) page: Rect,
    /// The current page.
    pub(crate) current: usize,
    /// The number of pages.
    pub(crate) count: usize,
    /// Whether a page can be added.
    pub(crate) can_add: bool,
}

/// The page's box in the pane: the bounding box of its four corners on screen.
pub(crate) fn page_box(view: &ViewTransform) -> Rect {
    let (cw, ch) = view.canvas;
    let corners = [(0.0, 0.0), (cw, 0.0), (0.0, ch), (cw, ch)].map(|p| view.to_screen(p));
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in corners {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    Rect {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

/// The side room Fit leaves for the spread: none when it is off, else [`FIT_ROOM_SHARE`] of the
/// pane's width clamped to [`FIT_ROOM_MIN`]..=[`FIT_ROOM_MAX`].
pub(crate) fn fit_room(on: bool, pane_width: f32) -> f32 {
    if on {
        (pane_width * FIT_ROOM_SHARE).clamp(FIT_ROOM_MIN, FIT_ROOM_MAX)
    } else {
        0.0
    }
}

/// The cards right of `page` (the left side goes through the mirror): `d1` next to the page,
/// `d2` behind it.
fn side_layout(
    pane: (f32, f32),
    page: Rect,
    side: Side,
    d1: Option<SlotKind>,
    d2: Option<SlotKind>,
) -> Vec<Slot> {
    let (pw, ph) = pane;
    let p = page;
    let Some(k1) = d1 else {
        return Vec::new();
    };
    if p.w <= 0.0 || p.h <= 0.0 {
        return Vec::new();
    }
    let start = p.right().clamp(0.0, pw);
    let room = pw - start;
    if room < MIN_STRIP + GUTTER {
        return Vec::new();
    }
    let want2 = d2.is_some() && room >= 2.0 * MIN_STRIP + GUTTER;
    let (w1, h1) = (p.w * SCALES[0], p.h * SCALES[0]);
    let limit1 = pw - if want2 { MIN_STRIP } else { 0.0 };
    let x1 = (p.right() - TUCK * w1).min(limit1 - w1);
    let card1 = Rect {
        x: x1,
        y: p.centre_y() - h1 * 0.5,
        w: w1,
        h: h1,
    };
    let room_rect = Rect {
        x: start,
        y: 0.0,
        w: pw - start,
        h: ph,
    };
    let Some(visible1) = card1.intersect(&room_rect) else {
        return Vec::new();
    };
    let hit1 = Rect {
        x: visible1.x + GUTTER,
        w: visible1.w - GUTTER,
        ..visible1
    };
    if hit1.w < MIN_STRIP || hit1.h < MIN_STRIP {
        return Vec::new();
    }
    let mut out = vec![Slot {
        kind: k1,
        side,
        depth: 1,
        card: card1,
        visible: visible1,
        hit: hit1,
    }];
    if let (true, Some(k2)) = (want2, d2) {
        let (w2, h2) = (p.w * SCALES[1], p.h * SCALES[1]);
        let x2 = (card1.right() - TUCK * w2).min(pw - w2);
        let card2 = Rect {
            x: x2,
            y: p.centre_y() - h2 * 0.5,
            w: w2,
            h: h2,
        };
        let from = card1.right().max(start);
        let room2 = Rect {
            x: from,
            y: 0.0,
            w: pw - from,
            h: ph,
        };
        if let Some(visible2) = card2.intersect(&room2)
            && visible2.w >= MIN_STRIP
            && visible2.h >= MIN_STRIP
        {
            out.push(Slot {
                kind: k2,
                side,
                depth: 2,
                card: card2,
                visible: visible2,
                hit: visible2,
            });
        }
    }
    out
}

/// The spread's cards, back to front (every depth-two card before every depth-one card), both
/// sides.
pub(crate) fn layout(input: &SpreadInput) -> Vec<Slot> {
    let (current, count) = (input.current, input.count);
    let right_d1 = if current + 1 < count {
        Some(SlotKind::Page(current + 1))
    } else if input.can_add {
        Some(SlotKind::Add)
    } else {
        None
    };
    let right_d2 = (matches!(right_d1, Some(SlotKind::Page(_))) && current + 2 < count)
        .then_some(SlotKind::Page(current + 2));
    let left_d1 = (current >= 1).then(|| SlotKind::Page(current - 1));
    let left_d2 = (current >= 2).then(|| SlotKind::Page(current - 2));
    let pw = input.pane.0;
    let right = side_layout(input.pane, input.page, Side::Right, right_d1, right_d2);
    let left: Vec<Slot> = side_layout(
        input.pane,
        input.page.mirrored(pw),
        Side::Left,
        left_d1,
        left_d2,
    )
    .into_iter()
    .map(|s| Slot {
        card: s.card.mirrored(pw),
        visible: s.visible.mirrored(pw),
        hit: s.hit.mirrored(pw),
        ..s
    })
    .collect();
    let mut out: Vec<Slot> = left
        .iter()
        .chain(right.iter())
        .filter(|s| s.depth == 2)
        .copied()
        .collect();
    out.extend(left.iter().chain(right.iter()).filter(|s| s.depth == 1));
    out
}

/// The page's thumbnail blurred for the spread (same size, same BGRA order). `None` when it
/// has no pixels.
pub(crate) fn blurred(src: &RenderImage) -> Option<Arc<RenderImage>> {
    let size = src.size(0);
    let (w, h) = (
        u32::try_from(size.width.0).ok()?,
        u32::try_from(size.height.0).ok()?,
    );
    let bytes = src.as_bytes(0)?;
    let out = crate::blur::box_blur_rgba8(bytes, w, h, BLUR_RADIUS)?;
    let buffer = image::RgbaImage::from_raw(w, h, out)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// The dark edge of the page lying on a card: a gradient from its page-side edge.
fn page_shadow(side: Side, depth: usize) -> AnyElement {
    let alpha = SHADOW_ALPHA[depth.clamp(1, 2) - 1];
    let black = Rgba {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: alpha,
    };
    let clear = Rgba { a: 0.0, ..black };
    let angle = match side {
        Side::Right => 90.0,
        Side::Left => 270.0,
    };
    div()
        .absolute()
        .top_0()
        .h_full()
        .w(px(SHADOW_WIDTH))
        .map(|d| match side {
            Side::Right => d.left_0(),
            Side::Left => d.right_0(),
        })
        .bg(linear_gradient(
            angle,
            linear_color_stop(black, 0.0),
            linear_color_stop(clear, 1.0),
        ))
        .into_any_element()
}

impl ImaginationView {
    /// The spread's slots now; empty when it is off or hidden (rotated view, pane not sized,
    /// page overview or compare view open).
    pub(super) fn spread_slots(&self) -> Vec<Slot> {
        let Mode::Editor(pane) = &self.mode else {
            return Vec::new();
        };
        let e = &pane.editor;
        let comparing = pane.history.as_ref().is_some_and(|h| h.compare.is_some());
        // Whole degrees: exactly 0 when unrotated.
        let rotated = e.view.rotation_degrees() != 0.0;
        if !self.prefs.page_spread || !pane.sized || pane.overview || comparing || rotated {
            return Vec::new();
        }
        layout(&SpreadInput {
            pane: e.view.view,
            page: page_box(&e.view),
            current: e.page(),
            count: e.page_count(),
            can_add: e.page_count() < crate::model::MAX_PAGES,
        })
    }

    /// Turns to page `index` from the spread: a neighbour is a page turn, two pages away fades.
    pub fn turn_to_page(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if let Some(p) = self.pane_mut() {
            p.far_jump = false;
        }
        self.set_page(index, cx);
    }

    /// Whether the spread's blurred picture of page `index` is drawn and shows its thumbnail's
    /// revision (and that thumbnail is current).
    pub fn page_spread_picture_is_current(&self, index: usize) -> bool {
        let Mode::Editor(pane) = &self.mode else {
            return false;
        };
        let Some(id) = pane.editor.notebook().page(index).map(|p| p.id) else {
            return false;
        };
        let same = match (pane.page_thumbs.get(&id), pane.page_blurs.get(&id)) {
            (Some((thumb, _)), Some((blur, _))) => thumb == blur,
            _ => false,
        };
        same && self.page_thumbnail_is_current(index)
    }

    /// Blurs, in the background, the thumbnails of the pages up to two away from the current
    /// one whose blurred picture is missing or older than their thumbnail, and frees the
    /// blurred pictures of pages more than [`KEEP_BLURS_WITHIN`] away (or gone).
    pub(super) fn sync_page_blurs(&mut self, cx: &mut Context<'_, Self>) {
        let mut retired = Vec::new();
        let Some(pane) = self.pane_mut() else {
            return;
        };
        let e = &pane.editor;
        let current = e.page();
        let pages = &e.notebook().pages;
        let near: Vec<PageId> = pages
            .iter()
            .enumerate()
            .filter(|(i, _)| i.abs_diff(current) <= KEEP_BLURS_WITHIN)
            .map(|(_, p)| p.id)
            .collect();
        pane.page_blurs.retain(|id, (_, image)| {
            let keep = near.contains(id);
            if !keep {
                retired.push(image.clone());
            }
            keep
        });
        let order = [
            current.checked_add(1),
            current.checked_sub(1),
            current.checked_add(2),
            current.checked_sub(2),
        ];
        let mut jobs: Vec<(PageId, u64, Arc<RenderImage>)> = Vec::new();
        for i in order.into_iter().flatten() {
            let Some(page) = pages.get(i) else { continue };
            let Some((rev, thumb)) = pane.page_thumbs.get(&page.id) else {
                continue;
            };
            if pane.page_blurs.get(&page.id).map(|b| b.0) != Some(*rev) {
                jobs.push((page.id, *rev, thumb.clone()));
            }
        }
        self.retired.extend(retired);
        let Some(pane) = self.pane_mut() else {
            return;
        };
        if jobs.is_empty() {
            return;
        }
        let keys: Vec<(PageId, u64)> = jobs.iter().map(|(id, rev, _)| (*id, *rev)).collect();
        if pane
            .page_blur_task
            .as_ref()
            .is_some_and(|(running, _)| *running == keys)
        {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            for (id, rev, thumb) in jobs {
                let picture = cx.background_spawn(async move { blurred(&thumb) }).await;
                let Some(picture) = picture else { continue };
                let alive = this.update(cx, |view, cx| {
                    let mut old = None;
                    if let Some(p) = view.pane_mut() {
                        old = p.page_blurs.insert(id, (rev, picture));
                    }
                    view.retired.extend(old.map(|(_, i)| i));
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            this.update(cx, |view, _| {
                if let Some(p) = view.pane_mut() {
                    p.page_blur_task = None;
                }
            })
            .ok();
        });
        pane.page_blur_task = Some((keys, task));
    }

    /// The spread over the canvas (`None` when there are no slots).
    pub(super) fn page_spread(&self, t: &Theme, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let slots = self.spread_slots();
        if slots.is_empty() {
            return None;
        }
        let Mode::Editor(pane) = &self.mode else {
            return None;
        };
        let e = &pane.editor;
        let count = e.page_count();
        let bg = e.drawing().background;
        let paper = Rgba {
            r: f32::from(bg.r) / 255.0,
            g: f32::from(bg.g) / 255.0,
            b: f32::from(bg.b) / 255.0,
            a: 1.0,
        };
        // Its own tab group, so Tab visits the cards in page order (the + card last) while
        // they are painted back to front.
        let mut layer = div()
            .debug_selector(|| "page-spread".to_owned())
            .tab_group()
            .absolute()
            .top_0()
            .left_0()
            .size_full();
        for slot in slots {
            let Slot {
                kind,
                side,
                depth,
                card,
                visible,
                hit,
            } = slot;
            let d = depth.clamp(1, 2) - 1;
            let tab_order = match kind {
                SlotKind::Page(i) => isize::try_from(i).unwrap_or(isize::MAX),
                SlotKind::Add => isize::try_from(count).unwrap_or(isize::MAX),
            };
            let base = match kind {
                SlotKind::Page(i) => {
                    let name = e
                        .notebook()
                        .page(i)
                        .map(|p| p.name.clone())
                        .unwrap_or_default();
                    let group = SharedString::from(format!("page-spread-{i}"));
                    let keys = if depth == 1 {
                        match side {
                            Side::Right => ", PgDn",
                            Side::Left => ", PgUp",
                        }
                    } else {
                        ""
                    };
                    let picture = e
                        .notebook()
                        .page(i)
                        .and_then(|p| pane.page_blurs.get(&p.id))
                        .map(|(_, image)| image.clone());
                    let face = div()
                        .absolute()
                        .left(px(card.x - visible.x))
                        .top(px(card.y - visible.y))
                        .w(px(card.w))
                        .h(px(card.h))
                        .rounded(radius::XS)
                        .overflow_hidden()
                        .border_1()
                        .border_color(if depth == 1 { t.line2 } else { t.line })
                        .bg(paper)
                        .group_hover(group.clone(), |s| s.border_color(t.accent))
                        .when_some(picture, |d, image| {
                            d.child(img(image).size_full().object_fit(ObjectFit::Fill))
                        })
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .bg(Rgba { a: DIM[d], ..t.bg })
                                .group_hover(group.clone(), |s| {
                                    s.bg(Rgba {
                                        a: HOVER_DIM[d],
                                        ..t.bg
                                    })
                                }),
                        );
                    let badge = div()
                        .absolute()
                        .bottom(px(8.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(space::PX6)
                                .rounded(radius::CONTROL)
                                .bg(Rgba { a: 0.85, ..t.panel })
                                .text_size(font::CAPTION)
                                .text_color(t.text)
                                .child(format!("{}", i + 1)),
                        );
                    let clip = Self::spread_clip(visible, hit)
                        .child(face)
                        .child(page_shadow(side, depth))
                        .child(badge);
                    div()
                        .id(("page-spread", i))
                        .debug_selector(move || format!("page-spread-{i}"))
                        .group(group)
                        .role(Role::Button)
                        .aria_label(format!("Go to page {}: {}", i + 1, name))
                        .when(depth == 1, |d| {
                            d.aria_keyshortcuts(match side {
                                Side::Right => "PageDown",
                                Side::Left => "PageUp",
                            })
                        })
                        .tooltip(tooltip(format!(
                            "Page {}: {} (tap to turn to it{keys})",
                            i + 1,
                            name
                        )))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            if !is_tap(ev) {
                                return;
                            }
                            // A popover closes when the canvas pane is touched.
                            if let Some(p) = this.pane_mut() {
                                p.popover = None;
                            }
                            this.turn_to_page(i, cx);
                            window.focus(&this.focus, cx);
                        }))
                        .child(clip)
                }
                SlotKind::Add => {
                    let group = SharedString::from("page-spread-add");
                    let face = div()
                        .absolute()
                        .left(px(card.x - visible.x))
                        .top(px(card.y - visible.y))
                        .w(px(card.w))
                        .h(px(card.h))
                        .rounded(radius::XS)
                        .border_2()
                        .border_dashed()
                        .border_color(t.line2)
                        .bg(Rgba { a: 0.5, ..t.panel })
                        .group_hover(group.clone(), |s| {
                            s.border_color(t.accent).bg(t.accent_soft)
                        });
                    let content = div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(space::PX4)
                        .child(Icon::new(IconName::Add).size(px(28.0)).color(t.accent))
                        .when(hit.w >= 96.0, |d| {
                            d.child(
                                div()
                                    .text_size(font::SMALL)
                                    .text_color(t.muted)
                                    .child("Add page"),
                            )
                        });
                    let clip = Self::spread_clip(visible, hit)
                        .child(face)
                        .child(page_shadow(side, depth))
                        .child(content);
                    div()
                        .id("page-spread-add")
                        .debug_selector(|| "page-spread-add".to_owned())
                        .group(group)
                        .role(Role::Button)
                        .aria_label(format!("Add page {}", count + 1))
                        .aria_keyshortcuts("Control+Enter")
                        .tooltip(tooltip("Add a page after this one (Ctrl+Enter)"))
                        .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                            // A double tap adds one page.
                            if !is_tap(ev) || ev.click_count() > 1 {
                                return;
                            }
                            if let Some(p) = this.pane_mut() {
                                p.popover = None;
                            }
                            this.run(Command::NewPage, window, cx);
                        }))
                        .child(clip)
                }
            };
            layer = layer.child(
                base.tab_index(tab_order)
                    .focus_ring(t)
                    .absolute()
                    .left(px(hit.x))
                    .top(px(hit.y))
                    .w(px(hit.w))
                    .h(px(hit.h))
                    .block_mouse_except_scroll()
                    .cursor_pointer(),
            );
        }
        Some(layer.into_any_element())
    }

    /// A card's visible part, placed in its hit area's coordinates: it reaches [`GUTTER`] past
    /// the hit area on the page side, and has no hitbox there, so the gutter reaches the canvas.
    fn spread_clip(visible: Rect, hit: Rect) -> gpui::Div {
        div()
            .absolute()
            .left(px(visible.x - hit.x))
            .top(px(visible.y - hit.y))
            .w(px(visible.w))
            .h(px(visible.h))
            .overflow_hidden()
    }
}

/// Whether a click is a tap: the keyboard, or a press released within [`TAP_SLOP`] of where it
/// went down.
fn is_tap(ev: &ClickEvent) -> bool {
    match ev {
        ClickEvent::Mouse(m) => {
            let d = m.up.position - m.down.position;
            f32::from(d.x).hypot(f32::from(d.y)) <= TAP_SLOP
        }
        _ => true,
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    reason = "test data"
)]
mod tests {
    use super::*;

    const PANE: (f32, f32) = (1100.0, 800.0);
    const EPS: f32 = 1e-3;

    /// A page box centred in the pane with `room` free at each side.
    fn centred(room: f32) -> Rect {
        let w = PANE.0 - 2.0 * room;
        let h = w * 0.625;
        Rect {
            x: room,
            y: (PANE.1 - h) * 0.5,
            w,
            h,
        }
    }

    fn input(page: Rect, current: usize, count: usize) -> SpreadInput {
        SpreadInput {
            pane: PANE,
            page,
            current,
            count,
            can_add: count < crate::model::MAX_PAGES,
        }
    }

    fn within(inner: &Rect, outer: &Rect) -> bool {
        inner.x >= outer.x - EPS
            && inner.y >= outer.y - EPS
            && inner.right() <= outer.right() + EPS
            && inner.bottom() <= outer.bottom() + EPS
    }

    fn overlaps(a: &Rect, b: &Rect) -> bool {
        a.intersect(b).is_some_and(|r| r.w > EPS && r.h > EPS)
    }

    #[test]
    fn nothing_beside_a_page_that_fills_the_pane() {
        let big = Rect {
            x: -100.0,
            y: -100.0,
            w: PANE.0 + 200.0,
            h: PANE.1 + 200.0,
        };
        assert!(layout(&input(big, 2, 5)).is_empty());
        assert!(layout(&input(centred(51.0), 2, 5)).is_empty());
        assert!(!layout(&input(centred(52.0), 2, 5)).is_empty());
    }

    #[test]
    fn first_page_has_no_left_cards() {
        let slots = layout(&input(centred(150.0), 0, 5));
        assert!(slots.iter().all(|s| s.side == Side::Right));
        assert_eq!(slots.len(), 2);
    }

    #[test]
    fn last_page_has_an_add_card_on_the_right() {
        let slots = layout(&input(centred(150.0), 4, 5));
        let right: Vec<&Slot> = slots.iter().filter(|s| s.side == Side::Right).collect();
        assert_eq!(right.len(), 1);
        assert_eq!(right[0].kind, SlotKind::Add);
        assert_eq!(right[0].depth, 1);
        assert_eq!(slots.iter().filter(|s| s.side == Side::Left).count(), 2);
    }

    #[test]
    fn no_add_card_at_max_pages() {
        let n = crate::model::MAX_PAGES;
        let slots = layout(&SpreadInput {
            can_add: false,
            ..input(centred(150.0), n - 1, n)
        });
        assert!(slots.iter().all(|s| s.side == Side::Left));
        assert!(slots.iter().all(|s| s.kind != SlotKind::Add));
    }

    #[test]
    fn add_never_at_depth_2() {
        let slots = layout(&input(centred(150.0), 3, 5));
        let right: Vec<&Slot> = slots.iter().filter(|s| s.side == Side::Right).collect();
        assert_eq!(right.len(), 1);
        assert_eq!(right[0].kind, SlotKind::Page(4));
        assert!(slots.iter().all(|s| s.kind != SlotKind::Add));
    }

    #[test]
    fn depth_two_needs_room() {
        let page = centred(91.0);
        let slots = layout(&input(page, 2, 5));
        assert!(slots.iter().all(|s| s.depth == 1));
        assert_eq!(slots.len(), 2);
        let page = centred(92.0);
        let slots = layout(&input(page, 2, 5));
        assert_eq!(slots.iter().filter(|s| s.depth == 2).count(), 2);
        for s in &slots {
            let scale = SCALES[s.depth - 1];
            assert!((s.card.w - page.w * scale).abs() < EPS);
            assert!((s.card.h - page.h * scale).abs() < EPS);
        }
    }

    #[test]
    fn the_spread_never_covers_the_page() {
        let canvas = (2560.0, 1600.0);
        for zoom in [0.05, 0.2, 0.5, 1.0, 3.0] {
            for px_ in [-2000.0, -300.0, 0.0, 300.0, 2000.0] {
                for py_ in [-2000.0, -300.0, 0.0, 300.0, 2000.0] {
                    for current in [0, 2, 4] {
                        let view = ViewTransform {
                            zoom,
                            rotation: 0.0,
                            pan: (px_, py_),
                            canvas,
                            view: PANE,
                        };
                        let page = page_box(&view);
                        let pane = Rect {
                            x: 0.0,
                            y: 0.0,
                            w: PANE.0,
                            h: PANE.1,
                        };
                        let slots = layout(&input(page, current, 5));
                        for s in &slots {
                            let at = format!("{zoom} {px_} {py_} {current} {s:?}");
                            assert!(!overlaps(&s.visible, &page), "{at}");
                            assert!(within(&s.hit, &s.visible), "{at}");
                            assert!(within(&s.visible, &pane), "{at}");
                            assert!(s.hit.w >= MIN_STRIP && s.hit.h >= MIN_STRIP, "{at}");
                            if s.depth == 1 {
                                match s.side {
                                    Side::Right if (0.0..=PANE.0).contains(&page.right()) => {
                                        assert!(
                                            (s.hit.x - (page.right() + GUTTER)).abs() < EPS,
                                            "{at}"
                                        );
                                    }
                                    Side::Left if (0.0..=PANE.0).contains(&page.x) => {
                                        assert!(
                                            (s.hit.right() - (page.x - GUTTER)).abs() < EPS,
                                            "{at}"
                                        );
                                    }
                                    _ => {}
                                }
                            }
                            for o in &slots {
                                if o.side == s.side && o.depth != s.depth {
                                    assert!(!overlaps(&s.visible, &o.visible), "{at}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_centred_page_has_mirrored_cards() {
        let slots = layout(&input(centred(150.0), 2, 5));
        let find = |side: Side| {
            slots
                .iter()
                .find(|s| s.side == side && s.depth == 1)
                .copied()
                .unwrap()
        };
        let (l, r) = (find(Side::Left), find(Side::Right));
        let m = r.visible.mirrored(PANE.0);
        assert!((l.visible.x - m.x).abs() < EPS && (l.visible.w - m.w).abs() < EPS);
        assert!((l.visible.y - m.y).abs() < EPS && (l.visible.h - m.h).abs() < EPS);
        assert_eq!(l.kind, SlotKind::Page(1));
        assert_eq!(r.kind, SlotKind::Page(3));
    }

    #[test]
    fn slots_come_back_to_front() {
        let slots = layout(&input(centred(150.0), 2, 5));
        assert_eq!(slots.len(), 4);
        let first_d1 = slots.iter().position(|s| s.depth == 1).unwrap();
        assert!(slots[first_d1..].iter().all(|s| s.depth == 1));
        assert!(slots[..first_d1].iter().all(|s| s.depth == 2));
    }

    #[test]
    fn fit_room_is_zero_when_off_and_clamped() {
        assert_eq!(fit_room(false, 1000.0), 0.0);
        assert_eq!(fit_room(true, 300.0), 56.0);
        assert!((fit_room(true, 1100.0) - 110.0).abs() < EPS);
        assert_eq!(fit_room(true, 4000.0), 180.0);
        const { assert!(FIT_ROOM_MIN >= MIN_STRIP + GUTTER) };
    }

    #[test]
    fn page_box_of_an_unrotated_view() {
        let mut view = ViewTransform::fitted((2560.0, 1600.0), PANE);
        view.pan_by(37.0, -12.0);
        let b = page_box(&view);
        let a = view.to_screen((0.0, 0.0));
        let z = view.to_screen((2560.0, 1600.0));
        assert!((b.x - a.0).abs() < EPS && (b.y - a.1).abs() < EPS);
        assert!((b.right() - z.0).abs() < EPS && (b.bottom() - z.1).abs() < EPS);
        assert!(b.contains((f32::midpoint(a.0, z.0), f32::midpoint(a.1, z.1))));
    }

    #[test]
    fn blurred_keeps_the_size() {
        let mut pixels = Vec::new();
        for i in 0..12u8 {
            pixels.extend_from_slice(&[i * 20, 255 - i * 20, 128, 255]);
        }
        let buffer = image::RgbaImage::from_raw(4, 3, pixels).unwrap();
        let src = RenderImage::new([image::Frame::new(buffer)]);
        let out = blurred(&src).unwrap();
        assert_eq!(out.size(0), src.size(0));
        assert_eq!(out.as_bytes(0).map(<[u8]>::len), Some(48));
    }
}
