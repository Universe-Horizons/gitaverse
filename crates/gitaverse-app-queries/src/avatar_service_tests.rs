//! Port of `queries/avatar-service.test.ts`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::{block_on, yield_now, zip};
use gitaverse_domain::Identity;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, LogLevel, Priority, Result,
};
use gitaverse_ports::{DocumentStorePort, HttpClientPort, HttpMethod};
use gitaverse_testing::{
    FakeClock, FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpRouteAnswer,
    InMemoryDocumentStore, RecordingLogger,
};

use super::*;
use crate::internal::sha256::sha256_hex;

fn id(name: &str, email: &str) -> Identity {
    Identity::new(name, email)
}

fn ada() -> Identity {
    id("Ada Lovelace", " Ada@Example.com ")
}

fn ada_hash() -> String {
    sha256_hex("ada@example.com")
}

fn ada_url() -> String {
    format!("https://gravatar.com/avatar/{}?s=64&d=404", ada_hash())
}

fn store() -> Arc<InMemoryDocumentStore> {
    Arc::new(InMemoryDocumentStore::new())
}

fn gravatar(enabled: bool) -> GravatarProvider {
    GravatarProvider::new(GravatarOptions {
        enabled: Arc::new(move || enabled),
        size: None,
        clock: None,
        ttl: None,
    })
}

fn service(
    providers: Vec<Arc<dyn AvatarProvider>>,
    store: &Arc<InMemoryDocumentStore>,
    http: Option<&Arc<FakeHttpClient>>,
) -> AvatarService {
    AvatarService::new(
        providers,
        Arc::clone(store) as Arc<dyn DocumentStorePort>,
        http.map(|h| Arc::clone(h) as Arc<dyn HttpClientPort>),
    )
}

fn status(code: u16) -> HttpRouteAnswer {
    FakeHttpResponse::status(code).into()
}

fn none() -> CallOptions {
    CallOptions::default()
}

// --- initialsOf / avatarColor ------------------------------------------------------------------

#[test]
fn initials_table() {
    for (name, email, expected) in [
        ("Ada Lovelace", "a@x", "AL"),
        ("  ada   king  lovelace ", "a@x", "AL"),
        ("josé", "j@x", "J"),
        ("Élodie Ünal", "e@x", "ÉÜ"),
        ("(bot) [ci]", "ci@x", "BC"),
        ("张 伟", "z@x", "张伟"),
        ("𝒜da 𝒷", "z@x", "𝒜𝒷"),
        ("", "zed@example.com", "Z"),
        ("---", "", "?"),
        ("", "@nolocal", "?"),
    ] {
        assert_eq!(
            initials_of(&id(name, email)),
            expected,
            "{name:?} {email:?}"
        );
    }
}

#[test]
fn colours_are_stable_normalised_by_email_case_and_spaces_and_in_the_palette() {
    assert_eq!(
        avatar_color(&ada()),
        avatar_color(&id("Other", "ada@example.com"))
    );
    assert_eq!(avatar_color(&id("x", "")), avatar_color(&id("x", "  ")));
    for i in 0..200 {
        let c = avatar_color(&id("", &format!("u{i}@x.org")));
        assert!(c < AVATAR_PALETTE_SIZE);
    }
}

// --- AvatarService -----------------------------------------------------------------------------

#[test]
fn falls_back_to_initials_without_providers() {
    block_on(async {
        let svc = service(Vec::new(), &store(), None);
        assert_eq!(
            svc.resolve(&ada(), &none()).await.unwrap(),
            AvatarRef::Initials {
                initials: "AL".into(),
                color: avatar_color(&ada())
            }
        );
    });
}

#[test]
fn never_calls_http_while_gravatar_is_disabled() {
    block_on(async {
        let http = Arc::new(FakeHttpClient::new());
        let enabled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&enabled);
        let provider = GravatarProvider::new(GravatarOptions {
            enabled: Arc::new(move || flag.load(Ordering::SeqCst)),
            size: None,
            clock: None,
            ttl: None,
        });
        let svc = service(vec![Arc::new(provider)], &store(), Some(&http));
        assert!(svc.resolve(&ada(), &none()).await.is_ok());
        assert!(http.requests().is_empty());
        let r = svc
            .resolve(&id("Bob", "bob@example.com"), &none())
            .await
            .unwrap();
        assert!(matches!(r, AvatarRef::Initials { .. }));
        assert!(http.requests().is_empty());
        enabled.store(true, Ordering::SeqCst);
        svc.clear();
        http.route(
            HttpMatcher::Method {
                method: Some(HttpMethod::Head),
                url: gitaverse_testing::UrlPattern::regex(r"gravatar\.com"),
            },
            status(404),
        );
        svc.resolve(&ada(), &none()).await.unwrap();
        assert_eq!(http.requests().len(), 1);
    });
}

#[test]
fn gravatar_opt_in_head_with_d_404_image_on_200_remembered_in_memory_and_in_the_store() {
    block_on(async {
        let http = Arc::new(FakeHttpClient::new());
        http.route(
            HttpMatcher::method(HttpMethod::Head, ada_url().as_str()),
            status(200),
        );
        let store = store();
        let provider = Arc::new(gravatar(true));
        let svc = service(vec![provider.clone()], &store, Some(&http));
        let r = svc.resolve(&ada(), &none()).await.unwrap();
        assert_eq!(
            r,
            AvatarRef::Image {
                url: ada_url(),
                provider: "gravatar".into(),
                initials: "AL".into(),
                color: avatar_color(&ada()),
            }
        );
        let requests: Vec<(HttpMethod, String)> = http
            .requests()
            .into_iter()
            .map(|q| (q.method, q.url))
            .collect();
        assert_eq!(requests, [(HttpMethod::Head, ada_url())]);
        svc.resolve(&ada(), &none()).await.unwrap();
        assert_eq!(http.requests().len(), 1);
        // A second service (another process) reads the remembered answer from the store.
        let again = service(vec![provider.clone()], &store, Some(&http));
        assert!(again.resolve(&ada(), &none()).await.is_ok());
        assert_eq!(http.requests().len(), 1);
        assert_eq!(provider.url_for("ADA@example.com "), ada_url());
    });
}

#[test]
fn not_found_means_initials_other_statuses_and_transport_errors_are_not_remembered() {
    let logger = RecordingLogger::new();
    let _log = logger.install();
    block_on(async {
        let http = Arc::new(FakeHttpClient::new());
        let store = store();
        let provider = Arc::new(GravatarProvider::new(GravatarOptions {
            enabled: Arc::new(|| true),
            size: Some(5000),
            clock: None,
            ttl: None,
        }));
        let svc = service(vec![provider.clone()], &store, Some(&http));
        let url = provider.url_for("ada@example.com");
        assert!(url.contains("s=2048"));
        http.route(url.as_str(), status(404));
        assert!(svc.resolve(&ada(), &none()).await.is_ok());
        assert_eq!(
            store.version(&format!("avatars/gravatar/{}", ada_hash())),
            Some(1)
        );
        let bob = id("Bob", "bob@example.com");
        http.route(provider.url_for(&bob.email).as_str(), status(503));
        let r1 = svc.resolve(&bob, &none()).await.unwrap();
        assert!(matches!(r1, AvatarRef::Initials { .. }));
        assert_eq!(
            store.version(&format!(
                "avatars/gravatar/{}",
                sha256_hex("bob@example.com")
            )),
            None
        );
        let eve = id("Eve", "eve@example.com");
        http.route(
            provider.url_for(&eve.email).as_str(),
            HttpRouteAnswer::error(ErrorCode::Io),
        );
        let r2 = svc.resolve(&eve, &none()).await.unwrap();
        assert!(matches!(r2, AvatarRef::Initials { .. }));
    });
    assert!(
        logger
            .messages(Some(LogLevel::Debug))
            .contains(&"avatar provider failed".to_owned())
    );
}

#[test]
fn remembered_answers_expire_after_the_ttl_when_a_clock_is_given() {
    block_on(async {
        let clock = FakeClock::new();
        let http = Arc::new(FakeHttpClient::new());
        http.route(ada_url().as_str(), status(404));
        let store = store();
        let provider: Arc<dyn AvatarProvider> = Arc::new(GravatarProvider::new(GravatarOptions {
            enabled: Arc::new(|| true),
            size: None,
            clock: Some(Arc::new(clock.clone())),
            ttl: Some(Duration::from_millis(1000)),
        }));
        service(vec![provider.clone()], &store, Some(&http))
            .resolve(&ada(), &none())
            .await
            .unwrap();
        clock.advance(Duration::from_millis(500));
        service(vec![provider.clone()], &store, Some(&http))
            .resolve(&ada(), &none())
            .await
            .unwrap();
        assert_eq!(http.requests().len(), 1);
        http.route(ada_url().as_str(), status(200));
        clock.advance(Duration::from_millis(600));
        let r = service(vec![provider.clone()], &store, Some(&http))
            .resolve(&ada(), &none())
            .await
            .unwrap();
        assert!(matches!(r, AvatarRef::Image { .. }));
        assert_eq!(http.requests().len(), 2);
        assert_eq!(
            store.version(&format!("avatars/gravatar/{}", ada_hash())),
            Some(2)
        );
    });
}

#[test]
fn ignores_corrupt_remembered_documents_and_identities_without_an_email() {
    block_on(async {
        let http = Arc::new(FakeHttpClient::new());
        http.route(ada_url().as_str(), status(200));
        let store = store();
        store.seed_raw(&format!("avatars/gravatar/{}", ada_hash()), r#"{"v":2}"#, 1);
        let svc = service(vec![Arc::new(gravatar(true))], &store, Some(&http));
        assert!(svc.resolve(&ada(), &none()).await.is_ok());
        assert_eq!(http.requests().len(), 1);
        svc.resolve(&id("No Mail", ""), &none()).await.unwrap();
        svc.resolve(&id("Bad Mail", "not-an-email"), &none())
            .await
            .unwrap();
        assert_eq!(http.requests().len(), 1);
    });
}

#[test]
fn without_an_http_client_gravatar_is_skipped() {
    block_on(async {
        let svc = service(vec![Arc::new(gravatar(true))], &store(), None);
        assert!(svc.resolve(&ada(), &none()).await.is_ok());
    });
}

/// A provider answering with a closure.
struct FnProvider<F> {
    id: &'static str,
    f: F,
}

impl<F> AvatarProvider for FnProvider<F>
where
    F: Fn(&CallOptions) -> BoxFuture<'static, Result<Option<String>>> + Send + Sync,
{
    fn id(&self) -> &str {
        self.id
    }

    fn resolve<'a>(
        &'a self,
        _identity: &'a Identity,
        _ctx: &'a AvatarProviderContext,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        (self.f)(opts)
    }
}

#[test]
fn tries_providers_in_order_and_shares_concurrent_resolutions() {
    block_on(async {
        let gate = Arc::new(AtomicBool::new(false));
        let opened = Arc::clone(&gate);
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let slow = FnProvider {
            id: "slow",
            f: move |_o: &CallOptions| -> BoxFuture<'static, Result<Option<String>>> {
                counter.fetch_add(1, Ordering::SeqCst);
                let gate = Arc::clone(&gate);
                Box::pin(async move {
                    while !gate.load(Ordering::SeqCst) {
                        yield_now().await;
                    }
                    Ok(None)
                })
            },
        };
        let second = FnProvider {
            id: "host",
            f: |_o: &CallOptions| -> BoxFuture<'static, Result<Option<String>>> {
                Box::pin(async { Ok(Some("https://host.example/a.png".to_owned())) })
            },
        };
        let svc = service(vec![Arc::new(slow), Arc::new(second)], &store(), None);
        let opts = none();
        let who = ada();
        let a = svc.resolve(&who, &opts);
        let b = svc.resolve(&who, &opts);
        let release = async {
            yield_now().await;
            opened.store(true, Ordering::SeqCst);
        };
        let ((ra, rb), ()) = zip(zip(a, b), release).await;
        let ra = ra.unwrap();
        assert_eq!(ra, rb.unwrap());
        assert!(matches!(&ra, AvatarRef::Image { provider, .. } if provider == "host"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn hands_the_callers_priority_and_timeout_to_providers_background_by_default() {
    block_on(async {
        let seen: Arc<Mutex<Vec<CallOptions>>> = Arc::default();
        let record = Arc::clone(&seen);
        let probe = FnProvider {
            id: "probe",
            f: move |o: &CallOptions| -> BoxFuture<'static, Result<Option<String>>> {
                record.lock().unwrap().push(o.clone());
                Box::pin(async { Ok(None) })
            },
        };
        let svc = service(vec![Arc::new(probe)], &store(), None);
        svc.resolve(&ada(), &none()).await.unwrap();
        svc.resolve(
            &id("Bob", "bob@example.com"),
            &CallOptions {
                priority: Some(Priority::Visible),
                timeout: Some(Duration::from_millis(250)),
                ..CallOptions::default()
            },
        )
        .await
        .unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].priority, Some(Priority::Background));
        assert_eq!(seen[0].timeout, None);
        assert_eq!(seen[1].priority, Some(Priority::Visible));
        assert_eq!(seen[1].timeout, Some(Duration::from_millis(250)));
    });
}

#[test]
fn cancellation_reaches_the_caller() {
    block_on(async {
        let never = FnProvider {
            id: "never",
            f: |o: &CallOptions| -> BoxFuture<'static, Result<Option<String>>> {
                let token = o.cancel.clone();
                Box::pin(async move { Err::<Option<String>, AppError>(token.cancelled().await) })
            },
        };
        let svc = service(vec![Arc::new(never)], &store(), None);
        let c = CancellationToken::new();
        let opts = CallOptions::with_cancel(c.clone());
        let who = ada();
        let pending = svc.resolve(&who, &opts);
        let cancel = async {
            yield_now().await;
            c.cancel();
        };
        let (r, ()) = zip(pending, cancel).await;
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
        assert_eq!(
            svc.resolve(&ada(), &opts).await.unwrap_err().code(),
            ErrorCode::Cancelled
        );
    });
}
