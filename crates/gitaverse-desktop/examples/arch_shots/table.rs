//! The table of states: every picture the harness can take, the window that takes it, what it
//! shows, whose zoom it is and the mock's picture of the same state.

/// A group of states, one section of `index.html`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Group {
    /// Wave 3's states, with Since at Nothing.
    Wave3,
    /// The view as it opens: the demo's Since is 30 days ago by itself.
    Since,
    /// Moments of an animation.
    Moments,
    /// A hover made with a pointer move.
    Pointer,
    /// The folder home and the Export dialog, over invented data.
    Invented,
    /// At 1728 x 1117, beside the mock.
    Large,
    /// Gitaverse's own model (`--model`).
    Model,
    /// The owner's decisions of 2026-12-17 on how the view looks and reads (D3 to D8).
    Decisions,
    /// Wave 5's screens: flows with Claude and curation.
    Flows,
    /// The commit graph.
    History,
    /// The panels around the commit graph: their sizes, and hiding them.
    Panels,
    /// The worktrees of a repository (F-066).
    Worktrees,
}

impl Group {
    /// Every group, in the order of `index.html`.
    pub(crate) const ALL: [Self; 12] = [
        Self::Wave3,
        Self::Since,
        Self::Moments,
        Self::Pointer,
        Self::Invented,
        Self::Large,
        Self::Model,
        Self::Decisions,
        Self::Flows,
        Self::History,
        Self::Panels,
        Self::Worktrees,
    ];

    /// The section's heading.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Wave3 => "Wave 3's states, Since at Nothing",
            Self::Since => "The view as it opens: Since at 30 days ago",
            Self::Moments => "Moments of an animation",
            Self::Pointer => "A hover made with the pointer",
            Self::Invented => "The folder home and the Export dialog (invented for the picture)",
            Self::Large => "At 1728 x 1117, beside the mock",
            Self::Model => "Gitaverse's own model",
            Self::Decisions => "The owner's decisions of 2026-12-17 (D3 to D8)",
            Self::Flows => "Wave 5: flows and curation",
            Self::History => "The commit graph",
            Self::Panels => "The panels around the commit graph",
            Self::Worktrees => "The worktrees of a repository",
        }
    }

    /// One paragraph under the heading.
    pub(crate) fn intro(self) -> &'static str {
        match self {
            Self::Wave3 => {
                "The built-in demo repository with Since set to Nothing, so that each picture \
                 stands beside its picture of wave 3. Containers is the counterpart of \
                 mock-nothing.png."
            }
            Self::Since => {
                "The demo as Architecture opens it: Since is 30 days ago by itself, so new, \
                 changed and removed parts wear their badges."
            }
            Self::Moments => {
                "Frames taken in the middle of an animation, at the store's clock: a change of \
                 Since from Nothing to 30 days ago at the fitted zoom, and Architecture just \
                 shown on a tab."
            }
            Self::Pointer => {
                "A pointer move handed to the off-screen window object (in-process, never a \
                 system event): the real hover path and the card's tooltip."
            }
            Self::Invented => {
                "Data invented for the picture: the demo has no folder, writes no files and \
                 answers Export with a toast, so these states are built in the store directly."
            }
            Self::Large => {
                "A 16-inch MacBook Pro with the window filling the screen, where the demo's \
                 Containers fits at about the mock's zoom."
            }
            Self::Model => {
                "Gitaverse's own architecture, from the saved model given with --model, served \
                 by a fake bridge as the discovery of a repository named gitaverse. Since at \
                 Nothing."
            }
            Self::Decisions => {
                "Each decision of 2026-12-17 as the app now shows it, reached through the store's \
                 actions: the outline closed as Architecture opens and one key away (D3), the \
                 Since button's tooltip (D6), the names at the smallest zoom (D7 C), the commit \
                 that removed a part and the button back to the changes (D8 1 and 2), the \
                 canvas's hint (D8 3), the pane head's sentence at two window sizes (D8 4), and \
                 a changed list read as what it gained (D5). The kinds' new icons (D4) are in \
                 the Containers and Overview pictures of every theme, and the quieter lines and \
                 readable names far out (D7) in Gitaverse's own Components."
            }
            Self::Flows => {
                "Flows with Claude and curation, reached through the store's actions; nothing is \
                 sent anywhere. The polyglot shop v3 of the detectors' fixtures on a fake bridge: \
                 its Flows tab before a run, then the dialog that asks before lines are sent, \
                 with the plan the core would prepare for it (its windows rebuilt by the core's \
                 rule from v3's files; the backend and cost lines are the fake bridge's), opened \
                 with the exact prompt (rebuilt the same way: the fake bridge has no prompt), \
                 then with the prompt hidden. \
                 Then the demo's two flows as sequence diagrams with their failure branch, a \
                 participant under the pointer with Motion on, off and with reduced motion, in \
                 the three themes; and curation on the demo: the Details menu, a part renamed, a \
                 note, a part hidden (while it leaves, then at rest) and the outline's Hidden \
                 section."
            }
            Self::History => {
                "The commit graph, one row per commit and one line per branch, over an invented \
                 repository with thirty lanes (garden.rs): long names, HEAD with working changes, \
                 branches ahead, behind and only local, two pull requests, a conflict, remote \
                 branches, merges with folded work side by side, tags and stashes. Then a hidden \
                 branch, a detached HEAD, fifty branches at once and a single commit."
            }
            Self::Panels => {
                "The left panel, the right panel and the bottom pane over the same \
                 repository: open, hidden, made wide, low and as small as they go, in windows of \
                 1512, 1240, 1100 and 960 points, and Architecture with the same widths."
            }
            Self::Worktrees => {
                "An invented repository on a fake bridge, with one folder and with five: the \
                 section of the left panel, its menu, the dialog \"New worktree\", the questions \
                 before one is removed and before the missing ones are cleaned up, a branch that \
                 another worktree has, and the tab of a linked worktree."
            }
        }
    }
}

/// One window of the harness: the states it takes, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scene {
    /// The diagrams and the three themes, Since at Nothing.
    Diagrams,
    /// Hover, selection, legend, filter and zoom, Since at Nothing.
    Pointing,
    /// The dots along the links.
    Dots,
    /// Reduced motion.
    Reduced,
    /// The demo as it opens, Since at 30 days ago.
    Since,
    /// The same, at the zooms the harness sets.
    SinceZoom,
    /// The change of Since, frame by frame.
    Transition,
    /// Architecture just shown on a tab.
    Open,
    /// The pointer on the api's card.
    Pointer,
    /// The folder home.
    Folder,
    /// The Export dialog.
    Export,
    /// The demo at 1728 x 1117.
    Large,
    /// Gitaverse's own model.
    Model,
    /// Gitaverse's own model at 1728 x 1117.
    ModelLarge,
    /// The owner's decisions on the demo.
    Decisions,
    /// The owner's decisions on the demo at 1728 x 1117.
    DecisionsLarge,
    /// The polyglot shop of the detectors' fixtures, v3 against v1, on a fake bridge.
    DecisionsPolyglot,
    /// The polyglot shop v3 on a fake bridge: its Flows tab and the flows consent dialog.
    FlowsPolyglot,
    /// The demo's flows as sequence diagrams.
    FlowsDemo,
    /// Curation on the demo.
    Curation,
    /// A repository with only its main folder.
    WorktreesOne,
    /// A repository with five worktrees.
    Worktrees,
    /// The same with thirty-two branches, after one more was made.
    WorktreesMany,
    /// The five in a window so narrow that the left panel has its smallest width.
    WorktreesNarrow,
    /// The worktrees of the demo repository.
    WorktreesDemo,
    /// The tab of a worktree that another program removed.
    WorktreesRemoved,
    /// The graph over the invented repository, from its top.
    History,
    /// A picked commit, the middle and the end of the list.
    HistoryPlaces,
    /// The pointer on a star and on a line, and a pill dragged over another.
    HistoryPointer,
    /// Narrow panes.
    HistoryPanes,
    /// Other histories: a hidden branch, a detached HEAD, fifty branches, a single commit.
    HistoryOthers,
    /// The panels around the graph.
    Panels,
    /// The panels in a window 1280 points wide.
    Panels1280,
    /// The panels in a window 1240 points wide.
    Panels1240,
    /// The panels in a window 1100 points wide.
    Panels1100,
    /// The panels in a window 960 points wide.
    Panels960,
}

impl Scene {
    /// The windows of [`Group::Panels`].
    pub(crate) const PANELS: [Self; 5] = [
        Self::Panels,
        Self::Panels1280,
        Self::Panels1240,
        Self::Panels1100,
        Self::Panels960,
    ];

    /// A window of a fixed size, whatever `--size` says.
    pub(crate) fn fixed_size(self) -> Option<(f32, f32)> {
        match self {
            Self::Large | Self::ModelLarge | Self::DecisionsLarge => Some(LARGE),
            Self::WorktreesNarrow => Some(NARROW),
            Self::History
            | Self::HistoryPlaces
            | Self::HistoryPointer
            | Self::HistoryOthers
            | Self::Panels
            | Self::WorktreesOne
            | Self::Worktrees
            | Self::WorktreesMany
            | Self::WorktreesDemo
            | Self::WorktreesRemoved => Some(LAPTOP),
            Self::HistoryPanes => Some((1280.0, 900.0)),
            Self::Panels1280 => Some((1280.0, 800.0)),
            Self::Panels1240 => Some((1240.0, 800.0)),
            Self::Panels1100 => Some((1100.0, 760.0)),
            Self::Panels960 => Some((960.0, 700.0)),
            _ => None,
        }
    }
}

/// A 16-inch `MacBook` Pro's screen, which the window fills.
pub(crate) const LARGE: (f32, f32) = (1728.0, 1117.0);

/// A 14-inch `MacBook` Pro's screen, less the menu bar.
pub(crate) const LAPTOP: (f32, f32) = (1512.0, 945.0);
/// A window in which the left panel has its smallest width.
pub(crate) const NARROW: (f32, f32) = (940.0, 700.0);

/// Whose zoom a picture has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Zoom {
    /// The view's own fit.
    Fit,
    /// One the harness set, in percent.
    Set(u32),
}

impl Zoom {
    /// Words for the index and `--list`.
    pub(crate) fn words(self) -> String {
        match self {
            Self::Fit => "the view's fit".to_owned(),
            Self::Set(pct) => format!("{pct} % set by the harness"),
        }
    }
}

/// One state the harness takes a picture of.
#[derive(Debug, Clone, Copy)]
pub(crate) struct State {
    /// The picture's name, without `.png`.
    pub(crate) name: &'static str,
    /// Its section.
    pub(crate) group: Group,
    /// The window that takes it.
    pub(crate) scene: Scene,
    /// What it shows, in one line.
    pub(crate) what: &'static str,
    /// Whose zoom it is.
    pub(crate) zoom: Zoom,
    /// The mock's picture of the same state, if it has one.
    pub(crate) mock: Option<&'static str>,
    /// Whether the state raises a toast (it is then the last of its window).
    pub(crate) toast: bool,
}

const fn s(name: &'static str, group: Group, scene: Scene, what: &'static str) -> State {
    State {
        name,
        group,
        scene,
        what,
        zoom: Zoom::Fit,
        mock: None,
        toast: false,
    }
}

const fn zoomed(mut state: State, pct: u32) -> State {
    state.zoom = Zoom::Set(pct);
    state
}

const fn mock(mut state: State, mock: &'static str) -> State {
    state.mock = Some(mock);
    state
}

const fn toast(mut state: State) -> State {
    state.toast = true;
    state
}

use Group as G;
use Scene as S;

/// Every state, in the order the harness takes them.
pub(crate) const STATES: &[State] = &[
    // a. Wave 3's set, Since at Nothing.
    s(
        "overview-dark",
        G::Wave3,
        S::Diagrams,
        "The Overview, dark, nothing selected",
    ),
    s("context-dark", G::Wave3, S::Diagrams, "Context, dark"),
    mock(
        s(
            "containers-dark",
            G::Wave3,
            S::Diagrams,
            "Containers, dark, nothing selected",
        ),
        "mock-nothing.png",
    ),
    s("components-dark", G::Wave3, S::Diagrams, "Components, dark"),
    s("data-dark", G::Wave3, S::Diagrams, "Data, dark"),
    s("flows-dark", G::Wave3, S::Diagrams, "Flows, dark"),
    s("cicd-dark", G::Wave3, S::Diagrams, "CI/CD, dark"),
    s(
        "containers-light",
        G::Wave3,
        S::Diagrams,
        "Containers, light",
    ),
    s(
        "overview-light",
        G::Wave3,
        S::Diagrams,
        "The Overview, light",
    ),
    s(
        "hover-api-light",
        G::Wave3,
        S::Diagrams,
        "Containers, light: the api hovered (store action)",
    ),
    s(
        "select-worker-light",
        G::Wave3,
        S::Diagrams,
        "Containers, light: the worker selected, Details open",
    ),
    s(
        "legend-external-api-selected-light",
        G::Wave3,
        S::Diagrams,
        "Containers, light: the api selected, the legend's External API or SaaS pointed at",
    ),
    s(
        "containers-hc",
        G::Wave3,
        S::Diagrams,
        "Containers, high contrast",
    ),
    s(
        "overview-hc",
        G::Wave3,
        S::Diagrams,
        "The Overview, high contrast",
    ),
    s(
        "hover-api-hc",
        G::Wave3,
        S::Diagrams,
        "Containers, high contrast: the api hovered (store action)",
    ),
    s(
        "select-worker-hc",
        G::Wave3,
        S::Diagrams,
        "Containers, high contrast: the worker selected",
    ),
    s(
        "legend-external-api-selected-hc",
        G::Wave3,
        S::Diagrams,
        "Containers, high contrast: the api selected, the legend's External API or SaaS pointed at",
    ),
    mock(
        s(
            "hover-api-dark",
            G::Wave3,
            S::Pointing,
            "Containers: the api hovered (store action): it, its neighbours and their links lit",
        ),
        "mock-hover-api.png",
    ),
    mock(
        s(
            "select-worker-dark",
            G::Wave3,
            S::Pointing,
            "Containers: the worker selected, Details with its evidence",
        ),
        "mock-select-worker.png",
    ),
    s(
        "select-worker-evidence-dark",
        G::Wave3,
        S::Pointing,
        "The worker selected, its first evidence row open",
    ),
    s(
        "select-config-evidence-dark",
        G::Wave3,
        S::Pointing,
        "The config name STRIPE_SECRET_KEY selected, its evidence row open on the env file, names only",
    ),
    mock(
        s(
            "legend-external-api-selected-dark",
            G::Wave3,
            S::Pointing,
            "The api selected, the legend's External API or SaaS pointed at",
        ),
        "mock-legend-external.png",
    ),
    s(
        "legend-database-api-selected-dark",
        G::Wave3,
        S::Pointing,
        "The api selected, the legend's Database pointed at",
    ),
    s(
        "outline-filter-api-dark",
        G::Wave3,
        S::Pointing,
        "The outline filtered to \"api\"",
    ),
    s(
        "outline-filter-secret-dark",
        G::Wave3,
        S::Pointing,
        "The outline filtered to \"SECRET\": each secret-named row has one key",
    ),
    zoomed(
        s(
            "zoom-50-dark",
            G::Wave3,
            S::Pointing,
            "Containers at 50 %: names only",
        ),
        50,
    ),
    zoomed(
        s(
            "zoom-35-dark",
            G::Wave3,
            S::Pointing,
            "Containers at 35 %: marks only",
        ),
        35,
    ),
    zoomed(
        s(
            "labels-on-dark",
            G::Wave3,
            S::Pointing,
            "Containers at 100 % with Labels on",
        ),
        100,
    ),
    s(
        "dots-a-dark",
        G::Wave3,
        S::Dots,
        "The dots running, one second after a touch",
    ),
    s(
        "dots-b-dark",
        G::Wave3,
        S::Dots,
        "The dots running, one second later",
    ),
    s(
        "dots-rest-dark",
        G::Wave3,
        S::Dots,
        "The dots at rest, ten seconds after the last touch",
    ),
    s(
        "dots-hover-api-dark",
        G::Wave3,
        S::Dots,
        "The api hovered: the dots run its links",
    ),
    s(
        "motion-off-dark",
        G::Wave3,
        S::Dots,
        "The Motion chip off: no dot",
    ),
    s(
        "reduced-motion-dark",
        G::Wave3,
        S::Reduced,
        "Reduced motion as the window applies the system's setting",
    ),
    // b. As it opens, Since at 30 days ago.
    s(
        "since-overview-dark",
        G::Since,
        S::Since,
        "The Overview as it opens, with its Changes card",
    ),
    s(
        "since-containers-dark",
        G::Since,
        S::Since,
        "Containers: badges NEW, CHANGED, REMOVED and the fairly new glow",
    ),
    s("since-context-dark", G::Since, S::Since, "Context"),
    s("since-components-dark", G::Since, S::Since, "Components"),
    s(
        "since-containers-light",
        G::Since,
        S::Since,
        "Containers, light",
    ),
    s(
        "since-overview-light",
        G::Since,
        S::Since,
        "The Overview, light",
    ),
    s(
        "since-select-new-worker-light",
        G::Since,
        S::Since,
        "The new worker selected, light",
    ),
    s(
        "since-legend-new-api-selected-light",
        G::Since,
        S::Since,
        "The api selected, the legend's NEW pointed at, light",
    ),
    s(
        "since-hover-api-light",
        G::Since,
        S::Since,
        "The api hovered (store action), light",
    ),
    s(
        "since-containers-hc",
        G::Since,
        S::Since,
        "Containers, high contrast",
    ),
    s(
        "since-overview-hc",
        G::Since,
        S::Since,
        "The Overview, high contrast",
    ),
    s(
        "since-select-new-worker-hc",
        G::Since,
        S::Since,
        "The new worker selected, high contrast",
    ),
    s(
        "since-legend-new-api-selected-hc",
        G::Since,
        S::Since,
        "The api selected, the legend's NEW pointed at, high contrast",
    ),
    s(
        "since-hover-api-hc",
        G::Since,
        S::Since,
        "The api hovered (store action), high contrast",
    ),
    s("since-menu-dark", G::Since, S::Since, "The Since menu open"),
    s(
        "since-select-new-worker-dark",
        G::Since,
        S::Since,
        "The new worker selected: Details and its changes",
    ),
    s(
        "since-select-changed-redis-dark",
        G::Since,
        S::Since,
        "The changed Redis selected",
    ),
    s(
        "since-select-removed-mailgun-dark",
        G::Since,
        S::Since,
        "The removed Mailgun selected",
    ),
    s(
        "since-select-removed-mailgun-evidence-dark",
        G::Since,
        S::Since,
        "The removed Mailgun selected, its evidence row open on the baseline's file",
    ),
    s(
        "since-select-new-uncommitted-rabbitmq-dark",
        G::Since,
        S::Since,
        "RabbitMQ, new and not committed yet, selected",
    ),
    s(
        "since-legend-new-api-selected-dark",
        G::Since,
        S::Since,
        "The api selected, the legend's NEW pointed at",
    ),
    s(
        "since-filter-new-api-selected-dark",
        G::Since,
        S::Since,
        "The outline's New chip pressed while the api is selected",
    ),
    s(
        "since-filter-removed-dark",
        G::Since,
        S::Since,
        "The outline's Removed chip pressed, nothing selected",
    ),
    s(
        "since-hover-api-dark",
        G::Since,
        S::Since,
        "The api hovered (store action): lit links with their status",
    ),
    s(
        "since-show-removed-off-dark",
        G::Since,
        S::Since,
        "Show removed off",
    ),
    s(
        "since-last-commit-containers-dark",
        G::Since,
        S::Since,
        "Since the last commit",
    ),
    s(
        "since-7-days-containers-dark",
        G::Since,
        S::Since,
        "Since 7 days ago",
    ),
    toast(s(
        "since-90-days-unavailable-containers-dark",
        G::Since,
        S::Since,
        "Since 90 days ago, which the demo cannot read: it says why (a toast)",
    )),
    zoomed(
        s(
            "since-zoom-100-dark",
            G::Since,
            S::SinceZoom,
            "Containers at 100 %",
        ),
        100,
    ),
    zoomed(
        s(
            "since-labels-on-dark",
            G::Since,
            S::SinceZoom,
            "Containers at 100 % with Labels on",
        ),
        100,
    ),
    zoomed(
        s(
            "since-zoom-50-dark",
            G::Since,
            S::SinceZoom,
            "At 50 %: the badge keeps its word",
        ),
        50,
    ),
    zoomed(
        s(
            "since-zoom-35-dark",
            G::Since,
            S::SinceZoom,
            "At 35 %: only the badge's icon",
        ),
        35,
    ),
    // c. Moments.
    s(
        "transition-000",
        G::Moments,
        S::Transition,
        "Since from Nothing to 30 days ago, motion on: 0 ms",
    ),
    s(
        "transition-060",
        G::Moments,
        S::Transition,
        "The same change at 60 ms",
    ),
    s(
        "transition-150",
        G::Moments,
        S::Transition,
        "The same change at 150 ms",
    ),
    s(
        "transition-300",
        G::Moments,
        S::Transition,
        "The same change at 300 ms",
    ),
    s(
        "transition-440",
        G::Moments,
        S::Transition,
        "The same change at 440 ms (the transition's end)",
    ),
    s(
        "transition-900",
        G::Moments,
        S::Transition,
        "The same change at 900 ms (the pulse's end)",
    ),
    s(
        "transition-motion-off-000",
        G::Moments,
        S::Transition,
        "The same change with the Motion chip off: the first frame",
    ),
    s(
        "open-000",
        G::Moments,
        S::Open,
        "Architecture just shown on a tab: 0 ms",
    ),
    s(
        "open-220",
        G::Moments,
        S::Open,
        "Architecture shown, 220 ms later",
    ),
    s(
        "open-440",
        G::Moments,
        S::Open,
        "Architecture shown, 440 ms later",
    ),
    // d. The pointer.
    s(
        "hover-api-pointer-dark",
        G::Pointer,
        S::Pointer,
        "Containers, Since at Nothing: the pointer on the api's card past the tooltip's delay",
    ),
    // e. Invented data.
    s(
        "folder-home-dark",
        G::Invented,
        S::Folder,
        "A folder tab with three repository rows and their services lines (invented for the picture)",
    ),
    s(
        "folder-home-light",
        G::Invented,
        S::Folder,
        "The same folder home, light (invented for the picture)",
    ),
    s(
        "folder-home-hc",
        G::Invented,
        S::Folder,
        "The same folder home, high contrast (invented for the picture)",
    ),
    s(
        "export-changes-on-link-dark",
        G::Invented,
        S::Export,
        "Export: What changed on, pinned to v1.2.0, with the link to the view's baseline (plan invented for the picture)",
    ),
    s(
        "export-changes-on-link-light",
        G::Invented,
        S::Export,
        "The same dialog, light (plan invented for the picture)",
    ),
    s(
        "export-changes-on-link-hc",
        G::Invented,
        S::Export,
        "The same dialog, high contrast (plan invented for the picture)",
    ),
    s(
        "export-changes-off-dark",
        G::Invented,
        S::Export,
        "Export: What changed off, pinned to a commit (plan invented for the picture)",
    ),
    s(
        "export-changes-disabled-dark",
        G::Invented,
        S::Export,
        "Export: nothing to pin, What changed disabled with its reason (plan invented for the picture)",
    ),
    // f. At 1728 x 1117.
    s(
        "since-overview-dark-1728",
        G::Large,
        S::Large,
        "The Overview as it opens",
    ),
    s(
        "since-context-dark-1728",
        G::Large,
        S::Large,
        "Context as it opens",
    ),
    s(
        "since-components-dark-1728",
        G::Large,
        S::Large,
        "Components as it opens",
    ),
    mock(
        s(
            "since-containers-dark-1728",
            G::Large,
            S::Large,
            "Containers as it opens, Since at 30 days ago",
        ),
        "mock-dark.png",
    ),
    mock(
        s(
            "since-containers-light-1728",
            G::Large,
            S::Large,
            "Containers as it opens, light",
        ),
        "mock-light.png",
    ),
    mock(
        s(
            "since-containers-hc-1728",
            G::Large,
            S::Large,
            "Containers as it opens, high contrast",
        ),
        "mock-hc.png",
    ),
    mock(
        s(
            "since-select-new-worker-dark-1728",
            G::Large,
            S::Large,
            "The new worker selected",
        ),
        "mock-select-worker.png",
    ),
    mock(
        s(
            "since-hover-api-dark-1728",
            G::Large,
            S::Large,
            "Since at 30 days ago: the api hovered (store action), its nine labels",
        ),
        "mock-hover-api.png",
    ),
    mock(
        s(
            "containers-dark-1728",
            G::Large,
            S::Large,
            "Containers, Since at Nothing",
        ),
        "mock-nothing.png",
    ),
    mock(
        s(
            "hover-api-dark-1728",
            G::Large,
            S::Large,
            "Since at Nothing: the api hovered (store action)",
        ),
        "mock-hover-api.png",
    ),
    mock(
        s(
            "legend-external-api-selected-dark-1728",
            G::Large,
            S::Large,
            "Since at Nothing: the api selected, the legend's External API or SaaS pointed at",
        ),
        "mock-legend-external.png",
    ),
    // g. Gitaverse's own model.
    s(
        "gitaverse-overview-dark",
        G::Model,
        S::Model,
        "Gitaverse's Overview",
    ),
    s(
        "gitaverse-context-dark",
        G::Model,
        S::Model,
        "Gitaverse's Context",
    ),
    s(
        "gitaverse-containers-dark",
        G::Model,
        S::Model,
        "Gitaverse's Containers",
    ),
    mock(
        s(
            "gitaverse-components-dark",
            G::Model,
            S::Model,
            "Gitaverse's Components",
        ),
        "mock-gitaverse-nothing.png",
    ),
    s(
        "gitaverse-cicd-dark",
        G::Model,
        S::Model,
        "Gitaverse's CI/CD",
    ),
    s(
        "gitaverse-select-component-dark",
        G::Model,
        S::Model,
        "Gitaverse's Components, the first card of the first band selected: Details gives its \
         full name",
    ),
    s(
        "gitaverse-select-desktop-evidence-dark",
        G::Model,
        S::Model,
        "The desktop selected, its first evidence row open on the cited lines of this source tree",
    ),
    mock(
        s(
            "gitaverse-components-dark-1728",
            G::Model,
            S::ModelLarge,
            "Gitaverse's Components at 1728 x 1117",
        ),
        "mock-gitaverse-nothing.png",
    ),
    // h. The owner's decisions of 2026-12-17.
    mock(
        s(
            "decisions-d3-outline-closed-dark",
            G::Decisions,
            S::Decisions,
            "D3: the demo's Containers as Architecture opens: the outline closed, the canvas at \
             its own fit",
        ),
        "mock-dark.png",
    ),
    s(
        "decisions-d8-live-1440-dark",
        G::Decisions,
        S::Decisions,
        "D8 4: the pane head at 1440 x 900, the outline open: the sentence beside the tabs does \
         not fit whole, so only screen readers have it",
    ),
    s(
        "decisions-d3-outline-open-dark",
        G::Decisions,
        S::Decisions,
        "D3: the outline opened by Ctrl+J's action",
    ),
    s(
        "decisions-d6-since-tooltip-dark",
        G::Decisions,
        S::Decisions,
        "D6: the pointer on the Since button past the tooltip's delay: the changes in all \
         diagrams, and how many this one shows",
    ),
    s(
        "decisions-d8-hint-dark",
        G::Decisions,
        S::Decisions,
        "D8 3: the canvas's hint at its bottom left, clear of the corner controls",
    ),
    s(
        "decisions-d8-hint-pressed-dark",
        G::Decisions,
        S::Decisions,
        "D8 3: after a press on the canvas the hint is gone",
    ),
    s(
        "decisions-d8-removed-by-mailgun-dark",
        G::Decisions,
        S::Decisions,
        "D8 1 and 2: the removed Mailgun selected: Details names the commit that removed it and \
         ends with Back to the changes",
    ),
    zoomed(
        s(
            "decisions-d7-zoom-min-dark",
            G::Decisions,
            S::Decisions,
            "D7 C: Containers at the smallest zoom: every card's name at 9 px, cut inside it",
        ),
        25,
    ),
    mock(
        s(
            "decisions-d8-live-1728-dark",
            G::Decisions,
            S::DecisionsLarge,
            "D8 4: the pane head at 1728 x 1117: the sentence drawn whole",
        ),
        "mock-dark.png",
    ),
    s(
        "decisions-d5-config-added-dark",
        G::Decisions,
        S::DecisionsPolyglot,
        "D5: the polyglot shop v3 against v1 (a fake bridge): the api selected, its Changes say \
         Config: added REDIS_URL, STRIPE_SECRET_KEY, STRIPE_WEBHOOK_SECRET",
    ),
    // i. Wave 5: flows and curation.
    s(
        "flows-polyglot-before-dark",
        G::Flows,
        S::FlowsPolyglot,
        "The polyglot shop v3 (a fake bridge): its Flows tab before a run: the card with Find \
         flows with Claude, the deploy flow and the entry points found",
    ),
    s(
        "flows-polyglot-consent-dark",
        G::Flows,
        S::FlowsPolyglot,
        "Find flows with Claude pressed: Send these lines to Claude? in its review state, each \
         file with the line ranges that go (a short file marked the whole file), opened with \
         the exact prompt the core would render for v3 (rebuilt by the harness), its lines \
         wrapped at the dialog's width",
    ),
    s(
        "flows-polyglot-prompt-hidden-dark",
        G::Flows,
        S::FlowsPolyglot,
        "Hide prompt pressed: the dialog without the prompt, with Preview exact prompt to show \
         it again (then the dialog is cancelled and nothing is sent)",
    ),
    s(
        "flows-checkout-dark",
        G::Flows,
        S::FlowsDemo,
        "The demo's Checkout flow as a sequence diagram, with its failure branch \"if payment \
         fails\", Since at 30 days ago",
    ),
    s(
        "flows-second-dark",
        G::Flows,
        S::FlowsDemo,
        "The demo's second flow, chosen in the flow picker",
    ),
    s(
        "flows-hover-api-dark",
        G::Flows,
        S::FlowsDemo,
        "Checkout with the api under the pointer (store action): its messages lit, the others \
         stepped back, the dot on a lit message",
    ),
    s(
        "flows-hover-api-motion-off-dark",
        G::Flows,
        S::FlowsDemo,
        "The same with the Motion chip off: lit and stepped back, no dot",
    ),
    s(
        "flows-hover-api-reduced-dark",
        G::Flows,
        S::FlowsDemo,
        "The same with Motion on and the system asking for reduced motion: no dot",
    ),
    s(
        "flows-checkout-light",
        G::Flows,
        S::FlowsDemo,
        "Checkout, light theme",
    ),
    s(
        "flows-second-light",
        G::Flows,
        S::FlowsDemo,
        "The second flow, light theme",
    ),
    s(
        "flows-hover-api-light",
        G::Flows,
        S::FlowsDemo,
        "Checkout with the api under the pointer, light theme",
    ),
    s(
        "flows-checkout-hc",
        G::Flows,
        S::FlowsDemo,
        "Checkout, high-contrast theme",
    ),
    s(
        "flows-second-hc",
        G::Flows,
        S::FlowsDemo,
        "The second flow, high-contrast theme",
    ),
    s(
        "flows-hover-api-hc",
        G::Flows,
        S::FlowsDemo,
        "Checkout with the api under the pointer, high-contrast theme",
    ),
    s(
        "curation-menu-worker-dark",
        G::Flows,
        S::Curation,
        "The worker selected, the Details menu open: Rename, Add a note, Hide",
    ),
    s(
        "curation-renamed-worker-dark",
        G::Flows,
        S::Curation,
        "The worker renamed \"email worker\": its card and Details carry the new name",
    ),
    s(
        "curation-note-sendgrid-dark",
        G::Flows,
        S::Curation,
        "A note added to SendGrid: the first of the notes at the end of its Details",
    ),
    s(
        "curation-hide-s3-moment-dark",
        G::Flows,
        S::Curation,
        "Amazon S3 hidden, a moment of the transition: it fades out as the others close the gap",
    ),
    s(
        "curation-hidden-s3-dark",
        G::Flows,
        S::Curation,
        "Amazon S3 hidden, at rest: it left the diagram",
    ),
    s(
        "curation-outline-hidden-dark",
        G::Flows,
        S::Curation,
        "The outline opened by Ctrl+J's action (it starts closed since D3), its Hidden section \
         open with Amazon S3 and Show again (the outline filtered to S3 to bring the section, \
         its last, on screen)",
    ),
    // The commit graph.
    zoomed(
        s(
            "history-top-dark",
            G::History,
            S::History,
            "The top of the list, the working changes picked",
        ),
        100,
    ),
    zoomed(
        s(
            "history-zoom-050-dark",
            G::History,
            S::History,
            "The lowest rows",
        ),
        50,
    ),
    zoomed(
        s(
            "history-zoom-200-dark",
            G::History,
            S::History,
            "Twice as large",
        ),
        200,
    ),
    zoomed(
        s(
            "history-top-light",
            G::History,
            S::History,
            "The light theme",
        ),
        100,
    ),
    zoomed(
        s(
            "history-top-hc",
            G::History,
            S::History,
            "The high-contrast theme",
        ),
        100,
    ),
    zoomed(
        s(
            "history-bottom-hidden-dark",
            G::History,
            S::History,
            "The bottom pane hidden",
        ),
        100,
    ),
    zoomed(
        s(
            "history-alone-dark",
            G::History,
            S::History,
            "All panels hidden",
        ),
        100,
    ),
    zoomed(
        s(
            "history-focus-head-dark",
            G::History,
            S::History,
            "Focus HEAD",
        ),
        100,
    ),
    zoomed(
        s(
            "history-search-dark",
            G::History,
            S::History,
            "A search with a few matches",
        ),
        100,
    ),
    zoomed(
        s(
            "history-crowded-head-dark",
            G::History,
            S::History,
            "HEAD's newest commit with a tag, origin, another branch and two stashes",
        ),
        100,
    ),
    zoomed(
        s(
            "history-more-names-dark",
            G::History,
            S::History,
            "The pointer on the count of the names that have no room",
        ),
        100,
    ),
    zoomed(
        s(
            "history-picked-dark",
            G::History,
            S::HistoryPlaces,
            "A picked commit further down, with its details",
        ),
        100,
    ),
    zoomed(
        s(
            "history-picked-light",
            G::History,
            S::HistoryPlaces,
            "A picked commit in the light theme",
        ),
        100,
    ),
    zoomed(
        s(
            "history-middle-dark",
            G::History,
            S::HistoryPlaces,
            "The middle: days, and marks over the lanes that come from above",
        ),
        100,
    ),
    zoomed(
        s(
            "history-end-dark",
            G::History,
            S::HistoryPlaces,
            "The end, with the row that loads older commits",
        ),
        100,
    ),
    zoomed(
        s(
            "history-before-pointing-dark",
            G::History,
            S::HistoryPointer,
            "The pointer somewhere else",
        ),
        100,
    ),
    zoomed(
        s(
            "history-lineage-dark",
            G::History,
            S::HistoryPointer,
            "The pointer on HEAD's newest star: its lineage and its card",
        ),
        100,
    ),
    zoomed(
        s(
            "history-line-name-dark",
            G::History,
            S::HistoryPointer,
            "The pointer on a line between two stars",
        ),
        100,
    ),
    zoomed(
        s(
            "history-drag-dark",
            G::History,
            S::HistoryPointer,
            "The pill of a branch dragged over another",
        ),
        100,
    ),
    zoomed(
        s(
            "history-pane-700-dark",
            G::History,
            S::HistoryPanes,
            "A pane 700 points wide",
        ),
        100,
    ),
    zoomed(
        s(
            "history-pane-520-dark",
            G::History,
            S::HistoryPanes,
            "A pane 520 points wide",
        ),
        100,
    ),
    zoomed(
        s(
            "history-pane-360-dark",
            G::History,
            S::HistoryPanes,
            "A pane 360 points wide, the narrowest",
        ),
        100,
    ),
    zoomed(
        s(
            "history-hidden-branch-dark",
            G::History,
            S::HistoryOthers,
            "develop hidden: the branches that started on it fade out",
        ),
        100,
    ),
    zoomed(
        s(
            "history-detached-dark",
            G::History,
            S::HistoryOthers,
            "A detached HEAD",
        ),
        100,
    ),
    zoomed(
        s(
            "history-fifty-branches-dark",
            G::History,
            S::HistoryOthers,
            "Fifty branches open at once",
        ),
        100,
    ),
    zoomed(
        s(
            "history-fifty-down-dark",
            G::History,
            S::HistoryOthers,
            "Fifty branches further down: arrows lead to the stars out of view",
        ),
        100,
    ),
    zoomed(
        s(
            "history-fifty-picked-dark",
            G::History,
            S::HistoryOthers,
            "Its rightmost branch picked: the lines have moved to it",
        ),
        100,
    ),
    zoomed(
        s(
            "history-one-commit-dark",
            G::History,
            S::HistoryOthers,
            "A repository with a single commit",
        ),
        100,
    ),
    // The panels around the graph.
    s(
        "panels-open-dark",
        G::Panels,
        S::Panels,
        "The three panels at their automatic sizes",
    ),
    s(
        "panels-divider-dark",
        G::Panels,
        S::Panels,
        "The pointer on the left panel's divider",
    ),
    s("panels-open-light", G::Panels, S::Panels, "The light theme"),
    s(
        "panels-open-hc",
        G::Panels,
        S::Panels,
        "The high-contrast theme",
    ),
    s(
        "panels-left-hidden-dark",
        G::Panels,
        S::Panels,
        "The left panel hidden",
    ),
    s(
        "panels-right-hidden-dark",
        G::Panels,
        S::Panels,
        "The right panel hidden",
    ),
    s(
        "panels-bottom-hidden-dark",
        G::Panels,
        S::Panels,
        "The bottom pane hidden: the graph has the whole column",
    ),
    s(
        "panels-graph-only-dark",
        G::Panels,
        S::Panels,
        "All three hidden",
    ),
    s(
        "panels-wide-right-dark",
        G::Panels,
        S::Panels,
        "The right panel as wide as it goes",
    ),
    s(
        "panels-short-bottom-dark",
        G::Panels,
        S::Panels,
        "The bottom pane as low as it goes",
    ),
    s(
        "panels-smallest-dark",
        G::Panels,
        S::Panels,
        "Every panel as small as it goes",
    ),
    s(
        "panels-smallest-commit-dark",
        G::Panels,
        S::Panels,
        "The same with a commit's details",
    ),
    s("panels-merge-dark", G::Panels, S::Panels, "The merge tool"),
    s(
        "panels-architecture-dark",
        G::Panels,
        S::Panels,
        "Architecture with its outline open and the same widths",
    ),
    s(
        "panels-architecture-smallest-dark",
        G::Panels,
        S::Panels,
        "Its outline and details as small as they go",
    ),
    s(
        "panels-1280-dark",
        G::Panels,
        S::Panels1280,
        "A window 1280 points wide: the toolbar keeps its words",
    ),
    s(
        "panels-1240-dark",
        G::Panels,
        S::Panels1240,
        "A window 1240 points wide",
    ),
    s(
        "panels-1100-dark",
        G::Panels,
        S::Panels1100,
        "A window 1100 points wide",
    ),
    s(
        "panels-960-dark",
        G::Panels,
        S::Panels960,
        "A window 960 points wide",
    ),
    s(
        "panels-960-narrow-dark",
        G::Panels,
        S::Panels960,
        "The graph as narrow as it goes, 360 points",
    ),
    s(
        "panels-960-narrow-merge-dark",
        G::Panels,
        S::Panels960,
        "The merge tool as narrow as it goes",
    ),
    s(
        "panels-960-architecture-dark",
        G::Panels,
        S::Panels960,
        "Architecture's canvas as narrow as it goes",
    ),
    // The worktrees of a repository.
    s(
        "worktrees-one-folder-dark",
        G::Worktrees,
        S::WorktreesOne,
        "Only the main folder: the section is one line above the branches",
    ),
    s(
        "worktrees-one-folder-open-dark",
        G::Worktrees,
        S::WorktreesOne,
        "The same, opened: what worktrees are for, and the link that makes one",
    ),
    s(
        "worktrees-section-dark",
        G::Worktrees,
        S::Worktrees,
        "Five worktrees: this one, one with changes, a locked one on a commit, a missing one and a clean one",
    ),
    s(
        "worktrees-section-light",
        G::Worktrees,
        S::Worktrees,
        "The same, light",
    ),
    s(
        "worktrees-section-hc",
        G::Worktrees,
        S::Worktrees,
        "The same, high contrast",
    ),
    s(
        "worktrees-tooltip-dark",
        G::Worktrees,
        S::Worktrees,
        "The pointer on the locked one: its folder and its state in words",
    ),
    s(
        "worktrees-graph-dark",
        G::Worktrees,
        S::Worktrees,
        "The graph: the pills of branches that other worktrees have carry the icon; the pointer on one",
    ),
    s(
        "worktrees-graph-menu-dark",
        G::Worktrees,
        S::Worktrees,
        "The menu of such a branch at its pill",
    ),
    s(
        "worktrees-menu-dark",
        G::Worktrees,
        S::Worktrees,
        "The menu of the one with changes",
    ),
    s(
        "worktrees-menu-light",
        G::Worktrees,
        S::Worktrees,
        "The same, light",
    ),
    s(
        "worktrees-menu-main-dark",
        G::Worktrees,
        S::Worktrees,
        "The menu of the folder this tab shows: what is off",
    ),
    s(
        "worktrees-menu-missing-dark",
        G::Worktrees,
        S::Worktrees,
        "The menu of the missing one, with Clean up",
    ),
    s(
        "worktrees-branch-menu-dark",
        G::Worktrees,
        S::Worktrees,
        "The menu of a branch that another worktree has: Open its worktree, and what is off",
    ),
    s(
        "worktrees-branch-row-menu-dark",
        G::Worktrees,
        S::Worktrees,
        "The menu of a branch in the left panel",
    ),
    s(
        "worktrees-new-branch-dark",
        G::Worktrees,
        S::Worktrees,
        "New worktree with a new branch, the folder filled in",
    ),
    s(
        "worktrees-new-branch-light",
        G::Worktrees,
        S::Worktrees,
        "The same, light",
    ),
    s(
        "worktrees-new-branch-hc",
        G::Worktrees,
        S::Worktrees,
        "The same, high contrast",
    ),
    s(
        "worktrees-existing-dark",
        G::Worktrees,
        S::Worktrees,
        "New worktree with an existing branch: the ones in use say where",
    ),
    s(
        "worktrees-existing-light",
        G::Worktrees,
        S::Worktrees,
        "The same, light",
    ),
    s(
        "worktrees-error-dark",
        G::Worktrees,
        S::Worktrees,
        "New worktree with an error at the name and at the folder",
    ),
    s(
        "worktrees-working-dark",
        G::Worktrees,
        S::Worktrees,
        "New worktree while it is being made",
    ),
    s(
        "worktrees-refused-dark",
        G::Worktrees,
        S::Worktrees,
        "New worktree when git refuses: its own words above the buttons",
    ),
    s(
        "worktrees-inside-dark",
        G::Worktrees,
        S::Worktrees,
        "New worktree in a folder inside the repository: the reason at the folder",
    ),
    s(
        "worktrees-remove-clean-dark",
        G::Worktrees,
        S::Worktrees,
        "The question before a clean one is removed",
    ),
    s(
        "worktrees-remove-changes-dark",
        G::Worktrees,
        S::Worktrees,
        "The question when changes, commits and local settings are lost",
    ),
    s(
        "worktrees-remove-changes-light",
        G::Worktrees,
        S::Worktrees,
        "The same, light",
    ),
    s(
        "worktrees-remove-changes-hc",
        G::Worktrees,
        S::Worktrees,
        "The same, high contrast",
    ),
    s(
        "worktrees-remove-again-dark",
        G::Worktrees,
        S::Worktrees,
        "Asked again: the folder changed while the question was open",
    ),
    s(
        "worktrees-remove-unreadable-dark",
        G::Worktrees,
        S::Worktrees,
        "A folder that can't be read is not removed",
    ),
    s(
        "worktrees-clean-up-dark",
        G::Worktrees,
        S::Worktrees,
        "The question before the missing one is cleaned up",
    ),
    s(
        "worktrees-clean-up-commits-dark",
        G::Worktrees,
        S::Worktrees,
        "The same when it holds commits that no branch has: they can be kept on one",
    ),
    s(
        "worktrees-palette-dark",
        G::Worktrees,
        S::Worktrees,
        "The command palette's worktrees",
    ),
    s(
        "worktrees-tab-dark",
        G::Worktrees,
        S::Worktrees,
        "The tab of a linked worktree, with its small icon",
    ),
    s(
        "worktrees-tab-tooltip-dark",
        G::Worktrees,
        S::Worktrees,
        "The pointer on it: which repository it is a worktree of",
    ),
    toast(s(
        "worktrees-held-dark",
        G::Worktrees,
        S::Worktrees,
        "Checking out a branch that another worktree has: the message and its button",
    )),
    s(
        "worktrees-existing-many-dark",
        G::Worktrees,
        S::WorktreesMany,
        "New worktree with thirty-two branches to choose from: the list's scrollbar",
    ),
    toast(s(
        "worktrees-many-branches-dark",
        G::Worktrees,
        S::WorktreesMany,
        "A worktree just made in a repository with thirty-two branches: its row is in view",
    )),
    s(
        "worktrees-narrow-dark",
        G::Worktrees,
        S::WorktreesNarrow,
        "The section in the smallest left panel: names are cut, marks stay",
    ),
    s(
        "worktrees-demo-dark",
        G::Worktrees,
        S::WorktreesDemo,
        "The demo repository's worktrees",
    ),
    s(
        "worktrees-removed-dark",
        G::Worktrees,
        S::WorktreesRemoved,
        "Another program removed the worktree of the tab in front: said once, with a way out",
    ),
    s(
        "worktrees-removed-light",
        G::Worktrees,
        S::WorktreesRemoved,
        "The same, light",
    ),
    s(
        "worktrees-removed-message-dark",
        G::Worktrees,
        S::WorktreesRemoved,
        "The same with a commit message typed: it stays until it is copied",
    ),
];

/// The state named `name`.
pub(crate) fn state(name: &str) -> Option<&'static State> {
    STATES.iter().find(|s| s.name == name)
}
