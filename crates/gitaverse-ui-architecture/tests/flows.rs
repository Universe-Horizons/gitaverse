//! The Flows tab on GPUI's headless test platform (ui-spec.md section 10, F-200): without a
//! result the deploy flow as a sequence, the entry points and the status card; the run's cards
//! and the failure cards with their actions; with a result the picker, the sequence with its
//! numbered messages and framed blocks, the selected message's Details and the footer; the
//! participants' tones and statuses, the hover that lights a participant's messages, the dot
//! along them and when it rests; the keys; and that a hover lays nothing out again.
//!
//! Nothing is sent anywhere: the demo finds its two hand-written flows without a bridge, and the
//! fake bridge answers the rest. Elements are found by their debug selectors (the test platform
//! records no accessibility tree).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty or a non-empty list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;
use gitaverse_ui_architecture::ArchitectureView;
use gitaverse_ui_model::analysis::{AnalysisError, AnalysisErrorKind};
use gitaverse_ui_model::architecture::{
    AI_CITED_TEXT, ArchCachedFlows, ArchStatus, ArchView, Diagram, FLOWS_NEEDS_GIT_TEXT,
    FLOWS_PRIVACY_TEXT, FLOWS_STATUS_TEXT, FLOWS_TITLE, FlowLayout, FlowRowKind, FlowsStatus,
    PRIVACY_TEXT, Status, flows_footer_lines, flows_tab, found_on_text, privacy_text, step_details,
    tone_and_icon,
};
use gitaverse_ui_model::demo::DEMO_NOW;
use gitaverse_ui_model::test_support::{FakeBridge, bridge_error, fake_flows};
use gitaverse_ui_model::{AppStore, GitBridge, Modal, StoreDeps, TabKind, ThemeKind};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    AppContext as _, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, px, size,
};

const SHOP: &str = "/home/ana/code/shop";

struct Win<'a> {
    store: Arc<AppStore>,
    clock: FakeClock,
    view: Entity<ArchitectureView>,
    bridge: Option<Arc<FakeBridge>>,
    window: &'a mut VisualTestContext,
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

/// A window with the Architecture view over a store on the test's executor, with a `FakeClock`
/// at the demo's time.
fn open(cx: &mut TestAppContext, bridge: Option<Arc<FakeBridge>>) -> Win<'_> {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = cx.executor();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: bridge.clone().map(|b| b as Arc<dyn GitBridge>),
        spawn: Arc::new(move |f| ex.spawn(f).detach()),
    });
    cx.update(|cx| gitaverse_ui_theme::init(cx, ThemeKind::Dark));
    let handle = cx.new(|cx| StoreHandle::new(Arc::clone(&store), cx));
    let (view, window) =
        cx.add_window_view(move |window, cx| ArchitectureView::new(handle, window, cx));
    window.simulate_resize(size(px(1440.0), px(900.0)));
    // The window is in front: the dots run only then, and focus events are delivered only then.
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    Win {
        store,
        clock,
        view,
        bridge,
        window,
    }
}

/// The demo repository's Flows tab (the demo model, no bridge).
fn demo_flows_tab(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = open(cx, None);
    w.store.open_demo();
    w.store.show_architecture();
    w.settle();
    assert_eq!(w.v().status, ArchStatus::Ready);
    w.click("tab-arch-tab-flows");
    assert_eq!(w.v().diagram, Diagram::Flows);
    w
}

/// [`demo_flows_tab`] with the demo's two flows found (nothing is sent).
fn demo_found(cx: &mut TestAppContext) -> Win<'_> {
    let mut w = demo_flows_tab(cx);
    w.click("button-flows-find");
    assert!(matches!(w.v().flows.status, FlowsStatus::Ready(_)));
    w
}

/// `/home/ana/code/shop` through `bridge`, its Flows tab shown.
fn shop(cx: &mut TestAppContext, bridge: Arc<FakeBridge>) -> Win<'_> {
    let ex = cx.executor();
    let mut w = open(cx, Some(bridge));
    ex.spawn(w.store.open_repository(SHOP)).detach();
    w.settle();
    w.store.show_architecture();
    w.settle();
    w.store.set_arch_diagram(Diagram::Flows);
    w.settle();
    assert!(w.v().repository);
    w
}

impl Win<'_> {
    fn settle(&mut self) {
        for _ in 0..3 {
            self.window.run_until_parked();
        }
    }

    fn v(&self) -> ArchView {
        self.store
            .state()
            .active_architecture()
            .cloned()
            .expect("a view")
    }

    fn seq(&self) -> Arc<FlowLayout> {
        self.v().flows.layout.expect("a sequence")
    }

    fn bridge(&self) -> &Arc<FakeBridge> {
        self.bridge.as_ref().expect("a bridge")
    }

    fn bounds(&mut self, selector: &str) -> Bounds<Pixels> {
        self.window
            .debug_bounds(leak(selector))
            .unwrap_or_else(|| panic!("no element {selector}"))
    }

    fn has(&mut self, selector: &str) -> bool {
        self.window.debug_bounds(leak(selector)).is_some()
    }

    fn click(&mut self, selector: &str) {
        let b = self.bounds(selector);
        self.window.simulate_click(b.center(), Modifiers::none());
        self.settle();
    }

    fn hover(&mut self, selector: &str) {
        let b = self.bounds(selector);
        self.window
            .simulate_mouse_move(b.center(), None, Modifiers::none());
        self.settle();
    }

    /// Moves the pointer onto the privacy line, off every part and row.
    fn leave(&mut self) {
        let line = privacy_text(&self.v());
        self.hover(&format!("arch-privacy:{line}"));
    }

    fn keys(&mut self, keystrokes: &str) {
        self.window.simulate_keystrokes(keystrokes);
        self.settle();
    }

    fn focus_sequence(&mut self) {
        let view = self.view.clone();
        self.window.update(|window, cx| {
            let handle = view.read(cx).diagram().read(cx).focus_handle().clone();
            window.focus(&handle, cx);
        });
        self.settle();
    }

    /// Advances the store's clock and the test executor's clock (the views' timers) by `ms`.
    fn advance_both(&mut self, ms: u64) {
        self.clock.advance_ms(ms);
        self.window
            .executor()
            .advance_clock(Duration::from_millis(ms));
        self.settle();
    }

    /// The dots the last paint drew (their centres) and whether the dots hold their timer.
    fn dots(&mut self) -> (Vec<(f32, f32)>, bool) {
        let view = self.view.clone();
        self.window.update(|_, cx| {
            let dots = view.read(cx).dots().read(cx);
            (
                dots.painted().iter().map(|d| (d.x, d.y)).collect(),
                dots.holds_timer(),
            )
        })
    }

    /// How many sequences the store laid out and the diagram built the lines of.
    fn built(&mut self) -> (usize, usize) {
        let view = self.view.clone();
        let sequences = self
            .window
            .update(|_, cx| view.read(cx).diagram().read(cx).sequences_built());
        (self.store.flow_layouts_built(), sequences)
    }

    /// The sequence's scroll handle: how far it is scrolled across and how far it can be.
    fn sequence_scroll(&mut self) -> gpui::ScrollHandle {
        let view = self.view.clone();
        self.window
            .update(|_, cx| view.read(cx).diagram().read(cx).sequence_scroll())
    }

    /// The message rows of the shown sequence, in order.
    fn messages(&self) -> Vec<usize> {
        self.seq().messages().collect()
    }
}

/// The key of a participant's card (`arch-card-<key>`).
fn card(layout: &FlowLayout, i: usize) -> String {
    format!("arch-card-{}", layout.participants[i].id)
}

fn inside(b: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    let tol = px(0.6);
    b.origin.x >= outer.origin.x - tol
        && b.origin.y >= outer.origin.y - tol
        && b.origin.x + b.size.width <= outer.origin.x + outer.size.width + tol
        && b.origin.y + b.size.height <= outer.origin.y + outer.size.height + tol
}

// ------------------------------------------------------------------ without a result

#[gpui::test]
fn without_a_result_the_tab_draws_the_deploy_flow_the_entry_points_and_the_card(
    cx: &mut TestAppContext,
) {
    let mut w = demo_flows_tab(cx);
    let layout = w.seq();
    let model = w.v().model.unwrap();
    assert!(
        flows_tab(&model).deploy.iter().any(|f| f.id == layout.flow),
        "the deploy flow is drawn before a result"
    );
    assert!(w.has(&format!("arch-flow-sequence-{}", layout.flow)));
    assert!(
        !w.has(&format!("arch-flow-ai:{AI_CITED_TEXT}")),
        "a detected flow has no AI chip"
    );
    // The messages in order, each numbered; every participant a head with a lifeline.
    let mut last = None;
    for (n, row) in w.messages().into_iter().enumerate() {
        assert!(w.has(&format!("arch-flow-msg-{row}-number-{}", n + 1)));
        let b = w.bounds(&format!("arch-flow-msg-{row}"));
        if let Some(y) = last {
            assert!(b.origin.y > y, "the messages run top to bottom");
        }
        last = Some(b.origin.y);
    }
    let drawing = w.bounds("arch-flow-drawing");
    for (i, p) in layout.participants.iter().enumerate() {
        let head = w.bounds(&card(&layout, i));
        assert!(inside(head, drawing), "the head is in the sequence");
        assert!(w.has(&format!(
            "arch-flow-lifeline-{i}-{}",
            gitaverse_ui_architecture::color_tag(
                gitaverse_ui_theme::Theme::for_kind(ThemeKind::Dark).arch_color(p.tone)
            )
        )));
    }
    // The steps are a list a screen reader reads.
    assert!(w.has("arch-flow-steps"));
    for row in w.messages() {
        assert!(
            w.has(&format!("arch-flow-step-{row}")),
            "step {row} is listed"
        );
    }
    // The entry points in their groups, each with its container's chip.
    let tab = flows_tab(&model);
    assert!(!tab.groups.is_empty());
    for g in &tab.groups {
        for (i, r) in g.rows.iter().enumerate() {
            let tone = tone_and_icon(&model, &r.container).0;
            assert!(w.has(&format!("arch-entry-{}-{i}", g.title)));
            assert!(
                w.has(&format!(
                    "arch-entry-{}-{i}-chip-tone-{}-square",
                    g.title,
                    tone.name()
                )) || w.has(&format!(
                    "arch-entry-{}-{i}-chip-tone-{}-round",
                    g.title,
                    tone.name()
                ))
            );
        }
    }
    // The status card with its button.
    assert!(w.has(&format!("arch-flows-card-title:{FLOWS_TITLE}")));
    assert!(w.has(&format!("arch-flows-line:{FLOWS_STATUS_TEXT}")));
    assert!(w.has("button-flows-find"));
    assert!(!w.has("arch-flows-footer"));
    // The bar has the Motion chip; one flow needs no picker.
    assert!(w.has("chip-arch-motion"));
    assert!(!w.has("seg-arch-flow-pick-0"));
}

#[gpui::test]
fn the_find_button_calls_the_store_and_the_run_shows_its_cards(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().architecture.flows.hold_prepare = true;
    let mut w = shop(cx, bridge);
    let calls = w.bridge().lock().architecture.flows.calls.len();
    w.click("button-flows-find");
    assert_eq!(
        w.bridge().lock().architecture.flows.calls[calls..],
        ["prepare"]
    );
    assert_eq!(w.v().flows.status, FlowsStatus::Preparing);
    assert!(w.has("arch-flows-card-title:Preparing"));
    assert!(w.has("button-flows-cancel"));
    w.bridge().release_flows_prepare(0);
    w.settle();
    // The consent dialog waits: the card says so and opens it again.
    assert!(matches!(w.v().flows.status, FlowsStatus::Review(_)));
    assert_eq!(w.store.state().modal, Some(Modal::FlowsConsent));
    assert!(w.has("arch-flows-card-title:Review what will be sent"));
    w.store.close_modal();
    w.settle();
    w.bridge().lock().architecture.flows.hold_run = true;
    if matches!(w.v().flows.status, FlowsStatus::Review(_)) {
        w.click("button-flows-review");
        assert_eq!(w.store.state().modal, Some(Modal::FlowsConsent));
    } else {
        w.click("button-flows-find");
        w.bridge().release_flows_prepare(1);
        w.settle();
    }
    w.store.confirm_consent();
    w.settle();
    assert!(matches!(w.v().flows.status, FlowsStatus::Running { .. }));
    assert!(w.has("arch-flows-status:Finding flows: Starting"));
    assert!(w.has("arch-flows-progress"));
    w.click("button-flows-cancel");
    assert_eq!(w.v().flows.status, FlowsStatus::Idle);
    assert!(w.has("button-flows-find"), "the card offers Find again");
}

#[gpui::test]
fn each_failure_shows_its_card_and_its_actions(cx: &mut TestAppContext) {
    let mut w = shop(cx, FakeBridge::new());
    let cases: [(AnalysisErrorKind, &[&str]); 6] = [
        (AnalysisErrorKind::NoKey, &["flows-add-key"]),
        (AnalysisErrorKind::Disabled, &["flows-settings"]),
        (
            AnalysisErrorKind::CliNotFound,
            &["flows-retry", "flows-settings"],
        ),
        (
            AnalysisErrorKind::CliNotLoggedIn,
            &["flows-retry", "flows-settings"],
        ),
        (AnalysisErrorKind::CutOff, &["flows-lower-effort"]),
        (AnalysisErrorKind::Unreachable, &["flows-retry"]),
    ];
    for (kind, actions) in cases {
        let e = AnalysisError::new(kind, format!("{kind:?} happened"));
        w.bridge().lock().architecture.flows.next_run = Some(Err(e));
        w.store.find_flows();
        w.settle();
        // Flows ask before every request that sends.
        w.store.confirm_consent();
        w.settle();
        assert!(
            matches!(w.v().flows.status, FlowsStatus::Failed(_)),
            "{kind:?}"
        );
        assert!(
            w.has(&format!("arch-flows-alert:{kind:?} happened")),
            "{kind:?}"
        );
        for a in actions {
            assert!(w.has(&format!("button-{a}")), "{kind:?}: {a}");
        }
    }
    // Try again finds again.
    let prepares = w.bridge().lock().architecture.flows.prepares.len();
    w.click("button-flows-retry");
    assert_eq!(
        w.bridge().lock().architecture.flows.prepares.len(),
        prepares + 1
    );
    w.store.confirm_consent();
    w.settle();
    assert!(matches!(w.v().flows.status, FlowsStatus::Ready(_)));
    // The settings button opens the analysis settings.
    w.bridge().lock().architecture.flows.next_run = Some(Err(AnalysisError::new(
        AnalysisErrorKind::Disabled,
        "turned off",
    )));
    w.store.find_flows();
    w.settle();
    w.store.confirm_consent();
    w.settle();
    w.click("button-flows-settings");
    assert_eq!(w.store.state().modal, Some(Modal::AnalysisSettings));
}

#[gpui::test]
fn a_folder_tab_says_flows_need_git_and_has_no_button(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    let ex = cx.executor();
    let mut w = open(cx, Some(bridge));
    ex.spawn(w.store.open_repository("/home/ana/art")).detach();
    w.settle();
    assert_eq!(w.store.state().active_tab().unwrap().kind, TabKind::Folder);
    w.store.show_architecture();
    w.settle();
    w.store.set_arch_diagram(Diagram::Flows);
    w.settle();
    assert!(w.has(&format!("arch-flows-line:{FLOWS_NEEDS_GIT_TEXT}")));
    assert!(!w.has("button-flows-find"));
    assert!(w.bridge().lock().architecture.flows.calls.is_empty());
}

// ------------------------------------------------------------------ with a result

#[gpui::test]
fn with_a_result_the_picker_switches_flows_and_the_messages_are_numbered(cx: &mut TestAppContext) {
    let mut w = demo_found(cx);
    let first = w.seq();
    assert_eq!(first.title, "Checkout");
    assert!(w.has(&format!("arch-flow-ai:{AI_CITED_TEXT}")));
    assert!(w.has("seg-arch-flow-pick-0"));
    assert!(w.has("seg-arch-flow-pick-1"));
    // The entry points give way to the result; its footer shows what was dropped.
    assert!(!w.has("arch-entry-points"));
    let FlowsStatus::Ready(r) = w.v().flows.status else {
        panic!("a result");
    };
    let lines = flows_footer_lines(&r);
    assert!(lines.iter().any(|l| l.starts_with("3 steps dropped")));
    for l in &lines {
        assert!(w.has(&format!("arch-flows-footer:{l}")), "{l}");
    }
    // The messages render in order with their numbers.
    for (n, row) in w.messages().into_iter().enumerate() {
        assert!(w.has(&format!("arch-flow-msg-{row}-number-{}", n + 1)));
        let dashed = matches!(
            first.rows[row].kind,
            FlowRowKind::Message { dashed: true, .. }
        );
        assert_eq!(w.has(&format!("arch-flow-msg-{row}-dashed")), dashed);
    }
    // A block frames its messages.
    let (start, _) = first
        .rows
        .iter()
        .enumerate()
        .find(|(_, r)| matches!(r.kind, FlowRowKind::BlockStart(_)))
        .expect("a failure block");
    let frame = w.bounds(&format!("arch-flow-block-{start}"));
    assert!(w.has(&format!("arch-flow-block-{start}-title:if payment fails")));
    let inner: Vec<usize> = first
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.is_message() && r.block == Some(start))
        .map(|(i, _)| i)
        .collect();
    assert!(!inner.is_empty());
    for row in &inner {
        let b = w.bounds(&format!("arch-flow-msg-{row}"));
        assert!(inside(b, frame), "message {row} is inside its block");
    }
    let outside = w.messages()[0];
    assert!(!inside(
        w.bounds(&format!("arch-flow-msg-{outside}")),
        frame
    ));
    // The picker shows the second flow.
    w.click("seg-arch-flow-pick-1");
    assert_eq!(w.v().flows.flow, 1);
    assert_eq!(w.seq().title, "Order emails");
    assert!(w.has(&format!("arch-flow-sequence-{}", w.seq().flow)));
}

#[gpui::test]
fn a_click_on_a_message_selects_it_and_details_shows_its_evidence(cx: &mut TestAppContext) {
    let mut w = demo_found(cx);
    let row = w.messages()[2];
    w.click(&format!("arch-flow-msg-{row}"));
    assert_eq!(w.v().flows.step, Some(row));
    assert!(w.has(&format!("arch-flow-msg-{row}-selected")));
    let v = w.v();
    let d = step_details(&v, &w.seq(), row).unwrap();
    assert!(w.has(&format!("arch-step-details-{}", d.number)));
    assert!(w.has(&format!("arch-step-text:{}", d.text)));
    assert!(!d.evidence.is_empty());
    for e in &d.evidence {
        assert!(w.has(&format!("arch-step-evidence-{}-place:{}", e.index, e.place)));
    }
    // Its two ends wear the chips of their kinds.
    let (from, to) = w.seq().rows[row].ends().unwrap();
    for (side, p) in [("from", from), ("to", to)] {
        let tone = w.seq().participants[p].tone;
        let shape = if w.seq().participants[p].id.kind()
            == gitaverse_ui_model::architecture::ElementKind::Actor
        {
            "round"
        } else {
            "square"
        };
        assert!(w.has(&format!("arch-step-{side}-tone-{}-{shape}", tone.name())));
    }
    // Escape on the sequence clears it, and Details shows the hint again.
    w.focus_sequence();
    w.keys("escape");
    assert_eq!(w.v().flows.step, None);
    assert!(w.has("arch-details-hint"));
}

#[gpui::test]
fn a_result_found_earlier_shows_its_date_what_was_left_out_and_find_again(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    let made = DEMO_NOW - 8 * 86_400_000;
    bridge.lock().architecture.flows.cached = Some(ArchCachedFlows {
        result: fake_flows(),
        made_at_ms: made,
        left_out: 1,
    });
    let mut w = shop(cx, bridge);
    assert!(matches!(w.v().flows.status, FlowsStatus::Ready(_)));
    assert!(w.has(&format!("arch-flows-result:{}", found_on_text(made))));
    assert!(w.has("arch-flows-result:1 flow was left out because parts of it no longer exist."));
    assert!(w.has("button-flows-find-again"));
    assert_eq!(w.bridge().lock().architecture.flows.calls, ["cached"]);
    w.click("button-flows-find-again");
    assert_eq!(
        w.bridge().lock().architecture.flows.calls,
        ["cached", "prepare", "preview"],
        "the dialog opens with the exact prompt (local)"
    );
}

// ------------------------------------------------------------------ colour, hover and motion

#[gpui::test]
fn each_head_carries_its_tone_and_with_a_baseline_its_status(cx: &mut TestAppContext) {
    let mut w = demo_found(cx);
    let layout = w.seq();
    assert!(w.v().diff.is_some(), "the demo compares with a baseline");
    let mut statuses = 0;
    for (i, p) in layout.participants.iter().enumerate() {
        let c = card(&layout, i);
        assert!(w.has(&format!("{c}-tone-{}", p.tone.name())), "{c}");
        if let Some(s) = p.status.filter(|s| *s != Status::Unchanged) {
            statuses += 1;
            let word = gitaverse_ui_model::architecture::status_word(s).to_lowercase();
            assert!(w.has(&format!("{c}-status-{word}")), "{c}: {word}");
        }
    }
    assert!(statuses > 0, "the checkout meets a part that changed");
}

#[gpui::test]
fn hovering_a_participant_lights_its_messages_and_leaving_restores_them(cx: &mut TestAppContext) {
    let mut w = demo_found(cx);
    let layout = w.seq();
    let api = layout
        .participants
        .iter()
        .position(|p| p.title == "api")
        .expect("the api takes part");
    w.hover(&card(&layout, api));
    assert_eq!(w.v().hover, Some(layout.participants[api].id.clone()));
    for row in w.messages() {
        let (f, t) = layout.rows[row].ends().unwrap();
        let word = if f == api || t == api {
            "lit"
        } else {
            "stepped"
        };
        assert!(
            w.has(&format!("arch-flow-msg-{row}-{word}")),
            "{row}: {word}"
        );
        if word == "lit" {
            assert!(w.has(&format!("arch-flow-msg-{row}-width-2.20")));
        }
    }
    let lone = (0..layout.participants.len()).find(|&p| {
        p != api
            && !layout.rows.iter().any(|r| {
                r.ends()
                    .is_some_and(|(f, t)| (f == p || t == p) && (f == api || t == api))
            })
    });
    if let Some(p) = lone {
        assert!(w.has(&format!("{}-stepped", card(&layout, p))));
        assert!(w.has(&format!("{}-opacity-0.30", card(&layout, p))));
    }
    w.leave();
    assert_eq!(w.v().hover, None);
    for row in w.messages() {
        assert!(w.has(&format!("arch-flow-msg-{row}-normal")));
    }
    for i in 0..layout.participants.len() {
        assert!(w.has(&format!("{}-normal", card(&layout, i))));
    }
}

#[gpui::test]
fn a_dot_runs_on_the_lit_messages_only_with_motion_on(cx: &mut TestAppContext) {
    let mut w = demo_found(cx);
    let layout = w.seq();
    let (dots, timer) = w.dots();
    assert!(dots.is_empty() && !timer, "a sequence at rest has no dot");
    let api = layout
        .participants
        .iter()
        .position(|p| p.title == "api")
        .unwrap();
    w.hover(&card(&layout, api));
    w.advance_both(200);
    let (dots, timer) = w.dots();
    assert!(timer, "the dot keeps its timer");
    assert_eq!(dots.len(), 1, "one dot at a time");
    let drawing = w.bounds("arch-flow-drawing");
    let (x, y) = dots[0];
    assert!(
        drawing.contains(&gpui::point(px(x), px(y))),
        "the dot is inside the sequence"
    );
    let lit: Vec<usize> = w
        .messages()
        .into_iter()
        .filter(|r| {
            layout.rows[*r]
                .ends()
                .is_some_and(|(f, t)| f == api || t == api)
        })
        .collect();
    #[expect(clippy::cast_possible_truncation, reason = "a test's coordinates")]
    let on_row = lit.iter().any(|r| {
        let row_y = f32::from(drawing.origin.y) + layout.rows[*r].y as f32;
        (row_y - y).abs() < 0.6
    });
    assert!(on_row, "the dot is on a lit message: {y}");
    // The Motion chip off: no dot, no timer.
    w.click("chip-arch-motion");
    w.hover(&card(&layout, api));
    let (dots, timer) = w.dots();
    assert!(dots.is_empty() && !timer);
    // Motion on again, then the system asks for reduced motion.
    w.click("chip-arch-motion");
    w.hover(&card(&layout, api));
    w.advance_both(200);
    assert_eq!(w.dots().0.len(), 1);
    w.window.update(|_, cx| cx.set_reduce_motion(true));
    w.store.set_reduce_motion(true);
    w.settle();
    let (dots, timer) = w.dots();
    assert!(dots.is_empty() && !timer);
}

#[gpui::test]
fn the_dot_rests_ten_seconds_after_the_last_touch_and_the_canvas_dots_still_run(
    cx: &mut TestAppContext,
) {
    let mut w = demo_found(cx);
    let layout = w.seq();
    w.hover(&card(&layout, 0));
    w.advance_both(200);
    assert!(w.dots().1);
    let view = w.view.clone();
    let renders = |w: &mut Win<'_>| {
        w.window.update(|_, cx| {
            let v = view.read(cx);
            (
                v.outline_renders(cx),
                v.diagram_renders(cx),
                v.details_renders(cx),
                v.dots_renders(cx),
            )
        })
    };
    // Past the tooltip's delay: the head's tooltip has shown.
    w.advance_both(1_000);
    let before = renders(&mut w);
    for _ in 0..10 {
        w.window
            .executor()
            .advance_clock(Duration::from_millis(u64::from(1_000 / 30_u32) + 1));
        w.settle();
    }
    let after = renders(&mut w);
    assert_eq!(
        (after.0, after.1, after.2),
        (before.0, before.1, before.2),
        "a tick renders the dots, not the outline, the diagram or Details"
    );
    assert!(after.3 >= before.3 + 10, "each tick renders the dots");
    w.advance_both(11_000);
    let (dots, timer) = w.dots();
    assert!(dots.is_empty() && !timer, "the dot rests");
    // The canvas diagrams keep their dots.
    w.click("tab-arch-tab-containers");
    let (dots, timer) = w.dots();
    assert!(!dots.is_empty() && timer);
}

// ------------------------------------------------------------------ keys and memo

#[gpui::test]
fn keys_move_between_messages_and_participants_enter_selects_escape_clears(
    cx: &mut TestAppContext,
) {
    let mut w = demo_found(cx);
    let layout = w.seq();
    let messages = w.messages();
    w.focus_sequence();
    assert!(w.v().canvas_focus);
    w.keys("down");
    assert_eq!(w.v().flows.step_cursor, Some(messages[0]));
    assert!(w.has(&format!("arch-flow-msg-{}-active", messages[0])));
    w.keys("down");
    assert_eq!(w.v().flows.step_cursor, Some(messages[1]));
    w.keys("up");
    assert_eq!(w.v().flows.step_cursor, Some(messages[0]));
    w.keys("right");
    assert_eq!(w.v().cursor, Some(layout.participants[0].id.clone()));
    assert_eq!(
        w.v().flows.step_cursor,
        None,
        "one keyboard place at a time"
    );
    w.keys("right");
    assert_eq!(w.v().cursor, Some(layout.participants[1].id.clone()));
    w.keys("left");
    assert_eq!(w.v().cursor, Some(layout.participants[0].id.clone()));
    w.keys("down");
    assert_eq!(w.v().cursor, None);
    let at = w.v().flows.step_cursor.unwrap();
    w.keys("enter");
    assert_eq!(w.v().flows.step, Some(at));
    w.keys("escape");
    assert_eq!(w.v().flows.step, None);
}

/// The demo's Checkout with only its first three participants and the messages between them.
fn three_participants() -> gitaverse_ui_model::architecture::ArchFlows {
    let mut r = fake_flows();
    let mut checkout = r.flows.remove(0);
    assert_eq!(&*checkout.title, "Checkout");
    checkout.participants.truncate(3);
    let keep = checkout.participants.clone();
    checkout
        .steps
        .retain(|s| keep.contains(&s.from) && keep.contains(&s.to));
    checkout.branches.clear();
    assert!(!checkout.steps.is_empty());
    r.flows = vec![checkout];
    r
}

#[gpui::test]
fn a_wide_sequence_scrolls_across_under_a_scrollbar_and_a_narrow_one_has_none(
    cx: &mut TestAppContext,
) {
    // At 1440 x 900 the demo's Checkout (six participants) is wider than its pane.
    let mut w = demo_found(cx);
    let layout = w.seq();
    assert_eq!(layout.title, "Checkout");
    assert_eq!(layout.participants.len(), 6);
    let frame = w.bounds(&format!("arch-flow-sequence-{}", layout.flow));
    let pane = w.bounds("arch-flow-sequence-scroll");
    let drawing = w.bounds("arch-flow-drawing");
    assert!(inside(pane, frame));
    assert!(
        drawing.size.width > pane.size.width,
        "{drawing:?} is wider than {pane:?}"
    );
    let scroll = w.sequence_scroll();
    assert!(scroll.max_offset().x > px(0.0), "it scrolls across");
    assert_eq!(scroll.offset().x, px(0.0), "from its left edge");
    // The scrollbar lies over the pane: the library draws its thumb while the drawing is wider.
    let bar = w.bounds("arch-flow-scrollbar");
    assert!(inside(bar, frame) && bar.size.width > px(0.0));
    // The last participant is cut; the keyboard reaches it and scrolls it into the pane.
    let last = layout.participants.len() - 1;
    assert!(
        !inside(w.bounds(&card(&layout, last)), pane),
        "cut at first"
    );
    w.focus_sequence();
    for _ in 0..=last {
        w.keys("right");
    }
    assert_eq!(w.v().cursor, Some(layout.participants[last].id.clone()));
    assert!(scroll.offset().x < px(0.0), "scrolled across");
    let pane = w.bounds("arch-flow-sequence-scroll");
    assert!(
        inside(w.bounds(&card(&layout, last)), pane),
        "the last participant is in the pane"
    );
    // The frame, its focus ring and the steps list stay.
    assert!(w.has("arch-flow-focus-frame"));
    assert!(inside(w.bounds("arch-flow-focus-frame"), frame));
    assert!(w.has("arch-flow-steps"));
    // Back to the first: it scrolls back.
    for _ in 0..=last {
        w.keys("left");
    }
    assert_eq!(scroll.offset().x, px(0.0));

    // Three participants fit: nothing to scroll, so no scrollbar.
    let bridge = FakeBridge::new();
    bridge.lock().architecture.flows.next_run = Some(Ok(three_participants()));
    let mut w = shop(cx, bridge);
    w.click("button-flows-find");
    w.store.confirm_consent();
    w.settle();
    assert!(matches!(w.v().flows.status, FlowsStatus::Ready(_)));
    let layout = w.seq();
    assert_eq!(layout.participants.len(), 3);
    let pane = w.bounds("arch-flow-sequence-scroll");
    let drawing = w.bounds("arch-flow-drawing");
    assert!(drawing.size.width <= pane.size.width, "it fits");
    assert_eq!(
        w.sequence_scroll().max_offset().x,
        px(0.0),
        "nothing to scroll: the scrollbar draws nothing"
    );
}

#[gpui::test]
fn twenty_hover_passes_lay_out_no_sequence(cx: &mut TestAppContext) {
    let mut w = demo_found(cx);
    let layout = w.seq();
    let before = w.built();
    for _ in 0..20 {
        for i in 0..layout.participants.len() {
            w.hover(&card(&layout, i));
        }
        w.leave();
    }
    w.focus_sequence();
    w.keys("down down enter escape");
    assert_eq!(
        w.built(),
        before,
        "hover, focus and selection build nothing"
    );
    assert!(Arc::ptr_eq(&w.seq(), &layout));
}

#[gpui::test]
fn the_footer_tells_the_truth_under_the_flows_from_claude(cx: &mut TestAppContext) {
    let mut w = demo_flows_tab(cx);
    // Only the deploy flow, before a run: nothing is sent.
    assert_eq!(privacy_text(&w.v()), PRIVACY_TEXT);
    assert!(w.has(&format!("arch-privacy:{PRIVACY_TEXT}")));
    w.click("button-flows-find");
    assert!(matches!(w.v().flows.status, FlowsStatus::Ready(_)));
    assert_eq!(privacy_text(&w.v()), FLOWS_PRIVACY_TEXT);
    assert!(w.has(&format!("arch-privacy:{FLOWS_PRIVACY_TEXT}")));
    assert!(!w.has(&format!("arch-privacy:{PRIVACY_TEXT}")));
    // On another tab the footer is the first one again.
    w.click("tab-arch-tab-containers");
    assert!(w.has(&format!("arch-privacy:{PRIVACY_TEXT}")));
}
