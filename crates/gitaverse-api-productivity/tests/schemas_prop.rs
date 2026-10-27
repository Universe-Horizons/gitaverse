//! Property tests of the wire schemas and byte helpers (port of `schemas.prop.test.ts`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

use std::sync::{Arc, OnceLock};

use gitaverse_api::{
    ApiLimits, EventSink, MethodSpec, Payload, RequestContext, RequestParts, js_len, wire,
};
use gitaverse_api_productivity::dto::{from_bytes, to_bytes};
use gitaverse_api_productivity::{
    MAX_TERMINAL_WRITE_BYTES, ProductivityDeps, ProductivityServices, ProductivitySessions,
    productivity_methods,
};
use gitaverse_application::{RepoSummary, RepositorySession};
use gitaverse_domain::RepoId;
use gitaverse_kernel::CallOptions;
use proptest::prelude::*;
use serde_json::{Map, Value, json};

struct NoSessions;

impl ProductivitySessions for NoSessions {
    fn get(&self, _id: &RepoId) -> Option<Arc<RepositorySession>> {
        None
    }

    fn list(&self) -> Vec<RepoSummary> {
        Vec::new()
    }
}

fn methods() -> &'static [MethodSpec] {
    static METHODS: OnceLock<Vec<MethodSpec>> = OnceLock::new();
    METHODS.get_or_init(|| {
        productivity_methods(ProductivityDeps {
            services: ProductivityServices::default(),
            sessions: Arc::new(NoSessions),
        })
        .methods()
        .to_vec()
    })
}

fn valid(name: &str, params: Value) -> bool {
    let spec = methods().iter().find(|m| m.name() == name).unwrap();
    let ctx = RequestContext::new(RequestParts {
        options: CallOptions::default(),
        limits: ApiLimits::default(),
        sink: EventSink::discard(),
        connection: None,
    });
    spec.invoke(ctx, Payload::Json(params)).is_ok()
}

const REPO_ID: &str = "r-1";

fn bad_char() -> impl Strategy<Value = char> {
    prop::sample::select(vec!['\0', '\n', '\r', '\t', '\x01', '\x1f', '\x7f'])
}

/// Text of any script without control characters (TS `fc.string({ unit: 'binary' })`
/// filtered by `!hasControl`; Rust strings hold no lone surrogates).
fn control_free(max: usize) -> impl Strategy<Value = String> {
    proptest::string::string_regex(&format!("[^\\x00-\\x1f\\x7f]{{1,{max}}}")).unwrap()
}

fn any_text(max: usize) -> impl Strategy<Value = String> {
    proptest::string::string_regex(&format!("(?s).{{0,{max}}}")).unwrap()
}

/// Any JSON value (TS `fc.jsonValue()`): finite numbers, any keys.
fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        (-1e15f64..1e15).prop_map(|n| json!(n)),
        any::<i32>().prop_map(|n| json!(n)),
        any_text(12).prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 32, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::btree_map(any_text(8), inner, 0..6)
                .prop_map(|m| Value::Object(m.into_iter().collect::<Map<_, _>>())),
        ]
    })
}

fn uint8(bytes: &[u8]) -> Value {
    json!({ "$bin": "Uint8Array", "b64": wire::to_base64(bytes) })
}

proptest! {
    // --- revision and path schemas ---------------------------------------------------------------

    #[test]
    fn accept_every_control_free_revision_that_does_not_start_with_a_dash(
        rev in control_free(600).prop_filter("TS bounds", |s| !s.starts_with('-') && js_len(s) <= 1024)
    ) {
        let ok = valid("blame.file", json!({ "repoId": REPO_ID, "rev": rev, "path": "a" }));
        prop_assert!(ok);
    }

    #[test]
    fn refuse_every_revision_with_a_leading_dash_or_a_control_character(
        a in any_text(40),
        bad in bad_char(),
        b in any_text(40),
        leading in any::<bool>(),
    ) {
        let rev = if leading { format!("-{a}{b}") } else { format!("{a}{bad}{b}") };
        let ok = !valid("blame.file", json!({ "repoId": REPO_ID, "rev": rev, "path": "a" }));
        prop_assert!(ok);
    }

    #[test]
    fn refuse_a_control_character_in_any_path_carrying_method(
        a in any_text(20),
        bad in bad_char(),
        b in any_text(20),
    ) {
        let path = format!("{a}{bad}{b}");
        let ok = !valid("files.read", json!({ "repoId": REPO_ID, "path": path }));
        prop_assert!(ok);
        let ok = !valid("files.version", json!({ "repoId": REPO_ID, "path": path }));
        prop_assert!(ok);
        let ok = !valid("blame.file", json!({ "repoId": REPO_ID, "rev": "HEAD", "path": path }));
        prop_assert!(ok);
        let ok = !valid("workspaces.syncFolder", json!({ "path": path }));
        prop_assert!(ok);
    }

    #[test]
    fn accept_control_free_paths_of_any_script(path in control_free(100).prop_filter("TS bound", |s| js_len(s) <= 200)) {
        let ok = valid("files.read", json!({ "repoId": REPO_ID, "path": path }));
        prop_assert!(ok);
    }

    // --- settings values -------------------------------------------------------------------------

    #[test]
    fn accept_any_json_value_the_service_validates_it_against_the_key(value in json_value()) {
        // The wire form of plain data: object keys starting with `$` are escaped.
        let value = wire::escape_keys(value);
        let ok = valid("settings.set", json!({ "key": "ui.theme", "value": value }));
        prop_assert!(ok);
    }

    // --- terminal input --------------------------------------------------------------------------

    #[test]
    fn accepts_any_text_and_any_byte_string_within_the_bound(
        s in any_text(500),
        b in prop::collection::vec(any::<u8>(), 0..=500),
    ) {
        let ok = valid("terminal.write", json!({ "id": "t", "data": s }));
        prop_assert!(ok);
        let ok = valid("terminal.write", json!({ "id": "t", "data": uint8(&b) }));
        prop_assert!(ok);
    }

    // --- byte helpers ----------------------------------------------------------------------------

    #[test]
    fn round_trip_every_well_formed_string(s in any_text(300)) {
        prop_assert_eq!(from_bytes(&to_bytes(&s)), s);
    }

    #[test]
    fn never_throw_on_any_string_lone_surrogates_included_and_yield_valid_utf8(
        units in prop::collection::vec(any::<u16>(), 0..300)
    ) {
        // UTF-16 text with lone surrogates (TS `unit: 'binary'`) becomes a Rust string with
        // U+FFFD in their place; a second round trip is stable.
        let back = from_bytes(&to_bytes(&String::from_utf16_lossy(&units)));
        prop_assert_eq!(from_bytes(&to_bytes(&back)), back);
    }

    #[test]
    fn decoding_arbitrary_bytes_never_throws(b in prop::collection::vec(any::<u8>(), 0..300)) {
        let text = from_bytes(&b);
        // Valid input decodes to itself; anything else still gives a (lossy) string.
        if let Ok(exact) = std::str::from_utf8(&b) {
            prop_assert_eq!(text.as_str(), exact);
        } else {
            let replaced = text.contains(char::REPLACEMENT_CHARACTER);
            prop_assert!(replaced);
        }
    }
}

#[test]
fn refuses_byte_strings_above_the_bound() {
    assert!(!valid(
        "terminal.write",
        json!({ "id": "t", "data": uint8(&vec![0; MAX_TERMINAL_WRITE_BYTES + 1]) })
    ));
}
