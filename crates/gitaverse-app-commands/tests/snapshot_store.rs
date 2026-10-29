//! Port of `commands/snapshot-store.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gitaverse_app_commands::{
    RefsContent, RefsMode, RepoSnapshot, SnapshotKeep, SnapshotRefs, SnapshotSpec, SnapshotStore,
    SnapshotStoreOptions, UNDO_REF_NAME, WarningDetail,
};
use gitaverse_application_testing::commands::{
    FAKE_ROOT, GitObject, Harness, HarnessOptions, make_harness,
};
use gitaverse_domain::{HeadKind, Oid, RefName, RepoRelativePath, TreeEntry, TreeEntryType};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::Pathspec;
use serde_json::json;
use support::{MappedStatus, code, ref_name, run};

const DAY: Duration = Duration::from_hours(24);

fn none() -> CallOptions {
    CallOptions::default()
}

fn main_ref() -> RefName {
    ref_name("refs/heads/main")
}

fn spec(refs: SnapshotRefs, index: bool, backup: Option<Vec<Pathspec>>) -> SnapshotSpec {
    SnapshotSpec {
        refs,
        index,
        backup_paths: backup,
        include_ignored: false,
    }
}

fn names(n: &[RefName]) -> SnapshotRefs {
    SnapshotRefs::Names(n.to_vec())
}

async fn setup() -> Harness {
    let h = make_harness(HarnessOptions {
        samples: false,
        ..HarnessOptions::default()
    })
    .await;
    h.fake
        .commit_files(&[("a.txt", "a\n"), ("dir/b.txt", "b\n")], "c");
    h
}

fn now_ms(h: &Harness) -> u64 {
    u64::try_from(gitaverse_kernel::TimerSource::now(&h.clock).as_millis()).unwrap()
}

fn commit_of(h: &Harness, oid: &Oid) -> (Oid, Vec<Oid>, String) {
    match h.fake.object(oid.as_str()) {
        Some(GitObject::Commit {
            tree,
            parents,
            message,
        }) => (tree, parents, message),
        other => panic!("not a commit: {other:?}"),
    }
}

fn ids(list: &[RepoSnapshot]) -> Vec<String> {
    list.iter().map(|s| s.id.clone()).collect()
}

fn blob_entry(path: &str, oid: &Oid) -> TreeEntry {
    TreeEntry {
        path: RepoRelativePath::parse(path).unwrap(),
        mode: "100644".to_owned(),
        entry_type: TreeEntryType::Blob,
        oid: oid.clone(),
        size: None,
    }
}

// describe('SnapshotStore.take')

#[test]
fn records_head_and_exactly_the_listed_refs_missing_ones_as_absent() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let head = h.fake.head_oid().unwrap();
        let feature = ref_name("refs/heads/feature");
        let snap = h
            .snapshots
            .take(
                &ctx,
                &spec(names(&[main_ref(), feature]), false, None),
                &none(),
            )
            .await
            .unwrap();
        assert_eq!(snap.head.kind, HeadKind::Branch);
        assert_eq!(snap.head.ref_name, Some(main_ref()));
        assert_eq!(snap.head.oid.as_ref(), Some(&head));
        assert_eq!(snap.refs_mode, RefsMode::List);
        assert!(!snap.index_captured);
        assert!(snap.backup_paths.is_empty());
        assert_eq!(snap.worktree.as_str(), FAKE_ROOT);
        assert_eq!(snap.at, now_ms(&h));
        assert!(snap.warnings.is_empty());
        assert_eq!(snap.index_tree, None);
        assert_eq!(snap.backup, None);
        let (tree, parents, message) = commit_of(&h, &snap.commit);
        assert_eq!(snap.id, tree.as_str());
        let refs = h.snapshots.refs_of(&ctx, &snap, &none()).await.unwrap();
        assert_eq!(
            refs,
            RefsContent {
                mode: RefsMode::List,
                refs: BTreeMap::from([
                    ("refs/heads/main".to_owned(), Some(head.clone())),
                    ("refs/heads/feature".to_owned(), None),
                ]),
            }
        );
        assert_eq!(h.fake.ref_oid(UNDO_REF_NAME), Some(snap.commit.clone()));
        assert_eq!(parents, [head]);
        assert_eq!(message, "gitaverse snapshot\n\nprevious: none\n");
        assert_eq!(h.fake.count_calls("refUpdate.writeTree"), 0);
        h.dispose().await;
    });
}

#[test]
fn stores_all_refs_as_one_packed_blob_never_listing_refs_gitaverse() {
    run(async {
        let h = setup().await;
        let head = h.fake.head_oid().unwrap();
        for i in 0..300 {
            h.fake.set_ref(&format!("refs/tags/t-{i:03}"), &head);
        }
        let ctx = h.context();
        let all = spec(SnapshotRefs::All, false, None);
        let first = h.snapshots.take(&ctx, &all, &none()).await.unwrap();
        let before = h.fake.count_calls("refUpdate.hashObject");
        let snap = h.snapshots.take(&ctx, &all, &none()).await.unwrap();
        // One blob for the refs, one for the metadata, however many refs exist.
        assert_eq!(h.fake.count_calls("refUpdate.hashObject") - before, 2);
        let refs = h.snapshots.refs_of(&ctx, &snap, &none()).await.unwrap();
        assert_eq!(refs.mode, RefsMode::All);
        assert_eq!(refs.refs.len(), 301);
        assert!(!refs.refs.keys().any(|n| n.starts_with("refs/gitaverse/")));
        // The chain links the second snapshot to the first.
        assert_eq!(commit_of(&h, &snap.commit).1, [first.commit, head]);
        h.dispose().await;
    });
}

#[test]
fn captures_the_index_tree_or_skips_it_with_a_warning_when_the_index_is_unmerged() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let with_index = spec(names(&[]), true, None);
        let ok1 = h.snapshots.take(&ctx, &with_index, &none()).await.unwrap();
        assert!(ok1.index_captured);
        let head_tree = commit_of(&h, &h.fake.head_oid().unwrap()).0;
        assert_eq!(ok1.index_tree, Some(head_tree));
        h.fake.set_unmerged(true);
        let skipped = h.snapshots.take(&ctx, &with_index, &none()).await.unwrap();
        assert!(!skipped.index_captured);
        assert_eq!(skipped.index_tree, None);
        assert_eq!(
            skipped
                .warnings
                .iter()
                .map(|w| w.code.as_str())
                .collect::<Vec<_>>(),
            ["undo.indexNotCaptured"]
        );
        // Warnings survive a read back.
        let read = h
            .snapshots
            .read(&ctx, &skipped.id, None, &none())
            .await
            .unwrap();
        assert_eq!(read.warnings, skipped.warnings);
        h.dispose().await;
    });
}

#[test]
fn propagates_a_cancelled_index_capture() {
    run(async {
        let h = setup().await;
        h.fake
            .fail_next("refUpdate.writeTree", ErrorCode::Cancelled);
        let r = h
            .snapshots
            .take(&h.context(), &spec(names(&[]), true, None), &none())
            .await;
        assert_eq!(code(&r), Some(ErrorCode::Cancelled));
        h.dispose().await;
    });
}

#[test]
fn backs_up_only_dirty_discarded_paths_and_lists_them() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let everything = spec(names(&[]), true, Some(vec![Pathspec::new(".")]));
        let clean = h.snapshots.take(&ctx, &everything, &none()).await.unwrap();
        assert_eq!(clean.backup, None);
        assert!(clean.warnings.is_empty());
        h.fake.fs().seed([
            (format!("{FAKE_ROOT}/a.txt"), "changed\n"),
            (format!("{FAKE_ROOT}/new file ü.txt"), "n\n"),
        ]);
        let dirty = h.snapshots.take(&ctx, &everything, &none()).await.unwrap();
        let backup = dirty.backup.clone().unwrap();
        assert_eq!(dirty.backup_paths, ["a.txt", "new file ü.txt"]);
        assert_eq!(
            commit_of(&h, &dirty.commit).1,
            [clean.commit, h.fake.head_oid().unwrap(), backup]
        );
        let empty = h
            .snapshots
            .take(&ctx, &spec(names(&[]), false, Some(vec![])), &none())
            .await
            .unwrap();
        assert_eq!(empty.backup, None);
        h.dispose().await;
    });
}

#[test]
fn warns_when_some_discarded_files_could_not_be_backed_up() {
    run(async {
        let h = setup().await;
        h.fake
            .fs()
            .seed_file(&format!("{FAKE_ROOT}/a.txt"), "changed\n");
        let mut ctx = h.context();
        ctx.engine.status = MappedStatus::wrap(Arc::clone(&ctx.engine.status), |mut entries| {
            if let Some(first) = entries.first().cloned() {
                entries.push(gitaverse_domain::StatusEntry {
                    path_lossy: true,
                    ..first
                });
            }
            entries
        });
        let r = h
            .snapshots
            .take(
                &ctx,
                &spec(names(&[]), false, Some(vec![Pathspec::new(".")])),
                &none(),
            )
            .await
            .unwrap();
        assert_eq!(r.backup_paths, ["a.txt"]);
        assert_eq!(r.warnings.len(), 1);
        assert_eq!(r.warnings[0].code, "undo.backupPartial");
        assert_eq!(
            r.warnings[0].details,
            Some(BTreeMap::from([(
                "skipped".to_owned(),
                WarningDetail::from(1u64)
            )]))
        );
        h.dispose().await;
    });
}

#[test]
fn warns_instead_of_backing_up_above_the_size_cap_or_without_a_strategy() {
    run(async {
        let h = make_harness(HarnessOptions {
            samples: false,
            max_backup_bytes: Some(10),
            ..HarnessOptions::default()
        })
        .await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        h.fake.fs().seed_file(
            &format!("{FAKE_ROOT}/a.txt"),
            "this is longer than ten bytes\n",
        );
        let a = spec(names(&[]), false, Some(vec![Pathspec::new("a.txt")]));
        let big = h.snapshots.take(&h.context(), &a, &none()).await.unwrap();
        assert_eq!(big.backup, None);
        assert_eq!(big.warnings.len(), 1);
        assert_eq!(big.warnings[0].code, "undo.backupTooLarge");
        assert_eq!(
            serde_json::to_value(&big.warnings[0].details).unwrap(),
            json!({"bytes": 30, "maxBytes": 10})
        );
        let bare = SnapshotStore::new(Arc::new(h.clock.clone()), SnapshotStoreOptions::default());
        let none_ = bare.take(&h.context(), &a, &none()).await.unwrap();
        assert_eq!(
            none_
                .warnings
                .iter()
                .map(|w| w.code.as_str())
                .collect::<Vec<_>>(),
            ["undo.backupUnavailable"]
        );
        h.dispose().await;
    });
}

#[test]
fn propagates_backup_failures() {
    run(async {
        let h = setup().await;
        h.fake
            .fs()
            .seed_file(&format!("{FAKE_ROOT}/a.txt"), "changed\n");
        h.fake.fail_next("status.status", ErrorCode::Io);
        let r = h
            .snapshots
            .take(
                &h.context(),
                &spec(names(&[]), false, Some(vec![Pathspec::new(".")])),
                &none(),
            )
            .await;
        assert_eq!(code(&r), Some(ErrorCode::Io));
        h.dispose().await;
    });
}

#[test]
fn propagates_head_refs_and_object_failures() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let s = spec(names(&[main_ref()]), false, None);
        for method in [
            "discovery.head",
            "refs.list",
            "refUpdate.hashObject",
            "refUpdate.mktree",
            "refUpdate.commitTree",
            "log.revParse",
        ] {
            h.fake.fail_next(method, ErrorCode::Io);
            let r = h.snapshots.take(&ctx, &s, &none()).await;
            assert_eq!(code(&r), Some(ErrorCode::Io), "{method}");
        }
        // The metadata blob is the second hashObject call.
        h.fake.fail_nth("refUpdate.hashObject", 2, ErrorCode::Io);
        assert!(h.snapshots.take(&ctx, &s, &none()).await.is_err());
        h.dispose().await;
    });
}

#[test]
fn retries_when_another_writer_moved_the_chain_and_gives_up_after_three_attempts() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let s = spec(names(&[]), false, None);
        h.fake
            .fail_next("refUpdate.update", ErrorCode::PreconditionFailed);
        assert!(h.snapshots.take(&ctx, &s, &none()).await.is_ok());
        for _ in 0..3 {
            h.fake
                .fail_next("refUpdate.update", ErrorCode::PreconditionFailed);
        }
        let gave = h.snapshots.take(&ctx, &s, &none()).await;
        assert_eq!(code(&gave), Some(ErrorCode::PreconditionFailed));
        h.fake.fail_next("refUpdate.update", ErrorCode::Io);
        let io = h.snapshots.take(&ctx, &s, &none()).await;
        assert_eq!(code(&io), Some(ErrorCode::Io));
        h.dispose().await;
    });
}

#[test]
fn honours_an_aborted_call_signal() {
    run(async {
        let h = setup().await;
        h.fake
            .fs()
            .seed_file(&format!("{FAKE_ROOT}/a.txt"), "changed\n");
        let ac = CancellationToken::new();
        ac.cancel();
        let r = h
            .snapshots
            .take(
                &h.context(),
                &spec(names(&[]), false, Some(vec![Pathspec::new(".")])),
                &CallOptions::with_cancel(ac),
            )
            .await;
        assert_eq!(code(&r), Some(ErrorCode::Cancelled));
        h.dispose().await;
    });
}

// describe('SnapshotStore.read and list')

#[test]
fn finds_snapshots_by_id_newest_first_with_or_without_a_hint() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let mut ids_ = Vec::new();
        let mut commits = Vec::new();
        for _ in 0..4 {
            h.clock.advance(Duration::from_secs(1));
            let s = h
                .snapshots
                .take(&ctx, &spec(names(&[main_ref()]), true, None), &none())
                .await
                .unwrap();
            ids_.push(s.id);
            commits.push(s.commit.into_string());
        }
        let distinct: std::collections::BTreeSet<&String> = ids_.iter().collect();
        assert_eq!(distinct.len(), 4);
        let listed = h.snapshots.list(&ctx, &none()).await.unwrap();
        let mut reversed = ids_.clone();
        reversed.reverse();
        assert_eq!(ids(&listed), reversed);
        let oldest = h
            .snapshots
            .read(&ctx, &ids_[0], None, &none())
            .await
            .unwrap();
        assert_eq!(oldest.commit.as_str(), commits[0]);
        let before = h.fake.count_calls("log.commit");
        let hinted = h
            .snapshots
            .read(&ctx, &ids_[0], Some(&commits[0]), &none())
            .await
            .unwrap();
        assert_eq!(hinted.id, ids_[0]);
        assert_eq!(h.fake.count_calls("log.commit") - before, 1);
        // A stale or bogus hint falls back to the walk.
        let stale = h
            .snapshots
            .read(&ctx, &ids_[0], Some(&commits[3]), &none())
            .await
            .unwrap();
        assert_eq!(stale.id, ids_[0]);
        let bogus = h
            .snapshots
            .read(&ctx, &ids_[1], Some("not-an-oid"), &none())
            .await
            .unwrap();
        assert_eq!(bogus.id, ids_[1]);
        let missing_hint = h
            .snapshots
            .read(&ctx, &ids_[1], Some(&"f".repeat(40)), &none())
            .await
            .unwrap();
        assert_eq!(missing_hint.id, ids_[1]);
        let missing = h.snapshots.read(&ctx, "nope", None, &none()).await;
        assert_eq!(code(&missing), Some(ErrorCode::NotFound));
        h.dispose().await;
    });
}

#[test]
fn returns_an_empty_list_and_not_found_without_a_chain() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        assert!(h.snapshots.list(&ctx, &none()).await.unwrap().is_empty());
        let r = h.snapshots.read(&ctx, "x", None, &none()).await;
        assert_eq!(code(&r), Some(ErrorCode::NotFound));
        h.dispose().await;
    });
}

#[test]
fn reports_a_damaged_chain_and_unreadable_metadata_as_parse_error() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let head = h.fake.head_oid().unwrap();
        h.fake.set_ref(UNDO_REF_NAME, &head);
        let broken = h.snapshots.list(&ctx, &none()).await;
        assert_eq!(code(&broken), Some(ErrorCode::ParseError));

        let fake = &h.fake;
        let bad_meta = fake.put_blob("{not json");
        let refs_blob = fake.put_blob("# gitaverse refs v1 list\n");
        let tree = fake.put_tree(&[
            blob_entry("meta.json", &bad_meta),
            blob_entry("refs", &refs_blob),
        ]);
        let first = "gitaverse snapshot\n\nprevious: none\n";
        fake.set_ref(UNDO_REF_NAME, &fake.put_commit(&tree, &[], first));
        let json_err = h.snapshots.list(&ctx, &none()).await.unwrap_err();
        assert_eq!(json_err.code(), ErrorCode::ParseError);
        assert_eq!(json_err.message().key, "commands.snapshot.meta");

        let wrong_meta = fake.put_blob(r#"{"v":7}"#);
        let tree2 = fake.put_tree(&[
            blob_entry("meta.json", &wrong_meta),
            blob_entry("refs", &refs_blob),
        ]);
        fake.set_ref(UNDO_REF_NAME, &fake.put_commit(&tree2, &[], first));
        let schema = h.snapshots.list(&ctx, &none()).await;
        assert_eq!(code(&schema), Some(ErrorCode::ParseError));

        // A previous-link that does not match the first parent is not a snapshot commit.
        let meta = |extra: serde_json::Value| {
            let mut m = json!({
                "v": 1, "worktree": "/repo", "head": {"kind": "unborn", "ref": "refs/heads/main"},
                "at": 1, "refsMode": "list", "indexCaptured": false, "backupPaths": [], "warnings": []
            });
            m.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::to_string(&m).unwrap()
        };
        let good_meta = fake.put_blob(meta(json!({})));
        let tree3 = fake.put_tree(&[blob_entry("meta.json", &good_meta)]);
        fake.set_ref(
            UNDO_REF_NAME,
            &fake.put_commit(
                &tree3,
                std::slice::from_ref(&head),
                &format!("gitaverse snapshot\n\nprevious: {}\n", "1".repeat(40)),
            ),
        );
        let mismatch = h.snapshots.list(&ctx, &none()).await;
        assert_eq!(code(&mismatch), Some(ErrorCode::ParseError));
        // Without a refs entry the snapshot cannot be loaded.
        fake.set_ref(UNDO_REF_NAME, &fake.put_commit(&tree3, &[], first));
        let no_refs = h.snapshots.list(&ctx, &none()).await;
        assert_eq!(code(&no_refs), Some(ErrorCode::ParseError));
        // Bad oids in the metadata.
        for extra in [
            json!({"head": {"kind": "detached", "oid": "zz"}}),
            json!({"head": {"kind": "branch", "ref": "bad ref"}}),
            json!({"head": {"kind": "unborn"}, "indexTree": "x"}),
            json!({"head": {"kind": "unborn"}, "backup": "y"}),
        ] {
            let m = fake.put_blob(meta(extra.clone()));
            let t = fake.put_tree(&[blob_entry("meta.json", &m), blob_entry("refs", &refs_blob)]);
            fake.set_ref(UNDO_REF_NAME, &fake.put_commit(&t, &[], first));
            assert!(h.snapshots.list(&ctx, &none()).await.is_err(), "{extra}");
        }
        // A subject that is not ours.
        fake.set_ref(
            UNDO_REF_NAME,
            &fake.put_commit(&tree3, &[], "something else\n\nprevious: none\n"),
        );
        assert!(h.snapshots.list(&ctx, &none()).await.is_err());
        fake.set_ref(
            UNDO_REF_NAME,
            &fake.put_commit(&tree3, &[], "gitaverse snapshot\n\nprevious: nothex\n"),
        );
        assert!(h.snapshots.list(&ctx, &none()).await.is_err());
        fake.set_ref(
            UNDO_REF_NAME,
            &fake.put_commit(&tree3, &[], "gitaverse snapshot\n\nno link\n"),
        );
        assert!(h.snapshots.list(&ctx, &none()).await.is_err());
        h.dispose().await;
    });
}

#[test]
fn propagates_a_failing_tip_read_and_cancels_a_walk() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        h.snapshots
            .take(&ctx, &spec(names(&[]), false, None), &none())
            .await
            .unwrap();
        h.fake.fail_next("log.revParse", ErrorCode::Io);
        assert_eq!(
            code(&h.snapshots.list(&ctx, &none()).await),
            Some(ErrorCode::Io)
        );
        h.fake.fail_next("log.commit", ErrorCode::Io);
        assert_eq!(
            code(&h.snapshots.list(&ctx, &none()).await),
            Some(ErrorCode::Io)
        );
        h.fake.fail_next("blob.read", ErrorCode::Io);
        assert_eq!(
            code(&h.snapshots.list(&ctx, &none()).await),
            Some(ErrorCode::Io)
        );
        let ac = CancellationToken::new();
        ac.cancel();
        let aborted = h.snapshots.list(&ctx, &CallOptions::with_cancel(ac)).await;
        assert_eq!(code(&aborted), Some(ErrorCode::Cancelled));
        h.fake.fail_next("log.commit", ErrorCode::Cancelled);
        assert_eq!(
            code(&h.snapshots.list(&ctx, &none()).await),
            Some(ErrorCode::Cancelled)
        );
        let snaps = h.snapshots.list(&ctx, &none()).await.unwrap();
        let commit = snaps[0].commit.as_str().to_owned();
        h.fake.fail_next("log.commit", ErrorCode::Cancelled);
        let hinted = h
            .snapshots
            .read(&ctx, "whatever", Some(&commit), &none())
            .await;
        assert_eq!(code(&hinted), Some(ErrorCode::Cancelled));
        h.fake.fail_next("blob.read", ErrorCode::Io);
        let refs = h.snapshots.refs_of(&ctx, &snaps[0], &none()).await;
        assert_eq!(code(&refs), Some(ErrorCode::Io));
        h.fake.fail_next("blob.lsTree", ErrorCode::Io);
        assert_eq!(
            code(&h.snapshots.list(&ctx, &none()).await),
            Some(ErrorCode::Io)
        );
        h.dispose().await;
    });
}

#[test]
fn stops_walking_after_max_walk_snapshots() {
    run(async {
        let h = make_harness(HarnessOptions {
            samples: false,
            ..HarnessOptions::default()
        })
        .await;
        let store = SnapshotStore::new(
            Arc::new(h.clock.clone()),
            SnapshotStoreOptions {
                max_walk: Some(2),
                ..SnapshotStoreOptions::default()
            },
        );
        let ctx = h.context();
        for _ in 0..3 {
            h.clock.advance(Duration::from_millis(1));
            store
                .take(&ctx, &spec(names(&[]), false, None), &none())
                .await
                .unwrap();
        }
        assert_eq!(store.list(&ctx, &none()).await.unwrap().len(), 2);
        // Debug output names the limits, not the clock.
        assert_eq!(
            format!("{store:?}"),
            "SnapshotStore { backup: false, max_backup_bytes: 67108864, max_walk: 2, .. }"
        );
        h.dispose().await;
    });
}

// describe('SnapshotStore.prune')

async fn chain(h: &Harness, n: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..n {
        h.clock.advance(DAY);
        let s = h
            .snapshots
            .take(
                &h.context(),
                &spec(names(&[main_ref()]), true, None),
                &none(),
            )
            .await
            .unwrap();
        out.push(s.id);
    }
    out
}

fn keep(count: usize, days: f64) -> SnapshotKeep {
    SnapshotKeep { count, days }
}

#[test]
fn keeps_the_newest_n_rewriting_the_chain_with_stable_ids() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let ids_ = chain(&h, 5).await;
        let old_tip = h.fake.ref_oid(UNDO_REF_NAME);
        h.snapshots
            .prune(&ctx, keep(2, 365.0), &none())
            .await
            .unwrap();
        let listed = h.snapshots.list(&ctx, &none()).await.unwrap();
        assert_eq!(ids(&listed), [ids_[4].clone(), ids_[3].clone()]);
        assert_ne!(h.fake.ref_oid(UNDO_REF_NAME), old_tip);
        let oldest = h.snapshots.read(&ctx, &ids_[0], None, &none()).await;
        assert_eq!(code(&oldest), Some(ErrorCode::NotFound));
        // The kept snapshots still point at their HEAD commits.
        let head = h.fake.head_oid().unwrap();
        for s in &listed {
            assert!(commit_of(&h, &s.commit).1.contains(&head));
        }
        h.dispose().await;
    });
}

#[test]
fn drops_snapshots_older_than_the_age_limit_and_is_a_no_op_when_everything_is_kept() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        let ids_ = chain(&h, 4).await;
        let tip = h.fake.ref_oid(UNDO_REF_NAME);
        h.snapshots
            .prune(&ctx, keep(10, 10.0), &none())
            .await
            .unwrap();
        assert_eq!(h.fake.ref_oid(UNDO_REF_NAME), tip);
        h.snapshots
            .prune(&ctx, keep(10, 1.5), &none())
            .await
            .unwrap();
        let listed = h.snapshots.list(&ctx, &none()).await.unwrap();
        assert_eq!(ids(&listed), [ids_[3].clone(), ids_[2].clone()]);
        h.dispose().await;
    });
}

#[test]
fn deletes_the_chain_ref_when_nothing_is_kept_and_does_nothing_without_a_chain() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        h.snapshots
            .prune(&ctx, keep(0, 1.0), &none())
            .await
            .unwrap();
        chain(&h, 2).await;
        h.snapshots
            .prune(&ctx, keep(0, 100.0), &none())
            .await
            .unwrap();
        assert!(!h.fake.has_ref(UNDO_REF_NAME));
        assert!(h.snapshots.list(&ctx, &none()).await.unwrap().is_empty());
        h.dispose().await;
    });
}

#[test]
fn refuses_when_the_chain_moved_meanwhile_and_propagates_failures() {
    run(async {
        let h = setup().await;
        let ctx = h.context();
        chain(&h, 3).await;
        h.fake
            .fail_next("refUpdate.update", ErrorCode::PreconditionFailed);
        let moved = h.snapshots.prune(&ctx, keep(1, 100.0), &none()).await;
        assert_eq!(code(&moved), Some(ErrorCode::PreconditionFailed));
        h.fake.fail_next("refUpdate.commitTree", ErrorCode::Io);
        let io = h.snapshots.prune(&ctx, keep(1, 100.0), &none()).await;
        assert_eq!(code(&io), Some(ErrorCode::Io));
        h.fake.fail_next("log.revParse", ErrorCode::Io);
        let tip = h.snapshots.prune(&ctx, keep(1, 100.0), &none()).await;
        assert_eq!(code(&tip), Some(ErrorCode::Io));
        h.fake.fail_next("blob.read", ErrorCode::Io);
        let walk = h.snapshots.prune(&ctx, keep(1, 100.0), &none()).await;
        assert_eq!(code(&walk), Some(ErrorCode::Io));
        let ac = CancellationToken::new();
        let commits = Arc::new(AtomicUsize::new(0));
        let (c, token) = (Arc::clone(&commits), ac.clone());
        h.fake.on_call(move |m| {
            if m == "refUpdate.commitTree" && !token.is_cancelled() {
                c.fetch_add(1, Ordering::SeqCst);
                token.cancel();
            }
        });
        let r = h
            .snapshots
            .prune(&ctx.with_cancel(ac), keep(2, 100.0), &none())
            .await;
        assert_eq!(code(&r), Some(ErrorCode::Cancelled));
        assert_eq!(commits.load(Ordering::SeqCst), 1);
        h.dispose().await;
    });
}

// describe('SnapshotStore ids')

#[test]
fn derives_the_id_from_the_snapshot_tree() {
    run(async {
        let h = setup().await;
        let s = h
            .snapshots
            .take(&h.context(), &spec(names(&[]), false, None), &none())
            .await
            .unwrap();
        assert_eq!(s.id, commit_of(&h, &s.commit).0.as_str());
        assert_eq!(Oid::parse(&s.id).unwrap().as_str(), s.id);
        h.dispose().await;
    });
}
