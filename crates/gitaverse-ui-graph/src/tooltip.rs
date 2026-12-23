//! Where the commit tooltip floats (TS `tooltipPosition` of `Universe.tsx`) and what it shows.
//!
//! The tooltip is the graph's own card (`.tooltip`): it floats beside the hovered star in window
//! coordinates, above every panel (TS: a `position: fixed` portal on `document.body`; here a
//! deferred, anchored element), after [`gitaverse_ui_theme::widgets::GRAPH_TIP_DELAY`].

use gitaverse_ui_model::AppState;
use gitaverse_ui_model::demo::{DEMO_NOW, churn, relative_date, short_sha};
use gitaverse_ui_model::graph::{churn_known, fmt_thousands, is_merge};

/// Width of the tooltip card (TS `TIP_WIDTH`, `.tooltip { width: 280px }`).
pub const TIP_WIDTH: f32 = 280.0;
/// The height the placement assumes (TS `TIP_HEIGHT`).
pub const TIP_HEIGHT: f32 = 118.0;
/// Gap between the star and the card (TS `gap`).
const TIP_GAP: f32 = 12.0;
/// The card keeps this far from the window edges.
const TIP_MARGIN: f32 = 8.0;

/// What a tooltip of the graph is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TipOf {
    /// The commit whose star is pointed at.
    Commit(String),
    /// The branch whose line is pointed at: its name and how it stands.
    Line(String),
}

/// Where the hovered star is on screen, in window pixels (TS `TipAnchor`).
#[derive(Debug, Clone, PartialEq)]
pub struct TipAnchor {
    /// What it is about.
    pub of: TipOf,
    /// Left edge of the star.
    pub left: f32,
    /// Right edge of the star.
    pub right: f32,
    /// Top edge of the star.
    pub top: f32,
    /// Bottom edge of the star.
    pub bottom: f32,
}

/// The placement of the card in window pixels (TS: the `fixed` style `tooltipPosition`
/// returned).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TipPosition {
    /// Left edge.
    pub left: f32,
    /// Top edge.
    pub top: f32,
    /// Width ([`TIP_WIDTH`]).
    pub width: f32,
}

/// Right of the star if it fits, else left; vertically centred on it, kept inside the window
/// (TS `tooltipPosition`, with the window size `vw` × `vh` passed in).
pub fn tooltip_position(a: &TipAnchor, vw: f32, vh: f32) -> TipPosition {
    let left = if a.right + TIP_GAP + TIP_WIDTH <= vw - TIP_MARGIN {
        a.right + TIP_GAP
    } else {
        TIP_MARGIN.max(a.left - TIP_GAP - TIP_WIDTH)
    };
    let mid = f32::midpoint(a.top, a.bottom);
    let top = TIP_MARGIN
        .max(mid - TIP_HEIGHT / 2.0)
        .min(vh - TIP_HEIGHT - TIP_MARGIN);
    TipPosition {
        left,
        top,
        width: TIP_WIDTH,
    }
}

/// The size line of the card.
#[derive(Debug, Clone, PartialEq)]
pub enum TipChurn {
    /// `merge commit` or `counting changes…`, muted.
    Note(String),
    /// Lines added and removed and files changed.
    Lines {
        /// `+1,900`.
        add: String,
        /// `−240`.
        del: String,
        /// Share of added lines in the bar, 0 to 1.
        add_share: f32,
        /// Share of removed lines in the bar, 0 to 1.
        del_share: f32,
        /// `3 files`.
        files: String,
    },
}

/// What the card shows for a commit (TS: the JSX of the `tip`).
#[derive(Debug, Clone, PartialEq)]
pub struct TipContent {
    /// Summary line.
    pub msg: String,
    /// Author initials for the avatar.
    pub initials: String,
    /// Avatar colour (a CSS colour string).
    pub author_color: String,
    /// `Lena Fischer · 2 days ago`.
    pub byline: String,
    /// The size line.
    pub churn: TipChurn,
    /// `abc1234 · develop`.
    pub footer: String,
}

impl TipContent {
    /// Everything the card says, in reading order (its accessible name).
    pub fn text(&self) -> String {
        let size = match &self.churn {
            TipChurn::Note(note) => note.clone(),
            TipChurn::Lines {
                add, del, files, ..
            } => format!("{add} {del} {files}"),
        };
        format!("{}\n{}\n{}\n{}", self.msg, self.byline, size, self.footer)
    }
}

/// The card of commit `id`; `None` when it is not loaded. Dates are relative to the demo's
/// "now" for the demo repository (as TS, which always used `DEMO_NOW`) and to `now_ms` for a
/// real repository.
#[expect(
    clippy::cast_precision_loss,
    reason = "line counts are far below 2^24 in practice; the bar only needs a share"
)]
pub fn tip_content(s: &AppState, id: &str, now_ms: i64) -> Option<TipContent> {
    let c = s.commit(id)?;
    let loaded = s.loaded_churn(id);
    let ch = churn(c, loaded);
    let tot = (ch.add + ch.del).max(1) as f32;
    let au = s.author(&c.author);
    let now = if s.repo.is_some() { now_ms } else { DEMO_NOW };
    let churn_line = if is_merge(c) || !churn_known(c, loaded) {
        TipChurn::Note(
            if is_merge(c) {
                "merge commit"
            } else {
                "counting changes…"
            }
            .to_owned(),
        )
    } else {
        TipChurn::Lines {
            add: format!("+{}", fmt_thousands(ch.add)),
            del: format!("−{}", fmt_thousands(ch.del)),
            add_share: ch.add as f32 / tot,
            del_share: ch.del as f32 / tot,
            files: format!(
                "{} {}",
                ch.files,
                if ch.files == 1 { "file" } else { "files" }
            ),
        }
    };
    Some(TipContent {
        msg: c.shown_msg().to_owned(),
        initials: s.initials(&c.author),
        author_color: au.color,
        byline: format!("{} · {}", au.name, relative_date(c.ts, now)),
        churn: churn_line,
        footer: format!("{} · {}", short_sha(&c.id), s.lane_name(c.lane)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn star() -> TipAnchor {
        TipAnchor {
            of: TipOf::Commit("x".to_owned()),
            left: 500.0,
            right: 532.0,
            top: 200.0,
            bottom: 232.0,
        }
    }

    /// tooltip.test.ts `sits to the right of the star, vertically centred`.
    #[test]
    fn sits_to_the_right_of_the_star_vertically_centred() {
        let p = tooltip_position(&star(), 1440.0, 900.0);
        assert_eq!(p.left, 544.0);
        assert_eq!(p.top, 157.0);
        assert_eq!(p.width, TIP_WIDTH);
    }

    /// tooltip.test.ts `flips to the left near the right edge`.
    #[test]
    fn flips_to_the_left_near_the_right_edge() {
        let a = TipAnchor {
            left: 1300.0,
            right: 1332.0,
            ..star()
        };
        assert_eq!(
            tooltip_position(&a, 1440.0, 900.0).left,
            1300.0 - 12.0 - 280.0
        );
    }

    /// tooltip.test.ts `stays inside the window vertically`.
    #[test]
    fn stays_inside_the_window_vertically() {
        let high = TipAnchor {
            top: 0.0,
            bottom: 10.0,
            ..star()
        };
        assert_eq!(tooltip_position(&high, 1440.0, 900.0).top, 8.0);
        let low = TipAnchor {
            top: 890.0,
            bottom: 899.0,
            ..star()
        };
        assert_eq!(
            tooltip_position(&low, 1440.0, 900.0).top,
            900.0 - 118.0 - 8.0
        );
    }

    #[test]
    fn the_card_never_leaves_the_left_edge() {
        let a = TipAnchor {
            left: 100.0,
            right: 132.0,
            ..star()
        };
        // Neither side fits in a 400 px window: the card keeps an 8 px margin.
        assert_eq!(tooltip_position(&a, 400.0, 900.0).left, 8.0);
    }
}
