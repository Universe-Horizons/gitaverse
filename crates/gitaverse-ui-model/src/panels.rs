//! The three panels around the graph (Rust addition): what they are called, their keys, and
//! which of them the active tab has. Hiding, showing and resizing them are store actions
//! ([`AppStore::toggle_panel`], [`AppStore::set_panel_size`]).
//!
//! Architecture draws its outline and its details in the places of the left and the right
//! panel, so they answer to the same names, keys and widths; it has no bottom pane.
//!
//! [`AppStore::toggle_panel`]: crate::AppStore::toggle_panel
//! [`AppStore::set_panel_size`]: crate::AppStore::set_panel_size

use crate::state::{AppState, TabKind};

/// Why the bottom pane's button is off while Architecture is shown.
pub const NO_BOTTOM_PANE: &str = "Architecture has no bottom pane";

/// A panel around the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel {
    /// The refs panel; the outline while Architecture is shown.
    Left,
    /// The pane below the graph: Diff, Impact, Gained / lost, Review tour, the merge tool.
    Bottom,
    /// The details panel; the part's details while Architecture is shown.
    Right,
}

impl Panel {
    /// What it is called inside a sentence.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Left => "left panel",
            Self::Bottom => "bottom pane",
            Self::Right => "right panel",
        }
    }

    /// The key that hides and shows it.
    pub const fn keys(self) -> &'static str {
        match self {
            Self::Left => "Ctrl+J",
            Self::Bottom => "Ctrl+L",
            Self::Right => "Ctrl+K",
        }
    }

    /// [`Panel::keys`] as assistive technology reads them.
    pub const fn aria_keys(self) -> &'static str {
        match self {
            Self::Left => "Control+J",
            Self::Bottom => "Control+L",
            Self::Right => "Control+K",
        }
    }

    /// The name of its divider, whose value is the size.
    pub const fn size_name(self) -> &'static str {
        match self {
            Self::Left => "Left panel width",
            Self::Bottom => "Bottom pane height",
            Self::Right => "Right panel width",
        }
    }

    /// The name of the button that hides it (`open`) or shows it: `Hide the left panel`.
    pub fn toggle_name(self, open: bool) -> String {
        let verb = if open { "Hide" } else { "Show" };
        format!("{verb} the {}", self.name())
    }

    /// That button's tooltip: `Hide the left panel (Ctrl+J)`.
    pub fn toggle_title(self, open: bool) -> String {
        format!("{} ({})", self.toggle_name(open), self.keys())
    }
}

impl AppState {
    /// Whether `panel` is open on the active tab; `None` where the tab has no such panel: the
    /// start screen, a folder without git and Imagination have none, Architecture has no
    /// bottom pane.
    pub fn panel_open(&self, panel: Panel) -> Option<bool> {
        if let Some(arch) = self.active_architecture().filter(|v| v.shown) {
            return match panel {
                Panel::Left => Some(arch.outline_open),
                Panel::Bottom => None,
                Panel::Right => Some(self.right_open),
            };
        }
        if self.active_tab()?.kind != TabKind::Repo {
            return None;
        }
        Some(match panel {
            Panel::Left => self.left_open,
            Panel::Bottom => self.bottom_open,
            Panel::Right => self.right_open,
        })
    }

    /// The size chosen for `panel` in pixels at 100 % text size; `None` for the automatic one.
    pub const fn panel_size(&self, panel: Panel) -> Option<f32> {
        match panel {
            Panel::Left => self.left_width,
            Panel::Bottom => self.bottom_height,
            Panel::Right => self.right_width,
        }
    }
}
