//! Architecture, a second view of a repository or folder tab (Rust addition, F-197;
//! [ADR-0009](../../../docs/management/decisions/0009-repository-architecture.md)).
//!
//! The tab switches between its usual content and Architecture: an outline, seven diagram tabs
//! and the details of the selected part with its evidence. The core discovers the folder and
//! returns the model as it found it, beside what is saved in `.gitaverse/architecture.json`
//! ([`ArchDiscovery`]); the store keeps one [`ArchView`] per tab in
//! [`AppState::architecture`](crate::AppState::architecture), keyed by the tab's folder path
//! ([`AppState::architecture_key`](crate::AppState::architecture_key)).
//!
//! The model's records are those of `gitaverse-arch-model`, re-exported here, so the view crates,
//! the theme and the bridge need no dependency on the model crate: the API returns the model as
//! it is and the view model reads it (there is no second copy to keep in step). The records of
//! this module that are not the model's (the export plan, an excerpt, the phases) carry kinds and
//! numbers; the texts are written here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub use gitaverse_arch_model::{
    Actor, ActorKind, ArchDocument, ArchModel, ArchSummary, AttrChange, BranchKind, Change,
    Component, ComponentKind, Confidence, ConfigKey, Container, ContainerKind, Coverage, Cut,
    Deployment, DiffCounts, ElementId, ElementKind, Entity, EntitySource, Entrypoint,
    EntrypointKind, EnvKind, Environment, Evidence, ExportPrefs, ExportSections, External,
    ExternalCategory, Field, FieldRef, Flow, FlowBranch, FlowKind, FlowStep, Gate, Job, JobKind,
    LineSpan, ListChange, ModelDiff, Note, NoteKind, Origin, Override, Pipeline, PipelineSystem,
    Relation, RelationKind, Status, StepKind, System, Tone, Trigger, TriggerKind, layer_tone,
    list_change, tone_of, tone_of_container, tone_of_external, with_names,
};

mod ages;
mod changes;
mod curation;
mod demo;
mod demo_files;
mod details;
mod flows;
mod highlight;
mod labels;
mod layout;
mod legend;
mod motion;
mod outline;
mod overview;
mod pins;
mod routes;
mod saved;
mod sequence;
mod since;
mod texts;

pub use self::ages::{
    AGE_WINDOW_DAYS, AGES_CUT_TEXT, Age, AgeStep, AgeView, DAY_MS, age_chip, age_detail, age_of,
    age_sentence, age_step, age_view, link_age_detail,
};
pub use self::changes::{
    ChangeGroup, ChangeRow, ChangesList, arch_details, arch_outline, arch_overview, attr_line,
    changes_list, id_names,
};
pub use self::curation::{
    CurationAction, EDIT_HINT, FORGET_LABEL, GONE_SECTION, HIDDEN_SECTION, HIDE_LABEL, NOTE_FIELD,
    NOTE_LABEL, PART_MENU_NAME, RENAME_FIELD, RENAME_LABEL, SHOW_AGAIN_LABEL, UNDO_LABEL,
    curation_menu, curation_name, curation_note, gone_name, hidden_text, note_added_text,
    note_removed_text, override_words, rename_removed_text, renamed_text, shown_text, undone_text,
    user_note,
};
pub(crate) use self::curation::{
    carried_of, changed_overrides, kept_text, name_for, push_curation_rows,
};
pub use self::demo::{
    demo_ages, demo_baseline, demo_baselines, demo_flows, demo_head_model, demo_model,
    demo_removals,
};
pub use self::demo_files::{DEMO_ENV_FILE, demo_excerpt, demo_file};
pub(crate) use self::details::holds;
pub use self::details::{
    DetailAttr, DetailChanges, DetailEvidence, DetailHeader, DetailRelation, Details, ENTRY_GROUPS,
    EntryGroup, EntryRow, FlowRows, FlowStepRow, FlowsTab, details, evidence_copy_text,
    evidence_of, evidence_place, evidence_place_parts, flows_tab,
};
pub(crate) use self::flows::flows_turned_off;
pub use self::flows::{
    AI_CITED_TEXT, ArchCachedFlows, ArchFlows, ArchFlowsPlan, CANCELLED_SENT_TEXT,
    CANCELLED_UNSENT_TEXT, FIND_FLOWS_AGAIN_LABEL, FIND_FLOWS_LABEL, FLOWS_CONSENT_TITLE,
    FLOWS_NEEDS_GIT_TEXT, FLOWS_PREPARING_TEXT, FLOWS_REVIEW_TEXT, FLOWS_STATUS_TEXT, FLOWS_TITLE,
    FlowWindow, FlowsAction, FlowsCard, FlowsDropped, FlowsState, FlowsStatus, MAY_BE_CHARGED_TEXT,
    NO_FAILURE_NOTE, NOT_CHARGED_TEXT, ONE_CONSENT_TEXT, block_title, charged_text, failure_title,
    flow_marker, flows_card, flows_footer_lines, flows_left_out_text, flows_phase_label,
    found_flows, found_on_text, result_lines, shown_flow, tab_flows,
};
pub use self::highlight::{
    ArchFade, EDGE_LIT_WIDTH, EDGE_QUIET, EDGE_STEPPED, EDGE_WIDTH, Highlight, HighlightFrame,
    HighlightSource, LOD_FULL, LOD_NAMES, LinkMark, Lod, NAME_MIN_FONT, NODE_STEPPED, Strength,
    draws_label, edge_strength, highlight, highlight_frame, label_frac, label_point, label_shown,
    level_of_detail, link_marks, node_strength, shown_label_boxes,
};
pub(crate) use self::highlight::{is_drawn, is_drawn_part, touch};
pub use self::labels::{
    FRACTIONS, NAME_WEIGHT, OFF_MIDDLE_WEIGHT, OVERLAP_WEIGHT, REPASSES, place,
};
pub use self::layout::{
    ArchEdge, ArchGroup, ArchLane, ArchLayout, ArchNode, BADGE_REACH, BADGE_RISE, BAND_GAP,
    BAND_MAX, CARD_CHROME, CARD_H, CARD_LINE, CARD_NAME_ROW, CARD_W, COMPONENT_H, COMPONENT_W,
    ENTITY_HEAD, ENTITY_LINE, GROUP_PAD, LABEL_CHAR, LABEL_CHAR_NARROW, LABEL_CHAR_WIDE,
    LABEL_FONT, LABEL_H, LABEL_MIN_FONT, LABEL_PAD, LABEL_ROOM, LANE_GAP, LANE_HEAD, LabelPlaces,
    LayoutOptions, MARGIN, MARK_ROOM, MAX_FIELDS, MAX_LINKS, MAX_PARTS, MAX_PER_LAYER,
    MAX_SERVICES, NAME_EDGE, Orientation, PREFIX_SEPARATORS, ROW_GAP, Rect,
    SHARED_PREFIX_MIN_CHARS, SHARED_PREFIX_MIN_PARTS, SLOT_GAP, Shape, arch_first, arch_last,
    arch_layout, arch_layout_of, arch_move, diagram_of, group_key, is_canvas, label_scale,
    label_text, label_width, left_out_text, name_zone, placeholder_text, shared_prefix,
};
pub use self::legend::{
    ArchLegend, LINE_ARROW, LINE_DASHED, LINE_DOT, LINE_SOLID, LegendEntry, LegendGroup,
    LegendGroupKind, LineSample, STATUS_HIDDEN_TEXT, STATUS_READING_TEXT, STATUS_UNAVAILABLE_TEXT,
    StatusCounts, arch_legend, legend, status_counts,
};
pub use self::motion::{
    ARRIVE_RISE, ARRIVE_START, ArchFrame, ArchTransition, BADGE_MS, EdgeFrame, FLOW_APPROXIMATE,
    FLOW_CALM_MS, FLOW_CALM_OPACITY, FLOW_CALM_RADIUS, FLOW_FADE, FLOW_FPS, FLOW_LIT_MS,
    FLOW_LIT_RADIUS, FLOW_MAX_LINKS, FLOW_REST_FADE_MS, FLOW_REST_MS, FlowMark, FrameRef, GLIDE_MS,
    HIGHLIGHT_MS, LEAVE_END, MOVE_END, MOVE_START, MotionChip, NodeFrame, PULSE_MS, PULSE_PEAK,
    PULSE_RISE, TRANSITION_MS, Viewport, arch_frame, badge_fade, ease_in_out_cubic, ease_out_cubic,
    flow_level, flow_marks, flow_running, frame_label_frac, frame_label_point, frame_link_marks,
    glide_frame, motion_chip, motion_on, outside_labels, pulse_glow,
};
pub use self::outline::{
    FILTER_PLACEHOLDER, OutlineAction, OutlineItem, OutlineRow, OutlineSection, SECTIONS, outline,
};
pub use self::overview::{
    HeadCount, Overview, OverviewCard, OverviewRow, coverage_lines, overview, size_text,
};
pub(crate) use self::pins::view_base;
pub use self::pins::{
    EXPORT_CHANGES_DISABLED, export_changes_choice, export_changes_text, export_view_choice_text,
    is_commit_id, pin_label, pinned_baseline,
};
pub use self::routes::{
    ARROW_LEN, ARROW_WIDTH, BULGE, EDGE_GAP, LANE_CLEAR, LaneCards, Route, SAMPLES_PER_CURVE,
    SIDE_OFFSET, point_at, route,
};
pub(crate) use self::saved::saved_choices;
pub use self::saved::{carried_model, document_of, saved_state, shown_model};
pub use self::sequence::{
    FlowLayout, FlowParticipant, FlowRow, FlowRowKind, SEQUENCE_COLUMN_W, SEQUENCE_HEAD_H,
    SEQUENCE_MARGIN, SEQUENCE_ROW_H, SEQUENCE_STEP_MS, SequenceHighlight, StepDetails, flow_layout,
    sequence_highlight, sequence_marks, sequence_participant_strength, sequence_row_strength,
    step_details, step_kind_word,
};
pub use self::since::{
    AUTO_DAYS, ArchAges, ArchBaseline, ArchBaselines, ArchCommit, ArchDrift, ArchFirstSeen,
    ArchRemovals, ArchRemovedBy, ArchRootSummary, ArchSource, ArchTag, BASELINE_EVIDENCE_TEXT,
    BaselineState, CHANGES_HIDDEN, LAST_COMMIT_DETAIL, NO_COMMIT_THAT_OLD, ONLY_SAVED_TEXT,
    REV_FIELD, SINCE_COMMITS, SINCE_DAYS, SINCE_HEADING, SINCE_TAGS, Since, SinceChoice,
    SinceMenuItem, StatusChip, StatusFilter, TAGS_HEADING, compare, counts_line, day_text,
    link_prefix, part_counts, resolve_auto, short_oid, since_label, since_menu, since_parts,
    since_sentence, since_text, since_tooltip, status_chips, status_icon, status_sentence,
    status_title, status_word,
};
pub(crate) use self::since::{rev_of, shown_status};
pub use self::texts::{
    AccessibleName, BACK_TO_CHANGES_LABEL, CANVAS_HINT, CLEAR_SELECTION_LABEL, DEMO_EXCERPT_TEXT,
    DEMO_EXPORT_TEXT, DEMO_SAVE_TEXT, DETAILS_HINT, EXPORT_COLOURS_TEXT, EXPORT_MARKERS_TEXT,
    EXPORT_NO_README_TEXT, EXPORT_NOTHING_TEXT, EXPORT_PREPARING, EXPORT_TITLE, FIRST_TIME_TEXT,
    FLOWS_PRIVACY_TEXT, ICON_KEY, ICON_NOTE, ICONS, INVALID_TEXT, LABELS_TOOLTIP,
    MOTION_REDUCED_TOOLTIP, MOTION_TOOLTIP, NEEDS_A_FOLDER, NEWER_TEXT, NOTHING_FOUND_TEXT,
    PRIVACY_TEXT, READ_BUTTON, REFRESH_BUTTON, REFRESH_TOOLTIP, SAVE_REFUSED_TEXT, SAVE_TOOLTIP,
    SAVED_TEXT, STALE_TEXT, SaveLabel, TABS_NAME, TRY_AGAIN, and_list, canvas_name, category_words,
    confidence_chip, confidence_text, confidence_word, container_words, count, cuts_text,
    details_back_label, drawn_in_text, element_confidence, element_kind_line, element_name,
    element_path, entity_source_words, env_words, evidence_confidence, export_choice_label,
    export_file_text, export_kinds, export_no_markers_text, export_recommended_text, exported_text,
    failed_text, grouped, job_words, kind_line, kind_word, nothing_found, part_description,
    part_name, part_tooltip, phase_text, pipeline_system_words, plural, privacy_text, ready_text,
    relation_name, relation_text, relation_verb, save_label, tone_and_icon, tone_icon,
    toolbar_tooltip, trigger_words,
};

/// The key of the demo repository's tab in [`ArchitectureState::views`] (a real tab's key is its
/// folder path).
pub const DEMO_KEY: &str = "demo";

/// A tab of the diagram pane, in the order of the pane head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum Diagram {
    /// The summary of the services.
    #[default]
    Overview,
    /// The system, who uses it and what it talks to.
    Context,
    /// What runs, where it runs, and the data stores.
    Containers,
    /// The modules of a container, by layer.
    Components,
    /// The data model.
    Data,
    /// The key flows.
    Flows,
    /// CI/CD.
    Pipelines,
}

impl Diagram {
    /// Every tab, in the order of the pane head.
    pub const ALL: [Self; 7] = [
        Self::Overview,
        Self::Context,
        Self::Containers,
        Self::Components,
        Self::Data,
        Self::Flows,
        Self::Pipelines,
    ];

    /// The tab's label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Context => "Context",
            Self::Containers => "Containers",
            Self::Components => "Components",
            Self::Data => "Data",
            Self::Flows => "Flows",
            Self::Pipelines => "CI/CD",
        }
    }

    /// A stable lower-case word for element ids and test selectors (`arch-tab-pipelines`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Context => "context",
            Self::Containers => "containers",
            Self::Components => "components",
            Self::Data => "data",
            Self::Flows => "flows",
            Self::Pipelines => "pipelines",
        }
    }
}

/// Where a discovery is (the core's `architecture.progress`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchPhase {
    /// Listing the folder's files.
    Listing,
    /// Reading the files discovery wants.
    Reading,
    /// Turning what was read into the model.
    Assembling,
}

/// The state of a tab's Architecture.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum ArchStatus {
    /// Nothing discovered yet.
    #[default]
    Idle,
    /// A discovery runs.
    Loading {
        /// Its phase.
        phase: ArchPhase,
        /// Files listed or read so far.
        files: u32,
    },
    /// The model is shown.
    Ready,
    /// Discovery failed, with the sentence that says why.
    Failed(String),
}

/// What discovery found on disk at `.gitaverse/architecture.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SavedFile {
    /// No file.
    #[default]
    Missing,
    /// A readable document.
    Present,
    /// A document written by a newer Gitaverse: never overwritten.
    Newer,
    /// A file that does not parse.
    Invalid,
}

/// What the Save button shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SavedState {
    /// Nothing is saved.
    Missing,
    /// The saved file says what the view shows.
    Same,
    /// The saved file differs from what the view shows.
    Differs,
    /// The saved file was written by a newer Gitaverse.
    Newer,
}

/// What a discovery answers (`architecture.discover`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchDiscovery {
    /// The model as discovered: the saved overrides are not applied.
    pub model: Arc<ArchModel>,
    /// What is on disk.
    pub saved: SavedFile,
    /// The saved document; `Some` only when `saved` is [`SavedFile::Present`].
    pub saved_document: Option<Arc<ArchDocument>>,
}

/// Where an export goes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExportChoice {
    /// Into `README.md`.
    Readme,
    /// Into `docs/architecture.md`, with a link line in the README when there is one.
    Docs,
    /// Into the document at this repository-relative path.
    Other(String),
}

/// What an export is asked to write.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchExportRequest {
    /// Where it goes; `None` lets the README's size decide.
    pub choice: Option<ExportChoice>,
    /// The sections.
    pub sections: ExportSections,
    /// The first section "What changed since …"; `None`: no such section. The store decides
    /// it from the dialog's choice ([`ArchView::export_changes`]), whatever a view hands it.
    pub changes: Option<ArchExportChanges>,
}

impl Default for ArchExportRequest {
    /// The README's size decides, every section is on, and nothing says what changed.
    fn default() -> Self {
        Self {
            choice: None,
            sections: ExportSections::default(),
            changes: None,
        }
    }
}

/// The section "What changed since …" of an export: the pinned baseline's label as the
/// document prints it, and its model with the view's corrections applied (as the comparison on
/// screen applies them).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchExportChanges {
    /// The label ([`pin_label`]): a tag, or a commit id with its date ("a1b2c3d, 9 Nov 2026");
    /// never a relative baseline such as "30 days ago".
    pub since: String,
    /// The baseline's model, corrections applied.
    pub base: Arc<ArchModel>,
}

/// A baseline pinned for the export: a tag or a commit, never "30 days ago", so that exporting
/// again writes the same text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PinnedBaseline {
    /// What is remembered (`ExportPrefs::changes_since`) and read: a tag, a commit id, or the
    /// revision the user typed.
    pub rev: String,
    /// How the dialog and the document name it ([`pin_label`]).
    pub label: String,
}

/// The Export dialog's check box "What changed since …" and its link button.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ExportChangesChoice {
    /// The baseline the section compares with; `None`: nothing to pin.
    pub pinned: Option<PinnedBaseline>,
    /// The check box is on.
    pub on: bool,
    /// The view's own baseline when it differs from `pinned` (the link "Use the view's: …").
    pub view_choice: Option<PinnedBaseline>,
    /// Why the check box is disabled ([`EXPORT_CHANGES_DISABLED`]); `None`: it is enabled.
    pub disabled: Option<String>,
}

/// What an export does to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExportChange {
    /// The file is created.
    NewFile,
    /// The generated region is added to the file.
    RegionAdded,
    /// The generated region is replaced.
    RegionReplaced,
    /// The link line is added.
    LinkAdded,
    /// The link line is replaced.
    LinkReplaced,
    /// Nothing changes.
    Unchanged,
}

/// One file of an export plan.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExportFile {
    /// The repository-relative path.
    pub path: String,
    /// Whether the file exists now.
    pub exists: bool,
    /// What the export does to it.
    pub change: ExportChange,
    /// Its lines after the export.
    pub lines: u32,
    /// The lines of the generated region (or of the link line) in it.
    pub region_lines: u32,
}

/// What an export would write (`architecture.export.preview`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchExportPlan {
    /// The files, in the order they are written.
    pub files: Vec<ExportFile>,
    /// The generated text, for the dialog's preview.
    pub preview: Arc<str>,
    /// The target the README's size recommends.
    pub recommended: ExportChoice,
    /// The README's line count; `None` without a README.
    pub readme_lines: Option<u32>,
}

/// The Export dialog's state.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExportDialog {
    /// The plan is being made.
    Preparing,
    /// The plan.
    Ready(Arc<ArchExportPlan>),
    /// The files are being written.
    Writing,
    /// The plan or the write failed, with the sentence that says why.
    Failed(String),
}

/// The cited lines of an evidence, with some context (`architecture.excerpt`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Excerpt {
    /// The repository-relative path.
    pub path: String,
    /// The number of the first line in `lines` (1-based).
    pub first_line: u32,
    /// The lines, context included.
    pub lines: Vec<String>,
    /// The number of the first cited line (1-based).
    pub cited_start: u32,
    /// How many lines are cited.
    pub cited_lines: u32,
    /// Values were masked (an `.env` file).
    pub masked: bool,
}

/// An evidence row's excerpt.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExcerptState {
    /// It is being read.
    Loading,
    /// The excerpt.
    Ready(Arc<Excerpt>),
    /// It could not be read, with the sentence that says why.
    Failed(String),
}

/// The view's own menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchMenu {
    /// The container or environment a diagram is of.
    Of,
    /// The baseline the change indicators compare with.
    Since,
    /// More actions.
    More,
    /// The Details menu of the selected part: rename, note, hide, undo (ui-spec.md section 11).
    Part,
}

/// What a legend entry stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LegendKey {
    /// A kind of part (or a layer, in Components).
    Tone(Tone),
    /// A status against the baseline.
    Status(Status),
    /// The age of a part ("fairly new").
    Age,
    /// An inferred part (heuristic or guessed).
    Inferred,
}

/// One tab's Architecture.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of the view, each a store state the actions and tests see"
)]
pub struct ArchView {
    /// Architecture is shown instead of the tab's usual content.
    pub shown: bool,
    /// The discovery's state.
    pub status: ArchStatus,
    /// The model as discovered.
    pub raw: Option<Arc<ArchModel>>,
    /// What is shown: `raw`, plus the saved document's cited flows, with `overrides` applied.
    pub model: Option<Arc<ArchModel>>,
    /// The user's corrections, by element.
    pub overrides: Arc<BTreeMap<ElementId, Override>>,
    /// The overrides whose part is gone ("no longer found").
    pub orphans: Vec<ElementId>,
    /// The export choices.
    pub export_prefs: ExportPrefs,
    /// What discovery found on disk.
    pub saved_file: SavedFile,
    /// The saved document.
    pub saved_document: Option<Arc<ArchDocument>>,
    /// The files changed since the model was read.
    pub stale: bool,
    /// The diagram tab.
    pub diagram: Diagram,
    /// The layout of the shown diagram (`None` for the Overview and Flows, and before a model
    /// was read). The store computes it when the model, the diagram or an option that changes
    /// what is drawn changes, and at no other time.
    pub layout: Option<Arc<ArchLayout>>,
    /// The selected part.
    pub selection: Option<ElementId>,
    /// The container whose components are shown.
    pub focus_container: Option<ElementId>,
    /// The environment the containers are shown in.
    pub environment: Option<ElementId>,
    /// Development links are drawn.
    pub show_dev: bool,
    /// The outline's filter.
    pub filter: String,
    /// The outline's collapsed sections ("Hidden" at first: [`HIDDEN_SECTION`]).
    pub collapsed: BTreeSet<String>,
    /// The groups of components opened to show their members.
    pub expanded_groups: BTreeSet<String>,
    /// The diagram's zoom (1.0 is 100 %).
    pub zoom: f64,
    /// The zoom the user chose for a diagram (with the zoom buttons, the keys or the wheel),
    /// kept while the app runs (ui-spec.md section 5: the zoom is kept per tab, the pan
    /// position is not). A diagram without an entry is fitted to its canvas by the view; Fit
    /// removes the entry. It lays nothing out and is not saved.
    pub user_zoom: BTreeMap<Diagram, f64>,
    /// The part under the pointer.
    pub hover: Option<ElementId>,
    /// The keyboard's part on the canvas.
    pub cursor: Option<ElementId>,
    /// The legend entry under the pointer or focused.
    pub legend_hover: Option<LegendKey>,
    /// Labels on every link, not only on the highlighted ones.
    pub labels_always: bool,
    /// The Motion switch (on by default; the system's reduced motion turns motion off anyway).
    pub motion: bool,
    /// The legend is open.
    pub legend_open: bool,
    /// The outline is open: closed as Architecture opens, so the diagram has the room (the
    /// owner's decision D3 of 2026-12-17), one key away (Ctrl+J). Per tab, kept while the app
    /// runs, not saved; the repository's left panel is left as the user left it.
    pub outline_open: bool,
    /// The canvas's hint ("Drag to pan · …") went: the canvas was first used on this tab (a
    /// press, the wheel, a pinch or a key). Per tab, not saved.
    pub hint_dismissed: bool,
    /// The diagram's canvas has the keyboard focus (the view reports it as it reports the
    /// hover; the focus handle stays in the view). The keyboard's part lights up only then.
    pub canvas_focus: bool,
    /// The fade of the last change of highlight: the opacities on screen when it changed
    /// ([`highlight_frame`]). `None` with motion off and after a new layout.
    pub fade: Option<Arc<ArchFade>>,
    /// The transition from the previous layout to [`layout`](Self::layout) while it moves
    /// ([`arch_frame`]); the store ends it with a timer of its clock. `None` with motion off.
    pub transition: Option<Arc<ArchTransition>>,
    /// The store's time at the last touch of the diagram: the dots run for
    /// [`FLOW_REST_MS`] after it ([`flow_level`]).
    pub flow_since_ms: i64,
    /// The open menu.
    pub menu: Option<ArchMenu>,
    /// The excerpts of the selected part's evidence, by evidence index.
    pub excerpts: BTreeMap<usize, ExcerptState>,
    /// The Export dialog: its request and its state.
    pub export: Option<(ArchExportRequest, ExportDialog)>,
    /// The Export dialog's choice of "What changed since …": set when the dialog opens, `None`
    /// while it is closed.
    pub export_changes: Option<ExportChangesChoice>,
    /// The "what was not read" note was dismissed.
    pub cuts_dismissed: bool,
    /// The last announcement for screen readers.
    pub announce: String,
    /// The announcement is an error.
    pub announce_error: bool,
    /// The tab's folder is a git repository: the Since menu offers its commits and its parts
    /// have ages (set by the store when it reads the folder).
    pub repository: bool,
    /// The baseline the change indicators compare with.
    pub since: Since,
    /// Where that baseline stands.
    pub baseline: BaselineState,
    /// The baseline's model as it was read (the view's overrides are applied when comparing).
    /// It stays while a newer choice is read, so the diagrams keep their statuses meanwhile.
    pub baseline_model: Option<Arc<ArchModel>>,
    /// The comparison of the baseline with the shown model ([`compare`]).
    pub diff: Option<Arc<ModelDiff>>,
    /// How the Since button named the baseline `diff` was made from ("30 days ago"): the
    /// status sentences use it.
    pub diff_label: Option<String>,
    /// The shown model plus the removed parts, for drawing (with `diff`).
    pub merged: Option<Arc<ArchModel>>,
    /// The commits the Since menu offers.
    pub baselines: Option<Arc<ArchBaselines>>,
    /// The outline's status chips: what the diagram shows at full strength.
    pub status_filter: StatusFilter,
    /// Removed parts are drawn (the legend's **Show removed**, on by default).
    pub show_removed: bool,
    /// The model of HEAD: a part it lacks is not committed yet.
    pub head_model: Option<Arc<ArchModel>>,
    /// When the young parts of HEAD's model first appear ("fairly new").
    pub ages: Option<Arc<ArchAges>>,
    /// The commits that removed the removed parts of a comparison with a commit, for the line
    /// of Details "removed by 4b1dd0e …"; used only while its `base` is the baseline's commit.
    pub removals: Option<Arc<ArchRemovals>>,
    /// The Flows tab: the run with Claude, the flow shown, the selected and the keyboard's
    /// message, and the sequence's layout.
    pub flows: FlowsState,
}

impl Default for ArchView {
    /// Hidden, nothing discovered, the Overview at 100 %, motion on, the legend open, the
    /// outline closed, the canvas's hint shown, the baseline not chosen yet, removed parts shown
    /// and the outline's "Hidden" collapsed.
    fn default() -> Self {
        Self {
            shown: false,
            status: ArchStatus::Idle,
            raw: None,
            model: None,
            overrides: Arc::new(BTreeMap::new()),
            orphans: Vec::new(),
            export_prefs: ExportPrefs::default(),
            saved_file: SavedFile::Missing,
            saved_document: None,
            stale: false,
            diagram: Diagram::Overview,
            layout: None,
            selection: None,
            focus_container: None,
            environment: None,
            show_dev: false,
            filter: String::new(),
            collapsed: BTreeSet::from([HIDDEN_SECTION.to_owned()]),
            expanded_groups: BTreeSet::new(),
            zoom: 1.0,
            user_zoom: BTreeMap::new(),
            hover: None,
            cursor: None,
            legend_hover: None,
            labels_always: false,
            motion: true,
            legend_open: true,
            outline_open: false,
            hint_dismissed: false,
            canvas_focus: false,
            fade: None,
            transition: None,
            flow_since_ms: 0,
            menu: None,
            excerpts: BTreeMap::new(),
            export: None,
            export_changes: None,
            cuts_dismissed: false,
            announce: String::new(),
            announce_error: false,
            repository: false,
            since: Since::Auto,
            baseline: BaselineState::None,
            baseline_model: None,
            diff: None,
            diff_label: None,
            merged: None,
            baselines: None,
            status_filter: StatusFilter::All,
            show_removed: true,
            head_model: None,
            ages: None,
            removals: None,
            flows: FlowsState::default(),
        }
    }
}

/// Every tab's Architecture.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArchitectureState {
    /// The views, by the tab's folder path, or [`DEMO_KEY`] for the demo repository's tab.
    pub views: BTreeMap<String, ArchView>,
}

#[cfg(test)]
pub(crate) mod tests;
