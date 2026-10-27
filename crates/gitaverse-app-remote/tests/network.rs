//! Port of the `runNetwork` / `withNetworkOptions` half of `remote/internal/network.test.ts`
//! (the `NetworkGate` half is a unit test in `src/network_tests.rs`).

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_lite::future::poll_once;
use gitaverse_app_remote::remote_internal::{NetworkCall, run_network, with_network_options};
use gitaverse_app_remote::{
    CredentialFlowEvent, CredentialRequestFlow, CredentialRequestFlowDeps, CredentialResponse,
    NetworkGate, NetworkRuntime,
};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, LogLevel, Message, Priority, Secret,
};
use gitaverse_ports::{
    AskpassKind, AskpassRequest, NetworkOptions, ProgressEvent, ProgressMessage, ProgressSource,
    ProxySettings, StallTimeout,
};
use gitaverse_testing::{FakeClock, RecordingLogger};
use support::block;
use support::world::{FakeAskpass, fake_operation};

fn flow() -> CredentialRequestFlow {
    CredentialRequestFlow::new(CredentialRequestFlowDeps {
        clock: Arc::new(FakeClock::new()),
        store: None,
        timeout: None,
    })
}

fn msg(text: &str) -> ProgressEvent {
    ProgressEvent::Message(ProgressMessage {
        source: ProgressSource::Local,
        text: text.to_owned(),
    })
}

fn call(operation: &str) -> NetworkCall {
    NetworkCall {
        operation: operation.to_owned(),
        ..NetworkCall::default()
    }
}

#[test]
fn passes_signal_priority_proxy_watchdog_and_an_askpass_session_then_releases_it() {
    let askpass = FakeAskpass::new();
    let rt = NetworkRuntime {
        gate: NetworkGate::new(),
        askpass: Some(Arc::new(askpass.clone())),
        credentials: Some(flow()),
        proxy: Some(Arc::new(|| {
            Some(ProxySettings {
                url: Some("http://proxy.test:3128".to_owned()),
                ..ProxySettings::default()
            })
        })),
        stall_timeout: StallTimeout::After(Duration::from_secs(5)),
    };
    let cancel = CancellationToken::new();
    let c = NetworkCall {
        operation: "fetch".to_owned(),
        repo_id: Some("r1".to_owned()),
        opts: CallOptions {
            cancel: cancel.clone(),
            priority: Some(Priority::Background),
            ..CallOptions::default()
        },
        on_progress: None,
    };
    let seen: Arc<Mutex<Option<(NetworkOptions, CallOptions)>>> = Arc::default();
    let record = Arc::clone(&seen);
    let r = block(with_network_options(&rt, &c, |no, o| async move {
        // Recorded without the session (it is released when the call ends).
        let env = no.askpass.as_ref().map(|s| s.env().clone());
        *record.lock().unwrap() = Some((
            NetworkOptions {
                askpass: None,
                ..no.clone()
            },
            o,
        ));
        assert_eq!(
            env.unwrap().get("GIT_ASKPASS").map(String::as_str),
            Some("/fake/askpass")
        );
        Ok(42)
    }));
    assert_eq!(r.unwrap(), 42);
    let (no, o) = seen.lock().unwrap().take().unwrap();
    assert!(o.cancel.same_as(&cancel));
    assert_eq!(o.priority, Some(Priority::Background));
    assert_eq!(
        no.proxy.and_then(|p| p.url).as_deref(),
        Some("http://proxy.test:3128")
    );
    assert_eq!(
        no.stall_timeout,
        StallTimeout::After(Duration::from_secs(5))
    );
    assert_eq!(askpass.released(), 1);
}

#[test]
fn runs_without_askpass_when_the_bridge_cannot_start_logged() {
    let logs = RecordingLogger::new();
    let _guard = logs.install();
    let askpass = FakeAskpass::new();
    askpass.fail_start(ErrorCode::Io);
    let rt = NetworkRuntime {
        askpass: Some(Arc::new(askpass)),
        credentials: Some(flow()),
        ..NetworkRuntime::default()
    };
    let r = block(with_network_options(
        &rt,
        &call("fetch"),
        |no, _o| async move {
            assert!(no.askpass.is_none());
            Ok(1)
        },
    ));
    assert_eq!(r.unwrap(), 1);
    assert!(
        logs.messages(Some(LogLevel::Warn))
            .contains(&"askpass unavailable".to_owned())
    );
}

#[test]
fn runs_without_askpass_when_no_credential_flow_is_configured() {
    let askpass = FakeAskpass::new();
    let rt = NetworkRuntime {
        askpass: Some(Arc::new(askpass.clone())),
        ..NetworkRuntime::default()
    };
    block(with_network_options(&rt, &call("fetch"), |_no, _o| async {
        Ok(1)
    }))
    .unwrap();
    assert_eq!(askpass.started(), 0);
}

#[test]
fn refuses_an_already_cancelled_call_without_starting_anything() {
    let askpass = FakeAskpass::new();
    let rt = NetworkRuntime {
        askpass: Some(Arc::new(askpass.clone())),
        credentials: Some(flow()),
        ..NetworkRuntime::default()
    };
    let cancel = CancellationToken::new();
    cancel.cancel();
    let c = NetworkCall {
        opts: CallOptions::with_cancel(cancel),
        ..call("fetch")
    };
    let started = Mutex::new(false);
    let r = block(with_network_options(&rt, &c, |_no, _o| async {
        *started.lock().unwrap() = true;
        Ok(1)
    }));
    assert!(r.is_err());
    assert!(!*started.lock().unwrap());
    assert_eq!(askpass.started(), 0);
}

#[test]
fn forgets_remembered_answers_used_by_an_operation_that_fails_with_auth_failed() {
    let flow = flow();
    let ids: Arc<Mutex<Vec<String>>> = Arc::default();
    let record = Arc::clone(&ids);
    let _sub = flow.events.on(move |e| {
        if let CredentialFlowEvent::Requested(r) = e {
            record.lock().unwrap().push(r.request_id.clone());
        }
    });
    let askpass = FakeAskpass::new();
    let rt = NetworkRuntime {
        askpass: Some(Arc::new(askpass.clone())),
        credentials: Some(flow.clone()),
        ..NetworkRuntime::default()
    };
    let pass = AskpassRequest {
        kind: AskpassKind::Password,
        prompt: "Password:".to_owned(),
        url: None,
        host: Some("h.test".to_owned()),
        username: None,
        key_path: None,
    };
    // First operation: the user answers and asks to remember.
    block(with_network_options(&rt, &call("fetch"), |_no, _o| async {
        let mut a = askpass.ask(pass.clone());
        assert!(poll_once(&mut a).await.is_none());
        let id = ids.lock().unwrap()[0].clone();
        flow.respond(
            &id,
            Some(CredentialResponse::password(Secret::new("fake-pw")).remembered()),
        )
        .unwrap();
        a.await.unwrap();
        Ok(1)
    }))
    .unwrap();
    assert_eq!(flow.remembered(), vec!["host:h.test".to_owned()]);
    // Second operation uses the remembered answer and fails to authenticate.
    let failed: gitaverse_kernel::Result<()> =
        block(with_network_options(&rt, &call("fetch"), |_no, _o| async {
            askpass.ask(pass.clone()).await.unwrap();
            Err(AppError::new(ErrorCode::AuthFailed, Message::new("a", "a")))
        }));
    assert!(failed.is_err());
    assert!(flow.remembered().is_empty());
}

#[test]
fn forwards_progress_events_in_order_and_survives_a_throwing_listener() {
    let logs = RecordingLogger::new();
    let _guard = logs.install();
    let rt = NetworkRuntime::default();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let record = Arc::clone(&seen);
    let calls = Arc::new(Mutex::new(0_usize));
    let c = NetworkCall {
        on_progress: Some(Arc::new(move |e: &ProgressEvent| {
            let n = {
                let mut calls = calls.lock().unwrap();
                *calls += 1;
                *calls
            };
            assert_ne!(n, 1, "listener defect");
            if let ProgressEvent::Message(m) = e {
                record.lock().unwrap().push(m.text.clone());
            }
        })),
        ..call("fetch")
    };
    let r = block(run_network(&rt, &c, |_no, o| {
        fake_operation(
            |_cancel, emit| async move {
                emit.emit(msg("hi"));
                emit.emit(msg("second"));
                Ok("done")
            },
            &o.cancel,
        )
    }));
    assert_eq!(r.unwrap(), "done");
    assert_eq!(*seen.lock().unwrap(), ["second"]);
    assert!(
        logs.messages(Some(LogLevel::Error))
            .contains(&"progress listener threw".to_owned())
    );
}

#[test]
fn returns_the_operation_result_without_iterating_when_nobody_listens() {
    let rt = NetworkRuntime::default();
    let r: gitaverse_kernel::Result<()> = block(run_network(&rt, &call("fetch"), |_no, o| {
        fake_operation(|_c, _e| async { Err(AppError::cancelled()) }, &o.cancel)
    }));
    assert!(r.is_err());
}
