//! Port of the harness-backed cases of `commands/internal/internal.test.ts` (registry, command
//! engine, `readRefs`, `transition`). The pure cases (refs blob, `stableHash`, identity helpers,
//! guarantees) are unit tests next to their modules.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_app_commands::undo_support::{RefScope, TransitionOptions, read_refs, transition};
use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandDescriptor, CommandRegistry, RecordedHead,
    RecordedState, command_engine,
};
use gitaverse_application_testing::commands::{
    FAKE_ROOT, FakeHead, Harness, HarnessOptions, make_harness, text,
};
use gitaverse_domain::{HeadKind, Oid, Ref, RefName, RefObjectType, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, CallOptions, DetailValue, ErrorCode, Release, Result};
use gitaverse_ports::{RefEnrichField, RefListOptions, RefsPort, WriteTreeOptions};
use support::{code, probe, run};

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

async fn bare_harness() -> Harness {
    make_harness(HarnessOptions {
        samples: false,
        ..HarnessOptions::default()
    })
    .await
}

// describe('CommandRegistry')

#[test]
fn registers_lists_sorted_descriptors_and_releases_idempotently() {
    let reg = CommandRegistry::new();
    let a: Release = reg.register(probe().of_type("tag.create").build()).unwrap();
    reg.register(
        probe()
            .of_type("branch.create")
            .cancellable(CancellationClass::Cooperative)
            .undoable(false)
            .build(),
    )
    .unwrap()
    .detach();
    assert_eq!(
        reg.list(),
        [
            CommandDescriptor {
                command_type: "branch.create".to_owned(),
                category: CommandCategory::Local,
                undoable: false,
                cancellable: CancellationClass::Cooperative,
            },
            CommandDescriptor {
                command_type: "tag.create".to_owned(),
                category: CommandCategory::Local,
                undoable: true,
                cancellable: CancellationClass::QueuedOnly,
            },
        ]
    );
    assert_eq!(reg.get("tag.create").unwrap().command_type(), "tag.create");
    assert!(reg.get("nope").is_none());
    let dup = reg.register(probe().of_type("tag.create").build());
    let e = dup.unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    assert!(e.cause().unwrap().message.contains("already registered"));
    // A `Release` is consumed: releasing twice (and releasing after a replacement) cannot be
    // written in Rust; the replacement guard is covered by `b` below.
    a.release();
    assert!(reg.get("tag.create").is_none());
    let b = reg.register(probe().of_type("tag.create").build()).unwrap();
    assert!(reg.get("tag.create").is_some());
    b.release();
    assert_eq!(
        reg.list()
            .into_iter()
            .map(|d| d.command_type)
            .collect::<Vec<_>>(),
        ["branch.create"]
    );
}

// describe('commandEngine')

#[test]
fn keeps_real_ports_and_fills_missing_write_ports_with_unsupported() {
    run(async {
        let h = bare_harness().await;
        let engine = command_engine(&h.session.engine);
        assert!(Arc::ptr_eq(
            &engine.ref_update,
            h.session.engine.ref_update.as_ref().unwrap()
        ));
        let e = engine
            .submodule
            .list(&h.session.info, &CallOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Unsupported);
        assert_eq!(
            e.details().get("port").and_then(DetailValue::as_str),
            Some("submodule")
        );
        assert_eq!(
            e.details().get("method").and_then(DetailValue::as_str),
            Some("list")
        );
        // TS also checks that the Null object is not thenable and has no symbol keys
        // (JavaScript-only; waived).
        let mut bare = h.session.engine.clone();
        bare.ref_update = None;
        let e2 = command_engine(&bare);
        assert!(
            e2.ref_update
                .write_tree(
                    &h.session.info,
                    &WriteTreeOptions::default(),
                    &CallOptions::default()
                )
                .await
                .is_err()
        );
        h.dispose().await;
    });
}

// describe('readRefs')

/// A refs port that also lists `refs/gitaverse/undo` (a leaky port).
struct LeakyRefs(Arc<dyn RefsPort>);

impl RefsPort for LeakyRefs {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        Box::pin(async move {
            let mut refs = self.0.list(repo, list, opts).await?;
            refs.push(Ref {
                name: RefName::parse("refs/gitaverse/undo").unwrap(),
                oid: oid('a'),
                object_type: RefObjectType::Commit,
                peeled: None,
                is_head: false,
                upstream: None,
                upstream_remote: None,
                track: None,
                worktree_path: None,
                annotation: None,
                ahead_behind_head: None,
            });
            Ok(refs)
        })
    }

    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        self.0.enrich(repo, refs, fields, opts)
    }

    fn stashes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<gitaverse_domain::StashRef>>> {
        self.0.stashes(repo, opts)
    }
}

#[test]
fn never_records_our_own_refs_even_when_a_port_lists_them() {
    run(async {
        let h = bare_harness().await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        let mut leaky = h.context();
        leaky.engine.refs = Arc::new(LeakyRefs(Arc::clone(&leaky.engine.refs)));
        let all = read_refs(&leaky, &RefScope::All).await.unwrap();
        assert_eq!(all.keys().collect::<Vec<_>>(), ["refs/heads/main"]);
        assert!(
            read_refs(&leaky, &RefScope::Names(vec![]))
                .await
                .unwrap()
                .is_empty()
        );
        // An empty name list does not ask the refs port at all.
        h.fake.fail_next("refs.list", ErrorCode::Io);
        assert_eq!(
            read_refs(&h.context(), &RefScope::Names(vec![])).await,
            Ok(BTreeMap::new())
        );
        h.dispose().await;
    });
}

// describe('transition')

async fn setup() -> Harness {
    let h = bare_harness().await;
    h.fake.commit_files(&[("a.txt", "a\n")], "c");
    h
}

fn head(kind: HeadKind, r: Option<&str>, o: Option<&Oid>) -> RecordedHead {
    RecordedHead {
        kind,
        ref_name: r.map(str::to_owned),
        oid: o.map(|o| o.as_str().to_owned()),
    }
}

fn state(head: RecordedHead, refs: &[(&str, Option<&str>)]) -> RecordedState {
    RecordedState {
        head,
        refs: refs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
            .collect::<BTreeMap<_, _>>(),
        index_tree: None,
    }
}

fn opts() -> TransitionOptions {
    TransitionOptions {
        index: false,
        worktree_from: None,
        reason: "r".to_owned(),
    }
}

#[test]
fn moves_head_before_the_refs_so_a_refused_detaching_checkout_changes_nothing() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let c1 = h.fake.head_oid().unwrap();
        h.fake.set_ref("refs/heads/x", &c1);
        h.fake
            .fail_next("branch.checkout", ErrorCode::WouldOverwrite);
        let r = transition(
            &ctx,
            &state(
                head(HeadKind::Branch, Some("refs/heads/main"), Some(&c1)),
                &[("refs/heads/x", Some(c1.as_str()))],
            ),
            &state(
                head(HeadKind::Detached, None, Some(&c1)),
                &[("refs/heads/x", None)],
            ),
            &opts(),
        )
        .await;
        assert_eq!(code(&r), Some(ErrorCode::UndoConflict));
        assert_eq!(h.fake.ref_oid("refs/heads/x"), Some(c1));
        assert_eq!(
            h.fake.head(),
            FakeHead::Branch("refs/heads/main".to_owned())
        );
        assert_eq!(h.fake.count_calls("refUpdate.delete"), 0);
        h.dispose().await;
    });
}

#[test]
fn moves_head_between_branch_detached_and_unborn_states() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let c1 = h.fake.head_oid().unwrap();
        let c2 = h.fake.commit_files(&[("b.txt", "b\n")], "c");
        let on_main = state(
            head(HeadKind::Branch, Some("refs/heads/main"), Some(&c2)),
            &[],
        );
        let detached1 = state(head(HeadKind::Detached, None, Some(&c1)), &[]);
        let detached2 = state(head(HeadKind::Detached, None, Some(&c2)), &[]);
        // Symbolic → detached: a detaching checkout.
        assert!(
            transition(&ctx, &on_main, &detached1, &opts())
                .await
                .is_ok()
        );
        assert_eq!(h.fake.head(), FakeHead::Detached(c1.clone()));
        assert!(h.fake.count_calls("branch.checkout") > 0);
        // Detached → detached: update-ref HEAD.
        assert!(
            transition(&ctx, &detached1, &detached2, &opts())
                .await
                .is_ok()
        );
        assert_eq!(h.fake.head(), FakeHead::Detached(c2));
        // Detached → branch (also unborn): symbolic-ref.
        let unborn = state(head(HeadKind::Unborn, Some("refs/heads/orphan"), None), &[]);
        assert!(transition(&ctx, &detached2, &unborn, &opts()).await.is_ok());
        assert_eq!(
            h.fake.head(),
            FakeHead::Branch("refs/heads/orphan".to_owned())
        );
        // HEAD elsewhere than expected → UndoConflict.
        let e = transition(&ctx, &detached1, &on_main, &opts())
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::UndoConflict);
        assert_eq!(
            e.details().get("what").and_then(DetailValue::as_str),
            Some("head")
        );
        h.dispose().await;
    });
}

#[test]
fn reports_incomplete_recorded_heads_and_racing_head_updates() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let c1 = h.fake.head_oid().unwrap();
        let main = state(
            head(HeadKind::Branch, Some("refs/heads/main"), Some(&c1)),
            &[],
        );
        let to = |kind, r: Option<&str>, o: Option<&str>| {
            state(
                RecordedHead {
                    kind,
                    ref_name: r.map(str::to_owned),
                    oid: o.map(str::to_owned),
                },
                &[],
            )
        };
        let no_ref = transition(&ctx, &main, &to(HeadKind::Branch, None, None), &opts()).await;
        assert_eq!(code(&no_ref), Some(ErrorCode::PreconditionFailed));
        let no_oid = transition(&ctx, &main, &to(HeadKind::Detached, None, None), &opts()).await;
        assert_eq!(code(&no_oid), Some(ErrorCode::PreconditionFailed));
        let bad_ref = transition(
            &ctx,
            &main,
            &to(HeadKind::Branch, Some("bad ref"), None),
            &opts(),
        )
        .await;
        assert!(bad_ref.is_err());
        let bad_oid = transition(
            &ctx,
            &main,
            &to(HeadKind::Detached, None, Some("zz")),
            &opts(),
        )
        .await;
        assert!(bad_oid.is_err());
        let detached_c1 = to(HeadKind::Detached, None, Some(c1.as_str()));
        h.fake
            .fail_next("branch.checkout", ErrorCode::WouldOverwrite);
        let blocked = transition(&ctx, &main, &detached_c1, &opts()).await;
        assert_eq!(code(&blocked), Some(ErrorCode::UndoConflict));
        h.fake.fail_next("branch.checkout", ErrorCode::Io);
        let io = transition(&ctx, &main, &detached_c1, &opts()).await;
        assert_eq!(code(&io), Some(ErrorCode::Io));
        h.fake.set_head(FakeHead::Detached(c1.clone()));
        let det = detached_c1.clone();
        let e_oid = oid('e');
        let to_e = to(HeadKind::Detached, None, Some(e_oid.as_str()));
        h.fake
            .fail_next("refUpdate.update", ErrorCode::PreconditionFailed);
        let race = transition(&ctx, &det, &to_e, &opts()).await;
        assert_eq!(code(&race), Some(ErrorCode::UndoConflict));
        h.fake.fail_next("refUpdate.update", ErrorCode::Io);
        let race_io = transition(&ctx, &det, &to_e, &opts()).await;
        assert_eq!(code(&race_io), Some(ErrorCode::Io));
        h.fake.fail_next("discovery.head", ErrorCode::Io);
        let head_io = transition(&ctx, &det, &main, &opts()).await;
        assert_eq!(code(&head_io), Some(ErrorCode::Io));
        let bad_current = transition(
            &ctx,
            &to(HeadKind::Detached, None, Some("zz")),
            &detached_c1,
            &opts(),
        )
        .await;
        assert!(bad_current.is_err());
        h.dispose().await;
    });
}

#[test]
fn validates_recorded_refs_and_index_trees_and_restores_worktree_paths() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let main = || head(HeadKind::Branch, Some("refs/heads/main"), None);
        let a40 = oid('a');
        let bad_name = transition(
            &ctx,
            &state(main(), &[("bad ref", None)]),
            &state(main(), &[("bad ref", Some(a40.as_str()))]),
            &opts(),
        )
        .await;
        assert!(bad_name.is_err());
        let c1 = h.fake.head_oid().unwrap();
        h.fake.set_ref("refs/heads/x", &c1);
        let bad_old = transition(
            &ctx,
            &state(main(), &[("refs/heads/x", Some("zz"))]),
            &state(main(), &[("refs/heads/x", Some(c1.as_str()))]),
            &opts(),
        )
        .await;
        assert!(bad_old.is_err());
        let bad_new = transition(
            &ctx,
            &state(main(), &[("refs/heads/x", Some(c1.as_str()))]),
            &state(main(), &[("refs/heads/x", Some("zz"))]),
            &opts(),
        )
        .await;
        assert!(bad_new.is_err());
        h.fake.fail_next("refs.list", ErrorCode::Io);
        let list_io = transition(
            &ctx,
            &state(main(), &[("refs/heads/x", Some(c1.as_str()))]),
            &state(main(), &[("refs/heads/x", None)]),
            &opts(),
        )
        .await;
        assert_eq!(code(&list_io), Some(ErrorCode::Io));
        let tree = ctx
            .engine
            .ref_update
            .write_tree(
                ctx.info(),
                &WriteTreeOptions::default(),
                &CallOptions::default(),
            )
            .await
            .unwrap();
        let with_tree = |t: &str| RecordedState {
            index_tree: Some(t.to_owned()),
            ..state(main(), &[])
        };
        let index = TransitionOptions {
            index: true,
            ..opts()
        };
        let bad_tree = transition(&ctx, &with_tree(tree.as_str()), &with_tree("zz"), &index).await;
        assert!(bad_tree.is_err());
        h.fake.fail_next("refUpdate.readTree", ErrorCode::Io);
        let c40 = oid('c');
        let read_io = transition(
            &ctx,
            &with_tree(tree.as_str()),
            &with_tree(c40.as_str()),
            &index,
        )
        .await;
        assert_eq!(code(&read_io), Some(ErrorCode::Io));
        // The index is neither checked nor restored without `index`, or when one state has no
        // index tree (it was not captured).
        let calls =
            || h.fake.count_calls("refUpdate.writeTree") + h.fake.count_calls("refUpdate.readTree");
        let before = calls();
        let a_tree = with_tree(a40.as_str());
        let c_tree = with_tree(c40.as_str());
        assert!(transition(&ctx, &a_tree, &c_tree, &opts()).await.is_ok());
        let no_tree = state(main(), &[]);
        assert!(transition(&ctx, &no_tree, &c_tree, &index).await.is_ok());
        assert!(transition(&ctx, &a_tree, &no_tree, &index).await.is_ok());
        assert_eq!(calls(), before);
        // Worktree restore from a commit.
        h.fake
            .fs()
            .seed_file(&format!("{FAKE_ROOT}/a.txt"), "changed\n");
        let same = state(main(), &[]);
        let restore = |paths: &[&str]| TransitionOptions {
            worktree_from: Some((c1.clone(), paths.iter().map(|p| (*p).to_owned()).collect())),
            ..opts()
        };
        assert!(
            transition(&ctx, &same, &same, &restore(&["a.txt"]))
                .await
                .is_ok()
        );
        assert_eq!(
            text(h.fake.fs().peek(&format!("{FAKE_ROOT}/a.txt"))).as_deref(),
            Some("a\n")
        );
        assert!(transition(&ctx, &same, &same, &restore(&[])).await.is_ok());
        h.fake.fail_next("workingTree.restore", ErrorCode::Io);
        let restore_io = transition(&ctx, &same, &same, &restore(&["a.txt"])).await;
        assert_eq!(code(&restore_io), Some(ErrorCode::Io));
        h.dispose().await;
    });
}
