//! Port of `remote/composite.test.ts`.

use std::sync::{Arc, Mutex};

use futures_lite::future::block_on;
use gitaverse_kernel::{CancellationToken, ErrorCode, Message};
use serde_json::json;

use super::*;

fn failure(code: ErrorCode) -> AppError {
    AppError::new(code, Message::new("x", "x"))
}

type Ran = Arc<Mutex<Vec<String>>>;

fn step<'a>(
    name: &'static str,
    r: impl Fn() -> Result<Value> + Send + Sync + 'a,
    ran: &Ran,
) -> CompositeStep<'a> {
    let ran = Arc::clone(ran);
    CompositeStep::new(name, move |_o: &CallOptions| {
        ran.lock().unwrap().push(name.to_owned());
        let out = r();
        Box::pin(async move { out })
    })
}

fn ran_of(ran: &Ran) -> Vec<String> {
    ran.lock().unwrap().clone()
}

#[test]
fn runs_every_step_and_reports_completed() {
    let ran = Ran::default();
    let c = CompositeCommand::new(
        "c",
        vec![
            step("a", || Ok(json!(1)), &ran),
            step("b", || Ok(json!("two")), &ran),
        ],
    );
    assert_eq!(c.name, "c");
    assert_eq!(
        block_on(c.run(&CallOptions::default())).unwrap(),
        CompositeResult {
            status: CompositeStatus::Completed,
            steps: vec![
                CompositeStepOutcome::Ok {
                    name: "a".to_owned(),
                    value: json!(1)
                },
                CompositeStepOutcome::Ok {
                    name: "b".to_owned(),
                    value: json!("two")
                },
            ],
        }
    );
    assert_eq!(ran_of(&ran), ["a", "b"]);
}

#[test]
fn returns_the_first_step_error_unchanged_when_nothing_was_done() {
    let ran = Ran::default();
    let e = failure(ErrorCode::NothingToCommit);
    let err = e.clone();
    let r = block_on(
        CompositeCommand::new(
            "c",
            vec![
                step("a", move || Err(err.clone()), &ran),
                step("b", || Ok(json!(2)), &ran),
            ],
        )
        .run(&CallOptions::default()),
    );
    assert_eq!(r.unwrap_err(), e);
    assert_eq!(ran_of(&ran), ["a"]);
}

#[test]
fn keeps_earlier_steps_and_skips_later_ones_when_a_middle_step_fails_partial() {
    let ran = Ran::default();
    let e = failure(ErrorCode::AuthFailed);
    let err = e.clone();
    let r = block_on(
        CompositeCommand::new(
            "c",
            vec![
                step("commit", || Ok(json!("oid")), &ran),
                step("push", move || Err(err.clone()), &ran),
                step("notify", || Ok(json!(true)), &ran),
            ],
        )
        .run(&CallOptions::default()),
    )
    .unwrap();
    assert_eq!(
        r,
        CompositeResult {
            status: CompositeStatus::Partial,
            steps: vec![
                CompositeStepOutcome::Ok {
                    name: "commit".to_owned(),
                    value: json!("oid")
                },
                CompositeStepOutcome::Failed {
                    name: "push".to_owned(),
                    error: e
                },
                CompositeStepOutcome::Skipped {
                    name: "notify".to_owned()
                },
            ],
        }
    );
    assert_eq!(ran_of(&ran), ["commit", "push"]);
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json["status"], "partial");
    assert_eq!(json["steps"][1]["status"], "failed");
    assert_eq!(r.steps[2].name(), "notify");
}

#[test]
fn skips_the_remaining_steps_once_the_signal_aborted_after_the_first_step() {
    let ran = Ran::default();
    let cancel = CancellationToken::new();
    let first = cancel.clone();
    let r = block_on(
        CompositeCommand::new(
            "c",
            vec![
                step(
                    "a",
                    move || {
                        first.cancel();
                        Ok(json!(1))
                    },
                    &ran,
                ),
                step("b", || Ok(json!(2)), &ran),
            ],
        )
        .run(&CallOptions::with_cancel(cancel)),
    )
    .unwrap();
    assert_eq!(r.status, CompositeStatus::Partial);
    assert_eq!(
        r.steps[1],
        CompositeStepOutcome::Skipped {
            name: "b".to_owned()
        }
    );
    assert_eq!(ran_of(&ran), ["a"]);
}

#[test]
fn an_empty_composite_completes() {
    assert_eq!(
        block_on(CompositeCommand::new("none", Vec::new()).run(&CallOptions::default())).unwrap(),
        CompositeResult {
            status: CompositeStatus::Completed,
            steps: Vec::new(),
        }
    );
}
