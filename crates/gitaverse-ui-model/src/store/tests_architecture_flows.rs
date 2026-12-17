//! Flows with Claude in the store (Rust addition, F-200; ADR-0009): prepare → consent → run →
//! ready over the fake bridge, asking again, the exclusions, cancelling the dialog and the run,
//! single flight, every failure kind, the lower effort, a folder without git, the result found
//! earlier, the flows in the shown model and the saved document, one consent at a time, and on
//! the Flows tab the participant under the pointer or the keyboard and the selected and the
//! keyboard's message. Nothing is ever sent anywhere: the bridge is a fake.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::sync::Arc;
use std::time::Duration;

use gitaverse_testing::FakeClock;

use crate::analysis::{
    AnalysisError, AnalysisErrorKind, AnalysisSettingChange, ConsentReason, Effort, Enabled, Move,
    Phase, Usage,
};
use crate::architecture::{
    ArchCachedFlows, ArchStatus, ArchView, CANCELLED_UNSENT_TEXT, Diagram, ElementId,
    FLOWS_NEEDS_GIT_TEXT, FlowsAction, FlowsStatus, ONE_CONSENT_TEXT, demo_flows, demo_model,
    flows_card, result_lines, sequence_highlight, tab_flows,
};
use crate::bridge::GitBridge;
use crate::consent::{ConsentPurpose, consent_request};
use crate::demo::{DEMO_NOW, utc_millis};
use crate::keyboard::{KeyInput, handle_key};
use crate::state::{AnalysisStatus, AppState, Modal, TabKind};
use crate::store::{AppStore, StoreDeps};
use crate::test_support::{FakeBridge, ManualExecutor, bridge_error, fake_discovery, fake_flows};

const SHOP: &str = "/home/ana/code/shop";
const COMPOSE: &str = "docker-compose.yml";
const WORKER_FILE: &str = "services/worker/src/index.ts";

struct World {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Arc<FakeBridge>,
}

fn world() -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let bridge = FakeBridge::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: Some(Arc::clone(&bridge) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    ex.run(store.start());
    ex.settle();
    World {
        clock,
        ex,
        store,
        bridge,
    }
}

/// [`SHOP`] open, its Architecture read and its Flows tab shown.
fn flows_tab() -> World {
    let w = world();
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    w.store.show_architecture();
    w.ex.settle();
    w.store.set_arch_diagram(Diagram::Flows);
    w.ex.settle();
    assert_eq!(w.view().status, ArchStatus::Ready);
    assert!(w.view().repository);
    w
}

/// [`flows_tab`] with the fake's flows found and shown.
fn found() -> World {
    let w = flows_tab();
    w.find();
    w.store.confirm_consent();
    w.ex.settle();
    assert!(matches!(w.view().flows.status, FlowsStatus::Ready(_)));
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn view(&self) -> ArchView {
        self.st().active_architecture().cloned().expect("a view")
    }

    fn find(&self) {
        self.store.find_flows();
        self.ex.settle();
    }

    fn calls(&self) -> Vec<&'static str> {
        self.bridge.lock().architecture.flows.calls.clone()
    }

    fn runs(&self) -> Vec<(String, bool)> {
        self.bridge.lock().architecture.flows.runs.clone()
    }

    fn prepares(&self) -> Vec<(String, Vec<String>)> {
        self.bridge.lock().architecture.flows.prepares.clone()
    }

    fn last_toast(&self) -> String {
        self.st()
            .toasts
            .last()
            .map(|t| t.msg.clone())
            .unwrap_or_default()
    }

    fn tick(&self, ms: u64) {
        self.clock.advance(Duration::from_millis(ms));
        self.ex.settle();
    }
}

fn db() -> ElementId {
    ElementId::container(COMPOSE, "db")
}

fn api() -> ElementId {
    ElementId::container("services/api", "api")
}

#[test]
fn prepare_then_consent_then_run_then_the_flows_are_ready() {
    let w = flows_tab();
    assert!(w.runs().is_empty());
    w.find();
    assert_eq!(w.prepares(), [(SHOP.to_owned(), Vec::<String>::new())]);
    assert!(w.runs().is_empty(), "nothing is sent before Send");
    let v = w.view();
    let FlowsStatus::Review(plan) = &v.flows.status else {
        panic!("waits for consent: {:?}", v.flows.status);
    };
    assert_eq!(plan.consent.reasons, [ConsentReason::First]);
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    let request = consent_request(&w.st()).unwrap();
    assert_eq!(request.purpose, ConsentPurpose::Flows);
    assert_eq!(request.title, "Send these lines to Claude?");
    // The dialog opens with the exact prompt already loaded (local: no run).
    assert!(w.view().flows.preview.is_some());
    assert!(request.preview.is_some(), "the prompt is shown at once");
    w.store.close_preview();
    assert!(w.view().flows.preview.is_none());
    assert!(consent_request(&w.st()).unwrap().preview.is_none());
    w.store.preview_prompt();
    w.ex.settle();
    assert!(consent_request(&w.st()).unwrap().preview.is_some());
    assert!(w.runs().is_empty());
    // Send.
    w.store.confirm_consent();
    w.ex.settle();
    assert_eq!(w.runs(), [("f1a2b3".to_owned(), true)]);
    assert_eq!(w.st().modal, None);
    let v = w.view();
    let FlowsStatus::Ready(r) = &v.flows.status else {
        panic!("ready: {:?}", v.flows.status);
    };
    assert_eq!(**r, fake_flows());
    assert_eq!(v.announce, "Flows ready: 2 flows, 3 dropped");
    assert_eq!(v.flows.found_at_ms, None, "found just now");
    // The flows join the shown model, and the tab shows the first one.
    let model = v.model.as_deref().unwrap();
    let titles: Vec<&str> = tab_flows(model).iter().map(|f| &*f.title).collect();
    assert_eq!(
        titles,
        ["Checkout", "Order emails", "From a tag to production"]
    );
    assert_eq!(v.flows.layout.as_deref().unwrap().title, "Checkout");
    assert_eq!(
        w.calls(),
        ["cached", "prepare", "preview", "preview", "run"],
        "the cached lookup of the first opening sends nothing; both previews are local"
    );
}

#[test]
fn consent_is_asked_before_every_request() {
    let w = found();
    w.find();
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    let request = consent_request(&w.st()).unwrap();
    assert_eq!(request.reasons, [ConsentReason::EveryRequest]);
    assert_eq!(
        request.again.as_deref(),
        Some("Flows ask before every request")
    );
    assert!(request.preview.is_some(), "with the exact prompt");
    assert_eq!(w.runs().len(), 1, "nothing sent before Send");
    w.store.confirm_consent();
    w.ex.settle();
    assert_eq!(w.runs().len(), 2);
    assert!(w.runs()[1].1, "sent with the user's yes");
    assert!(matches!(w.view().flows.status, FlowsStatus::Ready(_)));
}

#[test]
fn a_cached_answer_runs_without_the_dialog() {
    let w = found();
    w.bridge.lock().architecture.flows.cached_answer = true;
    w.find();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.runs().len(), 2);
    assert!(!w.runs()[1].1, "the cache answers: nothing is sent");
    assert!(w.view().flows.preview.is_none(), "no prompt to show");
    assert_eq!(
        w.calls().iter().filter(|c| **c == "preview").count(),
        1,
        "only the first dialog's prompt was loaded"
    );
    assert!(matches!(w.view().flows.status, FlowsStatus::Ready(_)));
}

#[test]
fn a_cache_that_no_longer_answers_asks_with_the_prompt() {
    let w = found();
    {
        let mut b = w.bridge.lock();
        b.architecture.flows.cached_answer = true;
        b.architecture.flows.next_run = Some(Err(AnalysisError::new(
            AnalysisErrorKind::ConsentRequired,
            "consent required",
        )));
    }
    w.find();
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    assert!(matches!(w.view().flows.status, FlowsStatus::Review(_)));
    assert!(
        consent_request(&w.st()).unwrap().preview.is_some(),
        "the dialog shows the exact prompt"
    );
    assert_eq!(w.runs().len(), 2);
    assert!(!w.runs()[1].1, "nothing was accepted, so nothing was sent");
}

#[test]
fn consent_is_asked_again_with_its_reasons() {
    let w = found();
    w.bridge.lock().architecture.flows.always_ask = true;
    w.find();
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    let request = consent_request(&w.st()).unwrap();
    assert_eq!(request.reasons, [ConsentReason::AlwaysConfirm]);
    assert_eq!(request.again.as_deref(), Some("Always confirm is on"));
    assert_eq!(w.runs().len(), 1);
    // The flows found before stay shown while the dialog waits.
    assert_eq!(crate::architecture::found_flows(&w.view()).len(), 2);
}

#[test]
fn unchecking_a_file_prepares_again_without_it() {
    let w = flows_tab();
    w.find();
    w.store.toggle_exclude(WORKER_FILE);
    w.ex.settle();
    assert_eq!(
        w.prepares().last().unwrap().1,
        [WORKER_FILE.to_owned()],
        "the exclusion is sent"
    );
    let request = consent_request(&w.st()).unwrap();
    assert_eq!(request.files.len(), 1);
    assert!(w.runs().is_empty());
    // Checking it again prepares with nothing left out.
    w.store.toggle_exclude(WORKER_FILE);
    w.ex.settle();
    assert!(w.prepares().last().unwrap().1.is_empty());
    assert_eq!(consent_request(&w.st()).unwrap().files.len(), 2);
}

#[test]
fn cancelling_the_dialog_by_its_button_or_escape_sends_nothing() {
    let w = flows_tab();
    w.find();
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    // Cancel is close_modal.
    w.store.close_modal();
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.view().flows.status, FlowsStatus::Idle);
    assert_eq!(w.view().announce, "Nothing was sent");
    w.find();
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    handle_key(&w.store, &KeyInput::new("Escape"));
    w.ex.settle();
    assert_eq!(w.st().modal, None);
    assert_eq!(w.view().flows.status, FlowsStatus::Idle);
    assert!(w.runs().is_empty());
    assert!(!w.calls().contains(&"run"));
}

#[test]
fn a_second_find_while_one_runs_sends_nothing() {
    let w = flows_tab();
    w.bridge.lock().architecture.flows.hold_run = true;
    w.find();
    w.store.confirm_consent();
    w.ex.settle();
    assert!(matches!(w.view().flows.status, FlowsStatus::Running { .. }));
    w.find();
    w.find();
    assert_eq!(w.prepares().len(), 1);
    assert_eq!(w.runs().len(), 1);
    w.bridge.release_flows_run(0);
    w.ex.settle();
    assert!(matches!(w.view().flows.status, FlowsStatus::Ready(_)));
}

#[test]
fn cancel_before_sending_and_after() {
    let w = flows_tab();
    w.bridge.lock().architecture.flows.hold_prepare = true;
    w.find();
    assert_eq!(w.view().flows.status, FlowsStatus::Preparing);
    w.store.cancel_flows();
    let v = w.view();
    assert_eq!(v.flows.status, FlowsStatus::Idle);
    assert!(!v.flows.cancelled_after_send);
    assert_eq!(v.announce, CANCELLED_UNSENT_TEXT);
    assert!(
        w.bridge.lock().tokens_of("architecture_flows_prepare")[0].is_cancelled(),
        "the prepare is cancelled"
    );
    w.bridge.release_flows_prepare(0);
    w.ex.settle();
    assert_eq!(
        w.view().flows.status,
        FlowsStatus::Idle,
        "its answer is dropped"
    );
    assert!(w.runs().is_empty());
    // After sending: it may still be charged.
    {
        let mut b = w.bridge.lock();
        b.architecture.flows.hold_prepare = false;
        b.architecture.flows.hold_run = true;
    }
    w.find();
    w.store.confirm_consent();
    w.ex.settle();
    w.bridge.emit_flows_progress("f1a2b3", Phase::Waiting);
    let v = w.view();
    assert!(matches!(
        v.flows.status,
        FlowsStatus::Running {
            phase: Some(Phase::Waiting),
            ..
        }
    ));
    assert_eq!(v.announce, "Waiting for Claude");
    // Another plan's progress is not this run's.
    w.bridge.emit_flows_progress("other", Phase::Validating);
    assert!(matches!(
        w.view().flows.status,
        FlowsStatus::Running {
            phase: Some(Phase::Waiting),
            ..
        }
    ));
    w.store.cancel_flows();
    let v = w.view();
    assert_eq!(v.flows.status, FlowsStatus::Idle);
    assert!(v.flows.cancelled_after_send);
    let card = flows_card(&w.st(), &v).unwrap();
    assert_eq!(card.title, "Cancelled");
    w.bridge.release_flows_run(0);
    w.ex.settle();
    assert_eq!(
        w.view().flows.status,
        FlowsStatus::Idle,
        "its answer is dropped"
    );
}

#[test]
fn every_failure_kind_keeps_its_usage_and_cost() {
    let w = flows_tab();
    let kinds = [
        AnalysisErrorKind::CutOff,
        AnalysisErrorKind::Refused,
        AnalysisErrorKind::Unreachable,
        AnalysisErrorKind::TooLarge,
        AnalysisErrorKind::SecretInPrompt,
        AnalysisErrorKind::NoKey,
        AnalysisErrorKind::CliNotFound,
        AnalysisErrorKind::CliNotLoggedIn,
        AnalysisErrorKind::Disabled,
        AnalysisErrorKind::BadAnswer,
    ];
    for kind in kinds {
        let mut e = AnalysisError::new(kind, format!("{kind:?}"));
        e.usage = Some(Usage {
            input: 1_000,
            output: 2_000,
            cache_creation: 0,
            cache_read: 0,
        });
        e.cost_usd = Some(0.12);
        w.bridge.lock().architecture.flows.next_run = Some(Err(e.clone()));
        w.find();
        w.store.confirm_consent();
        w.ex.settle();
        let v = w.view();
        assert_eq!(v.flows.status, FlowsStatus::Failed(Arc::new(e)), "{kind:?}");
        assert!(v.announce_error);
        let card = flows_card(&w.st(), &v).unwrap();
        assert!(
            card.lines
                .iter()
                .any(|l| l.contains("1,000 input and 2,000 output tokens; cost $0.120")),
            "{kind:?}: {:?}",
            card.lines
        );
    }
    // Turned off before anything is prepared: the plan says so, and nothing is sent.
    let runs = w.runs().len();
    let mut plan = crate::test_support::fake_flows_plan(crate::analysis::ConsentAsk::default());
    plan.enabled = Enabled::OffRepo;
    w.bridge.lock().architecture.flows.next_prepare = Some(Ok(plan));
    w.find();
    let v = w.view();
    let FlowsStatus::Failed(e) = &v.flows.status else {
        panic!("failed");
    };
    assert_eq!(e.kind(), AnalysisErrorKind::Disabled);
    assert_eq!(
        e.message,
        "Analyse with Claude is turned off for this repository."
    );
    assert_eq!(
        flows_card(&w.st(), &v).unwrap().actions,
        [FlowsAction::Settings]
    );
    assert_eq!(w.runs().len(), runs);
    // A prepare that fails is a failure card too.
    w.bridge.lock().architecture.flows.next_prepare = Some(Err(AnalysisError::new(
        AnalysisErrorKind::NoKey,
        "Add an Anthropic API key in the analysis settings, or set ANTHROPIC_API_KEY.",
    )));
    w.find();
    let card = flows_card(&w.st(), &w.view()).unwrap();
    assert_eq!(card.title, "Add an API key");
    assert_eq!(w.runs().len(), runs);
}

#[test]
fn retry_at_lower_effort_saves_the_lower_effort_and_asks_again() {
    let w = flows_tab();
    w.bridge.lock().architecture.flows.next_run = Some(Err(AnalysisError::new(
        AnalysisErrorKind::CutOff,
        "cut off",
    )));
    w.find();
    w.store.confirm_consent();
    w.ex.settle();
    assert!(matches!(w.view().flows.status, FlowsStatus::Failed(_)));
    w.store.retry_flows_lower_effort();
    w.ex.settle();
    assert_eq!(w.last_toast(), "Effort set to Low");
    assert_eq!(
        w.bridge.lock().analysis.changes,
        [AnalysisSettingChange::Effort(Effort::Low)]
    );
    assert_eq!(
        w.prepares().len(),
        2,
        "prepared again with the saved effort"
    );
    assert_eq!(
        w.st().analysis.settings.as_ref().unwrap().effort,
        Effort::Low
    );
}

#[test]
fn a_folder_tab_never_calls_the_bridge_for_flows() {
    let w = world();
    w.bridge.lock().open_result = Some(Err(bridge_error("NotARepository", "Not a git repository")));
    w.ex.run(w.store.open_repository("/home/ana/art"));
    w.ex.settle();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
    w.store.show_architecture();
    w.ex.settle();
    w.store.set_arch_diagram(Diagram::Flows);
    w.ex.settle();
    w.find();
    assert_eq!(w.last_toast(), FLOWS_NEEDS_GIT_TEXT);
    assert!(w.calls().is_empty(), "no cached lookup, no prepare");
    let card = flows_card(&w.st(), &w.view()).unwrap();
    assert_eq!(card.lines, [FLOWS_NEEDS_GIT_TEXT]);
    assert!(card.actions.is_empty());
}

#[test]
fn the_tab_shows_a_result_found_earlier_without_sending_anything() {
    let w = world();
    let made = utc_millis(2026, 12, 9, 11, 0);
    w.bridge.lock().architecture.flows.cached = Some(ArchCachedFlows {
        result: fake_flows(),
        made_at_ms: made,
        left_out: 1,
    });
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    w.store.show_architecture();
    w.ex.settle();
    assert!(
        w.calls().is_empty(),
        "looked up only when the Flows tab opens"
    );
    w.store.set_arch_diagram(Diagram::Flows);
    w.ex.settle();
    assert_eq!(w.calls(), ["cached"]);
    let v = w.view();
    assert!(matches!(v.flows.status, FlowsStatus::Ready(_)));
    assert_eq!(v.flows.found_at_ms, Some(made));
    assert_eq!(
        result_lines(&v),
        [
            "Found on 9 Dec 2026.",
            "1 flow was left out because parts of it no longer exist."
        ]
    );
    assert_eq!(v.flows.layout.as_deref().unwrap().title, "Checkout");
    // Opening the tab again looks up nothing.
    w.store.set_arch_diagram(Diagram::Containers);
    w.store.set_arch_diagram(Diagram::Flows);
    w.ex.settle();
    assert_eq!(w.calls(), ["cached"]);
    assert!(w.runs().is_empty());
}

#[test]
fn the_flows_enter_the_shown_model_and_the_saved_document_and_survive_a_refresh() {
    let w = found();
    let checkout = ElementId::flow("checkout");
    let emails = ElementId::flow("order-emails");
    let has = |w: &World, id: &ElementId| {
        w.view()
            .model
            .as_deref()
            .is_some_and(|m| m.flows.iter().any(|f| f.id == *id))
    };
    assert!(has(&w, &checkout) && has(&w, &emails));
    assert!(
        w.view()
            .raw
            .as_deref()
            .unwrap()
            .flows
            .iter()
            .all(|f| f.id != checkout),
        "the discovered model is kept as it was"
    );
    w.store.save_architecture();
    w.ex.settle();
    let saved = w.bridge.lock().architecture.saves.clone();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].1.model.flows.iter().any(|f| f.id == checkout));
    assert!(saved[0].1.model.flows.iter().any(|f| f.id == emails));
    // A new discovery where SendGrid is gone keeps the flows whose parts still exist.
    let sendgrid = ElementId::external_product("sendgrid");
    let mut model = demo_model();
    model.externals.retain(|x| x.id != sendgrid);
    model
        .relations
        .retain(|r| r.from != sendgrid && r.to != sendgrid);
    let discovery = crate::architecture::ArchDiscovery {
        model: Arc::new(model),
        ..fake_discovery()
    };
    w.bridge
        .lock()
        .architecture
        .discoveries
        .insert(SHOP.to_owned(), Ok(discovery));
    w.store.refresh_architecture();
    w.ex.settle();
    assert!(has(&w, &checkout), "its parts still exist");
    assert!(!has(&w, &emails), "it sent through SendGrid");
}

#[test]
fn the_two_purposes_never_share_a_dialog() {
    let w = flows_tab();
    // The analysis asks first.
    w.store.select_wip();
    w.store.analyse();
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::AnalysisConsent));
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Consent(_)));
    w.find();
    assert_eq!(w.last_toast(), ONE_CONSENT_TEXT);
    assert!(w.prepares().is_empty());
    assert_eq!(w.st().modal, Some(Modal::AnalysisConsent));
    assert_eq!(
        consent_request(&w.st()).unwrap().purpose,
        ConsentPurpose::Change
    );
    w.store.close_modal();
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Idle));
    // Now flows ask; the analysis is refused while they wait.
    w.find();
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    let analysis_prepares = w.bridge.lock().analysis.prepares.len();
    w.store.analyse();
    w.ex.settle();
    assert_eq!(w.last_toast(), ONE_CONSENT_TEXT);
    assert_eq!(w.bridge.lock().analysis.prepares.len(), analysis_prepares);
    assert_eq!(w.st().modal, Some(Modal::FlowsConsent));
    assert_eq!(
        consent_request(&w.st()).unwrap().purpose,
        ConsentPurpose::Flows
    );
    // Escape closes the one that is open.
    assert!(w.store.close_all_overlays());
    assert_eq!(w.view().flows.status, FlowsStatus::Idle);
    assert!(w.bridge.lock().analysis.runs.is_empty());
    assert!(w.runs().is_empty());
}

#[test]
fn on_the_flows_tab_a_participant_under_the_pointer_or_the_keyboard_lights_its_messages() {
    let w = found();
    let built = w.store.flow_layouts_built();
    w.store.set_arch_hover(Some(db()));
    let v = w.view();
    assert_eq!(v.hover, Some(db()), "a participant is kept");
    let layout = v.flows.layout.clone().unwrap();
    let hl = sequence_highlight(&v, &layout).unwrap();
    assert_eq!(hl.participant, layout.participant_of(&db()));
    assert_eq!(hl.lit, [2, 5]);
    // An id that is no participant of the drawn flow is dropped.
    w.store
        .set_arch_hover(Some(ElementId::external_product("sendgrid")));
    assert_eq!(w.view().hover, None);
    w.store
        .set_arch_hover(Some(ElementId::container("services/worker", "worker")));
    assert_eq!(w.view().hover, None);
    // The keyboard's participant, while the canvas has the focus.
    w.store.set_arch_canvas_focus(true);
    w.store.set_arch_cursor(Some(api()));
    let v = w.view();
    assert_eq!(v.cursor, Some(api()));
    let hl = sequence_highlight(&v, &layout).unwrap();
    assert_eq!(hl.participant, layout.participant_of(&api()));
    w.store
        .set_arch_cursor(Some(ElementId::external_product("sendgrid")));
    assert_eq!(w.view().cursor, None);
    assert_eq!(
        w.store.flow_layouts_built(),
        built,
        "nothing is laid out again"
    );
}

#[test]
fn a_message_is_selected_and_reached_by_the_keyboard_and_wakes_the_dots() {
    let w = found();
    let built = w.store.flow_layouts_built();
    let since = w.view().flow_since_ms;
    w.tick(500);
    // A block's row is not a message.
    w.store.select_flow_step(Some(4));
    assert_eq!(w.view().flows.step, None);
    assert_eq!(w.view().flow_since_ms, since, "nothing changed, no touch");
    w.store.select_flow_step(Some(3));
    let v = w.view();
    assert_eq!(v.flows.step, Some(3));
    assert_eq!(v.flow_since_ms, w.store.now_ms(), "the dots wake");
    assert!(v.flow_since_ms > since);
    let layout = v.flows.layout.clone().unwrap();
    assert_eq!(sequence_highlight(&v, &layout).unwrap().lit, [3]);
    // The keyboard: from none to the first message, over the block's rows, stopping at the ends.
    w.store.set_arch_canvas_focus(true);
    w.store.set_arch_cursor(Some(api()));
    w.tick(100);
    w.store.move_flow_step(Move::Down);
    let v = w.view();
    assert_eq!(v.flows.step_cursor, Some(0));
    assert_eq!(v.cursor, None, "one keyboard place at a time");
    assert_eq!(v.flow_since_ms, w.store.now_ms());
    assert_eq!(sequence_highlight(&v, &layout).unwrap().lit, [0]);
    w.store.move_flow_step(Move::Up);
    assert_eq!(w.view().flows.step_cursor, Some(0), "stops at the first");
    for _ in 0..3 {
        w.store.move_flow_step(Move::Down);
    }
    assert_eq!(w.view().flows.step_cursor, Some(3));
    w.store.move_flow_step(Move::Down);
    assert_eq!(
        w.view().flows.step_cursor,
        Some(5),
        "the block's start is passed over"
    );
    for _ in 0..10 {
        w.store.move_flow_step(Move::Down);
    }
    assert_eq!(w.view().flows.step_cursor, Some(10), "stops at the last");
    w.store.move_flow_step(Move::Up);
    w.store.move_flow_step(Move::Up);
    w.store.move_flow_step(Move::Up);
    assert_eq!(
        w.view().flows.step_cursor,
        Some(6),
        "the block's end is passed over"
    );
    // A participant for the keyboard lets the message go.
    w.store.set_arch_cursor(Some(api()));
    assert_eq!(w.view().flows.step_cursor, None);
    assert_eq!(
        w.store.flow_layouts_built(),
        built,
        "nothing is laid out again"
    );
    // Another flow clears both.
    w.store.move_flow_step(Move::Down);
    w.store.set_arch_flow(1);
    let v = w.view();
    assert_eq!((v.flows.step, v.flows.step_cursor), (None, None));
    assert_eq!(v.flows.layout.as_deref().unwrap().title, "Order emails");
    assert_eq!(w.store.flow_layouts_built(), built + 1);
}

#[test]
fn the_demo_shows_two_hand_written_flows_without_a_bridge() {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock),
        bridge: None,
        spawn: ex.spawner(),
    });
    store.show_architecture();
    store.set_arch_diagram(Diagram::Flows);
    ex.settle();
    let s = store.state();
    let v = s.active_architecture().unwrap();
    assert!(v.repository);
    let layout = v.flows.layout.as_deref().unwrap();
    assert_eq!(layout.title, "From a tag to production", "before a result");
    drop(s);
    store.find_flows();
    ex.settle();
    let s = store.state();
    let v = s.active_architecture().unwrap();
    let FlowsStatus::Ready(r) = &v.flows.status else {
        panic!("ready: {:?}", v.flows.status);
    };
    assert_eq!(**r, demo_flows());
    assert_eq!(s.modal, None, "no consent: nothing is sent");
    let layout = v.flows.layout.as_deref().unwrap();
    assert_eq!(layout.title, "Checkout");
    assert!(
        layout.rows.iter().any(|r| r.text == "if payment fails"),
        "a failure branch"
    );
    assert_eq!(
        crate::architecture::since_label(v),
        "Since: 30 days ago · 4 changes",
        "the flows from Claude are no changes"
    );
}
