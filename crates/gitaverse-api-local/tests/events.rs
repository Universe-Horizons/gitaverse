//! Port of `src/events.test.ts`: `bridge_events` (scoping by operation, ordering, dropped
//! strays, release).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

use std::sync::{Arc, Mutex};

use gitaverse_api::{EventEmitter, EventScope, EventSink, Payload};
use gitaverse_api_local::bridge_events;
use gitaverse_application::{OpEvent, OpOutcome, OutputStream, Progress, RecordedMessage, Warning};
use gitaverse_kernel::{AppError, ErrorCode, EventBus, Message, Release};
use serde_json::{Value, json};

#[derive(Default)]
struct Sent(Mutex<Vec<(String, Value, Option<String>)>>);

impl EventEmitter for Sent {
    fn emit_payload(&self, event: &str, payload: Payload, scope: EventScope) {
        let json = payload.to_json().expect("payload as JSON");
        self.0
            .lock()
            .unwrap()
            .push((event.to_owned(), json, scope.repo_id));
    }
}

impl Sent {
    fn all(&self) -> Vec<(String, Value, Option<String>)> {
        self.0.lock().unwrap().clone()
    }

    fn names(&self) -> Vec<String> {
        self.all().into_iter().map(|(n, _, _)| n).collect()
    }
}

fn setup() -> (EventBus<OpEvent>, Arc<Sent>, Release) {
    let events = EventBus::new();
    let sent = Arc::new(Sent::default());
    let handle = bridge_events(&events, EventSink::new(Arc::clone(&sent) as _));
    (events, sent, handle)
}

fn description() -> Message {
    Message::new("k", "Do it")
}

fn started(op: &str, repo: &str, op_type: &str) -> OpEvent {
    OpEvent::Started {
        op_id: op.to_owned(),
        repo_id: repo.to_owned(),
        op_type: op_type.to_owned(),
        description: description(),
    }
}

fn output(op: &str, stream: OutputStream, text: &str) -> OpEvent {
    OpEvent::Output {
        op_id: op.to_owned(),
        stream,
        text: text.to_owned(),
    }
}

fn finished(op: &str) -> OpEvent {
    OpEvent::Finished {
        op_id: op.to_owned(),
        result: OpOutcome::Ok,
        error: None,
        warnings: vec![],
    }
}

fn progress(op: &str) -> OpEvent {
    OpEvent::Progress {
        op_id: op.to_owned(),
        progress: Progress::phase("p"),
    }
}

#[test]
fn scopes_output_progress_and_finish_to_the_repository_of_op_started() {
    let (events, sent, _handle) = setup();
    events.emit(&started("o1", "R1", "stage"));
    events.emit(&started("o2", "R2", "tag.create"));
    events.emit(&output("o2", OutputStream::Stdout, "two"));
    events.emit(&progress("o1"));
    events.emit(&finished("o1"));
    events.emit(&OpEvent::JournalChanged {
        repo_id: "R1".to_owned(),
    });
    let scoped: Vec<(String, String)> = sent
        .all()
        .into_iter()
        .map(|(n, _, s)| (n, s.unwrap()))
        .collect();
    let expected = [
        ("op.started", "R1"),
        ("op.started", "R2"),
        ("op.output", "R2"),
        ("op.progress", "R1"),
        ("op.finished", "R1"),
        ("journal.changed", "R1"),
    ]
    .map(|(n, r)| (n.to_owned(), r.to_owned()));
    assert_eq!(scoped, expected);
}

#[test]
fn drops_output_progress_and_finish_of_operations_it_never_saw_start() {
    let (events, sent, _handle) = setup();
    events.emit(&output("ghost", OutputStream::Stderr, "x"));
    events.emit(&progress("ghost"));
    events.emit(&finished("ghost"));
    assert!(sent.all().is_empty());
}

#[test]
fn forgets_an_operation_when_it_finishes() {
    let (events, sent, _handle) = setup();
    events.emit(&started("o1", "R", "stage"));
    events.emit(&finished("o1"));
    events.emit(&output("o1", OutputStream::Stdout, "late"));
    assert_eq!(sent.names(), ["op.started", "op.finished"]);
}

#[test]
fn maps_errors_and_warnings_of_op_finished_to_dtos() {
    let (events, sent, _handle) = setup();
    events.emit(&started("o1", "R", "commit"));
    events.emit(&OpEvent::Finished {
        op_id: "o1".to_owned(),
        result: OpOutcome::Error,
        error: Some(
            AppError::new(ErrorCode::HookRejected, Message::new("h", "declined"))
                .with_detail("hookOutput", "nope"),
        ),
        warnings: vec![Warning::new("w.x", RecordedMessage::new("w", "careful"))],
    });
    let (_, payload, _) = sent.all().remove(1);
    assert_eq!(payload["opId"], json!("o1"));
    assert_eq!(payload["result"], json!("error"));
    assert_eq!(payload["error"]["code"], json!("HookRejected"));
    assert_eq!(payload["error"]["details"]["hookOutput"], json!("nope"));
    assert_eq!(
        payload["warnings"],
        json!([{ "code": "w.x", "message": { "key": "w", "fallback": "careful" } }])
    );
}

#[test]
fn redacts_credentials_in_output_text_hooks_and_git_echo_what_they_are_given() {
    let (events, sent, _handle) = setup();
    events.emit(&started("o", "R", "submodule.add"));
    events.emit(&output(
        "o",
        OutputStream::Stderr,
        "Cloning into 'lib' from https://me:hunter2pass@example.com/lib.git...\n",
    ));
    let (_, payload, _) = sent.all().remove(1);
    let text = payload["text"].as_str().unwrap();
    assert!(!text.contains("hunter2pass"));
    assert!(text.contains("example.com/lib.git"));
}

#[test]
fn keeps_chunk_order_and_does_not_merge_output_chunks() {
    let (events, sent, _handle) = setup();
    events.emit(&started("o", "R", "commit"));
    for t in ["a", "b", "c"] {
        events.emit(&output("o", OutputStream::Stdout, t));
    }
    let texts: Vec<String> = sent
        .all()
        .into_iter()
        .skip(1)
        .map(|(_, p, _)| p["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts, ["a", "b", "c"]);
}

#[test]
fn release_stops_forwarding_and_clears_state() {
    let (events, sent, handle) = setup();
    events.emit(&started("o", "R", "commit"));
    handle.release();
    events.emit(&output("o", OutputStream::Stdout, "x"));
    events.emit(&OpEvent::JournalChanged {
        repo_id: "R".to_owned(),
    });
    assert_eq!(sent.all().len(), 1);
    assert_eq!(events.len(), 0);
}
