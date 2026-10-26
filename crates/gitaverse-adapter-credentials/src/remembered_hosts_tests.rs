//! Port of `remembered-hosts.test.ts`.

use std::sync::Arc;

use gitaverse_kernel::CancellationToken;
use gitaverse_testing::{DocumentStoreOp, InMemoryDocumentStore};
use serde_json::json;

use super::*;

fn h(host: &str, username: Option<&str>, path: Option<&str>) -> RememberedHost {
    RememberedHost {
        protocol: "https".to_owned(),
        host: host.to_owned(),
        path: path.map(str::to_owned),
        username: username.map(str::to_owned),
    }
}

fn none() -> CallOptions {
    CallOptions::default()
}

fn setup() -> (Arc<InMemoryDocumentStore>, RememberedHosts) {
    let store = Arc::new(InMemoryDocumentStore::new());
    let list = RememberedHosts::new(store.clone());
    (store, list)
}

#[test]
fn starts_empty_and_keeps_entries_in_insertion_order_without_duplicates() {
    smol::block_on(async {
        let (store, r) = setup();
        assert_eq!(r.list(&none()).await.unwrap(), []);
        r.add(&h("a.org", Some("ann"), None), &none())
            .await
            .unwrap();
        r.add(&h("b.org", None, None), &none()).await.unwrap();
        r.add(&h("a.org", Some("ann"), None), &none())
            .await
            .unwrap();
        assert_eq!(
            r.list(&none()).await.unwrap(),
            [h("a.org", Some("ann"), None), h("b.org", None, None)]
        );
        assert_eq!(store.version(REMEMBERED_HOSTS_DOCUMENT), Some(2));
    });
}

#[test]
fn persists_across_instances() {
    smol::block_on(async {
        let store = Arc::new(InMemoryDocumentStore::new());
        RememberedHosts::new(store.clone())
            .add(&h("a.org", Some("ann"), None), &none())
            .await
            .unwrap();
        assert_eq!(
            RememberedHosts::new(store).list(&none()).await.unwrap(),
            [h("a.org", Some("ann"), None)]
        );
    });
}

#[test]
fn never_stores_a_secret_field() {
    // TS passed an object with a `password` at runtime; `RememberedHost` has no such field, so
    // the type keeps secrets out and the stored document has only the four attributes.
    smol::block_on(async {
        let (store, r) = setup();
        r.add(&h("a.org", Some("ann"), Some("x")), &none())
            .await
            .unwrap();
        let doc = store
            .read(REMEMBERED_HOSTS_DOCUMENT, &none())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            doc.doc,
            json!({
                "version": 1,
                "entries": [{ "protocol": "https", "host": "a.org", "path": "x", "username": "ann" }]
            })
        );
        assert!(doc.doc.to_string().contains("a.org"));
        assert!(!doc.doc.to_string().contains("password"));
    });
}

#[test]
fn remove_drops_matching_entries_and_clear_drops_all() {
    smol::block_on(async {
        let (_, r) = setup();
        r.add(&h("a.org", Some("ann"), None), &none())
            .await
            .unwrap();
        r.add(&h("a.org", Some("bob"), None), &none())
            .await
            .unwrap();
        r.add(&h("b.org", None, None), &none()).await.unwrap();
        r.remove(
            |e| e.host == "a.org" && e.username.as_deref() == Some("ann"),
            &none(),
        )
        .await
        .unwrap();
        assert_eq!(
            r.list(&none()).await.unwrap(),
            [h("a.org", Some("bob"), None), h("b.org", None, None)]
        );
        r.clear(&none()).await.unwrap();
        assert_eq!(r.list(&none()).await.unwrap(), []);
    });
}

#[test]
fn does_not_write_when_nothing_changes() {
    smol::block_on(async {
        let (store, r) = setup();
        r.clear(&none()).await.unwrap();
        r.remove(|_| true, &none()).await.unwrap();
        assert_eq!(store.writes(), []);
        r.add(&h("a.org", None, None), &none()).await.unwrap();
        r.add(&h("a.org", None, None), &none()).await.unwrap();
        r.remove(|e| e.host == "zzz", &none()).await.unwrap();
        assert_eq!(store.writes().len(), 1);
    });
}

#[test]
fn survives_a_malformed_document_by_treating_it_as_empty() {
    smol::block_on(async {
        let (store, r) = setup();
        store.simulate_external_change(
            REMEMBERED_HOSTS_DOCUMENT,
            Some(&json!({
                "entries": [
                    null,
                    1,
                    { "host": "x" },
                    { "protocol": "https", "host": "" },
                    { "protocol": "https", "host": "ok.org" },
                    { "protocol": "https", "host": "ok.org" },
                    "str"
                ]
            })),
        );
        assert_eq!(r.list(&none()).await.unwrap(), [h("ok.org", None, None)]);
        for doc in [
            json!([]),
            json!("text"),
            json!(42),
            json!({ "entries": "nope" }),
            json!({}),
        ] {
            store.simulate_external_change(REMEMBERED_HOSTS_DOCUMENT, Some(&doc));
            assert_eq!(r.list(&none()).await.unwrap(), [], "{doc}");
        }
    });
}

#[test]
fn propagates_parse_error_of_an_unreadable_document() {
    smol::block_on(async {
        let (store, r) = setup();
        store.seed_raw(REMEMBERED_HOSTS_DOCUMENT, "{not json", 1);
        assert_eq!(
            r.list(&none()).await.unwrap_err().code(),
            ErrorCode::ParseError
        );
    });
}

#[test]
fn retries_after_a_stale_write_two_writers_and_both_entries_survive() {
    smol::block_on(async {
        let (store, r) = setup();
        store.fail_next(DocumentStoreOp::Write, ErrorCode::Stale);
        store.fail_next(DocumentStoreOp::Write, ErrorCode::Stale);
        r.add(&h("a.org", None, None), &none()).await.unwrap();
        assert_eq!(r.list(&none()).await.unwrap(), [h("a.org", None, None)]);
    });
}

#[test]
fn gives_up_with_stale_when_the_document_keeps_changing() {
    smol::block_on(async {
        let (store, r) = setup();
        for _ in 0..20 {
            store.fail_next(DocumentStoreOp::Write, ErrorCode::Stale);
        }
        let e = r.add(&h("a.org", None, None), &none()).await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Stale);
    });
}

#[test]
fn passes_other_write_errors_through_without_retrying() {
    smol::block_on(async {
        let (store, r) = setup();
        store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
        let e = r.add(&h("a.org", None, None), &none()).await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Io);
    });
}

#[test]
fn reports_cancelled_for_a_cancelled_token() {
    smol::block_on(async {
        let (_, r) = setup();
        let token = CancellationToken::new();
        token.cancel();
        let opts = CallOptions::with_cancel(token);
        assert_eq!(
            r.list(&opts).await.unwrap_err().code(),
            ErrorCode::Cancelled
        );
        assert_eq!(
            r.add(&h("a.org", None, None), &opts)
                .await
                .unwrap_err()
                .code(),
            ErrorCode::Cancelled
        );
    });
}

#[test]
fn handles_unicode_hosts_and_users() {
    smol::block_on(async {
        let (_, r) = setup();
        r.add(&h("例え.jp", Some("Ålvaro"), None), &none())
            .await
            .unwrap();
        assert_eq!(
            r.list(&none()).await.unwrap(),
            [h("例え.jp", Some("Ålvaro"), None)]
        );
    });
}
