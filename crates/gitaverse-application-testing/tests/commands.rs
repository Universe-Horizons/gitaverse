//! Port of `commands.test.ts`: the runner of a session without a pipeline.

#![allow(
    clippy::unwrap_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use gitaverse_application_testing::{CommandSpec, no_command_runner};
use gitaverse_kernel::{CallOptions, ErrorCode};
use serde_json::json;

#[test]
fn no_command_runner_answers_every_call_with_unsupported_and_names_the_command() {
    smol::block_on(async {
        let runner = no_command_runner();
        let o = CallOptions::default();
        let run = runner.run(&CommandSpec::new("commit", json!({})), &o).await;
        let undo = runner.undo(&o).await;
        let redo = runner.redo(&o).await;
        for r in [&run, &undo, &redo] {
            assert_eq!(r.as_ref().unwrap_err().code(), ErrorCode::Unsupported);
        }
        assert!(run.unwrap_err().message().fallback.contains("commit"));
    });
}

#[test]
fn command_spec_serialises_its_type_as_the_ts_key() {
    let spec = CommandSpec::new("branch.create", json!({ "name": "x" }));
    assert_eq!(
        serde_json::to_value(&spec).unwrap(),
        json!({ "type": "branch.create", "params": { "name": "x" } })
    );
}
