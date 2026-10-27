//! Fault injection: every port call a rewrite handler makes fails once (`Io`), in turn. The
//! handler must answer a value (never panic), pass the failure on (or tolerate it where
//! documented), and the all-or-nothing commands must leave refs and HEAD as they were (port of
//! `faults.test.ts`; one Rust test per TS scenario).

use std::sync::Arc;

use gitaverse_app_commands::CommandHandler;
use gitaverse_domain::{Oid, StatusCode};
use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::{ConflictEntryType, FastForwardMode, MergeOutcome, SequenceOutcome};
use gitaverse_testing::InMemoryFileSystem;

use crate::handlers::cherry_pick::CherryPickHandler;
use crate::handlers::common::RewriteHandlerDeps;
use crate::handlers::conflicts::ResolveHandler;
use crate::handlers::gitflow::{GitflowFinishHandler, GitflowInitHandler};
use crate::handlers::merge::{FastForwardHandler, MergeHandler, SquashMergeHandler};
use crate::handlers::rebase::RebaseHandler;
use crate::ports::RewritePorts;
use crate::test_support::{FakeRepo, PortsBuilder, block, entry, fake_error, snap, status_entry};
use crate::types::{
    CherryPickParams, FastForwardParams, GitflowConfig, GitflowFinishParams, GitflowInitParams,
    GitflowKind, GitflowPrefixes, MergeParams, RebaseParams, RebaseRange, ResolveParams,
    ResolvedContent, RewriteOutcome, SquashMergeParams,
};

const METHODS: [&str; 23] = [
    "discovery.head",
    "discovery.operationState",
    "refs.list",
    "write-tree",
    "log.commit",
    "log.revParse",
    "log.isAncestor",
    "log.search",
    "log.containingRefs",
    "status.status",
    "config.list",
    "config.set",
    "config.unset",
    "reset",
    "checkout",
    "update-ref",
    "delete-ref",
    "read-tree",
    "discard",
    "clean",
    "branch.create",
    "branch.delete",
    "tag.create",
];

/// main: a ← b (HEAD), feature: a ← f, merge commit mc; develop at a; gitflow configured.
fn world() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.commit("b", &["a"]);
    r.commit("f", &["a"]);
    r.commit("mc", &["b", "f"]);
    r.move_head(&r.oid("b"));
    r.set_ref("refs/heads/feature", "f");
    r.set_ref("refs/heads/develop", "a");
    r.set_ref("refs/heads/stacked", "f");
    r.config_local("gitflow.branch.master", "main");
    r.config_local("gitflow.branch.develop", "develop");
    r.m().status = vec![status_entry(
        "s.txt",
        StatusCode::Added,
        StatusCode::Unmodified,
    )];
    r
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

fn ports(r: &FakeRepo) -> RewritePorts {
    let (m, s, p) = (
        Arc::clone(&r.shared),
        Arc::clone(&r.shared),
        Arc::clone(&r.shared),
    );
    PortsBuilder::default()
        .merge(move |o| {
            let mut model = m.model();
            if o.squash {
                model.index = Some("f".repeat(40));
                let head = model.head.oid.clone().unwrap_or_default();
                return Ok(MergeOutcome::Squashed {
                    head: Some(oid(&head)),
                });
            }
            let label = format!("m-{}", model.calls.len());
            let parents = vec![
                model.head.oid.clone().unwrap_or_default(),
                model.resolve(o.source.as_str()).unwrap_or_default(),
            ];
            let merged = model.add_commit(&label, parents);
            model.move_head(&merged);
            Ok(MergeOutcome::Merged {
                head: Some(oid(&merged)),
            })
        })
        .start(move |_| {
            let mut model = s.model();
            let b = crate::test_support::fake_repo::oid_of("b");
            let mc = crate::test_support::fake_repo::oid_of("mc");
            model.refs.insert("refs/heads/stacked".to_owned(), b);
            model.move_head(&mc);
            Ok(SequenceOutcome::Completed {
                head: Some(oid(&mc)),
                autostash: None,
            })
        })
        .pick(move |_| {
            let mut model = p.model();
            model.index = Some("9".repeat(40));
            let head = model.head.oid.clone().unwrap_or_default();
            Ok(SequenceOutcome::Completed {
                head: Some(oid(&head)),
                autostash: None,
            })
        })
        .abort(|| Ok(()))
        .list(|| Ok(vec![entry("c.txt", ConflictEntryType::File)]))
        .mark(|_| Ok(()))
        .take_side(|_, _| Ok(()))
        .build()
}

fn deps(p: &RewritePorts, fs: Option<Arc<InMemoryFileSystem>>) -> RewriteHandlerDeps {
    RewriteHandlerDeps {
        ports: Some(p.clone().into()),
        fs: fs.map(|f| f as Arc<dyn gitaverse_ports::FileSystemPort>),
        published: None,
    }
}

type Scenario = fn(&FakeRepo, &RewritePorts, &Arc<InMemoryFileSystem>) -> Result<()>;

/// Runs `scenario` with each port method failing once; checks the answer and, for
/// all-or-nothing commands, that refs and HEAD are unchanged on failure.
fn inject(name: &str, all_or_nothing: bool, setup: fn(&FakeRepo), scenario: Scenario) {
    for method in METHODS {
        let r = world();
        let p = ports(&r);
        let fs = Arc::new(InMemoryFileSystem::new());
        fs.seed([("/repo/c.txt", "conflict")]);
        setup(&r);
        let refs_before = r.refs();
        let head_before = r.head();
        r.fail_next(method, fake_error(ErrorCode::Io));
        if let Err(e) = scenario(&r, &p, &fs) {
            assert!(
                matches!(e.code(), ErrorCode::Io | ErrorCode::UndoConflict),
                "{name} / {method}: {:?}",
                e.code()
            );
            if all_or_nothing {
                assert_eq!(r.refs(), refs_before, "{name} / {method}: refs");
                assert_eq!(
                    r.head().ref_name,
                    head_before.ref_name,
                    "{name} / {method}: HEAD"
                );
            }
        }
    }
}

fn nothing(_: &FakeRepo) {}

fn merge_params() -> MergeParams {
    MergeParams {
        ff: FastForwardMode::No,
        ..MergeParams::new("feature")
    }
}

#[test]
fn merge_answers_a_value_passes_the_failure_on_keeps_all_or_nothing() {
    inject("merge", false, nothing, |r, p, _| {
        block(
            MergeHandler {
                deps: deps(p, None),
            }
            .execute(&r.ctx(), &merge_params()),
        )
        .map(|_| ())
    });
}

#[test]
fn merge_undo_answers_a_value_passes_the_failure_on_keeps_all_or_nothing() {
    inject("merge undo", false, nothing, |r, p, _| {
        let h = MergeHandler {
            deps: deps(p, None),
        };
        let out = block(h.execute(&r.ctx(), &merge_params()))?;
        let staged = RewriteOutcome {
            index_before: Some("e".repeat(40)),
            ..out
        };
        block(h.undo(&r.ctx(), &merge_params(), &snap(), &staged))
    });
}

#[test]
fn squash_merge_and_undo_answers_a_value_passes_the_failure_on_keeps_all_or_nothing() {
    inject("squash merge and undo", false, nothing, |r, p, _| {
        let h = SquashMergeHandler {
            deps: deps(p, None),
        };
        let params = SquashMergeParams {
            source: "feature".to_owned(),
            allow_unrelated_histories: false,
        };
        let out = block(h.execute(&r.ctx(), &params))?;
        block(h.undo(&r.ctx(), &params, &snap(), &out))
    });
}

#[test]
fn fast_forward_another_branch_answers_a_value_passes_the_failure_on_keeps_all_or_nothing() {
    inject("fast-forward another branch", false, nothing, |r, p, _| {
        block(
            FastForwardHandler {
                deps: deps(p, None),
            }
            .execute(
                &r.ctx(),
                &FastForwardParams {
                    branch: Some("develop".to_owned()),
                    target: "main".to_owned(),
                },
            ),
        )
        .map(|_| ())
    });
}

#[test]
fn rebase_with_to_and_update_refs_then_undo_and_redo_answers_a_value_passes_the_failure_on_keeps_all_or_nothing()
 {
    inject(
        "rebase with to and update-refs, then undo and redo",
        false,
        nothing,
        |r, p, _| {
            let h = RebaseHandler::new(deps(p, None));
            let params = RebaseParams {
                to: Some("main".to_owned()),
                update_refs: true,
                ..RebaseParams::of_range(&RebaseRange::upstream("main"))
            };
            block(h.preconditions(&r.ctx(), &params))?;
            let out = block(h.execute(&r.ctx(), &params))?;
            block(h.undo(&r.ctx(), &params, &snap(), &out))?;
            block(h.redo(&r.ctx(), &params, &snap(), &out)).map(|_| ())
        },
    );
}

#[test]
fn cherry_pick_without_commit_then_redo_answers_a_value_passes_the_failure_on_keeps_all_or_nothing()
{
    inject(
        "cherry-pick without commit, then redo",
        false,
        nothing,
        |r, p, _| {
            let h = CherryPickHandler {
                deps: deps(p, None),
            };
            let params = CherryPickParams {
                no_commit: true,
                ..CherryPickParams::new(vec![r.oid("f")])
            };
            let out = block(h.execute(&r.ctx(), &params))?;
            block(h.redo(&r.ctx(), &params, &snap(), &out)).map(|_| ())
        },
    );
}

#[test]
fn gitflow_init_answers_a_value_passes_the_failure_on_keeps_all_or_nothing() {
    inject("gitflow init", true, nothing, |r, _, _| {
        let mut prefixes = GitflowPrefixes::default();
        for (k, v) in [
            (GitflowKind::Feature, "f/"),
            (GitflowKind::Bugfix, "b/"),
            (GitflowKind::Release, "r/"),
            (GitflowKind::Hotfix, "h/"),
            (GitflowKind::Support, "s/"),
        ] {
            prefixes.set(k, v);
        }
        block(GitflowInitHandler.execute(
            &r.ctx(),
            &GitflowInitParams {
                config: GitflowConfig {
                    main: "main".to_owned(),
                    develop: "dev2".to_owned(),
                    prefixes,
                    version_tag_prefix: "v".to_owned(),
                },
            },
        ))
        .map(|_| ())
    });
}

fn release_branch(r: &FakeRepo) {
    r.set_ref("refs/heads/release/1", "f");
    r.on_branch("release/1", None);
}

#[test]
fn gitflow_finish_release_answers_a_value_passes_the_failure_on_keeps_all_or_nothing() {
    inject("gitflow finish release", true, release_branch, |r, p, _| {
        r.m().status = vec![];
        block(
            GitflowFinishHandler {
                deps: deps(p, None),
            }
            .execute(
                &r.ctx(),
                &GitflowFinishParams {
                    kind: GitflowKind::Release,
                    name: "1".to_owned(),
                    tag_message: None,
                    keep_branch: false,
                    rebase: false,
                },
            ),
        )
        .map(|_| ())
    });
}

#[test]
fn conflict_resolve_answers_a_value_passes_the_failure_on_keeps_all_or_nothing() {
    inject("conflict resolve", false, nothing, |r, p, fs| {
        block(
            ResolveHandler {
                deps: deps(p, Some(Arc::clone(fs))),
            }
            .execute(
                &r.ctx(),
                &ResolveParams {
                    path: "c.txt".to_owned(),
                    content: ResolvedContent::Text {
                        text: "x".to_owned(),
                    },
                },
            ),
        )
        .map(|_| ())
    });
}
