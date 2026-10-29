//! Text that assistive technology can read.
//!
//! GPUI reports an element to the accessibility tree only when it has an element id and a role
//! (gpui-pre 0.3.9, `_accessibility.rs`), so a plain text child is invisible to a screen
//! reader: the TS DOM exposed every text node, the GPUI port exposes only what these helpers
//! (or an interactive element's `aria_label`) name. Use them for text a user needs to hear that
//! is not already the name of an interactive element: the selected commit's message and
//! author, the status bar, section headings, dialog bodies, toast hints, diff headers.
//!
//! The id must be unique among the elements under the nearest ancestor with an id (GPUI's
//! global id); derive it from what the text describes (`commit-summary`, `status-branch`).

use gpui::accesskit::Live;
use gpui::{
    Div, ElementId, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement, div,
};

/// A text node (`Role::Label`) named by its text: `text` is drawn and read.
pub fn static_text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    labelled(id, text.clone()).child(text)
}

/// A container read as one text (`Role::Label` named `name`): for a line built from several
/// styled pieces (`+1,900 −120 Large`) or a picture with a meaning. Its children are drawn as
/// given and the name stands for them.
///
/// The text is both the label and the value: AccessKit names a `Label` node by its value
/// (`label_comes_from_value`, as GPUI's own `Text` element does), and other roles by the label,
/// so a caller may switch the role (`Role::Status`) and keep the name.
pub fn labelled(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Stateful<Div> {
    let name = name.into();
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(name.clone())
        .aria_value(name)
}

/// A heading (`Role::Heading` at `level`, named by its text), for section titles such as the
/// working changes' "Unstaged 5".
pub fn heading(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    level: usize,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Heading)
        .aria_level(level)
        .aria_label(name)
}

/// Makes `element` a live region: a screen reader announces its name when it appears and when
/// the name changes (AT-SPI `object:announcement`, UI Automation notifications). A `Status` or
/// `Alert` role alone is not announced: AccessKit only announces nodes whose `live` property is
/// set, and GPUI has no builder for it (gpui-pre 0.3.9), so this sets it on the element's own
/// node through `a11y_synthetic_children`, which the element must not use for anything else.
/// `assertive` interrupts the reader (errors); otherwise it waits for a pause (`Polite`).
///
/// Descendants inherit the setting, and each is announced too when it appears: put it on the
/// text to announce (a [`static_text`]), not on a container with buttons.
pub fn announced<E: StatefulInteractiveElement>(element: E, assertive: bool) -> E {
    let live = if assertive {
        Live::Assertive
    } else {
        Live::Polite
    };
    element.a11y_synthetic_children(move |tree| tree.parent_node().set_live(live))
}
