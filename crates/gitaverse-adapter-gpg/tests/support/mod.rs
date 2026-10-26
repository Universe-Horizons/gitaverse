//! `GpgPort` contract suite (ADR-0003 layer C), port of `gpg-port.contract.ts`: behaviour every
//! implementation must show, bound to the real gpg (`gpg_cli_int.rs`) and to a scripted process
//! spawner (`contract.rs`). It has a single implementation, so it lives in this crate's `tests/`
//! (rust-port-plan.md §4).

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test target uses a subset of the shared support module"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::any::Any;
use std::sync::Arc;

use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{GpgKey, GpgKeySpec, GpgPort, GpgValidity};

/// What a binding provides for one test.
pub struct Subject {
    pub port: Arc<dyn GpgPort>,
    /// gpg is really usable, so generated keys must be listable.
    pub available: bool,
    /// Dropped at the end of the test (the TS `dispose`): a temporary keyring and its agent.
    pub guard: Option<Box<dyn Any>>,
}

fn block<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

fn code_of<T>(r: &Result<T>) -> Option<ErrorCode> {
    r.as_ref().err().map(gitaverse_kernel::AppError::code)
}

fn spec(name: &str, email: &str) -> GpgKeySpec {
    GpgKeySpec {
        name: name.to_owned(),
        email: email.to_owned(),
        ..GpgKeySpec::default()
    }
}

pub fn expect_well_formed(key: &GpgKey) {
    assert_eq!(key.key_id.len(), 16, "{key:?}");
    assert!(
        key.key_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)),
        "{key:?}"
    );
    assert!((40..=64).contains(&key.fingerprint.len()), "{key:?}");
    assert!(
        key.fingerprint
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)),
        "{key:?}"
    );
    assert!(key.fingerprint.ends_with(&key.key_id), "{key:?}");
    assert_ne!(key.algorithm, "");
    if let Some(expires) = key.expires {
        assert!(expires > key.created, "{key:?}");
    }
}

pub fn version_is_a_string_or_null_never_an_error_and_stable_across_calls(s: &Subject) {
    let o = CallOptions::default();
    let a = block(s.port.version(&o));
    let b = block(s.port.version(&o));
    let a = a.expect("version never fails");
    assert_eq!(b.expect("version never fails"), a);
    assert_eq!(a.is_some(), s.available);
}

pub fn list_secret_keys_returns_well_formed_keys_or_not_found_when_gpg_is_missing(s: &Subject) {
    let r = block(s.port.list_secret_keys(&CallOptions::default()));
    if !s.available {
        assert_eq!(code_of(&r), Some(ErrorCode::NotFound));
        return;
    }
    for k in r.expect("listing works") {
        expect_well_formed(&k);
    }
}

pub fn a_generated_key_is_returned_and_then_listed(s: &Subject) {
    if !s.available {
        return;
    }
    let o = CallOptions::default();
    let made = block(
        s.port
            .generate_key(&spec("Contract User", "contract@example.org"), &o),
    )
    .expect("generated");
    expect_well_formed(&made);
    assert_eq!(made.user_ids, ["Contract User <contract@example.org>"]);
    assert!(made.can_sign);
    assert_ne!(made.validity, GpgValidity::Revoked);
    let listed = block(s.port.list_secret_keys(&o)).expect("listed");
    assert!(listed.iter().any(|k| k.fingerprint == made.fingerprint));
}

pub fn rejects_an_unusable_key_spec_with_invalid_argument(s: &Subject) {
    let o = CallOptions::default();
    let r = block(s.port.generate_key(&spec("", "a@b.org"), &o));
    assert_eq!(code_of(&r), Some(ErrorCode::InvalidArgument));
    // TS passes `expiresInDays: -3`; a `u32` cannot be negative, so 0 stands in for it.
    let zero_days = GpgKeySpec {
        expires_in_days: Some(0),
        ..spec("A", "a@b.org")
    };
    let r = block(s.port.generate_key(&zero_days, &o));
    assert_eq!(code_of(&r), Some(ErrorCode::InvalidArgument));
}

pub fn reports_cancelled_for_an_already_aborted_signal_on_every_operation(s: &Subject) {
    let token = CancellationToken::new();
    token.cancel();
    let o = CallOptions::with_cancel(token);
    assert_eq!(
        code_of(&block(s.port.list_secret_keys(&o))),
        Some(ErrorCode::Cancelled)
    );
    assert_eq!(
        code_of(&block(s.port.version(&o))),
        Some(ErrorCode::Cancelled)
    );
    assert_eq!(
        code_of(&block(s.port.generate_key(&spec("A", "a@b.org"), &o))),
        Some(ErrorCode::Cancelled)
    );
}

pub fn never_rejects_with_an_exception_and_returns_app_error_shaped_failures(s: &Subject) {
    let r = block(s.port.generate_key(&spec("", ""), &CallOptions::default()));
    let e = r.expect_err("an unusable spec fails");
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert_ne!(e.message().key, "");
}

/// Binds the contract: a module `$label` with one `#[test]` per case, each carrying the given
/// attributes (for example `#[ignore = "real-git"]`). `$make` builds a fresh [`Subject`].
macro_rules! gpg_port_contract {
    ($label:ident, [$(#[$attr:meta])*], $make:expr) => {
        mod $label {
            #[allow(unused_imports)]
            use super::*;

            gpg_port_contract!(@cases [$(#[$attr])*] $make;
                version_is_a_string_or_null_never_an_error_and_stable_across_calls,
                list_secret_keys_returns_well_formed_keys_or_not_found_when_gpg_is_missing,
                a_generated_key_is_returned_and_then_listed,
                rejects_an_unusable_key_spec_with_invalid_argument,
                reports_cancelled_for_an_already_aborted_signal_on_every_operation,
                never_rejects_with_an_exception_and_returns_app_error_shaped_failures
            );
        }
    };
    (@cases [$($attrs:tt)*] $make:expr;) => {};
    (@cases [$($attrs:tt)*] $make:expr; $case:ident $(, $rest:ident)*) => {
        #[test]
        $($attrs)*
        fn $case() {
            let subject: crate::support::Subject = ($make)();
            crate::support::$case(&subject);
        }

        gpg_port_contract!(@cases [$($attrs)*] $make; $($rest),*);
    };
}
