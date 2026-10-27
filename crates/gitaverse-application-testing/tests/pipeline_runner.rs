//! `PipelineRunner` (feature `commands`): the command pipeline as a scenario `CommandRunner`.
//! TS has no such adapter (M-18 bound its own runner in each harness); this checks the one the
//! Rust crate offers.

#![allow(
    clippy::unwrap_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::sync::Arc;

use gitaverse_application_testing::commands::{HarnessOptions, make_harness};
use gitaverse_application_testing::{CommandRunner, CommandSpec, PipelineRunner};
use gitaverse_kernel::{CallOptions, ErrorCode};
use serde_json::json;

#[test]
fn runs_undoes_and_redoes_through_the_pipeline_with_json_results() {
    smol::block_on(async {
        let h = make_harness(HarnessOptions::default()).await;
        let runner: Arc<dyn CommandRunner> = Arc::new(PipelineRunner {
            session: Arc::clone(&h.session),
            executor: Arc::clone(&h.executor),
            journal: Arc::clone(&h.journal),
        });
        let o = CallOptions::default();
        let before = h.fake.head_oid();
        let ran = runner
            .run(
                &CommandSpec::new(
                    "commit",
                    json!({ "message": "m", "files": { "x.txt": "x" } }),
                ),
                &o,
            )
            .await
            .unwrap();
        assert!(
            ran.get("journalEntryId")
                .is_some_and(serde_json::Value::is_string),
            "{ran}"
        );
        assert_ne!(h.fake.head_oid(), before);
        runner.undo(&o).await.unwrap();
        assert_eq!(h.fake.head_oid(), before);
        runner.redo(&o).await.unwrap();
        assert_ne!(h.fake.head_oid(), before);
        let e = runner
            .run(&CommandSpec::new("no.such.command", json!({})), &o)
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        h.dispose().await;
    });
}
