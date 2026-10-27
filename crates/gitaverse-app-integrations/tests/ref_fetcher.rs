//! Port of `integrations/ref-fetcher.test.ts`: `remote_port_ref_fetcher` over a scripted
//! `RemotePort` (only `fetch` answers; TS passes a `{ fetch }` object).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};

use gitaverse_app_integrations::remote_port_ref_fetcher;
use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result, ResultStream, StreamSummary};
use gitaverse_ports::{
    CloneOptions, CloneResult, FetchOptions, FetchRemotes, FetchResult, LfsStatus, LsRemoteOptions,
    LsRemoteResult, NetworkOperation, NetworkOptions, ProgressEvent, PushOptions, PushResult,
    Remote, RemoteAddOptions, RemotePort, RemoteSetUrlOptions,
};
use support::{FakeSessionOptions, block, code_of, err, fake_session, lock, must};

fn op<R: Send + 'static>(r: Result<R>) -> NetworkOperation<R> {
    NetworkOperation {
        progress: ResultStream::<ProgressEvent>::new(|_push, _token| async {
            Ok(StreamSummary {
                count: 0,
                partial: false,
            })
        }),
        result: Box::pin(std::future::ready(r)),
    }
}

/// A remote port whose `fetch` records its options and answers with `answer`; every other
/// method is unused (`Unsupported`).
struct ScriptedRemote {
    seen: Mutex<Vec<FetchOptions>>,
    answer: Option<ErrorCode>,
}

fn unused<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    Box::pin(std::future::ready(Err(err(ErrorCode::Unsupported))))
}

impl RemotePort for ScriptedRemote {
    fn list<'a>(
        &'a self,
        _r: &'a RepositoryInfo,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        unused()
    }

    fn add<'a>(
        &'a self,
        _r: &'a RepositoryInfo,
        _a: &'a RemoteAddOptions,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        unused()
    }

    fn remove<'a>(
        &'a self,
        _r: &'a RepositoryInfo,
        _n: &'a str,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unused()
    }

    fn rename<'a>(
        &'a self,
        _r: &'a RepositoryInfo,
        _f: &'a str,
        _t: &'a str,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        unused()
    }

    fn set_url<'a>(
        &'a self,
        _r: &'a RepositoryInfo,
        _n: &'a str,
        _u: &'a str,
        _s: &'a RemoteSetUrlOptions,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Remote>> {
        unused()
    }

    fn ls_remote<'a>(
        &'a self,
        _r: Option<&'a RepositoryInfo>,
        _x: &'a str,
        _l: &'a LsRemoteOptions,
        _n: &'a NetworkOptions,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LsRemoteResult>> {
        unused()
    }

    fn fetch(
        &self,
        _repo: &RepositoryInfo,
        fetch: &FetchOptions,
        _network: &NetworkOptions,
        _opts: &CallOptions,
    ) -> NetworkOperation<FetchResult> {
        lock(&self.seen).push(fetch.clone());
        op(match self.answer {
            Some(c) => Err(err(c)),
            None => Ok(FetchResult::default()),
        })
    }

    fn push(
        &self,
        _r: &RepositoryInfo,
        _p: &PushOptions,
        _n: &NetworkOptions,
        _o: &CallOptions,
    ) -> NetworkOperation<PushResult> {
        op(Err(err(ErrorCode::Unsupported)))
    }

    fn clone_repository(
        &self,
        _u: &str,
        _d: &Path,
        _c: &CloneOptions,
        _n: &NetworkOptions,
        _o: &CallOptions,
    ) -> NetworkOperation<CloneResult> {
        op(Err(err(ErrorCode::Unsupported)))
    }

    fn lfs_status<'a>(
        &'a self,
        _r: &'a RepositoryInfo,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<LfsStatus>> {
        unused()
    }
}

fn remote(answer: Option<ErrorCode>) -> Arc<ScriptedRemote> {
    Arc::new(ScriptedRemote {
        seen: Mutex::new(Vec::new()),
        answer,
    })
}

#[test]
fn fetches_exactly_the_pr_refspec_from_the_named_remote_and_refreshes_refs() {
    let r = remote(None);
    let f = remote_port_ref_fetcher(Arc::clone(&r) as _);
    let s = fake_session(FakeSessionOptions::default());
    let o = CallOptions::default();
    must(block(f.fetch_ref(
        &s,
        "origin",
        "+refs/pull/7/head:refs/remotes/origin/pr/7",
        &o,
    )));
    must(block(f.fetch_ref(
        &s,
        "up",
        "+refs/merge-requests/3/head:refs/remotes/up/pr/3",
        &o,
    )));
    assert_eq!(
        *lock(&r.seen),
        [
            FetchOptions {
                remotes: FetchRemotes::Names(vec!["origin".into()]),
                refspecs: vec!["+refs/pull/7/head:refs/remotes/origin/pr/7".into()],
                ..FetchOptions::default()
            },
            FetchOptions {
                remotes: FetchRemotes::Names(vec!["up".into()]),
                refspecs: vec!["+refs/merge-requests/3/head:refs/remotes/up/pr/3".into()],
                ..FetchOptions::default()
            },
        ]
    );
}

#[test]
fn refuses_anything_but_a_pr_refspec_and_passes_fetch_errors_through() {
    let r = remote(Some(ErrorCode::AuthFailed));
    let f = remote_port_ref_fetcher(Arc::clone(&r) as _);
    let s = fake_session(FakeSessionOptions::default());
    let o = CallOptions::default();
    for spec in [
        "+refs/heads/*:refs/heads/*",
        "refs/pull/1/head:refs/heads/main",
        "--upload-pack=evil",
        "+refs/pull/1/head:refs/remotes/o/pr/1 x",
    ] {
        assert_eq!(
            code_of(&block(f.fetch_ref(&s, "origin", spec, &o))),
            ErrorCode::InvalidArgument,
            "{spec}"
        );
    }
    assert!(lock(&r.seen).is_empty());
    assert_eq!(
        code_of(&block(f.fetch_ref(
            &s,
            "origin",
            "+refs/pull/1/head:refs/remotes/origin/pr/1",
            &o
        ))),
        ErrorCode::AuthFailed
    );
}

#[test]
fn a_refresh_after_the_fetch_does_not_fail_it() {
    // TS makes `forceRefresh` reject; the Rust refresh cannot fail (it reports its own
    // failures as `refresh.failed` events). A stopped scheduler still lets the fetch succeed.
    let s = fake_session(FakeSessionOptions::default());
    s.refresh.stop();
    let f = remote_port_ref_fetcher(remote(None) as _);
    must(block(f.fetch_ref(
        &s,
        "origin",
        "+refs/pull/1/head:refs/remotes/origin/pr/1",
        &CallOptions::default(),
    )));
}
