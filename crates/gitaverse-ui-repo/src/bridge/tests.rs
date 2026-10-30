//! The bridge without a core: the start-up states of `ensureService`, the window half and the
//! event mapping of `electron/main.ts` (Rust tests; TS had no unit test of `main.ts`).

#![allow(
    clippy::assert_is_empty,
    reason = "tests: the assertions read as the TS ones"
)]

use std::sync::Arc;

use futures_lite::future;
use gitaverse_api_remote::{ProgressMessageDto, ProgressMeterDto};
use gitaverse_ports::ProgressSource;
use gitaverse_ui_model::{BridgeEvent, ChangedAreas, CredentialAnswer, GitBridge};

use super::*;

fn o() -> CallOptions {
    CallOptions::default()
}

fn failed() -> RepoBridge {
    let b = RepoBridge::new(Arc::new(NoWindow));
    b.fail("git was not found");
    b
}

#[test]
fn a_core_that_could_not_start_answers_unavailable() {
    let b = failed();
    let e = future::block_on(b.recents(o())).unwrap_err();
    assert_eq!(e.code, "Unavailable");
    assert_eq!(
        e.message,
        "The Git engine could not start: git was not found"
    );
    let e = future::block_on(b.open("/x".to_owned(), o())).unwrap_err();
    assert_eq!(e.code, "Unavailable");
    // Fire-and-forget calls complete without a core.
    future::block_on(b.close("r1".to_owned(), o()));
    future::block_on(b.respond_credential("q1".to_owned(), CredentialAnswer::Decline, o()));
    assert!(b.service().is_none());
    assert!(format!("{b:?}").contains("failed"));
}

#[test]
fn calls_wait_until_the_core_settles() {
    let b = RepoBridge::new(Arc::new(NoWindow));
    let mut pending = b.refresh("r1".to_owned(), None, o());
    assert!(future::block_on(future::poll_once(&mut pending)).is_none());
    assert!(format!("{b:?}").contains("starting"));
    b.fail("boom");
    let e = future::block_on(pending).unwrap_err();
    assert_eq!(e.message, "The Git engine could not start: boom");
    // Settled once: later outcomes are ignored.
    b.fail("other");
    let e = future::block_on(b.recents(o())).unwrap_err();
    assert_eq!(e.message, "The Git engine could not start: boom");
}

#[test]
fn without_a_window_there_are_no_launch_paths_folders_or_terminal() {
    let b = failed();
    assert!(future::block_on(b.launch_paths()).is_empty());
    assert_eq!(future::block_on(b.pick_folder()), None);
    let e = future::block_on(b.open_terminal("/x".to_owned())).unwrap_err();
    assert_eq!(e, unavailable("No terminal program was found."));
}

#[test]
fn listeners_receive_bridge_events_until_released() {
    let b = failed();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&seen);
    let sub = b.subscribe(Box::new(move |e| lock(&into).push(e.clone())));
    let changed = BridgeEvent::Changed {
        repo_id: "r1".to_owned(),
        generations: None,
        areas: ChangedAreas::ALL,
    };
    b.inner.events.emit(&changed);
    drop(sub);
    b.inner.events.emit(&changed);
    assert_eq!(*lock(&seen), vec![changed]);
}

#[test]
fn the_areas_of_a_change_keep_their_order_and_none_means_all() {
    use gitaverse_domain::ChangeArea;
    assert_eq!(
        changed_areas(&[ChangeArea::Worktree, ChangeArea::Index]),
        ChangedAreas::WORKTREE.union(ChangedAreas::INDEX)
    );
    assert_eq!(changed_areas(&[ChangeArea::Objects]), ChangedAreas::OBJECTS);
    assert_eq!(changed_areas(&[ChangeArea::Refs]), ChangedAreas::REFS);
    assert_eq!(changed_areas(&[]), ChangedAreas::ALL);
    assert!(changed_areas(&[ChangeArea::OpState]).within(ChangedAreas::STATUS));
    assert!(!changed_areas(&[ChangeArea::Head, ChangeArea::Index]).within(ChangedAreas::STATUS));
}

fn meter(repo_id: Option<&str>, percent: Option<u64>, done: bool) -> NetworkProgressPayload {
    NetworkProgressPayload::Progress(ProgressMeterDto {
        op_id: "op1".to_owned(),
        operation: "fetch".to_owned(),
        repo_id: repo_id.map(str::to_owned),
        source: ProgressSource::Remote,
        phase: "receiving".to_owned(),
        title: "Receiving objects".to_owned(),
        current: 2,
        total: Some(5),
        percent,
        bytes: None,
        bytes_per_second: None,
        done,
    })
}

#[test]
fn forwards_the_progress_of_repository_network_operations() {
    let progress = |pct| {
        Some(BridgeEvent::Progress {
            repo_id: "r1".to_owned(),
            label: "Receiving objects".to_owned(),
            pct,
        })
    };
    assert_eq!(
        progress_event(&meter(Some("r1"), Some(40), false)),
        progress(40)
    );
    assert_eq!(
        progress_event(&meter(Some("r1"), None, false)),
        progress(-1)
    );
    assert_eq!(
        progress_event(&meter(Some("r1"), Some(40), true)),
        progress(100)
    );
    assert_eq!(progress_event(&meter(None, Some(40), false)), None);
    let message = NetworkProgressPayload::Message(ProgressMessageDto {
        op_id: "op1".to_owned(),
        operation: "fetch".to_owned(),
        repo_id: Some("r1".to_owned()),
        source: ProgressSource::Remote,
        text: "Counting objects".to_owned(),
    });
    assert_eq!(progress_event(&message), None);
}

#[test]
fn maps_askpass_kinds() {
    assert_eq!(
        credential_kind(AskpassKind::Username),
        CredentialKind::Username
    );
    assert_eq!(
        credential_kind(AskpassKind::Password),
        CredentialKind::Password
    );
    assert_eq!(
        credential_kind(AskpassKind::Passphrase),
        CredentialKind::Passphrase
    );
    assert_eq!(
        credential_kind(AskpassKind::HostKey),
        CredentialKind::HostKey
    );
    assert_eq!(credential_kind(AskpassKind::Other), CredentialKind::Other);
}
