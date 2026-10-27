//! Port of `remote/credential-flow.test.ts`.

use std::sync::atomic::AtomicUsize;

use futures_lite::future::{block_on, poll_once};
use gitaverse_kernel::{BoxFuture, LogLevel, TimerSource, redact};
use gitaverse_ports::GitCredential;
use gitaverse_testing::{FakeClock, RecordingLogger};

use super::*;

struct Setup {
    clock: FakeClock,
    logger: RecordingLogger,
    flow: CredentialRequestFlow,
    events: Arc<Mutex<Vec<CredentialFlowEvent>>>,
    _subscription: Release,
    _log: tracing::subscriber::DefaultGuard,
}

impl Setup {
    fn requested(&self) -> Vec<CredentialRequestEvent> {
        lock(&self.events)
            .iter()
            .filter_map(|e| match e {
                CredentialFlowEvent::Requested(r) => Some(r.clone()),
                CredentialFlowEvent::Resolved { .. } => None,
            })
            .collect()
    }

    fn resolved(&self) -> Vec<(String, CredentialOutcome)> {
        lock(&self.events)
            .iter()
            .filter_map(|e| match e {
                CredentialFlowEvent::Resolved {
                    request_id,
                    outcome,
                } => Some((request_id.clone(), *outcome)),
                CredentialFlowEvent::Requested(_) => None,
            })
            .collect()
    }

    fn id(&self, i: usize) -> String {
        self.requested()[i].request_id.clone()
    }

    fn last_id(&self) -> String {
        self.requested().last().unwrap().request_id.clone()
    }
}

fn setup_with(timeout: Option<Duration>, store: Option<Arc<dyn CredentialStorePort>>) -> Setup {
    let clock = FakeClock::new();
    let logger = RecordingLogger::new();
    let log = logger.install();
    let flow = CredentialRequestFlow::new(CredentialRequestFlowDeps {
        clock: Arc::new(clock.clone()),
        store,
        timeout,
    });
    let events: Arc<Mutex<Vec<CredentialFlowEvent>>> = Arc::default();
    let recorded = Arc::clone(&events);
    let subscription = flow.events.on(move |e| lock(&recorded).push(e.clone()));
    Setup {
        clock,
        logger,
        flow,
        events,
        _subscription: subscription,
        _log: log,
    }
}

fn setup() -> Setup {
    setup_with(None, None)
}

fn user() -> AskpassRequest {
    AskpassRequest {
        kind: AskpassKind::Username,
        prompt: "Username for 'https://example.test':".to_owned(),
        url: Some("https://example.test".to_owned()),
        host: Some("example.test".to_owned()),
        username: None,
        key_path: None,
    }
}

fn pass() -> AskpassRequest {
    AskpassRequest {
        kind: AskpassKind::Password,
        prompt: "Password for 'https://alice@example.test':".to_owned(),
        url: Some("https://alice@example.test".to_owned()),
        host: Some("example.test".to_owned()),
        username: Some("alice".to_owned()),
        key_path: None,
    }
}

fn token() -> Secret {
    Secret::new("fake-token-123")
}

fn op(name: &str) -> CredentialContext {
    CredentialContext {
        operation: name.to_owned(),
        repo_id: None,
    }
}

type Answer = BoxFuture<'static, Result<Option<Secret>>>;

/// Calls the handler and polls once, so the request is emitted (TS `await Promise.resolve()`).
fn ask(scope: &CredentialScope, request: AskpassRequest) -> Answer {
    ask_with(scope, request, CancellationToken::new())
}

fn ask_with(scope: &CredentialScope, request: AskpassRequest, cancel: CancellationToken) -> Answer {
    let mut fut = (scope.handler())(request, cancel);
    assert!(
        block_on(poll_once(&mut fut)).is_none(),
        "answered without asking"
    );
    fut
}

fn creds(username: Option<&str>, password: Option<Secret>) -> CredentialResponse {
    CredentialResponse::Credentials {
        username: username.map(str::to_owned),
        password,
        remember: CredentialRemember::Never,
    }
}

#[test]
fn emits_a_request_event_and_answers_with_the_response() {
    let t = setup();
    let scope = t.flow.scope(CredentialContext {
        operation: "fetch".to_owned(),
        repo_id: Some("r1".to_owned()),
    });
    let answer = ask(&scope, pass());
    let requested = t.requested();
    assert_eq!(requested.len(), 1);
    let ev = &requested[0];
    assert_eq!(ev.kind, AskpassKind::Password);
    assert_eq!(ev.host.as_deref(), Some("example.test"));
    assert_eq!(ev.username.as_deref(), Some("alice"));
    assert_eq!(ev.operation, "fetch");
    assert_eq!(ev.repo_id.as_deref(), Some("r1"));
    assert_eq!(ev.expires_at, millis(t.clock.now()) + 120_000);
    assert!(!serde_json::to_string(ev).unwrap().contains("fake-token"));
    assert_eq!(t.flow.pending().len(), 1);
    t.flow
        .respond(&ev.request_id, Some(CredentialResponse::password(token())))
        .unwrap();
    assert_eq!(block_on(answer).unwrap(), Some(token()));
    assert_eq!(
        t.resolved(),
        vec![(ev.request_id.clone(), CredentialOutcome::Answered)]
    );
    assert!(t.flow.pending().is_empty());
}

#[test]
fn answers_the_password_prompt_that_follows_a_username_prompt_without_asking_twice() {
    let t = setup();
    let scope = t.flow.scope(op("push"));
    let u = ask(&scope, user());
    t.flow
        .respond(&t.id(0), Some(CredentialResponse::login("alice", token())))
        .unwrap();
    assert_eq!(
        block_on(u).unwrap().map(|s| s.expose().to_owned()),
        Some("alice".to_owned())
    );
    assert_eq!(
        block_on((scope.handler())(pass(), CancellationToken::new())).unwrap(),
        Some(token())
    );
    assert_eq!(t.requested().len(), 1);
}

#[test]
fn asks_again_in_a_later_operation_unless_the_answer_was_remembered_for_the_session() {
    let t = setup();
    let first = t.flow.scope(op("fetch"));
    let p1 = ask(&first, pass());
    t.flow
        .respond(&t.id(0), Some(CredentialResponse::password(token())))
        .unwrap();
    block_on(p1).unwrap();
    first.release();
    let second = t.flow.scope(op("fetch"));
    let p2 = ask(&second, pass());
    assert_eq!(t.requested().len(), 2);
    t.flow
        .respond(
            &t.id(1),
            Some(CredentialResponse::password(token()).remembered()),
        )
        .unwrap();
    block_on(p2).unwrap();
    second.release();
    let third = t.flow.scope(op("fetch"));
    assert_eq!(
        block_on((third.handler())(pass(), CancellationToken::new())).unwrap(),
        Some(token())
    );
    assert_eq!(t.requested().len(), 2);
    assert_eq!(t.flow.remembered(), vec!["host:example.test".to_owned()]);
}

#[test]
fn does_not_reuse_a_remembered_password_for_another_user() {
    let t = setup();
    let s = t.flow.scope(op("fetch"));
    let p = ask(&s, user());
    t.flow
        .respond(
            &t.id(0),
            Some(CredentialResponse::login("alice", token()).remembered()),
        )
        .unwrap();
    block_on(p).unwrap();
    let other = t.flow.scope(op("fetch"));
    let mut bob = pass();
    bob.username = Some("bob".to_owned());
    let _pending = ask(&other, bob);
    assert_eq!(t.requested().len(), 2);
}

#[test]
fn forgets_session_answers_used_by_an_operation_that_failed_to_authenticate() {
    let t = setup();
    let s1 = t.flow.scope(op("fetch"));
    let p = ask(&s1, pass());
    t.flow
        .respond(
            &t.id(0),
            Some(CredentialResponse::password(token()).remembered()),
        )
        .unwrap();
    block_on(p).unwrap();
    s1.release();
    let s2 = t.flow.scope(op("fetch"));
    assert_eq!(
        block_on((s2.handler())(pass(), CancellationToken::new())).unwrap(),
        Some(token())
    );
    s2.auth_failed();
    assert!(t.flow.remembered().is_empty());
}

#[test]
fn declines_after_the_timeout_timed_out_and_then_rejects_a_late_answer_with_not_found() {
    let t = setup_with(Some(Duration::from_secs(1)), None);
    let scope = t.flow.scope(op("fetch"));
    let mut answer = ask(&scope, pass());
    t.clock.advance(Duration::from_millis(999));
    assert_eq!(t.flow.pending().len(), 1);
    assert!(block_on(poll_once(&mut answer)).is_none());
    t.clock.advance(Duration::from_millis(1));
    assert_eq!(block_on(answer).unwrap(), None);
    assert_eq!(t.resolved()[0].1, CredentialOutcome::TimedOut);
    let late = t
        .flow
        .respond(&t.id(0), Some(CredentialResponse::password(token())));
    assert_eq!(late.unwrap_err().code(), ErrorCode::NotFound);
}

#[test]
fn declines_when_the_operation_is_cancelled_cancelled() {
    let t = setup();
    let cancel = CancellationToken::new();
    let scope = t.flow.scope(op("fetch"));
    let answer = ask_with(&scope, pass(), cancel.clone());
    cancel.cancel();
    assert_eq!(block_on(answer).unwrap(), None);
    assert_eq!(t.resolved()[0].1, CredentialOutcome::Cancelled);
}

#[test]
fn never_emits_a_request_for_an_already_aborted_signal() {
    let t = setup();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let scope = t.flow.scope(op("x"));
    assert_eq!(block_on((scope.handler())(pass(), cancel)).unwrap(), None);
    assert!(t.requested().is_empty());
    assert_eq!(t.resolved()[0].1, CredentialOutcome::Cancelled);
}

#[test]
fn declines_with_respond_null() {
    let t = setup();
    let scope = t.flow.scope(op("fetch"));
    let answer = ask(&scope, pass());
    t.flow.respond(&t.id(0), None).unwrap();
    assert_eq!(block_on(answer).unwrap(), None);
    assert_eq!(t.resolved()[0].1, CredentialOutcome::Declined);
}

#[test]
fn refuses_answers_that_do_not_fit_the_prompt_and_keeps_the_request_pending() {
    let t = setup();
    let scope = t.flow.scope(op("fetch"));
    let _pending = ask(&scope, pass());
    let id = t.id(0);
    for bad in [
        CredentialResponse::HostKey { accept: true },
        creds(Some("alice"), None),
        creds(None, Some(Secret::new("a\nb"))),
        creds(Some("a\u{0}b"), Some(token())),
        creds(Some(&"x".repeat(2000)), Some(token())),
    ] {
        let r = t.flow.respond(&id, Some(bad));
        assert_eq!(r.unwrap_err().code(), ErrorCode::InvalidArgument);
    }
    assert_eq!(t.flow.pending().len(), 1);
}

#[test]
fn requires_a_user_name_for_a_user_name_prompt() {
    let t = setup();
    let scope = t.flow.scope(op("fetch"));
    let _pending = ask(&scope, user());
    assert!(
        t.flow
            .respond(&t.id(0), Some(CredentialResponse::password(token())))
            .is_err()
    );
}

#[test]
fn answers_a_host_key_prompt_with_yes_when_accepted_and_declines_otherwise() {
    let t = setup();
    let scope = t.flow.scope(op("fetch"));
    let host_key = AskpassRequest {
        kind: AskpassKind::HostKey,
        prompt: "Are you sure you want to continue connecting (yes/no/[fingerprint])?".to_owned(),
        url: None,
        host: None,
        username: None,
        key_path: None,
    };
    let a = ask(&scope, host_key.clone());
    assert!(
        t.flow
            .respond(&t.id(0), Some(CredentialResponse::password(token())))
            .is_err()
    );
    t.flow
        .respond(&t.id(0), Some(CredentialResponse::HostKey { accept: true }))
        .unwrap();
    assert_eq!(
        block_on(a).unwrap().map(|s| s.expose().to_owned()),
        Some("yes".to_owned())
    );
    // The answer is not registered as a secret: redaction must not start masking the word.
    assert_eq!(redact("answered yes"), "answered yes");
    let b = ask(&scope, host_key);
    t.flow
        .respond(
            &t.id(1),
            Some(CredentialResponse::HostKey { accept: false }),
        )
        .unwrap();
    assert_eq!(block_on(b).unwrap(), None);
}

#[test]
fn remembers_ssh_key_passphrases_per_key_file() {
    let t = setup();
    let phrase = AskpassRequest {
        kind: AskpassKind::Passphrase,
        prompt: "Enter passphrase for key '/home/u/.ssh/id_ed25519':".to_owned(),
        url: None,
        host: None,
        username: None,
        key_path: Some("/home/u/.ssh/id_ed25519".to_owned()),
    };
    let s = t.flow.scope(op("fetch"));
    let a = ask(&s, phrase.clone());
    t.flow
        .respond(
            &t.id(0),
            Some(CredentialResponse::password(token()).remembered()),
        )
        .unwrap();
    assert_eq!(block_on(a).unwrap(), Some(token()));
    let again = t.flow.scope(op("fetch"));
    assert_eq!(
        block_on((again.handler())(phrase.clone(), CancellationToken::new())).unwrap(),
        Some(token())
    );
    let k2 = t.flow.scope(op("fetch"));
    let mut other = phrase;
    other.key_path = Some("/k2".to_owned());
    let _pending = ask(&k2, other);
    assert_eq!(t.requested().len(), 2);
}

#[test]
fn asks_for_unclassified_prompts_every_time_no_cache_key() {
    let t = setup();
    let other = AskpassRequest {
        kind: AskpassKind::Other,
        prompt: "Enter PIN for token:".to_owned(),
        url: None,
        host: None,
        username: None,
        key_path: None,
    };
    let s = t.flow.scope(op("fetch"));
    let a = ask(&s, other.clone());
    t.flow
        .respond(
            &t.id(0),
            Some(CredentialResponse::password(token()).remembered()),
        )
        .unwrap();
    assert_eq!(block_on(a).unwrap(), Some(token()));
    let _pending = ask(&s, other);
    assert_eq!(t.requested().len(), 2);
}

#[test]
fn declines_prompts_of_a_released_scope_without_asking() {
    let t = setup();
    let s = t.flow.scope(op("fetch"));
    let handler = s.handler();
    drop(s);
    assert_eq!(
        block_on(handler(pass(), CancellationToken::new())).unwrap(),
        None
    );
    assert!(t.requested().is_empty());
}

#[test]
fn forget_session_clears_one_host_or_everything() {
    let t = setup();
    for host in ["a.test", "b.test"] {
        let s = t.flow.scope(op("fetch"));
        let mut request = pass();
        request.host = Some(host.to_owned());
        let p = ask(&s, request);
        t.flow
            .respond(
                &t.last_id(),
                Some(CredentialResponse::password(token()).remembered()),
            )
            .unwrap();
        block_on(p).unwrap();
    }
    assert_eq!(
        t.flow.remembered(),
        vec!["host:a.test".to_owned(), "host:b.test".to_owned()]
    );
    t.flow.forget_session(Some("A.TEST"));
    assert_eq!(t.flow.remembered(), vec!["host:b.test".to_owned()]);
    t.flow.forget_session(None);
    assert!(t.flow.remembered().is_empty());
}

#[derive(Default)]
struct CountingStore {
    forgets: AtomicUsize,
}

impl CredentialStorePort for CountingStore {
    fn fill<'a>(
        &'a self,
        _url: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitCredential>>> {
        Box::pin(async { Ok(None) })
    }

    fn approve<'a>(
        &'a self,
        _credential: &'a GitCredential,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn reject<'a>(
        &'a self,
        _credential: &'a GitCredential,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn forget_all<'a>(&'a self, _opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.forgets.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn forget_all_clears_memory_and_the_credential_store() {
    let store = Arc::new(CountingStore::default());
    let t = setup_with(
        None,
        Some(Arc::clone(&store) as Arc<dyn CredentialStorePort>),
    );
    block_on(t.flow.forget_all(&CallOptions::default())).unwrap();
    assert_eq!(store.forgets.load(Ordering::SeqCst), 1);
    let bare = setup();
    block_on(bare.flow.forget_all(&CallOptions::default())).unwrap();
}

#[test]
fn dispose_declines_pending_prompts_and_later_ones() {
    let t = setup();
    let s = t.flow.scope(op("fetch"));
    let a = ask(&s, pass());
    t.flow.dispose();
    assert_eq!(block_on(a).unwrap(), None);
    assert_eq!(t.resolved()[0].1, CredentialOutcome::Cancelled);
    let later = t.flow.scope(op("x"));
    assert_eq!(
        block_on((later.handler())(pass(), CancellationToken::new())).unwrap(),
        None
    );
    t.flow.dispose();
}

#[test]
fn logs_a_throwing_listener_and_keeps_the_request_waiting() {
    let t = setup();
    let _panicking = t.flow.events.on(|e| {
        if let CredentialFlowEvent::Requested(_) = e {
            panic!("listener defect");
        }
    });
    let s = t.flow.scope(op("fetch"));
    let a = ask(&s, pass());
    assert!(
        t.logger
            .messages(Some(LogLevel::Error))
            .contains(&"credential flow listener threw".to_owned())
    );
    let id = t.flow.pending()[0].request_id.clone();
    t.flow
        .respond(&id, Some(CredentialResponse::password(token())))
        .unwrap();
    assert_eq!(block_on(a).unwrap(), Some(token()));
}

#[test]
fn gives_every_request_a_distinct_id() {
    let t = setup();
    let s = t.flow.scope(op("fetch"));
    let mut pending = Vec::new();
    for i in 0..5 {
        pending.push(ask(
            &s,
            AskpassRequest {
                kind: AskpassKind::Other,
                prompt: format!("p{i}"),
                url: None,
                host: None,
                username: None,
                key_path: None,
            },
        ));
    }
    let ids: HashSet<String> = t.requested().into_iter().map(|r| r.request_id).collect();
    assert_eq!(ids.len(), 5);
    assert_eq!(base36(0), "0");
    assert_eq!(base36(35), "z");
    assert_eq!(base36(36), "10");
}
