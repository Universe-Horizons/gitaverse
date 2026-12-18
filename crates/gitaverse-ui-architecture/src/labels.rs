//! The words of controls and headings that `gitaverse_ui_model::architecture` does not hold
//! (ui-spec.md sections 2 to 7 and 15, written as the spec writes them). Every sentence and
//! every accessible name of a part, a link, a legend entry or a row comes from the view model;
//! these are the plain labels of buttons and section headings, kept in one place so that a
//! later move into the view model is one edit.

use gpui::Rgba;

/// The reading card's button (section 2.2).
pub(crate) const STOP: &str = "Stop";
/// The pane head's Export button (section 3).
pub(crate) const EXPORT: &str = "Export";
/// The cuts line's button: it shows the Overview's Coverage card (section 2.2).
pub(crate) const CUTS_DETAILS: &str = "Details";
/// The cuts line's dismiss button.
pub(crate) const DISMISS: &str = "Dismiss";
/// The legend's disclosure button (section 5.5).
pub(crate) const LEGEND: &str = "Legend";
/// The corner chip that shows every link's label (section 5).
pub(crate) const LABELS: &str = "Labels";
/// The corner button that fits the picture (section 5).
pub(crate) const FIT: &str = "Fit";
/// The zoom-in corner button's accessible name.
pub(crate) const ZOOM_IN: &str = "Zoom in";
/// The zoom-out corner button's accessible name.
pub(crate) const ZOOM_OUT: &str = "Zoom out";
/// The corner controls' group (the mock's "Zoom and labels").
pub(crate) const ZOOM_GROUP: &str = "Zoom and labels";
/// The thin bar's Motion chip (section 5).
pub(crate) const MOTION: &str = "Motion";
/// The Containers bar's Environment segments (section 5).
pub(crate) const ENVIRONMENT: &str = "Environment";
/// The first Environment segment and the first entry of the Of menu.
pub(crate) const ALL: &str = "All";
/// The Components bar's Of menu button (section 5).
pub(crate) const OF: &str = "Of";
/// The Components bar's chip (section 5).
pub(crate) const TESTS_AND_DEV: &str = "Tests and dev dependencies";
/// Details: the attributes heading (section 7).
pub(crate) const ATTRIBUTES: &str = "Attributes";
/// Details: the evidence heading.
pub(crate) const EVIDENCE: &str = "Evidence";
/// Details: the relations heading.
pub(crate) const RELATIONS: &str = "Relations";
/// Details and the Overview: the notes heading.
pub(crate) const NOTES: &str = "Notes";
/// The separator between a row of the list of changes' kind word and what changed.
pub(crate) const MIDDLE_DOT: &str = "·";
/// The Overview's coverage card.
pub(crate) const COVERAGE: &str = "Coverage";
/// An excerpt's button that opens the file in the system's default application (section 7).
pub(crate) const OPEN_FILE: &str = "Open file";
/// An excerpt's copy button.
pub(crate) const COPY_PATH_LINE: &str = "Copy path:line";
/// The chip of an excerpt whose values were masked (section 7: `.env` files).
pub(crate) const NAMES_ONLY: &str = "names only";
/// An excerpt being read.
pub(crate) const READING_EXCERPT: &str = "Reading…";
/// The Flows tab's deploy heading (section 10).
pub(crate) const DEPLOY: &str = "Deploy";
/// The Flows tab's entry points heading (section 10).
pub(crate) const ENTRY_POINTS: &str = "Entry points found";
/// The Flows tab's flow picker (section 10), and the thin bar's name for it.
pub(crate) const FLOW_PICKER: &str = "Flow";
/// What a flow's drawing is, after its title in its accessible name ("Checkout, sequence
/// diagram").
pub(crate) const SEQUENCE: &str = "sequence diagram";
/// The heading of a flow's steps as a numbered list, for screen readers (canvas lines are
/// invisible to them).
pub(crate) const STEPS: &str = "Steps";
/// The footer of a result of flows with Claude: who answered, the tokens, the cost, what was
/// dropped (the analysis boards' "Analysis details").
pub(crate) const FLOWS_FOOTER: &str = "Flows details";
/// The word between a message's sender and its receiver in its accessible name ("3. api to db:
/// store the order").
pub(crate) const TO: &str = "to";
/// The outline's filter box name.
pub(crate) const FILTER_NAME: &str = "Filter the outline";
/// The outline when nothing matches its filter.
pub(crate) const NO_MATCH: &str = "Nothing matches the filter.";
/// The outline tree's name.
pub(crate) const OUTLINE: &str = "Outline";
/// The details panel's name.
pub(crate) const DETAILS: &str = "Details";
/// The legend's check chip that hides and shows the removed parts (section 5.5).
pub(crate) const SHOW_REMOVED: &str = "Show removed";
/// A Since entry whose commit the history does not have (section 8).
pub(crate) const NOT_AVAILABLE: &str = "not available";
/// The outline's status chips (section 6).
pub(crate) const STATUS_CHIPS: &str = "Status";

/// A colour as the tests read it from a debug selector (`#56b4e9`, alpha left out): the
/// selectors of a card's chip and of a painted dot carry it, so that a test checks the colour
/// a view painted against the theme's token without a pixel read-back.
pub fn color_tag(color: Rgba) -> String {
    let byte = |c: f32| {
        // Rounded and clamped to 0..=255, so the cast keeps the value.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rounded and clamped to 0..=255 first"
        )]
        let b = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        b
    };
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(color.r),
        byte(color.g),
        byte(color.b)
    )
}
