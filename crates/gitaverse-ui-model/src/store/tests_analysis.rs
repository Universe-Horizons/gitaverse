//! "Analyse with Claude" in the store (Rust addition, ADR-0007): the demo boards offline, the
//! prepare → consent → run flow over a fake bridge, asking again, cancel, failure cards,
//! single flight, cached results, marks, revealing claims, the tab slice and the API key.

use std::sync::Arc;
use std::time::Duration;

use gitaverse_kernel::Secret;
use gitaverse_testing::FakeClock;

use crate::analysis::{
    AnalysisError, AnalysisErrorKind, AnalysisSettingChange, AnalysisTarget, Effort, Mark, Phase,
    TourPos, Usage, tour_flat,
};
use crate::bridge::GitBridge;
use crate::demo::{DEMO_NOW, analysis_for};
use crate::state::{AnalysisStatus, AppState, Board, FileArea, Modal};
use crate::store::{AppStore, StoreDeps, WIP_LOOKUP_MS};
use crate::test_support::{FakeBridge, ManualExecutor, oid};
use crate::types::FileChange;

const SHOP: &str = "/home/ana/code/shop";

struct World {
    clock: FakeClock,
    ex: ManualExecutor,
    store: Arc<AppStore>,
    bridge: Option<Arc<FakeBridge>>,
}

fn world(bridge: Option<Arc<FakeBridge>>) -> World {
    let clock = FakeClock::starting_at(
        Duration::from_millis(u64::try_from(DEMO_NOW).unwrap()),
        Duration::ZERO,
    );
    let ex = ManualExecutor::new();
    let store = AppStore::new(StoreDeps {
        clock: Arc::new(clock.clone()),
        bridge: bridge.as_ref().map(|b| Arc::clone(b) as Arc<dyn GitBridge>),
        spawn: ex.spawner(),
    });
    World {
        clock,
        ex,
        store,
        bridge,
    }
}

fn shop() -> World {
    let w = world(Some(FakeBridge::new()));
    w.ex.run(w.store.open_repository(SHOP));
    w.ex.settle();
    w
}

impl World {
    fn st(&self) -> Arc<AppState> {
        self.store.state()
    }

    fn bridge(&self) -> &FakeBridge {
        self.bridge.as_deref().expect("a bridge")
    }

    fn calls(&self) -> Vec<&'static str> {
        self.bridge().lock().analysis.calls.clone()
    }

    fn analyse(&self) {
        self.store.analyse();
        self.ex.settle();
    }
}

#[test]
fn the_demo_shows_every_board_offline_with_no_bridge() {
    let w = world(None);
    w.store.select_wip();
    w.analyse();
    let st = w.st();
    let AnalysisStatus::Ready(a) = &st.analysis.status else {
        panic!("{:?}", st.analysis.status);
    };
    assert!(matches!(a.target, AnalysisTarget::Wip(_)));
    assert_eq!(st.analysis.board, Board::Impact, "the boards open");
    assert!(st.analysis.announce.starts_with("Analysis ready: "));
    assert!(st.analysis.announce.ends_with(", 1 dropped"));
    // Every board's data is there.
    assert_ne!(a.ledger.changed.len(), 0);
    assert_ne!(a.tour.chapters.len(), 0);
    w.ex.run(w.store.load_analysis_settings());
    assert_eq!(
        w.st()
            .analysis
            .key_status
            .as_ref()
            .map(crate::analysis::KeyStatus::describe),
        Some("Demo: no key needed".to_owned())
    );
    // A demo commit too.
    let id = w.st().commits.iter().last().unwrap().id.clone();
    w.store.select(&id);
    w.analyse();
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Ready(_)));
}

#[test]
fn prepare_consent_run_ready_then_no_consent_the_second_time() {
    let w = shop();
    w.store.select_wip();
    w.analyse();
    let st = w.st();
    assert!(matches!(st.analysis.status, AnalysisStatus::Consent(_)));
    assert_eq!(st.modal, Some(Modal::AnalysisConsent));
    assert_eq!(w.calls(), ["prepare"], "nothing sent before consent");
    w.store.confirm_consent();
    w.ex.settle();
    let st = w.st();
    assert!(
        matches!(st.analysis.status, AnalysisStatus::Ready(_)),
        "{:?}",
        st.analysis.status
    );
    assert_eq!(st.modal, None);
    assert_eq!(
        w.bridge().lock().analysis.runs,
        [("0a1b2c".to_owned(), true)]
    );
    // The marks of the result are read.
    assert!(w.calls().contains(&"marks"));

    // Again: the recorded consent covers it.
    w.store.update(|s| {
        s.analysis.status = AnalysisStatus::Idle;
        true
    });
    w.analyse();
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Ready(_)));
    assert_eq!(w.st().modal, None);
    assert_eq!(w.bridge().lock().analysis.runs.len(), 2);
    assert!(!w.bridge().lock().analysis.runs[1].1);
}

#[test]
fn consent_is_asked_again_with_its_reasons_after_a_model_change() {
    let w = shop();
    w.store.select_wip();
    w.analyse();
    w.store.confirm_consent();
    w.ex.settle();
    w.bridge().lock().analysis.model = Some("claude-other".to_owned());
    w.store.update(|s| {
        s.analysis.status = AnalysisStatus::Idle;
        true
    });
    w.analyse();
    let st = w.st();
    let AnalysisStatus::Consent(plan) = &st.analysis.status else {
        panic!("asked again");
    };
    assert_eq!(
        plan.consent.again_text().as_deref(),
        Some("Model changed; 1 new file since last time")
    );
}

#[test]
fn preview_loads_the_prompt_and_runs_nothing_and_exclusions_are_sent() {
    let w = shop();
    w.store.select_wip();
    w.analyse();
    w.store.preview_prompt();
    w.ex.settle();
    assert!(
        w.st()
            .analysis
            .preview
            .as_deref()
            .unwrap()
            .starts_with("<gitaverse-data")
    );
    assert_eq!(w.bridge().lock().analysis.runs.len(), 0);
    w.store.toggle_exclude("README.md");
    w.ex.settle();
    let st = w.st();
    let AnalysisStatus::Consent(plan) = &st.analysis.status else {
        panic!("still asking");
    };
    assert_eq!(plan.included.len(), 1);
    assert_eq!(st.analysis.preview, None, "a new plan, a new preview");
    let prepares = w.bridge().lock().analysis.prepares.clone();
    assert_eq!(prepares.last().unwrap().1, ["README.md"]);
    // Cancel sends nothing.
    w.store.close_modal();
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Idle));
    assert_eq!(w.bridge().lock().analysis.runs.len(), 0);
    assert_eq!(w.st().analysis.announce, "Nothing was sent");
}

#[test]
fn analyse_while_running_is_a_no_op_and_cancel_after_sending_says_it_may_be_charged() {
    let w = shop();
    w.bridge().lock().analysis.consented = true;
    w.bridge().lock().analysis.hold_run = true;
    w.store.select_wip();
    w.analyse();
    assert!(matches!(
        w.st().analysis.status,
        AnalysisStatus::Running { .. }
    ));
    w.analyse();
    assert_eq!(w.bridge().lock().analysis.runs.len(), 1, "single flight");
    assert_eq!(w.calls().iter().filter(|c| **c == "prepare").count(), 1);
    w.bridge()
        .emit_analysis_progress("r1", "0a1b2c", Phase::Waiting);
    let st = w.st();
    assert!(matches!(
        st.analysis.status,
        AnalysisStatus::Running {
            phase: Some(Phase::Waiting),
            ..
        }
    ));
    assert_eq!(st.analysis.announce, "Waiting for Claude");
    w.store.cancel_analysis();
    let st = w.st();
    assert!(matches!(st.analysis.status, AnalysisStatus::Idle));
    assert!(st.analysis.cancelled_after_send);
    assert!(st.analysis.announce.contains("may still be charged"));
    let token = w.bridge().lock().tokens_of("analysisRun");
    assert!(token[0].is_cancelled());
    // The held answer arrives late and is dropped.
    w.bridge().release_run(0);
    w.ex.settle();
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Idle));
}

#[test]
fn cancel_before_sending_says_nothing_was_sent() {
    let w = shop();
    w.bridge().lock().analysis.consented = true;
    w.bridge().lock().analysis.hold_run = true;
    w.store.select_wip();
    w.analyse();
    w.store.cancel_analysis();
    let st = w.st();
    assert!(!st.analysis.cancelled_after_send);
    assert_eq!(st.analysis.announce, "Cancelled. Nothing was sent.");
}

#[test]
fn failures_become_cards_with_their_facts_and_retry_lowers_the_effort() {
    let w = shop();
    w.bridge().lock().analysis.consented = true;
    let mut cut = AnalysisError::new(
        AnalysisErrorKind::CutOff,
        "The answer was cut off at the output limit and was not used.",
    );
    cut.usage = Some(Usage {
        input: 100,
        output: 16_000,
        ..Usage::default()
    });
    cut.cost_usd = Some(0.32);
    w.bridge().lock().analysis.next_run = Some(Err(cut));
    w.store.select_wip();
    w.analyse();
    let st = w.st();
    let AnalysisStatus::Failed(e) = &st.analysis.status else {
        panic!("{:?}", st.analysis.status);
    };
    assert_eq!(e.kind(), AnalysisErrorKind::CutOff);
    assert_eq!(e.cost_usd, Some(0.32));
    assert!(st.analysis.announce_error);
    w.store.retry_lower_effort();
    w.ex.settle();
    let b = w.bridge().lock().clone();
    assert_eq!(
        b.analysis.changes,
        [AnalysisSettingChange::Effort(Effort::Low)]
    );
    assert_eq!(b.analysis.runs.len(), 2, "a new run after the retry");
    // A secret in the prompt: nothing sent, the source and rule shown.
    let w = shop();
    let mut secret = AnalysisError::new(AnalysisErrorKind::SecretInPrompt, "Not sent");
    secret.source = Some("commit message".to_owned());
    secret.rule = Some("anthropic-key".to_owned());
    w.bridge().lock().analysis.next_prepare = Some(Err(secret));
    w.store.select_wip();
    w.analyse();
    let st = w.st();
    let AnalysisStatus::Failed(e) = &st.analysis.status else {
        panic!("failed");
    };
    assert_eq!(e.rule.as_deref(), Some("anthropic-key"));
    assert_eq!(w.bridge().lock().analysis.runs.len(), 0);
}

#[test]
fn rerun_excluding_sends_the_exclusion() {
    let w = shop();
    w.bridge().lock().analysis.consented = true;
    w.bridge().lock().analysis.next_run = Some(Err(AnalysisError::new(
        AnalysisErrorKind::Refused,
        "declined",
    )));
    w.store.select_wip();
    w.analyse();
    w.store.rerun_excluding("src/cart.ts");
    w.ex.settle();
    let prepares = w.bridge().lock().analysis.prepares.clone();
    assert_eq!(prepares.last().unwrap().1, ["src/cart.ts"]);
}

#[test]
fn disabled_analysis_states_its_reason_and_sends_nothing() {
    let w = shop();
    w.store.update(|s| {
        s.analysis.settings = Some(crate::analysis::AnalysisSettings {
            enabled_repo: Some(false),
            ..Default::default()
        });
        true
    });
    w.store.select_wip();
    w.analyse();
    assert_eq!(w.calls().len(), 0);
    let toast = w.st().toasts.last().cloned().unwrap();
    assert!(toast.msg.contains("turned off for this repository"));
}

#[test]
fn a_cached_commit_result_shows_on_selection_without_a_run() {
    let w = shop();
    let files = vec![FileChange {
        p: "src/palette/rank.ts".to_owned(),
        s: crate::types::FileStatus::Modified,
    }];
    let cached = analysis_for(&files, AnalysisTarget::Commit(oid(4))).unwrap();
    w.bridge().lock().analysis.cached_commit = Some(cached);
    w.store.select(&oid(4));
    w.ex.settle();
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Ready(_)));
    assert!(w.calls().contains(&"cachedCommit"));
    assert!(!w.calls().contains(&"run"));
    assert_eq!(
        w.st().analysis.board,
        Board::Diff,
        "a lookup opens no board"
    );
}

#[test]
fn working_copy_lookups_wait_for_a_board_and_never_follow_watcher_events() {
    let w = shop();
    w.store.select(&oid(4));
    w.store.select_wip();
    w.ex.settle();
    w.bridge().emit_changed("r1");
    w.ex.settle();
    w.clock.advance_ms(WIP_LOOKUP_MS * 2);
    w.ex.settle();
    assert!(!w.calls().contains(&"cachedWip"));
    w.store.set_board(Board::Ledger);
    w.store.set_board(Board::Tour);
    w.store.set_board(Board::Impact);
    w.ex.settle();
    assert!(!w.calls().contains(&"cachedWip"), "debounced");
    w.clock.advance_ms(WIP_LOOKUP_MS);
    w.ex.settle();
    assert_eq!(
        w.calls().iter().filter(|c| **c == "cachedWip").count(),
        1,
        "one lookup after the debounce"
    );
}

#[test]
fn marks_are_never_preset_and_are_saved_through_the_bridge() {
    let w = shop();
    w.bridge().lock().analysis.consented = true;
    w.store.select_wip();
    w.analyse();
    let st = w.st();
    assert_eq!(st.analysis.marks.len(), 0);
    let a = st.analysis.shown().cloned().unwrap();
    let claim = a.ledger.changed[0].claim_id.to_string();
    w.store.set_mark(&claim, Mark::LooksRight);
    w.ex.settle();
    assert_eq!(w.st().analysis.marks.get(&claim), Some(&Mark::LooksRight));
    w.store.set_mark(&claim, Mark::LooksRight);
    w.ex.settle();
    assert_eq!(
        w.st().analysis.marks.get(&claim),
        None,
        "pressing again clears it"
    );
    let marks = w.bridge().lock().analysis.marks.clone();
    assert_eq!(marks.len(), 2);
    assert_eq!(marks[1].2, Mark::None);
}

#[test]
fn revealing_a_hunk_selects_its_file_and_lines_and_a_candidate_opens_its_popover() {
    let w = world(None);
    w.store.select_wip();
    w.analyse();
    let a = w.st().analysis.shown().cloned().unwrap();
    let h = a.tour.chapters[0].steps[0].hunk.clone();
    w.store.reveal_claim(&h);
    let st = w.st();
    assert_eq!(st.analysis.board, Board::Diff);
    let f = st.sel_file.clone().unwrap();
    let (path, _, start, end) = w.store.revealed().unwrap();
    assert_eq!(&*path, f.p.as_str());
    assert!(start <= end);
    let before = st.sel_file.clone();
    w.store.reveal_claim("D1");
    let st = w.st();
    assert_eq!(st.analysis.board, Board::Impact);
    assert_eq!(st.analysis.candidate.as_deref(), Some("D1"));
    assert_eq!(st.sel_file, before, "the diff selection stays");
}

#[test]
fn the_tour_moves_and_the_slice_keeps_board_and_position() {
    let w = world(None);
    w.store.select_wip();
    w.analyse();
    let a = w.st().analysis.shown().cloned().unwrap();
    let flat = tour_flat(&a.tour);
    w.store.set_board(Board::Tour);
    w.store.tour_next();
    assert_eq!(w.st().analysis.tour_pos, flat[1]);
    w.store.tour_prev();
    w.store.tour_prev();
    assert_eq!(w.st().analysis.tour_pos, flat[0]);
    w.store.tour_goto(flat[1]);
    // Another tab and back: the board and the position come back; the result reloads.
    w.store.new_tab();
    assert_eq!(w.st().analysis.board, Board::Diff);
    w.store.activate_tab(0);
    let st = w.st();
    assert_eq!(st.analysis.board, Board::Tour);
    assert_eq!(st.analysis.tour_pos, flat[1]);
    assert!(matches!(st.analysis.status, AnalysisStatus::Idle));
    let _ = TourPos::default();
}

#[test]
fn the_api_key_goes_to_the_bridge_and_never_into_the_state() {
    const SENTINEL: &str = "sk-ant-sentinel-store-0000000000000000";
    let w = shop();
    w.store.open_analysis_settings();
    w.ex.settle();
    assert_eq!(w.st().modal, Some(Modal::AnalysisSettings));
    w.store.save_api_key(Secret::unregistered(SENTINEL));
    w.ex.settle();
    assert!(w.bridge().lock().analysis.key_set);
    let st = w.st();
    assert!(st.analysis.key_saved);
    assert!(!format!("{st:?}").contains(SENTINEL));
    assert!(!format!("{:?}", w.bridge().lock().clone()).contains(SENTINEL));
}

#[test]
fn settings_changes_are_saved_and_a_switch_off_offers_to_clear_the_cache() {
    let w = shop();
    w.bridge().lock().analysis.cache_count = 3;
    w.store
        .set_analysis_setting(AnalysisSettingChange::EnabledRepo(false));
    w.ex.settle();
    assert_eq!(
        w.st().analysis.settings.as_ref().unwrap().enabled_repo,
        Some(false)
    );
    w.bridge().emit_cache_offer();
    w.ex.settle();
    assert_eq!(w.st().analysis.cache_offer, Some(3));
    w.store.answer_cache_offer(true);
    w.ex.settle();
    assert_eq!(w.st().analysis.cache_offer, None);
    assert!(w.calls().contains(&"clearCache"));
}

#[test]
fn the_demo_never_calls_the_bridge_for_analysis() {
    // A store with a bridge but on the demo tab never asks it: demo tabs have no repository.
    let w = world(Some(FakeBridge::new()));
    w.store.open_demo();
    w.ex.settle();
    w.store.select_wip();
    w.analyse();
    w.store.set_board(Board::Ledger);
    w.clock.advance_ms(WIP_LOOKUP_MS * 2);
    w.ex.settle();
    assert_eq!(w.calls().len(), 0);
    assert!(matches!(w.st().analysis.status, AnalysisStatus::Ready(_)));
    let _ = FileArea::Staged;
}
