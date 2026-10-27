//! End to end through the API, over both transports, against real git (port of
//! `productivity.int.test.ts`): blame (renames, CRLF, unicode, boundary commits, options,
//! cancellation), search (branches, tags, files, refresh), the author index, working files
//! (save and stage as one undoable step, stale writes, encodings, path escapes), workspaces
//! (synced folders, WIP, bulk fetch against local bare remotes with a missing repository, the
//! Launchpad's WIP items) and the terminal's binary frames over a fake pty.
//!
//! Each flow runs once per transport kind (in process and the JSON channel), each on a fresh
//! stack, as the TS `describe.each`.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and files of the fixture repositories on disk"
)]

mod support;

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use gitaverse_api::JsonValue;
use gitaverse_api::{ApiCallOptions, Spawner};
use gitaverse_api_productivity::events::{
    NotificationDelivered, SettingsChanged, TerminalClosed, TerminalData, WorkspacesBulkProgress,
};
use gitaverse_api_productivity::methods::{
    AuthorsList, BlameFile, FilesChangedSince, FilesRead, FilesVersion, FilesWrite, LaunchpadItems,
    NotificationsNotify, SearchQuery, SearchRebuild, SettingsSet, TerminalClose, TerminalOpen,
    TerminalReplay, TerminalWrite, WipRepos, WorkspacesAddRepo, WorkspacesBulk, WorkspacesCreate,
    WorkspacesRefresh, WorkspacesSyncFolder,
};
use gitaverse_api_productivity::{
    AuthorsListParams, BlameFileParams, BlameResultDto, FileVersionDto, FilesChangedSinceParams,
    FilesReadParams, FilesVersionParams, FilesWriteParams, LaunchpadDetailDto,
    LaunchpadItemsParams, NotificationsNotifyParams, RequestMessage, SearchHitDto,
    SearchQueryParams, SearchRebuildParams, SettingsSetParams, TerminalCloseParams, TerminalInput,
    TerminalOpenParams, TerminalReplayParams, TerminalWriteParams, WipReposParams, WorkspaceDto,
    WorkspacesAddRepoParams, WorkspacesBulkParams, WorkspacesCreateParams, WorkspacesRefreshParams,
    WorkspacesSyncFolderParams,
};
use gitaverse_application::{
    BulkAction, BulkItemStatus, ExternalChange, LaunchpadKind, NotificationPosition,
    NotificationSeverity, RefreshCause, SearchKind, WritableEncoding, WriteEol,
};
use gitaverse_domain::{ChangeArea, EolStyle, RepoId, TextEncodingName};
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, GitCallOptions, IsolatedGitEnv, Repo, RepoFixture,
    RepoFixtureBuilder, TagOptions,
};
use gitaverse_kernel::{CancellationToken, ErrorCode};
use serde_json::json;
use support::rig::{ProductivityRig, TransportKind, boot_productivity, each_transport};
use support::{code_of, eventually, must, named, names, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

const ADA: (&str, &str) = ("Ada Lovelace", "ada@example.test");
const BOB: (&str, &str) = ("Bob Builder", "bob@example.test");

fn commit(files: &[(&str, &str)], author: (&str, &str)) -> CommitOptions {
    CommitOptions::with_files(files.iter().map(|(p, c)| (*p, *c))).author(author.0, author.1)
}

/// a.txt written by Ada, then edited by Bob; README by Ada.
fn history(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit(
        "first",
        commit(
            &[("a.txt", "one\ntwo\nthree\n"), ("README.md", "readme\n")],
            ADA,
        ),
    )
    .commit(
        "second",
        commit(&[("a.txt", "one\nTWO\nthree\nfour\n")], BOB),
    )
    .branch("feature/login", BranchOptions::default())
    .tag("v1.0", TagOptions::default())
}

async fn open(
    env: &IsolatedGitEnv,
    build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder,
    kind: TransportKind,
    others: usize,
    spawn: &Spawner,
) -> ProductivityRig {
    boot_productivity(env, build(RepoFixture::in_env(env)), kind, others, spawn).await
}

fn blame_params(r: &ProductivityRig, rev: &str, path: &str) -> BlameFileParams {
    BlameFileParams {
        repo_id: r.repo_id.clone(),
        rev: rev.to_owned(),
        path: path.to_owned(),
        ignore_whitespace: None,
        moves: None,
        copies: None,
        lines: None,
        max_lines: None,
    }
}

fn all_lines(res: &BlameResultDto) -> Vec<String> {
    res.hunks
        .iter()
        .flat_map(|h| h.lines.clone().unwrap_or_default())
        .collect()
}

fn read_params(r: &ProductivityRig, path: &str) -> FilesReadParams {
    FilesReadParams {
        repo_id: r.repo_id.clone(),
        path: path.to_owned(),
        encoding: None,
        max_bytes: None,
    }
}

fn write_params(r: &ProductivityRig, path: &str, content: &str) -> FilesWriteParams {
    FilesWriteParams {
        repo_id: r.repo_id.clone(),
        path: path.to_owned(),
        content: content.to_owned(),
        encoding: WritableEncoding::Utf8,
        eol: WriteEol::Lf,
        bom: None,
        stage: None,
        expected: None,
    }
}

fn changed_since(r: &ProductivityRig, path: &str, seen: FileVersionDto) -> FilesChangedSinceParams {
    FilesChangedSinceParams {
        repo_id: r.repo_id.clone(),
        path: path.to_owned(),
        seen: Some(seen),
    }
}

fn in_repo(r: &ProductivityRig, rel: &str) -> std::path::PathBuf {
    r.stack.local.repo.path().join(rel)
}

fn git_in(repo: &Repo, args: &[&str], cwd: Option<&Path>) -> String {
    let opts = cwd.map_or_else(GitCallOptions::default, GitCallOptions::cwd);
    let r = repo.git_with(args, &opts).expect("git");
    String::from_utf8_lossy(&r.stdout).trim().to_owned()
}

async fn create_workspace(r: &ProductivityRig, name: &str) -> WorkspaceDto {
    must(
        r.client
            .call::<WorkspacesCreate>(
                WorkspacesCreateParams {
                    name: name.to_owned(),
                    color: None,
                },
                &o(),
            )
            .await,
    )
}

async fn add_repo(r: &ProductivityRig, workspace_id: &str, path: &Path) {
    must(
        r.client
            .call::<WorkspacesAddRepo>(
                WorkspacesAddRepoParams {
                    workspace_id: workspace_id.to_owned(),
                    path: path.to_string_lossy().into_owned(),
                },
                &o(),
            )
            .await,
    );
}

// --- blame --------------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn attributes_every_line_once_to_the_right_commit_and_author() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let res = must(
            r.client
                .call::<BlameFile>(blame_params(&r, "HEAD", "a.txt"), &o())
                .await,
        );
        assert!(!res.truncated);
        assert_eq!(res.line_count, 4);
        let covered: Vec<u32> = res
            .hunks
            .iter()
            .flat_map(|h| (0..h.line_count).map(move |i| h.final_start + i))
            .collect();
        assert_eq!(covered, [1, 2, 3, 4]);
        assert_eq!(all_lines(&res), ["one", "TWO", "three", "four"]);
        let second = r.git(&["rev-parse", "HEAD"]);
        let first = r.git(&["rev-parse", "HEAD~1"]);
        let by_line: HashMap<u32, _> = res
            .hunks
            .iter()
            .flat_map(|h| (0..h.line_count).map(move |i| (h.final_start + i, h)))
            .collect();
        let l1 = by_line[&1];
        assert_eq!(
            (l1.oid.as_str(), l1.summary.as_str()),
            (first.as_str(), "first")
        );
        assert!(l1.boundary);
        assert_eq!((l1.author.name.as_str(), l1.author.email.as_str()), ADA);
        let l2 = by_line[&2];
        assert_eq!(
            (l2.oid.as_str(), l2.summary.as_str()),
            (second.as_str(), "second")
        );
        assert_eq!((l2.author.name.as_str(), l2.author.email.as_str()), BOB);
        assert_eq!(by_line[&4].oid, second);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn blames_an_older_revision_and_omits_the_line_texts_on_request() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let mut p = blame_params(&r, "HEAD~1", "a.txt");
        p.lines = Some(false);
        let res = must(r.client.call::<BlameFile>(p, &o()).await);
        assert_eq!(res.line_count, 3);
        assert_eq!(res.hunks.len(), 1);
        assert!(res.hunks[0].lines.is_none());
        assert_eq!(res.hunks[0].author.name, ADA.0);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn keeps_cr_of_crlf_endings_and_unicode_content() {
    each_transport(|env, kind, spawn| async move {
        let build = |b: RepoFixtureBuilder| {
            b.commit(
                "crlf",
                commit(
                    &[("w.txt", "zeile eins\r\nzweite ü 日本語 🎉\r\nlast")],
                    ADA,
                ),
            )
        };
        let r = open(&env, build, kind, 0, &spawn).await;
        let res = must(
            r.client
                .call::<BlameFile>(blame_params(&r, "HEAD", "w.txt"), &o())
                .await,
        );
        assert_eq!(
            all_lines(&res),
            ["zeile eins\r", "zweite ü 日本語 🎉\r", "last"]
        );
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn follows_a_rename_the_hunk_reports_the_file_name_at_its_commit() {
    each_transport(|env, kind, spawn| async move {
        let build = |b: RepoFixtureBuilder| {
            b.commit("add", commit(&[("old.txt", "x\ny\nz\n")], ADA))
                .commit(
                    "rename",
                    commit(&[("new.txt", "x\ny\nz\n")], BOB).remove("old.txt"),
                )
        };
        let r = open(&env, build, kind, 0, &spawn).await;
        let res = must(
            r.client
                .call::<BlameFile>(blame_params(&r, "HEAD", "new.txt"), &o())
                .await,
        );
        assert_eq!(res.line_count, 3);
        assert!(
            res.hunks
                .iter()
                .all(|h| h.summary == "add" && h.author.name == ADA.0)
        );
        assert_eq!(res.hunks[0].path, "old.txt");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn an_empty_file_has_no_hunks_a_missing_path_and_an_unknown_revision_are_errors() {
    each_transport(|env, kind, spawn| async move {
        let build = |b: RepoFixtureBuilder| b.commit("e", commit(&[("empty.txt", "")], ADA));
        let r = open(&env, build, kind, 0, &spawn).await;
        let empty = must(
            r.client
                .call::<BlameFile>(blame_params(&r, "HEAD", "empty.txt"), &o())
                .await,
        );
        assert!(empty.hunks.is_empty());
        assert_eq!(empty.line_count, 0);
        let missing = r
            .client
            .call::<BlameFile>(blame_params(&r, "HEAD", "nope.txt"), &o())
            .await;
        assert!(missing.is_err());
        let bad_rev = r
            .client
            .call::<BlameFile>(blame_params(&r, "no-such-branch", "empty.txt"), &o())
            .await;
        assert!(bad_rev.is_err());
        // Neither failure leaked an absolute path of the machine into the message.
        let text = serde_json::to_string(&missing.unwrap_err()).unwrap();
        assert!(!text.contains(&r.path()));
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_request_cancelled_up_front_answers_cancelled_and_runs_no_blame() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let res = r
            .client
            .call::<BlameFile>(
                blame_params(&r, "HEAD", "a.txt"),
                &ApiCallOptions {
                    cancel: Some(cancel),
                    ..ApiCallOptions::default()
                },
            )
            .await;
        assert_eq!(code_of(res), ErrorCode::Cancelled);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn max_lines_cuts_a_long_file_on_a_hunk_boundary() {
    each_transport(|env, kind, spawn| async move {
        let lines: String = (0..3000)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let edited = lines.replace("line 1500\n", "LINE 1500\n");
        let build = move |b: RepoFixtureBuilder| {
            b.commit("big", commit(&[("big.txt", &lines)], ADA))
                .commit("edit", commit(&[("big.txt", &edited)], BOB))
        };
        let r = open(&env, build, kind, 0, &spawn).await;
        let mut p = blame_params(&r, "HEAD", "big.txt");
        p.lines = Some(false);
        let full = must(r.client.call::<BlameFile>(p.clone(), &o()).await);
        assert_eq!(full.line_count, 3000);
        assert_eq!(full.hunks.len(), 3);
        p.max_lines = Some(2000);
        let cut = must(r.client.call::<BlameFile>(p, &o()).await);
        assert!(cut.truncated);
        // Hunks: lines 1-1500 (Ada), line 1501 (Bob), lines 1502-3000 (Ada); the last does not fit.
        assert_eq!(cut.line_count, 1501);
        assert_eq!(cut.hunks.len(), 2);
        assert_eq!(
            (cut.hunks[1].final_start, cut.hunks[1].line_count),
            (1501, 1)
        );
        r.dispose().await;
    });
}

// --- search and authors -------------------------------------------------------------------------

async fn q(r: &ProductivityRig, text: &str, kinds: Option<Vec<SearchKind>>) -> Vec<SearchHitDto> {
    must(
        r.client
            .call::<SearchQuery>(
                SearchQueryParams {
                    text: text.to_owned(),
                    kinds,
                    limit: None,
                    repo_id: Some(r.repo_id.clone()),
                },
                &o(),
            )
            .await,
    )
    .hits
}

async fn rebuild(r: &ProductivityRig) {
    must(
        r.client
            .call::<SearchRebuild>(
                SearchRebuildParams {
                    repo_id: Some(r.repo_id.clone()),
                },
                &o(),
            )
            .await,
    );
}

#[test]
#[ignore = "real-git"]
fn finds_branches_tags_files_and_repositories_and_follows_a_new_branch() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        rebuild(&r).await;
        let branch = Some(vec![SearchKind::Branch]);
        let ids = |hits: Vec<SearchHitDto>| hits.into_iter().map(|h| h.id).collect::<Vec<_>>();
        assert_eq!(
            ids(q(&r, "login", branch.clone()).await),
            ["refs/heads/feature/login"]
        );
        let tags: Vec<String> = q(&r, "v1", Some(vec![SearchKind::Tag]))
            .await
            .into_iter()
            .map(|h| h.label)
            .collect();
        assert_eq!(tags, ["v1.0"]);
        assert_eq!(
            ids(q(&r, "readme", Some(vec![SearchKind::File])).await),
            ["README.md"]
        );
        assert!(
            q(&r, "a.txt", None)
                .await
                .iter()
                .any(|h| h.kind == SearchKind::File && h.id == "a.txt")
        );
        let hit = &q(&r, "login", branch.clone()).await[0];
        assert!(!hit.ranges.is_empty());

        r.git(&["branch", "hotfix/urgent"]);
        // The fixture's file watcher is fake: tell the session what changed, as a watcher would.
        let session = r
            .stack
            .local
            .sessions
            .get(&RepoId::parse(&r.repo_id).unwrap())
            .unwrap();
        session
            .refresh
            .force_refresh(&[ChangeArea::Refs, ChangeArea::Head], RefreshCause::Manual)
            .await;
        rebuild(&r).await;
        let labels: Vec<String> = q(&r, "urgent", branch)
            .await
            .into_iter()
            .map(|h| h.label)
            .collect();
        assert_eq!(labels, ["hotfix/urgent"]);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn groups_the_authors_of_the_repository_by_e_mail_and_name_spelling() {
    each_transport(|env, kind, spawn| async move {
        let build = |b: RepoFixtureBuilder| {
            b.commit("one", commit(&[("a.txt", "1\n")], ADA))
                .commit(
                    "two",
                    commit(&[("a.txt", "2\n")], ("ada lovelace", "ADA@example.test")),
                )
                .commit("three", commit(&[("a.txt", "3\n")], BOB))
        };
        let r = open(&env, build, kind, 0, &spawn).await;
        let res = must(
            r.client
                .call::<AuthorsList>(
                    AuthorsListParams {
                        repo_id: r.repo_id.clone(),
                        refresh: Some(true),
                    },
                    &o(),
                )
                .await,
        );
        let mut commits: Vec<u64> = res.groups.iter().map(|g| g.commits).collect();
        commits.sort_unstable();
        assert_eq!(commits, [1, 2]);
        let merged = res.groups.iter().find(|g| g.commits == 2).unwrap();
        assert_eq!(merged.emails, ["ada@example.test"]);
        assert_eq!(merged.identities.len(), 2);
        // The patterns select exactly those commits through git's --author.
        let patterns: Vec<String> = merged
            .filter
            .iter()
            .map(|p| format!("--author={p}"))
            .collect();
        assert!(!patterns.is_empty());
        let mut args = vec!["log", "--format=%s"];
        args.extend(patterns.iter().map(String::as_str));
        let mut subjects: Vec<String> = r.git(&args).lines().map(str::to_owned).collect();
        subjects.sort();
        assert_eq!(subjects, ["one", "two"]);
        r.dispose().await;
    });
}

// --- working files ------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn saves_with_crlf_and_stages_in_one_undoable_step() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let read = must(
            r.client
                .call::<FilesRead>(read_params(&r, "a.txt"), &o())
                .await,
        );
        assert_eq!(read.eol, EolStyle::Lf);
        assert_eq!(read.encoding, TextEncodingName::Utf8);
        assert!(!read.binary && !read.symlink);
        assert_eq!(read.content, "one\nTWO\nthree\nfour\n");

        let mut p = write_params(&r, "a.txt", "one\nTWO\nthree\nfour\nfive ü 日本語\n");
        p.eol = WriteEol::Crlf;
        p.stage = Some(true);
        p.expected = Some(Some(read.version));
        let w = must(r.client.call::<FilesWrite>(p, &o()).await);
        assert!(!w.value.created && w.value.changed && w.value.staged);
        assert!(w.journal_entry_id.is_some());
        assert_eq!(
            std::fs::read_to_string(in_repo(&r, "a.txt")).unwrap(),
            "one\r\nTWO\r\nthree\r\nfour\r\nfive ü 日本語\r\n"
        );
        assert_eq!(r.git(&["status", "--porcelain"]), "M  a.txt");

        // One undo step reverts the content and the staging.
        assert!(r.stack.local.undo().await.is_ok());
        assert_eq!(
            std::fs::read_to_string(in_repo(&r, "a.txt")).unwrap(),
            "one\nTWO\nthree\nfour\n"
        );
        assert_eq!(r.git(&["status", "--porcelain"]), "");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn creates_a_file_in_a_new_directory_undo_removes_both() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let mut p = write_params(&r, "docs/deep/new.md", "# new\n");
        p.expected = Some(None);
        let w = must(r.client.call::<FilesWrite>(p, &o()).await);
        assert!(w.value.created);
        assert_eq!(w.value.created_dirs, ["docs", "docs/deep"]);
        assert_eq!(
            std::fs::read_to_string(in_repo(&r, "docs/deep/new.md")).unwrap(),
            "# new\n"
        );
        assert!(r.stack.local.undo().await.is_ok());
        assert!(std::fs::read(in_repo(&r, "docs/deep/new.md")).is_err());
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_a_stale_save_and_leaves_the_file_as_the_other_writer_left_it() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let read = must(
            r.client
                .call::<FilesRead>(read_params(&r, "README.md"), &o())
                .await,
        );
        std::fs::write(in_repo(&r, "README.md"), "changed elsewhere, longer\n").unwrap();
        let mut p = write_params(&r, "README.md", "mine\n");
        p.expected = Some(Some(read.version));
        assert_eq!(
            code_of(r.client.call::<FilesWrite>(p, &o()).await),
            ErrorCode::Stale
        );
        assert_eq!(
            std::fs::read_to_string(in_repo(&r, "README.md")).unwrap(),
            "changed elsewhere, longer\n"
        );
        // The editor learns the change without reading the file.
        let change = must(
            r.client
                .call::<FilesChangedSince>(changed_since(&r, "README.md", read.version), &o())
                .await,
        );
        assert_eq!(change.change, ExternalChange::Modified);
        std::fs::remove_file(in_repo(&r, "README.md")).unwrap();
        let change = must(
            r.client
                .call::<FilesChangedSince>(changed_since(&r, "README.md", read.version), &o())
                .await,
        );
        assert_eq!(change.change, ExternalChange::Deleted);
        let version = must(
            r.client
                .call::<FilesVersion>(
                    FilesVersionParams {
                        repo_id: r.repo_id.clone(),
                        path: "README.md".into(),
                    },
                    &o(),
                )
                .await,
        );
        assert!(version.version.is_none());
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn round_trips_utf16_with_a_bom_and_detects_it_on_read() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let mut p = write_params(&r, "u16.txt", "héllo 日本語\r\n");
        p.encoding = WritableEncoding::Utf16Le;
        p.eol = WriteEol::Keep;
        p.bom = Some(true);
        must(r.client.call::<FilesWrite>(p, &o()).await);
        let bytes = std::fs::read(in_repo(&r, "u16.txt")).unwrap();
        assert_eq!(&bytes[..2], [0xff, 0xfe]);
        let read = must(
            r.client
                .call::<FilesRead>(read_params(&r, "u16.txt"), &o())
                .await,
        );
        assert_eq!(read.encoding, TextEncodingName::Utf16Le);
        assert!(read.bom);
        assert_eq!(read.eol, EolStyle::Crlf);
        assert_eq!(read.content, "héllo 日本語\r\n");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_paths_that_escape_the_worktree_git_in_any_spelling_and_oversize_reads() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        for path in [
            "../outside.txt",
            "/etc/passwd",
            ".git/config",
            ".GIT/config",
            "sub/../../x",
        ] {
            let res = r
                .client
                .call::<FilesWrite>(write_params(&r, path, "x"), &o())
                .await;
            assert_eq!(code_of(res), ErrorCode::InvalidArgument, "{path}");
            let read = r
                .client
                .call::<FilesRead>(read_params(&r, path), &o())
                .await;
            assert_eq!(code_of(read), ErrorCode::InvalidArgument, "{path}");
        }
        assert_eq!(r.git(&["status", "--porcelain"]), "");
        let mut p = read_params(&r, "a.txt");
        p.max_bytes = Some(3);
        assert_eq!(
            code_of(r.client.call::<FilesRead>(p, &o()).await),
            ErrorCode::PreconditionFailed
        );
        r.dispose().await;
    });
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn never_writes_through_a_symbolic_link() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let target = r.scratch.join("target.txt");
        std::fs::write(&target, "original\n").unwrap();
        std::os::unix::fs::symlink(&target, in_repo(&r, "link.txt")).unwrap();
        let res = r
            .client
            .call::<FilesWrite>(write_params(&r, "link.txt", "pwned\n"), &o())
            .await;
        assert!(res.is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original\n");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_binary_file_is_flagged_and_not_decoded() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        std::fs::write(in_repo(&r, "bin.dat"), [0u8, 1, 2, 0, 255, 0, 0]).unwrap();
        let read = must(
            r.client
                .call::<FilesRead>(read_params(&r, "bin.dat"), &o())
                .await,
        );
        assert!(read.binary);
        assert_eq!(read.content, "");
        assert_eq!(read.encoding, TextEncodingName::Binary);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_failing_stage_restores_the_file_nothing_half_saved() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        // A held index lock makes `git add` fail after the file was written.
        let lock = in_repo(&r, ".git/index.lock");
        std::fs::write(&lock, "").unwrap();
        let mut p = write_params(&r, "a.txt", "changed\n");
        p.stage = Some(true);
        let res = r.client.call::<FilesWrite>(p, &o()).await;
        let _ = std::fs::remove_file(&lock);
        assert!(res.is_err());
        assert_eq!(
            std::fs::read_to_string(in_repo(&r, "a.txt")).unwrap(),
            "one\nTWO\nthree\nfour\n"
        );
        r.dispose().await;
    });
}

// --- workspaces ---------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn lists_wip_across_repositories_the_launchpad_shows_it_and_a_synced_folder_follows_the_disk() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 2, &spawn).await;
        let ws = create_workspace(&r, "All").await;
        add_repo(&r, &ws.id, r.stack.local.repo.path()).await;
        for other in &r.others {
            add_repo(&r, &ws.id, other.path()).await;
        }
        let wip = |workspace_id: &str| WipReposParams {
            workspace_id: workspace_id.to_owned(),
            include_clean: None,
            concurrency: None,
            repo_ids: None,
        };
        assert!(
            must(r.client.call::<WipRepos>(wip(&ws.id), &o()).await)
                .repos
                .is_empty()
        );

        std::fs::write(r.others[0].path().join("new.txt"), "untracked\n").unwrap();
        std::fs::write(r.others[1].path().join("o1.txt"), "edited\n").unwrap();
        git_in(&r.others[1], &["add", "o1.txt"], None);
        let report = must(r.client.call::<WipRepos>(wip(&ws.id), &o()).await);
        assert_eq!(report.examined, 3);
        let mut rows: Vec<(u64, u64, bool)> = report
            .repos
            .iter()
            .map(|x| (x.untracked, x.staged, x.dirty))
            .collect();
        rows.sort_unstable();
        assert_eq!(rows, [(0, 1, true), (1, 0, true)]);
        assert!(report.failures.is_empty());

        let lp = must(
            r.client
                .call::<LaunchpadItems>(
                    LaunchpadItemsParams {
                        workspace_id: ws.id.clone(),
                        kinds: Some(vec![LaunchpadKind::Wip]),
                        scope: None,
                        repo_ids: None,
                        text: None,
                        state: None,
                        drafts: None,
                        limit: None,
                        concurrency: None,
                        max_pages: None,
                        per_page: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(lp.items.len(), 2);
        assert!(
            lp.items
                .iter()
                .all(|i| matches!(i.detail, LaunchpadDetailDto::Wip(_)))
        );
        assert_eq!(lp.counts.wip, 2);

        // A synced folder: clones of the bare remotes under one parent.
        let parent = r.scratch.join("projects");
        std::fs::create_dir_all(&parent).unwrap();
        for (i, other) in r.others.iter().enumerate() {
            let bare = other.remotes()["origin"].to_string_lossy().into_owned();
            let dest = parent.join(format!("p{i}")).to_string_lossy().into_owned();
            git_in(other, &["clone", "-q", &bare, &dest], None);
        }
        let sync = must(
            r.client
                .call::<WorkspacesSyncFolder>(
                    WorkspacesSyncFolderParams {
                        path: parent.to_string_lossy().into_owned(),
                        max_depth: None,
                        max_repos: None,
                        include_hidden: None,
                        max_directories: None,
                    },
                    &o(),
                )
                .await,
        );
        assert!(sync.created);
        assert_eq!(sync.added, 2);
        assert!(!sync.truncated);
        std::fs::remove_dir_all(parent.join("p1")).unwrap();
        let again = must(
            r.client
                .call::<WorkspacesRefresh>(
                    WorkspacesRefreshParams {
                        id: sync.workspace.id.clone(),
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(again.removed, 1);
        let left: Vec<&str> = again
            .workspace
            .repos
            .iter()
            .map(|x| x.name.as_str())
            .collect();
        assert_eq!(left, ["p0"]);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn bulk_fetch_updates_remote_tracking_refs_with_a_missing_repository_as_a_skipped_item() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 2, &spawn).await;
        let ws = create_workspace(&r, "Fetch").await;
        for other in &r.others {
            add_repo(&r, &ws.id, other.path()).await;
        }
        // New work lands on the first remote from another clone.
        let first = &r.others[0];
        let bare = first.remotes()["origin"].to_string_lossy().into_owned();
        let elsewhere = r.scratch.join("elsewhere");
        git_in(
            first,
            &["clone", "-q", &bare, &elsewhere.to_string_lossy()],
            None,
        );
        std::fs::write(elsewhere.join("pushed.txt"), "new\n").unwrap();
        git_in(first, &["add", "pushed.txt"], Some(&elsewhere));
        git_in(first, &["commit", "-q", "-m", "pushed"], Some(&elsewhere));
        git_in(
            first,
            &["push", "-q", "origin", "HEAD:main"],
            Some(&elsewhere),
        );
        let tip = git_in(first, &["rev-parse", "HEAD"], Some(&elsewhere));

        // The second repository is gone from disk.
        std::fs::remove_dir_all(r.others[1].path()).unwrap();
        let res = must(
            r.client
                .call::<WorkspacesBulk>(
                    WorkspacesBulkParams {
                        action: BulkAction::Fetch,
                        workspace_id: ws.id.clone(),
                        repo_ids: None,
                        concurrency: None,
                        fetch: None,
                        pull: None,
                        record: None,
                        keep_open: None,
                    },
                    &o(),
                )
                .await,
        );
        let statuses: Vec<BulkItemStatus> = res.items.iter().map(|i| i.status).collect();
        assert_eq!(statuses, [BulkItemStatus::Ok, BulkItemStatus::Skipped]);
        assert_eq!(res.items[1].reason.as_deref(), Some("missing"));
        assert_eq!(
            (res.summary.ok, res.summary.skipped, res.summary.failed),
            (1, 1, 0)
        );
        assert_eq!(git_in(first, &["rev-parse", "origin/main"], None), tip);
        eventually(|| named::<WorkspacesBulkProgress>(&r.events).len() >= 2).await;
        r.dispose().await;
    });
}

// --- terminal over the wire ---------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn binary_frames_arrive_as_bytes_replay_and_input_work_through_the_transport() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        let t = must(
            r.client
                .call::<TerminalOpen>(
                    TerminalOpenParams {
                        repo_id: r.repo_id.clone(),
                        worktree: None,
                        cols: Some(100),
                        rows: Some(30),
                        env: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(t.info.worktree, r.path());
        let first = "héllo 日本語 🎉\r\n";
        r.pty.last().emit(first);
        r.pty.last().emit("\u{1b}[31mred\u{1b}[0m\r\n");
        eventually(|| named::<TerminalData>(&r.events).len() == 2).await;
        let frames = named::<TerminalData>(&r.events);
        assert_eq!(String::from_utf8(frames[0].data.clone()).unwrap(), first);
        assert_eq!(frames[1].offset, first.encode_utf16().count() as u64);

        let replay = must(
            r.client
                .call::<TerminalReplay>(TerminalReplayParams { id: t.id.clone() }, &o())
                .await,
        );
        assert_eq!(
            String::from_utf8(replay.data).unwrap(),
            "héllo 日本語 🎉\r\n\u{1b}[31mred\u{1b}[0m\r\n"
        );

        must(
            r.client
                .call::<TerminalWrite>(
                    TerminalWriteParams {
                        id: t.id.clone(),
                        data: TerminalInput::Bytes("echo 日本\r".as_bytes().to_vec()),
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(r.pty.last().written().concat(), "echo 日本\r");
        must(
            r.client
                .call::<TerminalClose>(TerminalCloseParams { id: t.id.clone() }, &o())
                .await,
        );
        eventually(|| !named::<TerminalClosed>(&r.events).is_empty()).await;
        r.dispose().await;
    });
}

// --- settings over the wire ---------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn stores_a_value_announces_it_and_applies_it_to_the_notification_policy() {
    each_transport(|env, kind, spawn| async move {
        let r = open(&env, history, kind, 0, &spawn).await;
        must(
            r.client
                .call::<SettingsSet>(
                    SettingsSetParams {
                        key: "ui.notificationPosition".into(),
                        value: Some(JsonValue::from(json!("top-left"))),
                        repo_id: None,
                    },
                    &o(),
                )
                .await,
        );
        eventually(|| !named::<SettingsChanged>(&r.events).is_empty()).await;
        must(
            r.client
                .call::<NotificationsNotify>(
                    NotificationsNotifyParams {
                        severity: NotificationSeverity::Success,
                        source: "test".into(),
                        title: None,
                        message: RequestMessage {
                            key: "a".into(),
                            fallback: "done".into(),
                            params: None,
                        },
                        dedupe_key: None,
                        data: None,
                    },
                    &o(),
                )
                .await,
        );
        eventually(|| {
            named::<NotificationDelivered>(&r.events)
                .first()
                .is_some_and(|e| e.position == NotificationPosition::TopLeft)
        })
        .await;
        assert!(names(&r.events).contains(&"notification.delivered".to_owned()));
        r.dispose().await;
    });
}

// --- file timestamps ----------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn detects_a_change_that_keeps_the_size_by_the_modification_time() {
    run(|spawn| async move {
        let env = IsolatedGitEnv::new();
        let r = open(&env, history, TransportKind::InProcess, 0, &spawn).await;
        let read = must(
            r.client
                .call::<FilesRead>(read_params(&r, "README.md"), &o())
                .await,
        );
        let file = in_repo(&r, "README.md");
        std::fs::write(&file, "README\n").unwrap(); // same size (7 bytes)
        let later = SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let change = must(
            r.client
                .call::<FilesChangedSince>(changed_since(&r, "README.md", read.version), &o())
                .await,
        );
        assert_eq!(change.change, ExternalChange::Modified);
        r.dispose().await;
    });
}
