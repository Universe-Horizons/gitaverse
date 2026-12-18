//! Unit tests of the folder scan and the summaries (Rust addition, F-195) over the in-memory
//! file system and fake sessions.

use std::sync::Mutex;

use gitaverse_domain::{RefName, StatusCode, UpstreamStatus};
use gitaverse_kernel::BoxFuture;
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};
use proptest::prelude::*;

use super::*;
use crate::test_support::{
    FakeSessions, TestFs, cancelled, code, entry, o, run, seed_repos, sessions_of, status,
};

/// Progress calls: (found, directories).
type Calls = Mutex<Vec<(Vec<FolderRepo>, u32)>>;

fn scan_with(
    fs: &dyn FileSystemPort,
    root: &str,
    options: &FolderScanOptions,
    calls: &Calls,
) -> Result<FolderScan> {
    let record = |found: &[FolderRepo], dirs: u32| {
        calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((found.to_vec(), dirs));
    };
    run(scan_folder(fs, root, options, &record, &o()))
}

fn scan(fs: &dyn FileSystemPort, root: &str, options: &FolderScanOptions) -> Result<FolderScan> {
    scan_with(fs, root, options, &Mutex::default())
}

fn scan_default(fs: &dyn FileSystemPort, root: &str) -> FolderScan {
    scan(fs, root, &FolderScanOptions::default()).unwrap()
}

fn rels(r: &FolderScan) -> Vec<&str> {
    r.repos.iter().map(|x| x.rel.as_str()).collect()
}

fn with(f: impl FnOnce(&mut FolderScanOptions)) -> FolderScanOptions {
    let mut options = FolderScanOptions::default();
    f(&mut options);
    options
}

fn bare(fs: &InMemoryFileSystem, path: &str) {
    fs.seed([
        (format!("{path}/HEAD"), "ref: refs/heads/main\n"),
        (format!("{path}/objects/x"), ""),
        (format!("{path}/refs/x"), ""),
    ]);
}

mod scan_folder {
    use super::*;

    #[test]
    fn finds_repositories_at_several_depths_breadth_first_in_name_order() {
        let fs = InMemoryFileSystem::new();
        seed_repos(
            &fs,
            &[
                "/w/b",
                "/w/a",
                "/w/g/h/deep",
                "/w/g/c",
                "/w/Z",
                "/w/g/h/i/j",
            ],
        );
        fs.seed_dir("/w/empty");
        let r = scan_default(&fs, "/w");
        assert_eq!(
            rels(&r),
            ["Z", "a", "b", "g/c", "g/h/deep", "g/h/i/j"],
            "uppercase sorts first (UTF-16 order)"
        );
        let deep = &r.repos[4];
        assert_eq!(deep.path, "/w/g/h/deep");
        assert_eq!(deep.depth, 3);
        assert_eq!(deep.kind, FolderRepoKind::Repository);
        assert!(!deep.via_symlink);
        assert_eq!(r.root, "/w");
        assert_eq!(r.cut, None);
        assert!(!r.depth_limited);
        assert_eq!(r.unreadable, 0);
        // The root, a, b, g, Z, empty, g/c, g/h, g/h/deep, g/h/i, g/h/i/j.
        assert_eq!(r.directories, 11);
    }

    #[test]
    fn never_lists_the_root_and_normalises_it() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/solo", "/solo/inner"]);
        let r = scan_default(&fs, "/solo/./");
        assert_eq!(r.root, "/solo");
        assert_eq!(rels(&r), ["inner"]);
    }

    #[test]
    fn never_searches_below_a_repository() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/a", "/w/a/sub", "/w/a/x/y/nested"]);
        bare(&fs, "/w/a/vendor.git");
        let r = scan_default(&fs, "/w");
        assert_eq!(rels(&r), ["a"]);
        assert_eq!(r.directories, 2);
    }

    #[test]
    fn classifies_git_files_as_linked_worktrees_or_submodules() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/main"]);
        fs.seed([
            ("/w/wt/.git", "gitdir: /w/main/.git/worktrees/wt\n"),
            ("/w/rel/.git", "gitdir: ../main/.git/worktrees/rel\n"),
            ("/w/barewt/.git", "gitdir: /w/site.git/worktrees/b\n"),
            ("/w/sub/.git", "gitdir: ../main/.git/modules/sub\n"),
            ("/w/odd/.git", "not a gitdir line\n"),
            ("/w/plain/.git", "gitdir: /elsewhere/repo.git\n"),
        ]);
        fs.seed([(
            "/w/big/.git",
            "gitdir: /w/main/.git/worktrees/big\n".repeat(200),
        )]);
        let r = scan_default(&fs, "/w");
        let kind = |rel: &str| {
            r.repos
                .iter()
                .find(|x| x.rel == rel)
                .map(|x| x.kind.clone())
                .unwrap()
        };
        let main = Some("/w/main".to_owned());
        assert_eq!(
            kind("wt"),
            FolderRepoKind::LinkedWorktree { main: main.clone() }
        );
        assert_eq!(kind("rel"), FolderRepoKind::LinkedWorktree { main });
        // The main repository is bare: no working tree to name.
        assert_eq!(
            kind("barewt"),
            FolderRepoKind::LinkedWorktree { main: None }
        );
        assert_eq!(kind("sub"), FolderRepoKind::Submodule);
        assert_eq!(kind("odd"), FolderRepoKind::Repository);
        assert_eq!(kind("plain"), FolderRepoKind::Repository);
        // More than 4 KiB: not read.
        assert_eq!(kind("big"), FolderRepoKind::Repository);
        assert_eq!(kind("main"), FolderRepoKind::Repository);
    }

    #[test]
    fn names_a_main_repository_inside_the_folder_as_the_scan_spells_it() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/main"]);
        // git names the main repository by another spelling of the same folder.
        fs.symlink("/alias", "/w");
        fs.seed([("/w/wt/.git", "gitdir: /alias/main/.git/worktrees/wt\n")]);
        let calls = Calls::default();
        let r = scan_with(&fs, "/w", &FolderScanOptions::default(), &calls).unwrap();
        let wt = r.repos.iter().find(|x| x.rel == "wt").unwrap();
        let spelled = FolderRepoKind::LinkedWorktree {
            main: Some("/w/main".to_owned()),
        };
        assert_eq!(wt.kind, spelled);
        // The progress rows carry it too.
        let passed: Vec<FolderRepo> = calls
            .into_inner()
            .unwrap()
            .into_iter()
            .flat_map(|(f, _)| f)
            .collect();
        assert_eq!(passed, r.repos);
        // Scanned through the link, the rows and the main repository use the link's spelling.
        let r = scan_default(&fs, "/alias");
        let wt = r.repos.iter().find(|x| x.rel == "wt").unwrap();
        assert_eq!(wt.path, "/alias/wt");
        assert_eq!(
            wt.kind,
            FolderRepoKind::LinkedWorktree {
                main: Some("/alias/main".to_owned())
            }
        );
    }

    #[test]
    fn lists_a_bare_repository_and_ignores_names_that_only_look_bare() {
        let fs = InMemoryFileSystem::new();
        bare(&fs, "/w/site.git");
        fs.seed_dir("/w/odd/HEAD");
        fs.seed_dir("/w/odd/objects");
        fs.seed_dir("/w/odd/refs");
        let r = scan_default(&fs, "/w");
        assert_eq!(rels(&r), ["site.git"]);
        assert_eq!(r.repos[0].kind, FolderRepoKind::Bare);
    }

    #[test]
    fn lists_a_link_to_a_repository_the_scan_does_not_otherwise_reach_once() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/outside/tool", "/w/a"]);
        fs.seed([(
            "/outside/wt/.git",
            "gitdir: /outside/tool/.git/worktrees/wt\n",
        )]);
        fs.symlink("/w/tool-link", "/outside/tool");
        fs.symlink("/w/wt-link", "/outside/wt");
        fs.symlink("/w/loop", "/w");
        fs.symlink("/w/plain-link", "/outside");
        let r = scan_default(&fs, "/w");
        assert_eq!(rels(&r), ["tool-link", "wt-link", "a"]);
        let link = &r.repos[0];
        assert!(link.via_symlink);
        assert_eq!(link.path, "/w/tool-link");
        assert_eq!(link.depth, 1);
        assert_eq!(
            r.repos[1].kind,
            FolderRepoKind::LinkedWorktree {
                main: Some("/outside/tool".to_owned())
            }
        );
    }

    #[test]
    fn a_link_and_the_real_folder_give_the_real_folder_even_when_the_link_comes_first() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/z/real"]);
        // Found while the root is read, before `z/real` (level 2).
        fs.symlink("/w/a-link", "/w/z/real");
        let calls = Calls::default();
        let r = scan_with(&fs, "/w", &FolderScanOptions::default(), &calls).unwrap();
        assert_eq!(rels(&r), ["z/real"]);
        assert!(!r.repos[0].via_symlink);
        // Progress had already passed the link: the result is the authority.
        let passed: Vec<String> = calls
            .into_inner()
            .unwrap()
            .into_iter()
            .flat_map(|(f, _)| f.into_iter().map(|r| r.rel))
            .collect();
        assert_eq!(passed, ["a-link", "z/real"]);
        // The real folder first, the link after it.
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/a/real"]);
        fs.symlink("/w/a/z-link", "/w/a/real");
        fs.symlink("/w/b-link", "/w/a/real");
        let r = scan_default(&fs, "/w");
        assert_eq!(rels(&r), ["a/real"]);
    }

    #[test]
    fn two_links_to_one_place_give_the_first() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/elsewhere/r"]);
        fs.symlink("/w/b-link", "/elsewhere/r");
        fs.symlink("/w/a-link", "/elsewhere/r");
        fs.symlink("/w/c/c-link", "/elsewhere/r");
        let r = scan_default(&fs, "/w");
        assert_eq!(rels(&r), ["a-link"]);
    }

    #[test]
    fn skips_generated_folders_packages_and_hidden_directories() {
        let skipped = [
            "node_modules",
            "target",
            "__pycache__",
            "site-packages",
            "venv",
            "Pods",
            "DerivedData",
            "bower_components",
            "Some.app",
            "Kit.framework",
            "Res.bundle",
            "Photos Library.photoslibrary",
            ".hidden",
        ];
        let fs = InMemoryFileSystem::new();
        for name in skipped {
            seed_repos(&fs, &[&format!("/w/{name}/repo")]);
        }
        // `.git` of the root is never searched either.
        seed_repos(&fs, &["/w/.git/modules/x"]);
        fs.symlink("/w/node_modules-link", "/w/node_modules/repo");
        fs.symlink("/w/.hidden-link", "/w/.hidden/repo");
        seed_repos(&fs, &["/w/kept/repo", "/w/apps/repo"]);
        let r = scan_default(&fs, "/w");
        assert_eq!(rels(&r), ["node_modules-link", "apps/repo", "kept/repo"]);
        // With hidden folders searched, `.hidden/repo` is reached for real and replaces the
        // link to it that the root's read listed first.
        let hidden = scan(&fs, "/w", &with(|o| o.include_hidden = true)).unwrap();
        assert_eq!(
            rels(&hidden),
            [
                "node_modules-link",
                ".hidden/repo",
                "apps/repo",
                "kept/repo"
            ]
        );
    }

    #[test]
    fn skips_library_only_directly_under_home() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/u/me/Library/r", "/u/me/code/Library/r"]);
        let home = |h: &str| with(|o| o.home = Some(h.to_owned()));
        assert_eq!(
            rels(&scan(&fs, "/u", &home("/u/me/")).unwrap()),
            ["me/code/Library/r"]
        );
        assert_eq!(
            rels(&scan(&fs, "/u", &FolderScanOptions::default()).unwrap()),
            ["me/Library/r", "me/code/Library/r"]
        );
    }

    #[test]
    fn stops_at_max_depth_and_says_so() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/a/b/r2", "/w/a/b/c/r3"]);
        let shallow = scan(&fs, "/w", &with(|o| o.max_depth = 2)).unwrap();
        assert_eq!(rels(&shallow), Vec::<&str>::new());
        assert!(shallow.depth_limited);
        let exact = scan(&fs, "/w", &with(|o| o.max_depth = 3)).unwrap();
        assert_eq!(rels(&exact), ["a/b/r2"]);
        assert!(exact.depth_limited);
        let deep = scan(&fs, "/w", &with(|o| o.max_depth = 4)).unwrap();
        assert_eq!(rels(&deep), ["a/b/r2", "a/b/c/r3"]);
        assert!(!deep.depth_limited);
        // Only the root is read at depth 0, and its links are one level deeper: not listed.
        fs.symlink("/w/link", "/w/a/b/r2");
        let root_only = scan(&fs, "/w", &with(|o| o.max_depth = 0)).unwrap();
        assert_eq!(rels(&root_only), Vec::<&str>::new());
        assert!(root_only.depth_limited);
        assert_eq!(root_only.directories, 1);
    }

    #[test]
    fn a_link_below_the_depth_limit_is_not_listed_and_a_deeper_scan_lists_it() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/outside/tool"]);
        fs.symlink("/w/a/l", "/outside/tool");
        // `a` is at the limit: its link would be at depth 2, deeper than any folder listed.
        let calls = Calls::default();
        let limited = scan_with(&fs, "/w", &with(|o| o.max_depth = 1), &calls).unwrap();
        assert_eq!(rels(&limited), Vec::<&str>::new());
        assert!(limited.depth_limited);
        assert!(
            calls
                .into_inner()
                .unwrap()
                .iter()
                .all(|(f, _)| f.is_empty())
        );
        let deeper = scan(&fs, "/w", &with(|o| o.max_depth = 2)).unwrap();
        assert_eq!(rels(&deeper), ["a/l"]);
        assert_eq!(deeper.repos[0].depth, 2);
        assert!(deeper.repos[0].via_symlink);
        assert!(!deeper.depth_limited);
    }

    #[test]
    fn a_link_in_the_root_at_depth_zero_is_not_listed_and_says_a_deeper_scan_would() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/outside/tool"]);
        fs.symlink("/w/tool-link", "/outside/tool");
        // A link to a folder that is no repository says nothing.
        fs.seed_dir("/outside/plain");
        fs.symlink("/w/plain-link", "/outside/plain");
        let r = scan(&fs, "/w", &with(|o| o.max_depth = 0)).unwrap();
        assert_eq!(rels(&r), Vec::<&str>::new());
        assert!(r.depth_limited);
        assert_eq!(r.directories, 1);
        let fs = InMemoryFileSystem::new();
        fs.seed_dir("/outside/plain");
        fs.symlink("/w/plain-link", "/outside/plain");
        let r = scan(&fs, "/w", &with(|o| o.max_depth = 0)).unwrap();
        assert!(!r.depth_limited);
    }

    #[test]
    fn cuts_at_max_repos_and_at_max_directories() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/a", "/w/b", "/w/c"]);
        let two = scan(&fs, "/w", &with(|o| o.max_repos = 2)).unwrap();
        assert_eq!(rels(&two), ["a", "b"]);
        assert_eq!(two.cut, Some(ScanCut::Repos));
        let three = scan(&fs, "/w", &with(|o| o.max_repos = 3)).unwrap();
        assert_eq!(three.cut, None);
        // The root plus `a` are read, then the budget is spent.
        let dirs = scan(&fs, "/w", &with(|o| o.max_directories = 2)).unwrap();
        assert_eq!(rels(&dirs), ["a"]);
        assert_eq!(dirs.cut, Some(ScanCut::Directories));
        assert_eq!(dirs.directories, 2);
        let all = scan(&fs, "/w", &with(|o| o.max_directories = 4)).unwrap();
        assert_eq!(all.cut, None);
    }

    #[test]
    fn counts_an_unreadable_sub_directory_and_searches_its_siblings() {
        let inner = InMemoryFileSystem::new();
        seed_repos(&inner, &["/w/a/r", "/w/b/r", "/w/c/r"]);
        let fs = TestFs::failing(inner, "/w/b");
        let r = scan_default(&fs, "/w");
        assert_eq!(rels(&r), ["a/r", "c/r"]);
        assert_eq!(r.unreadable, 1);
    }

    #[test]
    fn an_unreadable_root_is_the_error() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/a"]);
        fs.fail_next(FileSystemOp::ReadDir, ErrorCode::Io);
        assert_eq!(
            code(scan(&fs, "/w", &FolderScanOptions::default())),
            ErrorCode::Io
        );
    }

    #[test]
    fn refuses_a_missing_relative_or_file_root_and_bad_limits() {
        let fs = InMemoryFileSystem::new();
        fs.seed([("/w/file", "x")]);
        let d = FolderScanOptions::default();
        assert_eq!(code(scan(&fs, "/nope", &d)), ErrorCode::NotFound);
        assert_eq!(code(scan(&fs, "w", &d)), ErrorCode::InvalidArgument);
        assert_eq!(code(scan(&fs, "", &d)), ErrorCode::InvalidArgument);
        assert_eq!(code(scan(&fs, "/w/file", &d)), ErrorCode::InvalidArgument);
        for bad in [
            with(|o| o.max_depth = 33),
            with(|o| o.max_repos = 0),
            with(|o| o.max_repos = 10_001),
            with(|o| o.max_directories = 0),
            with(|o| o.max_directories = 200_001),
        ] {
            assert_eq!(code(scan(&fs, "/w", &bad)), ErrorCode::InvalidArgument);
        }
        for good in [
            with(|o| o.max_depth = 32),
            with(|o| o.max_depth = 0),
            with(|o| o.max_repos = 10_000),
            with(|o| o.max_directories = 200_000),
        ] {
            assert!(scan(&fs, "/w", &good).is_ok());
        }
    }

    #[test]
    fn a_cancelled_call_is_cancelled() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/a"]);
        let r = run(scan_folder(
            &fs,
            "/w",
            &FolderScanOptions::default(),
            &|_, _| {},
            &cancelled(),
        ));
        assert_eq!(code(r), ErrorCode::Cancelled);
    }

    #[test]
    fn progress_passes_every_repository_once_in_order() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/w/a", "/w/b/x", "/w/b/y", "/w/c/d/e"]);
        bare(&fs, "/w/site.git");
        fs.symlink("/w/link", "/elsewhere");
        seed_repos(&fs, &["/elsewhere"]);
        let calls = Calls::default();
        let r = scan_with(&fs, "/w", &FolderScanOptions::default(), &calls).unwrap();
        let calls = calls.into_inner().unwrap();
        let passed: Vec<FolderRepo> = calls.iter().flat_map(|(f, _)| f.clone()).collect();
        assert_eq!(passed, r.repos);
        // One call per directory that yields repositories, none empty in a small tree.
        assert!(calls.iter().all(|(f, _)| !f.is_empty()));
        // The root's read yields the link; `a` and `site.git` yield one each; `b/x`, `b/y`
        // and `c/d/e` one each.
        assert_eq!(calls.len(), 6);
        let dirs: Vec<u32> = calls.iter().map(|(_, d)| *d).collect();
        assert!(dirs.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(calls[0].1, 1);
    }

    #[test]
    fn progress_reports_every_250_directories_of_a_tree_without_repositories() {
        let fs = InMemoryFileSystem::new();
        for i in 0..600 {
            fs.seed_dir(&format!("/w/d{i:03}"));
        }
        let calls = Calls::default();
        let r = scan_with(&fs, "/w", &FolderScanOptions::default(), &calls).unwrap();
        assert!(r.repos.is_empty());
        assert_eq!(r.directories, 601);
        let calls = calls.into_inner().unwrap();
        assert_eq!(
            calls.iter().map(|(f, d)| (f.len(), *d)).collect::<Vec<_>>(),
            [(0, 250), (0, 500)]
        );
    }

    #[test]
    fn serialises_with_the_kind_inline() {
        let repo = FolderRepo {
            path: "/w/wt".to_owned(),
            rel: "wt".to_owned(),
            kind: FolderRepoKind::LinkedWorktree {
                main: Some("/w/main".to_owned()),
            },
            via_symlink: false,
            depth: 1,
        };
        let json = serde_json::to_value(&repo).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "path": "/w/wt", "rel": "wt", "kind": "linkedWorktree", "main": "/w/main",
                "viaSymlink": false, "depth": 1
            })
        );
        assert_eq!(serde_json::from_value::<FolderRepo>(json).unwrap(), repo);
        assert_eq!(
            serde_json::to_value(ScanCut::Directories).unwrap(),
            "directories"
        );
    }

    fn random_tree() -> impl Strategy<Value = Vec<(String, u8)>> {
        // Paths of up to three levels over a small alphabet; the byte picks repository, bare,
        // plain folder or link.
        prop::collection::vec(
            (
                prop::collection::vec(prop::sample::select(vec!["a", "B", "c", ".d", "e1"]), 1..=3),
                0_u8..4,
            ),
            1..=12,
        )
        .prop_map(|v| {
            v.into_iter()
                .map(|(segs, k)| (format!("/w/{}", segs.join("/")), k))
                .collect()
        })
    }

    fn seed_tree(tree: &[(String, u8)]) -> InMemoryFileSystem {
        let fs = InMemoryFileSystem::new();
        fs.seed_dir("/w");
        for (path, k) in tree {
            match k {
                0 => fs.seed([(format!("{path}/.git/HEAD"), "x")]),
                1 => bare(&fs, path),
                2 => fs.seed_dir(path),
                _ => {}
            }
        }
        // Links last, deepest first, and only where nothing else lives (so no link has a link
        // above it).
        let mut links: Vec<&String> = tree
            .iter()
            .filter(|(_, k)| *k == 3)
            .map(|(p, _)| p)
            .collect();
        links.sort_by_key(|p| std::cmp::Reverse(p.matches('/').count()));
        for path in links {
            let below = format!("{path}/");
            let taken = tree
                .iter()
                .any(|(p, k)| *k != 3 && (p == path || p.starts_with(&below)));
            if !taken && matches!(run(fs.stat(Path::new(path), &o())), Ok(None)) {
                fs.symlink(path, "/w/a");
            }
        }
        fs
    }

    proptest! {
        #[test]
        fn the_result_does_not_depend_on_the_order_of_listings(
            tree in random_tree(),
            seed in any::<u64>(),
            hidden in any::<bool>(),
        ) {
            let options = with(|o| o.include_hidden = hidden);
            let plain = scan(&seed_tree(&tree), "/w", &options);
            let shuffled = scan(&TestFs::shuffled(seed_tree(&tree), seed), "/w", &options);
            prop_assert_eq!(plain.ok(), shuffled.ok());
        }
    }
}

mod summaries {
    use super::*;

    struct FakeStatus;

    impl StatusReader for FakeStatus {
        fn get<'a>(
            &'a self,
            session: &'a Arc<RepositorySession>,
            _o: &'a CallOptions,
        ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
            use StatusCode::{Modified, Unmodified, Untracked};
            let r = match session.id.as_str() {
                "s:/r/boom" => Err(AppError::new(
                    ErrorCode::Io,
                    gitaverse_kernel::Message::new("k", "boom"),
                )),
                "s:/r/dirty" => {
                    let mut s = status(vec![
                        entry("a", Modified, Unmodified, None),
                        entry("n", Untracked, Untracked, None),
                    ]);
                    s.upstream = Some(UpstreamStatus {
                        ref_name: RefName::parse("refs/remotes/origin/main").unwrap(),
                        ahead: 2,
                        behind: 0,
                    });
                    Ok(s)
                }
                "s:/r/detached" => {
                    let mut s = status(Vec::new());
                    s.head.kind = HeadKind::Detached;
                    s.head.ref_name = None;
                    Ok(s)
                }
                _ => Ok(status(Vec::new())),
            };
            Box::pin(std::future::ready(r))
        }
    }

    fn make() -> (FolderReposService, Arc<FakeSessions>) {
        let fs = Arc::new(InMemoryFileSystem::new());
        seed_repos(
            &fs,
            &["/r/dirty", "/r/clean", "/r/detached", "/r/bare", "/r/boom"],
        );
        let sessions = FakeSessions::new();
        sessions.set_bare("/r/bare");
        let service = FolderReposService::new(FolderReposDeps {
            fs: fs as Arc<dyn FileSystemPort>,
            sessions: sessions_of(&sessions),
            status: Arc::new(FakeStatus),
            home: None,
            concurrency: None,
        });
        (service, sessions)
    }

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn maps_status_per_path_and_reports_failures_per_path_in_order() {
        let (service, sessions) = make();
        let asked = paths(&[
            "/r/dirty",
            "relative/x",
            "/r/clean",
            "/r/gone",
            "/r/bare",
            "/r/detached",
            "/r/boom",
        ]);
        let r = run(service.summaries(&asked, Some(2), &o())).unwrap();
        let got: Vec<&str> = r.repos.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(got, ["/r/dirty", "/r/clean", "/r/detached"]);
        let dirty = &r.repos[0];
        assert_eq!(dirty.branch.as_deref(), Some("main"));
        assert_eq!(dirty.head, HeadKind::Branch);
        assert_eq!(dirty.counts.changed, 2);
        assert_eq!(dirty.counts.untracked, 1);
        assert!(dirty.dirty);
        assert_eq!(
            dirty.upstream,
            Some(WipUpstream {
                ahead: 2,
                behind: 0
            })
        );
        assert_eq!(dirty.operation, WipOperation::None);
        // The fake status names no HEAD commit.
        assert_eq!(dirty.last_commit, None);
        assert!(!r.repos[1].dirty);
        assert_eq!(r.repos[2].head, HeadKind::Detached);
        assert_eq!(r.repos[2].branch, None);
        let failures: Vec<(&str, ErrorCode)> = r
            .failures
            .iter()
            .map(|f| (f.path.as_str(), f.error.code()))
            .collect();
        assert_eq!(
            failures,
            [
                ("relative/x", ErrorCode::InvalidArgument),
                ("/r/gone", ErrorCode::NotFound),
                ("/r/bare", ErrorCode::Unsupported),
                ("/r/boom", ErrorCode::Io),
            ]
        );
        // Every session the call opened was closed again.
        assert_eq!(sessions.open_count(), 0);
    }

    #[test]
    fn a_cancelled_call_is_cancelled() {
        let (service, _) = make();
        assert_eq!(
            code(run(service.summaries(
                &paths(&["/r/clean"]),
                None,
                &cancelled()
            ))),
            ErrorCode::Cancelled
        );
    }

    #[test]
    fn the_service_scan_uses_its_home() {
        let fs = Arc::new(InMemoryFileSystem::new());
        seed_repos(&fs, &["/u/me/Library/r", "/u/me/code/r"]);
        let service = FolderReposService::new(FolderReposDeps {
            fs: fs as Arc<dyn FileSystemPort>,
            sessions: sessions_of(&FakeSessions::new()),
            status: Arc::new(FakeStatus),
            home: Some("/u/me".to_owned()),
            concurrency: None,
        });
        let r = run(service.scan("/u", &FolderScanOptions::default(), &|_, _| {}, &o())).unwrap();
        assert_eq!(rels(&r), ["me/code/r"]);
        // An explicit home wins.
        let r = run(service.scan(
            "/u",
            &with(|o| o.home = Some("/elsewhere".to_owned())),
            &|_, _| {},
            &o(),
        ))
        .unwrap();
        assert_eq!(rels(&r), ["me/Library/r", "me/code/r"]);
    }
}
