//! Port of `workspaces/repo-scan.test.ts`.

use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};

use super::*;
use crate::test_support::{cancelled, code, o, run, seed_repos};

fn detect(fs: &InMemoryFileSystem, p: &str) -> Result<Option<RepoKind>> {
    run(detect_repository(fs, p, &o()))
}

fn scan(fs: &InMemoryFileSystem, root: &str, opts: ScanOptions) -> Result<ScanResult> {
    run(scan_for_repositories(fs, root, &opts, &o()))
}

fn paths(r: &ScanResult) -> Vec<&str> {
    r.repos.iter().map(|x| x.path.as_str()).collect()
}

mod detect_repository {
    use super::*;

    #[test]
    fn detects_work_trees_dir_or_file_git_bare_repos_and_plain_folders() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/r/a"]);
        fs.seed([
            ("/r/b/.git", "gitdir: /x\n"),
            ("/r/bare/HEAD", "ref\n"),
            ("/r/bare/objects/x", ""),
            ("/r/bare/refs/x", ""),
            ("/r/plain/f", ""),
            ("/r/file", "x"),
        ]);
        assert_eq!(detect(&fs, "/r/a").unwrap(), Some(RepoKind::Worktree));
        assert_eq!(detect(&fs, "/r/b").unwrap(), Some(RepoKind::Worktree));
        assert_eq!(detect(&fs, "/r/bare").unwrap(), Some(RepoKind::Bare));
        assert_eq!(detect(&fs, "/r/plain").unwrap(), None);
        assert_eq!(detect(&fs, "/r/file").unwrap(), None);
        assert_eq!(detect(&fs, "/r/none").unwrap(), None);
    }

    #[test]
    fn propagates_file_system_errors() {
        let fs = InMemoryFileSystem::new();
        fs.seed_dir("/r");
        fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
        assert_eq!(code(detect(&fs, "/r")), ErrorCode::Io);
    }
}

mod find_repository_root {
    use super::*;

    #[test]
    fn walks_up_from_a_sub_folder() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/r/a"]);
        fs.seed_dir("/r/a/packages/x");
        let found = run(find_repository_root(&fs, "/r/a/packages/x", &o())).unwrap();
        assert_eq!(found.path, "/r/a");
        let found = run(find_repository_root(&fs, "/r/a", &o())).unwrap();
        assert_eq!(found.path, "/r/a");
    }

    #[test]
    fn reports_missing_folders_and_non_repositories() {
        let fs = InMemoryFileSystem::new();
        fs.seed_dir("/r/p");
        assert_eq!(
            code(run(find_repository_root(&fs, "/r/gone", &o()))),
            ErrorCode::NotFound
        );
        assert_eq!(
            code(run(find_repository_root(&fs, "/r/p", &o()))),
            ErrorCode::NotARepository
        );
    }
}

mod scan_for_repositories {
    use super::*;

    fn tree() -> InMemoryFileSystem {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/root/b", "/root/a", "/root/g/h/deep", "/root/g/c"]);
        fs.seed([
            ("/root/b/sub/.git/HEAD", ""),
            ("/root/node_modules/x/.git/HEAD", ""),
            ("/root/.hidden/r/.git/HEAD", ""),
        ]);
        fs.seed([
            ("/root/bare.git/HEAD", "r"),
            ("/root/bare.git/objects/o", ""),
            ("/root/bare.git/refs/r", ""),
        ]);
        fs.seed_dir("/root/empty");
        fs
    }

    #[test]
    fn finds_repositories_breadth_first_in_name_order_not_descending_into_repos() {
        let r = scan(&tree(), "/root", ScanOptions::default()).unwrap();
        assert_eq!(
            paths(&r),
            [
                "/root/a",
                "/root/b",
                "/root/bare.git",
                "/root/g/c",
                "/root/g/h/deep"
            ]
        );
        let bare = r.repos.iter().find(|x| x.path == "/root/bare.git").unwrap();
        assert_eq!(bare.kind, RepoKind::Bare);
        assert!(!r.truncated);
    }

    #[test]
    fn honours_depth_hidden_and_the_repository_limit() {
        let shallow = scan(
            &tree(),
            "/root",
            ScanOptions {
                max_depth: Some(1),
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert_eq!(paths(&shallow), ["/root/a", "/root/b", "/root/bare.git"]);
        let hidden = scan(
            &tree(),
            "/root",
            ScanOptions {
                include_hidden: true,
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert!(paths(&hidden).contains(&"/root/.hidden/r"));
        let lim = scan(
            &tree(),
            "/root",
            ScanOptions {
                max_repos: Some(2),
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert_eq!(lim.repos.len(), 2);
        assert!(lim.truncated);
        // Directory budget: the root plus `a` and `b` are read, then the scan stops.
        let dirs = scan(
            &tree(),
            "/root",
            ScanOptions {
                max_directories: Some(3),
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert_eq!(paths(&dirs), ["/root/a", "/root/b"]);
        assert!(dirs.truncated);
    }

    #[test]
    fn treats_the_root_itself_as_a_repository() {
        let fs = InMemoryFileSystem::new();
        seed_repos(&fs, &["/solo"]);
        assert_eq!(
            paths(&scan(&fs, "/solo", ScanOptions::default()).unwrap()),
            ["/solo"]
        );
    }

    #[test]
    fn lists_symlinks_to_repositories_but_never_follows_other_links() {
        let fs = tree();
        fs.symlink("/root/link", "/root/a");
        fs.symlink("/root/loop", "/root");
        let r = scan(&fs, "/root", ScanOptions::default()).unwrap();
        assert!(paths(&r).contains(&"/root/link"));
        assert!(!paths(&r).contains(&"/root/loop"));
    }

    #[test]
    fn rejects_bad_input() {
        let fs = tree();
        let bad = |opts: ScanOptions| code(scan(&fs, "/root", opts));
        assert_eq!(
            code(scan(&fs, "/nope", ScanOptions::default())),
            ErrorCode::NotFound
        );
        assert_eq!(
            code(scan(&fs, "/root/a/.git/HEAD", ScanOptions::default())),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            bad(ScanOptions {
                max_depth: Some(-1),
                ..ScanOptions::default()
            }),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            bad(ScanOptions {
                max_repos: Some(0),
                ..ScanOptions::default()
            }),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            bad(ScanOptions {
                max_directories: Some(0),
                ..ScanOptions::default()
            }),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            bad(ScanOptions {
                max_repos: Some(-5),
                ..ScanOptions::default()
            }),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn counts_unreadable_directories_and_aborts_on_cancel() {
        let fs = tree();
        // The root fails: an error.
        fs.fail_next(FileSystemOp::ReadDir, ErrorCode::Io);
        assert_eq!(
            code(scan(&fs, "/root", ScanOptions::default())),
            ErrorCode::Io
        );
        assert_eq!(
            code(run(scan_for_repositories(
                &tree(),
                "/root",
                &ScanOptions::default(),
                &cancelled()
            ))),
            ErrorCode::Cancelled
        );
    }

    /// The in-memory file system whose `read_dir` of one path fails with `Io`.
    struct FailingDir {
        inner: InMemoryFileSystem,
        path: &'static str,
    }

    impl FileSystemPort for FailingDir {
        fn read_file<'a>(
            &'a self,
            path: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<Vec<u8>>> {
            self.inner.read_file(path, opts)
        }

        fn read_text<'a>(
            &'a self,
            path: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<String>> {
            self.inner.read_text(path, opts)
        }

        fn write_file_atomic<'a>(
            &'a self,
            path: &'a Path,
            data: &'a [u8],
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<()>> {
            self.inner.write_file_atomic(path, data, opts)
        }

        fn stat<'a>(
            &'a self,
            path: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<Option<gitaverse_ports::FileStat>>> {
            self.inner.stat(path, opts)
        }

        fn read_dir<'a>(
            &'a self,
            path: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<Vec<DirEntry>>> {
            if path == Path::new(self.path) {
                let e = gitaverse_kernel::AppError::new(
                    ErrorCode::Io,
                    gitaverse_kernel::Message::new("k", "denied"),
                );
                return Box::pin(std::future::ready(Err(e)));
            }
            self.inner.read_dir(path, opts)
        }

        fn mkdirp<'a>(
            &'a self,
            path: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<()>> {
            self.inner.mkdirp(path, opts)
        }

        fn remove<'a>(
            &'a self,
            path: &'a Path,
            remove: &'a gitaverse_ports::RemoveOptions,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<()>> {
            self.inner.remove(path, remove, opts)
        }

        fn realpath<'a>(
            &'a self,
            path: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<std::path::PathBuf>> {
            self.inner.realpath(path, opts)
        }

        fn rename<'a>(
            &'a self,
            from: &'a Path,
            to: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, Result<()>> {
            self.inner.rename(from, to, opts)
        }

        fn exists<'a>(
            &'a self,
            path: &'a Path,
            opts: &'a CallOptions,
        ) -> gitaverse_kernel::BoxFuture<'a, bool> {
            self.inner.exists(path, opts)
        }
    }

    #[test]
    fn rust_only_counts_an_unreadable_sub_directory_and_goes_on() {
        let fs = FailingDir {
            inner: tree(),
            path: "/root/g",
        };
        let r = run(scan_for_repositories(
            &fs,
            "/root",
            &ScanOptions::default(),
            &o(),
        ))
        .unwrap();
        assert_eq!(r.unreadable, 1);
        assert_eq!(paths(&r), ["/root/a", "/root/b", "/root/bare.git"]);
    }

    #[test]
    fn rust_only_ignores_ordinary_names_that_look_bare_and_counts_unreadable_links() {
        let fs = InMemoryFileSystem::new();
        // `HEAD` is a directory here: not a bare repository, so its children are searched.
        fs.seed_dir("/x/odd/HEAD");
        fs.seed_dir("/x/odd/objects");
        fs.seed_dir("/x/odd/refs");
        seed_repos(&fs, &["/x/odd/refs/inner"]);
        fs.symlink("/x/link", "/x/odd");
        let r = scan(&fs, "/x", ScanOptions::default()).unwrap();
        assert_eq!(paths(&r), ["/x/odd/refs/inner"]);
        let limited = scan(
            &fs,
            "/x",
            ScanOptions {
                max_repos: Some(1),
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert!(!limited.truncated);
        // A link to a repository past the repository limit truncates the scan.
        seed_repos(&fs, &["/y/a"]);
        fs.symlink("/y/b-link", "/y/a");
        let r = scan(
            &fs,
            "/y",
            ScanOptions {
                max_repos: Some(1),
                max_depth: Some(0),
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert_eq!(paths(&r), ["/y/b-link"]);
        assert!(!r.truncated);
        fs.symlink("/y/c-link", "/y/a");
        let r = scan(
            &fs,
            "/y",
            ScanOptions {
                max_repos: Some(1),
                max_depth: Some(0),
                ..ScanOptions::default()
            },
        )
        .unwrap();
        assert!(r.truncated);
    }

    #[test]
    fn handles_a_wide_tree() {
        let fs = InMemoryFileSystem::new();
        let paths_owned: Vec<String> = (0..300).map(|i| format!("/w/r{i:03}")).collect();
        let refs: Vec<&str> = paths_owned.iter().map(String::as_str).collect();
        seed_repos(&fs, &refs);
        let r = scan(&fs, "/w", ScanOptions::default()).unwrap();
        assert_eq!(r.repos.len(), 300);
        assert_eq!(r.repos[0].path, "/w/r000");
    }
}
