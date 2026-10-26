//! Contract of `ConfigPort` (list with scope and origin, get, scoped set/unset). Port of
//! `read/contracts/config.contract.ts`.

use gitaverse_domain::ConfigScope as EntryScope;
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{ConfigPort, ConfigScope};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{ReadSubject, aborted, err_code, o, ok};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn ConfigPort>>;

/// `%s: core.bare reflects the repository kind`.
pub(crate) async fn core_bare_reflects_the_repository_kind(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let bare = if scenario == S::Bare { "true" } else { "false" };
    assert_eq!(
        ok(s.port.get(&s.info, "core.bare", &o()).await).as_deref(),
        Some(bare)
    );
    let local: Vec<_> = ok(s.port.list(Some(&s.info), &o()).await)
        .into_iter()
        .filter(|e| e.scope == EntryScope::Local)
        .collect();
    assert_eq!(
        local
            .iter()
            .find(|e| e.key == "core.bare")
            .map(|e| e.value.as_str()),
        Some(bare)
    );
    assert!(local.iter().all(|e| e.origin.starts_with("file:")));
}

pub(crate) async fn lists_local_and_global_entries_with_scope_and_origin(make: &Make) {
    let s = make.make(S::Basic).await;
    let entries = ok(s.port.list(Some(&s.info), &o()).await);
    let name = entries.iter().find(|e| e.key == "user.name").unwrap();
    assert_eq!(
        (name.value.as_str(), name.scope),
        ("Fixture User", EntryScope::Global)
    );
    assert!(name.origin.starts_with("file:"));
    assert!(
        entries
            .iter()
            .any(|e| e.scope == EntryScope::Local && e.key == "core.bare")
    );
    assert!(entries.iter().all(|e| e.scope != EntryScope::Command));
    let outside = ok(s.port.list(None, &o()).await);
    assert!(outside.iter().any(|e| e.key == "user.name"));
    assert!(
        outside
            .iter()
            .all(|e| matches!(e.scope, EntryScope::Global | EntryScope::System))
    );
}

pub(crate) async fn get_returns_the_effective_value_or_none(make: &Make) {
    let s = make.make(S::Basic).await;
    let opts = o();
    let get = |key: &'static str| s.port.get(&s.info, key, &opts);
    assert_eq!(
        ok(get("user.email").await).as_deref(),
        Some("fixture@example.com")
    );
    assert_eq!(ok(get("core.bare").await).as_deref(), Some("false"));
    assert_eq!(ok(get("no.such.key").await), None);
    let bare = make.make(S::Bare).await;
    assert_eq!(
        ok(bare.port.get(&bare.info, "core.bare", &o()).await).as_deref(),
        Some("true")
    );
}

pub(crate) async fn set_read_back_unset_idempotent_values_may_start_with_dash_or_hold_spaces(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let (port, info) = (&s.port, &s.info);
    let key = "gitaverse-contract.value";
    ok(port
        .set(info, key, "-x with spaces", ConfigScope::Local, &o())
        .await);
    assert_eq!(
        ok(port.get(info, key, &o()).await).as_deref(),
        Some("-x with spaces")
    );
    let listed: Vec<(EntryScope, String)> = ok(port.list(Some(info), &o()).await)
        .into_iter()
        .filter(|e| e.key == key)
        .map(|e| (e.scope, e.value))
        .collect();
    assert_eq!(listed, [(EntryScope::Local, "-x with spaces".to_owned())]);
    let sub = "gitaverse-contract.sub section.name";
    ok(port.set(info, sub, "v", ConfigScope::Local, &o()).await);
    assert_eq!(ok(port.get(info, sub, &o()).await).as_deref(), Some("v"));
    ok(port.unset(info, sub, ConfigScope::Local, &o()).await);
    ok(port.unset(info, key, ConfigScope::Local, &o()).await);
    ok(port.unset(info, key, ConfigScope::Local, &o()).await);
    assert_eq!(ok(port.get(info, key, &o()).await), None);
}

pub(crate) async fn invalid_keys_and_credential_keys_are_invalid_argument(make: &Make) {
    let s = make.make(S::Basic).await;
    for key in [
        "",
        "nosection",
        "-c.x",
        "a.b\nc",
        "section.",
        ".name",
        "a.1name",
    ] {
        assert_eq!(
            err_code(s.port.get(&s.info, key, &o()).await),
            ErrorCode::InvalidArgument,
            "{key:?}"
        );
        assert_eq!(
            err_code(
                s.port
                    .set(&s.info, key, "v", ConfigScope::Local, &o())
                    .await
            ),
            ErrorCode::InvalidArgument,
            "{key:?}"
        );
    }
    assert_eq!(
        err_code(
            s.port
                .set(
                    &s.info,
                    "remote.origin.password",
                    "p",
                    ConfigScope::Local,
                    &o()
                )
                .await
        ),
        ErrorCode::InvalidArgument
    );
}

pub(crate) async fn an_aborted_signal_is_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = aborted();
    assert_eq!(
        err_code(s.port.list(Some(&s.info), &c).await),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(s.port.get(&s.info, "user.name", &c).await),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(
            s.port
                .set(&s.info, "a.b", "c", ConfigScope::Local, &c)
                .await
        ),
        ErrorCode::Cancelled
    );
}
