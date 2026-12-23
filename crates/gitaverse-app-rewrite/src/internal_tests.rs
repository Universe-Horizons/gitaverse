//! Internal helpers of the rewrite module: history ordering and range reads, side names, ref
//! bookkeeping with compare-and-swap and rollback, port lookup, names and path conversion (port
//! of `internal.test.ts`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use gitaverse_domain::{
    CommitSummary, ConflictKind, HeadKind, HeadState, Oid, Ref, RefName, RefObjectType,
    RepoRelativePath, RepositoryOperationState, Revspec, Signature,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{ConflictEntry, ConflictEntryType};
use proptest::prelude::*;

use crate::internal::history::{range_commits, roots_of, topo_oldest_first};
use crate::internal::refs::{Direction, apply_ref_changes, ref_changes, stored_oid, stored_ref};
use crate::internal::sides::{ref_namer, side_names};
use crate::internal::support::{
    branch_ref, conflict_summary, short_ref, tag_ref, to_repo_relative, to_repo_relative_list,
};
use crate::ports::{RewritePortsSource, engine_ports_source, rewrite_ports_of};
use crate::test_support::{
    FakeRepo, block, expect_any_err, expect_err, expect_ok, fake_error, fake_ports,
};
use crate::types::RewriteRefChange;

/// Fake ids for labels (the TS test uses plain labels as ids).
fn id(label: &str) -> Oid {
    Oid::parse(&crate::test_support::fake_repo::oid_of(label)).unwrap()
}

fn summary(oid: &str, parents: &[&str]) -> CommitSummary {
    CommitSummary {
        oid: id(oid),
        parents: parents.iter().map(|p| id(p)).collect(),
        author: Signature {
            name: "a".to_owned(),
            email: "e".to_owned(),
            time: 0,
            offset_minutes: 0,
        },
        committed: None,
        subject: oid.to_owned(),
    }
}

fn subjects(commits: &[CommitSummary]) -> Vec<String> {
    commits.iter().map(|c| c.subject.clone()).collect()
}

// --- history ---

#[test]
fn orders_parents_before_children_keeping_git_order_among_ready_commits() {
    let newest_first = [
        summary("d", &["c", "x"]),
        summary("c", &["b"]),
        summary("x", &["a"]),
        summary("b", &["a"]),
    ];
    assert_eq!(
        subjects(&topo_oldest_first(&newest_first)),
        ["b", "x", "c", "d"]
    );
    assert_eq!(roots_of(&newest_first), vec![id("x"), id("b")]);
    assert!(topo_oldest_first(&[]).is_empty());
}

/// The plain reference: a ready list re-sorted by position after every change.
fn reference(newest_first: &[CommitSummary]) -> Vec<String> {
    let pos: HashMap<&Oid, usize> = newest_first
        .iter()
        .enumerate()
        .map(|(i, c)| (&c.oid, i))
        .collect();
    let mut left: HashMap<&Oid, usize> = newest_first
        .iter()
        .map(|c| {
            let inside: HashSet<&Oid> = c.parents.iter().filter(|p| pos.contains_key(p)).collect();
            (&c.oid, inside.len())
        })
        .collect();
    let mut out = Vec::new();
    let mut ready: Vec<&Oid> = newest_first
        .iter()
        .filter(|c| left[&c.oid] == 0)
        .map(|c| &c.oid)
        .collect();
    while !ready.is_empty() {
        ready.sort_by(|a, b| pos[b].cmp(&pos[a]));
        let oid = ready.remove(0);
        out.push(newest_first[pos[oid]].subject.clone());
        for c in newest_first {
            if !c.parents.iter().any(|p| p == oid) {
                continue;
            }
            let n = left[&c.oid] - 1;
            left.insert(&c.oid, n);
            if n == 0 {
                ready.push(&c.oid);
            }
        }
    }
    out
}

fn dag(max: usize) -> impl Strategy<Value = Vec<CommitSummary>> {
    proptest::collection::vec(proptest::collection::vec(any::<usize>(), 0..=3), 1..=max).prop_map(
        |picks| {
            let mut commits: Vec<CommitSummary> = picks
                .iter()
                .enumerate()
                .map(|(i, pp)| {
                    let mut parents: Vec<String> = Vec::new();
                    for p in pp {
                        let p = p % (i.max(1) * 2);
                        if p < i && !parents.contains(&format!("c{p}")) {
                            parents.push(format!("c{p}"));
                        }
                    }
                    let parents: Vec<&str> = parents.iter().map(String::as_str).collect();
                    summary(&format!("c{i}"), &parents)
                })
                .collect();
            commits.reverse();
            commits
        },
    )
}

proptest! {
    #[test]
    fn takes_the_oldest_ready_commit_first_same_order_as_a_sorted_ready_list_property(
        newest_first in dag(40),
    ) {
        prop_assert_eq!(subjects(&topo_oldest_first(&newest_first)), reference(&newest_first));
    }

    #[test]
    fn topological_order_holds_for_any_dag_property(newest_first in dag(30)) {
        let out = topo_oldest_first(&newest_first);
        prop_assert_eq!(out.len(), newest_first.len());
        let pos: HashMap<&Oid, usize> = out.iter().enumerate().map(|(i, c)| (&c.oid, i)).collect();
        for c in &out {
            for p in &c.parents {
                prop_assert!(pos[p] < pos[&c.oid]);
            }
        }
    }
}

#[test]
fn orders_a_wide_history_20_000_siblings_of_one_root_quickly() {
    // TS also asserts it takes under 2 s; gating tests make no timing assertions (§10).
    let n = 20_000;
    let mut newest_first: Vec<CommitSummary> = (0..n)
        .map(|i| summary(&format!("s{}", n - 1 - i), &["root"]))
        .collect();
    newest_first.push(summary("root", &[]));
    let out = subjects(&topo_oldest_first(&newest_first));
    assert_eq!(&out[..3], ["root", "s0", "s1"]);
    assert_eq!(out.len(), n + 1);
}

#[test]
fn reads_a_range_reporting_a_cut_and_cancellation() {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.commit("b", &["a"]);
    r.commit("c", &["b"]);
    r.move_head(&r.oid("c"));
    let session = r.session();
    let log = &*session.engine.log;
    let head = Revspec::parse("HEAD").unwrap();
    let none = CallOptions::default();
    let all = expect_ok(block(range_commits(log, r.info(), &head, 10, &none)));
    assert_eq!(
        all.commits
            .iter()
            .map(|c| c.oid.as_str().to_owned())
            .collect::<Vec<_>>(),
        [r.oid("a"), r.oid("b"), r.oid("c")]
    );
    assert!(!all.truncated);
    let cut = expect_ok(block(range_commits(log, r.info(), &head, 2, &none)));
    assert!(cut.truncated);
    assert_eq!(cut.commits.len(), 2);
    let range = Revspec::parse(&format!("{}..HEAD", r.oid("a"))).unwrap();
    let exact = expect_ok(block(range_commits(log, r.info(), &range, 2, &none)));
    assert!(!exact.truncated);
    let cancel = CancellationToken::new();
    cancel.cancel();
    expect_err(
        block(range_commits(
            log,
            r.info(),
            &head,
            10,
            &CallOptions::with_cancel(cancel),
        )),
        ErrorCode::Cancelled,
    );
    expect_err(
        block(range_commits(
            log,
            r.info(),
            &Revspec::parse("nope").unwrap(),
            10,
            &none,
        )),
        ErrorCode::UnknownRevision,
    );
}

// --- side names ---

fn oid_n(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

fn ref_at(name: &str, oid: Oid, peeled: Option<Oid>) -> Ref {
    Ref {
        name: RefName::parse(name).unwrap(),
        oid,
        object_type: RefObjectType::Commit,
        peeled,
        is_head: false,
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    }
}

#[test]
fn names_commits_after_local_then_remote_branches_then_tags_else_short_ids() {
    let (a, b, t) = (oid_n('a'), oid_n('b'), oid_n('c'));
    let name = ref_namer(&[
        ref_at("refs/tags/v1", t.clone(), Some(b.clone())),
        ref_at("refs/remotes/origin/main", a.clone(), None),
        ref_at("refs/remotes/origin/HEAD", a.clone(), None),
        ref_at("refs/heads/main", a.clone(), None),
        ref_at("refs/heads/aaa", a.clone(), None),
        ref_at("refs/notes/x", t.clone(), None),
    ]);
    assert_eq!(name(&a), "aaa");
    assert_eq!(name(&b), "v1");
    assert_eq!(name(&t), "ccccccc");
}

#[test]
fn labels_each_operation_rebase_inverts_ours_and_theirs() {
    let a = oid_n('a');
    let named = |o: &Oid| format!("<{}>", &o.as_str()[..2]);
    let on_main = HeadState {
        kind: HeadKind::Branch,
        ref_name: Some(RefName::parse("refs/heads/main").unwrap()),
        oid: Some(a.clone()),
    };
    let detached = HeadState {
        kind: HeadKind::Detached,
        ref_name: None,
        oid: Some(a.clone()),
    };
    let sides = |s: &RepositoryOperationState, h: &HeadState| {
        let r = side_names(s, h, &named);
        (r.ours, r.theirs)
    };
    let pair = |o: &str, t: &str| (o.to_owned(), t.to_owned());
    assert_eq!(
        sides(
            &RepositoryOperationState::Merge {
                heads: vec![a.clone()]
            },
            &on_main
        ),
        pair("main", "<aa>")
    );
    assert_eq!(
        sides(&RepositoryOperationState::Merge { heads: vec![] }, &on_main),
        pair("main", "")
    );
    assert_eq!(
        sides(
            &RepositoryOperationState::Rebase {
                interactive: false,
                onto: Some(a.clone()),
                head_name: Some(RefName::parse("refs/heads/topic").unwrap()),
                current: None,
                total: None,
            },
            &detached
        ),
        pair("<aa>", "topic")
    );
    assert_eq!(
        sides(
            &RepositoryOperationState::Rebase {
                interactive: false,
                onto: None,
                head_name: None,
                current: None,
                total: None,
            },
            &detached
        ),
        pair("<aa>", "")
    );
    assert_eq!(
        sides(
            &RepositoryOperationState::CherryPick { head: a.clone() },
            &on_main
        ),
        pair("main", "<aa>")
    );
    assert_eq!(
        sides(
            &RepositoryOperationState::Revert { head: a.clone() },
            &on_main
        ),
        pair("main", "revert of aaaaaaa")
    );
    let unborn = HeadState {
        kind: HeadKind::Unborn,
        ref_name: None,
        oid: None,
    };
    assert_eq!(
        sides(&RepositoryOperationState::Bisect, &unborn),
        pair("HEAD", "")
    );
    assert_eq!(
        sides(&RepositoryOperationState::None, &on_main),
        pair("main", "")
    );
}

// --- ref bookkeeping ---

fn change(r: &str, before: Option<&str>, after: Option<&str>) -> RewriteRefChange {
    RewriteRefChange {
        ref_name: r.to_owned(),
        before: before.map(str::to_owned),
        after: after.map(str::to_owned),
    }
}

#[test]
fn lists_created_moved_and_deleted_refs_in_name_order() {
    let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    assert_eq!(
        ref_changes(
            &map(&[
                ("refs/heads/b", "1"),
                ("refs/heads/a", "1"),
                ("refs/tags/t", "1")
            ]),
            &map(&[
                ("refs/heads/a", "2"),
                ("refs/heads/c", "3"),
                ("refs/tags/t", "1")
            ]),
        ),
        vec![
            change("refs/heads/a", Some("1"), Some("2")),
            change("refs/heads/b", Some("1"), None),
            change("refs/heads/c", None, Some("3")),
        ]
    );
}

fn three() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.commit("b", &["a"]);
    r.set_ref("refs/heads/x", "b");
    r.set_ref("refs/heads/y", "b");
    r
}

#[test]
fn applies_changes_both_ways_with_compare_and_swap() {
    let r = three();
    let ctx = r.ctx();
    let (a, b) = (r.oid("a"), r.oid("b"));
    let changes = [
        change("refs/heads/x", Some(&a), Some(&b)),
        change("refs/heads/new", None, Some(&a)),
        change("refs/heads/gone", Some(&a), None),
    ];
    r.set_ref("refs/heads/new", &a);
    expect_ok(block(apply_ref_changes(
        &ctx,
        &changes,
        Direction::Undo,
        "test",
    )));
    assert_eq!(r.ref_oid("refs/heads/x"), Some(a.clone()));
    assert_eq!(r.ref_oid("refs/heads/new"), None);
    assert_eq!(r.ref_oid("refs/heads/gone"), Some(a.clone()));
    expect_ok(block(apply_ref_changes(
        &ctx,
        &changes,
        Direction::Redo,
        "test",
    )));
    assert_eq!(r.ref_oid("refs/heads/x"), Some(b));
    assert_eq!(r.ref_oid("refs/heads/new"), Some(a));
    assert_eq!(r.ref_oid("refs/heads/gone"), None);
    expect_ok(block(apply_ref_changes(&ctx, &[], Direction::Redo, "test")));
    expect_ok(block(apply_ref_changes(
        &ctx,
        &[change("refs/heads/none", None, None)],
        Direction::Undo,
        "t",
    )));
}

#[test]
fn changes_nothing_on_a_mismatch_and_rolls_back_what_it_moved_on_a_failure() {
    let r = three();
    let _logs = r.logger.install();
    let ctx = r.ctx();
    let (a, b) = (r.oid("a"), r.oid("b"));
    let changes = [
        change("refs/heads/x", Some(&a), Some(&b)),
        change("refs/heads/y", Some(&a), Some(&b)),
    ];
    r.set_ref("refs/heads/y", &a);
    expect_err(
        block(apply_ref_changes(&ctx, &changes, Direction::Undo, "t")),
        ErrorCode::UndoConflict,
    );
    assert_eq!(r.ref_oid("refs/heads/x"), Some(b.clone()));
    r.set_ref("refs/heads/y", &b);
    r.clear_calls();
    r.fail_next("update-ref", fake_error(ErrorCode::Io));
    // The first update fails: nothing moved.
    expect_err(
        block(apply_ref_changes(&ctx, &changes, Direction::Undo, "t")),
        ErrorCode::Io,
    );
    assert_eq!(r.ref_oid("refs/heads/x"), Some(b));
    // The second fails (lost a race): the first is moved back, and the rollback fails too.
    r.fail_nth("update-ref", 2, fake_error(ErrorCode::PreconditionFailed));
    r.fail_nth("update-ref", 3, fake_error(ErrorCode::Io));
    expect_err(
        block(apply_ref_changes(&ctx, &changes, Direction::Undo, "t")),
        ErrorCode::UndoConflict,
    );
    assert_eq!(r.ref_oid("refs/heads/x"), Some(a));
    assert!(!r.logger.find("ref rollback failed").is_empty());
    r.fail_next("refs.list", fake_error(ErrorCode::Io));
    expect_err(
        block(apply_ref_changes(&ctx, &changes, Direction::Undo, "t")),
        ErrorCode::Io,
    );
}

#[test]
fn refuses_malformed_stored_names_and_ids() {
    let r = three();
    let ctx = r.ctx();
    expect_err(
        block(apply_ref_changes(
            &ctx,
            &[change("refs/heads/x", Some("zz"), Some(&r.oid("b")))],
            Direction::Undo,
            "t",
        )),
        ErrorCode::InvalidArgument,
    );
    r.set_ref("bad name", "a");
    expect_any_err(block(apply_ref_changes(
        &ctx,
        &[change("bad name", None, Some(&r.oid("a")))],
        Direction::Undo,
        "t",
    )));
    expect_err(stored_oid(None, "x"), ErrorCode::PreconditionFailed);
    expect_err(stored_oid(Some("zz"), "x"), ErrorCode::PreconditionFailed);
    assert_eq!(
        expect_ok(stored_oid(Some(&"a".repeat(40)), "x")).as_str(),
        "a".repeat(40)
    );
    assert_eq!(stored_ref("refs/heads/x").unwrap().as_str(), "refs/heads/x");
    assert!(stored_ref("a..b").is_none());
}

// --- ports and names ---

#[test]
fn finds_rewrite_ports_given_by_function_or_on_the_engine() {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    let ports = fake_ports();
    let session = r.session();
    let fixed = RewritePortsSource::from(ports.clone());
    assert!(Arc::ptr_eq(
        &expect_ok(rewrite_ports_of(&session, Some(&fixed))).merge,
        &ports.merge
    ));
    let given = ports.clone();
    let lookup = RewritePortsSource::Lookup(Arc::new(move |_| Some(given.clone())));
    assert!(Arc::ptr_eq(
        &expect_ok(rewrite_ports_of(&session, Some(&lookup))).merge,
        &ports.merge
    ));
    let nothing = RewritePortsSource::Lookup(Arc::new(|_| None));
    expect_err(
        rewrite_ports_of(&session, Some(&nothing)),
        ErrorCode::Unsupported,
    );
    expect_err(rewrite_ports_of(&session, None), ErrorCode::Unsupported);
    // TS also refuses a record without `merge` (structural typing) and finds ports on an
    // engine that carries them: `RewritePorts` always has every port, and `GitEngine` has no
    // rewrite members yet (PARITY.md).
    assert!(engine_ports_source(&session).is_none());
}

#[test]
fn completes_and_shortens_ref_names_refusing_option_like_ones() {
    assert_eq!(expect_ok(branch_ref("x")).as_str(), "refs/heads/x");
    assert_eq!(
        expect_ok(branch_ref("refs/heads/y")).as_str(),
        "refs/heads/y"
    );
    expect_err(branch_ref("-x"), ErrorCode::InvalidArgument);
    expect_err(branch_ref("refs/tags/v"), ErrorCode::InvalidArgument);
    assert_eq!(expect_ok(tag_ref("v1")).as_str(), "refs/tags/v1");
    expect_err(tag_ref("refs/heads/x"), ErrorCode::InvalidArgument);
    expect_err(tag_ref("-v"), ErrorCode::InvalidArgument);
    assert_eq!(short_ref("refs/remotes/origin/x"), "origin/x");
    assert_eq!(short_ref("refs/notes/x"), "refs/notes/x");
    let summary = conflict_summary(&ConflictEntry {
        path: RepoRelativePath::parse("p").unwrap(),
        path_lossy: false,
        kind: ConflictKind::BothAdded,
        entry_type: ConflictEntryType::Symlink,
        base: None,
        ours: None,
        theirs: None,
    });
    assert_eq!(
        serde_json::to_value(&summary).unwrap(),
        serde_json::json!({ "path": "p", "kind": "bothAdded", "type": "symlink" })
    );
}

#[test]
fn converts_native_and_windows_paths_to_repository_relative_ones() {
    let posix = Some("/repo");
    assert_eq!(
        expect_ok(to_repo_relative(posix, "/repo/a/b.txt")),
        "a/b.txt"
    );
    assert_eq!(expect_ok(to_repo_relative(posix, "./a.txt")), "a.txt");
    expect_err(
        to_repo_relative(posix, "/repository/a"),
        ErrorCode::InvalidArgument,
    );
    expect_err(to_repo_relative(posix, "/repo"), ErrorCode::InvalidArgument);
    expect_err(to_repo_relative(posix, "../a"), ErrorCode::InvalidArgument);
    expect_err(
        to_repo_relative(None, "/repo/a"),
        ErrorCode::InvalidArgument,
    );
    let win = Some("C:\\Work\\Repo");
    assert_eq!(
        expect_ok(to_repo_relative(win, "c:\\work\\repo\\src\\a.ts")),
        "src/a.ts"
    );
    assert_eq!(expect_ok(to_repo_relative(win, "src\\b.ts")), "src/b.ts");
    expect_err(
        to_repo_relative(win, "D:\\other\\a"),
        ErrorCode::InvalidArgument,
    );
    assert_eq!(
        expect_ok(to_repo_relative_list(
            posix,
            &["/repo/a".to_owned(), "b".to_owned()]
        )),
        ["a", "b"]
    );
    expect_err(
        to_repo_relative_list(posix, &["a".to_owned(), "/x".to_owned()]),
        ErrorCode::InvalidArgument,
    );
}
