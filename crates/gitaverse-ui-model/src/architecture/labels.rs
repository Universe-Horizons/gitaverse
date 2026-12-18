//! Where a link's label and its status mark stand on its route (ui-spec.md section 5.2).
//!
//! Links that pass a lane run through the same gap of it, so their middles fall on the same
//! stretch and labels drawn there would lie on each other. [`place`] gives every link a point of
//! its own route instead: each link takes the first of a few fractions of its route
//! ([`FRACTIONS`], from the middle outwards) where its box costs the least. A box costs most on
//! another label ([`OVERLAP_WEIGHT`]), then on a card's name ([`name_zone`]) or its status
//! badge ([`NAME_WEIGHT`]), least on the rest of a card: a label may lie on a card's edge where
//! its route leaves no free place, never on its name. The links are placed in two orders, widest
//! label first and least room on its route first, each looked at once more against all the
//! others ([`REPASSES`]), and the order whose places cost less in all is kept. The layout places
//! its links once ([`LabelPlaces`]): all of them together, for **Labels** on and the status
//! marks, and the links of each part on their own, for when that part is highlighted and only
//! they show. Hover, selection and zoom only read these places.

use super::Status;
use super::layout::{
    ArchLayout, BADGE_REACH, BADGE_RISE, LABEL_H, LABEL_ROOM, LabelPlaces, MARK_ROOM, Rect,
    name_zone,
};
use super::routes::point_at;

/// The fractions of a route's length a label may stand at, in the order they are tried: the
/// middle, then further from it on both sides in steps of 0.04, out to 0.10 and 0.90. (Nine
/// fractions in steps of 0.08 left two of the demo api's labels touching at the fitted zoom:
/// "+ order events (AMQP)" and "≈ webhook POST /webhooks/stripe".)
pub const FRACTIONS: [f64; 21] = [
    0.50, 0.46, 0.54, 0.42, 0.58, 0.38, 0.62, 0.34, 0.66, 0.30, 0.70, 0.26, 0.74, 0.22, 0.78, 0.18,
    0.82, 0.14, 0.86, 0.10, 0.90,
];
/// How much more a box covering a placed box costs than one covering a card: a label may lie on
/// the edge of a card where its route leaves no free place, never on another label.
pub const OVERLAP_WEIGHT: f64 = 8.0;
/// How much more a box covering a card's name ([`name_zone`]) or a status badge's strip costs
/// than one covering the rest of a card: a label lies on a card's edge before it lies on what
/// the card says.
pub const NAME_WEIGHT: f64 = 4.0;
/// How much a candidate's distance from the middle costs, as a share of its area: of two free
/// places the one nearer the middle wins.
pub const OFF_MIDDLE_WEIGHT: f64 = 0.01;
/// How many times every link is placed again, in the same order, against all the others' boxes
/// once the first pass has placed them all: a wide label placed first does not know which
/// narrower label needs its place, so the second look moves it where both fit. The passes stop
/// early when nothing moves. (One pass left the demo api's "+ order events (AMQP)" and
/// "≈ webhook POST /webhooks/stripe" on each other with every fraction.)
pub const REPASSES: usize = 2;

/// For each link of `links` (indexes of [`ArchLayout::edges`]), the fraction of its route's
/// length where its label, or its status mark, stands. A link with neither a label nor a status
/// stands at 0.5 and takes no room.
///
/// A link's box is [`label_w`](super::ArchEdge::label_w) by [`LABEL_H`], both times
/// [`LABEL_ROOM`], or [`MARK_ROOM`] square without a label. Its candidates are the points of its
/// route at [`FRACTIONS`], the box centred on the point. A candidate costs [`OVERLAP_WEIGHT`]
/// times the area its box shares with the boxes already placed; plus the area it shares with any
/// card; plus [`NAME_WEIGHT`] less one times the area it shares with any card's
/// [`name_zone`] (which lies inside the card, so a name costs [`NAME_WEIGHT`] in all); plus
/// [`NAME_WEIGHT`] times the area it shares with any status badge's strip ([`BADGE_RISE`] high
/// above the last [`BADGE_REACH`] of a new, changed or removed card); plus
/// [`OFF_MIDDLE_WEIGHT`] of its own area times its distance from 0.5. The lowest cost wins, the
/// earlier candidate on a tie; then every link is placed again, [`REPASSES`] times at most,
/// against the boxes of all the others.
///
/// The links are placed so twice: widest box first, and least room first (a link's room is its
/// route's length less its box's width; ties: the wider first, then the order of `links`), both
/// stable on the order of `links`. Each order's final boxes are then costed together, every box
/// against all the others, the cards, the names, the badges and the middle, and the places of
/// the cheaper order are kept, those of widest first on a tie. The same input gives the same
/// places.
pub fn place(layout: &ArchLayout, links: &[usize]) -> Vec<f64> {
    let mut visits = 0usize;
    place_counted(layout, links, &mut visits)
}

/// [`place`] for every link together and for each part's links alone, counting one visit per
/// candidate tested.
pub(crate) fn place_all(layout: &ArchLayout, visits: &mut usize) -> LabelPlaces {
    let field = Field::of(layout);
    let every: Vec<usize> = (0..layout.edges.len()).collect();
    LabelPlaces {
        all: place_in(layout, &field, &every, visits),
        of_part: layout
            .edges_of
            .iter()
            .map(|links| place_in(layout, &field, links, visits))
            .collect(),
    }
}

/// [`place`], adding one to `visits` per candidate tested.
fn place_counted(layout: &ArchLayout, links: &[usize], visits: &mut usize) -> Vec<f64> {
    place_in(layout, &Field::of(layout), links, visits)
}

/// What a label's box costs to lie on, besides the other labels: the cards, their names and
/// their badges' strips.
pub(super) struct Field {
    /// Every card's rectangle.
    cards: Vec<Rect>,
    /// Every card's [`name_zone`].
    names: Vec<Rect>,
    /// The strip above the right end of every new, changed or removed card, where its badge
    /// stands.
    badges: Vec<Rect>,
}

impl Field {
    /// The cards, names and badges of `layout`.
    pub(super) fn of(layout: &ArchLayout) -> Self {
        let cards: Vec<Rect> = layout.nodes.iter().map(|n| n.rect).collect();
        let names = cards.iter().filter_map(name_zone).collect();
        let badges = layout
            .nodes
            .iter()
            .filter(|n| n.status.is_some_and(|s| s != Status::Unchanged))
            .map(|n| badge_strip(&n.rect))
            .collect();
        Self {
            cards,
            names,
            badges,
        }
    }

    /// What `b` costs on the cards, their names and their badges' strips.
    pub(super) fn cost(&self, b: &Rect) -> f64 {
        let on = |rects: &[Rect]| rects.iter().map(|r| shared(b, r)).sum::<f64>();
        on(&self.cards) + (NAME_WEIGHT - 1.0) * on(&self.names) + NAME_WEIGHT * on(&self.badges)
    }
}

/// The strip a card's status badge takes above it: [`BADGE_RISE`] high, over the last
/// [`BADGE_REACH`] of the card's width (all of a narrower card's).
pub(super) fn badge_strip(card: &Rect) -> Rect {
    let w = card.w.min(BADGE_REACH);
    Rect {
        x: card.right() - w,
        y: card.y - BADGE_RISE,
        w,
        h: BADGE_RISE,
    }
}

/// One link to place: its index in `links`, its box's width and height, and the room its route
/// leaves beside the box.
#[derive(Debug, Clone, Copy)]
struct Item {
    /// Its index in `links`.
    j: usize,
    /// Its box's width.
    w: f64,
    /// Its box's height.
    h: f64,
    /// Its route's length less its box's width.
    room: f64,
}

/// [`place`] against `field`, adding one to `visits` per candidate tested.
fn place_in(layout: &ArchLayout, field: &Field, links: &[usize], visits: &mut usize) -> Vec<f64> {
    let items: Vec<Item> = links
        .iter()
        .enumerate()
        .filter_map(|(j, k)| {
            let e = layout.edges.get(*k)?;
            let status = e.status.is_some_and(|s| s != Status::Unchanged);
            let (w, h) = if e.label_w > 0.0 {
                (e.label_w * LABEL_ROOM, LABEL_H * LABEL_ROOM)
            } else if status {
                (MARK_ROOM, MARK_ROOM)
            } else {
                return None;
            };
            Some(Item {
                j,
                w,
                h,
                room: e.route.length - w,
            })
        })
        .collect();
    // Widest first; a stable sort keeps the order of `links` on ties.
    let mut widest = items.clone();
    widest.sort_by(|a, b| b.w.total_cmp(&a.w));
    // Least room first; on a tie the wider first, then the order of `links`.
    let mut tightest = items;
    tightest.sort_by(|a, b| a.room.total_cmp(&b.room).then(b.w.total_cmp(&a.w)));
    let (by_width, width_cost) = placed(layout, field, links, &widest, visits);
    let (by_room, room_cost) = placed(layout, field, links, &tightest, visits);
    if room_cost < width_cost {
        by_room
    } else {
        by_width
    }
}

/// The places of `links` taken in the order `order`, and what their final boxes cost together
/// (each against all the others, the field and the middle).
fn placed(
    layout: &ArchLayout,
    field: &Field,
    links: &[usize],
    order: &[Item],
    visits: &mut usize,
) -> (Vec<f64>, f64) {
    let mut out = vec![0.5; links.len()];
    // Each link's box once placed, and the cost of everything but the other labels; the first
    // pass sees only the boxes placed before it, the further passes every other box.
    let mut boxes: Vec<Option<(Rect, f64)>> = vec![None; order.len()];
    for pass in 0..=REPASSES {
        let mut moved = false;
        for (o, item) in order.iter().enumerate() {
            let Some(edge) = links.get(item.j).and_then(|k| layout.edges.get(*k)) else {
                continue;
            };
            let area = item.w * item.h;
            let mut best: Option<(f64, f64, Rect, f64)> = None;
            for frac in FRACTIONS {
                *visits += 1;
                let at = point_at(&edge.route, frac);
                let cand = Rect {
                    x: at.x - item.w / 2.0,
                    y: at.y - item.h / 2.0,
                    w: item.w,
                    h: item.h,
                };
                let on_labels = on_others(&boxes, o, &cand);
                let own = field.cost(&cand) + OFF_MIDDLE_WEIGHT * area * (frac - 0.5).abs();
                let cost = OVERLAP_WEIGHT * on_labels + own;
                if best.is_none_or(|(c, _, _, _)| cost < c) {
                    best = Some((cost, frac, cand, own));
                }
            }
            if let Some((_, frac, cand, own)) = best {
                if let Some(slot) = out.get_mut(item.j) {
                    moved |= pass > 0 && (*slot - frac).abs() > f64::EPSILON;
                    *slot = frac;
                }
                if let Some(slot) = boxes.get_mut(o) {
                    *slot = Some((cand, own));
                }
            }
        }
        if pass > 0 && !moved {
            break;
        }
    }
    let total = boxes
        .iter()
        .enumerate()
        .filter_map(|(o, slot)| {
            slot.map(|(b, own)| OVERLAP_WEIGHT * on_others(&boxes, o, &b) + own)
        })
        .sum();
    (out, total)
}

/// The area `b` shares with every placed box of `boxes` but the `o`th.
fn on_others(boxes: &[Option<(Rect, f64)>], o: usize, b: &Rect) -> f64 {
    boxes
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != o)
        .filter_map(|(_, other)| other.as_ref())
        .map(|(other, _)| shared(b, other))
        .sum()
}

/// The area two rectangles share.
fn shared(a: &Rect, b: &Rect) -> f64 {
    let w = a.right().min(b.right()) - a.x.max(b.x);
    let h = a.bottom().min(b.bottom()) - a.y.max(b.y);
    if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
}

#[cfg(test)]
#[path = "labels_tests.rs"]
mod tests;
