//! Port of `fs/in-memory-file-system.test.ts`.

use gitaverse_kernel::CancellationToken;
use smol::block_on;

use super::*;
use crate::clock::FakeClock;

fn o() -> CallOptions {
    CallOptions::default()
}

fn p(s: &str) -> &Path {
    Path::new(s)
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.expect_err("expected Err").code()
}

fn read(fs: &InMemoryFileSystem, path: &str) -> Result<Vec<u8>> {
    block_on(fs.read_file(p(path), &o()))
}

fn read_text(fs: &InMemoryFileSystem, path: &str) -> Result<String> {
    block_on(fs.read_text(p(path), &o()))
}

fn write(fs: &InMemoryFileSystem, path: &str, data: &str) -> Result<()> {
    block_on(fs.write_file_atomic(p(path), data.as_bytes(), &o()))
}

fn stat(fs: &InMemoryFileSystem, path: &str) -> Result<Option<FileStat>> {
    block_on(fs.stat(p(path), &o()))
}

fn exists(fs: &InMemoryFileSystem, path: &str) -> bool {
    block_on(fs.exists(p(path), &o()))
}

fn remove(fs: &InMemoryFileSystem, path: &str, recursive: bool) -> Result<()> {
    block_on(fs.remove(p(path), &RemoveOptions { recursive }, &o()))
}

fn rename(fs: &InMemoryFileSystem, from: &str, to: &str) -> Result<()> {
    block_on(fs.rename(p(from), p(to), &o()))
}

fn realpath(fs: &InMemoryFileSystem, path: &str) -> Result<PathBuf> {
    block_on(fs.realpath(p(path), &o()))
}

fn mkdirp(fs: &InMemoryFileSystem, path: &str) -> Result<()> {
    block_on(fs.mkdirp(p(path), &o()))
}

fn names(fs: &InMemoryFileSystem, path: &str) -> Vec<String> {
    let mut out: Vec<String> = block_on(fs.read_dir(p(path), &o()))
        .unwrap()
        .into_iter()
        .map(|e| format!("{}:{}", kind_name(e.kind), e.name.to_string_lossy()))
        .collect();
    out.sort();
    out
}

fn kind_name(kind: FileKind) -> &'static str {
    match kind {
        FileKind::File => "file",
        FileKind::Directory => "directory",
        FileKind::Symlink => "symlink",
        FileKind::Other => "other",
    }
}

fn listed(fs: &InMemoryFileSystem) -> Vec<String> {
    fs.list().into_iter().map(|e| e.path).collect()
}

fn panics(f: impl FnOnce()) -> String {
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_err();
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

// --- InMemoryFileSystem (POSIX) ---------------------------------------------------------------

#[test]
fn seeds_files_with_parent_directories_and_reads_them_back() {
    let fs = InMemoryFileSystem::new();
    fs.seed_file("/repo/a/b.txt", "hello");
    fs.seed_file("/repo/bin", [0u8, 255]);
    assert_eq!(read(&fs, "/repo/a/b.txt").unwrap(), b"hello");
    assert_eq!(read(&fs, "/repo/bin").unwrap(), [0, 255]);
    assert_eq!(
        stat(&fs, "/repo/a").unwrap().unwrap().kind,
        FileKind::Directory
    );
    assert!(fs.writes().is_empty());
    let entries: Vec<String> = fs
        .list()
        .into_iter()
        .map(|e| format!("{}:{}", kind_name(e.kind), e.path))
        .collect();
    assert_eq!(
        entries,
        [
            "directory:/repo",
            "directory:/repo/a",
            "file:/repo/a/b.txt",
            "file:/repo/bin"
        ]
    );
}

#[test]
fn seed_rejects_relative_paths_and_files_used_as_directories() {
    let fs = InMemoryFileSystem::new();
    assert!(panics(|| fs.seed([("rel/x", "")])).contains("must be absolute"));
    fs.seed([("/f", "")]);
    assert!(panics(|| fs.seed([("/f/x", "")])).contains("not a directory"));
}

#[test]
fn read_file_returns_a_copy() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/x", "abc")]);
    let mut a = read(&fs, "/x").unwrap();
    a[0] = 0;
    assert_eq!(fs.peek_text("/x").as_deref(), Some("abc"));
}

#[test]
fn read_text_strips_a_bom_and_replaces_invalid_utf8() {
    let fs = InMemoryFileSystem::new();
    fs.seed_file("/bom", [0xef, 0xbb, 0xbf, 0x68, 0x69]);
    fs.seed_file("/bad", [0x61, 0xff, 0x62]);
    assert_eq!(read_text(&fs, "/bom").unwrap(), "hi");
    assert_eq!(read_text(&fs, "/bad").unwrap(), "a\u{fffd}b");
}

#[test]
fn reports_not_found_directories_as_io_and_relative_paths_as_invalid_argument() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/d");
    assert_eq!(code(read(&fs, "/missing")), ErrorCode::NotFound);
    assert_eq!(code(read(&fs, "/missing/deeper")), ErrorCode::NotFound);
    assert_eq!(code(read(&fs, "/d")), ErrorCode::Io);
    assert_eq!(code(read(&fs, "/")), ErrorCode::Io);
    assert_eq!(code(read(&fs, "relative")), ErrorCode::InvalidArgument);
    assert_eq!(code(read(&fs, "/a\0b")), ErrorCode::InvalidArgument);
}

#[test]
fn normalises_dot_and_dotdot_and_duplicate_separators() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/a/b/c.txt", "x")]);
    assert_eq!(read_text(&fs, "/a/./b/../b//c.txt").unwrap(), "x");
    assert_eq!(read_text(&fs, "/../a/b/c.txt").unwrap(), "x");
}

#[test]
fn write_file_atomic_creates_and_replaces_files_records_writes_and_keeps_the_mode() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/r/x.sh", "old")]);
    fs.chmod("/r/x.sh", 0o755);
    write(&fs, "/r/x.sh", "new").unwrap();
    write(&fs, "/r/y.txt", "ünï").unwrap();
    assert_eq!(fs.peek_text("/r/x.sh").as_deref(), Some("new"));
    assert_eq!(stat(&fs, "/r/x.sh").unwrap().unwrap().mode, 0o755);
    assert_eq!(stat(&fs, "/r/y.txt").unwrap().unwrap().mode, 0o644);
    assert_eq!(fs.peek_text("/r/y.txt").as_deref(), Some("ünï"));
    assert_eq!(fs.writes(), ["/r/x.sh", "/r/y.txt"]);
}

#[test]
fn write_file_atomic_needs_an_existing_parent_and_leaves_nothing_behind_on_failure() {
    let fs = InMemoryFileSystem::new();
    assert_eq!(code(write(&fs, "/no/parent.txt", "x")), ErrorCode::NotFound);
    assert!(fs.list().is_empty());
    fs.seed([("/file", "f")]);
    assert_eq!(code(write(&fs, "/file/child", "x")), ErrorCode::Io);
    assert!(fs.writes().is_empty());
}

#[test]
fn write_file_atomic_refuses_to_replace_a_directory_or_a_root() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/d");
    assert_eq!(code(write(&fs, "/d", "x")), ErrorCode::Io);
    assert_eq!(code(write(&fs, "/", "x")), ErrorCode::Io);
    assert_eq!(stat(&fs, "/d").unwrap().unwrap().kind, FileKind::Directory);
}

#[test]
fn write_file_atomic_is_all_or_nothing_under_an_injected_failure() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/cfg.json", "{\"v\":1}")]);
    fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
    assert_eq!(code(write(&fs, "/cfg.json", "{\"v\":2}")), ErrorCode::Io);
    assert_eq!(fs.peek_text("/cfg.json").as_deref(), Some("{\"v\":1}"));
    assert!(fs.writes().is_empty());
    write(&fs, "/cfg.json", "{\"v\":2}").unwrap();
    assert_eq!(fs.peek_text("/cfg.json").as_deref(), Some("{\"v\":2}"));
}

#[test]
fn write_file_atomic_stores_a_copy_of_the_given_bytes() {
    let fs = InMemoryFileSystem::new();
    let mut data = b"abc".to_vec();
    block_on(fs.write_file_atomic(p("/x"), &data, &o())).unwrap();
    data[0] = b'z';
    assert_eq!(fs.peek_text("/x").as_deref(), Some("abc"));
}

#[test]
fn write_file_atomic_writes_through_a_symbolic_link_to_its_target() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/real/target.txt", "old")]);
    fs.symlink("/link.txt", "/real/target.txt");
    write(&fs, "/link.txt", "new").unwrap();
    assert_eq!(fs.peek_text("/real/target.txt").as_deref(), Some("new"));
}

#[test]
fn fail_next_queues_failures_per_operation_in_order() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/x", "1")]);
    let custom = AppError::new(ErrorCode::Io, Message::new("k", "EBUSY"));
    fs.fail_next(FileSystemOp::ReadFile, custom.clone());
    fs.fail_next(FileSystemOp::ReadFile, ErrorCode::NotFound);
    assert_eq!(read(&fs, "/x").unwrap_err(), custom);
    assert_eq!(code(read(&fs, "/x")), ErrorCode::NotFound);
    assert_eq!(read(&fs, "/x").unwrap(), b"1");
    // Other operations are unaffected.
    fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert_eq!(read_text(&fs, "/x").unwrap(), "1");
    assert_eq!(code(stat(&fs, "/x")), ErrorCode::Io);
}

#[test]
fn fail_next_exists_reads_an_injected_failure_as_false() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/x", "")]);
    fs.fail_next(FileSystemOp::Exists, ErrorCode::Io);
    assert!(!exists(&fs, "/x"));
    assert!(exists(&fs, "/x"));
}

#[test]
fn fail_next_covers_every_operation() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/a/x", "")]);
    for op in [
        FileSystemOp::ReadText,
        FileSystemOp::ReadDir,
        FileSystemOp::Mkdirp,
        FileSystemOp::Remove,
        FileSystemOp::Realpath,
        FileSystemOp::Rename,
    ] {
        fs.fail_next(op, ErrorCode::Io);
    }
    assert_eq!(code(read_text(&fs, "/a/x")), ErrorCode::Io);
    assert_eq!(code(block_on(fs.read_dir(p("/a"), &o()))), ErrorCode::Io);
    assert_eq!(code(mkdirp(&fs, "/b")), ErrorCode::Io);
    assert_eq!(code(remove(&fs, "/a", true)), ErrorCode::Io);
    assert_eq!(code(realpath(&fs, "/a")), ErrorCode::Io);
    assert_eq!(code(rename(&fs, "/a/x", "/a/y")), ErrorCode::Io);
    assert_eq!(fs.peek_text("/a/x").as_deref(), Some(""));
}

#[test]
fn every_operation_honours_an_aborted_signal() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/x", "")]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let o = CallOptions::with_cancel(cancel);
    let c = ErrorCode::Cancelled;
    assert_eq!(code(block_on(fs.read_file(p("/x"), &o))), c);
    assert_eq!(code(block_on(fs.write_file_atomic(p("/x"), b"y", &o))), c);
    assert_eq!(code(block_on(fs.stat(p("/x"), &o))), c);
    assert_eq!(code(block_on(fs.read_dir(p("/"), &o))), c);
    assert_eq!(code(block_on(fs.mkdirp(p("/d"), &o))), c);
    assert_eq!(
        code(block_on(fs.remove(p("/x"), &RemoveOptions::default(), &o))),
        c
    );
    assert_eq!(code(block_on(fs.realpath(p("/x"), &o))), c);
    assert_eq!(code(block_on(fs.rename(p("/x"), p("/y"), &o))), c);
    assert!(!block_on(fs.exists(p("/x"), &o)));
    assert_eq!(fs.peek_text("/x").as_deref(), Some(""));
}

#[test]
fn stat_reports_kind_size_mode_and_mtime_null_when_missing() {
    let clock = FakeClock::starting_at(Duration::from_millis(5000), Duration::ZERO);
    let fs = InMemoryFileSystem::with_options(InMemoryFileSystemOptions {
        windows: false,
        clock: Some(Arc::new(clock.clone())),
    });
    fs.seed([("/d/f", "four")]);
    clock.advance_ms(10);
    write(&fs, "/d/g", "x").unwrap();
    assert_eq!(
        stat(&fs, "/d/f").unwrap(),
        Some(FileStat {
            kind: FileKind::File,
            size: 4,
            mtime_ms: 5000,
            mode: 0o644,
            ino: 0
        })
    );
    assert_eq!(stat(&fs, "/d/g").unwrap().unwrap().mtime_ms, 5010);
    assert_eq!(stat(&fs, "/d").unwrap().unwrap().kind, FileKind::Directory);
    assert_eq!(stat(&fs, "/").unwrap().unwrap().kind, FileKind::Directory);
    assert_eq!(stat(&fs, "/missing").unwrap(), None);
    assert_eq!(stat(&fs, "/missing/x").unwrap(), None);
    assert_eq!(code(stat(&fs, "/d/f/x")), ErrorCode::Io);
}

#[test]
fn mtime_is_a_counter_without_a_clock() {
    let fs = InMemoryFileSystem::new();
    write(&fs, "/a", "").unwrap();
    write(&fs, "/b", "").unwrap();
    let a = stat(&fs, "/a").unwrap().unwrap().mtime_ms;
    let b = stat(&fs, "/b").unwrap().unwrap().mtime_ms;
    assert!(b > a);
}

#[test]
fn read_dir_lists_direct_children_only() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/r/a.txt", ""), ("/r/sub/b.txt", ""), ("/rx/c", "")]);
    fs.symlink("/r/link", "a.txt");
    assert_eq!(
        names(&fs, "/r"),
        ["directory:sub", "file:a.txt", "symlink:link"]
    );
    assert_eq!(names(&fs, "/"), ["directory:r", "directory:rx"]);
    assert_eq!(
        code(block_on(fs.read_dir(p("/r/a.txt"), &o()))),
        ErrorCode::Io
    );
    assert_eq!(
        code(block_on(fs.read_dir(p("/nope"), &o()))),
        ErrorCode::NotFound
    );
}

#[test]
fn mkdirp_creates_parents_succeeds_when_present_fails_when_a_file_is_in_the_way() {
    let fs = InMemoryFileSystem::new();
    mkdirp(&fs, "/a/b/c").unwrap();
    mkdirp(&fs, "/a/b/c").unwrap();
    mkdirp(&fs, "/").unwrap();
    assert_eq!(
        stat(&fs, "/a/b/c").unwrap().unwrap().kind,
        FileKind::Directory
    );
    fs.seed([("/f", "")]);
    assert_eq!(code(mkdirp(&fs, "/f/x")), ErrorCode::Io);
    assert_eq!(code(mkdirp(&fs, "/f")), ErrorCode::Io);
    assert_eq!(code(mkdirp(&fs, "rel")), ErrorCode::InvalidArgument);
}

#[test]
fn remove_deletes_files_and_recursively_directories_missing_paths_succeed() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/d/a", ""), ("/d/s/b", ""), ("/keep", "")]);
    assert_eq!(code(remove(&fs, "/d", false)), ErrorCode::Io);
    remove(&fs, "/d/a", false).unwrap();
    remove(&fs, "/d", true).unwrap();
    remove(&fs, "/d", true).unwrap();
    remove(&fs, "/missing/deep", true).unwrap();
    assert_eq!(listed(&fs), ["/keep"]);
    assert_eq!(code(remove(&fs, "/", true)), ErrorCode::Io);
}

#[test]
fn remove_of_an_empty_directory_works_without_recursive() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/empty");
    remove(&fs, "/empty", false).unwrap();
    assert!(!exists(&fs, "/empty"));
}

#[test]
fn remove_acts_on_a_symbolic_link_not_its_target() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/t/x", "keep")]);
    fs.symlink("/l", "/t");
    remove(&fs, "/l", true).unwrap();
    assert_eq!(fs.peek_text("/t/x").as_deref(), Some("keep"));
}

#[test]
fn rename_moves_files_and_whole_trees_replacing_a_file_target() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/a/x", "1"), ("/a/s/y", "2"), ("/t", "old")]);
    rename(&fs, "/a/x", "/t").unwrap();
    assert_eq!(fs.peek_text("/t").as_deref(), Some("1"));
    assert!(!exists(&fs, "/a/x"));
    rename(&fs, "/a", "/b").unwrap();
    assert_eq!(fs.peek_text("/b/s/y").as_deref(), Some("2"));
    assert!(!exists(&fs, "/a"));
    rename(&fs, "/b", "/b").unwrap();
}

#[test]
fn rename_failures() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/a/x", ""), ("/d/z", "")]);
    assert_eq!(code(rename(&fs, "/missing", "/y")), ErrorCode::NotFound);
    assert_eq!(code(rename(&fs, "/a/x", "/nodir/y")), ErrorCode::NotFound);
    assert_eq!(code(rename(&fs, "/a/x", "/d")), ErrorCode::Io);
    assert_eq!(code(rename(&fs, "/a", "/a/inside")), ErrorCode::Io);
    assert_eq!(code(rename(&fs, "rel", "/y")), ErrorCode::InvalidArgument);
    assert_eq!(code(rename(&fs, "/a/x", "rel")), ErrorCode::InvalidArgument);
}

#[test]
fn realpath_resolves_links_absolute_and_relative_chained() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/data/real/file.txt", "x")]);
    fs.symlink("/home/link", "/data/real");
    fs.symlink("/home/rel", "../data/real/file.txt");
    fs.symlink("/home/chain", "/home/link");
    assert_eq!(
        realpath(&fs, "/home/link/file.txt").unwrap(),
        PathBuf::from("/data/real/file.txt")
    );
    assert_eq!(
        realpath(&fs, "/home/rel").unwrap(),
        PathBuf::from("/data/real/file.txt")
    );
    assert_eq!(
        realpath(&fs, "/home/chain").unwrap(),
        PathBuf::from("/data/real")
    );
    assert_eq!(realpath(&fs, "/").unwrap(), PathBuf::from("/"));
    assert_eq!(code(realpath(&fs, "/home/missing")), ErrorCode::NotFound);
    assert_eq!(fs.peek_text("/home/link/file.txt").as_deref(), Some("x"));
}

#[test]
fn dangling_links_read_as_missing_loops_are_io() {
    let fs = InMemoryFileSystem::new();
    fs.symlink("/dangling", "/nowhere");
    fs.symlink("/loop1", "/loop2");
    fs.symlink("/loop2", "/loop1");
    assert_eq!(stat(&fs, "/dangling").unwrap(), None);
    assert!(!exists(&fs, "/dangling"));
    assert_eq!(code(read(&fs, "/loop1")), ErrorCode::Io);
    assert!(!exists(&fs, "/loop1"));
}

#[test]
fn chmod_requires_a_file() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/d");
    assert!(panics(|| fs.chmod("/d", 0o755)).contains("not a file"));
    assert!(panics(|| fs.chmod("/missing", 0o755)).contains("not a file"));
}

#[test]
fn handles_paths_with_spaces_and_non_ascii_names() {
    let fs = InMemoryFileSystem::new();
    mkdirp(&fs, "/répertoire avec espaces/日本").unwrap();
    write(&fs, "/répertoire avec espaces/日本/😀 file.txt", "ok").unwrap();
    let entries = block_on(fs.read_dir(p("/répertoire avec espaces/日本"), &o())).unwrap();
    assert_eq!(
        entries,
        [DirEntry {
            name: "😀 file.txt".into(),
            kind: FileKind::File
        }]
    );
}

#[test]
fn peek_returns_undefined_for_directories_and_missing_files() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/d");
    assert_eq!(fs.peek("/d"), None);
    assert_eq!(fs.peek("/x"), None);
    assert_eq!(fs.peek_text("/x"), None);
    assert_eq!(fs.peek("rel"), None);
}

#[test]
fn handles_a_large_file() {
    let fs = InMemoryFileSystem::new();
    let big = vec![0x61u8; 8 << 20];
    block_on(fs.write_file_atomic(p("/big"), &big, &o())).unwrap();
    assert_eq!(stat(&fs, "/big").unwrap().unwrap().size, 8 << 20);
}

// --- InMemoryFileSystem (Windows) -------------------------------------------------------------

#[test]
fn accepts_drive_letter_paths_with_either_separator_case_insensitively() {
    let fs = InMemoryFileSystem::windows();
    fs.seed([("C:\\Users\\Dev\\Repo\\README.md", "hi")]);
    assert_eq!(read_text(&fs, "c:/users/dev/repo/readme.md").unwrap(), "hi");
    assert_eq!(
        realpath(&fs, "c:\\USERS\\dev\\repo\\readme.md").unwrap(),
        PathBuf::from("C:\\Users\\Dev\\Repo\\README.md")
    );
    assert!(listed(&fs).contains(&"C:\\Users\\Dev\\Repo\\README.md".to_owned()));
}

#[test]
fn keeps_the_first_spelling_of_a_name_when_rewritten_with_other_case() {
    let fs = InMemoryFileSystem::windows();
    fs.seed([("C:\\a\\File.txt", "1")]);
    write(&fs, "C:\\a\\FILE.TXT", "2").unwrap();
    let entries = block_on(fs.read_dir(p("C:\\a"), &o())).unwrap();
    assert_eq!(
        entries,
        [DirEntry {
            name: "File.txt".into(),
            kind: FileKind::File
        }]
    );
    assert_eq!(fs.writes(), ["C:\\a\\File.txt"]);
}

#[test]
fn supports_unc_paths_and_rejects_posix_style_or_relative_paths() {
    let fs = InMemoryFileSystem::windows();
    mkdirp(&fs, "\\\\server\\share\\dir").unwrap();
    write(&fs, "\\\\server\\share\\dir\\f.txt", "x").unwrap();
    assert_eq!(read_text(&fs, "//server/share/dir/f.txt").unwrap(), "x");
    assert_eq!(
        stat(&fs, "\\\\server\\share").unwrap().unwrap().kind,
        FileKind::Directory
    );
    assert_eq!(
        code(read_text(&fs, "/posix/style")),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code(read_text(&fs, "dir\\f.txt")),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code(read_text(&fs, "C:relative")),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn separate_drives_are_separate_trees() {
    let fs = InMemoryFileSystem::windows();
    fs.seed([("C:\\x\\a", "c"), ("D:\\x\\a", "d")]);
    assert_eq!(read_text(&fs, "d:\\x\\a").unwrap(), "d");
    remove(&fs, "C:\\x", true).unwrap();
    assert!(!exists(&fs, "C:\\x\\a"));
    assert!(exists(&fs, "D:\\x\\a"));
    assert!(exists(&fs, "C:\\"));
}

use std::time::Duration;
