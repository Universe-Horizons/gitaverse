//! Port of the `documents` cases of `integrations/support.test.ts`.

use std::sync::Arc;

use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_testing::{DocumentStoreOp, InMemoryDocumentStore};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::*;

/// TS `z.object({ n: z.number() })`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Doc {
    n: f64,
}

impl StoredDocument for Doc {
    fn empty() -> Self {
        Self { n: 0.0 }
    }
}

fn block<T>(f: impl Future<Output = T>) -> T {
    futures_lite::future::block_on(f)
}

#[test]
fn retries_on_stale_and_gives_up_after_the_limit() {
    let store = Arc::new(InMemoryDocumentStore::new());
    store.fail_next(DocumentStoreOp::Write, ErrorCode::Stale);
    let mut calls = 0;
    let r = block(update_document(
        &*store,
        "d",
        |d: Doc| {
            calls += 1;
            Ok((Doc { n: d.n + 1.0 }, d.n + 1.0))
        },
        &CallOptions::default(),
    ));
    assert_eq!(r.unwrap(), 1.0);
    assert_eq!(calls, 2);
    for _ in 0..MAX_WRITE_ATTEMPTS {
        store.fail_next(DocumentStoreOp::Write, ErrorCode::Stale);
    }
    let gave = block(update_document(
        &*store,
        "d",
        |d: Doc| Ok((Doc { n: d.n + 1.0 }, 0)),
        &CallOptions::default(),
    ));
    assert_eq!(gave.unwrap_err().code(), ErrorCode::Stale);
}

#[test]
fn other_write_errors_and_read_errors_pass_through_invalid_data_is_parse_error() {
    let store = Arc::new(InMemoryDocumentStore::new());
    store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    let w = block(update_document(
        &*store,
        "d",
        |_: Doc| Ok((Doc { n: 1.0 }, 0)),
        &CallOptions::default(),
    ));
    assert_eq!(w.unwrap_err().code(), ErrorCode::Io);
    store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    let r = block(load_document::<Doc>(&*store, "d", &CallOptions::default()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Io);
    store.simulate_external_change("d", Some(&json!({ "n": "x" })));
    let bad = block(load_document::<Doc>(&*store, "d", &CallOptions::default()));
    let e = bad.unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
    assert_eq!(e.message().key, "integration.documentInvalid");
}
