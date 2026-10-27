//! Port of `remote/fetch.test.ts`: `FetchService::fetch` over the unit-test world.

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

use futures_lite::future::zip;
use gitaverse_app_commands::{RecordedMessage, RunOptions};
use gitaverse_app_remote::{FetchCallOptions, FetchRequest, NetworkCallOptions, RemoteServices};
use gitaverse_app_session::RepoWriteOptions;
use gitaverse_domain::{ChangeArea, Oid};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{
    FetchOptions, FetchRemotes, ProgressEvent, ProxySettings, RefChange, RefChangeKind,
};
use serde_json::json;
use support::world::{
    CallArgs, FakeAskpass, RemoteWorld, ServicesOptions, WorldHarness, services_of, world_harness,
};
use support::{block, code_of, settle, value};

struct T {
    h: WorldHarness,
    s: RemoteServices,
}

fn setup() -> T {
    block(async {
        let h = world_harness(RemoteWorld::new()).await;
        let s = services_of(&h, ServicesOptions::default());
        T { h, s }
    })
}

impl T {
    fn fetch(
        &self,
        req: FetchRequest,
    ) -> gitaverse_kernel::Result<gitaverse_app_remote::FetchOutcome> {
        block(
            self.s
                .fetch
                .fetch(&self.h.session, &req, &FetchCallOptions::default()),
        )
    }

    fn local_ref(&self, name: &str) -> Option<Oid> {
        self.h.world.local().ref_oid(name)
    }
}

impl Drop for T {
    fn drop(&mut self) {
        self.s.dispose();
        block(self.h.dispose());
    }
}

/// Advances the remote's `main` by one commit and returns it.
fn advance_remote(t: &T) -> Oid {
    let w = &t.h.world;
    let tip = w.remote_ref("origin", "refs/heads/main");
    let parents: Vec<Oid> = tip.into_iter().collect();
    let c = w.commit(&parents, &[("r.txt", "remote\n")], "c");
    w.set_remote_ref("origin", "refs/heads/main", &c);
    c
}

fn change(r: &str, kind: RefChangeKind, from: Option<&Oid>, to: Option<&Oid>) -> RefChange {
    RefChange {
        ref_name: r.to_owned(),
        kind,
        from: from.cloned(),
        to: to.cloned(),
    }
}

fn fetch_args(t: &T) -> Vec<FetchOptions> {
    t.h.world
        .calls_of("fetch")
        .into_iter()
        .filter_map(|c| match c.args {
            CallArgs::Fetch(f) => Some(f),
            _ => None,
        })
        .collect()
}

#[test]
fn fetches_every_remote_journals_the_ref_changes_and_undo_moves_them_back() {
    let t = setup();
    let base = t.h.world.tracked();
    let next = advance_remote(&t);
    t.h.world
        .set_remote_ref("origin", "refs/heads/feature", &next);
    t.h.world.set_remote_ref("origin", "refs/tags/v1", &base);
    let r = value(t.fetch(FetchRequest::default()));
    assert_eq!(r.remotes, FetchRemotes::All);
    assert_eq!(
        r.updates,
        vec![
            change(
                "refs/remotes/origin/feature",
                RefChangeKind::Created,
                None,
                Some(&next)
            ),
            change(
                "refs/remotes/origin/main",
                RefChangeKind::Updated,
                Some(&base),
                Some(&next)
            ),
            change("refs/tags/v1", RefChangeKind::Created, None, Some(&base)),
        ]
    );
    assert!(r.journal_entry_id.is_some());
    assert!(r.warnings.is_empty());
    assert_eq!(
        fetch_args(&t)[0],
        FetchOptions {
            remotes: FetchRemotes::All,
            ..FetchOptions::default()
        }
    );

    value(block(t.h.undo()));
    assert_eq!(t.local_ref("refs/remotes/origin/main"), Some(base.clone()));
    assert!(t.local_ref("refs/remotes/origin/feature").is_none());
    assert!(t.local_ref("refs/tags/v1").is_none());

    value(block(t.h.redo()));
    assert_eq!(t.local_ref("refs/remotes/origin/main"), Some(next));
    assert_eq!(t.local_ref("refs/tags/v1"), Some(base));
}

#[test]
fn undo_of_a_pruning_fetch_recreates_the_deleted_tracking_ref() {
    let t = setup();
    let base = t.h.world.tracked();
    t.h.world.local().set_ref("refs/remotes/origin/gone", &base);
    let r = value(t.fetch(FetchRequest {
        remotes: Some(FetchRemotes::Names(vec!["origin".to_owned()])),
        prune: Some(true),
        ..FetchRequest::default()
    }));
    assert_eq!(
        r.updates,
        vec![change(
            "refs/remotes/origin/gone",
            RefChangeKind::Deleted,
            Some(&base),
            None
        )]
    );
    assert_eq!(
        fetch_args(&t)[0],
        FetchOptions {
            remotes: FetchRemotes::Names(vec!["origin".to_owned()]),
            prune: true,
            ..FetchOptions::default()
        }
    );
    value(block(t.h.undo()));
    assert_eq!(t.local_ref("refs/remotes/origin/gone"), Some(base));
}

#[test]
fn undo_refuses_undo_conflict_and_changes_nothing_when_a_fetched_ref_moved_since() {
    let t = setup();
    let base = t.h.world.tracked();
    let next = advance_remote(&t);
    t.h.world
        .set_remote_ref("origin", "refs/heads/other", &next);
    value(t.fetch(FetchRequest::default()));
    let moved = t.h.world.child(&next);
    t.h.world
        .local()
        .set_ref("refs/remotes/origin/main", &moved);
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::UndoConflict);
    assert_eq!(t.local_ref("refs/remotes/origin/main"), Some(moved.clone()));
    assert_eq!(t.local_ref("refs/remotes/origin/other"), Some(next));
    assert_ne!(base, moved);
}

#[test]
fn a_failing_ref_update_part_way_rolls_back_the_refs_already_moved() {
    let t = setup();
    let base = t.h.world.tracked();
    let next = advance_remote(&t);
    t.h.world.set_remote_ref("origin", "refs/heads/zz", &next);
    value(t.fetch(FetchRequest::default()));
    // Undo moves origin/main back first, then deletes origin/zz: make the delete fail.
    t.h.world
        .local()
        .fail_next("refUpdate.delete", ErrorCode::Io);
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::Io);
    assert_eq!(t.local_ref("refs/remotes/origin/main"), Some(next.clone()));
    assert_eq!(t.local_ref("refs/remotes/origin/zz"), Some(next));
    value(block(t.h.undo()));
    assert_eq!(t.local_ref("refs/remotes/origin/main"), Some(base));
}

#[test]
fn a_ref_that_moved_between_the_check_and_the_update_is_an_undo_conflict_rolled_back() {
    let t = setup();
    t.h.world.tracked();
    advance_remote(&t);
    value(t.fetch(FetchRequest::default()));
    t.h.world
        .local()
        .fail_next("refUpdate.update", ErrorCode::PreconditionFailed);
    assert_eq!(code_of(block(t.h.undo())), ErrorCode::UndoConflict);
}

#[test]
fn does_not_journal_a_fetch_that_changed_nothing() {
    let t = setup();
    t.h.world.tracked();
    let r = value(t.fetch(FetchRequest::default()));
    assert!(r.updates.is_empty());
    assert!(r.journal_entry_id.is_none());
    assert!(block(t.h.entries()).is_empty());
}

#[test]
fn record_false_refreshes_but_leaves_the_undo_history_alone() {
    let t = setup();
    t.h.world.tracked();
    advance_remote(&t);
    let r = value(block(t.s.fetch.fetch(
        &t.h.session,
        &FetchRequest::default(),
        &FetchCallOptions {
            record: false,
            ..FetchCallOptions::default()
        },
    )));
    assert_eq!(r.updates.len(), 1);
    assert!(r.journal_entry_id.is_none());
    assert!(block(t.h.entries()).is_empty());
}

#[test]
fn warns_fetch_not_recorded_when_the_refs_moved_again_before_recording() {
    let t = setup();
    t.h.world.tracked();
    let next = advance_remote(&t);
    // Something moves the fetched ref while the journal step waits for the lock.
    let (release, released) = gitaverse_kernel::deferred::<()>();
    let world = t.h.world.clone();
    let touches = RepoWriteOptions::touching(&[ChangeArea::Refs]);
    let call = CallOptions::default();
    let req = FetchRequest::default();
    let fo = FetchCallOptions::default();
    let writing = t.h.session.lock.write(
        |_cancel| async move {
            released.await;
            let moved = world.child(&next);
            world.local().set_ref("refs/remotes/origin/main", &moved);
            Ok(())
        },
        &touches,
        &call,
    );
    let fetching = t.s.fetch.fetch(&t.h.session, &req, &fo);
    let (w, r) = block(zip(writing, async {
        let fetching = fetching;
        let (r, ()) = zip(fetching, async {
            settle(20).await;
            release.resolve(());
        })
        .await;
        r
    }));
    w.unwrap();
    let r = value(r);
    assert_eq!(r.updates.len(), 1);
    assert!(r.journal_entry_id.is_none());
    assert_eq!(
        r.warnings
            .iter()
            .map(|w| w.code.as_str())
            .collect::<Vec<_>>(),
        ["fetch.notRecorded"]
    );
}

#[test]
fn validates_the_request_before_touching_the_network() {
    let t = setup();
    for req in [
        FetchRequest {
            remotes: Some(FetchRemotes::Names(Vec::new())),
            ..FetchRequest::default()
        },
        FetchRequest {
            remotes: Some(FetchRemotes::Names(vec!["bad name".to_owned()])),
            ..FetchRequest::default()
        },
        FetchRequest {
            remotes: Some(FetchRemotes::Names(vec!["-x".to_owned()])),
            ..FetchRequest::default()
        },
        FetchRequest {
            depth: Some(0),
            ..FetchRequest::default()
        },
    ] {
        assert_eq!(code_of(t.fetch(req)), ErrorCode::InvalidArgument);
    }
    // TS `{ depth: 1.5 }` cannot be expressed: the depth is a `u32`.
    assert!(t.h.world.calls().is_empty());
}

#[test]
fn passes_every_option_through() {
    let t = setup();
    t.h.world.tracked();
    value(t.fetch(FetchRequest {
        remotes: Some(FetchRemotes::Names(vec!["origin".to_owned()])),
        prune: Some(false),
        prune_tags: Some(true),
        tags: Some(true),
        depth: Some(3),
        unshallow: Some(false),
    }));
    assert_eq!(
        fetch_args(&t)[0],
        FetchOptions {
            remotes: FetchRemotes::Names(vec!["origin".to_owned()]),
            prune: false,
            prune_tags: true,
            tags: Some(true),
            refspecs: Vec::new(),
            depth: Some(3),
            unshallow: false,
        }
    );
}

#[test]
fn returns_network_errors_nothing_journaled() {
    let t = setup();
    t.h.world.fail_next("fetch", ErrorCode::AuthFailed);
    assert_eq!(
        code_of(t.fetch(FetchRequest::default())),
        ErrorCode::AuthFailed
    );
    assert_eq!(
        code_of(t.fetch(FetchRequest {
            remotes: Some(FetchRemotes::Names(vec!["nope".to_owned()])),
            ..FetchRequest::default()
        })),
        ErrorCode::NotFound
    );
    assert!(block(t.h.entries()).is_empty());
}

#[test]
fn forwards_progress_events() {
    let t = setup();
    t.h.world.tracked();
    let seen: Arc<Mutex<Vec<ProgressEvent>>> = Arc::default();
    let record = Arc::clone(&seen);
    value(block(t.s.fetch.fetch(
        &t.h.session,
        &FetchRequest::default(),
        &FetchCallOptions {
            network: NetworkCallOptions {
                on_progress: Some(Arc::new(move |e: &ProgressEvent| {
                    record.lock().unwrap().push(e.clone());
                })),
                ..NetworkCallOptions::default()
            },
            ..FetchCallOptions::default()
        },
    )));
    assert_eq!(*seen.lock().unwrap(), t.h.world.progress());
}

#[test]
fn kills_the_transfer_on_cancellation_cancelled() {
    let t = setup();
    t.h.world.tracked();
    let hold = t.h.world.hold();
    let cancel = CancellationToken::new();
    let o = FetchCallOptions {
        network: NetworkCallOptions {
            run: RunOptions::from(CallOptions::with_cancel(cancel.clone())),
            on_progress: None,
        },
        ..FetchCallOptions::default()
    };
    let (r, ()) = block(zip(
        t.s.fetch.fetch(&t.h.session, &FetchRequest::default(), &o),
        async {
            settle(10).await;
            cancel.cancel();
        },
    ));
    assert_eq!(code_of(r), ErrorCode::Cancelled);
    drop(hold);
}

#[test]
fn runs_the_transfer_outside_the_write_lock_reads_proceed_while_it_is_in_flight() {
    let t = setup();
    t.h.world.tracked();
    advance_remote(&t);
    let hold = t.h.world.hold();
    let session = &t.h.session;
    let (r, ()) = block(zip(
        t.s.fetch.fetch(
            session,
            &FetchRequest::default(),
            &FetchCallOptions::default(),
        ),
        async move {
            settle(10).await;
            assert!(!session.lock.state().writer);
            let read = session
                .lock
                .worktree_read(|_c| async { Ok("diff") }, &CallOptions::default())
                .await;
            assert_eq!(read.unwrap(), "diff");
            let snap = session
                .lock
                .snapshot_read(|_c| async { Ok("graph") }, &CallOptions::default())
                .await;
            assert!(snap.is_ok());
            drop(hold);
        },
    ));
    assert_eq!(value(r).updates.len(), 1);
}

#[test]
fn serialises_fetches_of_one_repository() {
    let t = setup();
    t.h.world.tracked();
    let hold = t.h.world.hold();
    let o = FetchCallOptions::default();
    let req = FetchRequest::default();
    let world = t.h.world.clone();
    let ((a, b), ()) = block(zip(
        zip(
            t.s.fetch.fetch(&t.h.session, &req, &o),
            t.s.fetch.fetch(&t.h.session, &req, &o),
        ),
        async move {
            settle(10).await;
            assert_eq!(world.calls_of("fetch").len(), 1);
            world.release_hold();
            drop(hold);
        },
    ));
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(t.h.world.calls_of("fetch").len(), 2);
}

#[test]
fn goes_through_an_askpass_session_bound_to_the_credential_flow() {
    let h = block(world_harness(RemoteWorld::new()));
    let askpass = FakeAskpass::new();
    let s = services_of(
        &h,
        ServicesOptions {
            askpass: Some(Arc::new(askpass.clone())),
            credential_timeout: Some(std::time::Duration::from_secs(1)),
            ..ServicesOptions::default()
        },
    );
    h.world.tracked();
    value(block(s.fetch.fetch(
        &h.session,
        &FetchRequest::default(),
        &FetchCallOptions::default(),
    )));
    let call = h.world.calls_of("fetch").remove(0);
    let env = call.options.unwrap().askpass_env.unwrap();
    assert_eq!(
        env.get("GIT_ASKPASS").map(String::as_str),
        Some("/fake/askpass")
    );
    assert_eq!(askpass.released(), 1);
    s.dispose();
    block(h.dispose());
}

#[test]
fn applies_the_per_command_proxy_settings() {
    let t = setup();
    t.h.world.tracked();
    let settings = ProxySettings {
        url: Some("http://proxy.test:3128".to_owned()),
        no_proxy: None,
        ca_info: Some("/ca.pem".into()),
    };
    value(t.s.proxy.configure(Some(&settings)));
    value(t.fetch(FetchRequest::default()));
    let call = t.h.world.calls().remove(0);
    assert_eq!(call.options.unwrap().proxy, Some(settings));
}

#[test]
fn the_fetch_command_describes_itself_and_is_listed_as_a_network_command() {
    let t = setup();
    let d =
        t.h.registry
            .list()
            .into_iter()
            .find(|x| x.command_type == "fetch")
            .unwrap();
    assert_eq!(
        serde_json::to_value(d).unwrap(),
        json!({ "type": "fetch", "kind": "network", "undoable": true, "cancellable": "queued-only" })
    );
    let handler = t.h.registry.get("fetch").unwrap();
    let oid = "a".repeat(40);
    let update =
        json!({ "ref": "refs/remotes/origin/x", "kind": "created", "from": null, "to": oid });
    let all = Arc::clone(&handler)
        .prepare(&json!({ "remotes": "all", "updates": [update] }))
        .ok()
        .unwrap();
    assert_eq!(all.describe().key, "remote.cmd.fetchAll");
    let some = handler
        .prepare(&json!({ "remotes": ["a", "b"], "updates": [update] }))
        .ok()
        .unwrap();
    let described = RecordedMessage::from(some.describe());
    assert_eq!(described.params.unwrap()["remotes"], "a, b");
}

#[test]
fn the_fetch_record_schema_refuses_malformed_changes() {
    let t = setup();
    let oid = "a".repeat(40);
    for params in [
        json!({ "remotes": "all", "updates": [] }),
        json!({ "remotes": [], "updates": [{ "ref": "refs/x", "kind": "created", "from": null, "to": oid }] }),
        json!({ "remotes": "all", "updates": [{ "ref": "refs/gitaverse/undo", "kind": "created", "from": null, "to": oid }] }),
        json!({ "remotes": "all", "updates": [{ "ref": "refs/x", "kind": "created", "from": oid, "to": oid }] }),
        json!({ "remotes": "all", "updates": [{ "ref": "refs/x", "kind": "updated", "from": oid, "to": oid }] }),
        json!({ "remotes": "all", "updates": [{ "ref": "refs/x", "kind": "deleted", "from": null, "to": null }] }),
        json!({ "remotes": "all", "updates": [{ "ref": "refs/x", "kind": "created", "from": null, "to": "zz" }] }),
        json!({ "remotes": "all", "updates": [{ "ref": "bad ref", "kind": "created", "from": null, "to": oid }] }),
    ] {
        assert_eq!(
            code_of(block(t.h.run("fetch", params.clone()))),
            ErrorCode::InvalidArgument,
            "{params}"
        );
    }
}
