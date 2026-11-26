//! Key presses from GPUI to the window's keyboard map (`gitaverse_ui_model::handle_key`, the
//! port of `state/keyboard.ts`).
//!
//! In TS every key press reached one `window` listener, wherever focus was. The overlays hold
//! focus while they are open (the palette's query, a dialog's fields), so they pass the keys
//! they receive to the same handler and stop the event once it is handled; everything else
//! bubbles on to `gitaverse-desktop`'s window handler, which calls the same function. The key
//! names are translated to the DOM names the map expects (`Enter`, `ArrowDown`, `A`).

use gitaverse_ui_model::{AppStore, KeyInput, handle_key};
use gpui::{App, KeyDownEvent, Keystroke, Window};

/// The DOM key name of a GPUI key (`enter` is `Enter`, `up` is `ArrowUp`, `a` with Shift is
/// `A`); keys the keyboard map never names (function keys) keep their GPUI name.
fn dom_key(keystroke: &Keystroke) -> String {
    let named = match keystroke.key.as_str() {
        "enter" => Some("Enter"),
        "escape" => Some("Escape"),
        "up" => Some("ArrowUp"),
        "down" => Some("ArrowDown"),
        "left" => Some("ArrowLeft"),
        "right" => Some("ArrowRight"),
        "tab" => Some("Tab"),
        "space" => Some(" "),
        "backspace" => Some("Backspace"),
        "delete" => Some("Delete"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" => Some("PageUp"),
        "pagedown" => Some("PageDown"),
        _ => None,
    };
    if let Some(name) = named {
        return name.to_owned();
    }
    let key = keystroke.key.as_str();
    // A printable key: the character it types (Shift applied), else the key itself.
    match keystroke.key_char.as_deref() {
        Some(c) if c.chars().count() == 1 && !keystroke.modifiers.control => c.to_owned(),
        _ if keystroke.modifiers.shift && key.chars().count() == 1 => key.to_uppercase(),
        _ => key.to_owned(),
    }
}

/// The key press as the keyboard map's [`KeyInput`]; `typing` says that focus is in a text
/// field (TS `isTyping(target)`).
pub fn key_input(keystroke: &Keystroke, typing: bool) -> KeyInput {
    KeyInput {
        key: dom_key(keystroke),
        ctrl_key: keystroke.modifiers.control,
        meta_key: keystroke.modifiers.platform,
        shift_key: keystroke.modifiers.shift,
        alt_key: keystroke.modifiers.alt,
        typing,
        on_control: false,
    }
}

/// Runs the window's keyboard map for a key that reached an overlay and stops the event when
/// the map handled it (TS `preventDefault`), moved focus out of a field (TS `blur`), or when it
/// was Escape, which always closes what the overlay showed. Returns whether the event stopped.
pub fn dispatch_key(
    store: &AppStore,
    event: &KeyDownEvent,
    typing: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let input = key_input(&event.keystroke, typing);
    let escape = input.key == "Escape";
    let outcome = handle_key(store, &input);
    if outcome.blur {
        window.blur(cx);
    }
    let stop = outcome.prevent_default || outcome.blur || escape;
    if stop {
        cx.stop_propagation();
    }
    stop
}

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::*;

    fn input(key: &str) -> KeyInput {
        key_input(&Keystroke::parse(key).unwrap(), false)
    }

    #[test]
    fn named_keys_take_their_dom_names() {
        assert_eq!(input("enter").key, "Enter");
        assert_eq!(input("escape").key, "Escape");
        assert_eq!(input("up").key, "ArrowUp");
        assert_eq!(input("down").key, "ArrowDown");
        assert_eq!(input("left").key, "ArrowLeft");
        assert_eq!(input("right").key, "ArrowRight");
        assert_eq!(input("tab").key, "Tab");
        assert_eq!(input("space").key, " ");
        assert_eq!(input("f5").key, "f5");
    }

    #[test]
    fn printable_keys_and_modifiers() {
        let p = input("ctrl-p");
        assert_eq!(p.key, "p");
        assert!(p.ctrl_key && !p.shift_key && !p.meta_key && !p.alt_key);
        let z = input("ctrl-shift-z");
        assert_eq!(z.key.to_lowercase(), "z");
        assert!(z.ctrl_key && z.shift_key);
        assert_eq!(input("shift-a").key, "A");
        assert_eq!(input("alt-up").key, "ArrowUp");
        assert!(input("alt-up").alt_key);
        assert!(input("cmd-p").meta_key);
        assert_eq!(input("ctrl-/").key, "/");
        assert!(key_input(&Keystroke::parse("r").unwrap(), true).typing);
    }
}
