//! Port of `src/queries.test.ts`: the read-style methods of the group (lists, undo journal,
//! signing, init) over scripted ports and an in-memory repository.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_api::{ApiCallOptions, ErrorDto, NoParams, Payload, RepoIdParams, Spawner};
use gitaverse_api_local::methods::{
    BranchCreate, CommitPreviewTrailers, CommitTemplate, HooksList, InitCreate, InitTemplates,
    SigningGenerateGpgKey, SigningListGpgKeys, SigningListSshKeys, SigningStatus, SigningVerify,
    StashList, SubmoduleList, UndoEntries, UndoPrune, UndoRedo, UndoUndo, WorktreeList,
};
use gitaverse_api_local::{
    BranchCreateParams, CoAuthorParam, CommitPreviewTrailersParams, HookInfoDto, HooksViewDto,
    InitCreateParams, LOCAL_METHOD_NAMES, SigningGenerateGpgKeyParams, SigningVerifyParams,
    SubmoduleDto, UndoPruneParams, WorktreeDto, WorktreeFlagDto,
};
use gitaverse_application::{
    EntryStatus, JournalEntry, JournalKeep, PartialEngine, RecordedHead, RecordedMessage,
    RecordedState, SigningStatusFormat,
};
use gitaverse_application_testing::local::{ScriptedHooks, ScriptedSubmodule, ScriptedWorktree};
use gitaverse_domain::{
    ChangeArea, HeadKind, Oid, RefName, RepoPath, RepoRelativePath, Submodule, SubmoduleState,
    Worktree, WorktreeFlag,
};
use gitaverse_kernel::{AppError, ErrorCode};
use gitaverse_ports::{
    GpgAlgorithm, GpgKey, GpgKeySpec, GpgValidity, HookInfo, HooksPort, SubmodulePort, WorktreePort,
};
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioBuilderOptions, changes, files};
use serde_json::{Value, json};
use support::unit_rig::{UnitOptions, UnitRig, app_error, boot_unit};
use support::{must, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn repo(id: &str) -> RepoIdParams {
    RepoIdParams {
        repo_id: id.to_owned(),
    }
}

async fn boot(spawn: &Spawner) -> UnitRig {
    boot_unit(spawn, UnitOptions::default()).await
}

fn oid(c: &str) -> Oid {
    Oid::parse(&c.repeat(40)).unwrap()
}

fn entry(id: &str) -> JournalEntry {
    JournalEntry {
        id: id.to_owned(),
        at: 1_700_000_000_000,
        entry_type: "commit".to_owned(),
        params: json!({ "message": "m" }),
        description: RecordedMessage::new("local.commit.describe", "Commit"),
        touches: vec![ChangeArea::Refs, ChangeArea::Index],
        snapshot: Some("snap-1".to_owned()),
        snapshot_commit: None,
        result: json!("a".repeat(40)),
        after: Some(RecordedState {
            head: RecordedHead {
                kind: HeadKind::Branch,
                ref_name: Some("refs/heads/main".to_owned()),
                oid: Some("a".repeat(40)),
            },
            refs: BTreeMap::new(),
            index_tree: None,
        }),
        status: EntryStatus::Done,
    }
}

// undo.*

#[test]
fn undo_entries_maps_the_journal_entries_and_redacts_secrets_in_parameters_and_results() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let secretive = JournalEntry {
            entry_type: "submodule.add".to_owned(),
            params: json!({
                "url": "https://user:hunter2pass@example.com/lib.git",
                "password": "p4ss",
                "path": "lib",
            }),
            result: json!({
                "name": "lib",
                "url": "https://user:hunter2pass@example.com/lib.git",
                "token": "tok-123",
            }),
            status: EntryStatus::Undone,
            ..entry("op-2")
        };
        let old = JournalEntry {
            after: None,
            snapshot: None,
            ..entry("op-old")
        };
        rig.journal.set(vec![entry("op-1"), secretive, old]);
        let entries = must(
            rig.client
                .call::<UndoEntries>(repo(&rig.repo_id), &o())
                .await,
        )
        .entries;
        let summary: Vec<(String, EntryStatus, bool)> = entries
            .iter()
            .map(|e| (e.id.clone(), e.status, e.undoable))
            .collect();
        assert_eq!(
            summary,
            [
                ("op-1".to_owned(), EntryStatus::Done, true),
                ("op-2".to_owned(), EntryStatus::Undone, true),
                ("op-old".to_owned(), EntryStatus::Done, false),
            ]
        );
        let text = serde_json::to_string(&entries).unwrap();
        assert!(!text.contains("hunter2pass"));
        assert!(!text.contains("p4ss"));
        assert!(!text.contains("tok-123"));
        assert!(text.contains("[REDACTED]"));
        assert_eq!(
            serde_json::to_value(&entries[0].description).unwrap(),
            json!({ "key": "local.commit.describe", "fallback": "Commit" })
        );
        assert_eq!(rig.journal.methods(), ["load"]);
        rig.dispose().await;
    });
}

#[test]
fn undo_undo_and_undo_redo_answer_the_entry_in_the_command_result() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.journal.set(vec![entry("op-1")]);
        let undone = must(rig.client.call::<UndoUndo>(repo(&rig.repo_id), &o()).await);
        assert_eq!(undone.op_id, "u1");
        let value = serde_json::to_value(&undone.value).unwrap();
        assert_eq!(value["id"], json!("op-1"));
        assert_eq!(value["type"], json!("commit"));
        assert_eq!(value["status"], json!("done"));
        let redone = must(rig.client.call::<UndoRedo>(repo(&rig.repo_id), &o()).await);
        assert_eq!(redone.op_id, "r1");
        assert_eq!(rig.journal.methods(), ["undo", "redo"]);
        rig.dispose().await;
    });
}

#[test]
fn undo_prune_passes_the_count_and_the_days() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for (count, days) in [(5, Some(30.0)), (0, None)] {
            must(
                rig.client
                    .call::<UndoPrune>(
                        UndoPruneParams {
                            repo_id: rig.repo_id.clone(),
                            count,
                            days,
                        },
                        &o(),
                    )
                    .await,
            );
        }
        let keeps: Vec<Option<JournalKeep>> = rig
            .journal
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, k)| *k)
            .collect();
        assert_eq!(
            keeps,
            [
                Some(JournalKeep {
                    count: 5,
                    days: Some(30.0)
                }),
                Some(JournalKeep {
                    count: 0,
                    days: None
                }),
            ]
        );
        rig.dispose().await;
    });
}

#[test]
fn rejects_a_negative_or_fractional_count_and_a_zero_day_limit_at_the_boundary() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for bad in [
            json!({ "count": -1 }),
            json!({ "count": 1.5 }),
            json!({ "count": 1, "days": 0 }),
        ] {
            let mut params = bad.as_object().unwrap().clone();
            params.insert("repoId".to_owned(), json!(rig.repo_id));
            let e = rig
                .client
                .call_payload("undo.prune", Payload::Json(Value::Object(params)), &o())
                .await
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidArgument, "{bad}");
        }
        assert!(rig.journal.calls.lock().unwrap().is_empty());
        rig.dispose().await;
    });
}

// stash.list

#[test]
fn lists_the_entries_newest_first_with_their_messages() {
    run(|spawn| async move {
        let data = ScenarioBuilder::with_options(ScenarioBuilderOptions {
            path: Some("/repo".to_owned()),
            ..ScenarioBuilderOptions::default()
        })
        .commit("a", files(&[("a.txt", "a\n")]))
        .stash(Some("one"), changes(&[("a.txt", Some("s1\n"))]))
        .stash(Some("two"), changes(&[("a.txt", Some("s2\n"))]))
        .build();
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                data: Some(data),
                ..UnitOptions::default()
            },
        )
        .await;
        let stashes = must(rig.client.call::<StashList>(repo(&rig.repo_id), &o()).await).stashes;
        let indices: Vec<u32> = stashes.iter().map(|s| s.index).collect();
        assert_eq!(indices, [0, 1]);
        assert!(stashes[0].message.contains("two"));
        assert!(stashes[1].message.contains("one"));
        rig.dispose().await;
    });
}

// worktree.list, submodule.list, hooks.list

#[test]
fn map_the_ports_records_to_dtos() {
    run(|spawn| async move {
        let worktree = Arc::new(ScriptedWorktree::new("worktree"));
        worktree.expect_call("list").returns(Ok::<_, AppError>(vec![
            Worktree {
                path: RepoPath::parse("/repo").unwrap(),
                head: Some(oid("a")),
                branch: Some(RefName::parse("refs/heads/main").unwrap()),
                is_bare: false,
                is_detached: false,
                locked: None,
                prunable: None,
                is_main: true,
            },
            Worktree {
                path: RepoPath::parse("/wt/one").unwrap(),
                head: None,
                branch: None,
                is_bare: false,
                is_detached: true,
                locked: Some(WorktreeFlag {
                    reason: Some("busy".to_owned()),
                }),
                prunable: Some(WorktreeFlag::default()),
                is_main: false,
            },
        ]));
        let submodule = Arc::new(ScriptedSubmodule::new("submodule"));
        submodule
            .expect_call("list")
            .returns(Ok::<_, AppError>(vec![Submodule {
                name: "lib".to_owned(),
                path: RepoRelativePath::parse("vendor/lib").unwrap(),
                url: Some("https://user:s3cretpass@example.com/lib.git".to_owned()),
                head: Some(oid("b")),
                state: SubmoduleState::Initialized,
            }]));
        let hooks = Arc::new(ScriptedHooks::new("hooks"));
        hooks
            .expect_call("hooks_path")
            .returns(Ok::<_, AppError>(PathBuf::from("/repo/.git/hooks")));
        hooks
            .expect_call("list")
            .returns(Ok::<_, AppError>(vec![HookInfo {
                name: "pre-commit".to_owned(),
                path: PathBuf::from("/repo/.git/hooks/pre-commit"),
                enabled: true,
            }]));
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                write: Some(PartialEngine {
                    worktree: Some(worktree as Arc<dyn WorktreePort>),
                    submodule: Some(submodule as Arc<dyn SubmodulePort>),
                    hooks: Some(hooks as Arc<dyn HooksPort>),
                    ..PartialEngine::default()
                }),
                ..UnitOptions::default()
            },
        )
        .await;
        let w = must(
            rig.client
                .call::<WorktreeList>(repo(&rig.repo_id), &o())
                .await,
        )
        .worktrees;
        assert_eq!(
            w,
            [
                WorktreeDto {
                    path: "/repo".to_owned(),
                    head: Some("a".repeat(40)),
                    branch: Some("refs/heads/main".to_owned()),
                    held_branch: None,
                    loose_commits: None,
                    set_aside: None,
                    foreign: false,
                    is_bare: false,
                    is_detached: false,
                    is_main: true,
                    locked: None,
                    prunable: None,
                },
                WorktreeDto {
                    path: "/wt/one".to_owned(),
                    head: None,
                    branch: None,
                    held_branch: None,
                    loose_commits: None,
                    set_aside: Some(Vec::new()),
                    foreign: false,
                    is_bare: false,
                    is_detached: true,
                    is_main: false,
                    locked: Some(WorktreeFlagDto {
                        reason: Some("busy".to_owned()),
                    }),
                    prunable: Some(WorktreeFlagDto::default()),
                },
            ]
        );
        assert_eq!(
            serde_json::to_value(&w[1]).unwrap(),
            json!({ "path": "/wt/one", "isBare": false, "isDetached": true, "isMain": false,
                    "setAside": [], "locked": { "reason": "busy" }, "prunable": {} })
        );
        let s = must(
            rig.client
                .call::<SubmoduleList>(repo(&rig.repo_id), &o())
                .await,
        )
        .submodules;
        assert_eq!(
            s,
            [SubmoduleDto {
                name: "lib".to_owned(),
                path: "vendor/lib".to_owned(),
                url: Some("https://[REDACTED]@example.com/lib.git".to_owned()),
                head: Some("b".repeat(40)),
                state: SubmoduleState::Initialized,
            }]
        );
        let h = must(rig.client.call::<HooksList>(repo(&rig.repo_id), &o()).await);
        assert_eq!(
            h,
            HooksViewDto {
                path: "/repo/.git/hooks".to_owned(),
                configured: None,
                hooks: vec![HookInfoDto {
                    name: "pre-commit".to_owned(),
                    path: "/repo/.git/hooks/pre-commit".to_owned(),
                    enabled: true,
                }],
            }
        );
        rig.dispose().await;
    });
}

#[test]
fn answer_unsupported_when_the_engine_lacks_the_port() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let codes = [
            rig.client
                .call::<WorktreeList>(repo(&rig.repo_id), &o())
                .await
                .unwrap_err()
                .code,
            rig.client
                .call::<SubmoduleList>(repo(&rig.repo_id), &o())
                .await
                .unwrap_err()
                .code,
            rig.client
                .call::<HooksList>(repo(&rig.repo_id), &o())
                .await
                .unwrap_err()
                .code,
        ];
        assert_eq!(codes, [ErrorCode::Unsupported; 3]);
        rig.dispose().await;
    });
}

#[test]
fn port_errors_come_back_as_typed_error_dtos() {
    run(|spawn| async move {
        let worktree = Arc::new(ScriptedWorktree::new("worktree"));
        worktree
            .expect_call("list")
            .returns(Err::<Vec<Worktree>, _>(app_error(
                ErrorCode::GitFailed,
                "x",
                "git failed",
            )));
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                write: Some(PartialEngine {
                    worktree: Some(worktree as Arc<dyn WorktreePort>),
                    ..PartialEngine::default()
                }),
                ..UnitOptions::default()
            },
        )
        .await;
        let e = rig
            .client
            .call::<WorktreeList>(repo(&rig.repo_id), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::GitFailed);
        rig.dispose().await;
    });
}

// commit.previewTrailers

fn co_author(name: &str, email: &str) -> CoAuthorParam {
    CoAuthorParam {
        name: name.to_owned(),
        email: email.to_owned(),
    }
}

#[test]
fn adds_deduplicated_co_authored_by_trailers_and_works_without_a_repository() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(
            rig.client
                .call::<CommitPreviewTrailers>(
                    CommitPreviewTrailersParams {
                        message: "Subject\n\nBody".to_owned(),
                        co_authors: vec![
                            co_author("Ada", "ada@example.com"),
                            co_author("Ada again", "ADA@example.com"),
                        ],
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(r.message.matches("Co-authored-by:").count(), 1);
        assert!(r.message.starts_with("Subject\n\nBody"));
        rig.dispose().await;
    });
}

#[test]
fn returns_the_message_unchanged_without_co_authors() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(
            rig.client
                .call::<CommitPreviewTrailers>(
                    CommitPreviewTrailersParams {
                        message: "Only subject".to_owned(),
                        co_authors: vec![],
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(r.message.trim(), "Only subject");
        rig.dispose().await;
    });
}

// init.*

fn init_params(path: &str) -> InitCreateParams {
    InitCreateParams {
        path: path.to_owned(),
        bare: None,
        initial_branch: None,
        gitignore_templates: None,
        licence: None,
        readme: None,
    }
}

#[test]
fn init_templates_lists_sorted_catalogue_names() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let t = must(rig.client.call::<InitTemplates>(NoParams {}, &o()).await);
        let mut sorted = t.gitignore.clone();
        sorted.sort();
        assert_eq!(t.gitignore, sorted);
        assert!(t.gitignore.len() > 3);
        assert!(t.licences.contains(&"MIT".to_owned()));
        assert!(t.licences.contains(&"BSD-2-Clause".to_owned()));
        rig.dispose().await;
    });
}

#[test]
fn init_create_maps_the_discovery_error() {
    run(|spawn| async move {
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                init_error: Some(app_error(ErrorCode::Io, "io", "cannot create")),
                ..UnitOptions::default()
            },
        )
        .await;
        let e = rig
            .client
            .call::<InitCreate>(init_params("/new/place"), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Io);
        rig.dispose().await;
    });
}

#[test]
fn init_create_rejects_an_unknown_template_with_invalid_argument_before_creating_anything() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = rig
            .client
            .call::<InitCreate>(
                InitCreateParams {
                    gitignore_templates: Some(vec!["NoSuchTemplate".to_owned()]),
                    ..init_params("/new/place")
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn init_create_validates_the_options_at_the_boundary() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for bad in [
            json!({ "path": "" }),
            json!({ "path": "x\u{0}y" }),
            // Relative: would resolve against the core process's working directory.
            json!({ "path": "relative/place" }),
            json!({ "path": "/p", "licence": { "id": "MIT", "year": 1 } }),
        ] {
            let e = rig
                .client
                .call_payload("init.create", Payload::Json(bad.clone()), &o())
                .await
                .unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidArgument, "{bad}");
        }
        rig.dispose().await;
    });
}

// signing.*

fn gpg_key(expires: Option<i64>) -> GpgKey {
    GpgKey {
        key_id: "0123456789ABCDEF".to_owned(),
        fingerprint: "F".repeat(40),
        user_ids: vec!["Ada <ada@example.com>".to_owned()],
        algorithm: "ed25519".to_owned(),
        created: 1_700_000_000,
        expires,
        can_sign: true,
        validity: GpgValidity::Valid,
    }
}

#[test]
fn status_maps_the_service_status() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.gpg
            .expect_call("version")
            .returns(Ok::<_, AppError>(Some("2.4.4".to_owned())))
            .persist();
        let s = must(
            rig.client
                .call::<SigningStatus>(repo(&rig.repo_id), &o())
                .await,
        );
        assert!(s.gpg.available);
        assert_eq!(s.gpg.version.as_deref(), Some("2.4.4"));
        assert_eq!(s.format, SigningStatusFormat::Openpgp);
        rig.dispose().await;
    });
}

#[test]
fn list_gpg_keys_maps_keys_a_missing_gpg_is_not_found() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.gpg
            .expect_call("list_secret_keys")
            .returns(Ok::<_, AppError>(vec![gpg_key(Some(1_800_000_000))]));
        let keys = must(
            rig.client
                .call::<SigningListGpgKeys>(NoParams {}, &o())
                .await,
        )
        .keys;
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].key_id, "0123456789ABCDEF");
        assert_eq!(keys[0].expires, Some(1_800_000_000));
        assert!(keys[0].can_sign);
        rig.gpg
            .expect_call("list_secret_keys")
            .returns(Err::<Vec<GpgKey>, _>(app_error(
                ErrorCode::NotFound,
                "gpg",
                "no gpg",
            )));
        let e = rig
            .client
            .call::<SigningListGpgKeys>(NoParams {}, &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn generate_gpg_key_passes_the_spec_wraps_the_passphrase_as_a_secret_and_never_echoes_it() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.gpg
            .expect_call("generate_key")
            .returns(Ok::<_, AppError>(gpg_key(None)));
        let r = must(
            rig.client
                .call::<SigningGenerateGpgKey>(
                    SigningGenerateGpgKeyParams {
                        name: "Ada".to_owned(),
                        email: "ada@example.com".to_owned(),
                        comment: None,
                        algorithm: Some(GpgAlgorithm::Ed25519),
                        expires_in_days: None,
                        passphrase: Some("correct horse battery staple".to_owned()),
                    },
                    &o(),
                )
                .await,
        );
        assert!(!serde_json::to_string(&r).unwrap().contains("correct horse"));
        let calls = rig.gpg.calls_to("generate_key");
        let spec = calls[0].get::<GpgKeySpec>(0).expect("the spec");
        assert_eq!(spec.name, "Ada");
        assert_eq!(spec.email, "ada@example.com");
        assert_eq!(spec.expires_in_days, None);
        assert_eq!(
            spec.passphrase
                .as_ref()
                .map(gitaverse_kernel::Secret::expose),
            Some("correct horse battery staple")
        );
        // Registered as a secret: redaction removes it from any text.
        assert!(!gitaverse_kernel::redact("x correct horse battery staple y").contains("horse"));
        rig.dispose().await;
    });
}

#[test]
fn list_ssh_keys_answers_an_empty_list_when_ssh_does_not_exist() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(
            rig.client
                .call::<SigningListSshKeys>(NoParams {}, &o())
                .await,
        );
        assert!(r.keys.is_empty());
        rig.dispose().await;
    });
}

#[test]
fn signing_verify_rejects_a_malformed_object_id_at_the_boundary() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = rig
            .client
            .call::<SigningVerify>(
                SigningVerifyParams {
                    repo_id: rig.repo_id.clone(),
                    oid: "zzz".to_owned(),
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

// repository resolution

#[test]
fn every_repository_method_answers_not_found_for_a_closed_repository() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let id = "cli:/not/open";
        let c = &rig.client;
        let errors: Vec<ErrorDto> = vec![
            c.call::<UndoEntries>(repo(id), &o()).await.unwrap_err(),
            c.call::<UndoUndo>(repo(id), &o()).await.unwrap_err(),
            c.call::<StashList>(repo(id), &o()).await.unwrap_err(),
            c.call::<HooksList>(repo(id), &o()).await.unwrap_err(),
            c.call::<SigningStatus>(repo(id), &o()).await.unwrap_err(),
            c.call::<CommitTemplate>(repo(id), &o()).await.unwrap_err(),
            c.call::<BranchCreate>(
                BranchCreateParams {
                    repo_id: id.to_owned(),
                    name: "x".to_owned(),
                    start_point: None,
                    force: None,
                    track: None,
                },
                &o(),
            )
            .await
            .unwrap_err(),
        ];
        for e in &errors {
            assert_eq!(e.code, ErrorCode::NotFound);
        }
        assert!(rig.executed().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn a_malformed_repository_id_is_invalid_argument() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let e = rig
            .client
            .call::<StashList>(repo(""), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        rig.dispose().await;
    });
}

#[test]
fn every_method_refuses_non_objects() {
    // TS `it.each(commandKinds)('%s refuses non-objects')` at the method level: zod
    // `z.object` refuses every non-object, including the methods that reuse the read group's
    // `RepoIdParams` and `NoParams`; serde alone would read `["r1"]` as `{ repoId: "r1" }`.
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        for name in LOCAL_METHOD_NAMES {
            for bad in [
                json!(null),
                json!("x"),
                json!(3),
                json!(true),
                json!([]),
                json!([rig.repo_id.clone()]),
                json!([rig.repo_id.clone(), "main", 1]),
            ] {
                let e = rig
                    .client
                    .call_payload(name, Payload::Json(bad.clone()), &o())
                    .await
                    .expect_err(&format!("{name} accepted {bad}"));
                assert_eq!(e.code, ErrorCode::InvalidArgument, "{name} {bad}");
                assert_eq!(e.message.key, "error.api.invalidParams", "{name} {bad}");
                assert_eq!(e.details["fields"], json!(["(root)"]), "{name} {bad}");
            }
        }
        rig.dispose().await;
    });
}
