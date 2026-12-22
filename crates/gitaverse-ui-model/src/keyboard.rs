//! The window's keyboard map: the port of `apps/desktop/src/state/keyboard.ts` (the Keyboard
//! shortcuts sheet, Ctrl+/).
//!
//! [`KeyInput`] is a toolkit-neutral key press: `gitaverse-desktop` translates GPUI keystrokes
//! into it (DOM key names: `Enter`, `Escape`, `ArrowDown`, a printable character) and applies
//! the [`KeyOutcome`]. TS read the DOM event's `target` to know whether the user was typing in
//! a field; the caller says so with [`KeyInput::typing`] instead, and TS `target.blur()` is
//! [`KeyOutcome::blur`].
//!
//! Rust additions for moving around the graph from anywhere in the window (not while typing,
//! nor with a dialog or the palette open), following the vertical history: Down and Up or J and
//! K go to the row below and above, whatever its branch, and with Shift to the older and newer
//! commit of the same branch; Left and Right or H and L go to the lane beside it, at its commit
//! nearest in time; Home and End go to the selected branch's newest and oldest loaded commit,
//! Ctrl+Home and Ctrl+End to the graph's; Ctrl+G opens Go to branch (also while typing, like
//! Ctrl+P), and Ctrl+P while it is open switches the palette to commands.
//!
//! Rust addition: on an Imagination tab only the window-wide shortcuts act (the palette, the
//! sheet, tabs, opening and cloning); the repository's keys would act on a repository the tab
//! does not show. A folder tab (a folder without git) is the same: it has no repository. The canvas keys are [`imagination`], handled by the Imagination view while
//! it has focus.
//!
//! Rust addition (F-197): Ctrl+Shift+A shows and hides Architecture on a repository or folder
//! tab. While it is shown no repository key acts, as on a folder tab, and Ctrl+J and Ctrl+K hide
//! and show its outline and details, also on a folder tab.
//!
//! Rust addition: Ctrl+L hides and shows the bottom pane, also while typing; L alone goes to
//! the lane on the right. The three panel keys do nothing on a tab without the panel
//! ([`AppState::panel_open`](crate::state::AppState::panel_open)).

pub mod imagination;

use crate::fuzzy::{FUZZY_LIMIT, fuzzy_filter};
use crate::panels::Panel;
use crate::rebase::{action_for_key, move_item};
use crate::state::{Modal, PaletteMode, Selection, TabKind};
use crate::store::{AppStore, PaletteItem};
use crate::types::StageState;

/// A key press (TS `KeyInput`, the part of a `KeyboardEvent` the handler needs).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the modifier flags of a KeyboardEvent, field for field"
)]
pub struct KeyInput {
    /// The DOM key name: `a`, `A`, `/`, `1`, `Enter`, `Escape`, `ArrowUp`, ...
    pub key: String,
    /// Control held.
    pub ctrl_key: bool,
    /// Command (macOS) or Windows key held.
    pub meta_key: bool,
    /// Shift held.
    pub shift_key: bool,
    /// Alt (Option) held.
    pub alt_key: bool,
    /// Focus is in a text field, text area or select (TS `isTyping(target)`).
    pub typing: bool,
    /// Focus is on a control that acts on Enter itself (a lane row of the branch bar, marked
    /// with the [`ACTIVATES_ON_ENTER`] key context): Enter is left to it, so it neither
    /// commits nor opens folded work (Rust addition).
    pub on_control: bool,
}

/// The GPUI key context of a focusable control that acts on Enter itself (a lane row): the
/// window sets [`KeyInput::on_control`] while focus is inside one.
pub const ACTIVATES_ON_ENTER: &str = "ActivatesOnEnter";

impl KeyInput {
    /// A plain press of `key`.
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            ..Self::default()
        }
    }

    /// With Control.
    #[must_use]
    pub fn ctrl(mut self) -> Self {
        self.ctrl_key = true;
        self
    }

    /// With Command (Meta).
    #[must_use]
    pub fn meta(mut self) -> Self {
        self.meta_key = true;
        self
    }

    /// With Shift.
    #[must_use]
    pub fn shift(mut self) -> Self {
        self.shift_key = true;
        self
    }

    /// With Alt.
    #[must_use]
    pub fn alt(mut self) -> Self {
        self.alt_key = true;
        self
    }

    /// While focus is in a text field.
    #[must_use]
    pub fn typing(mut self) -> Self {
        self.typing = true;
        self
    }

    /// While focus is on a control that acts on Enter itself.
    #[must_use]
    pub fn on_control(mut self) -> Self {
        self.on_control = true;
        self
    }
}

/// What the caller does with the key event after [`handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KeyOutcome {
    /// The key was handled: stop its default action and propagation (TS `preventDefault`).
    pub prevent_default: bool,
    /// Move focus out of the text field (TS `target.blur()` on Escape while typing).
    pub blur: bool,
}

impl KeyOutcome {
    const HANDLED: Self = Self {
        prevent_default: true,
        blur: false,
    };
    const IGNORED: Self = Self {
        prevent_default: false,
        blur: false,
    };
}

/// The palette's entries for its query, best first (TS `paletteResults`): commands, or Go to
/// branch's branches, tags and merged work ([`PaletteMode`]).
pub fn palette_results(store: &AppStore) -> Vec<PaletteItem> {
    let s = store.state();
    let query = s.pq.clone();
    let items = match s.palette_mode {
        PaletteMode::Commands => store.palette_items(),
        PaletteMode::Branches => store.branch_items(),
    };
    fuzzy_filter(
        &items,
        &query,
        |it: &PaletteItem| it.label.as_str(),
        FUZZY_LIMIT,
    )
}

/// Handles a key press for the whole window (TS `handleKey`).
pub fn handle_key(store: &AppStore, e: &KeyInput) -> KeyOutcome {
    let s = store.state();
    let mods = e.meta_key || e.ctrl_key;
    let k = e.key.as_str();
    let kl = k.to_lowercase();
    let kl = kl.as_str();
    let typing = e.typing;
    // An Imagination tab or a folder without git: no repository to act on.
    let sketch = s
        .active_tab()
        .is_some_and(|t| matches!(t.kind, TabKind::Imagination | TabKind::Folder));
    // Architecture shown: the repository is not on screen, so its keys do nothing.
    let arch = s.architecture_shown();

    // Go to branch. On an Imagination tab Ctrl+G stays the canvas's "group layers".
    if mods && kl == "g" && !e.shift_key && !sketch && !arch {
        store.open_go_to_branch();
        return KeyOutcome::HANDLED;
    }
    if mods && kl == "p" && !e.shift_key {
        store.update(|s| {
            // Ctrl+P while Go to branch is open switches it to the commands.
            let to_commands = s.palette && s.palette_mode == PaletteMode::Branches;
            s.palette = to_commands || !s.palette;
            s.palette_mode = PaletteMode::Commands;
            s.pq.clear();
            s.p_idx = 0;
            true
        });
        return KeyOutcome::HANDLED;
    }
    if mods && k == "/" {
        store.open_shortcuts();
        return KeyOutcome::HANDLED;
    }
    if mods && e.shift_key && kl == "d" {
        store.open_imagination();
        return KeyOutcome::HANDLED;
    }
    if mods && e.shift_key && kl == "a" {
        store.toggle_architecture();
        return KeyOutcome::HANDLED;
    }
    if mods && kl == "f" && !e.shift_key && !sketch && !arch {
        store.focus_search();
        return KeyOutcome::HANDLED;
    }
    // The panels around the graph, or Architecture's outline and details in their places.
    // Ctrl+Shift+L is not one of them.
    let panel = match kl {
        "j" => Some(Panel::Left),
        "k" => Some(Panel::Right),
        "l" if !e.shift_key => Some(Panel::Bottom),
        _ => None,
    };
    if let Some(panel) = panel.filter(|_| mods) {
        return if store.toggle_panel(panel) {
            KeyOutcome::HANDLED
        } else {
            KeyOutcome::IGNORED
        };
    }
    if mods && kl == "b" && !sketch && !arch {
        store.new_branch_here();
        return KeyOutcome::HANDLED;
    }
    if mods && kl == "o" && !e.shift_key {
        store.spawn(store.pick_repository());
        return KeyOutcome::HANDLED;
    }
    if mods && kl == "o" && e.shift_key {
        store.open_modal(Modal::Clone);
        return KeyOutcome::HANDLED;
    }
    if mods && kl == "t" {
        store.new_tab();
        return KeyOutcome::HANDLED;
    }
    if mods && k.len() == 1 && matches!(k.as_bytes()[0], b'1'..=b'9') {
        let i = usize::from(k.as_bytes()[0] - b'1');
        if i < s.tabs.len() {
            store.activate_tab(i);
            return KeyOutcome::HANDLED;
        }
        return KeyOutcome::IGNORED;
    }
    if mods && k == "Enter" && !sketch && !arch {
        if e.shift_key {
            store.stage_all();
        }
        store.commit(false);
        return KeyOutcome::HANDLED;
    }
    if k == "Escape" {
        if store.close_all_overlays() {
            return KeyOutcome::IGNORED;
        }
        if typing {
            return KeyOutcome {
                prevent_default: false,
                blur: true,
            };
        }
        // A hidden merge tool stays as it is: there is nothing on screen to close.
        if s.bottom == crate::state::BottomPane::Merge && s.bottom_open && !arch {
            store.update(|s| {
                s.bottom = crate::state::BottomPane::Diff;
                true
            });
        }
        return KeyOutcome::IGNORED;
    }

    if s.palette {
        let items = palette_results(store);
        match k {
            "ArrowDown" => {
                let last = items.len().saturating_sub(1);
                store.update(|s| {
                    s.p_idx = last.min(s.p_idx + 1);
                    true
                });
                return KeyOutcome::HANDLED;
            }
            "ArrowUp" => {
                store.update(|s| {
                    s.p_idx = s.p_idx.saturating_sub(1);
                    true
                });
                return KeyOutcome::HANDLED;
            }
            "Enter" => {
                if let Some(it) = items.get(s.p_idx) {
                    store.run_palette_item(it);
                    return KeyOutcome::HANDLED;
                }
            }
            _ => {}
        }
        return KeyOutcome::IGNORED;
    }

    if sketch || arch {
        return KeyOutcome::IGNORED;
    }

    if mods && kl == "z" && !typing {
        if e.shift_key {
            store.redo();
        } else {
            store.undo();
        }
        return KeyOutcome::HANDLED;
    }

    if s.modal == Some(Modal::InteractiveRebase) && !typing {
        if let Some(action) = action_for_key(kl)
            && !mods
        {
            store.update(|s| {
                let focus = s.ir_focus;
                if let Some(item) = s.ir.get_mut(focus) {
                    item.action = action;
                }
                true
            });
            return KeyOutcome::HANDLED;
        }
        if k == "ArrowDown" || k == "ArrowUp" {
            let target = if k == "ArrowDown" {
                s.ir_focus.checked_add(1)
            } else {
                s.ir_focus.checked_sub(1)
            };
            if let Some(j) = target.filter(|j| *j < s.ir.len()) {
                let reorder = e.alt_key;
                store.update(|s| {
                    if reorder {
                        s.ir = move_item(&s.ir, s.ir_focus, j);
                    }
                    s.ir_focus = j;
                    true
                });
            }
            return KeyOutcome::HANDLED;
        }
        if k == "Enter" {
            store.run_interactive_rebase();
            return KeyOutcome::HANDLED;
        }
        return KeyOutcome::IGNORED;
    }

    if typing || s.modal.is_some() || s.confirm.is_some() {
        return KeyOutcome::IGNORED;
    }

    // The graph's ends first (Ctrl+Home/End), then the branch's.
    if mods && (k == "Home" || k == "End") {
        store.step_graph_end(k == "Home");
        return KeyOutcome::HANDLED;
    }
    if k == "Home" || k == "End" {
        store.step_branch_end(k == "Home");
        return KeyOutcome::HANDLED;
    }
    let down = kl == "j" || k == "ArrowDown";
    if down || kl == "k" || k == "ArrowUp" {
        if e.shift_key {
            store.step_branch(down);
        } else {
            store.step_row(down);
        }
        return KeyOutcome::HANDLED;
    }
    let right = kl == "l" || k == "ArrowRight";
    if (right || kl == "h" || k == "ArrowLeft") && !e.shift_key {
        store.step_lane(right);
        return KeyOutcome::HANDLED;
    }
    if (kl == "s" || kl == "u")
        && let Some(f) = s
            .sel_file
            .as_ref()
            .filter(|f| f.src == crate::state::FileSource::Wip)
    {
        store.set_stage(
            &f.p,
            if kl == "s" {
                StageState::Staged
            } else {
                StageState::Unstaged
            },
        );
        return KeyOutcome::HANDLED;
    }
    // A focused lane row acts on Enter itself (it goes to the lane's newest commit).
    if k == "Enter" && e.on_control {
        return KeyOutcome::IGNORED;
    }
    if k == "Enter" && s.sel == Selection::Wip {
        store.commit(false);
    }
    // Enter on a merge with folded work lists it in the details panel. Not handled: a focused
    // button (a folded commit's row) still acts on it.
    if k == "Enter"
        && let Some(id) = s.sel.commit_id().filter(|id| s.fold_at(id).is_some())
    {
        store.open_fold(id);
    }
    KeyOutcome::IGNORED
}

#[cfg(test)]
mod tests;
