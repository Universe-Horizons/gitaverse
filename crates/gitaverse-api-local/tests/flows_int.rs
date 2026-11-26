//! Port of `src/flows.int.test.ts`: end-to-end flows of the local group on real temporary
//! repositories, through every transport (in-process, in-process through the JSON codec, and
//! the channel transport that replaces the TS `MessagePort` variant): stage, commit, undo and
//! redo with the state compared as git sees it; discard of untracked files and undo; hooks that
//! decline; signing status; events with their operation ids. Calls are typed by marker.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::needless_pass_by_value,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests read and write the fixture repositories \
              with std::fs (the crate under test still does no I/O)"
)]

mod support;

use std::future::Future;

use gitaverse_api::{ApiCallOptions, NoParams, RepoIdParams, Spawner};
use gitaverse_api_local::methods::{
    CommitCreate, SigningConfigure, SigningInspectSshKeyFiles, SigningListSshKeys,
    SigningSignersAdd, SigningSignersList, SigningSignersRemove, SigningStatus, StagingDiscard,
    StagingStage, UndoEntries, UndoRedo, UndoUndo,
};
use gitaverse_api_local::{
    CoAuthorParam, CommitCreateParams, DiscardTargetParam, SigningConfigureParams,
    SigningInspectSshKeyFilesParams, SigningSignersAddParams, SigningSignersRemoveParams,
    SshKeyFileKindDto, StagingDiscardParams, StagingStageParams,
};
use gitaverse_application::{EntryStatus, LocalPathList, SigningFormat, SigningScope};
use gitaverse_git_fixtures::{CommitOptions, RepoFixtureBuilder};
use gitaverse_kernel::{AppError, ErrorCode};
use gitaverse_ports::GpgKey;
use serde_json::json;
use support::rig::{LocalRig, TRANSPORT_KINDS, TransportKind, boot_local};
use support::{must, run, wait_for};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn base(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "a",
        CommitOptions::with_files([
            ("README.md", "hello\n"),
            ("dir with space/ñ ü.txt", "unicode\r\nline\r\n"),
        ]),
    )
}

async fn boot(
    spawn: &Spawner,
    kind: TransportKind,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
) -> LocalRig {
    boot_local(spawn, kind, |b| build(base(b))).await
}

fn repo(rig: &LocalRig) -> RepoIdParams {
    RepoIdParams {
        repo_id: rig.repo_id.clone(),
    }
}

fn stage(rig: &LocalRig, paths: LocalPathList) -> StagingStageParams {
    StagingStageParams {
        repo_id: rig.repo_id.clone(),
        paths,
    }
}

fn paths(list: &[&str]) -> LocalPathList {
    LocalPathList::Paths(list.iter().map(|p| (*p).to_owned()).collect())
}

fn commit(
    rig: &LocalRig,
    message: &str,
    co_authors: Option<Vec<CoAuthorParam>>,
) -> CommitCreateParams {
    CommitCreateParams {
        repo_id: rig.repo_id.clone(),
        message: message.to_owned(),
        amend: None,
        no_verify: None,
        sign: None,
        co_authors,
        allow_empty: None,
    }
}

/// Runs `flow` once per transport kind (TS `describe.each(kinds)`).
fn each_transport<F, Fut>(flow: F)
where
    F: Fn(Spawner, TransportKind) -> Fut,
    Fut: Future<Output = ()>,
{
    for kind in TRANSPORT_KINDS {
        run(|spawn| flow(spawn, kind));
    }
}

#[test]
fn staging_stage_then_commit_create_then_undo_undo_restores_the_state_redo_reapplies_it() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        let c = &rig.client;
        rig.stack.write("README.md", "hello again\n");
        rig.stack.write("new file.txt", "new\n");
        let start = rig.stack.state();

        must(
            c.call::<StagingStage>(stage(&rig, paths(&["README.md", "new file.txt"])), &o())
                .await,
        );
        let staged = rig.stack.state();
        assert_ne!(staged.index, start.index, "{kind:?}");

        let committed = must(
            c.call::<CommitCreate>(
                commit(
                    &rig,
                    "Second commit\n\nBody.",
                    Some(vec![CoAuthorParam {
                        name: "Ada".to_owned(),
                        email: "ada@example.com".to_owned(),
                    }]),
                ),
                &o(),
            )
            .await,
        );
        let value = committed.value.as_str().unwrap().to_owned();
        assert!(value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(
            committed.journal_entry_id.as_deref(),
            Some(committed.op_id.as_str())
        );
        let after_commit = rig.stack.state();
        assert_ne!(after_commit.head, start.head);

        let entries = must(c.call::<UndoEntries>(repo(&rig), &o()).await).entries;
        let types: Vec<&str> = entries.iter().map(|e| e.entry_type.as_str()).collect();
        assert_eq!(types, ["stage", "commit"]);
        assert!(
            entries
                .iter()
                .all(|e| e.status == EntryStatus::Done && e.undoable)
        );

        let undone = must(c.call::<UndoUndo>(repo(&rig), &o()).await);
        assert_eq!(
            undone.value.get("type").and_then(|v| v.as_str()),
            Some("commit")
        );
        assert_eq!(rig.stack.state(), staged);
        must(c.call::<UndoUndo>(repo(&rig), &o()).await);
        assert_eq!(rig.stack.state(), start);
        must(c.call::<UndoRedo>(repo(&rig), &o()).await);
        assert_eq!(rig.stack.state(), staged);
        must(c.call::<UndoRedo>(repo(&rig), &o()).await);
        assert_eq!(rig.stack.state(), after_commit);

        let after = must(c.call::<UndoEntries>(repo(&rig), &o()).await).entries;
        let statuses: Vec<EntryStatus> = after.iter().map(|e| e.status).collect();
        assert_eq!(statuses, [EntryStatus::Done, EntryStatus::Done]);
        rig.dispose().await;
    });
}

#[test]
fn staging_discard_of_untracked_files_is_undoable() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        rig.stack.write("scratch.txt", "precious\n");
        rig.stack.write("README.md", "edited\n");
        let before = rig.stack.state();
        let r = must(
            rig.client
                .call::<StagingDiscard>(
                    StagingDiscardParams {
                        repo_id: rig.repo_id.clone(),
                        target: DiscardTargetParam::Paths {
                            paths: LocalPathList::All,
                        },
                        staged: None,
                        untracked: Some(true),
                        ignored: None,
                    },
                    &o(),
                )
                .await,
        );
        assert!(r.journal_entry_id.is_some());
        assert!(!rig.stack.exists("scratch.txt"));
        assert_eq!(rig.stack.read("README.md"), "hello\n");

        must(rig.client.call::<UndoUndo>(repo(&rig), &o()).await);
        assert_eq!(rig.stack.read("scratch.txt"), "precious\n");
        assert_eq!(rig.stack.read("README.md"), "edited\n");
        assert_eq!(rig.stack.state(), before);
        rig.dispose().await;
    });
}

#[test]
fn a_declining_hook_answers_hook_rejected_with_the_hook_output_in_the_error_dto() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| {
            b.hook("pre-commit", "echo \"lint failed: no semicolons\" >&2", 1)
        })
        .await;
        rig.stack.write("README.md", "v2\n");
        must(
            rig.client
                .call::<StagingStage>(stage(&rig, LocalPathList::All), &o())
                .await,
        );
        let e = rig
            .client
            .call::<CommitCreate>(commit(&rig, "blocked", None), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::HookRejected);
        assert!(
            serde_json::to_string(&e.details)
                .unwrap()
                .contains("lint failed: no semicolons")
        );
        let events = rig.events.clone();
        wait_for(move || events.has("op.finished")).await;
        let outputs = serde_json::to_string(&rig.events.named("op.output")).unwrap();
        assert!(outputs.contains("lint failed"), "{kind:?}: {outputs}");
        let finished = rig.events.named("op.finished").pop().unwrap();
        assert_eq!(finished["result"], json!("error"));
        assert_eq!(finished["error"]["code"], json!("HookRejected"));
        rig.dispose().await;
    });
}

#[test]
fn events_carry_the_op_id_of_the_request_its_correlation_id_in_order() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        rig.stack.write("README.md", "changed\n");
        let r = must(
            rig.client
                .call::<StagingStage>(
                    stage(&rig, paths(&["README.md"])),
                    &ApiCallOptions {
                        correlation_id: Some("op-mine-1".to_owned()),
                        ..ApiCallOptions::default()
                    },
                )
                .await,
        );
        assert_eq!(r.op_id, "op-mine-1");
        let events = rig.events.clone();
        wait_for(move || events.has("journal.changed")).await;
        let names: Vec<String> = rig
            .events
            .of_op("op-mine-1")
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names.first().map(String::as_str), Some("op.started"));
        let events = rig.events.clone();
        wait_for(move || {
            events
                .of_op("op-mine-1")
                .last()
                .is_some_and(|(n, _)| n == "op.finished")
        })
        .await;
        let journal = rig.events.named("journal.changed").remove(0);
        assert_eq!(journal["repoId"], json!(rig.repo_id));
        rig.dispose().await;
    });
}

#[test]
fn signing_configure_is_journaled_and_undoable_signing_status_follows_the_config() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        rig.gpg
            .expect_call("version")
            .returns(Ok::<_, AppError>(Some("2.4.4".to_owned())))
            .persist();
        rig.gpg
            .expect_call("list_secret_keys")
            .returns(Ok::<_, AppError>(Vec::<GpgKey>::new()))
            .persist();
        let c = &rig.client;
        let before = must(c.call::<SigningStatus>(repo(&rig), &o()).await);
        assert_eq!(before.signing_key, None);
        assert!(before.gpg.available);
        assert_eq!(before.gpg.version.as_deref(), Some("2.4.4"));
        assert!(!before.sign_commits);

        let configured = must(
            c.call::<SigningConfigure>(
                SigningConfigureParams {
                    repo_id: rig.repo_id.clone(),
                    format: SigningFormat::Openpgp,
                    key: "0123456789ABCDEF".to_owned(),
                    program: None,
                    sign_commits: true,
                    sign_tags: false,
                    scope: SigningScope::Local,
                    allowed_signers_file: None,
                },
                &o(),
            )
            .await,
        );
        assert!(configured.journal_entry_id.is_some());
        let after = must(c.call::<SigningStatus>(repo(&rig), &o()).await);
        assert_eq!(after.signing_key.as_deref(), Some("0123456789ABCDEF"));
        assert!(after.sign_commits);
        assert!(after.problems.iter().any(|p| p.code == "keyNotInKeyring"));
        assert_eq!(
            rig.stack.git(&["config", "--local", "commit.gpgsign"]),
            "true\n"
        );

        must(c.call::<UndoUndo>(repo(&rig), &o()).await);
        let undone = must(c.call::<SigningStatus>(repo(&rig), &o()).await);
        assert_eq!(undone.signing_key, None);
        assert!(!undone.sign_commits);
        rig.dispose().await;
    });
}

#[test]
fn signing_list_ssh_keys_lists_the_public_keys_of_the_home_directory() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        let c = &rig.client;
        assert!(
            must(c.call::<SigningListSshKeys>(NoParams {}, &o()).await)
                .keys
                .is_empty()
        );
        let ssh = rig.home_dir.join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let key = "AAAAC3NzaC1lZDI1NTE5AAAAIGxqRQ4m2yoXy2x6ZkHfZlmBqEv3dVXx8gkGQ7v0hP2u";
        std::fs::write(
            ssh.join("id_ed25519.pub"),
            format!("ssh-ed25519 {key} ada@example.com\n"),
        )
        .unwrap();
        std::fs::write(ssh.join("id_ed25519"), "PRIVATE KEY MATERIAL\n").unwrap();
        let keys = must(c.call::<SigningListSshKeys>(NoParams {}, &o()).await).keys;
        let summary: Vec<(&str, &str, &str, &str)> = keys
            .iter()
            .map(|k| {
                (
                    k.name.as_str(),
                    k.key_type.as_str(),
                    k.key.as_str(),
                    k.comment.as_str(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [("id_ed25519", "ssh-ed25519", key, "ada@example.com")]
        );
        assert!(
            !serde_json::to_string(&keys)
                .unwrap()
                .contains("PRIVATE KEY")
        );
        // Rust addition: the private key next to the `.pub`.
        let private = ssh.join("id_ed25519").to_string_lossy().into_owned();
        assert_eq!(keys[0].private_key.as_deref(), Some(private.as_str()));
        rig.dispose().await;
    });
}

/// Rust addition: `signing.inspectSshKeyFiles` checks the two halves through the API.
#[test]
fn signing_inspect_ssh_key_files_checks_both_halves() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        let c = &rig.client;
        let ssh = rig.home_dir.join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let key = "AAAAC3NzaC1lZDI1NTE5AAAAIGxqRQ4m2yoXy2x6ZkHfZlmBqEv3dVXx8gkGQ7v0hP2u";
        std::fs::write(
            ssh.join("id_ed25519.pub"),
            format!("ssh-ed25519 {key} ada@example.com\n"),
        )
        .unwrap();
        std::fs::write(
            ssh.join("id_ed25519"),
            "-----BEGIN RSA PRIVATE KEY-----\nfiller\n-----END RSA PRIVATE KEY-----\n",
        )
        .unwrap();
        let public = ssh.join("id_ed25519.pub").to_string_lossy().into_owned();
        let files = must(
            c.call::<SigningInspectSshKeyFiles>(
                SigningInspectSshKeyFilesParams {
                    private_key: Some(public.clone()),
                    public_key: Some(public.clone()),
                },
                &o(),
            )
            .await,
        );
        assert_eq!(
            files.private_key.map(|c| c.kind),
            Some(SshKeyFileKindDto::PublicKey)
        );
        let checked = files.public_key.unwrap();
        assert_eq!(checked.kind, SshKeyFileKindDto::PublicKey);
        assert_eq!(checked.comment.as_deref(), Some("ada@example.com"));
        let private = ssh.join("id_ed25519").to_string_lossy().into_owned();
        assert_eq!(files.sibling_private.as_deref(), Some(private.as_str()));
        let refused = c
            .call::<SigningInspectSshKeyFiles>(
                SigningInspectSshKeyFilesParams {
                    private_key: Some("a\0b".to_owned()),
                    public_key: None,
                },
                &o(),
            )
            .await;
        assert!(refused.is_err());
        rig.dispose().await;
    });
}

#[test]
fn signing_signers_list_is_precondition_failed_until_an_allowed_signers_file_is_configured() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        let e = rig
            .client
            .call::<SigningSignersList>(repo(&rig), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::PreconditionFailed);
        rig.dispose().await;
    });
}

#[test]
fn signing_signers_add_and_remove_edit_the_configured_allowed_signers_file() {
    // Rust addition (TS has no test of `signing.signers.add` / `.remove`): every method of the
    // group is exercised.
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        let c = &rig.client;
        let file = rig.home_dir.join("signers dir").join("allowed_signers");
        let file_text = file.to_string_lossy().into_owned();
        must(
            c.call::<SigningConfigure>(
                SigningConfigureParams {
                    repo_id: rig.repo_id.clone(),
                    format: SigningFormat::Ssh,
                    key: "~/.ssh/id_ed25519.pub".to_owned(),
                    program: None,
                    sign_commits: false,
                    sign_tags: false,
                    scope: SigningScope::Local,
                    allowed_signers_file: Some(file_text.clone()),
                },
                &o(),
            )
            .await,
        );
        let key = "AAAAC3NzaC1lZDI1NTE5AAAAIGxqRQ4m2yoXy2x6ZkHfZlmBqEv3dVXx8gkGQ7v0hP2u";
        let add = |email: &str| SigningSignersAddParams {
            repo_id: rig.repo_id.clone(),
            name: "Ada Lovelace".to_owned(),
            email: email.to_owned(),
            key: format!("ssh-ed25519 {key} ada@laptop"),
        };
        must(
            c.call::<SigningSignersAdd>(add("ada@example.com"), &o())
                .await,
        );
        // Adding the same signer again is a no-op.
        must(
            c.call::<SigningSignersAdd>(add("ada@example.com"), &o())
                .await,
        );
        must(
            c.call::<SigningSignersAdd>(add("bob@example.com"), &o())
                .await,
        );
        let listed = must(c.call::<SigningSignersList>(repo(&rig), &o()).await).signers;
        let principals: Vec<Vec<String>> = listed.iter().map(|s| s.principals.clone()).collect();
        assert_eq!(
            principals,
            [
                vec!["ada@example.com".to_owned()],
                vec!["bob@example.com".to_owned()]
            ]
        );
        assert!(
            listed
                .iter()
                .all(|s| s.key_type == "ssh-ed25519" && s.key == key)
        );
        let on_disk = std::fs::read_to_string(&file).unwrap();
        assert!(
            on_disk.contains(&format!(
                "ada@example.com namespaces=\"git\" ssh-ed25519 {key} ada@laptop\n"
            )),
            "{on_disk}"
        );
        assert_eq!(listed[0].options.as_deref(), Some("namespaces=\"git\""));

        let remove = |email: &str| SigningSignersRemoveParams {
            repo_id: rig.repo_id.clone(),
            name: "Ada Lovelace".to_owned(),
            email: email.to_owned(),
        };
        must(
            c.call::<SigningSignersRemove>(remove("ada@example.com"), &o())
                .await,
        );
        // Removing an absent signer is a no-op.
        must(
            c.call::<SigningSignersRemove>(remove("nobody@example.com"), &o())
                .await,
        );
        let left = must(c.call::<SigningSignersList>(repo(&rig), &o()).await).signers;
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].principals, ["bob@example.com"]);

        // The wire refuses what the service would refuse later: an empty key, a bad e-mail.
        let e = c
            .call::<SigningSignersAdd>(
                SigningSignersAddParams {
                    key: String::new(),
                    ..add("ada@example.com")
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.details["fields"], json!(["key"]));
        let e = c
            .call::<SigningSignersAdd>(
                SigningSignersAddParams {
                    key: "not a key".to_owned(),
                    ..add("ada@example.com")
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
fn an_unknown_repository_id_is_not_found() {
    each_transport(|spawn, kind| async move {
        let rig = boot(&spawn, kind, |b| b).await;
        let e = rig
            .client
            .call::<StagingStage>(
                StagingStageParams {
                    repo_id: "does-not-exist".to_owned(),
                    paths: LocalPathList::All,
                },
                &o(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        rig.dispose().await;
    });
}
