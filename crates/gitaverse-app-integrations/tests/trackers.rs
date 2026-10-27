//! Port of `integrations/trackers.test.ts`: `DefaultTrackerService` (F-125) and the branch →
//! issue links (F-124).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_app_integrations::{
    DefaultTrackerService, IssueLink, IssueTrackerConfig, IssueTrackerSource,
    MAX_ISSUE_LINKS_PER_REPO, TRACKERS_DOCUMENT_NAME, TrackerScope, TrackerSetting,
};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_testing::{DocumentStoreOp, InMemoryDocumentStore};
use serde_json::{Value, json};
use support::{block, code_of, must};

fn link(n: u64) -> IssueLink {
    IssueLink {
        provider_id: "fake".into(),
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "app".into(),
        number: n,
        key: format!("#{n}"),
        title: format!("Issue {n}"),
        web_url: format!("https://fake.example/acme/app/issues/{n}"),
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn service() -> (Arc<InMemoryDocumentStore>, DefaultTrackerService) {
    let store = Arc::new(InMemoryDocumentStore::new());
    let t = DefaultTrackerService::new(Arc::clone(&store) as _);
    (store, t)
}

fn repo(id: &str) -> TrackerScope {
    TrackerScope::Repo(id.to_owned())
}

#[test]
fn defaults_to_the_primary_remote_repository_setting_beats_the_global_one() {
    let (_, t) = service();
    assert_eq!(
        must(block(t.get("r1", &o()))),
        TrackerSetting {
            config: IssueTrackerConfig::Remote { remote: None },
            source: IssueTrackerSource::Default
        }
    );
    must(block(t.set(
        &TrackerScope::All,
        &IssueTrackerConfig::None,
        &o(),
    )));
    assert_eq!(
        must(block(t.get("r1", &o()))),
        TrackerSetting {
            config: IssueTrackerConfig::None,
            source: IssueTrackerSource::Global
        }
    );
    must(block(t.set(
        &repo("r1"),
        &IssueTrackerConfig::Remote {
            remote: Some("upstream".into()),
        },
        &o(),
    )));
    assert_eq!(
        must(block(t.get("r1", &o()))),
        TrackerSetting {
            config: IssueTrackerConfig::Remote {
                remote: Some("upstream".into())
            },
            source: IssueTrackerSource::Repository
        }
    );
    assert_eq!(
        must(block(t.get("r2", &o()))).source,
        IssueTrackerSource::Global
    );
    must(block(t.clear("r1", &o())));
    assert_eq!(
        must(block(t.get("r1", &o()))).source,
        IssueTrackerSource::Global
    );
}

#[test]
fn all_replaces_every_per_repository_setting() {
    let (_, t) = service();
    let other = IssueTrackerConfig::Repository {
        provider_id: "fake".into(),
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "tracker".into(),
    };
    must(block(t.set(&repo("r1"), &IssueTrackerConfig::None, &o())));
    must(block(t.set(&repo("r2"), &other, &o())));
    assert_eq!(must(block(t.get("r2", &o()))).config, other);
    must(block(t.set(&TrackerScope::All, &other, &o())));
    assert_eq!(
        must(block(t.get("r1", &o()))),
        TrackerSetting {
            config: other,
            source: IssueTrackerSource::Global
        }
    );
}

#[test]
fn rejects_malformed_settings_and_survives_prototype_like_keys() {
    let (_, t) = service();
    assert_eq!(
        code_of(&block(t.set(
            &repo("r"),
            &IssueTrackerConfig::Repository {
                provider_id: String::new(),
                host: "h".into(),
                owner: "o".into(),
                name: "n".into()
            },
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    // TS also passes `{ kind: 'bogus' }`; the Rust enum cannot express it, and serde refuses it
    // structurally.
    assert!(serde_json::from_value::<IssueTrackerConfig>(json!({ "kind": "bogus" })).is_err());
    for id in ["__proto__", "constructor", "toString"] {
        assert_eq!(
            must(block(t.get(id, &o()))).source,
            IssueTrackerSource::Default
        );
        must(block(t.set(&repo(id), &IssueTrackerConfig::None, &o())));
        assert_eq!(
            must(block(t.get(id, &o()))).source,
            IssueTrackerSource::Repository
        );
        must(block(t.link(id, "__proto__", &link(1), &o())));
        assert_eq!(must(block(t.links(id, &o())))["__proto__"], link(1));
    }
    assert_eq!(
        must(block(t.get("other", &o()))).source,
        IssueTrackerSource::Default
    );
}

#[test]
fn records_replaces_lists_and_removes_branch_links() {
    let (_, t) = service();
    must(block(t.link("r", "feature/1-x", &link(1), &o())));
    must(block(t.link("r", "fix/2-y", &link(2), &o())));
    must(block(t.link("r", "feature/1-x", &link(3), &o())));
    let links = must(block(t.links("r", &o())));
    assert_eq!(links.len(), 2);
    assert_eq!(links["fix/2-y"], link(2));
    assert_eq!(links["feature/1-x"], link(3));
    assert!(must(block(t.links("nothing", &o()))).is_empty());
    must(block(t.unlink("r", "fix/2-y", &o())));
    must(block(t.unlink("r", "never", &o())));
    let keys: Vec<String> = must(block(t.links("r", &o()))).into_keys().collect();
    assert_eq!(keys, ["feature/1-x"]);
    assert_eq!(
        code_of(&block(t.link("r", "", &link(1), &o()))),
        ErrorCode::InvalidArgument
    );
    // TS `number: -1`: a `u64` cannot be negative; an empty provider id is the malformed link.
    assert_eq!(
        code_of(&block(t.link(
            "r",
            "b",
            &IssueLink {
                provider_id: String::new(),
                ..link(1)
            },
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn keeps_at_most_max_issue_links_per_repo_links_dropping_the_oldest() {
    let (store, t) = service();
    let mut links: Vec<Value> = (0..MAX_ISSUE_LINKS_PER_REPO)
        .map(|i| {
            json!({
                "repoId": "r",
                "branch": format!("b{i}"),
                "link": serde_json::to_value(link(u64::try_from(i).unwrap() + 1)).unwrap()
            })
        })
        .collect();
    links.push(json!({ "repoId": "other", "branch": "b0", "link": serde_json::to_value(link(5)).unwrap() }));
    store.simulate_external_change(
        TRACKERS_DOCUMENT_NAME,
        Some(&json!({ "version": 1, "global": null, "repos": [], "links": links })),
    );
    must(block(t.link("r", "newest", &link(99_999), &o())));
    let after = must(block(t.links("r", &o())));
    assert_eq!(after.len(), MAX_ISSUE_LINKS_PER_REPO);
    assert!(!after.contains_key("b0"));
    assert_eq!(after["newest"].number, 99_999);
    assert_eq!(must(block(t.links("other", &o())))["b0"].number, 5);
}

#[test]
fn store_failures_and_invalid_data_surface_as_errors() {
    let (store, t) = service();
    store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(code_of(&block(t.get("r", &o()))), ErrorCode::Io);
    store.fail_next(DocumentStoreOp::Read, ErrorCode::Io);
    assert_eq!(code_of(&block(t.links("r", &o()))), ErrorCode::Io);
    store.simulate_external_change(
        TRACKERS_DOCUMENT_NAME,
        Some(&json!({ "version": 1, "global": { "kind": "x" }, "repos": [], "links": [] })),
    );
    assert_eq!(code_of(&block(t.get("r", &o()))), ErrorCode::ParseError);
}

#[test]
fn the_trackers_document_keeps_the_typescript_json_shape() {
    // Round trip against the JSON the TS service writes (rust-coding-standards.md §13.5).
    let (store, t) = service();
    must(block(t.set(
        &repo("r1"),
        &IssueTrackerConfig::Remote {
            remote: Some("upstream".into()),
        },
        &o(),
    )));
    must(block(t.set(
        &repo("r2"),
        &IssueTrackerConfig::Remote { remote: None },
        &o(),
    )));
    must(block(t.link("r1", "fix/1", &link(1), &o())));
    let doc = block(gitaverse_ports::DocumentStorePort::read(
        &*store,
        TRACKERS_DOCUMENT_NAME,
        &o(),
    ))
    .unwrap()
    .unwrap()
    .doc;
    assert_eq!(
        doc,
        json!({
            "version": 1,
            "global": null,
            "repos": [["r1", { "kind": "remote", "remote": "upstream" }], ["r2", { "kind": "remote" }]],
            "links": [{
                "repoId": "r1",
                "branch": "fix/1",
                "link": {
                    "providerId": "fake", "host": "fake.example", "owner": "acme", "name": "app",
                    "number": 1, "key": "#1", "title": "Issue 1",
                    "webUrl": "https://fake.example/acme/app/issues/1"
                }
            }]
        })
    );
    // Variants are `.strict()`.
    store.simulate_external_change(
        TRACKERS_DOCUMENT_NAME,
        Some(&json!({ "version": 1, "global": { "kind": "none", "x": 1 }, "repos": [], "links": [] })),
    );
    assert_eq!(code_of(&block(t.get("r", &o()))), ErrorCode::ParseError);
}
