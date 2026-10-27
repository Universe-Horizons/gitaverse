//! The gitflow handlers on the in-memory model: configuration with rollback, start, finish of
//! every kind (merges, tags, deletion), all-or-nothing rollback on conflicts and failures, and
//! undo/redo of init and finish (port of `handlers-gitflow.test.ts`).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{CommandCategory, CommandHandler, RefsTouched};
use gitaverse_domain::{
    ChangeArea, ConfigEntry, ConfigScope, HeadKind, Oid, RefName, RepositoryOperationState,
    Revspec, StatusCode,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    ConflictEntryType, MergeOptions, MergeOutcome, RebaseRange as PortRange, RebaseStartOptions,
    SequenceOutcome, StopReason, StoppedOutcome,
};
use serde_json::json;

use crate::handlers::common::RewriteHandlerDeps;
use crate::handlers::gitflow::{GitflowFinishHandler, GitflowInitHandler, GitflowStartHandler};
use crate::internal::gitflow::{
    gitflow_base, gitflow_finish_targets, gitflow_from_entries, gitflow_keys, gitflow_values,
};
use crate::ports::RewritePorts;
use crate::test_support::{
    FakeRepo, PortsBuilder, block, entry, expect_err, expect_ok, fake_error, snap, status_entry,
};
use crate::types::{
    GitflowConfig, GitflowFinishParams, GitflowInitParams, GitflowKind, GitflowPrefixes,
    GitflowStartParams, RewriteHead, RewriteRefChange,
};

fn cfg() -> GitflowConfig {
    GitflowConfig {
        main: "main".to_owned(),
        develop: "develop".to_owned(),
        prefixes: GitflowPrefixes::default(),
        version_tag_prefix: "v".to_owned(),
    }
}

fn local(r: &FakeRepo, values: &[(String, String)]) {
    for (k, v) in values {
        r.config_local(k, v);
    }
}

/// main and develop at a; HEAD on main; gitflow configured.
fn flow() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.set_ref("refs/heads/develop", "a");
    local(&r, &gitflow_values(&cfg()));
    r
}

#[derive(Default, Clone)]
struct Merging {
    stop_on: Option<&'static str>,
    fail_on: Option<&'static str>,
    seen: Option<Arc<Mutex<Vec<MergeOptions>>>>,
}

/// A merge port that makes merge commits on the model (or stops / fails when told), and a
/// sequencer that aborts.
fn merging(r: &FakeRepo, o: Merging) -> PortsBuilder {
    let shared = Arc::clone(&r.shared);
    let aborts = Arc::clone(&r.shared);
    let n = Arc::new(Mutex::new(0));
    PortsBuilder::default()
        .merge(move |m| {
            if let Some(seen) = &o.seen {
                seen.lock().unwrap().push(m.clone());
            }
            let mut model = shared.model();
            let target = model.head.ref_name.clone().unwrap_or_default();
            if o.fail_on == Some(target.as_str()) {
                return Err(fake_error(ErrorCode::HookRejected));
            }
            if o.stop_on == Some(target.as_str()) {
                model.op = RepositoryOperationState::Merge { heads: vec![] };
                return Ok(MergeOutcome::Stopped(StoppedOutcome {
                    reason: StopReason::Conflicts,
                    operation: model.op.clone(),
                    conflicts: vec![entry("c.txt", ConflictEntryType::File)],
                    head: None,
                }));
            }
            let mut count = n.lock().unwrap();
            *count += 1;
            let parents = vec![
                model.head.oid.clone().unwrap_or_default(),
                model.resolve(m.source.as_str()).unwrap_or_default(),
            ];
            let oid = model.add_commit(&format!("merge-{count}"), parents);
            model.move_head(&oid);
            Ok(MergeOutcome::Merged {
                head: Some(Oid::parse(&oid).unwrap()),
            })
        })
        .abort(move || {
            aborts.model().op = RepositoryOperationState::None;
            Ok(())
        })
}

fn deps(ports: Option<RewritePorts>) -> RewriteHandlerDeps {
    RewriteHandlerDeps {
        ports: ports.map(Into::into),
        ..RewriteHandlerDeps::default()
    }
}

fn finish_handler(ports: Option<RewritePorts>) -> GitflowFinishHandler {
    GitflowFinishHandler { deps: deps(ports) }
}

fn init(config: GitflowConfig) -> GitflowInitParams {
    GitflowInitParams { config }
}

fn start(kind: GitflowKind, name: &str, base: Option<&str>) -> GitflowStartParams {
    GitflowStartParams {
        kind,
        name: name.to_owned(),
        base: base.map(str::to_owned),
    }
}

fn fin(kind: GitflowKind, name: &str) -> GitflowFinishParams {
    GitflowFinishParams {
        kind,
        name: name.to_owned(),
        tag_message: None,
        keep_branch: false,
        rebase: false,
    }
}

fn entries(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn from(pairs: &[(String, String)]) -> Option<GitflowConfig> {
    gitflow_from_entries(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

// --- gitflow configuration (pure) ---

#[test]
fn reads_avh_keys_case_insensitive_last_wins_with_default_prefixes() {
    assert_eq!(from(&[]), None);
    assert_eq!(from(&entries(&[("gitflow.branch.master", "main")])), None);
    assert_eq!(
        from(&entries(&[
            ("gitflow.branch.master", ""),
            ("gitflow.branch.develop", "dev")
        ])),
        None
    );
    let c = from(&entries(&[
        ("gitflow.branch.main", "trunk"),
        ("GitFlow.Branch.Develop", "dev"),
        ("gitflow.prefix.feature", "f/"),
        ("gitflow.prefix.feature", "feat/"),
    ]));
    let mut prefixes = GitflowPrefixes::default();
    prefixes.set(GitflowKind::Feature, "feat/");
    assert_eq!(
        c,
        Some(GitflowConfig {
            main: "trunk".to_owned(),
            develop: "dev".to_owned(),
            prefixes,
            version_tag_prefix: String::new(),
        })
    );
    assert_eq!(from(&gitflow_values(&cfg())), Some(cfg()));
    assert_eq!(gitflow_keys().len(), 8);
    assert_eq!(gitflow_base(&cfg(), GitflowKind::Hotfix), "main");
    assert_eq!(gitflow_base(&cfg(), GitflowKind::Support), "main");
    assert_eq!(gitflow_base(&cfg(), GitflowKind::Feature), "develop");
    assert!(gitflow_finish_targets(&cfg(), GitflowKind::Support).is_empty());
    assert_eq!(
        gitflow_finish_targets(&cfg(), GitflowKind::Bugfix),
        ["develop"]
    );
}

// --- gitflow.init ---

fn local_entries(r: &FakeRepo) -> Vec<ConfigEntry> {
    r.m()
        .config
        .iter()
        .filter(|e| e.scope == ConfigScope::Local)
        .cloned()
        .collect()
}

fn read_back(r: &FakeRepo) -> Option<GitflowConfig> {
    let config = r.m().config.clone();
    gitflow_from_entries(config.iter().map(|e| (e.key.as_str(), e.value.as_str())))
}

#[test]
fn writes_the_config_creates_develop_undo_restores_the_previous_values_redo_again() {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.config_local("gitflow.prefix.feature", "old/");
    r.m().config.push(ConfigEntry {
        key: "gitflow.prefix.hotfix".to_owned(),
        value: "global/".to_owned(),
        scope: ConfigScope::Global,
        origin: "y".to_owned(),
    });
    let h = GitflowInitHandler;
    assert_eq!(h.category(), CommandCategory::Local);
    assert_eq!(
        h.touches(&init(cfg())),
        [ChangeArea::Config, ChangeArea::Refs]
    );
    assert_eq!(h.describe(&init(cfg())).fallback, "Set up gitflow");
    let mut bad = serde_json::to_value(init(cfg())).unwrap();
    bad["config"]["main"] = json!("-x");
    assert!(h.parse_params(&bad).is_err());
    let mut bad = serde_json::to_value(init(cfg())).unwrap();
    bad["config"]["versionTagPrefix"] = json!("a..");
    assert!(h.parse_params(&bad).is_err());
    let mut bad = serde_json::to_value(init(cfg())).unwrap();
    bad["config"]["prefixes"]["feature"] = json!("a b");
    assert!(h.parse_params(&bad).is_err());
    expect_ok(block(h.preconditions(&r.ctx(), &init(cfg()))));
    expect_err(
        block(h.preconditions(
            &r.ctx(),
            &init(GitflowConfig {
                develop: "main".to_owned(),
                ..cfg()
            }),
        )),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(h.preconditions(&FakeRepo::new().ctx(), &init(cfg()))),
        ErrorCode::PreconditionFailed,
    );
    let out = expect_ok(block(h.execute(&r.ctx(), &init(cfg()))));
    assert_eq!(
        out.created,
        [RewriteRefChange {
            ref_name: "refs/heads/develop".to_owned(),
            before: None,
            after: Some(r.oid("a")),
        }]
    );
    assert_eq!(
        out.previous["gitflow.prefix.feature"].as_deref(),
        Some("old/")
    );
    assert_eq!(out.previous["gitflow.prefix.hotfix"], None);
    assert_eq!(read_back(&r), Some(cfg()));
    expect_ok(block(h.undo(&r.ctx(), &init(cfg()), &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/develop"), None);
    let left = local_entries(&r);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].key, "gitflow.prefix.feature");
    assert_eq!(left[0].value, "old/");
    expect_ok(block(h.redo(&r.ctx(), &init(cfg()), &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/develop"), Some(r.oid("a")));
    assert_eq!(read_back(&r), Some(cfg()));
}

#[test]
fn creates_a_missing_main_at_head_and_rolls_back_when_writing_the_config_fails() {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.on_branch("other", Some("a"));
    r.m().refs.remove("refs/heads/main");
    let h = GitflowInitHandler;
    r.fail_next("config.set", fake_error(ErrorCode::Io));
    expect_err(block(h.execute(&r.ctx(), &init(cfg()))), ErrorCode::Io);
    assert_eq!(r.ref_oid("refs/heads/main"), None);
    assert_eq!(r.ref_oid("refs/heads/develop"), None);
    let out = expect_ok(block(h.execute(&r.ctx(), &init(cfg()))));
    assert_eq!(
        out.created
            .iter()
            .map(|c| c.ref_name.as_str())
            .collect::<Vec<_>>(),
        ["refs/heads/main", "refs/heads/develop"]
    );
    r.fail_next("config.list", fake_error(ErrorCode::Io));
    expect_err(block(h.execute(&r.ctx(), &init(cfg()))), ErrorCode::Io);
}

#[test]
fn undo_refuses_when_a_created_branch_moved() {
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.commit("b", &["a"]);
    let h = GitflowInitHandler;
    let out = expect_ok(block(h.execute(&r.ctx(), &init(cfg()))));
    r.set_ref("refs/heads/develop", "b");
    expect_err(
        block(h.undo(&r.ctx(), &init(cfg()), &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    expect_err(
        block(h.redo(&r.ctx(), &init(cfg()), &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}

// --- gitflow.start ---

#[test]
fn creates_the_prefixed_branch_from_its_base_and_checks_it_out() {
    let r = flow();
    r.commit("d", &["a"]);
    r.set_ref("refs/heads/develop", "d");
    let h = GitflowStartHandler;
    let p = start(GitflowKind::Feature, "x", None);
    assert_eq!(h.refs_touched(&p), RefsTouched::All);
    assert_eq!(h.describe(&p).fallback, "Start feature x");
    assert!(
        h.parse_params(&json!({ "kind": "feature", "name": "x", "base": "-b" }))
            .is_err()
    );
    expect_ok(block(h.preconditions(&r.ctx(), &p)));
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    assert_eq!(out.branch, "refs/heads/feature/x");
    assert_eq!(out.oid, r.oid("d"));
    assert_eq!(
        out.pre,
        RewriteHead {
            ref_name: Some("refs/heads/main".to_owned()),
            oid: Some(r.oid("a")),
        }
    );
    assert_eq!(r.head().ref_name.as_deref(), Some("refs/heads/feature/x"));
    let hot = expect_ok(block(h.execute(
        &r.ctx(),
        &start(GitflowKind::Hotfix, "1", Some(&r.oid("a"))),
    )));
    assert_eq!(hot.oid, r.oid("a"));
    expect_err(
        block(h.preconditions(&r.ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    let dots = start(GitflowKind::Feature, "a..b", None);
    expect_err(
        block(h.preconditions(&r.ctx(), &dots)),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(h.execute(&r.ctx(), &dots)),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(h.execute(&r.ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h.preconditions(&FakeRepo::bare().ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    let plain = FakeRepo::new();
    plain.commit("a", &[]);
    expect_err(
        block(h.preconditions(&plain.ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h.execute(&plain.ctx(), &p)),
        ErrorCode::PreconditionFailed,
    );
}

// --- gitflow configuration read back from git config ---

#[test]
fn refuses_hand_edited_invalid_branch_names_precondition_failed_never_internal() {
    for develop in ["-x", "a b", "a..b"] {
        let r = FakeRepo::new();
        r.commit("a", &[]);
        local(
            &r,
            &gitflow_values(&GitflowConfig {
                develop: develop.to_owned(),
                ..cfg()
            }),
        );
        let s = GitflowStartHandler;
        let p = start(GitflowKind::Feature, "x", None);
        expect_err(
            block(s.preconditions(&r.ctx(), &p)),
            ErrorCode::PreconditionFailed,
        );
        expect_err(
            block(s.execute(&r.ctx(), &p)),
            ErrorCode::PreconditionFailed,
        );
        let f = finish_handler(Some(merging(&r, Merging::default()).build()));
        expect_err(
            block(f.execute(
                &r.ctx(),
                &GitflowFinishParams {
                    rebase: true,
                    ..fin(GitflowKind::Feature, "x")
                },
            )),
            ErrorCode::PreconditionFailed,
        );
        assert!(r.calls().is_empty());
    }
}

#[test]
fn rejects_a_base_that_is_not_a_revision_in_the_schema() {
    let h = GitflowStartHandler;
    assert!(
        h.parse_params(&json!({ "kind": "feature", "name": "x", "base": "x\u{1}" }))
            .is_err()
    );
    assert!(
        h.parse_params(&json!({ "kind": "feature", "name": "x", "base": "HEAD~1" }))
            .is_ok()
    );
}

// --- gitflow.finish ---

fn feature_repo() -> FakeRepo {
    let r = flow();
    r.commit("f1", &["a"]);
    r.on_branch("feature/x", Some("f1"));
    r
}

#[test]
fn merges_a_feature_into_develop_with_no_ff_and_deletes_it_undo_redo_restore() {
    let r = feature_repo();
    let seen: Arc<Mutex<Vec<MergeOptions>>> = Arc::default();
    let h = finish_handler(Some(
        merging(
            &r,
            Merging {
                seen: Some(Arc::clone(&seen)),
                ..Merging::default()
            },
        )
        .build(),
    ));
    let p = fin(GitflowKind::Feature, "x");
    assert_eq!(h.describe(&p).fallback, "Finish feature x");
    assert!(
        h.parse_params(&json!({ "kind": "support", "name": "x" }))
            .is_err()
    );
    expect_ok(block(h.preconditions(&r.ctx(), &p)));
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    assert_eq!(
        *seen.lock().unwrap(),
        [MergeOptions {
            message: Some("Merge branch 'feature/x' into develop".to_owned()),
            ..MergeOptions::new(
                Revspec::parse("refs/heads/feature/x").unwrap(),
                gitaverse_ports::FastForwardMode::No
            )
        }]
    );
    assert_eq!(out.merged_into, ["refs/heads/develop"]);
    assert_eq!(out.tag, None);
    assert_eq!(
        out.pre,
        RewriteHead {
            ref_name: Some("refs/heads/feature/x".to_owned()),
            oid: Some(r.oid("f1")),
        }
    );
    assert_eq!(out.post.ref_name.as_deref(), Some("refs/heads/develop"));
    assert_eq!(r.ref_oid("refs/heads/feature/x"), None);
    let after: BTreeMap<String, String> = r.refs();
    expect_ok(block(h.undo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.ref_oid("refs/heads/feature/x"), Some(r.oid("f1")));
    assert_eq!(r.ref_oid("refs/heads/develop"), Some(r.oid("a")));
    let head = r.head();
    assert_eq!(head.kind, HeadKind::Branch);
    assert_eq!(head.ref_name.as_deref(), Some("refs/heads/feature/x"));
    assert_eq!(head.oid, Some(r.oid("f1")));
    expect_ok(block(h.redo(&r.ctx(), &p, &snap(), &out)));
    assert_eq!(r.refs(), after);
    assert_eq!(r.head().ref_name.as_deref(), Some("refs/heads/develop"));
    expect_err(
        block(h.redo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}

#[test]
fn release_merges_into_main_tags_it_merges_the_tag_into_develop() {
    let r = flow();
    r.commit("r1", &["a"]);
    r.on_branch("release/1.0", Some("r1"));
    let seen: Arc<Mutex<Vec<MergeOptions>>> = Arc::default();
    let h = finish_handler(Some(
        merging(
            &r,
            Merging {
                seen: Some(Arc::clone(&seen)),
                ..Merging::default()
            },
        )
        .build(),
    ));
    let out = expect_ok(block(h.execute(
        &r.ctx(),
        &GitflowFinishParams {
            tag_message: Some("Release\n".to_owned()),
            ..fin(GitflowKind::Release, "1.0")
        },
    )));
    assert_eq!(out.merged_into, ["refs/heads/main", "refs/heads/develop"]);
    assert_eq!(out.tag.as_deref(), Some("refs/tags/v1.0"));
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .map(|m| (m.source.as_str().to_owned(), m.message.clone().unwrap()))
            .collect::<Vec<_>>(),
        [
            (
                "refs/heads/release/1.0".to_owned(),
                "Merge branch 'release/1.0' into main".to_owned()
            ),
            (
                "refs/tags/v1.0".to_owned(),
                "Merge tag 'v1.0' into develop".to_owned()
            ),
        ]
    );
    assert_eq!(r.ref_oid("refs/tags/v1.0"), r.ref_oid("refs/heads/main"));
    expect_ok(block(h.undo(
        &r.ctx(),
        &fin(GitflowKind::Release, "1.0"),
        &snap(),
        &out,
    )));
    assert_eq!(r.ref_oid("refs/tags/v1.0"), None);
    assert_eq!(r.ref_oid("refs/heads/main"), Some(r.oid("a")));
    assert_eq!(r.head().ref_name.as_deref(), Some("refs/heads/release/1.0"));
}

#[test]
fn keeps_the_branch_and_rebases_a_feature_onto_develop_first() {
    let r = feature_repo();
    let starts: Arc<Mutex<Vec<RebaseStartOptions>>> = Arc::default();
    let recorded = Arc::clone(&starts);
    let ports = merging(&r, Merging::default())
        .start(move |o| {
            recorded.lock().unwrap().push(o.clone());
            Ok(SequenceOutcome::Completed {
                head: None,
                autostash: None,
            })
        })
        .build();
    let h = finish_handler(Some(ports));
    let out = expect_ok(block(h.execute(
        &r.ctx(),
        &GitflowFinishParams {
            keep_branch: true,
            rebase: true,
            ..fin(GitflowKind::Feature, "x")
        },
    )));
    let develop = Revspec::parse("develop").unwrap();
    assert_eq!(
        *starts.lock().unwrap(),
        [RebaseStartOptions {
            upstream: Some(develop.clone()),
            range: Some(PortRange {
                from: develop,
                to: Some(RefName::parse("refs/heads/feature/x").unwrap()),
            }),
            ..RebaseStartOptions::default()
        }]
    );
    assert!(r.ref_oid("refs/heads/feature/x").is_some());
    assert_eq!(
        out.refs
            .iter()
            .map(|c| c.ref_name.as_str())
            .collect::<Vec<_>>(),
        ["refs/heads/develop"]
    );
}

#[test]
fn rolls_back_on_a_conflicting_merge_conflict_with_the_step_state_unchanged() {
    let r = flow();
    r.commit("h1", &["a"]);
    r.on_branch("hotfix/1", Some("h1"));
    let refs_before = r.refs();
    let head_before = r.head();
    let h = finish_handler(Some(
        merging(
            &r,
            Merging {
                stop_on: Some("refs/heads/develop"),
                ..Merging::default()
            },
        )
        .build(),
    ));
    let e = expect_err(
        block(h.execute(&r.ctx(), &fin(GitflowKind::Hotfix, "1"))),
        ErrorCode::Conflict,
    );
    assert_eq!(
        e.details().get("step").and_then(|v| v.as_str()),
        Some("merge:develop")
    );
    assert_eq!(
        e.details().get("paths").and_then(|v| v.as_str()),
        Some("c.txt")
    );
    assert_eq!(r.m().op, RepositoryOperationState::None);
    assert_eq!(r.refs(), refs_before);
    let head = r.head();
    assert_eq!(head.kind, HeadKind::Branch);
    assert_eq!(head.ref_name, head_before.ref_name);
    assert_eq!(head.oid, head_before.oid);
}

#[test]
fn rolls_back_on_a_failing_step_and_on_a_conflicting_rebase() {
    let r = feature_repo();
    let before = r.refs();
    let h = finish_handler(Some(
        merging(
            &r,
            Merging {
                fail_on: Some("refs/heads/develop"),
                ..Merging::default()
            },
        )
        .build(),
    ));
    expect_err(
        block(h.execute(&r.ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::HookRejected,
    );
    assert_eq!(r.refs(), before);
    let shared = Arc::clone(&r.shared);
    let stopping = merging(&r, Merging::default())
        .start(move |_| {
            let mut m = shared.model();
            m.op = RepositoryOperationState::Rebase {
                interactive: false,
                onto: None,
                head_name: None,
                current: None,
                total: None,
            };
            Ok(SequenceOutcome::Stopped(StoppedOutcome {
                reason: StopReason::Conflicts,
                operation: m.op.clone(),
                conflicts: vec![],
                head: None,
            }))
        })
        .build();
    let e = expect_err(
        block(finish_handler(Some(stopping)).execute(
            &r.ctx(),
            &GitflowFinishParams {
                rebase: true,
                ..fin(GitflowKind::Feature, "x")
            },
        )),
        ErrorCode::Conflict,
    );
    assert_eq!(
        e.details().get("step").and_then(|v| v.as_str()),
        Some("rebase")
    );
    assert_eq!(r.m().op, RepositoryOperationState::None);
    r.fail_next("branch.delete", fake_error(ErrorCode::Io));
    expect_err(
        block(
            finish_handler(Some(merging(&r, Merging::default()).build()))
                .execute(&r.ctx(), &fin(GitflowKind::Feature, "x")),
        ),
        ErrorCode::Io,
    );
    assert_eq!(r.refs(), before);
    assert_eq!(r.head().ref_name.as_deref(), Some("refs/heads/feature/x"));
}

#[test]
fn rolls_back_a_failing_tag_logs_a_failing_rollback() {
    let r = flow();
    r.commit("r1", &["a"]);
    r.on_branch("release/2", Some("r1"));
    let before = r.refs();
    r.fail_next("tag.create", fake_error(ErrorCode::Io));
    expect_err(
        block(
            finish_handler(Some(merging(&r, Merging::default()).build()))
                .execute(&r.ctx(), &fin(GitflowKind::Release, "2")),
        ),
        ErrorCode::Io,
    );
    assert_eq!(r.refs(), before);
    r.fail_next("branch.delete", fake_error(ErrorCode::Io));
    r.fail_next("refs.list", fake_error(ErrorCode::Io));
    // The first refs read (before) fails: nothing ran.
    expect_err(
        block(
            finish_handler(Some(merging(&r, Merging::default()).build()))
                .execute(&r.ctx(), &fin(GitflowKind::Release, "2")),
        ),
        ErrorCode::Io,
    );
}

#[test]
fn logs_a_rollback_that_cannot_complete_abort_refs_or_restore_failing() {
    let r = feature_repo();
    let logs = r.logger.install();
    let ports = merging(
        &r,
        Merging {
            stop_on: Some("refs/heads/develop"),
            ..Merging::default()
        },
    )
    .abort(|| Err(fake_error(ErrorCode::GitFailed)))
    .build();
    expect_err(
        block(finish_handler(Some(ports)).execute(&r.ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::Conflict,
    );
    assert!(!r.logger.find("gitflow rollback: abort failed").is_empty());
    drop(logs);

    let r2 = feature_repo();
    let _logs2 = r2.logger.install();
    let failing = merging(
        &r2,
        Merging {
            fail_on: Some("refs/heads/develop"),
            ..Merging::default()
        },
    )
    .build();
    // The rollback's refs read fails (the second read of execute).
    r2.fail_nth("refs.list", 2, fake_error(ErrorCode::Io));
    expect_err(
        block(finish_handler(Some(failing)).execute(&r2.ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::HookRejected,
    );
    assert!(
        !r2.logger
            .find("gitflow rollback: refs unreadable")
            .is_empty()
    );

    let r3 = feature_repo();
    let _logs3 = r3.logger.install();
    r3.fail_nth("checkout", 2, fake_error(ErrorCode::Io));
    expect_err(
        block(
            finish_handler(Some(
                merging(
                    &r3,
                    Merging {
                        fail_on: Some("refs/heads/develop"),
                        ..Merging::default()
                    },
                )
                .build(),
            ))
            .execute(&r3.ctx(), &fin(GitflowKind::Feature, "x")),
        ),
        ErrorCode::HookRejected,
    );
    assert!(!r3.logger.find("gitflow rollback failed").is_empty());
}

#[test]
fn checks_branches_tag_clean_tree_and_configuration_first() {
    let r = feature_repo();
    let h = finish_handler(Some(merging(&r, Merging::default()).build()));
    expect_err(
        block(h.preconditions(&r.ctx(), &fin(GitflowKind::Feature, "nope"))),
        ErrorCode::NotFound,
    );
    expect_err(
        block(h.preconditions(&r.ctx(), &fin(GitflowKind::Feature, "a..b"))),
        ErrorCode::InvalidArgument,
    );
    r.set_ref("refs/heads/release/3", "a");
    r.set_ref("refs/tags/v3", "a");
    expect_err(
        block(h.preconditions(&r.ctx(), &fin(GitflowKind::Release, "3"))),
        ErrorCode::PreconditionFailed,
    );
    r.m().status = vec![status_entry(
        "x",
        StatusCode::Unmodified,
        StatusCode::Modified,
    )];
    expect_err(
        block(h.preconditions(&r.ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::UnstagedChanges,
    );
    expect_err(
        block(h.preconditions(&FakeRepo::bare().ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::PreconditionFailed,
    );
    let plain = FakeRepo::new();
    plain.commit("a", &[]);
    expect_err(
        block(h.preconditions(&plain.ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(h.execute(&plain.ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(finish_handler(None).execute(&r.ctx(), &fin(GitflowKind::Feature, "x"))),
        ErrorCode::Unsupported,
    );
}

#[test]
fn undo_refuses_when_a_ref_moved_since_the_finish() {
    let r = feature_repo();
    let h = finish_handler(Some(merging(&r, Merging::default()).build()));
    let p = fin(GitflowKind::Feature, "x");
    let out = expect_ok(block(h.execute(&r.ctx(), &p)));
    // An unrelated ref may move; HEAD may not.
    r.set_ref("refs/heads/main", "f1");
    let merged = r.head().oid.unwrap();
    r.move_head(&r.oid("a"));
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.move_head(&merged);
    r.set_ref("refs/heads/feature/x", "a");
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
    r.m().refs.remove("refs/heads/feature/x");
    r.on_branch("main", None);
    expect_err(
        block(h.undo(&r.ctx(), &p, &snap(), &out)),
        ErrorCode::UndoConflict,
    );
}
