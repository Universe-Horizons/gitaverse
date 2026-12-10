//! Repositories in a folder (F-195, Rust addition) against real git: the scan of a folder built
//! by `gitaverse_git_fixtures::workspace_folder` on the real file system, and the summaries
//! read through the production `RepositoryRegistry` and the real git engine.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests change the fixture folder with std::fs"
)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use futures_lite::future::zip;
use gitaverse_app_workspaces::{
    FolderRepo, FolderRepoKind, FolderRepoSummaries, FolderScan, FolderScanOptions, WipUpstream,
};
use gitaverse_domain::HeadKind;
use gitaverse_git_fixtures::{WorkspaceFolder, workspace_folder};
use gitaverse_kernel::{CallOptions, ErrorCode};
use support::{WorkspaceStack, block, ok, open};

fn o() -> CallOptions {
    CallOptions::default()
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn real(p: &str) -> PathBuf {
    std::fs::canonicalize(p).unwrap()
}

/// A stack and a fixture folder built in its scratch directory.
fn folder(s: &WorkspaceStack, name: &str) -> WorkspaceFolder {
    workspace_folder(s.fixture_env(), &s.scratch.join(name)).unwrap()
}

fn scan(s: &WorkspaceStack, f: &WorkspaceFolder, options: &FolderScanOptions) -> FolderScan {
    ok(block(s.services.folders.scan(
        &text(&f.root),
        options,
        &|_, _| {},
        &o(),
    )))
}

fn rels(r: &FolderScan) -> Vec<&str> {
    r.repos.iter().map(|x| x.rel.as_str()).collect()
}

fn kind<'a>(r: &'a FolderScan, rel: &str) -> &'a FolderRepoKind {
    &r.repos.iter().find(|x| x.rel == rel).unwrap().kind
}

fn summaries(s: &WorkspaceStack, paths: &[String]) -> FolderRepoSummaries {
    ok(block(s.services.folders.summaries(paths, None, &o())))
}

#[test]
fn the_default_scan_finds_the_expected_repositories_with_their_kinds() {
    let s = open(1);
    let f = folder(&s, "folder");
    let calls: Mutex<Vec<FolderRepo>> = Mutex::default();
    let r = ok(block(s.services.folders.scan(
        &text(&f.root),
        &FolderScanOptions::default(),
        &|found, _| calls.lock().unwrap().extend_from_slice(found),
        &o(),
    )));
    let mut expected = vec![
        "archive/site.git",
        "shop/api",
        "shop/api-hotfix",
        "shop/web",
        "tools/scripts",
    ];
    if cfg!(unix) {
        expected.insert(0, "tool-link");
        let link = &r.repos[0];
        assert!(link.via_symlink);
        assert_eq!(link.kind, FolderRepoKind::Repository);
        assert_eq!(link.path, text(&f.root.join("tool-link")));
    }
    assert_eq!(rels(&r), expected);
    assert_eq!(*kind(&r, "archive/site.git"), FolderRepoKind::Bare);
    assert_eq!(*kind(&r, "shop/api"), FolderRepoKind::Repository);
    let FolderRepoKind::LinkedWorktree { main: Some(main) } = kind(&r, "shop/api-hotfix") else {
        panic!(
            "not a linked worktree with its main: {:?}",
            kind(&r, "shop/api-hotfix")
        );
    };
    assert_eq!(real(main), real(&text(&f.shop_api)));
    assert!(r.depth_limited, "deep/a/b/c/d/e/far is 7 levels down");
    assert_eq!(r.cut, None);
    assert_eq!(r.unreadable, 0);
    assert_eq!(*calls.lock().unwrap(), r.repos);
    s.dispose();
}

#[test]
fn a_scan_with_hidden_folders_lists_the_bare_remote_and_the_real_tool_folder() {
    let s = open(1);
    let f = folder(&s, "folder");
    let r = scan(
        &s,
        &f,
        &FolderScanOptions {
            include_hidden: true,
            ..FolderScanOptions::default()
        },
    );
    assert_eq!(*kind(&r, ".remotes/web.git"), FolderRepoKind::Bare);
    assert_eq!(*kind(&r, ".linked/tool"), FolderRepoKind::Repository);
    assert!(!rels(&r).contains(&"tool-link"));
    assert!(!rels(&r).contains(&"node_modules/pkg"));
    // Deep enough: the far repository appears too.
    let deeper = scan(
        &s,
        &f,
        &FolderScanOptions {
            max_depth: 8,
            ..FolderScanOptions::default()
        },
    );
    assert!(rels(&deeper).contains(&"deep/a/b/c/d/e/far"));
    assert!(!deeper.depth_limited);
    s.dispose();
}

#[test]
fn summaries_give_branch_counts_upstream_and_last_commit_and_report_failures_per_path() {
    let s = open(1);
    let f = folder(&s, "folder");
    let gone = s.scratch.join("gone");
    std::fs::create_dir_all(&gone).unwrap();
    std::fs::remove_dir(&gone).unwrap();
    let paths: Vec<String> = vec![
        text(&f.shop_api),
        text(&f.archive_site),
        text(&f.shop_web),
        text(&gone),
        text(&f.tools_scripts),
        "relative/path".to_owned(),
        text(&f.api_hotfix),
    ];
    let r = summaries(&s, &paths);
    let got: Vec<&str> = r.repos.iter().map(|x| x.path.as_str()).collect();
    assert_eq!(
        got,
        [
            text(&f.shop_api),
            text(&f.shop_web),
            text(&f.tools_scripts),
            text(&f.api_hotfix)
        ]
    );

    let api = &r.repos[0];
    assert_eq!(api.head, HeadKind::Branch);
    assert_eq!(api.branch.as_deref(), Some("main"));
    assert_eq!(api.counts.changed, 3);
    assert_eq!(api.counts.staged, 1);
    assert_eq!(api.counts.unstaged, 1);
    assert_eq!(api.counts.untracked, 1);
    assert!(api.dirty);
    assert_eq!(api.upstream, None);
    let last = api.last_commit.as_ref().unwrap();
    assert_eq!(last.summary, "Add the orders endpoint");
    assert_eq!(last.author, "Fixture User");
    assert_eq!(last.oid.len(), 40);
    assert!(last.time > 1_700_000_000);

    let web = &r.repos[1];
    assert_eq!(web.branch.as_deref(), Some("feat/cart"));
    assert!(!web.dirty);
    assert_eq!(web.counts.changed, 0);
    assert_eq!(
        web.upstream,
        Some(WipUpstream {
            ahead: 2,
            behind: 0
        })
    );
    assert_eq!(web.last_commit.as_ref().unwrap().summary, "Cart totals");

    let scripts = &r.repos[2];
    assert_eq!(scripts.head, HeadKind::Detached);
    assert_eq!(scripts.branch, None);
    assert_eq!(scripts.counts.changed, 1);
    assert!(scripts.dirty);
    assert_eq!(
        scripts.last_commit.as_ref().unwrap().summary,
        "Deploy script"
    );

    let hotfix = &r.repos[3];
    assert_eq!(hotfix.branch.as_deref(), Some("hotfix/1.2"));
    assert_eq!(hotfix.last_commit.as_ref().unwrap().oid, last.oid);

    let failures: Vec<(&str, ErrorCode)> = r
        .failures
        .iter()
        .map(|x| (x.path.as_str(), x.error.code()))
        .collect();
    assert_eq!(failures.len(), 3, "{failures:?}");
    assert_eq!(failures[0].0, text(&f.archive_site));
    assert_eq!(failures[1], (text(&gone).as_str(), ErrorCode::NotFound));
    assert_eq!(failures[2], ("relative/path", ErrorCode::InvalidArgument));
    // Every session the call opened was closed again.
    assert!(s.registry.list().is_empty(), "{:?}", s.registry.list());
    s.dispose();
}

#[test]
fn a_second_folder_built_elsewhere_has_the_same_commit_ids() {
    let s = open(1);
    let one = folder(&s, "one");
    let two = folder(&s, "two");
    let ids = |f: &WorkspaceFolder| {
        let paths = vec![text(&f.shop_api), text(&f.shop_web), text(&f.tools_scripts)];
        summaries(&s, &paths)
            .repos
            .into_iter()
            .map(|x| x.last_commit.unwrap())
            .collect::<Vec<_>>()
    };
    let (a, b) = (ids(&one), ids(&two));
    assert_eq!(a.len(), 3);
    assert_eq!(a, b);
    s.dispose();
}

#[test]
fn two_summaries_calls_at_the_same_time_both_answer() {
    let s = open(1);
    let f = folder(&s, "folder");
    let first = vec![text(&f.shop_api), text(&f.shop_web)];
    let second = vec![text(&f.shop_web), text(&f.tools_scripts), text(&f.shop_api)];
    let (one, two) = block(zip(
        s.services.folders.summaries(&first, Some(1), &o()),
        s.services.folders.summaries(&second, Some(2), &o()),
    ));
    let (one, two) = (ok(one), ok(two));
    assert_eq!(one.repos.len(), 2);
    assert_eq!(two.repos.len(), 3);
    assert!(one.failures.is_empty() && two.failures.is_empty());
    assert_eq!(one.repos[0], two.repos[2]);
    assert!(s.registry.list().is_empty());
    // A cancelled call answers Cancelled.
    let cancelled = CallOptions::default();
    cancelled.cancel.cancel();
    let answer = block(s.services.folders.summaries(&first, None, &cancelled));
    assert_eq!(answer.unwrap_err().code(), ErrorCode::Cancelled);
    s.dispose();
}
