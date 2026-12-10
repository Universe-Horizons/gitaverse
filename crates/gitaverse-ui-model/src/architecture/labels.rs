//! Where a link's label and its status mark stand on its route (ui-spec.md section 5.2).
//!
//! Links that pass a lane run through the same gap of it, so their middles fall on the same
//! stretch and labels drawn there would lie on each other. [`place`] gives every link a point of
//! its own route instead: it takes the links widest label first and puts each at the first of a
//! few fractions of its route ([`FRACTIONS`], from the middle outwards) where its box covers the
//! least of the boxes already placed and of the cards, then looks at each once more against all
//! the others ([`REPASSES`]). The layout places its links once
//! ([`LabelPlaces`]): all of them together, for **Labels** on and the status marks, and the
//! links of each part on their own, for when that part is highlighted and only they show.
//! Hover, selection and zoom only read these places.

use super::Status;
use super::layout::{ArchLayout, BADGE_RISE, LABEL_H, LABEL_ROOM, LabelPlaces, MARK_ROOM, Rect};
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
/// The links are taken by [`label_w`](super::ArchEdge::label_w), widest first (ties in the order
/// of `links`). A link's box is `label_w` by [`LABEL_H`], both times [`LABEL_ROOM`], or
/// [`MARK_ROOM`] square without a label. Its candidates are the points of its route at
/// [`FRACTIONS`], the box centred on the point; a candidate costs [`OVERLAP_WEIGHT`] times the
/// area its box shares with the boxes already placed, plus the area it shares with any card (a
/// card with a status badge counted [`BADGE_RISE`] higher, so that a label leaves the badge free),
/// plus [`OFF_MIDDLE_WEIGHT`] of its own area times its distance from 0.5. The lowest cost wins,
/// the earlier candidate on a tie. Then every link is placed again, [`REPASSES`] times at most,
/// against the boxes of all the others.
pub fn place(layout: &ArchLayout, links: &[usize]) -> Vec<f64> {
    let mut visits = 0usize;
    place_counted(layout, links, &mut visits)
}

/// [`place`] for every link together and for each part's links alone, counting one visit per
/// candidate tested.
pub(crate) fn place_all(layout: &ArchLayout, visits: &mut usize) -> LabelPlaces {
    let every: Vec<usize> = (0..layout.edges.len()).collect();
    LabelPlaces {
        all: place_counted(layout, &every, visits),
        of_part: layout
            .edges_of
            .iter()
            .map(|links| place_counted(layout, links, visits))
            .collect(),
    }
}

/// [`place`], adding one to `visits` per candidate tested.
fn place_counted(layout: &ArchLayout, links: &[usize], visits: &mut usize) -> Vec<f64> {
    let mut out = vec![0.5; links.len()];
    // The links that take room, widest first; a stable sort keeps the order of `links` on ties.
    let mut order: Vec<(usize, f64, f64)> = links
        .iter()
        .enumerate()
        .filter_map(|(j, k)| {
            let e = layout.edges.get(*k)?;
            let status = e.status.is_some_and(|s| s != Status::Unchanged);
            if e.label_w > 0.0 {
                Some((j, e.label_w * LABEL_ROOM, LABEL_H * LABEL_ROOM))
            } else if status {
                Some((j, MARK_ROOM, MARK_ROOM))
            } else {
                None
            }
        })
        .collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));
    // A card with a status badge takes the badge's rise above it too.
    let cards: Vec<Rect> = layout
        .nodes
        .iter()
        .map(|n| match n.status {
            Some(s) if s != Status::Unchanged => Rect {
                y: n.rect.y - BADGE_RISE,
                h: n.rect.h + BADGE_RISE,
                ..n.rect
            },
            _ => n.rect,
        })
        .collect();
    // Each link's box once placed; the first pass sees only the boxes placed before it, the
    // further passes every other box.
    let mut boxes: Vec<Option<Rect>> = vec![None; order.len()];
    for pass in 0..=REPASSES {
        let mut moved = false;
        for (o, &(j, w, h)) in order.iter().enumerate() {
            let Some(e) = links.get(j).and_then(|k| layout.edges.get(*k)) else {
                continue;
            };
            let area = w * h;
            let mut best: Option<(f64, f64, Rect)> = None;
            for f in FRACTIONS {
                *visits += 1;
                let p = point_at(&e.route, f);
                let b = Rect {
                    x: p.x - w / 2.0,
                    y: p.y - h / 2.0,
                    w,
                    h,
                };
                let on_labels: f64 = boxes
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != o)
                    .filter_map(|(_, other)| other.as_ref())
                    .map(|other| shared(&b, other))
                    .sum();
                let on_cards: f64 = cards.iter().map(|c| shared(&b, c)).sum();
                let cost = OVERLAP_WEIGHT * on_labels
                    + on_cards
                    + OFF_MIDDLE_WEIGHT * area * (f - 0.5).abs();
                if best.is_none_or(|(c, _, _)| cost < c) {
                    best = Some((cost, f, b));
                }
            }
            if let Some((_, f, b)) = best {
                if let Some(slot) = out.get_mut(j) {
                    moved |= pass > 0 && (*slot - f).abs() > f64::EPSILON;
                    *slot = f;
                }
                if let Some(slot) = boxes.get_mut(o) {
                    *slot = Some(b);
                }
            }
        }
        if pass > 0 && !moved {
            break;
        }
    }
    out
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
