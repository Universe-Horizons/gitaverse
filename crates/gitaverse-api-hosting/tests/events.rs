//! Port of `events.test.ts`: unit tests of the event bridge (payload mapping, redaction,
//! release).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

use std::sync::{Arc, Mutex};

use gitaverse_api::{EventEmitter, EventScope, EventSink, Payload};
use gitaverse_api_hosting::bridge_events;
use gitaverse_application::{
    AccountAuth, AccountEvent, CircuitEvent, HostingAccount, OAuthEvent, OAuthFlowInfo,
    ProviderRegistryEvent,
};
use gitaverse_kernel::{ErrorCode, EventBus, Release};
use serde_json::{Value, json};

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, Value, Option<String>)>>);

impl EventEmitter for Recorder {
    fn emit_payload(&self, event: &str, payload: Payload, scope: EventScope) {
        self.0
            .lock()
            .unwrap()
            .push((event.to_owned(), payload.to_json().unwrap(), scope.repo_id));
    }
}

struct Setup {
    accounts: EventBus<AccountEvent>,
    oauth: EventBus<OAuthEvent>,
    registry: EventBus<ProviderRegistryEvent>,
    sent: Arc<Recorder>,
    release: Release,
}

fn setup() -> Setup {
    let accounts = EventBus::new();
    let oauth = EventBus::new();
    let registry = EventBus::new();
    let sent = Arc::new(Recorder::default());
    let release = bridge_events(
        &accounts,
        &oauth,
        &registry,
        &EventSink::new(Arc::clone(&sent) as Arc<dyn EventEmitter>),
    );
    Setup {
        accounts,
        oauth,
        registry,
        sent,
        release,
    }
}

fn account() -> HostingAccount {
    HostingAccount {
        id: "a".into(),
        provider_id: "p".into(),
        host: "h".into(),
        base_url: None,
        login: "l".into(),
        display_name: None,
        avatar_url: None,
        auth: AccountAuth::Pat,
        scopes: Vec::new(),
        owners: Vec::new(),
        is_default: true,
        added_at: 1,
    }
}

#[test]
fn forwards_every_account_oauth_and_circuit_event_unscoped_mapped_through_the_dtos() {
    let s = setup();
    s.accounts
        .emit(&AccountEvent::Connected { account: account() });
    s.accounts.emit(&AccountEvent::Updated {
        account: HostingAccount {
            avatar_url: Some("https://u:pw-secret-9@h/a".into()),
            ..account()
        },
    });
    s.accounts.emit(&AccountEvent::Disconnected {
        id: "a".into(),
        provider_id: "p".into(),
        host: "h".into(),
    });
    s.oauth.emit(&OAuthEvent::Started {
        info: OAuthFlowInfo::Device {
            flow_id: "f".into(),
            provider_id: "p".into(),
            host: "h".into(),
            user_code: "U".into(),
            verification_uri: "https://h/d".into(),
            verification_uri_complete: None,
            expires_at: 1,
        },
    });
    s.oauth.emit(&OAuthEvent::Completed {
        flow_id: "f".into(),
        account_id: "a".into(),
    });
    s.oauth.emit(&OAuthEvent::Failed {
        flow_id: "f".into(),
        code: ErrorCode::AuthFailed,
        reason: Some("denied".into()),
    });
    s.oauth.emit(&OAuthEvent::Failed {
        flow_id: "g".into(),
        code: ErrorCode::Cancelled,
        reason: None,
    });
    s.registry
        .emit(&ProviderRegistryEvent::Circuit(CircuitEvent::Opened {
            name: "n".into(),
            retry_at: 5,
            reason: "rate".into(),
        }));
    s.registry
        .emit(&ProviderRegistryEvent::Circuit(CircuitEvent::HalfOpened {
            name: "n".into(),
        }));
    s.registry
        .emit(&ProviderRegistryEvent::Circuit(CircuitEvent::Closed {
            name: "n".into(),
        }));
    s.registry
        .emit(&ProviderRegistryEvent::Registered { id: "x".into() });
    let sent = s.sent.0.lock().unwrap().clone();
    let names: Vec<&str> = sent.iter().map(|(n, _, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "account.connected",
            "account.updated",
            "account.disconnected",
            "oauth.started",
            "oauth.completed",
            "oauth.failed",
            "oauth.failed",
            "circuit.opened",
            "circuit.halfOpened",
            "circuit.closed",
        ]
    );
    assert!(sent.iter().all(|(_, _, scope)| scope.is_none()));
    assert_eq!(
        sent[5].1,
        json!({ "flowId": "f", "code": "AuthFailed", "reason": "denied" })
    );
    assert_eq!(sent[6].1, json!({ "flowId": "g", "code": "Cancelled" }));
    assert!(sent[6].1.get("reason").is_none());
    assert!(!format!("{sent:?}").contains("pw-secret-9"));
    assert_eq!(
        sent[7].1,
        json!({ "name": "n", "retryAt": 5, "reason": "rate" })
    );
}

#[test]
fn release_stops_forwarding_and_is_idempotent() {
    let s = setup();
    // `Release` runs once: releasing consumes the guard, so a second release cannot happen
    // (TS calls `release()` twice).
    s.release.release();
    s.accounts
        .emit(&AccountEvent::Connected { account: account() });
    s.oauth.emit(&OAuthEvent::Completed {
        flow_id: "f".into(),
        account_id: "a".into(),
    });
    s.registry
        .emit(&ProviderRegistryEvent::Circuit(CircuitEvent::Closed {
            name: "n".into(),
        }));
    assert!(s.sent.0.lock().unwrap().is_empty());
}
