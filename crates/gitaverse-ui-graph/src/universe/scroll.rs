//! Where the view stands: bringing a row into view, the scrollbars, and scrolling while a pill is
//! dragged near an edge.

/// The shortest thumb, so that it can be grabbed in a long history.
const LEAST_THUMB: f64 = 24.0;
/// How near an edge the list starts to move under a dragged pill.
const EDGE: f64 = 36.0;
/// How far it moves per tick right at the edge.
const EDGE_STEP: f64 = 14.0;

/// The scroll that shows an item of `length` that starts at `start`: unchanged while all of it is
/// in view, else the one that centres it.
pub(super) fn centred(scroll: f64, start: f64, length: f64, view: f64) -> f64 {
    if start >= scroll && start + length <= scroll + view {
        scroll
    } else {
        start + length / 2.0 - view / 2.0
    }
}

/// The scroll that shows an item of `length` that starts at `start`: unchanged while all of it is
/// in view, else moved just as far as it takes, with `margin` beyond the item.
pub(super) fn nearest(scroll: f64, start: f64, length: f64, view: f64, margin: f64) -> f64 {
    let margin = margin.min((view - length) / 2.0).max(0.0);
    if start < scroll {
        start - margin
    } else if start + length > scroll + view {
        start + length + margin - view
    } else {
        scroll
    }
}

/// The scroll after the view's height went from `before` to `height`: a row that was in view stays
/// whole in view. One that was out of view stays there, because it was scrolled away.
pub(super) fn still_in_view(scroll: f64, top: f64, row: f64, before: f64, height: f64) -> f64 {
    let middle = top + row / 2.0;
    if (scroll..=scroll + before).contains(&middle) {
        scroll.max(top + row - height)
    } else {
        scroll
    }
}

/// A scrollbar's thumb.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Thumb {
    /// Its start on the track.
    pub(super) start: f64,
    /// Its length.
    pub(super) length: f64,
    /// The content pixels one pixel of the track stands for.
    pub(super) ratio: f64,
}

impl Thumb {
    /// The thumb on a track of `track` for a view of `view` on `content`; `None` when all of it is
    /// in view.
    pub(super) fn new(track: f64, view: f64, content: f64, scroll: f64) -> Option<Self> {
        let hidden = content - view;
        if hidden <= 0.5 || track <= LEAST_THUMB {
            return None;
        }
        let length = (track * view / content).max(LEAST_THUMB);
        let ratio = hidden / (track - length);
        Some(Self {
            start: scroll / ratio,
            length,
            ratio,
        })
    }
}

/// How far the list moves per tick while a pill is dragged at `y` of a view of `height`: up near
/// the top, down near the bottom, faster the nearer.
pub(super) fn edge_speed(y: f64, height: f64) -> f64 {
    let edge = EDGE.min(height / 4.0);
    if y < edge {
        -EDGE_STEP * (1.0 - (y / edge).max(0.0))
    } else if y > height - edge {
        EDGE_STEP * (1.0 - ((height - y) / edge).max(0.0))
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_in_view_stays_and_another_one_is_centred() {
        assert_eq!(centred(100.0, 100.0, 28.0, 300.0), 100.0);
        assert_eq!(centred(100.0, 372.0, 28.0, 300.0), 100.0);
        assert_eq!(centred(100.0, 373.0, 28.0, 300.0), 237.0);
        assert_eq!(centred(100.0, 72.0, 28.0, 300.0), -64.0);
    }

    #[test]
    fn a_star_out_of_view_moves_the_lanes_no_further_than_it_takes() {
        let to = |scroll, start| nearest(scroll, start, 20.0, 300.0, 40.0);
        assert_eq!(to(100.0, 100.0), 100.0);
        assert_eq!(to(100.0, 380.0), 100.0);
        assert_eq!(to(100.0, 381.0), 141.0);
        assert_eq!(to(100.0, 99.0), 59.0);
        // In a view hardly wider than the star there is no room for a margin.
        assert_eq!(nearest(0.0, 500.0, 20.0, 24.0, 40.0), 498.0);
    }

    #[test]
    fn a_lower_view_keeps_the_row_it_showed() {
        assert_eq!(still_in_view(0.0, 280.0, 28.0, 400.0, 200.0), 108.0);
        assert_eq!(still_in_view(0.0, 56.0, 28.0, 400.0, 200.0), 0.0);
        assert_eq!(still_in_view(0.0, 560.0, 28.0, 400.0, 200.0), 0.0);
    }

    #[test]
    fn a_thumb_reaches_both_ends_also_in_a_long_history() {
        assert_eq!(Thumb::new(300.0, 300.0, 300.0, 0.0), None);
        for content in [600.0, 2_800_000.0] {
            let end = Thumb::new(294.0, 300.0, content, content - 300.0).unwrap();
            assert!(end.length >= LEAST_THUMB);
            assert!((end.start + end.length - 294.0).abs() < 1e-6, "{content}");
            assert_eq!(Thumb::new(294.0, 300.0, content, 0.0).unwrap().start, 0.0);
        }
    }

    #[test]
    fn a_pill_near_an_edge_moves_the_list_and_faster_at_the_edge() {
        assert_eq!(edge_speed(150.0, 300.0), 0.0);
        assert_eq!(edge_speed(0.0, 300.0), -EDGE_STEP);
        assert_eq!(edge_speed(300.0, 300.0), EDGE_STEP);
        assert!(edge_speed(20.0, 300.0) > -EDGE_STEP && edge_speed(20.0, 300.0) < 0.0);
        // In a very low view the middle still rests.
        assert_eq!(edge_speed(30.0, 60.0), 0.0);
    }
}
