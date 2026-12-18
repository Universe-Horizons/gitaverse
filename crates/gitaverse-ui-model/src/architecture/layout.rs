//! The layout of a diagram: lanes of cards, every card's rectangle and every link's route, in
//! pixels at 100 % zoom (ui-spec.md sections 5 to 5.3).
//!
//! Context, Containers, Data and CI/CD stand their lanes side by side as columns; Components
//! stacks bands of cards, one group of bands per layer, a layer above the layers it depends on.
//! Within a lane the parts are ordered to reduce crossings (two barycentre sweeps, the id as the
//! tie-break), so the same model always gives the same picture. At most [`MAX_PARTS`] parts and
//! [`MAX_LINKS`] links are drawn; the rest is counted.

use std::collections::{BTreeMap, BTreeSet};

use crate::analysis::Move;
use crate::graph::Point;

use super::ages::{AgeView, age_of, age_view};
use super::labels::place_all;
use super::routes::{LaneCards, Route, route};
use super::since::{compared_label, link_prefix, shown_status, status_sentence, without_removed};
use super::texts::{
    AccessibleName, element_confidence, element_kind_line, element_name, element_path, kind_line,
    part_description, part_name, part_tooltip, tone_and_icon, tone_icon, trigger_words,
};
use super::{
    ArchModel, ArchView, Confidence, ContainerKind, Diagram, ElementId, ElementKind, ModelDiff,
    Origin, Relation, RelationKind, Status, Tone, layer_tone, tone_of_external,
};

/// A card's width.
pub const CARD_W: f64 = 196.0;
/// A card's height.
pub const CARD_H: f64 = 66.0;
/// A Components card's width.
pub const COMPONENT_W: f64 = 204.0;
/// A Components card's height.
pub const COMPONENT_H: f64 = 50.0;
/// The head of an entity card: its name row and kind line, the border and the least padding
/// ([`CARD_NAME_ROW`] + [`CARD_LINE`] + [`CARD_CHROME`]).
pub const ENTITY_HEAD: f64 = CARD_NAME_ROW + CARD_LINE + CARD_CHROME;
/// One line of an entity card (a field): a card's line.
pub const ENTITY_LINE: f64 = CARD_LINE;
/// The name row of a card, as high as its icon chip (ui-spec.md section 5.1). The vertical
/// measures of a card are the view model's, so that the mock, the tests and the view agree.
pub const CARD_NAME_ROW: f64 = 20.0;
/// Every further line of a card: the kind line and each of [`ArchNode::card_lines`].
pub const CARD_LINE: f64 = 16.0;
/// What a card's rows leave of its height at the least: its border (1 px above and below) and
/// 4 px of padding above and below the rows.
pub const CARD_CHROME: f64 = 10.0;
/// The gap between two lanes (columns).
pub const LANE_GAP: f64 = 64.0;
/// The gap between two cards of a lane (columns).
pub const ROW_GAP: f64 = 30.0;
/// The gap between two cards of a band (Components).
pub const SLOT_GAP: f64 = 28.0;
/// The gap between two bands (Components).
pub const BAND_GAP: f64 = 30.0;
/// The room of a lane's heading (and of a layer's label in Components).
pub const LANE_HEAD: f64 = 52.0;
/// The margin around the picture.
pub const MARGIN: f64 = 24.0;
/// The cards of a band at the most, before it wraps.
pub const BAND_MAX: usize = 6;
/// The components Components draws at the least before their cards leave out the prefix their
/// names share ([`ArchNode::card_title`]): with two, the prefix may be all their names say
/// alike by chance.
pub const SHARED_PREFIX_MIN_PARTS: usize = 3;
/// The characters a shared prefix has at the least before the cards leave it out ("ui-" from
/// "ui-model" and "ui-theme" is dropped, "a-" never).
pub const SHARED_PREFIX_MIN_CHARS: usize = 3;
/// The characters that end a shared prefix: it is cut back to just after the last of them, so
/// that a card never starts in the middle of a word.
pub const PREFIX_SEPARATORS: [char; 5] = ['-', '_', '.', '/', ':'];
/// The parts drawn per diagram at the most.
pub const MAX_PARTS: usize = 80;
/// The links drawn per diagram at the most.
pub const MAX_LINKS: usize = 200;
/// The parts of a layer drawn in Components before the rest is folded into a group node.
pub const MAX_PER_LAYER: usize = 25;
/// The fields an entity card lists before "… N more".
pub const MAX_FIELDS: usize = 6;
/// The services a system card lists before "… N more".
pub const MAX_SERVICES: usize = 6;
/// The padding of a layer's background around its bands (Components).
pub const GROUP_PAD: f64 = 12.0;
/// A link label's pill height at 100 %.
pub const LABEL_H: f64 = 18.0;
/// What a label's pill adds to its text's width at 100 %: its padding (6 px) and its border
/// (1 px) on both sides.
pub const LABEL_PAD: f64 = 14.0;
/// The advance of a character of a label's font (`font::CAPTION`) at 100 % that is neither
/// wide ([`LABEL_CHAR_WIDE`]) nor narrow ([`LABEL_CHAR_NARROW`]): most lower-case letters.
/// The three are measured on the demo's thirteen labels with the real fonts (the capture
/// harness's check): with them [`ArchEdge::label_w`] is never more than 2 px short of a drawn
/// pill and never more than 15 % of its width long.
pub const LABEL_CHAR: f64 = 6.1;
/// The advance of a wide character of a label at 100 % ([`label_width`]): the capital letters,
/// the digits and `m w @ % & + ~ ≈ − →`.
pub const LABEL_CHAR_WIDE: f64 = 7.0;
/// The advance of a narrow character of a label at 100 % ([`label_width`]): `i j l t f r I`, the
/// space and `. , : ; ' ! | / ( ) [ ] -`.
pub const LABEL_CHAR_NARROW: f64 = 3.0;
/// The font size of a label's text at 100 % (the theme's `font::CAPTION`; a view test checks
/// that they agree).
pub const LABEL_FONT: f64 = 10.5;
/// The smallest a label's text is drawn: it is the one place that says what a link does, so it
/// stays readable at the zooms a fit chooses ([`label_scale`]).
pub const LABEL_MIN_FONT: f64 = 9.0;
/// How much larger than at 100 % a label is drawn at the default window's fit of 64 %
/// (`label_scale(0.64)` is 1.34): the room [`place`](super::labels::place) keeps around a label.
pub const LABEL_ROOM: f64 = 1.35;
/// How far a new, changed or removed card's status badge rises above the card, in pixels at
/// 100 %: half of its 16 px height, drawn at 85 % of its size when the zoom is less (ui-spec.md
/// section 15.3), which at the default window's fit of 64 % is 10.6. A label keeps off it, over
/// the last [`BADGE_REACH`] of the card's width, as it keeps off the card's name
/// ([`place`](super::labels::place)).
pub const BADGE_RISE: f64 = 11.0;
/// How far a label may reach onto a card from its left or right side before it reaches the
/// text of the card's name: the band, the padding and the icon chip ([`name_zone`]). "HTTPS/JSON"
/// between the web app and the api lies about 18 px on each card, as in the mock.
pub const NAME_EDGE: f64 = 32.0;
/// How far from its right end a status badge stands on a card's top edge, at the most: the
/// CHANGED and REMOVED badges are about 96 px wide at the default window's fit and stand 8 px
/// in from the right. A label keeps off this strip, [`BADGE_RISE`] high, above the card
/// ([`place`](super::labels::place)); over the rest of the card's top it may lie.
pub const BADGE_REACH: f64 = 110.0;
/// The room a link's round status mark takes when the link has no label: its width (11 px) and
/// a hair, so that two marks never cover each other.
pub const MARK_ROOM: f64 = 13.0;

/// How much larger than the zoom `zoom` a label is drawn, so that its text is never under
/// [`LABEL_MIN_FONT`]: `max(1, LABEL_MIN_FONT / (LABEL_FONT × zoom))`. 1.0 from 86 % up.
pub fn label_scale(zoom: f64) -> f64 {
    let z = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    (LABEL_MIN_FONT / (LABEL_FONT * z)).max(1.0)
}

/// The width of a label's pill at 100 % for `text`: [`LABEL_PAD`] plus, per character,
/// [`LABEL_CHAR_WIDE`] for a wide one, [`LABEL_CHAR_NARROW`] for a narrow one and
/// [`LABEL_CHAR`] for any other; 0.0 for no text.
pub fn label_width(text: &str) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    LABEL_PAD + text.chars().map(char_width).sum::<f64>()
}

/// The advance of `c` in a label at 100 % ([`label_width`]).
fn char_width(c: char) -> f64 {
    if c.is_ascii_uppercase() && c != 'I'
        || c.is_ascii_digit()
        || matches!(c, 'm' | 'w' | '@' | '%' | '&' | '+' | '~' | '≈' | '−' | '→')
    {
        LABEL_CHAR_WIDE
    } else if matches!(
        c,
        'i' | 'j'
            | 'l'
            | 't'
            | 'f'
            | 'r'
            | 'I'
            | ' '
            | '.'
            | ','
            | ':'
            | ';'
            | '\''
            | '!'
            | '|'
            | '/'
            | '('
            | ')'
            | '['
            | ']'
            | '-'
    ) {
        LABEL_CHAR_NARROW
    } else {
        LABEL_CHAR
    }
}

/// The part of a card where the text of its name stands at every level of detail: from
/// [`NAME_EDGE`] in from its left side to [`NAME_EDGE`] in from its right, and from its top to
/// [`CARD_NAME_ROW`] / 2 below its middle (at full detail the name is the first row; below
/// `LOD_FULL` the card shows its name alone, centred). `None` for a card narrower than twice
/// [`NAME_EDGE`]. A label keeps off it more than off the rest of the card
/// ([`place`](super::labels::place)).
pub fn name_zone(rect: &Rect) -> Option<Rect> {
    let w = rect.w - 2.0 * NAME_EDGE;
    (w > 0.0).then(|| Rect {
        x: rect.x + NAME_EDGE,
        y: rect.y,
        w,
        h: rect.h / 2.0 + CARD_NAME_ROW / 2.0,
    })
}

/// What a link's label draws: the status's sign for a new, changed or removed link ("+ ",
/// "~ ", "− "), else "≈ " for an approximate one, then its label; empty for a link without a
/// label.
pub fn label_text(edge: &ArchEdge) -> String {
    if edge.label.is_empty() {
        return String::new();
    }
    let prefix = match edge.status {
        Some(s) if s != Status::Unchanged => link_prefix(s),
        _ if edge.approximate => "≈ ",
        _ => "",
    };
    format!("{prefix}{}", edge.label)
}

/// A rectangle in pixels at 100 % zoom.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left.
    pub x: f64,
    /// Top.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

impl Rect {
    /// The right edge.
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    /// The bottom edge.
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    /// The centre.
    pub fn center(&self) -> Point {
        Point {
            x: self.x + self.w / 2.0,
            y: self.y + self.h / 2.0,
        }
    }

    /// The two rectangles share some area (touching edges do not count).
    pub fn overlaps(&self, other: &Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    /// The point lies inside or on the edge.
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x - 1e-6
            && p.x <= self.right() + 1e-6
            && p.y >= self.y - 1e-6
            && p.y <= self.bottom() + 1e-6
    }
}

/// How the lanes of a diagram stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Orientation {
    /// Lanes side by side, parts stacked in them (Context, Containers, Data, CI/CD).
    #[default]
    Columns,
    /// Lanes stacked top to bottom, parts side by side in them (Components).
    Bands,
}

/// The shape of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// The repository's own part.
    Part,
    /// A part the repository does not deploy: softer corners.
    External,
    /// An actor (and a pipeline's trigger): a round chip.
    Actor,
    /// The system as one card, listing its services.
    System,
    /// An entity, with its fields.
    Entity,
    /// A group node: the parts of a layer that are not drawn one by one.
    Group,
}

/// What changes what a diagram draws, besides the model and the diagram.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LayoutOptions {
    /// Components: the container whose parts are drawn; `None` draws them all.
    pub focus_container: Option<ElementId>,
    /// Containers: the environment; what is not deployed there is dimmed.
    pub environment: Option<ElementId>,
    /// Components: development dependencies are drawn too.
    pub show_dev: bool,
    /// Components: the group nodes (by key) opened to show their members.
    pub expanded: BTreeSet<String>,
    /// With a comparison: the removed parts are drawn in their places (the legend's **Show
    /// removed**); off, they are left out and the others close the gap.
    pub show_removed: bool,
}

impl Default for LayoutOptions {
    /// Every container, every environment, no development links, no group opened, removed
    /// parts drawn.
    fn default() -> Self {
        Self {
            focus_container: None,
            environment: None,
            show_dev: false,
            expanded: BTreeSet::new(),
            show_removed: true,
        }
    }
}

impl LayoutOptions {
    /// The options of `view`.
    pub fn of(view: &ArchView) -> Self {
        Self {
            focus_container: view.focus_container.clone(),
            environment: view.environment.clone(),
            show_dev: view.show_dev,
            expanded: view.expanded_groups.clone(),
            show_removed: view.show_removed,
        }
    }
}

/// A drawn part.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchNode {
    /// The element; `None` for a group node and a pipeline's trigger.
    pub id: Option<ElementId>,
    /// A stable key: the element id, or `group:<layer>`, `trigger:<pipeline>#<n>`.
    pub key: String,
    /// What it is; `None` for a group node and a trigger.
    pub kind: Option<ElementKind>,
    /// The kind whose colour it wears.
    pub tone: Tone,
    /// The Material Symbols name of its icon.
    pub icon: &'static str,
    /// Its shape.
    pub shape: Shape,
    /// Its full name: the tooltip, the accessible name, the outline, Details and every lookup by
    /// name use it.
    pub title: String,
    /// What its card draws: its [`title`](Self::title), except in Components, where a card
    /// leaves out the prefix every drawn component's name shares ("ui-model" for
    /// "acme-ui-model"; [`shared_prefix`]).
    pub card_title: String,
    /// The kind in words, then the technology ("Worker · Node.js, `BullMQ`").
    pub kind_line: String,
    /// Its root path (mono, muted), when it has one.
    pub path: Option<String>,
    /// Further lines: an entity's fields, the system's services, the platform in the chosen
    /// environment.
    pub extra: Vec<String>,
    /// Its status against the baseline: new, changed or removed; `None` without a baseline and
    /// for an unchanged part.
    pub status: Option<Status>,
    /// Its age when it is fairly new ([`arch_layout_of`]); `None` for a removed part.
    pub age: Option<AgeView>,
    /// How sure discovery is.
    pub confidence: Confidence,
    /// Where it came from.
    pub origin: Origin,
    /// Not deployed in the chosen environment.
    pub dimmed: bool,
    /// How many parts a group node holds (0 for a part).
    pub holds: usize,
    /// Its lane (an index of [`ArchLayout::lanes`]).
    pub lane: usize,
    /// Its rectangle.
    pub rect: Rect,
    /// Its accessible name.
    pub name: String,
    /// Its accessible description (its kind line and path).
    pub description: String,
}

impl ArchNode {
    /// The tooltip: the full name, the kind and the path.
    pub fn tooltip(&self) -> String {
        part_tooltip(&self.title, &self.kind_line, self.path.as_deref())
    }

    /// The mono lines the card shows under its kind line: its path, then its further lines
    /// ([`extra`](Self::extra)). An entity's card and a component's card show no path, for
    /// they have no room for one (ui-spec.md section 5.1: an entity's name, then up to six
    /// fields; a component's name, then its layer and role); their path stays in the tooltip,
    /// the accessible description and Details.
    pub fn card_lines(&self) -> Vec<&str> {
        let path = match (self.shape, self.kind) {
            (Shape::Entity, _) | (_, Some(ElementKind::Component)) => None,
            _ => self.path.as_deref(),
        };
        path.into_iter()
            .chain(self.extra.iter().map(String::as_str))
            .collect()
    }

    /// The height of the card's rows: the name row, the kind line and the
    /// [`card_lines`](Self::card_lines), at 100 % zoom.
    pub fn rows_height(&self) -> f64 {
        let lines = f64::from(u32::try_from(self.card_lines().len()).unwrap_or(u32::MAX));
        CARD_NAME_ROW + CARD_LINE * (1.0 + lines)
    }
}

/// A drawn link.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchEdge {
    /// The index of its source in [`ArchLayout::nodes`].
    pub from: usize,
    /// The index of its target.
    pub to: usize,
    /// A stable key: the relation's id, or one made from the ends.
    pub key: String,
    /// Its label.
    pub label: String,
    /// Inferred: drawn dashed.
    pub approximate: bool,
    /// Its status against the baseline: new, changed or removed; `None` without a baseline and
    /// for an unchanged link.
    pub status: Option<Status>,
    /// The relation it draws (the first, when it stands for several).
    pub relation: Option<ElementId>,
    /// Its route.
    pub route: Route,
    /// The width of its label's pill at 100 % ([`label_width`] of [`label_text`], its prefix
    /// included); 0.0 for a link without a label.
    pub label_w: f64,
}

/// Where the links' labels and status marks stand: for each link, the fraction of its route's
/// length ([`point_at`](super::point_at)), decided once per layout
/// ([`place`](super::labels::place)).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LabelPlaces {
    /// Every link that has a label or a status placed together: where its label stands with
    /// **Labels** on, and where its status mark stands (0.5 for a link with neither).
    pub all: Vec<f64>,
    /// For each part `i`, its links (`edges_of[i]`, in that order) placed without the others:
    /// where their labels stand while that part is highlighted, when only they show.
    pub of_part: Vec<Vec<f64>>,
}

/// A lane: a column, or a band of Components.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchLane {
    /// Its heading (empty for the bands of Components and the columns of Data).
    pub label: String,
    /// Its rectangle (a column from the top margin, heading included).
    pub rect: Rect,
    /// Its nodes, in order along it.
    pub nodes: Vec<usize>,
}

/// The tinted background of a layer's bands (Components).
#[derive(Debug, Clone, PartialEq)]
pub struct ArchGroup {
    /// `layer:<name>` or `layer:Other`.
    pub key: String,
    /// The layer's name.
    pub label: String,
    /// The layer's tone.
    pub tone: Tone,
    /// The rectangle that spans its bands.
    pub rect: Rect,
    /// Its bands (indexes of [`ArchLayout::lanes`]), top to bottom.
    pub lanes: Vec<usize>,
}

/// A diagram laid out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArchLayout {
    /// The diagram.
    pub diagram: Diagram,
    /// How its lanes stand.
    pub orientation: Orientation,
    /// The lanes, in order (left to right, or top to bottom).
    pub lanes: Vec<ArchLane>,
    /// The layers (Components only), top to bottom.
    pub groups: Vec<ArchGroup>,
    /// The drawn parts.
    pub nodes: Vec<ArchNode>,
    /// The drawn links.
    pub edges: Vec<ArchEdge>,
    /// For each part, the parts one link away in either direction (sorted).
    pub neighbours: Vec<Vec<usize>>,
    /// For each part, the links that touch it (sorted).
    pub edges_of: Vec<Vec<usize>>,
    /// Parts not drawn.
    pub hidden_parts: usize,
    /// Links not drawn.
    pub hidden_links: usize,
    /// The sentence shown instead of an empty diagram.
    pub placeholder: Option<String>,
    /// The width of the whole picture.
    pub width: f64,
    /// Its height.
    pub height: f64,
    /// How the Since button names the baseline the statuses compare with ("30 days ago");
    /// `None` without a comparison ([`arch_layout_of`]).
    pub since: Option<String>,
    /// With a comparison: removed parts are drawn (the options' `show_removed`).
    pub show_removed: bool,
    /// Removed parts this diagram would draw that "Show removed" off leaves out.
    pub hidden_removed: usize,
    /// The ages were read from the last 512 commits only, and a part has an age.
    pub ages_cut: bool,
    /// Where the links' labels and status marks stand.
    pub labels: LabelPlaces,
    /// How many node visits the layout took (a bound the tests check).
    pub(crate) visits: usize,
}

impl ArchLayout {
    /// The index of the node drawing the element `id`.
    pub fn node_of(&self, id: &ElementId) -> Option<usize> {
        self.nodes.iter().position(|n| n.id.as_ref() == Some(id))
    }

    /// The index of the node with key `key`.
    pub fn node_by_key(&self, key: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.key == key)
    }

    /// The index of the link drawing the relation `id`.
    pub fn edge_of(&self, id: &ElementId) -> Option<usize> {
        self.edges
            .iter()
            .position(|e| e.relation.as_ref() == Some(id))
    }

    /// The cards of every lane, for [`route`].
    pub fn lane_cards(&self) -> Vec<LaneCards> {
        lane_cards(self.orientation, &self.lanes, &self.nodes)
    }
}

/// The sentence of a diagram with nothing to draw.
pub const fn placeholder_text(diagram: Diagram) -> &'static str {
    match diagram {
        Diagram::Context => "No actors or external systems were found in this repository.",
        Diagram::Containers => "No deployable units were found in this repository.",
        Diagram::Components => "No packages or modules were found in this repository.",
        Diagram::Data => "No schema sources were found in this repository.",
        Diagram::Pipelines => "No CI/CD workflows were found in this repository.",
        Diagram::Flows => "No key flows were found in this repository.",
        Diagram::Overview => "Nothing was found in this repository.",
    }
}

/// Whether a diagram is drawn on the canvas (the Overview and Flows are not).
pub const fn is_canvas(diagram: Diagram) -> bool {
    matches!(
        diagram,
        Diagram::Context
            | Diagram::Containers
            | Diagram::Components
            | Diagram::Data
            | Diagram::Pipelines
    )
}

/// The diagram tab that draws the element `id`: Context for actors and the system, Containers
/// for containers and external systems, Components, Data, CI/CD for pipelines, jobs and
/// environments, Flows; a relation's that of its ends; the Overview for the rest.
pub fn diagram_of(model: &ArchModel, id: &ElementId) -> Diagram {
    match id.kind() {
        ElementKind::System | ElementKind::Actor => Diagram::Context,
        ElementKind::Container | ElementKind::External => Diagram::Containers,
        ElementKind::Component => Diagram::Components,
        ElementKind::Entity => Diagram::Data,
        ElementKind::Pipeline | ElementKind::Job | ElementKind::Environment => Diagram::Pipelines,
        ElementKind::Flow => Diagram::Flows,
        ElementKind::ConfigKey => Diagram::Overview,
        ElementKind::Relation => {
            model
                .relations
                .iter()
                .find(|r| &r.id == id)
                .map_or(Diagram::Overview, |r| match (r.from.kind(), r.to.kind()) {
                    (ElementKind::Entity, _) | (_, ElementKind::Entity) => Diagram::Data,
                    (ElementKind::Component, _) | (_, ElementKind::Component) => {
                        Diagram::Components
                    }
                    (ElementKind::Actor, _) | (_, ElementKind::Actor) => Diagram::Context,
                    (ElementKind::Job | ElementKind::Pipeline, _)
                    | (_, ElementKind::Job | ElementKind::Pipeline) => Diagram::Pipelines,
                    _ => Diagram::Containers,
                })
        }
    }
}

/// "34 more parts and 120 links are not drawn; the outline lists them all."; `None` when
/// everything is drawn.
pub fn left_out_text(layout: &ArchLayout) -> Option<String> {
    use super::texts::{count, grouped, plural, to_u64};
    let (p, l) = (to_u64(layout.hidden_parts), to_u64(layout.hidden_links));
    let more =
        |n: u64, one: &str, many: &str| format!("{} more {}", grouped(n), plural(n, one, many));
    let what = match (p, l) {
        (0, 0) => return None,
        (0, l) => format!("{} {}", more(l, "link", "links"), plural(l, "is", "are")),
        (p, 0) => format!("{} {}", more(p, "part", "parts"), plural(p, "is", "are")),
        (p, l) => format!(
            "{} and {} are",
            more(p, "part", "parts"),
            count(l, "link", "links")
        ),
    };
    Some(format!("{what} not drawn; the outline lists them all."))
}

// ------------------------------------------------------------------ keyboard

/// The nearest drawn part from `active` in the direction of `dir`, by the rectangles' centres;
/// for the two keys that run along a lane (Up and Down in columns, Left and Right in bands) a
/// part of the same lane is preferred. `None` when nothing lies that way.
pub fn arch_move(layout: &ArchLayout, active: usize, dir: Move) -> Option<usize> {
    let node = layout.nodes.get(active)?;
    let c = node.rect.center();
    let along = matches!(
        (layout.orientation, dir),
        (Orientation::Columns, Move::Up | Move::Down)
            | (Orientation::Bands, Move::Left | Move::Right)
    );
    let ahead = |p: Point| -> Option<(f64, f64)> {
        let (dx, dy) = (p.x - c.x, p.y - c.y);
        let (primary, secondary) = match dir {
            Move::Up => (-dy, dx),
            Move::Down => (dy, dx),
            Move::Left => (-dx, dy),
            Move::Right => (dx, dy),
        };
        (primary > 1e-6).then_some((primary, secondary.abs()))
    };
    let best = |same_lane: bool| -> Option<usize> {
        let mut best: Option<(f64, usize)> = None;
        for (i, n) in layout.nodes.iter().enumerate() {
            if i == active || (same_lane && n.lane != node.lane) {
                continue;
            }
            let Some((p, s)) = ahead(n.rect.center()) else {
                continue;
            };
            let score = p + 2.0 * s;
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, i));
            }
        }
        best.map(|(_, i)| i)
    };
    if along && let Some(i) = best(true) {
        return Some(i);
    }
    best(false)
}

/// The first drawn part: the first of the first lane.
pub fn arch_first(layout: &ArchLayout) -> Option<usize> {
    layout.lanes.iter().find_map(|l| l.nodes.first().copied())
}

/// The last drawn part: the last of the last lane.
pub fn arch_last(layout: &ArchLayout) -> Option<usize> {
    layout
        .lanes
        .iter()
        .rev()
        .find_map(|l| l.nodes.last().copied())
}

// ------------------------------------------------------------------ building

/// A part before it is placed.
#[derive(Debug, Clone)]
struct Cand {
    node: ArchNode,
    /// Its lane (columns) or its level (bands: a layer's depth).
    lane: usize,
}

/// A link before its ends are placed.
#[derive(Debug, Clone)]
struct CandEdge {
    from: String,
    to: String,
    key: String,
    label: String,
    approximate: bool,
    relation: Option<ElementId>,
}

/// The node of the element `id` of `model`, in lane `lane`.
fn part(model: &ArchModel, id: &ElementId, lane: usize) -> Cand {
    let (tone, icon) = tone_and_icon(model, id);
    let kind_line = element_kind_line(model, id);
    let path = element_path(model, id);
    let shape = match id.kind() {
        ElementKind::Actor => Shape::Actor,
        ElementKind::External => Shape::External,
        ElementKind::System => Shape::System,
        ElementKind::Entity => Shape::Entity,
        _ => Shape::Part,
    };
    let name = part_name(model, id).text();
    let description = part_description(&kind_line, path.as_deref());
    let title = element_name(model, id);
    Cand {
        node: ArchNode {
            id: Some(id.clone()),
            key: id.to_string(),
            kind: Some(id.kind()),
            tone,
            icon,
            shape,
            card_title: title.clone(),
            title,
            kind_line,
            path,
            extra: Vec::new(),
            status: None,
            age: None,
            confidence: element_confidence(model, id),
            origin: Origin::Detected,
            dimmed: false,
            holds: 0,
            lane,
            rect: Rect::default(),
            name,
            description,
        },
        lane,
    }
}

fn inferred(c: Confidence) -> bool {
    c != Confidence::Exact
}

/// The label of a relation's link: its label and protocol.
fn link_label(r: &Relation) -> String {
    match &r.protocol {
        Some(p) if !r.label.contains(p.as_ref()) => format!("{} ({p})", r.label),
        _ => r.label.to_string(),
    }
}

/// A development-only dependency (assembly labels it "dev").
pub(crate) fn is_dev(r: &Relation) -> bool {
    r.kind == RelationKind::DependsOn
        && (r.label.as_ref() == "dev" || r.id.as_str().ends_with("#dependsOn#dev"))
}

/// `model` laid out as `diagram` with `options`.
///
/// With a comparison `diff`, `model` is the shown model plus the removed parts (the view's
/// [`merged`](ArchView::merged)): every part and link carries its status (new, changed or
/// removed), and a removed part is laid out with the others, where its id puts it in its lane.
/// With `options.show_removed` off the removed parts and their links are left out, and the
/// layout counts how many this diagram would draw ([`ArchLayout::hidden_removed`]).
pub fn arch_layout(
    model: &ArchModel,
    diff: Option<&ModelDiff>,
    diagram: Diagram,
    options: &LayoutOptions,
) -> ArchLayout {
    let filtered;
    let mut hidden_removed = 0usize;
    let model = match diff {
        Some(d) if !options.show_removed => {
            hidden_removed = d
                .changes
                .iter()
                .filter(|(id, c)| {
                    c.status == Status::Removed
                        && id.kind() != ElementKind::Relation
                        && diagram_of(model, id) == diagram
                })
                .count();
            filtered = without_removed(model, d);
            &filtered
        }
        _ => model,
    };
    let mut layout = laid_out(model, diagram, options);
    if let Some(d) = diff {
        layout.show_removed = options.show_removed;
        layout.hidden_removed = hidden_removed;
        for n in &mut layout.nodes {
            n.status = n.id.as_ref().and_then(|id| shown_status(Some(d), id));
        }
        for e in &mut layout.edges {
            e.status = e
                .relation
                .as_ref()
                .filter(|r| r.as_str() == e.key)
                .and_then(|r| shown_status(Some(d), r));
        }
    }
    // The places of the labels, once the statuses are set: a prefix changes a width.
    for e in &mut layout.edges {
        e.label_w = label_width(&label_text(e));
    }
    let mut visits = 0usize;
    layout.labels = place_all(&layout, &mut visits);
    layout.visits += visits;
    layout
}

/// The layout of `view`'s shown diagram at `now_ms`: `None` without a model and for a diagram
/// with no canvas (the Overview, Flows).
///
/// It draws the shown model, or with a comparison the shown model plus the removed parts
/// ([`ArchView::merged`]) with their statuses ([`arch_layout`]), and marks every part: its age
/// when it is fairly new ([`age_of`], none for a removed part), and its accessible name with
/// the status sentence ("new since 7 days ago") and the age sentence before the confidence word
/// (ui-spec.md section 15.9). It also notes the baseline's label for the legend
/// ([`ArchLayout::since`]) and whether the ages were cut.
pub fn arch_layout_of(view: &ArchView, now_ms: i64) -> Option<ArchLayout> {
    let model = view.model.as_deref()?;
    if !is_canvas(view.diagram) {
        return None;
    }
    let diff = view.diff.as_deref();
    let draw = match (diff, view.merged.as_deref()) {
        (Some(_), Some(merged)) => merged,
        _ => model,
    };
    let mut layout = arch_layout(draw, diff, view.diagram, &LayoutOptions::of(view));
    let label = compared_label(view).filter(|_| diff.is_some());
    layout.since = label.map(ToOwned::to_owned);
    for n in &mut layout.nodes {
        let Some(id) = n.id.clone() else {
            continue;
        };
        n.age = if n.status == Some(Status::Removed) {
            None
        } else {
            age_of(view, &id).and_then(|a| age_view(&a, now_ms))
        };
        let mut name = part_name(draw, &id);
        name.status = n
            .status
            .zip(label)
            .map(|(s, l)| status_sentence(s, l))
            .filter(|s| !s.is_empty());
        name.age = n.age.as_ref().map(|a| a.sentence.clone());
        n.name = name.text();
    }
    layout.ages_cut =
        view.ages.as_ref().is_some_and(|a| a.cut) && layout.nodes.iter().any(|n| n.age.is_some());
    Some(layout)
}

/// `model` laid out as `diagram` with `options`, without statuses.
fn laid_out(model: &ArchModel, diagram: Diagram, options: &LayoutOptions) -> ArchLayout {
    let mut visits = 0usize;
    let mut layout = match diagram {
        Diagram::Context => context(model, &mut visits),
        Diagram::Containers => containers(model, options, &mut visits),
        Diagram::Components => components(model, options, &mut visits),
        Diagram::Data => data(model, &mut visits),
        Diagram::Pipelines => pipelines(model, &mut visits),
        Diagram::Overview | Diagram::Flows => ArchLayout::default(),
    };
    layout.diagram = diagram;
    if is_canvas(diagram) && layout.nodes.is_empty() && layout.placeholder.is_none() {
        layout.placeholder = Some(placeholder_text(diagram).to_owned());
    }
    layout.visits += visits;
    layout
}

// ------------------------------------------------------------------ the diagrams

fn context(model: &ArchModel, visits: &mut usize) -> ArchLayout {
    if model.actors.is_empty() && model.externals.is_empty() {
        return ArchLayout {
            placeholder: Some(placeholder_text(Diagram::Context).to_owned()),
            ..ArchLayout::default()
        };
    }
    let mut cands = Vec::new();
    for a in &model.actors {
        cands.push(part(model, &a.id, 0));
    }
    let system = model.system.id.clone();
    let mut sys = part(model, &system, 1);
    let services: Vec<String> = model
        .containers
        .iter()
        .filter(|c| !c.kind.is_data_store())
        .map(|c| c.name.to_string())
        .collect();
    sys.node.extra = capped_lines(&services, MAX_SERVICES);
    cands.push(sys);
    for e in &model.externals {
        cands.push(part(model, &e.id, 2));
    }
    // Every relation, its ends lifted to the system unless they are actors or externals.
    let lift = |id: &ElementId| -> ElementId {
        if matches!(id.kind(), ElementKind::Actor | ElementKind::External) {
            id.clone()
        } else {
            system.clone()
        }
    };
    let drawn: BTreeSet<String> = cands.iter().map(|c| c.node.key.clone()).collect();
    let mut merged: BTreeMap<(ElementId, ElementId), (BTreeSet<String>, bool, ElementId)> =
        BTreeMap::new();
    for r in &model.relations {
        let (from, to) = (lift(&r.from), lift(&r.to));
        if from == to || !drawn.contains(from.as_str()) || !drawn.contains(to.as_str()) {
            continue;
        }
        let e = merged
            .entry((from, to))
            .or_insert_with(|| (BTreeSet::new(), true, r.id.clone()));
        e.0.insert(r.label.to_string());
        e.1 &= inferred(r.confidence);
    }
    let edges = merged
        .into_iter()
        .map(|((from, to), (labels, approx, first))| CandEdge {
            key: format!("ctx:{from}->{to}"),
            from: from.to_string(),
            to: to.to_string(),
            label: labels.into_iter().collect::<Vec<_>>().join(", "),
            approximate: approx,
            relation: Some(first),
        })
        .collect();
    // The system's card lists its services, so it grows with them.
    columns(
        &["Actors", "System", "External systems"],
        cands,
        edges,
        CARD_W,
        &|n| {
            if n.shape == Shape::System {
                CARD_H.max(entity_height(n))
            } else {
                CARD_H
            }
        },
        visits,
    )
}

/// The Containers column of a container of `kind`.
const fn container_lane(kind: ContainerKind) -> usize {
    match kind {
        ContainerKind::WebApp | ContainerKind::Desktop | ContainerKind::Mobile => 0,
        ContainerKind::Api
        | ContainerKind::Function
        | ContainerKind::Proxy
        | ContainerKind::Cli
        | ContainerKind::Other => 1,
        ContainerKind::Worker | ContainerKind::Job | ContainerKind::Tool => 2,
        ContainerKind::Database
        | ContainerKind::Cache
        | ContainerKind::Queue
        | ContainerKind::ObjectStorage
        | ContainerKind::Search => 3,
    }
}

fn containers(model: &ArchModel, options: &LayoutOptions, visits: &mut usize) -> ArchLayout {
    if model.containers.is_empty() {
        return ArchLayout {
            placeholder: Some(placeholder_text(Diagram::Containers).to_owned()),
            ..ArchLayout::default()
        };
    }
    let env = options
        .environment
        .as_ref()
        .and_then(|id| model.environments.iter().find(|e| &e.id == id));
    let mut cands = Vec::new();
    for c in &model.containers {
        cands.push(part(model, &c.id, container_lane(c.kind)));
    }
    for e in &model.externals {
        // A database, cache, queue or object store stands with the data stores, whoever runs it.
        let lane = if tone_of_external(e.category) == Tone::External {
            4
        } else {
            3
        };
        cands.push(part(model, &e.id, lane));
    }
    if let Some(env) = env {
        for c in &mut cands {
            let Some(id) = &c.node.id else { continue };
            match env.deployments.iter().find(|d| &d.element == id) {
                Some(d) => {
                    let place: Vec<&str> = d
                        .platform
                        .iter()
                        .chain(d.region.iter())
                        .map(AsRef::as_ref)
                        .collect();
                    if !place.is_empty() {
                        c.node.extra = vec![place.join(" · ")];
                    }
                }
                None => c.node.dimmed = true,
            }
        }
    }
    let drawn: BTreeSet<String> = cands.iter().map(|c| c.node.key.clone()).collect();
    let edges = model
        .relations
        .iter()
        .filter(|r| drawn.contains(r.from.as_str()) && drawn.contains(r.to.as_str()))
        .filter(|r| r.from != r.to)
        .map(|r| CandEdge {
            from: r.from.to_string(),
            to: r.to.to_string(),
            key: r.id.to_string(),
            label: link_label(r),
            approximate: inferred(r.confidence),
            relation: Some(r.id.clone()),
        })
        .collect();
    let h = if env.is_some() {
        CARD_H + CARD_LINE
    } else {
        CARD_H
    };
    columns(
        &[
            "Clients and web apps",
            "APIs",
            "Workers and jobs",
            "Data stores",
            "External services",
        ],
        cands,
        edges,
        CARD_W,
        &|_| h,
        visits,
    )
}

fn data(model: &ArchModel, visits: &mut usize) -> ArchLayout {
    if model.entities.is_empty() {
        return ArchLayout {
            placeholder: Some(placeholder_text(Diagram::Data).to_owned()),
            ..ArchLayout::default()
        };
    }
    let ids: BTreeSet<&ElementId> = model.entities.iter().map(|e| &e.id).collect();
    // The references: the relations, then field references no relation covers.
    let mut edges: Vec<CandEdge> = Vec::new();
    let mut covered: BTreeSet<(&ElementId, &ElementId)> = BTreeSet::new();
    for r in model
        .relations
        .iter()
        .filter(|r| r.kind == RelationKind::References)
    {
        if !ids.contains(&r.from) || !ids.contains(&r.to) || r.from == r.to {
            continue;
        }
        covered.insert((&r.from, &r.to));
        let label = match &r.cardinality {
            Some(c) => format!("{} ({c})", r.label),
            None => r.label.to_string(),
        };
        edges.push(CandEdge {
            from: r.from.to_string(),
            to: r.to.to_string(),
            key: r.id.to_string(),
            label,
            approximate: inferred(r.confidence),
            relation: Some(r.id.clone()),
        });
    }
    for e in &model.entities {
        for f in &e.fields {
            let Some(target) = &f.references else {
                continue;
            };
            if target.entity == e.id
                || !ids.contains(&target.entity)
                || !covered.insert((&e.id, &target.entity))
            {
                continue;
            }
            edges.push(CandEdge {
                from: e.id.to_string(),
                to: target.entity.to_string(),
                key: format!("ref:{}->{}#{}", e.id, target.entity, f.name),
                label: f.name.to_string(),
                approximate: false,
                relation: None,
            });
        }
    }
    // Columns by reference depth: an entity nobody refers to stands first, one that is
    // referred to one column after the last that refers to it.
    let keys: Vec<String> = model.entities.iter().map(|e| e.id.to_string()).collect();
    let depth = longest_depth(&keys, &edges, visits);
    let mut cands = Vec::new();
    for e in &model.entities {
        let lane = depth.get(e.id.as_str()).copied().unwrap_or(0);
        let mut c = part(model, &e.id, lane);
        c.node.extra = entity_lines(e);
        cands.push(c);
    }
    let max = cands.iter().map(|c| c.lane).max().unwrap_or(0);
    let labels: Vec<&str> = (0..=max).map(|_| "").collect();
    columns(&labels, cands, edges, CARD_W, &entity_height, visits)
}

/// The height of a card that grows with its lines (an entity's, the system's): its rows and
/// the least room around them.
fn entity_height(n: &ArchNode) -> f64 {
    n.rows_height() + CARD_CHROME
}

/// The lines of an entity card: its fields (keys first), at most [`MAX_FIELDS`], then "… N more".
fn entity_lines(e: &super::Entity) -> Vec<String> {
    let mut fields: Vec<&super::Field> = e.fields.iter().collect();
    fields.sort_by_key(|f| {
        if f.primary {
            0
        } else if f.references.is_some() {
            1
        } else if f.unique {
            2
        } else {
            3
        }
    });
    let lines: Vec<String> = fields
        .iter()
        .map(|f| {
            let key = if f.primary {
                "  PK"
            } else if f.references.is_some() {
                "  FK"
            } else if f.unique {
                "  UK"
            } else {
                ""
            };
            format!("{}  {}{key}", f.name, f.ty)
        })
        .collect();
    capped_lines(&lines, MAX_FIELDS)
}

/// At most `max` of `lines`, then "… N more".
fn capped_lines(lines: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = lines.iter().take(max).cloned().collect();
    if lines.len() > max {
        out.push(format!("… {} more", lines.len() - max));
    }
    out
}

fn pipelines(model: &ArchModel, visits: &mut usize) -> ArchLayout {
    if model.pipelines.is_empty() {
        return ArchLayout {
            placeholder: Some(placeholder_text(Diagram::Pipelines).to_owned()),
            ..ArchLayout::default()
        };
    }
    let mut cands = Vec::new();
    let mut edges = Vec::new();
    let mut envs: BTreeSet<&ElementId> = BTreeSet::new();
    let mut job_depth: BTreeMap<&ElementId, usize> = BTreeMap::new();
    for p in &model.pipelines {
        let jobs: BTreeSet<&ElementId> = p.jobs.iter().map(|j| &j.id).collect();
        // Depth by `needs`, bounded by the number of jobs (a cycle stops there).
        let mut depth: BTreeMap<&ElementId, usize> = p.jobs.iter().map(|j| (&j.id, 0)).collect();
        for _ in 0..p.jobs.len() {
            let mut changed = false;
            for j in &p.jobs {
                *visits += 1;
                let d = j
                    .needs
                    .iter()
                    .filter(|n| jobs.contains(n))
                    .filter_map(|n| depth.get(n))
                    .map(|d| d + 1)
                    .max()
                    .unwrap_or(0)
                    .min(p.jobs.len());
                if depth.get(&j.id).is_some_and(|old| *old < d) {
                    depth.insert(&j.id, d);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for (i, t) in p.triggers.iter().enumerate() {
            let key = format!("trigger:{}#{i}", p.id);
            let title = trigger_words(t);
            let kind_line = kind_line("Trigger", &[&p.name]);
            let name = AccessibleName {
                name: title.clone(),
                kind: "trigger".to_owned(),
                ..AccessibleName::default()
            }
            .text();
            cands.push(Cand {
                node: ArchNode {
                    id: None,
                    key: key.clone(),
                    kind: None,
                    tone: Tone::Neutral,
                    icon: tone_icon(None, Tone::Neutral),
                    shape: Shape::Actor,
                    description: part_description(&kind_line, None),
                    card_title: title.clone(),
                    title,
                    kind_line,
                    path: None,
                    extra: Vec::new(),
                    status: None,
                    age: None,
                    confidence: Confidence::Exact,
                    origin: Origin::Detected,
                    dimmed: false,
                    holds: 0,
                    lane: 0,
                    rect: Rect::default(),
                    name,
                },
                lane: 0,
            });
            for j in p
                .jobs
                .iter()
                .filter(|j| !j.needs.iter().any(|n| jobs.contains(n)))
            {
                edges.push(CandEdge {
                    from: key.clone(),
                    to: j.id.to_string(),
                    key: format!("{key}->{}", j.id),
                    label: "triggers".to_owned(),
                    approximate: false,
                    relation: None,
                });
            }
        }
        for j in &p.jobs {
            let d = depth.get(&j.id).copied().unwrap_or(0);
            job_depth.insert(&j.id, d);
            for n in j.needs.iter().filter(|n| jobs.contains(n)) {
                let gate = match j.gate {
                    Some(super::Gate::ManualTrigger) => "then · manual",
                    Some(super::Gate::EnvironmentApproval) => "then · approval",
                    Some(super::Gate::Condition) => "then · condition",
                    None => "then",
                };
                edges.push(CandEdge {
                    from: n.to_string(),
                    to: j.id.to_string(),
                    key: format!("needs:{n}->{}", j.id),
                    label: gate.to_owned(),
                    approximate: false,
                    relation: None,
                });
            }
            if let Some(env) = &j.environment
                && model.environments.iter().any(|e| &e.id == env)
            {
                envs.insert(env);
                edges.push(CandEdge {
                    from: j.id.to_string(),
                    to: env.to_string(),
                    key: format!("deploys:{}->{env}", j.id),
                    label: "deploys to".to_owned(),
                    approximate: false,
                    relation: None,
                });
            }
        }
    }
    let max_depth = job_depth.values().copied().max().unwrap_or(0);
    for (id, d) in &job_depth {
        cands.push(part(model, id, 1 + d));
    }
    let env_lane = max_depth + 2;
    for e in &envs {
        cands.push(part(model, e, env_lane));
    }
    let mut labels: Vec<&str> = vec!["Triggers"];
    for d in 0..=max_depth {
        labels.push(if d == 0 { "Jobs" } else { "Then" });
    }
    labels.push("Environments");
    columns(&labels, cands, edges, CARD_W, &|_| CARD_H, visits)
}

// ------------------------------------------------------------------ columns

/// Lays out `cands` in the columns named `labels` (empty ones left out), with `edges`.
fn columns(
    labels: &[&str],
    cands: Vec<Cand>,
    edges: Vec<CandEdge>,
    card_w: f64,
    height: &dyn Fn(&ArchNode) -> f64,
    visits: &mut usize,
) -> ArchLayout {
    let (cands, hidden_parts) = cap_parts(cands, &edges);
    let (edges, hidden_links) = cap_links(&cands, edges);
    // The lanes, in order, without the empty ones.
    let mut by_lane: BTreeMap<usize, Vec<Cand>> = BTreeMap::new();
    for c in cands {
        by_lane.entry(c.lane).or_default().push(c);
    }
    let mut lanes: Vec<(String, Vec<Cand>)> = by_lane
        .into_iter()
        .map(|(i, mut cs)| {
            cs.sort_by(|a, b| a.node.key.cmp(&b.node.key));
            (labels.get(i).copied().unwrap_or("").to_owned(), cs)
        })
        .collect();
    let mut groups: Vec<Vec<Cand>> = lanes.iter_mut().map(|(_, cs)| std::mem::take(cs)).collect();
    order_lanes(&mut groups, &edges, visits);
    // Geometry.
    let mut nodes: Vec<ArchNode> = Vec::new();
    let mut out_lanes: Vec<ArchLane> = Vec::new();
    let mut x = MARGIN;
    let mut bottom = MARGIN + LANE_HEAD;
    for (li, ((label, _), cs)) in lanes.into_iter().zip(groups).enumerate() {
        let mut y = MARGIN + LANE_HEAD;
        let mut idx = Vec::new();
        for c in cs {
            *visits += 1;
            let mut n = c.node;
            let h = height(&n);
            n.lane = li;
            n.rect = Rect { x, y, w: card_w, h };
            y += h + ROW_GAP;
            idx.push(nodes.len());
            nodes.push(n);
        }
        let lane_bottom = (y - ROW_GAP).max(MARGIN + LANE_HEAD);
        bottom = bottom.max(lane_bottom);
        out_lanes.push(ArchLane {
            label,
            rect: Rect {
                x,
                y: MARGIN,
                w: card_w,
                h: lane_bottom - MARGIN,
            },
            nodes: idx,
        });
        x += card_w + LANE_GAP;
    }
    let width = if out_lanes.is_empty() {
        2.0 * MARGIN
    } else {
        x - LANE_GAP + MARGIN
    };
    finish(
        ArchLayout {
            orientation: Orientation::Columns,
            lanes: out_lanes,
            nodes,
            hidden_parts,
            hidden_links,
            width,
            height: bottom + MARGIN,
            ..ArchLayout::default()
        },
        edges,
        visits,
    )
}

/// At most [`MAX_PARTS`] of `cands`: the most connected, then by key.
fn cap_parts(cands: Vec<Cand>, edges: &[CandEdge]) -> (Vec<Cand>, usize) {
    if cands.len() <= MAX_PARTS {
        return (cands, 0);
    }
    let degree = degrees(edges);
    let mut ranked: Vec<(usize, String)> = cands
        .iter()
        .map(|c| {
            (
                degree.get(c.node.key.as_str()).copied().unwrap_or(0),
                c.node.key.clone(),
            )
        })
        .collect();
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let kept: BTreeSet<String> = ranked.into_iter().take(MAX_PARTS).map(|(_, k)| k).collect();
    let hidden = cands.len() - kept.len();
    (
        cands
            .into_iter()
            .filter(|c| kept.contains(&c.node.key))
            .collect(),
        hidden,
    )
}

/// The links of `edges` between drawn parts, at most [`MAX_LINKS`] (by key), and how many are
/// not drawn.
fn cap_links(cands: &[Cand], edges: Vec<CandEdge>) -> (Vec<CandEdge>, usize) {
    let drawn: BTreeSet<&str> = cands.iter().map(|c| c.node.key.as_str()).collect();
    let total = edges.len();
    let mut seen = BTreeSet::new();
    let mut kept: Vec<CandEdge> = edges
        .into_iter()
        .filter(|e| {
            e.from != e.to && drawn.contains(e.from.as_str()) && drawn.contains(e.to.as_str())
        })
        .filter(|e| seen.insert(e.key.clone()))
        .collect();
    kept.sort_by(|a, b| a.key.cmp(&b.key));
    kept.truncate(MAX_LINKS);
    let hidden = total.saturating_sub(kept.len());
    (kept, hidden)
}

fn degrees(edges: &[CandEdge]) -> BTreeMap<&str, usize> {
    let mut degree: BTreeMap<&str, usize> = BTreeMap::new();
    for e in edges {
        *degree.entry(e.from.as_str()).or_default() += 1;
        *degree.entry(e.to.as_str()).or_default() += 1;
    }
    degree
}

/// Orders the parts within each lane to reduce crossings: a sweep forward, each lane by the
/// mean place of its parts' neighbours in earlier lanes, then a sweep back by later lanes; parts
/// without such neighbours keep their place, and ties go to the key.
fn order_lanes(lanes: &mut [Vec<Cand>], edges: &[CandEdge], visits: &mut usize) {
    let mut adjacent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in edges {
        adjacent
            .entry(e.from.as_str())
            .or_default()
            .push(e.to.as_str());
        adjacent
            .entry(e.to.as_str())
            .or_default()
            .push(e.from.as_str());
    }
    let place = |lanes: &[Vec<Cand>]| -> BTreeMap<String, (usize, f64)> {
        let mut out = BTreeMap::new();
        for (li, l) in lanes.iter().enumerate() {
            for (i, c) in l.iter().enumerate() {
                out.insert(
                    c.node.key.clone(),
                    (li, f64::from(u32::try_from(i).unwrap_or(u32::MAX))),
                );
            }
        }
        out
    };
    let count = lanes.len();
    let forward: Vec<usize> = (1..count).collect();
    let back: Vec<usize> = (0..count.saturating_sub(1)).rev().collect();
    for (sweep, earlier) in [(forward, true), (back, false)] {
        for li in sweep {
            let at = place(lanes);
            let Some(lane) = lanes.get_mut(li) else {
                continue;
            };
            let mut keyed: Vec<(f64, String, Cand)> = Vec::with_capacity(lane.len());
            for (i, c) in lane.drain(..).enumerate() {
                *visits += 1;
                let own = f64::from(u32::try_from(i).unwrap_or(u32::MAX));
                let ns: Vec<f64> = adjacent
                    .get(c.node.key.as_str())
                    .into_iter()
                    .flatten()
                    .filter_map(|k| at.get(*k))
                    .filter(|(l, _)| if earlier { *l < li } else { *l > li })
                    .map(|(_, p)| *p)
                    .collect();
                *visits += ns.len();
                let bary = if ns.is_empty() {
                    own
                } else {
                    ns.iter().sum::<f64>() / f64::from(u32::try_from(ns.len()).unwrap_or(1))
                };
                keyed.push((bary, c.node.key.clone(), c));
            }
            keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            lane.extend(keyed.into_iter().map(|(_, _, c)| c));
        }
    }
}

/// Adds the routes of `edges` and the adjacency to `layout`.
fn finish(mut layout: ArchLayout, edges: Vec<CandEdge>, visits: &mut usize) -> ArchLayout {
    let index: BTreeMap<&str, usize> = layout
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.key.as_str(), i))
        .collect();
    let lanes = lane_cards(layout.orientation, &layout.lanes, &layout.nodes);
    let mut out = Vec::new();
    for e in edges {
        let (Some(&from), Some(&to)) = (index.get(e.from.as_str()), index.get(e.to.as_str()))
        else {
            continue;
        };
        let (Some(a), Some(b)) = (layout.nodes.get(from), layout.nodes.get(to)) else {
            continue;
        };
        *visits += 1;
        let route = route(a.rect, b.rect, a.lane, b.lane, &lanes, layout.orientation);
        out.push(ArchEdge {
            from,
            to,
            key: e.key,
            label: e.label,
            approximate: e.approximate,
            status: None,
            relation: e.relation,
            route,
            label_w: 0.0,
        });
    }
    let n = layout.nodes.len();
    let mut neighbours: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    let mut edges_of: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (i, e) in out.iter().enumerate() {
        *visits += 1;
        if let Some(s) = neighbours.get_mut(e.from) {
            s.insert(e.to);
        }
        if let Some(s) = neighbours.get_mut(e.to) {
            s.insert(e.from);
        }
        if let Some(s) = edges_of.get_mut(e.from) {
            s.push(i);
        }
        if e.to != e.from
            && let Some(s) = edges_of.get_mut(e.to)
        {
            s.push(i);
        }
    }
    // The picture holds every route (a bulge or a run past the last card included).
    let (mut right, mut bottom) = (layout.width, layout.height);
    for e in &out {
        for (_, p) in &e.route.table {
            right = right.max(p.x + MARGIN / 2.0);
            bottom = bottom.max(p.y + MARGIN / 2.0);
        }
    }
    layout.width = right;
    layout.height = bottom;
    layout.edges = out;
    layout.neighbours = neighbours
        .into_iter()
        .map(|s| s.into_iter().collect())
        .collect();
    layout.edges_of = edges_of;
    layout
}

/// The cards of every lane, for routing.
fn lane_cards(orientation: Orientation, lanes: &[ArchLane], nodes: &[ArchNode]) -> Vec<LaneCards> {
    lanes
        .iter()
        .map(|l| {
            let (start, end) = match orientation {
                Orientation::Columns => (l.rect.x, l.rect.right()),
                Orientation::Bands => (l.rect.y, l.rect.bottom()),
            };
            let mut cards: Vec<(f64, f64)> = l
                .nodes
                .iter()
                .filter_map(|i| nodes.get(*i))
                .map(|n| match orientation {
                    Orientation::Columns => (n.rect.y, n.rect.bottom()),
                    Orientation::Bands => (n.rect.x, n.rect.right()),
                })
                .collect();
            cards.sort_by(|a, b| a.0.total_cmp(&b.0));
            LaneCards { start, end, cards }
        })
        .collect()
}

/// The longest chain of `edges` that reaches each of `keys` (0 for none), bounded by the number
/// of keys so that a cycle stops.
fn longest_depth(
    keys: &[String],
    edges: &[CandEdge],
    visits: &mut usize,
) -> BTreeMap<String, usize> {
    let mut depth: BTreeMap<String, usize> = keys.iter().map(|k| (k.clone(), 0)).collect();
    let limit = keys.len().saturating_sub(1);
    for _ in 0..keys.len() {
        let mut changed = false;
        for e in edges {
            *visits += 1;
            let Some(&d) = depth.get(&e.from) else {
                continue;
            };
            let next = (d + 1).min(limit);
            if let Some(t) = depth.get_mut(&e.to)
                && *t < next
            {
                *t = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    depth
}

// ------------------------------------------------------------------ components

fn components(model: &ArchModel, options: &LayoutOptions, visits: &mut usize) -> ArchLayout {
    let members: Vec<&super::Component> = model
        .components
        .iter()
        .filter(|c| {
            options
                .focus_container
                .as_ref()
                .is_none_or(|f| c.containers.contains(f))
        })
        .collect();
    if members.is_empty() {
        return ArchLayout {
            orientation: Orientation::Bands,
            placeholder: Some(placeholder_text(Diagram::Components).to_owned()),
            ..ArchLayout::default()
        };
    }
    let member_set: BTreeSet<&ElementId> = members.iter().map(|c| &c.id).collect();
    let deps: Vec<&Relation> = model
        .relations
        .iter()
        .filter(|r| {
            r.kind == RelationKind::DependsOn
                && r.from != r.to
                && member_set.contains(&r.from)
                && member_set.contains(&r.to)
                && (options.show_dev || !is_dev(r))
        })
        .collect();
    let reduced = transitive_reduction(&deps, visits);
    let mut degree: BTreeMap<&ElementId, usize> = BTreeMap::new();
    for r in &reduced {
        *degree.entry(&r.from).or_default() += 1;
        *degree.entry(&r.to).or_default() += 1;
    }
    let rank_of = |c: &super::Component| -> Option<usize> {
        c.layer
            .as_ref()
            .and_then(|l| model.layers.iter().position(|x| x == l))
    };
    let layer_of: BTreeMap<&ElementId, Option<usize>> =
        members.iter().map(|c| (&c.id, rank_of(c))).collect();
    let order = layer_order(model, &layer_of, &reduced);
    let layer_name = |rank: Option<usize>| -> String {
        rank.and_then(|r| model.layers.get(r))
            .map_or_else(|| "Other".to_owned(), ToString::to_string)
    };
    let layer_tone_of = |rank: Option<usize>| rank.map_or(Tone::Neutral, layer_tone);
    // Per layer: the most connected parts, and a group node for the rest.
    let mut kept: Vec<(&ElementId, Option<usize>)> = Vec::new();
    let mut folded: BTreeMap<Option<usize>, Vec<&ElementId>> = BTreeMap::new();
    for rank in &order {
        let mut ids: Vec<&ElementId> = members
            .iter()
            .filter(|c| layer_of.get(&c.id).copied().flatten() == *rank)
            .map(|c| &c.id)
            .collect();
        ids.sort_by(|a, b| {
            degree
                .get(b)
                .unwrap_or(&0)
                .cmp(degree.get(a).unwrap_or(&0))
                .then_with(|| a.cmp(b))
        });
        let key = group_key(&layer_name(*rank));
        let limit = if options.expanded.contains(&key) {
            usize::MAX
        } else {
            MAX_PER_LAYER
        };
        for (i, id) in ids.into_iter().enumerate() {
            *visits += 1;
            if i < limit {
                kept.push((id, *rank));
            } else {
                folded.entry(*rank).or_default().push(id);
            }
        }
    }
    // Within the part limit: the least connected expanded parts go first.
    let mut hidden_parts = 0usize;
    let groups_drawn = folded.len();
    if kept.len() + groups_drawn > MAX_PARTS {
        let mut ranked: Vec<(usize, &ElementId)> = kept
            .iter()
            .map(|(id, _)| (degree.get(id).copied().unwrap_or(0), *id))
            .collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let keep: BTreeSet<&ElementId> = ranked
            .into_iter()
            .take(MAX_PARTS.saturating_sub(groups_drawn))
            .map(|(_, id)| id)
            .collect();
        hidden_parts = kept.len() - keep.len();
        kept.retain(|(id, _)| keep.contains(id));
    }
    let kept_set: BTreeSet<&ElementId> = kept.iter().map(|(id, _)| *id).collect();
    let fold_of: BTreeMap<&ElementId, String> = folded
        .iter()
        .flat_map(|(rank, ids)| {
            let key = group_key(&layer_name(*rank));
            ids.iter().map(move |id| (*id, key.clone()))
        })
        .collect();
    // The links, their ends drawn or folded into their layer's group node.
    let end = |id: &ElementId| -> Option<String> {
        if kept_set.contains(id) {
            Some(id.to_string())
        } else {
            fold_of.get(id).cloned()
        }
    };
    let mut edges: Vec<CandEdge> = Vec::new();
    let mut pairs: BTreeSet<(String, String)> = BTreeSet::new();
    let mut not_drawn = 0usize;
    for r in &reduced {
        let (Some(from), Some(to)) = (end(&r.from), end(&r.to)) else {
            not_drawn += 1;
            continue;
        };
        if from == to || !pairs.insert((from.clone(), to.clone())) {
            continue;
        }
        let direct = from == r.from.as_str() && to == r.to.as_str();
        edges.push(CandEdge {
            key: if direct {
                r.id.to_string()
            } else {
                format!("group:{from}->{to}")
            },
            from,
            to,
            label: "depends on".to_owned(),
            approximate: inferred(r.confidence),
            relation: Some(r.id.clone()),
        });
    }
    edges.sort_by(|a, b| a.key.cmp(&b.key));
    let hidden_links = not_drawn + edges.len().saturating_sub(MAX_LINKS);
    edges.truncate(MAX_LINKS);
    // Levels: per layer, a part one band below the parts of its layer that depend on it.
    let mut levels: Vec<(Option<usize>, Vec<Cand>)> = Vec::new();
    for rank in &order {
        let ids: Vec<String> = kept
            .iter()
            .filter(|(_, r)| r == rank)
            .map(|(id, _)| id.to_string())
            .collect();
        let inner: Vec<CandEdge> = edges
            .iter()
            .filter(|e| ids.contains(&e.from) && ids.contains(&e.to))
            .cloned()
            .collect();
        let depth = longest_depth(&ids, &inner, visits);
        let deepest = depth.values().copied().max().unwrap_or(0);
        let mut by_level: Vec<Vec<Cand>> = vec![Vec::new(); deepest + 1];
        for (id, _) in kept.iter().filter(|(_, r)| r == rank) {
            let level = depth.get(id.as_str()).copied().unwrap_or(0);
            if let Some(slot) = by_level.get_mut(level) {
                slot.push(part(model, id, 0));
            }
        }
        if let Some(ids) = folded.get(rank) {
            let name = layer_name(*rank);
            let n = ids.len();
            let title = format!("{n} more in {name}");
            let kind_line = format!("Layer {name}");
            let node = ArchNode {
                id: None,
                key: group_key(&name),
                kind: None,
                tone: layer_tone_of(*rank),
                icon: tone_icon(Some(ElementKind::Component), layer_tone_of(*rank)),
                shape: Shape::Group,
                name: AccessibleName {
                    name: title.clone(),
                    kind: "group".to_owned(),
                    ..AccessibleName::default()
                }
                .text(),
                description: part_description(&kind_line, None),
                card_title: title.clone(),
                title,
                kind_line,
                path: None,
                extra: Vec::new(),
                status: None,
                age: None,
                confidence: Confidence::Exact,
                origin: Origin::Detected,
                dimmed: false,
                holds: n,
                lane: 0,
                rect: Rect::default(),
            };
            by_level.push(vec![Cand { node, lane: 0 }]);
        }
        for level in by_level.into_iter().filter(|l| !l.is_empty()) {
            levels.push((*rank, level));
        }
    }
    // Order within the levels, then wrap each level into bands of at most BAND_MAX.
    let mut groups: Vec<Vec<Cand>> = levels
        .iter_mut()
        .map(|(_, cs)| {
            cs.sort_by(|a, b| a.node.key.cmp(&b.node.key));
            std::mem::take(cs)
        })
        .collect();
    order_lanes(&mut groups, &edges, visits);
    let mut bands: Vec<(Option<usize>, Vec<Cand>)> = Vec::new();
    for ((rank, _), cs) in levels.into_iter().zip(groups) {
        let mut chunk = Vec::new();
        for c in cs {
            chunk.push(c);
            if chunk.len() == BAND_MAX {
                bands.push((rank, std::mem::take(&mut chunk)));
            }
        }
        if !chunk.is_empty() {
            bands.push((rank, chunk));
        }
    }
    // Geometry: the layers top to bottom, their bands inside a tinted background. Every layer's
    // background is as wide as the widest band of all, and each band is centred in it.
    let layers: Vec<(Option<usize>, Vec<Vec<Cand>>)> = order
        .iter()
        .map(|rank| {
            let these: Vec<Vec<Cand>> = bands
                .iter_mut()
                .filter(|(r, _)| r == rank)
                .map(|(_, cs)| std::mem::take(cs))
                .collect();
            (*rank, these)
        })
        .filter(|(_, these)| !these.is_empty())
        .collect();
    let inner = layers
        .iter()
        .flat_map(|(_, these)| these.iter().map(|cs| row_width(cs.len())))
        .fold(0.0_f64, f64::max);
    let widest = inner + 2.0 * GROUP_PAD;
    let mut nodes: Vec<ArchNode> = Vec::new();
    let mut lanes: Vec<ArchLane> = Vec::new();
    let mut out_groups: Vec<ArchGroup> = Vec::new();
    let mut y = MARGIN;
    for (rank, these) in layers {
        let top = y;
        let mut band_y = top + LANE_HEAD;
        let mut group_lanes = Vec::new();
        for cs in these {
            let w = row_width(cs.len());
            let start = MARGIN + GROUP_PAD + (inner - w) / 2.0;
            let mut x = start;
            let mut idx = Vec::new();
            let li = lanes.len();
            for c in cs {
                *visits += 1;
                let mut n = c.node;
                n.lane = li;
                n.rect = Rect {
                    x,
                    y: band_y,
                    w: COMPONENT_W,
                    h: COMPONENT_H,
                };
                x += COMPONENT_W + SLOT_GAP;
                idx.push(nodes.len());
                nodes.push(n);
            }
            lanes.push(ArchLane {
                label: String::new(),
                rect: Rect {
                    x: start,
                    y: band_y,
                    w,
                    h: COMPONENT_H,
                },
                nodes: idx,
            });
            group_lanes.push(li);
            band_y += COMPONENT_H + BAND_GAP;
        }
        let bottom = band_y - BAND_GAP + GROUP_PAD;
        let name = layer_name(rank);
        out_groups.push(ArchGroup {
            key: format!("layer:{name}"),
            label: name,
            tone: layer_tone_of(rank),
            rect: Rect {
                x: MARGIN,
                y: top,
                w: widest,
                h: bottom - top,
            },
            lanes: group_lanes,
        });
        y = bottom + BAND_GAP;
    }
    let titles: Vec<&str> = nodes
        .iter()
        .filter(|n| n.kind == Some(ElementKind::Component))
        .map(|n| n.title.as_str())
        .collect();
    if let Some(cut) = shared_prefix(&titles) {
        for n in nodes
            .iter_mut()
            .filter(|n| n.kind == Some(ElementKind::Component))
        {
            n.card_title = n.title.get(cut..).unwrap_or(&n.title).to_owned();
        }
    }
    let height = (y - BAND_GAP + MARGIN).max(2.0 * MARGIN);
    finish(
        ArchLayout {
            orientation: Orientation::Bands,
            lanes,
            groups: out_groups,
            nodes,
            hidden_parts,
            hidden_links,
            width: widest + 2.0 * MARGIN,
            height,
            ..ArchLayout::default()
        },
        edges,
        visits,
    )
}

/// The width of a band of `cards` Components cards: the cards and the gaps between them.
fn row_width(cards: usize) -> f64 {
    let n = f64::from(u32::try_from(cards).unwrap_or(u32::MAX));
    (n * COMPONENT_W + (n - 1.0) * SLOT_GAP).max(0.0)
}

/// The length in bytes of the prefix that the cards of `titles` leave out: the longest prefix
/// they all share, cut back to just after its last separator ([`PREFIX_SEPARATORS`]). `None`
/// (nothing is left out) with fewer than [`SHARED_PREFIX_MIN_PARTS`] titles, a prefix shorter
/// than [`SHARED_PREFIX_MIN_CHARS`] characters, or a title that is the prefix and nothing more.
pub fn shared_prefix(titles: &[&str]) -> Option<usize> {
    if titles.len() < SHARED_PREFIX_MIN_PARTS {
        return None;
    }
    let first = titles.first()?;
    // The longest shared prefix, in bytes at a character boundary of every title.
    let mut len = first.len();
    for t in titles.iter().skip(1) {
        len = first
            .char_indices()
            .zip(t.chars())
            .find(|((_, a), b)| a != b)
            .map_or(first.len().min(t.len()), |((i, _), _)| i)
            .min(len);
    }
    let shared = first.get(..len)?;
    let cut = shared.rfind(PREFIX_SEPARATORS)? + 1;
    let prefix = first.get(..cut)?;
    let long_enough = prefix.chars().count() >= SHARED_PREFIX_MIN_CHARS;
    let all_longer = titles.iter().all(|t| t.len() > cut);
    (long_enough && all_longer).then_some(cut)
}

/// The key of a layer's group node (`group:Core`), the key [`LayoutOptions::expanded`] holds.
pub fn group_key(layer: &str) -> String {
    format!("group:{layer}")
}

/// The layers of the members, top to bottom: a layer with more links into another than back
/// stands above it; ties and cycles keep the order of [`ArchModel::layers`]; "Other" last.
fn layer_order(
    model: &ArchModel,
    layer_of: &BTreeMap<&ElementId, Option<usize>>,
    reduced: &[&Relation],
) -> Vec<Option<usize>> {
    let present: BTreeSet<Option<usize>> = layer_of.values().copied().collect();
    let mut remaining: Vec<usize> = (0..model.layers.len())
        .filter(|r| present.contains(&Some(*r)))
        .collect();
    let mut links: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for r in reduced {
        if let (Some(Some(a)), Some(Some(b))) = (layer_of.get(&r.from), layer_of.get(&r.to))
            && a != b
        {
            *links.entry((*a, *b)).or_default() += 1;
        }
    }
    let above = |a: usize, b: usize| {
        links.get(&(a, b)).copied().unwrap_or(0) > links.get(&(b, a)).copied().unwrap_or(0)
    };
    let mut out = Vec::new();
    while !remaining.is_empty() {
        let pick = remaining
            .iter()
            .position(|x| !remaining.iter().any(|m| m != x && above(*m, *x)))
            .unwrap_or(0);
        out.push(Some(remaining.remove(pick)));
    }
    if present.contains(&None) {
        out.push(None);
    }
    out
}

/// The links of `edges` that are not implied by a longer path. Links are taken in id order (one
/// per pair of ends), and a link is dropped only when its target stays reachable from its source
/// through the links kept so far and the ones still to be judged.
fn transitive_reduction<'r>(edges: &[&'r Relation], visits: &mut usize) -> Vec<&'r Relation> {
    let mut sorted: Vec<&Relation> = edges.to_vec();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut seen = BTreeSet::new();
    sorted.retain(|r| seen.insert((r.from.clone(), r.to.clone())));
    let mut out_of: BTreeMap<&ElementId, Vec<usize>> = BTreeMap::new();
    for (i, r) in sorted.iter().enumerate() {
        out_of.entry(&r.from).or_default().push(i);
    }
    let mut alive = vec![true; sorted.len()];
    for i in 0..sorted.len() {
        let Some(edge) = sorted.get(i) else { continue };
        if let Some(a) = alive.get_mut(i) {
            *a = false;
        }
        let reachable = reaches(&sorted, &out_of, &alive, &edge.from, &edge.to, visits);
        if !reachable && let Some(a) = alive.get_mut(i) {
            *a = true;
        }
    }
    sorted
        .into_iter()
        .zip(alive)
        .filter_map(|(r, a)| a.then_some(r))
        .collect()
}

fn reaches(
    edges: &[&Relation],
    out_of: &BTreeMap<&ElementId, Vec<usize>>,
    alive: &[bool],
    from: &ElementId,
    to: &ElementId,
    visits: &mut usize,
) -> bool {
    let mut stack = vec![from];
    let mut seen = BTreeSet::new();
    while let Some(at) = stack.pop() {
        *visits += 1;
        if at == to {
            return true;
        }
        if !seen.insert(at) {
            continue;
        }
        for i in out_of.get(at).into_iter().flatten() {
            if alive.get(*i) == Some(&true)
                && let Some(r) = edges.get(*i)
            {
                stack.push(&r.to);
            }
        }
    }
    false
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
