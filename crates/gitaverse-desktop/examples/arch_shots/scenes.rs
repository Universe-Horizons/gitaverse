//! The scenes: each opens one window, sets its states through the store's actions and takes
//! them in the order of the table. Every state is reached at rest (every glide, transition,
//! pulse and fade ended on the fake clock) unless it is a moment of an animation.

#[path = "worktrees.rs"]
mod worktrees;

use std::rc::Rc;

use gitaverse_ui_model::architecture::{
    ArchDocument, ArchMenu, Diagram, ElementId, FLOW_REST_MS, LegendKey, Since, Status,
    StatusFilter, Tone, evidence_of,
};
use gitaverse_ui_model::panels::Panel;
use gitaverse_ui_model::store::snapshot_of;
use gitaverse_ui_model::test_support::FakeBridge;
use gitaverse_ui_model::{BottomPane, RebaseState, ThemeKind};
use gitaverse_ui_theme::widgets::TOOLTIP_DELAY;

use crate::driver::{Driver, Open, card_selector, part_in, titles};
use crate::fixtures::{self, ExportCase};
use crate::garden;
use crate::measure;
use crate::run::{Mode, Run};
use crate::table::Scene;

/// The two other themes and the words their pictures' names carry.
const THEMES: [(ThemeKind, &str); 2] =
    [(ThemeKind::Light, "light"), (ThemeKind::HighContrast, "hc")];

/// Runs `scene` with the driver `D`.
pub(crate) fn run<D: Driver>(run: &Rc<Run>, scene: Scene) {
    match scene {
        Scene::Diagrams => diagrams::<D>(run),
        Scene::Pointing => pointing::<D>(run),
        Scene::Dots => dots::<D>(run),
        Scene::Reduced => reduced::<D>(run),
        Scene::Since => since::<D>(run),
        Scene::SinceZoom => since_zoom::<D>(run),
        Scene::Transition => transition::<D>(run),
        Scene::Open => open::<D>(run),
        Scene::Pointer => pointer::<D>(run),
        Scene::Folder => folder::<D>(run),
        Scene::Export => export::<D>(run),
        Scene::Large => large::<D>(run),
        Scene::Model => model::<D>(run, false),
        Scene::ModelLarge => model::<D>(run, true),
        Scene::Decisions => decisions::<D>(run),
        Scene::DecisionsLarge => decisions_large::<D>(run),
        Scene::DecisionsPolyglot => decisions_polyglot::<D>(run),
        Scene::FlowsPolyglot => flows_polyglot::<D>(run),
        Scene::FlowsDemo => flows_demo::<D>(run),
        Scene::Curation => curation::<D>(run),
        Scene::History => history::<D>(run),
        Scene::HistoryPlaces => history_places::<D>(run),
        Scene::HistoryPointer => history_pointer::<D>(run),
        Scene::HistoryPanes => history_panes::<D>(run),
        Scene::HistoryOthers => history_others::<D>(run),
        Scene::Panels => panels::<D>(run),
        Scene::Panels1280 => drop(panels_window::<D>(run, scene, "panels-1280-dark")),
        Scene::Panels1240 => drop(panels_window::<D>(run, scene, "panels-1240-dark")),
        Scene::Panels1100 => drop(panels_window::<D>(run, scene, "panels-1100-dark")),
        Scene::Panels960 => panels_narrow::<D>(run),
        Scene::WorktreesOne => worktrees::one::<D>(run),
        Scene::Worktrees => worktrees::five::<D>(run),
        Scene::WorktreesMany => worktrees::many::<D>(run),
        Scene::WorktreesNarrow => worktrees::narrow::<D>(run),
        Scene::WorktreesDemo => worktrees::demo::<D>(run),
        Scene::WorktreesRemoved => worktrees::removed::<D>(run),
    }
}

/// A window of `scene`'s size over the demo repository, nothing shown yet.
fn window<D: Driver>(run: &Rc<Run>, scene: Scene) -> D {
    D::open(
        run,
        Open {
            size: run.cfg.window(scene),
            bridge: None,
        },
    )
}

/// The demo's Architecture as the toolbar button shows it, with the legend open.
fn demo<D: Driver>(run: &Rc<Run>, scene: Scene) -> D {
    let mut d = window::<D>(run, scene);
    d.show_architecture();
    d
}

/// The demo's Architecture with Since at Nothing.
fn demo_nothing<D: Driver>(run: &Rc<Run>, scene: Scene) -> D {
    let mut d = demo::<D>(run, scene);
    d.since(Since::Nothing);
    d
}

/// Containers with the api hovered, the worker selected, then the api selected with the legend's
/// `External API or SaaS` pointed at; `tag` ends each name. Leaves nothing hovered or selected.
fn pointing_set<D: Driver>(d: &mut D, tag: &str) {
    d.hover(Some("api"));
    d.shot(&format!("hover-api-{tag}"));
    d.hover(None);
    d.select(Some("worker"));
    d.shot(&format!("select-worker-{tag}"));
    d.select(Some("api"));
    d.store()
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::External)));
    d.rest();
    d.shot(&format!("legend-external-api-selected-{tag}"));
    d.store().set_arch_legend_hover(None);
    d.select(None);
}

fn diagrams<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_nothing::<D>(run, Scene::Diagrams);
    d.diagram(Diagram::Overview);
    d.shot("overview-dark");
    for (diagram, name) in [
        (Diagram::Context, "context-dark"),
        (Diagram::Containers, "containers-dark"),
        (Diagram::Components, "components-dark"),
        (Diagram::Data, "data-dark"),
        (Diagram::Flows, "flows-dark"),
        (Diagram::Pipelines, "cicd-dark"),
    ] {
        d.diagram(diagram);
        d.shot(name);
    }
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.diagram(Diagram::Containers);
        d.shot(&format!("containers-{tag}"));
        d.diagram(Diagram::Overview);
        d.shot(&format!("overview-{tag}"));
        d.diagram(Diagram::Containers);
        pointing_set(&mut d, tag);
    }
}

fn pointing<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_nothing::<D>(run, Scene::Pointing);
    d.diagram(Diagram::Containers);
    d.hover(Some("api"));
    d.shot("hover-api-dark");
    d.hover(None);
    // The worker selected, then its first evidence row open.
    d.select(Some("worker"));
    d.shot("select-worker-dark");
    d.shot("select-worker-evidence-dark");
    // A config name selected, its evidence row open on the env file (names only).
    d.store()
        .select_arch_element(Some(ElementId::config_key("STRIPE_SECRET_KEY")));
    d.rest();
    d.shot("select-config-evidence-dark");
    // The api selected and the legend's External API or SaaS pointed at; then Database.
    d.select(Some("api"));
    d.store()
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::External)));
    d.rest();
    d.shot("legend-external-api-selected-dark");
    d.store()
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::Database)));
    d.rest();
    d.shot("legend-database-api-selected-dark");
    d.store().set_arch_legend_hover(None);
    d.select(None);
    d.store().set_arch_filter("api");
    d.rest();
    d.shot("outline-filter-api-dark");
    d.store().set_arch_filter("SECRET");
    d.rest();
    d.shot("outline-filter-secret-dark");
    d.store().set_arch_filter("");
    d.rest();
    // Zooms the harness sets: last in the window, which never fits again.
    d.store().set_arch_zoom(0.5);
    d.rest();
    d.shot("zoom-50-dark");
    d.store().set_arch_zoom(0.35);
    d.rest();
    d.shot("zoom-35-dark");
    d.store().reset_arch_zoom();
    d.rest();
    d.store().set_arch_labels_always(true);
    d.rest();
    d.shot("labels-on-dark");
}

fn dots<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_nothing::<D>(run, Scene::Dots);
    d.diagram(Diagram::Containers);
    d.store().wake_arch_flow();
    d.step(1_000);
    d.shot("dots-a-dark");
    d.step(1_000);
    d.shot("dots-b-dark");
    d.step(u64::from(FLOW_REST_MS) + 5_000);
    d.shot("dots-rest-dark");
    // With the api under the pointer the dots run its links in the colours of the parts they
    // leave.
    let api = d.part("api");
    d.store().set_arch_hover(Some(api));
    d.step(1_000);
    d.shot("dots-hover-api-dark");
    d.store().set_arch_hover(None);
    d.store().wake_arch_flow();
    d.store().set_arch_motion(false);
    d.step(1_000);
    d.shot("motion-off-dark");
}

fn reduced<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_nothing::<D>(run, Scene::Reduced);
    d.diagram(Diagram::Containers);
    d.with_view(|v, cx| v.apply_reduce_motion(Some(true), cx));
    d.store().wake_arch_flow();
    d.step(1_000);
    d.shot("reduced-motion-dark");
}

/// The new worker selected, the api selected with the legend's NEW pointed at, and the api
/// hovered; `tag` ends each name. Leaves nothing hovered or selected.
fn since_pointing_set<D: Driver>(d: &mut D, tag: &str) {
    d.select(Some("worker"));
    d.shot(&format!("since-select-new-worker-{tag}"));
    d.select(Some("api"));
    d.store()
        .set_arch_legend_hover(Some(LegendKey::Status(Status::New)));
    d.rest();
    d.shot(&format!("since-legend-new-api-selected-{tag}"));
    d.store().set_arch_legend_hover(None);
    d.select(None);
    d.hover(Some("api"));
    d.shot(&format!("since-hover-api-{tag}"));
    d.hover(None);
}

fn since<D: Driver>(run: &Rc<Run>) {
    let mut d = demo::<D>(run, Scene::Since);
    d.diagram(Diagram::Overview);
    d.shot("since-overview-dark");
    d.diagram(Diagram::Containers);
    d.shot("since-containers-dark");
    d.diagram(Diagram::Context);
    d.shot("since-context-dark");
    d.diagram(Diagram::Components);
    d.shot("since-components-dark");
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.diagram(Diagram::Containers);
        d.shot(&format!("since-containers-{tag}"));
        d.diagram(Diagram::Overview);
        d.shot(&format!("since-overview-{tag}"));
        d.diagram(Diagram::Containers);
        since_pointing_set(&mut d, tag);
    }
    d.theme(ThemeKind::Dark);
    d.diagram(Diagram::Containers);
    d.store().open_arch_menu(ArchMenu::Since);
    d.rest();
    d.shot("since-menu-dark");
    d.store().close_arch_menu();
    d.rest();
    // A new, a changed, a removed and a new uncommitted part selected.
    for (title, name) in [
        ("worker", "since-select-new-worker-dark"),
        ("Redis", "since-select-changed-redis-dark"),
        ("Mailgun", "since-select-removed-mailgun-dark"),
        ("RabbitMQ", "since-select-new-uncommitted-rabbitmq-dark"),
    ] {
        assert!(
            titles(&d.st()).iter().any(|t| t == title),
            "no part {title} in {:?}",
            titles(&d.st())
        );
        d.select(Some(title));
        d.shot(name);
        if title == "Mailgun" {
            // Its evidence row open on the baseline's file.
            d.shot("since-select-removed-mailgun-evidence-dark");
        }
    }
    d.select(Some("api"));
    d.store()
        .set_arch_legend_hover(Some(LegendKey::Status(Status::New)));
    d.rest();
    d.shot("since-legend-new-api-selected-dark");
    d.store().set_arch_legend_hover(None);
    d.rest();
    // The outline's New chip while the api is selected, then Removed with nothing selected.
    d.store().set_arch_status_filter(StatusFilter::New);
    d.rest();
    d.shot("since-filter-new-api-selected-dark");
    d.store().select_arch_element(None);
    d.store().set_arch_status_filter(StatusFilter::Removed);
    d.rest();
    d.shot("since-filter-removed-dark");
    d.store().set_arch_status_filter(StatusFilter::All);
    d.rest();
    d.hover(Some("api"));
    d.shot("since-hover-api-dark");
    d.hover(None);
    d.store().set_arch_show_removed(false);
    d.rest();
    d.shot("since-show-removed-off-dark");
    d.store().set_arch_show_removed(true);
    d.rest();
    // Other baselines of the demo's menu; 90 days raises a toast, so it is the last.
    for (since, name) in [
        (Since::LastCommit, "since-last-commit-containers-dark"),
        (Since::DaysAgo(7), "since-7-days-containers-dark"),
        (
            Since::DaysAgo(90),
            "since-90-days-unavailable-containers-dark",
        ),
    ] {
        d.since(since);
        d.shot(name);
    }
}

fn since_zoom<D: Driver>(run: &Rc<Run>) {
    let mut d = demo::<D>(run, Scene::SinceZoom);
    d.diagram(Diagram::Containers);
    d.store().set_arch_zoom(1.0);
    d.rest();
    d.shot("since-zoom-100-dark");
    d.store().set_arch_labels_always(true);
    d.rest();
    d.shot("since-labels-on-dark");
    d.store().set_arch_labels_always(false);
    d.rest();
    d.store().set_arch_zoom(0.5);
    d.rest();
    d.shot("since-zoom-50-dark");
    d.store().set_arch_zoom(0.35);
    d.rest();
    d.shot("since-zoom-35-dark");
}

fn transition<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_nothing::<D>(run, Scene::Transition);
    d.diagram(Diagram::Containers);
    d.store().set_arch_since(Since::DaysAgo(30));
    d.settle();
    d.shot("transition-000");
    let mut at = 0;
    for t in [60_u64, 150, 300, 440, 900] {
        d.step(t - at);
        at = t;
        d.shot(&format!("transition-{t:03}"));
    }
    d.rest();
    // The same change with the Motion chip off.
    d.since(Since::Nothing);
    d.store().set_arch_motion(false);
    d.rest();
    d.store().set_arch_since(Since::DaysAgo(30));
    d.settle();
    d.shot("transition-motion-off-000");
}

fn open<D: Driver>(run: &Rc<Run>) {
    let mut d = window::<D>(run, Scene::Open);
    d.store().show_architecture();
    // The outline open in the same moment, as these moments were taken before the owner's
    // decision D3 (Architecture now opens with it closed).
    d.store().toggle_arch_outline();
    if !d.st().active_architecture().is_some_and(|v| v.legend_open) {
        d.store().toggle_arch_legend();
    }
    d.store().set_arch_diagram(Diagram::Containers);
    d.settle();
    d.shot("open-000");
    let mut at = 0;
    for t in [220_u64, 440] {
        d.step(t - at);
        at = t;
        d.shot(&format!("open-{t:03}"));
    }
}

fn pointer<D: Driver>(run: &Rc<Run>) {
    // Where the api's card is drawn in the same state, read in the measuring context.
    let found = measure::measure(&run.cfg, "containers-dark", |s| {
        vec![card_selector(s, "api")]
    });
    let card = found
        .first()
        .and_then(|(_, b)| *b)
        .unwrap_or_else(|| panic!("the api's card is not drawn in containers-dark"));
    let mut d = demo_nothing::<D>(run, Scene::Pointer);
    d.diagram(Diagram::Containers);
    let x = f32::from(card.origin.x + card.size.width / 2.0);
    let y = f32::from(card.origin.y + card.size.height / 2.0);
    // Onto the card: the hover path and the tooltip's timer start there.
    d.move_to(x, y);
    let api = d.part("api");
    assert_eq!(
        d.st().active_architecture().and_then(|v| v.hover.clone()),
        Some(api),
        "the pointer at {x}, {y} is not on the api's card"
    );
    let delay = u64::try_from(TOOLTIP_DELAY.as_millis()).unwrap_or(u64::MAX);
    d.step(delay + 100);
    d.rest();
    d.shot("hover-api-pointer-dark");
}

fn folder<D: Driver>(run: &Rc<Run>) {
    let mut d = window::<D>(run, Scene::Folder);
    fixtures::folder_home(d.store());
    d.rest();
    d.shot("folder-home-dark");
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("folder-home-{tag}"));
    }
}

fn export<D: Driver>(run: &Rc<Run>) {
    let mut d = demo::<D>(run, Scene::Export);
    d.diagram(Diagram::Containers);
    fixtures::show_export(d.store(), ExportCase::OnWithLink);
    d.rest();
    d.shot("export-changes-on-link-dark");
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("export-changes-on-link-{tag}"));
    }
    d.theme(ThemeKind::Dark);
    fixtures::show_export(d.store(), ExportCase::Off);
    d.rest();
    d.shot("export-changes-off-dark");
    fixtures::show_export(d.store(), ExportCase::Disabled);
    d.rest();
    d.shot("export-changes-disabled-dark");
}

fn large<D: Driver>(run: &Rc<Run>) {
    let mut d = demo::<D>(run, Scene::Large);
    d.diagram(Diagram::Overview);
    d.shot("since-overview-dark-1728");
    d.diagram(Diagram::Context);
    d.shot("since-context-dark-1728");
    d.diagram(Diagram::Components);
    d.shot("since-components-dark-1728");
    d.diagram(Diagram::Containers);
    d.shot("since-containers-dark-1728");
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("since-containers-{tag}-1728"));
    }
    d.theme(ThemeKind::Dark);
    d.select(Some("worker"));
    d.shot("since-select-new-worker-dark-1728");
    d.select(None);
    d.hover(Some("api"));
    d.shot("since-hover-api-dark-1728");
    d.hover(None);
    d.since(Since::Nothing);
    d.shot("containers-dark-1728");
    d.hover(Some("api"));
    d.shot("hover-api-dark-1728");
    d.hover(None);
    d.select(Some("api"));
    d.store()
        .set_arch_legend_hover(Some(LegendKey::Tone(Tone::External)));
    d.rest();
    d.shot("legend-external-api-selected-dark-1728");
}

/// Gives the bridge the lines of `part`'s first evidence, read from the `--root` tree as the core
/// reads them, for the row a selection of `part` opens by itself.
fn give_first_lines(run: &Run, bridge: &FakeBridge, document: &ArchDocument, part: &ElementId) {
    let first = evidence_of(&document.model, part)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{part:?} has no evidence"));
    bridge.lock().architecture.excerpt_result = Ok(fixtures::excerpt_of(
        &run.cfg.root,
        &first.path,
        first.lines.map_or((1, 1), |l| (l.start, l.lines)),
    ));
}

fn model<D: Driver>(run: &Rc<Run>, large: bool) {
    let document = run
        .cfg
        .model
        .clone()
        .unwrap_or_else(|| panic!("the gitaverse pictures need --model"));
    let bridge = fixtures::model_bridge(&document);
    let scene = if large {
        Scene::ModelLarge
    } else {
        Scene::Model
    };
    let mut d = D::open(
        run,
        Open {
            size: run.cfg.window(scene),
            bridge: Some(std::sync::Arc::clone(&bridge)),
        },
    );
    d.show_architecture();
    d.since(Since::Nothing);
    if large {
        d.diagram(Diagram::Components);
        d.shot("gitaverse-components-dark-1728");
        return;
    }
    d.diagram(Diagram::Overview);
    d.shot("gitaverse-overview-dark");
    for (diagram, name) in [
        (Diagram::Context, "gitaverse-context-dark"),
        (Diagram::Containers, "gitaverse-containers-dark"),
        (Diagram::Components, "gitaverse-components-dark"),
        (Diagram::Pipelines, "gitaverse-cicd-dark"),
    ] {
        d.diagram(diagram);
        d.shot(name);
    }
    // The two selections below are of Gitaverse's own parts: a model of another repository may
    // have no component or no part named "gitaverse", and then the state is skipped, said on the
    // terminal. Neither is set up when the run does not take its state.
    //
    // In Components, the first card of the first band selected: its card leaves out the prefix
    // the crates share, Details gives its full name.
    if wanted(run, COMPONENT) {
        d.diagram(Diagram::Components);
        let first = d
            .store()
            .state()
            .active_architecture()
            .and_then(|v| v.layout.as_deref())
            .and_then(|l| {
                let i = l.lanes.first()?.nodes.first()?;
                l.nodes.get(*i)?.id.clone()
            });
        match first {
            Some(first) => {
                give_first_lines(run, &bridge, &document, &first);
                d.store().select_arch_element(Some(first));
                d.rest();
                d.shot(COMPONENT);
                d.store().select_arch_element(None);
                d.rest();
            }
            None => skipped(COMPONENT, "Components draws no part"),
        }
    }
    // The desktop selected, its first evidence row open on the cited lines, read from the source
    // tree as the core reads them.
    if wanted(run, DESKTOP) {
        d.diagram(Diagram::Containers);
        match part_in(&d.st(), "gitaverse") {
            Some(desktop) => {
                give_first_lines(run, &bridge, &document, &desktop);
                d.store().select_arch_element(Some(desktop));
                d.rest();
                d.shot(DESKTOP);
            }
            None => skipped(DESKTOP, "Containers has no part named gitaverse"),
        }
    }
}

/// The state of Gitaverse's first component selected.
const COMPONENT: &str = "gitaverse-select-component-dark";

/// The state of Gitaverse's desktop selected, its first evidence row open.
const DESKTOP: &str = "gitaverse-select-desktop-evidence-dark";

/// Whether `run` takes the state `name`: writes its picture, or measures in it.
fn wanted(run: &Run, name: &str) -> bool {
    let state = Run::state(name);
    match &run.mode {
        Mode::Capture(_) => run.cfg.wants(state),
        Mode::Measure(target) => target.borrow().states.contains(&state.name),
    }
}

/// Says on the terminal that the state `name` was skipped: what the model cannot draw.
fn skipped(name: &str, why: &str) {
    println!("skipped {name}: {why} in this model");
}

// ------------------------------------------------------------------ the owner's decisions

/// The middle of `b`, in window points.
fn centre(b: gpui::Bounds<gpui::Pixels>) -> (f32, f32) {
    (
        f32::from(b.origin.x + b.size.width / 2.0),
        f32::from(b.origin.y + b.size.height / 2.0),
    )
}

/// The demo's Architecture as it opens: the outline closed, the legend open.
fn demo_as_it_opens<D: Driver>(run: &Rc<Run>, scene: Scene) -> D {
    let mut d = window::<D>(run, scene);
    d.show_architecture_as_it_opens();
    d
}

/// The owner's decisions of 2026-12-17 on the demo, each reached through the store's actions.
fn decisions<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_as_it_opens::<D>(run, Scene::Decisions);
    // D3: Containers as Architecture opens, the outline closed, at the view's own fit.
    d.diagram(Diagram::Containers);
    assert!(
        d.st()
            .active_architecture()
            .is_some_and(|v| !v.outline_open && !v.hint_dismissed),
        "Architecture opens with the outline closed and the hint shown"
    );
    let fit = d.st().active_architecture().map_or(0.0, |v| v.zoom);
    println!("decisions: Containers opens at {:.0} %", fit * 100.0);
    d.shot("decisions-d3-outline-closed-dark");
    // Where the Since button is, the outline closed (read right after the state it names).
    let since = d.bounds_of("decisions-d3-outline-closed-dark", "button-arch-since");
    // D8 4: the pane head with the outline open: the sentence does not fit whole.
    d.outline(true);
    d.shot("decisions-d8-live-1440-dark");
    // D3: the outline opened by Ctrl+J's action.
    d.shot("decisions-d3-outline-open-dark");
    d.outline(false);
    // D6: the pointer on the Since button, past the tooltip's delay; then off it.
    if let Some(button) = since {
        let (x, y) = centre(button);
        d.move_to(x, y);
        let delay = u64::try_from(TOOLTIP_DELAY.as_millis()).unwrap_or(u64::MAX);
        d.step(delay + 100);
        d.rest();
    }
    d.shot("decisions-d6-since-tooltip-dark");
    d.move_to(4.0, 4.0);
    d.rest();
    // D8 3: the canvas's hint, then a press on the canvas.
    d.shot("decisions-d8-hint-dark");
    let canvas = d.bounds_of("decisions-d8-hint-dark", "arch-canvas");
    if let Some(c) = canvas {
        // Near the top left corner, where the fitted picture leaves the canvas empty.
        d.press(f32::from(c.origin.x) + 3.0, f32::from(c.origin.y) + 3.0);
    }
    d.shot("decisions-d8-hint-pressed-dark");
    // D8 1 and 2: the removed Mailgun selected, at the fitted zoom.
    d.select(Some("Mailgun"));
    d.shot("decisions-d8-removed-by-mailgun-dark");
    d.select(None);
    // D7 C: the smallest zoom (last: the view is the user's from then on).
    d.store().set_arch_zoom(gitaverse_ui_model::ARCH_ZOOM_MIN);
    d.rest();
    d.shot("decisions-d7-zoom-min-dark");
}

/// The pane head at 1728 x 1117, the outline closed: the sentence drawn whole (D8 4).
fn decisions_large<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_as_it_opens::<D>(run, Scene::DecisionsLarge);
    d.diagram(Diagram::Containers);
    d.shot("decisions-d8-live-1728-dark");
}

/// The polyglot shop v3 against v1 (D5): a fake bridge serves v3's model as the discovery and
/// as HEAD's, and v1's as the commit of 30 days ago.
fn decisions_polyglot<D: Driver>(run: &Rc<Run>) {
    let bridge = fixtures::polyglot_bridge();
    let mut d = D::open(
        run,
        Open {
            size: run.cfg.window(Scene::DecisionsPolyglot),
            bridge: Some(bridge),
        },
    );
    d.show_architecture_as_it_opens();
    d.diagram(Diagram::Containers);
    assert_eq!(
        d.st().active_architecture().map(|v| v.since.clone()),
        Some(Since::DaysAgo(30)),
        "the baseline of 30 days ago is v1"
    );
    d.select(Some("api"));
    d.shot("decisions-d5-config-added-dark");
}

// ------------------------------------------------------------------ wave 5: flows and curation

/// The participant titled `title` of the sequence the Flows tab draws.
fn participant<D: Driver>(d: &D, title: &str) -> ElementId {
    d.st()
        .active_architecture()
        .and_then(|v| v.flows.layout.as_deref())
        .and_then(|l| l.participants.iter().find(|p| p.title == title))
        .map_or_else(
            || panic!("no participant {title} in the sequence"),
            |p| p.id.clone(),
        )
}

/// The polyglot shop v3 on a fake bridge: the Flows tab before a run, the consent dialog for
/// flows with the plan the core would prepare, opened with its exact prompt shown (wrapped),
/// then with the prompt hidden; then the dialog is cancelled and the harness checks that
/// nothing was sent.
fn flows_polyglot<D: Driver>(run: &Rc<Run>) {
    let (bridge, preview) = fixtures::flows_bridge();
    let mut d = D::open(
        run,
        Open {
            size: run.cfg.window(Scene::FlowsPolyglot),
            bridge: Some(std::sync::Arc::clone(&bridge)),
        },
    );
    d.show_architecture_as_it_opens();
    d.since(Since::Nothing);
    d.diagram(Diagram::Flows);
    d.shot("flows-polyglot-before-dark");
    // "Find flows with Claude": the plan is prepared (by the fake bridge) and the dialog asks.
    d.store().find_flows();
    d.settle();
    d.rest();
    assert_eq!(
        d.st().modal,
        Some(gitaverse_ui_model::Modal::FlowsConsent),
        "the first run asks for consent"
    );
    // The dialog opens with the exact prompt, which it asked the bridge for (local); the fake
    // bridge has no prompt of its own, so the text the core would render is put in its place.
    let shown = d
        .st()
        .active_architecture()
        .is_some_and(|v| v.flows.preview.is_some());
    assert!(shown, "the dialog opens with the exact prompt");
    d.store().update(|s| {
        let Some(key) = s.architecture_key() else {
            return false;
        };
        let Some(v) = s.architecture.views.get_mut(&key) else {
            return false;
        };
        v.flows.preview = Some(std::sync::Arc::from(preview.as_str()));
        true
    });
    d.rest();
    d.shot("flows-polyglot-consent-dark");
    // "Hide prompt": the dialog without the prompt, with "Preview exact prompt" to show it again.
    d.store().close_preview();
    d.settle();
    d.rest();
    d.shot("flows-polyglot-prompt-hidden-dark");
    // Escape's action: the dialog closes and nothing is sent.
    d.store().close_all_overlays();
    d.settle();
    d.rest();
    let flows = bridge.lock().architecture.flows.clone();
    assert!(flows.runs.is_empty(), "nothing was sent: {:?}", flows.runs);
    // The stored result looked up as the tab opened, the plan and its prompt: all local.
    assert_eq!(
        flows.calls,
        ["cached", "prepare", "preview"],
        "only local calls: the prompt was loaded once, as the dialog opened"
    );
}

/// The demo's two flows (the demo "finds" them at once; nothing is sent), a participant under
/// the pointer with Motion on, off and with reduced motion, in the three themes.
fn flows_demo<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_as_it_opens::<D>(run, Scene::FlowsDemo);
    d.diagram(Diagram::Flows);
    d.store().find_flows();
    d.settle();
    d.rest();
    let flows = d
        .st()
        .active_architecture()
        .and_then(|v| v.flows.shown().map(|r| r.flows.len()))
        .unwrap_or(0);
    assert_eq!(flows, 2, "the demo finds its two flows");
    // Each flow at rest, then the api under the pointer (the store's action): its messages lit,
    // the others stepped back; the dot runs while the diagram is awake.
    let set = |d: &mut D, tag: &str| {
        d.store().set_arch_hover(None);
        d.store().set_arch_flow(0);
        d.rest();
        d.shot(&format!("flows-checkout-{tag}"));
        d.store().set_arch_flow(1);
        d.rest();
        d.shot(&format!("flows-second-{tag}"));
        d.store().set_arch_flow(0);
        d.rest();
        let api = participant(d, "api");
        d.store().set_arch_hover(Some(api));
        d.store().wake_arch_flow();
        d.step(350);
        d.rest();
        d.shot(&format!("flows-hover-api-{tag}"));
    };
    set(&mut d, "dark");
    // The Motion chip off: lit and stepped back, no dot.
    d.store().set_arch_motion(false);
    d.store().wake_arch_flow();
    d.step(350);
    d.rest();
    d.shot("flows-hover-api-motion-off-dark");
    // Motion on, the system asking for reduced motion: no dot either.
    d.store().set_arch_motion(true);
    d.with_view(|v, cx| v.apply_reduce_motion(Some(true), cx));
    d.store().wake_arch_flow();
    d.step(350);
    d.rest();
    d.shot("flows-hover-api-reduced-dark");
    d.with_view(|v, cx| v.apply_reduce_motion(Some(false), cx));
    d.rest();
    for (kind, tag) in THEMES {
        d.theme(kind);
        set(&mut d, tag);
    }
}

/// Curation on the demo's Containers: the Details menu, a rename, a note, a part hidden (while
/// it leaves, then at rest) and the outline's Hidden section.
fn curation<D: Driver>(run: &Rc<Run>) {
    let mut d = demo_as_it_opens::<D>(run, Scene::Curation);
    d.diagram(Diagram::Containers);
    d.select(Some("worker"));
    d.store().open_arch_menu(ArchMenu::Part);
    d.rest();
    d.shot("curation-menu-worker-dark");
    d.store().close_arch_menu();
    d.rest();
    let worker = d.part("worker");
    d.store().rename_arch_element(&worker, "email worker");
    d.settle();
    d.rest();
    d.shot("curation-renamed-worker-dark");
    // A note on SendGrid, whose Details are short enough to show the notes at their end.
    d.select(Some("SendGrid"));
    let sendgrid = d.part("SendGrid");
    d.store().note_arch_element(
        &sendgrid,
        "Receipts only; marketing email goes through another account.",
    );
    d.settle();
    d.rest();
    d.shot("curation-note-sendgrid-dark");
    d.select(None);
    let s3 = d.part("Amazon S3");
    d.store().hide_arch_element(&s3);
    d.settle();
    d.step(u64::from(gitaverse_ui_model::architecture::GLIDE_MS) / 2);
    d.shot("curation-hide-s3-moment-dark");
    d.rest();
    assert!(
        !titles(&d.st()).iter().any(|t| t == "Amazon S3"),
        "a hidden part leaves the diagram"
    );
    d.shot("curation-hidden-s3-dark");
    // The outline (closed since D3) opened by Ctrl+J's action, its Hidden section opened and
    // the outline filtered to "S3", so that the section, last of the outline, is on screen.
    d.outline(true);
    d.store()
        .toggle_arch_section(gitaverse_ui_model::architecture::HIDDEN_SECTION);
    d.store().set_arch_filter("S3");
    d.rest();
    d.shot("curation-outline-hidden-dark");
}

/// The graph over the invented repository of thirty lanes, at 100 %.
fn garden_window<D: Driver>(run: &Rc<Run>, scene: Scene) -> D {
    let mut d = window::<D>(run, scene);
    garden::show(d.store());
    d.settle();
    d.rest();
    d
}

/// Sets the graph's zoom.
fn set_zoom<D: Driver>(d: &mut D, zoom: f64) {
    d.store().update(|s| {
        s.zoom = zoom;
        true
    });
    d.settle();
    d.rest();
}

/// Picks commit `id` and brings it into view.
fn pick<D: Driver>(d: &mut D, id: &str) {
    d.store().go_to_commit(id);
    d.settle();
    d.rest();
}

fn focus_head<D: Driver>(d: &mut D, on: bool) {
    d.store().update(|s| {
        s.focus_head = on;
        true
    });
}

fn history<D: Driver>(run: &Rc<Run>) {
    let mut d = garden_window::<D>(run, Scene::History);
    d.shot("history-top-dark");
    for (zoom, name) in [
        (0.5, "history-zoom-050-dark"),
        (2.0, "history-zoom-200-dark"),
    ] {
        set_zoom(&mut d, zoom);
        d.shot(name);
    }
    set_zoom(&mut d, 1.0);
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("history-top-{tag}"));
    }
    d.theme(ThemeKind::Dark);
    show_panels(&mut d, &[Panel::Left, Panel::Right]);
    d.shot("history-bottom-hidden-dark");
    show_panels(&mut d, &[]);
    d.shot("history-alone-dark");
    show_panels(&mut d, &PANELS);
    focus_head(&mut d, true);
    d.settle();
    d.rest();
    d.shot("history-focus-head-dark");
    focus_head(&mut d, false);
    d.store().update(|s| {
        "water".clone_into(&mut s.search);
        true
    });
    d.settle();
    d.rest();
    d.shot("history-search-dark");
    d.store().update(|s| {
        s.search.clear();
        true
    });
    garden::crowd_head(d.store());
    d.settle();
    d.rest();
    d.shot("history-crowded-head-dark");
    // HEAD's row, below the working changes and the two stashes.
    let more = d
        .bounds_of("history-crowded-head-dark", "more-names-3")
        .expect("names without room")
        .center();
    d.move_to(f32::from(more.x), f32::from(more.y));
    d.rest();
    d.shot("history-more-names-dark");
}

/// Over the summaries, halfway down the graph's area: a pointer on a name would light its branch.
fn over_the_rows<D: Driver>(d: &mut D, state: &'static str) -> (f32, f32) {
    let area = d.bounds_of(state, "graph-area").expect("the graph's rows");
    let x = area.left() + area.size.width * 0.2;
    (f32::from(x), f32::from(area.center().y))
}

fn history_places<D: Driver>(run: &Rc<Run>) {
    let mut d = garden_window::<D>(run, Scene::HistoryPlaces);
    let id = garden::commit_on(&d.st(), garden::BIG, 0);
    pick(&mut d, &id);
    d.shot("history-picked-dark");
    d.theme(ThemeKind::Light);
    d.shot("history-picked-light");
    d.theme(ThemeKind::Dark);
    let (x, y) = over_the_rows(&mut d, "history-picked-dark");
    d.wheel(x, y, 900.0);
    d.shot("history-middle-dark");
    d.wheel(x, y, 100_000.0);
    d.shot("history-end-dark");
}

fn history_pointer<D: Driver>(run: &Rc<Run>) {
    let mut d = garden_window::<D>(run, Scene::HistoryPointer);
    d.shot("history-before-pointing-dark");
    let at = |d: &mut D, selector: &str| {
        d.bounds_of("history-before-pointing-dark", selector)
            .unwrap_or_else(|| panic!("no {selector}"))
            .center()
    };
    let star = garden::commit_on(&d.st(), garden::HEAD, 0);
    let star = at(&mut d, &format!("star-{star}"));
    d.move_to(f32::from(star.x), f32::from(star.y));
    d.rest();
    d.fade();
    d.shot("history-lineage-dark");
    // Between two stars of the leftmost line, below the newest commit of main.
    let main = garden::commit_on(&d.st(), garden::MAIN, 1);
    let main = at(&mut d, &format!("star-{main}"));
    d.move_to(f32::from(main.x), f32::from(main.y) + 56.0);
    d.rest();
    d.fade();
    d.shot("history-line-name-dark");
    let from = at(&mut d, "branch-feature/soil-sensors");
    let to = at(&mut d, "branch-develop");
    d.drag_and_hold(from, to);
    d.shot("history-drag-dark");
}

/// The graph's own width with the side panels made as wide as it takes.
fn history_panes<D: Driver>(run: &Rc<Run>) {
    let mut d = garden_window::<D>(run, Scene::HistoryPanes);
    for (left, right, name) in [
        (240.0, 340.0, "history-pane-700-dark"),
        (240.0, 520.0, "history-pane-520-dark"),
        (280.0, 640.0, "history-pane-360-dark"),
    ] {
        panel_sizes(&mut d, [Some(left), None, Some(right)]);
        d.shot(name);
    }
}

fn history_others<D: Driver>(run: &Rc<Run>) {
    let mut d = garden_window::<D>(run, Scene::HistoryOthers);
    d.store().toggle_hidden(garden::DEVELOP);
    d.settle();
    d.rest();
    d.shot("history-hidden-branch-dark");
    d.store().toggle_hidden(garden::DEVELOP);
    garden::detach_head(d.store());
    d.settle();
    d.rest();
    d.shot("history-detached-dark");
    garden::fifty_branches(d.store());
    d.settle();
    d.rest();
    d.shot("history-fifty-branches-dark");
    let (x, y) = over_the_rows(&mut d, "history-fifty-branches-dark");
    d.wheel(x, y, 900.0);
    d.shot("history-fifty-down-dark");
    let last = garden::commit_on(&d.st(), d.st().lanes.len() - 1, 0);
    pick(&mut d, &last);
    d.shot("history-fifty-picked-dark");
    garden::one_commit(d.store());
    d.settle();
    d.rest();
    d.shot("history-one-commit-dark");
}

/// Shows the panels `open` names and hides the others.
fn show_panels<D: Driver>(d: &mut D, open: &[Panel]) {
    for panel in PANELS {
        if d.st().panel_open(panel) != Some(open.contains(&panel)) {
            d.store().toggle_panel(panel);
        }
    }
    d.settle();
    d.rest();
}

/// Sets the sizes of the left panel, the bottom pane and the right panel.
fn panel_sizes<D: Driver>(d: &mut D, sizes: [Option<f32>; 3]) {
    for (panel, size) in PANELS.into_iter().zip(sizes) {
        d.store().set_panel_size(panel, size);
    }
    d.settle();
    d.rest();
}

/// Stops a rebase at a conflict and opens the merge tool.
fn stop_rebase<D: Driver>(d: &mut D) {
    d.store().update(|s| {
        s.rebase = Some(Box::new(RebaseState {
            snap: snapshot_of(s),
            pending: s.commits[0].clone(),
            resolved: false,
        }));
        true
    });
    d.store().open_merge_tool();
    d.settle();
    d.rest();
}

/// Every panel, in the order of [`panel_sizes`].
const PANELS: [Panel; 3] = [Panel::Left, Panel::Bottom, Panel::Right];
/// The smallest sizes, in that order.
const SMALLEST: [Option<f32>; 3] = [Some(160.0), Some(120.0), Some(240.0)];

fn panels<D: Driver>(run: &Rc<Run>) {
    let mut d = garden_window::<D>(run, Scene::Panels);
    d.shot("panels-open-dark");
    let grip = d
        .bounds_of("panels-open-dark", "divider-grip-left")
        .expect("the left panel's divider")
        .center();
    d.move_to(f32::from(grip.x), f32::from(grip.y));
    d.rest();
    d.shot("panels-divider-dark");
    d.move_to(0.0, 0.0);
    for (kind, tag) in THEMES {
        d.theme(kind);
        d.shot(&format!("panels-open-{tag}"));
    }
    d.theme(ThemeKind::Dark);
    for (open, name) in [
        (
            &[Panel::Bottom, Panel::Right][..],
            "panels-left-hidden-dark",
        ),
        (&[Panel::Left, Panel::Bottom], "panels-right-hidden-dark"),
        (&[Panel::Left, Panel::Right], "panels-bottom-hidden-dark"),
        (&[], "panels-graph-only-dark"),
    ] {
        show_panels(&mut d, open);
        d.shot(name);
    }
    show_panels(&mut d, &PANELS);
    for (sizes, name) in [
        ([None, None, Some(640.0)], "panels-wide-right-dark"),
        ([None, Some(120.0), None], "panels-short-bottom-dark"),
        (SMALLEST, "panels-smallest-dark"),
    ] {
        panel_sizes(&mut d, sizes);
        d.shot(name);
    }
    let id = garden::commit_on(&d.st(), garden::DEVELOP, 1);
    d.store().go_to_commit(&id);
    d.settle();
    d.rest();
    d.shot("panels-smallest-commit-dark");
    panel_sizes(&mut d, [None; 3]);
    stop_rebase(&mut d);
    d.shot("panels-merge-dark");
    d.store().update(|s| {
        s.rebase = None;
        s.bottom = BottomPane::Diff;
        true
    });
    d.show_architecture();
    d.diagram(Diagram::Containers);
    d.select(Some("api"));
    d.shot("panels-architecture-dark");
    panel_sizes(&mut d, SMALLEST);
    d.shot("panels-architecture-smallest-dark");
}

/// The panels at their automatic sizes in a window of `scene`'s size.
fn panels_window<D: Driver>(run: &Rc<Run>, scene: Scene, name: &str) -> D {
    let mut d = garden_window::<D>(run, scene);
    d.shot(name);
    d
}

fn panels_narrow<D: Driver>(run: &Rc<Run>) {
    let mut d = panels_window::<D>(run, Scene::Panels960, "panels-960-dark");
    // Wider than fits: the graph keeps its 360 points.
    panel_sizes(&mut d, [Some(300.0), None, Some(640.0)]);
    d.shot("panels-960-narrow-dark");
    stop_rebase(&mut d);
    d.shot("panels-960-narrow-merge-dark");
    d.show_architecture();
    d.diagram(Diagram::Containers);
    d.select(Some("api"));
    d.shot("panels-960-architecture-dark");
}
