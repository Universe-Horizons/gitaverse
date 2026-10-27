//! Port of `files/paths.test.ts` and `files/paths.prop.test.ts`: path resolution and
//! containment (traversal, absolute input, `.git`, Windows rules, symlinks).

use gitaverse_kernel::CancellationToken;
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};
use proptest::prelude::*;

use super::*;

fn posix() -> RepoPath {
    RepoPath::parse("/repo").unwrap()
}

fn win() -> RepoPath {
    RepoPath::parse("C:\\work\\repo").unwrap()
}

fn rel(root: &RepoPath, input: &str) -> String {
    match resolve_worktree_path(Some(root), input) {
        Ok(p) => p.rel.into_string(),
        Err(e) => panic!("expected ok for {input}: {}", e.message().key),
    }
}

fn key(root: Option<&RepoPath>, input: &str) -> String {
    match resolve_worktree_path(root, input) {
        Ok(_) => panic!("expected an error for {input:?}"),
        Err(e) => e.message().key.to_string(),
    }
}

fn block<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

// resolveWorktreePath

#[test]
fn accepts_relative_dotted_and_absolute_inside_paths_and_builds_the_native_path() {
    let r = posix();
    assert_eq!(rel(&r, "a/b.txt"), "a/b.txt");
    assert_eq!(rel(&r, "./a//b.txt"), "a/b.txt");
    assert_eq!(rel(&r, "/repo/a/b.txt"), "a/b.txt");
    let p = resolve_worktree_path(Some(&r), "a/b.txt").unwrap();
    assert_eq!(p.abs.as_str(), "/repo/a/b.txt");
    assert_eq!(p.abs_path(), Path::new("/repo/a/b.txt"));
    assert!(!p.windows);
}

#[test]
fn keeps_unicode_spaces_and_unusual_characters() {
    let r = posix();
    assert_eq!(
        rel(&r, "dir with space/ünï cødé/файл 😀.md"),
        "dir with space/ünï cødé/файл 😀.md"
    );
    assert_eq!(rel(&r, "it's #1 [a] (b).txt"), "it's #1 [a] (b).txt");
}

#[test]
fn rejects_traversal_in_every_spelling() {
    let r = posix();
    for input in [
        "../x",
        "a/../../x",
        "..",
        "a/..",
        "/repo/../etc/passwd",
        "a/b/../../..",
    ] {
        assert!(key(Some(&r), input).starts_with("files.path."), "{input}");
    }
}

#[test]
fn rejects_absolute_paths_outside_the_worktree_including_look_alike_prefixes() {
    let r = posix();
    assert_eq!(key(Some(&r), "/etc/passwd"), "files.path.outside");
    assert_eq!(key(Some(&r), "/repo2/a"), "files.path.outside");
    assert_eq!(key(Some(&r), "/"), "files.path.outside");
}

#[test]
fn rejects_empty_input_nul_the_worktree_itself_and_directories() {
    let r = posix();
    assert_eq!(key(Some(&r), ""), "files.path.invalid");
    assert_eq!(key(Some(&r), "a\0b"), "files.path.invalid");
    assert_eq!(key(Some(&r), "/repo"), "files.path.invalid");
    assert_eq!(key(Some(&r), "/repo/"), "files.path.invalid");
    assert_eq!(key(Some(&r), "dir/"), "files.path.directory");
    assert_eq!(key(Some(&r), "."), "files.path.invalid");
}

#[test]
fn rejects_a_bare_repository() {
    let e = resolve_worktree_path(None, "a").unwrap_err();
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(e.message().key, "files.bareRepository");
}

#[test]
fn refuses_anything_inside_git_in_every_spelling_git_recognises() {
    let r = posix();
    for input in [
        ".git/config",
        ".git/hooks/pre-commit",
        "sub/.git/config",
        ".GIT/config",
        ".Git/HEAD",
        "git~1/config",
        ".git./config",
        ".git /config",
        ".git...",
    ] {
        assert_eq!(key(Some(&r), input), "files.path.gitDir", "{input}");
    }
    // Names that merely contain .git are fine.
    assert_eq!(
        rel(&r, ".github/workflows/ci.yml"),
        ".github/workflows/ci.yml"
    );
    assert_eq!(rel(&r, ".gitignore"), ".gitignore");
    assert_eq!(rel(&r, "a.git/b"), "a.git/b");
}

#[test]
fn windows_worktrees_converts_backslashes_and_accepts_absolute_paths_case_insensitively() {
    let w = win();
    assert_eq!(rel(&w, "a\\b.txt"), "a/b.txt");
    assert_eq!(rel(&w, "c:\\WORK\\repo\\a\\b.txt"), "a/b.txt");
    assert_eq!(rel(&w, "C:/work/repo/a/b.txt"), "a/b.txt");
    let p = resolve_worktree_path(Some(&w), "a/b.txt").unwrap();
    assert_eq!(p.abs.as_str(), "C:\\work\\repo\\a\\b.txt");
    assert!(p.windows);
}

#[test]
fn windows_worktrees_rejects_other_drives_unc_shares_and_traversal_with_backslashes() {
    let w = win();
    assert_eq!(key(Some(&w), "D:\\other\\a.txt"), "files.path.outside");
    assert_eq!(
        key(Some(&w), "\\\\server\\share\\a.txt"),
        "files.path.outside"
    );
    assert!(key(Some(&w), "..\\x").starts_with("files.path."));
}

#[test]
fn windows_worktrees_rejects_names_windows_cannot_hold() {
    let w = win();
    for input in [
        "CON",
        "dir/nul.txt",
        "com1",
        "x/a:b",
        "a.txt:stream",
        "x*y",
        "x?",
        "a/b.",
        "a /b",
    ] {
        assert_eq!(key(Some(&w), input), "files.path.windowsName", "{input}");
    }
}

#[test]
fn windows_worktrees_does_not_apply_windows_name_rules_on_posix_worktrees() {
    let r = posix();
    assert_eq!(rel(&r, "CON"), "CON");
    assert_eq!(rel(&r, "a:b"), "a:b");
    assert_eq!(rel(&r, "back\\slash"), "back\\slash");
}

#[test]
fn windows_drive_relative_input_is_refused_as_invalid_rather_than_treated_as_relative() {
    assert_eq!(key(Some(&win()), "a:b"), "files.path.invalid");
}

#[test]
fn reserved_names_are_matched_exactly() {
    assert!(windows_reserved("lpt9.txt"));
    assert!(windows_reserved("Aux"));
    assert!(!windows_reserved("console"));
    assert!(!windows_reserved("com10"));
    assert!(!windows_reserved("comx"));
}

#[test]
fn native_path_helpers_split_like_ts() {
    assert_eq!(parent_of("/a/b"), "/a");
    assert_eq!(parent_of("/a"), "/");
    assert_eq!(parent_of("a"), "");
    assert_eq!(parent_of("C:\\a\\b"), "C:\\a");
    assert_eq!(base_of("C:\\a\\b"), "b");
    assert_eq!(base_of("b"), "b");
    assert_eq!(join_real("/", "a"), "/a");
    assert_eq!(join_real("/x", "a"), "/x/a");
    assert!(is_within("/", "/", false));
    assert!(is_within("/a", "/", false));
    assert!(is_within("C:\\Repo\\A", "c:/repo", true));
    assert!(!is_within("/repo2", "/repo", false));
}

// locate

fn setup() -> InMemoryFileSystem {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/repo");
    fs.seed_dir("/outside");
    fs.seed([
        ("/repo/a.txt", "a"),
        ("/repo/sub/b.txt", "b"),
        ("/outside/secret.txt", "s"),
    ]);
    fs
}

fn at(input: &str) -> WorktreePath {
    resolve_worktree_path(Some(&posix()), input).unwrap()
}

fn found(exists: bool, symlink: bool, missing: &[&str]) -> Located {
    Located {
        exists,
        symlink,
        missing_dirs: missing.iter().map(|s| (*s).to_owned()).collect(),
    }
}

fn locate_in(fs: &InMemoryFileSystem, input: &str) -> Result<Located> {
    block(locate(fs, &at(input), &CallOptions::default()))
}

fn escape_key(r: Result<Located>) -> String {
    r.unwrap_err().message().key.to_string()
}

#[test]
fn reports_an_existing_regular_file() {
    assert_eq!(
        locate_in(&setup(), "a.txt").unwrap(),
        found(true, false, &[])
    );
}

#[test]
fn reports_a_missing_file_whose_directory_exists() {
    assert_eq!(
        locate_in(&setup(), "sub/new.txt").unwrap(),
        found(false, false, &[])
    );
}

#[test]
fn lists_the_missing_directories_outermost_first() {
    assert_eq!(
        locate_in(&setup(), "sub/x/y/new.txt").unwrap(),
        found(false, false, &["sub/x", "sub/x/y"])
    );
}

#[test]
fn flags_a_symbolic_link_that_resolves_inside_the_worktree() {
    let fs = setup();
    fs.symlink("/repo/link.txt", "/repo/a.txt");
    assert_eq!(locate_in(&fs, "link.txt").unwrap(), found(true, true, &[]));
}

#[test]
fn flags_a_link_whose_name_differs_from_its_target_only_in_case_case_sensitive_fs() {
    let fs = setup();
    fs.symlink("/repo/A.txt", "/repo/a.txt");
    assert_eq!(locate_in(&fs, "A.txt").unwrap(), found(true, true, &[]));
}

#[test]
fn refuses_a_file_symlink_pointing_outside_the_worktree() {
    let fs = setup();
    fs.symlink("/repo/evil.txt", "/outside/secret.txt");
    assert_eq!(escape_key(locate_in(&fs, "evil.txt")), "files.path.escape");
}

#[test]
fn refuses_a_directory_symlink_that_leads_outside_for_existing_and_new_files() {
    let fs = setup();
    fs.symlink("/repo/out", "/outside");
    assert_eq!(
        escape_key(locate_in(&fs, "out/secret.txt")),
        "files.path.escape"
    );
    assert_eq!(
        escape_key(locate_in(&fs, "out/new.txt")),
        "files.path.escape"
    );
    assert_eq!(
        escape_key(locate_in(&fs, "out/deeper/new.txt")),
        "files.path.escape"
    );
}

#[test]
fn refuses_a_dangling_symbolic_link_as_the_target_of_a_new_file() {
    let fs = setup();
    fs.symlink("/repo/dangling.txt", "/outside/missing.txt");
    assert_eq!(
        escape_key(locate_in(&fs, "dangling.txt")),
        "files.path.escape"
    );
}

#[test]
fn follows_a_worktree_root_that_is_itself_a_symbolic_link() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/real");
    fs.seed([("/real/a.txt", "a")]);
    fs.symlink("/repo", "/real");
    assert_eq!(locate_in(&fs, "a.txt").unwrap(), found(true, false, &[]));
}

#[test]
fn passes_file_system_failures_through() {
    let fs = setup();
    fs.fail_next(FileSystemOp::Realpath, ErrorCode::Io);
    assert_eq!(locate_in(&fs, "a.txt").unwrap_err().code(), ErrorCode::Io);
}

#[test]
fn honours_cancellation() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    let r = block(locate(
        &setup(),
        &at("a.txt"),
        &CallOptions::with_cancel(cancel),
    ));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
}

#[test]
fn works_with_windows_worktrees_on_a_case_insensitive_file_system() {
    let fs = InMemoryFileSystem::windows();
    fs.seed_dir("C:\\work\\repo");
    fs.seed([("C:\\work\\repo\\A.txt", "a")]);
    let w = resolve_worktree_path(Some(&win()), "a.TXT").unwrap();
    let r = block(locate(&fs, &w, &CallOptions::default())).unwrap();
    assert_eq!(r, found(true, false, &[]));
}

// paths.prop.test.ts

fn segment() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::sample::select(vec![
            "a", "b", "..", ".", "", ".git", ".GIT", "git~1", "ü", "x y", "...",
        ])
        .prop_map(str::to_owned),
        proptest::collection::vec(any::<char>(), 0..=6).prop_map(|c| c.into_iter().collect()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn never_yields_a_path_with_dot_dot_segments_a_git_segment_or_a_leading_slash(
        parts in proptest::collection::vec(segment(), 0..=6),
        absolute in any::<bool>(),
    ) {
        let root = RepoPath::parse("/work/repo").unwrap();
        let input = format!("{}{}", if absolute { "/work/repo/" } else { "" }, parts.join("/"));
        if let Ok(p) = resolve_worktree_path(Some(&root), &input) {
            prop_assert!(!p.rel.as_str().starts_with('/'));
            let clean = p.rel.as_str().split('/').all(|s| {
                s != ".." && !s.is_empty() && s.to_lowercase() != ".git"
            });
            prop_assert!(clean);
            prop_assert!(p.abs.as_str().starts_with("/work/repo/"));
        }
    }
}

proptest! {
    #[test]
    fn is_idempotent_on_its_own_output(parts in proptest::collection::vec(segment(), 1..=5)) {
        let root = RepoPath::parse("/work/repo").unwrap();
        if let Ok(first) = resolve_worktree_path(Some(&root), &parts.join("/")) {
            let second = resolve_worktree_path(Some(&root), first.rel.as_str());
            prop_assert_eq!(second.map(|p| p.rel), Ok(first.rel));
        }
    }

    #[test]
    fn rejects_every_input_containing_a_literal_dot_dot_segment(
        a in proptest::collection::vec(segment(), 0..=4),
        b in proptest::collection::vec(segment(), 0..=4),
    ) {
        let root = RepoPath::parse("/work/repo").unwrap();
        let mut all = a;
        all.push("..".to_owned());
        all.extend(b);
        prop_assert!(resolve_worktree_path(Some(&root), &all.join("/")).is_err());
    }
}
