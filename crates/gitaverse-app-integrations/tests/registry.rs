//! Port of `integrations/registry.test.ts`: `match_account` (F-111) and `ProviderRegistry`.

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

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_app_integrations::{
    AccountAuth, CircuitBreakerOptions, CircuitEvent, CircuitState, ConnectAccountRequest,
    HostingAccount, ProviderRegistryEvent, match_account,
};
use gitaverse_kernel::{CallOptions, ErrorCode, LogLevel, Secret};
use gitaverse_ports::{HostedRepoId, HostingProviderPort};
use proptest::prelude::*;
use support::{
    ANN_TOKEN, BOB_TOKEN, FakeFactoryOptions, FakeHostingWorld, HarnessOptions, ann_token, block,
    bob_token, code_of, err, fake_provider_factory, harness, lock, must,
};

fn account(login: &str, f: impl FnOnce(&mut HostingAccount)) -> HostingAccount {
    let mut a = HostingAccount {
        id: format!("fake:fake.example:{login}"),
        provider_id: "fake".into(),
        host: "fake.example".into(),
        base_url: None,
        login: login.into(),
        display_name: None,
        avatar_url: None,
        auth: AccountAuth::Pat,
        scopes: vec![],
        owners: vec![],
        is_default: false,
        added_at: 1,
    };
    f(&mut a);
    a
}

fn login_of(a: Option<&HostingAccount>) -> Option<&str> {
    a.map(|a| a.login.as_str())
}

fn same_port(a: &Arc<dyn HostingProviderPort>, b: &Arc<dyn HostingProviderPort>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn repo() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "acme".into(),
        name: "app".into(),
    }
}

#[test]
fn owner_rules_win_then_login_owner_then_the_default_then_no_preferences() {
    let work = account("ann-work", |a| {
        a.owners = vec!["acme".into()];
        a.added_at = 2;
    });
    let personal = account("ann", |a| {
        a.is_default = true;
        a.added_at = 1;
    });
    let other = account("bob", |a| a.added_at = 3);
    let all = [personal.clone(), work.clone(), other.clone()];
    let m = |accounts: &[HostingAccount], owner: &str| {
        login_of(match_account(accounts, "fake.example", owner, None)).map(str::to_owned)
    };
    assert_eq!(m(&all, "acme").as_deref(), Some("ann-work"));
    assert_eq!(m(&all, "acme/sub/group").as_deref(), Some("ann-work"));
    assert_eq!(m(&all, "bob").as_deref(), Some("bob"));
    assert_eq!(m(&all, "zeta").as_deref(), Some("ann"));
    assert_eq!(m(&[work.clone(), other], "zeta").as_deref(), Some("bob"));
    assert_eq!(m(&[work], "zeta").as_deref(), Some("ann-work"));
}

#[test]
fn host_must_match_port_and_case_ignored_provider_id_filters() {
    let a = account("x", |a| a.host = "git.example:7999".into());
    let all = [a.clone()];
    assert_eq!(match_account(&all, "GIT.example", "o", None), Some(&a));
    assert!(match_account(&all, "other.example", "o", None).is_none());
    assert!(match_account(&all, "git.example", "o", Some("gitlab")).is_none());
    assert!(match_account(&[], "git.example", "o", None).is_none());
}

#[test]
fn owner_rules_are_case_insensitive_and_do_not_match_prefixes_of_other_names() {
    let a = account("x", |a| a.owners = vec!["Acme".into()]);
    let b = account("y", |a| a.is_default = true);
    let all = [b, a];
    assert_eq!(
        login_of(match_account(&all, "fake.example", "ACME", None)),
        Some("x")
    );
    assert_eq!(
        login_of(match_account(&all, "fake.example", "acme-other", None)),
        Some("y")
    );
}

proptest! {
    #[test]
    fn is_deterministic_and_independent_of_input_order(
        specs in prop::collection::vec(
            (
                prop::sample::select(vec!["a", "b", "c", "acme"]),
                prop::sample::subsequence(vec!["acme", "zeta"], 0..=2),
                any::<bool>(),
                0_u64..1_000_000,
            ),
            1..=6,
        ),
        owner in prop::sample::select(vec!["acme", "zeta", "none"]),
    ) {
        let accounts: Vec<HostingAccount> = specs
            .iter()
            .enumerate()
            .map(|(i, (login, owners, is_default, added))| {
                account(&format!("{login}{i}"), |a| {
                    a.id = format!("fake:fake.example:{login}{i}");
                    a.owners = owners.iter().map(|s| (*s).to_owned()).collect();
                    a.is_default = *is_default;
                    a.added_at = added * 10 + u64::try_from(i).unwrap();
                })
            })
            .collect();
        let forward = match_account(&accounts, "fake.example", owner, None).map(|a| a.id.clone());
        let mut reversed = accounts.clone();
        reversed.reverse();
        let backward = match_account(&reversed, "fake.example", owner, None).map(|a| a.id.clone());
        prop_assert_eq!(&forward, &backward);
        prop_assert!(forward.is_some());
    }
}

#[test]
fn registers_lists_refuses_duplicates_and_unregisters_on_release() {
    let h = harness(HarnessOptions::default());
    let ids: Vec<String> = h
        .registry
        .factories()
        .iter()
        .map(|f| f.id().to_owned())
        .collect();
    assert_eq!(ids, ["fake"]);
    let dup = h.registry.register(Arc::clone(&h.factory) as _);
    let e = dup.expect_err("a duplicate is refused");
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert!(e.message().fallback.contains("already registered"));
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let _l = h.registry.events.on(move |e| match e {
        ProviderRegistryEvent::Registered { id } => lock(&sink).push(format!("+{id}")),
        ProviderRegistryEvent::Unregistered { id } => lock(&sink).push(format!("-{id}")),
        ProviderRegistryEvent::Circuit(_) => {}
    });
    let w2 = FakeHostingWorld::new("two.example");
    let f2 = fake_provider_factory(
        &w2,
        FakeFactoryOptions {
            id: Some("two".into()),
            ..FakeFactoryOptions::default()
        },
    );
    let rel = h.registry.register(Arc::clone(&f2) as _).unwrap();
    let got = h.registry.factory("two").unwrap();
    assert!(std::ptr::addr_eq(Arc::as_ptr(&got), Arc::as_ptr(&f2)));
    rel.release();
    assert!(h.registry.factory("two").is_none());
    assert_eq!(*lock(&events), ["+two", "-two"]);
}

#[test]
fn resolves_a_remote_to_the_matching_account_and_caches_the_connection() {
    let h = harness(HarnessOptions::default());
    let ann = must(block(
        h.accounts
            .connect(&ConnectAccountRequest::new("fake", ann_token()), &o()),
    ));
    let bob = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            owners: Some(vec!["bobcorp".into()]),
            ..ConnectAccountRequest::new("fake", bob_token())
        },
        &o(),
    )));
    let accounts = [ann.clone(), bob];
    let r1 = h
        .registry
        .resolve("git@fake.example:acme/app.git", &accounts)
        .unwrap();
    assert_eq!(r1.account.as_ref().unwrap().login, "ann");
    assert_eq!(r1.repo, repo());
    let r2 = h
        .registry
        .resolve("https://fake.example/bobcorp/x.git", &accounts)
        .unwrap();
    assert_eq!(r2.account.as_ref().unwrap().login, "bob");
    assert!(same_port(
        &h.registry
            .provider_for("https://fake.example/acme/app", &accounts)
            .unwrap(),
        &r1.provider
    ));
    assert!(same_port(
        &h.registry.for_account(&ann).unwrap(),
        &r1.provider
    ));
    must(block(r1.provider.current_user(&o())));
    assert_eq!(
        h.world.calls().last().unwrap().token.as_deref(),
        Some(ANN_TOKEN)
    );
    must(block(r2.provider.current_user(&o())));
    assert_eq!(
        h.world.calls().last().unwrap().token.as_deref(),
        Some(BOB_TOKEN)
    );
}

#[test]
fn falls_back_to_an_anonymous_connection_on_a_saas_host_without_accounts() {
    let h = harness(HarnessOptions::default());
    let r = h
        .registry
        .resolve("https://fake.example/acme/app.git", &[])
        .unwrap();
    assert!(r.account.is_none());
    assert_eq!(
        code_of(&block(r.provider.current_user(&o()))),
        ErrorCode::AuthFailed
    );
    must(block(r.provider.repo(&repo(), &o())));
    assert_eq!(h.world.calls().last().unwrap().token, None);
    assert!(same_port(
        &h.registry.anonymous("fake", "fake.example", None).unwrap(),
        &r.provider
    ));
    assert!(h.registry.anonymous("nope", "fake.example", None).is_none());
}

#[test]
fn returns_none_for_local_paths_unknown_hosts_and_non_repository_paths() {
    let h = harness(HarnessOptions::default());
    assert!(h.registry.resolve("/srv/git/app.git", &[]).is_none());
    assert!(
        h.registry
            .resolve("https://unknown.example/a/b", &[])
            .is_none()
    );
    assert!(
        h.registry
            .resolve("https://fake.example/onlyone", &[])
            .is_none()
    );
}

#[test]
fn self_hosted_an_account_makes_an_unknown_host_resolvable_its_layout_is_used() {
    let world = FakeHostingWorld::new("git.corp");
    world.add_user("ann", "fake-token-corp", None);
    let factory = fake_provider_factory(
        &world,
        FakeFactoryOptions {
            id: Some("dc".into()),
            default_hosts: Some(vec![]),
            parse_remote_path: Some(Arc::new(|i| {
                let rest = i.path.strip_prefix("scm/")?;
                let (owner, name) = rest.split_once('/')?;
                (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then(|| {
                    HostedRepoId {
                        host: i.host.clone(),
                        owner: owner.to_owned(),
                        name: name.to_owned(),
                    }
                })
            })),
            ..FakeFactoryOptions::default()
        },
    );
    let h = harness(HarnessOptions::default());
    h.registry.register(factory).unwrap().detach();
    let acc = must(block(h.accounts.connect(
        &ConnectAccountRequest {
            host: Some("git.corp".into()),
            ..ConnectAccountRequest::new("dc", Secret::new("fake-token-corp"))
        },
        &o(),
    )));
    let accounts = [acc.clone()];
    assert_eq!(
        h.registry
            .resolve("https://git.corp/scm/PRJ/app.git", &accounts)
            .unwrap()
            .repo,
        HostedRepoId {
            host: "git.corp".into(),
            owner: "PRJ".into(),
            name: "app".into()
        }
    );
    assert_eq!(
        h.registry
            .resolve("ssh://git@git.corp:7999/scm/PRJ/app.git", &accounts)
            .unwrap()
            .account
            .unwrap()
            .id,
        acc.id
    );
    assert!(
        h.registry
            .resolve("https://git.corp/other/app.git", &accounts)
            .is_none()
    );
    assert!(
        h.registry
            .resolve("https://git.corp/scm/PRJ/app.git", &[])
            .is_none()
    );
}

#[test]
fn accounts_of_unregistered_providers_are_ignored() {
    let h = harness(HarnessOptions::default());
    let ghost = account("g", |a| a.provider_id = "ghost".into());
    assert!(
        h.registry
            .resolve(
                "https://fake.example/acme/app",
                std::slice::from_ref(&ghost)
            )
            .unwrap()
            .account
            .is_none()
    );
    assert!(h.registry.for_account(&ghost).is_none());
    assert!(
        h.registry
            .with_token("ghost", "h", None, ann_token())
            .is_none()
    );
}

#[test]
fn forget_drops_the_cached_connection_release_drops_connections_of_the_factory() {
    let h = harness(HarnessOptions::default());
    let ann = must(block(
        h.accounts
            .connect(&ConnectAccountRequest::new("fake", ann_token()), &o()),
    ));
    let p1 = h.registry.for_account(&ann).unwrap();
    h.registry.forget(&ann.id);
    let p2 = h.registry.for_account(&ann).unwrap();
    assert!(!same_port(&p1, &p2));
    assert!(same_port(&h.registry.for_account(&ann).unwrap(), &p2));
}

#[test]
fn breakers_are_per_provider_and_host_and_forward_events() {
    let h = harness(HarnessOptions {
        breaker: Some(CircuitBreakerOptions {
            failure_threshold: Some(1),
            reset_timeout: Some(Duration::from_millis(100)),
            ..CircuitBreakerOptions::default()
        }),
        ..HarnessOptions::default()
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let _l = h.registry.events.on(move |e| {
        if let ProviderRegistryEvent::Circuit(c) = e {
            let s = match c {
                CircuitEvent::Opened { name, .. } => format!("open {name}"),
                CircuitEvent::HalfOpened { name } => format!("half {name}"),
                CircuitEvent::Closed { name } => format!("closed {name}"),
            };
            lock(&sink).push(s);
        }
    });
    let p = h.registry.anonymous("fake", "fake.example", None).unwrap();
    h.world
        .fail_next("*", err(ErrorCode::Io).retryable(true), 1);
    assert_eq!(code_of(&block(p.repo(&repo(), &o()))), ErrorCode::Io);
    assert_eq!(
        h.registry.breaker("fake", "FAKE.example").state(),
        CircuitState::Open
    );
    assert_eq!(
        h.registry.breaker("fake", "other").state(),
        CircuitState::Closed
    );
    h.clock.advance(Duration::from_millis(100));
    must(block(p.repo(&repo(), &o())));
    assert_eq!(
        *lock(&events),
        [
            "open fake:fake.example",
            "half fake:fake.example",
            "closed fake:fake.example"
        ]
    );
}

#[test]
fn a_throwing_registry_listener_is_logged_not_propagated() {
    let h = harness(HarnessOptions::default());
    let _l = h.registry.events.on(|e| {
        if matches!(e, ProviderRegistryEvent::Registered { .. }) {
            panic!("boom");
        }
    });
    h.registry
        .register(fake_provider_factory(
            &FakeHostingWorld::new("x.example"),
            FakeFactoryOptions {
                id: Some("x".into()),
                ..FakeFactoryOptions::default()
            },
        ))
        .unwrap()
        .detach();
    assert!(
        h.logger
            .messages(Some(LogLevel::Error))
            .contains(&"hosting registry listener failed".to_owned())
    );
}

#[test]
fn dispose_clears_caches_and_listeners() {
    let h = harness(HarnessOptions::default());
    let ann = must(block(
        h.accounts
            .connect(&ConnectAccountRequest::new("fake", ann_token()), &o()),
    ));
    let p = h.registry.for_account(&ann).unwrap();
    let _l = h.registry.events.on(|_| {});
    h.registry.dispose();
    assert_eq!(h.registry.events.len(), 0);
    assert!(!same_port(&h.registry.for_account(&ann).unwrap(), &p));
}

#[test]
fn passes_host_and_base_url_to_the_factory_context() {
    let h = harness(HarnessOptions::default());
    h.registry
        .anonymous("fake", "Fake.Example:443", Some("https://fake.example/api"))
        .unwrap();
    let ctx = h.factory.contexts().last().cloned().unwrap();
    assert_eq!(ctx.host, "fake.example");
    assert_eq!(ctx.base_url.as_deref(), Some("https://fake.example/api"));
}

#[test]
fn a_dropped_registration_unregisters_and_a_detached_one_stays() {
    // Rust-only: the `Release` guard of `register` (TS returns `Release` to call explicitly).
    let h = harness(HarnessOptions::default());
    let world = FakeHostingWorld::new("three.example");
    let make = |id: &str| {
        fake_provider_factory(
            &world,
            FakeFactoryOptions {
                id: Some(id.into()),
                ..FakeFactoryOptions::default()
            },
        )
    };
    drop(h.registry.register(make("dropped")).unwrap());
    assert!(h.registry.factory("dropped").is_none());
    h.registry.register(make("kept")).unwrap().detach();
    assert!(h.registry.factory("kept").is_some());
}
