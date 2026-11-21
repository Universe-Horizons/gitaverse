//! The editor's keys. The map itself (which key does what) is
//! `gitaverse_ui_model::keyboard::imagination`, next to the window's map, so the shortcut sheet
//! lists it (rust-coding-standards.md §15.3); this module turns its commands into the editor's
//! own, whose brushes are [`BrushKind`]s, and holds the brush cycle of B.
//!
//! The view runs these keys only while it has keyboard focus, and stops each key it runs, so
//! the window's map never sees it.

use gitaverse_ui_model::keyboard::imagination::{self as map, Brush};

use crate::model::BrushKind;

pub use gitaverse_ui_model::keyboard::imagination::Mods;

/// What a key (or a button) does in the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Choose the brush tool: the last brush, or the next one when a brush is already chosen.
    Brush,
    /// Choose a specific brush.
    Select(BrushKind),
    /// The eyedropper.
    Eyedropper,
    /// The paint bucket.
    Fill,
    /// Show or hide the drawing's history.
    History,
    /// The hand tool, or back to the tool before it when it is in the hand.
    Hand,
    /// The zoom tool, or back.
    ZoomTool,
    /// The rotate tool, or back.
    RotateTool,
    /// Zoom to 100 % around the view centre.
    ActualSize,
    /// Zoom to `percent` % around the view centre (the zoom menu).
    ZoomTo(u16),
    /// Show or hide the navigation puck.
    TogglePuck,
    /// Undo.
    Undo,
    /// Redo.
    Redo,
    /// Zoom in around the view centre.
    ZoomIn,
    /// Zoom out around the view centre.
    ZoomOut,
    /// Fit the canvas to the view.
    Fit,
    /// Clear the rotation.
    ResetRotation,
    /// Toggle the Y-axis symmetry ruler.
    Symmetry,
    /// Smaller brush.
    SizeDown,
    /// Larger brush.
    SizeUp,
    /// Add a layer.
    NewLayer,
    /// Save now.
    Save,
    /// Cancel the stroke, or leave the editor.
    Escape,
    /// Show the previous page.
    PreviousPage,
    /// Show the next page.
    NextPage,
    /// Show the first page.
    FirstPage,
    /// Show the last page.
    LastPage,
    /// Add a page after the current one.
    NewPage,
    /// Open or close the page overview.
    TogglePages,
    /// Group the selected layers.
    Group,
    /// Ungroup the selected group.
    Ungroup,
    /// Merge the active layer down.
    MergeDown,
}

impl From<Brush> for BrushKind {
    fn from(b: Brush) -> Self {
        match b {
            Brush::Pencil => Self::Pencil,
            Brush::Ink => Self::Ink,
            Brush::Marker => Self::Marker,
            Brush::Airbrush => Self::Airbrush,
            Brush::Eraser => Self::Eraser,
        }
    }
}

impl From<map::Command> for Command {
    fn from(c: map::Command) -> Self {
        match c {
            map::Command::Brush => Self::Brush,
            map::Command::Select(b) => Self::Select(b.into()),
            map::Command::Eyedropper => Self::Eyedropper,
            map::Command::Fill => Self::Fill,
            map::Command::History => Self::History,
            map::Command::Hand => Self::Hand,
            map::Command::ZoomTool => Self::ZoomTool,
            map::Command::RotateTool => Self::RotateTool,
            map::Command::ActualSize => Self::ActualSize,
            map::Command::Undo => Self::Undo,
            map::Command::Redo => Self::Redo,
            map::Command::ZoomIn => Self::ZoomIn,
            map::Command::ZoomOut => Self::ZoomOut,
            map::Command::Fit => Self::Fit,
            map::Command::ResetRotation => Self::ResetRotation,
            map::Command::Symmetry => Self::Symmetry,
            map::Command::SizeDown => Self::SizeDown,
            map::Command::SizeUp => Self::SizeUp,
            map::Command::NewLayer => Self::NewLayer,
            map::Command::Save => Self::Save,
            map::Command::Escape => Self::Escape,
            map::Command::PreviousPage => Self::PreviousPage,
            map::Command::NextPage => Self::NextPage,
            map::Command::FirstPage => Self::FirstPage,
            map::Command::LastPage => Self::LastPage,
            map::Command::NewPage => Self::NewPage,
            map::Command::TogglePages => Self::TogglePages,
            map::Command::Group => Self::Group,
            map::Command::Ungroup => Self::Ungroup,
            map::Command::MergeDown => Self::MergeDown,
        }
    }
}

/// The command for a key press (`key` as GPUI names it: `"b"`, `"z"`, `"["`, `"escape"`).
pub fn command(key: &str, m: Mods) -> Option<Command> {
    map::command(key, m).map(Command::from)
}

/// The brush after `current` when B is pressed again (the eraser is not in the cycle).
pub fn next_brush(current: BrushKind) -> BrushKind {
    match current {
        BrushKind::Pencil => BrushKind::Ink,
        BrushKind::Ink => BrushKind::Marker,
        BrushKind::Marker => BrushKind::Airbrush,
        BrushKind::Airbrush | BrushKind::Eraser => BrushKind::Pencil,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_map_drives_the_editor_commands() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        assert_eq!(command("b", none), Some(Command::Brush));
        assert_eq!(command("E", none), Some(Command::Select(BrushKind::Eraser)));
        assert_eq!(command("n", none), Some(Command::Select(BrushKind::Ink)));
        assert_eq!(command("g", none), Some(Command::Fill));
        assert_eq!(command("h", none), Some(Command::History));
        assert_eq!(command("v", none), Some(Command::Hand));
        assert_eq!(command("z", none), Some(Command::ZoomTool));
        assert_eq!(command("r", none), Some(Command::RotateTool));
        assert_eq!(command("1", none), Some(Command::ActualSize));
        assert_eq!(command("z", ctrl), Some(Command::Undo));
        assert_eq!(command("q", none), None);
        assert_eq!(command("p", ctrl), None, "Ctrl+P reaches the window");
        let ctrl_shift = Mods {
            shift: true,
            ..ctrl
        };
        assert_eq!(command("pagedown", none), Some(Command::NextPage));
        assert_eq!(command("pageup", none), Some(Command::PreviousPage));
        assert_eq!(command("home", none), Some(Command::FirstPage));
        assert_eq!(command("end", none), Some(Command::LastPage));
        assert_eq!(command("enter", ctrl), Some(Command::NewPage));
        assert_eq!(command("p", ctrl_shift), Some(Command::TogglePages));
        assert_eq!(command("g", ctrl), Some(Command::Group));
        assert_eq!(command("g", ctrl_shift), Some(Command::Ungroup));
        assert_eq!(command("e", ctrl), Some(Command::MergeDown));
    }

    #[test]
    fn b_cycles_the_brushes_without_the_eraser() {
        let mut b = BrushKind::Pencil;
        let mut seen = vec![b];
        for _ in 0..3 {
            b = next_brush(b);
            seen.push(b);
        }
        assert_eq!(
            seen,
            [
                BrushKind::Pencil,
                BrushKind::Ink,
                BrushKind::Marker,
                BrushKind::Airbrush
            ]
        );
        assert_eq!(next_brush(BrushKind::Airbrush), BrushKind::Pencil);
        assert_eq!(next_brush(BrushKind::Eraser), BrushKind::Pencil);
    }
}
