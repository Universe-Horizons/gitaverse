//! The store over keyring's mock builder, injected per instance (never the OS keychain or
//! D-Bus), so these tests run in parallel safely.

use std::sync::atomic::{AtomicUsize, Ordering};

use futures_lite::future::block_on;
use keyring::credential::{Credential, CredentialBuilderApi};

use super::*;

/// Keyring's mock builder that counts `build` calls.
#[derive(Debug, Default)]
struct Counting(Arc<AtomicUsize>);

impl CredentialBuilderApi for Counting {
    fn build(
        &self,
        target: Option<&str>,
        service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        keyring::mock::default_credential_builder().build(target, service, user)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A builder whose every credential fails: no keychain answers.
#[derive(Debug)]
struct Failing;

impl CredentialBuilderApi for Failing {
    fn build(
        &self,
        _target: Option<&str>,
        _service: &str,
        _user: &str,
    ) -> keyring::Result<Box<Credential>> {
        Err(keyring::Error::NoStorageAccess(
            "org.freedesktop.secrets was not provided by any .service files".into(),
        ))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn mock() -> (KeyringSecretStore, Arc<AtomicUsize>) {
    let builds = Arc::new(AtomicUsize::new(0));
    let store =
        KeyringSecretStore::with_builder(Box::new(Counting(Arc::clone(&builds))), "Mock keychain");
    (store, builds)
}

#[test]
fn construction_does_no_io_and_the_backend_is_probed_once() {
    let (store, builds) = mock();
    assert_eq!(builds.load(Ordering::SeqCst), 0);
    assert_eq!(
        block_on(store.backend()),
        SecretBackend::Keychain {
            name: "Mock keychain".into()
        }
    );
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    block_on(store.backend());
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

#[test]
fn round_trips_a_secret_and_deletes_it() {
    let (store, _) = mock();
    assert_eq!(
        block_on(store.get("gitaverse", "anthropic-api-key")).unwrap(),
        None
    );
    let key = Secret::new("sk-ant-keyring-mock-sentinel");
    block_on(store.set("gitaverse", "anthropic-api-key", &key)).unwrap();
    assert_eq!(
        block_on(store.get("gitaverse", "anthropic-api-key")).unwrap(),
        Some(key)
    );
    block_on(store.delete("gitaverse", "anthropic-api-key")).unwrap();
    assert_eq!(
        block_on(store.get("gitaverse", "anthropic-api-key")).unwrap(),
        None
    );
    block_on(store.delete("gitaverse", "anthropic-api-key")).unwrap();
    assert!(!format!("{store:?}").contains("sk-ant"));
}

#[test]
fn a_failing_keychain_is_unavailable_and_refuses_to_store() {
    let store = KeyringSecretStore::with_builder(Box::new(Failing), "Secret Service");
    let backend = block_on(store.backend());
    assert!(!backend.is_available(), "{backend:?}");
    let e = block_on(store.set("gitaverse", "k", &Secret::new("v"))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Unsupported);
    assert_eq!(
        block_on(store.get("gitaverse", "k")).unwrap_err().code(),
        ErrorCode::Unsupported
    );
}
