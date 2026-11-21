//! Imagination's canvas keys (Rust addition), in the spirit of Sketchbook.
//!
//! These keys act only while an Imagination tab's view has keyboard focus: the view
//! (`gitaverse-ui-imagination`) translates its key presses with [`command`], runs the
//! [`Command`] and stops the key, so the window's map ([`handle_key`](super::handle_key)) never
//! sees it. Keys the canvas does not use go on to the window's map, which on an Imagination tab
//! keeps only the window-wide shortcuts (palette, sheet, tabs). The shortcut sheet lists
//! [`SHORTCUTS`] as its Imagination group.

/// Opens (or focuses) the active repository's Imagination tab, in the window's map ("D" for
/// drawing; GPUI Kit binds Ctrl+Shift+I to its element inspector everywhere).
pub const OPEN_KEYS: &str = "Ctrl Shift D";
/// [`OPEN_KEYS`] as `aria-keyshortcuts` writes it.
pub const OPEN_ARIA_KEYS: &str = "Control+Shift+D";

/// The canvas brushes, as the keys name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Brush {
    /// P.
    Pencil,
    /// N: the ink pen.
    Ink,
    /// M.
    Marker,
    /// A: the soft airbrush.
    Airbrush,
    /// E.
    Eraser,
}

/// The modifier keys held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    /// Control (Command on macOS).
    pub ctrl: bool,
    /// Shift.
    pub shift: bool,
    /// Alt (Option).
    pub alt: bool,
}

/// What a key does on the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    /// B: the brush tool; again: the next brush (pencil, ink pen, marker, airbrush).
    Brush,
    /// A specific brush.
    Select(Brush),
    /// I: the eyedropper (holding Alt picks too, outside the map).
    Eyedropper,
    /// G: the paint bucket (flood fill).
    Fill,
    /// H: the drawing's git history (show or hide the panel).
    History,
    /// V: the hand tool (drag to pan); again: back to the tool before it.
    Hand,
    /// Z: the zoom tool (tap to zoom in, drag up or right to zoom); again: back.
    ZoomTool,
    /// R: the rotate tool (drag around the centre; tap to reset); again: back.
    RotateTool,
    /// 1: zoom to 100 %.
    ActualSize,
    /// Ctrl+Z.
    Undo,
    /// Ctrl+Shift+Z or Ctrl+Y.
    Redo,
    /// Ctrl+= (or Ctrl++).
    ZoomIn,
    /// Ctrl+-.
    ZoomOut,
    /// F or Ctrl+0.
    Fit,
    /// 0.
    ResetRotation,
    /// Y: the Y-axis symmetry ruler.
    Symmetry,
    /// [.
    SizeDown,
    /// ].
    SizeUp,
    /// Ctrl+Shift+N.
    NewLayer,
    /// Ctrl+S.
    Save,
    /// Escape: cancel the stroke, or back to the gallery.
    Escape,
    /// Page Up: the previous page of the drawing.
    PreviousPage,
    /// Page Down: the next page.
    NextPage,
    /// Home: the first page.
    FirstPage,
    /// End: the last page.
    LastPage,
    /// Ctrl+Enter: a new page after the current one.
    NewPage,
    /// Ctrl+Shift+P: open or close the page overview.
    TogglePages,
    /// Ctrl+G: group the selected layers.
    Group,
    /// Ctrl+Shift+G: ungroup the selected group.
    Ungroup,
    /// Ctrl+E: merge the active layer into the one below.
    MergeDown,
}

/// The command for a key press on the canvas (`key` as GPUI names it: `"b"`, `"z"`, `"["`,
/// `"escape"`); `None` lets the key go on to the window.
pub fn command(key: &str, m: Mods) -> Option<Command> {
    let key = key.to_ascii_lowercase();
    if m.ctrl {
        return match (key.as_str(), m.shift) {
            ("z", false) => Some(Command::Undo),
            ("z", true) | ("y", false) => Some(Command::Redo),
            ("=" | "+", _) => Some(Command::ZoomIn),
            ("-", _) => Some(Command::ZoomOut),
            ("0", false) => Some(Command::Fit),
            ("n", true) => Some(Command::NewLayer),
            ("s", false) => Some(Command::Save),
            ("enter", false) => Some(Command::NewPage),
            ("p", true) => Some(Command::TogglePages),
            ("g", false) => Some(Command::Group),
            ("g", true) => Some(Command::Ungroup),
            ("e", false) => Some(Command::MergeDown),
            _ => None,
        };
    }
    if m.alt {
        return None;
    }
    if m.shift && matches!(key.as_str(), "pageup" | "pagedown" | "home" | "end") {
        return None;
    }
    match key.as_str() {
        "b" => Some(Command::Brush),
        "p" => Some(Command::Select(Brush::Pencil)),
        "n" => Some(Command::Select(Brush::Ink)),
        "m" => Some(Command::Select(Brush::Marker)),
        "a" => Some(Command::Select(Brush::Airbrush)),
        "e" => Some(Command::Select(Brush::Eraser)),
        "i" => Some(Command::Eyedropper),
        "g" => Some(Command::Fill),
        "h" => Some(Command::History),
        "v" => Some(Command::Hand),
        "z" => Some(Command::ZoomTool),
        "r" => Some(Command::RotateTool),
        "1" => Some(Command::ActualSize),
        "f" => Some(Command::Fit),
        "0" => Some(Command::ResetRotation),
        "y" => Some(Command::Symmetry),
        "[" => Some(Command::SizeDown),
        "]" => Some(Command::SizeUp),
        "escape" => Some(Command::Escape),
        "pageup" => Some(Command::PreviousPage),
        "pagedown" => Some(Command::NextPage),
        "home" => Some(Command::FirstPage),
        "end" => Some(Command::LastPage),
        _ => None,
    }
}

/// The Imagination group of the shortcut sheet: keys and what they do.
pub const SHORTCUTS: [(&str, &str); 19] = [
    (OPEN_KEYS, "Open Imagination"),
    ("B · P N M A", "Brush · pencil, ink, marker, airbrush"),
    ("E / I", "Eraser / eyedropper"),
    ("G", "Paint bucket (fill)"),
    ("H", "History of the drawing"),
    ("[ / ]", "Smaller / larger brush"),
    ("V / Z / R", "Hand / zoom / rotate tool (again: back)"),
    ("Space drag", "Pan (Shift: rotate)"),
    ("F / 1 / 0", "Fit / 100% / reset rotation"),
    ("Pen buttons", "Lower: pan · upper: zoom"),
    ("Y", "Symmetry ruler"),
    ("Ctrl Shift N", "New layer"),
    (
        "PgUp / PgDn · Home / End",
        "Previous / next · first / last page",
    ),
    ("Ctrl Enter", "New page"),
    ("Ctrl Shift P", "Page overview"),
    ("Ctrl G / Ctrl Shift G", "Group / ungroup layers"),
    ("Ctrl E", "Merge layer down"),
    ("Ctrl S", "Save now"),
    ("Esc", "Back to the gallery"),
];

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
    };
    const CTRL_SHIFT: Mods = Mods {
        ctrl: true,
        shift: true,
        alt: false,
    };

    #[test]
    fn sketchbook_keys() {
        let none = Mods::default();
        assert_eq!(command("b", none), Some(Command::Brush));
        assert_eq!(command("E", none), Some(Command::Select(Brush::Eraser)));
        assert_eq!(command("i", none), Some(Command::Eyedropper));
        assert_eq!(command("g", none), Some(Command::Fill));
        assert_eq!(command("H", none), Some(Command::History));
        assert_eq!(command("z", CTRL), Some(Command::Undo));
        assert_eq!(command("z", CTRL_SHIFT), Some(Command::Redo));
        assert_eq!(command("y", CTRL), Some(Command::Redo));
        assert_eq!(command("y", none), Some(Command::Symmetry));
        assert_eq!(command("0", CTRL), Some(Command::Fit));
        assert_eq!(command("0", none), Some(Command::ResetRotation));
        assert_eq!(command("]", none), Some(Command::SizeUp));
        assert_eq!(command("n", CTRL_SHIFT), Some(Command::NewLayer));
        assert_eq!(command("s", CTRL), Some(Command::Save));
        assert_eq!(command("escape", none), Some(Command::Escape));
        assert_eq!(command("v", none), Some(Command::Hand));
        assert_eq!(command("Z", none), Some(Command::ZoomTool));
        assert_eq!(command("r", none), Some(Command::RotateTool));
        assert_eq!(command("1", none), Some(Command::ActualSize));
        assert_eq!(
            command("z", CTRL),
            Some(Command::Undo),
            "Ctrl+Z still undoes"
        );
        assert_eq!(command("q", none), None);
        assert_eq!(command("b", Mods { alt: true, ..none }), None);
    }

    #[test]
    fn page_and_group_keys() {
        let none = Mods::default();
        assert_eq!(command("pageup", none), Some(Command::PreviousPage));
        assert_eq!(command("pagedown", none), Some(Command::NextPage));
        assert_eq!(command("home", none), Some(Command::FirstPage));
        assert_eq!(command("end", none), Some(Command::LastPage));
        assert_eq!(
            command(
                "end",
                Mods {
                    shift: true,
                    ..none
                }
            ),
            None,
            "Shift+End is not a page key"
        );
        assert_eq!(command("enter", CTRL), Some(Command::NewPage));
        assert_eq!(command("enter", none), None);
        assert_eq!(command("p", CTRL_SHIFT), Some(Command::TogglePages));
        assert_eq!(command("g", CTRL), Some(Command::Group));
        assert_eq!(command("G", CTRL_SHIFT), Some(Command::Ungroup));
        assert_eq!(command("e", CTRL), Some(Command::MergeDown));
        assert_eq!(
            command("g", none),
            Some(Command::Fill),
            "G alone stays the bucket"
        );
        assert_eq!(command("e", none), Some(Command::Select(Brush::Eraser)));
        assert_eq!(command("p", CTRL), None, "Ctrl+P still opens the palette");
    }

    /// The window-wide shortcuts reach the window from the canvas: the canvas map leaves them
    /// alone.
    #[test]
    fn window_shortcuts_pass_through_the_canvas() {
        // Ctrl+Enter commits on a repository tab only; on an Imagination tab it is New page.
        for key in ["p", "/", "t", "1", "9", "i", "o", "j", "k", "f", "b"] {
            assert_eq!(command(key, CTRL), None, "Ctrl+{key}");
        }
        assert_eq!(command("d", CTRL_SHIFT), None, "Ctrl+Shift+D");
    }

    #[test]
    fn the_sheet_starts_with_the_open_shortcut() {
        assert_eq!(SHORTCUTS[0], ("Ctrl Shift D", "Open Imagination"));
        assert_eq!(SHORTCUTS.len(), 19);
        assert!(SHORTCUTS.contains(&("Ctrl E", "Merge layer down")));
        assert!(
            SHORTCUTS
                .iter()
                .all(|(k, d)| !k.is_empty() && !d.is_empty())
        );
    }
}
