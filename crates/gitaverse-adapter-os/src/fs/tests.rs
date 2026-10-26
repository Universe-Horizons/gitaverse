//! Port of `fs/node-file-system.test.ts`. Real file operations run in a `tempfile` directory;
//! failures are injected through the `FsOps` seam, as the TS tests replaced `fs/promises`
//! functions.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use std::collections::VecDeque;
use std::fs::File;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use futures_lite::future::block_on;
use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;

use super::long_path::{LONG_PATH_THRESHOLD, win32_normalize};
use super::*;
use crate::internal::errors::Errno;
use crate::internal::lock;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn list_dir(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn cancelled() -> CallOptions {
    let opts = CallOptions::default();
    opts.cancel.cancel();
    opts
}

fn no_delay() -> Delay {
    Arc::new(|_, _| Box::pin(async {}))
}

fn recording_delay(delays: &Arc<Mutex<Vec<Duration>>>) -> Delay {
    let delays = Arc::clone(delays);
    Arc::new(move |wait, _| {
        lock(&delays).push(wait);
        Box::pin(async {})
    })
}

fn fs_with(
    platform: Platform,
    ops: Arc<dyn FsOps>,
    retry: Option<RetryPolicy>,
    delay: Option<Delay>,
) -> OsFileSystem {
    OsFileSystem::with_seams(
        OsFileSystemOptions { retry, clock: None },
        platform,
        ops,
        delay,
    )
}

fn policy(attempts: u32, base_ms: u64) -> RetryPolicy {
    RetryPolicy {
        attempts,
        base: Duration::from_millis(base_ms),
    }
}

// --- long paths ---------------------------------------------------------------------------

fn long_win() -> String {
    format!(r"C:\{}\{}\file.txt", "d".repeat(120), "e".repeat(120))
}

#[test]
fn applies_the_verbatim_prefix_on_win32_only_and_only_from_the_threshold() {
    let long = long_win();
    assert!(long.len() >= LONG_PATH_THRESHOLD);
    assert_eq!(
        to_native_path(&long, Platform::Win32),
        format!(r"\\?\{long}")
    );
    assert_eq!(to_native_path(&long, Platform::Linux), long);
    assert_eq!(to_native_path(&long, Platform::Darwin), long);
    assert_eq!(
        to_native_path(r"C:\short\path.txt", Platform::Win32),
        r"C:\short\path.txt"
    );
}

#[test]
fn normalises_forward_slashes_and_dot_segments_before_prefixing() {
    let mixed = format!("C:/{}/./{}/../c.txt", "a".repeat(130), "b".repeat(130));
    assert_eq!(
        to_native_path(&mixed, Platform::Win32),
        format!(r"\\?\C:\{}\c.txt", "a".repeat(130))
    );
}

#[test]
fn uses_the_unc_form_for_network_paths() {
    let unc = format!(r"\\server\share\{}", "x".repeat(250));
    assert_eq!(
        to_native_path(&unc, Platform::Win32),
        format!(r"\\?\UNC\server\share\{}", "x".repeat(250))
    );
    assert_eq!(
        from_native_path(&to_native_path(&unc, Platform::Win32), Platform::Win32),
        unc
    );
}

#[test]
fn leaves_prefixed_device_relative_and_drive_relative_paths_alone() {
    let prefixed = format!(r"\\?\C:\{}", "p".repeat(300));
    assert_eq!(to_native_path(&prefixed, Platform::Win32), prefixed);
    let device = format!(r"\\.\pipe\{}", "p".repeat(300));
    assert_eq!(to_native_path(&device, Platform::Win32), device);
    let relative = format!(r"rel\{}", "r".repeat(300));
    assert_eq!(to_native_path(&relative, Platform::Win32), relative);
    let drive_relative = format!(r"\{}", "r".repeat(300));
    assert_eq!(
        to_native_path(&drive_relative, Platform::Win32),
        drive_relative
    );
}

#[test]
fn from_native_path_strips_the_prefix_on_win32_only() {
    assert_eq!(from_native_path(r"\\?\C:\x", Platform::Win32), r"C:\x");
    assert_eq!(from_native_path(r"C:\x", Platform::Win32), r"C:\x");
    assert_eq!(from_native_path(r"\\?\C:\x", Platform::Linux), r"\\?\C:\x");
}

proptest! {
    #[test]
    fn property_round_trips_long_absolute_windows_paths_to_their_normalised_form(
        segments in proptest::collection::vec(
            "[A-Za-z0-9 ._()ü-]{1,40}".prop_filter("not only dots", |s| !s.chars().all(|c| c == '.')),
            8..=20,
        ),
    ) {
        let p = format!(r"D:\{}", segments.join(r"\"));
        let native = to_native_path(&p, Platform::Win32);
        if p.encode_utf16().count() < LONG_PATH_THRESHOLD {
            prop_assert_eq!(&native, &p);
        } else {
            prop_assert!(native.starts_with(r"\\?\"));
            prop_assert_eq!(from_native_path(&native, Platform::Win32), win32_normalize(&p));
        }
        prop_assert_eq!(to_native_path(&p, Platform::Linux), p);
    }
}

/// Records the paths `exists` and `canonicalize` receive.
#[derive(Default)]
struct PathRecorder {
    seen: Mutex<Vec<String>>,
}

impl FsOps for PathRecorder {
    fn exists(&self, path: &Path) -> bool {
        lock(&self.seen).push(path.to_string_lossy().into_owned());
        true
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(path.to_path_buf())
    }
}

#[test]
fn os_file_system_hands_prefixed_paths_to_the_os_on_win32_and_plain_ones_elsewhere() {
    let ops = Arc::new(PathRecorder::default());
    let long = long_win();
    let win = fs_with(Platform::Win32, ops.clone(), None, None);
    block_on(win.exists(Path::new(&long), &o()));
    block_on(win.exists(Path::new(r"C:\short.txt"), &o()));
    let real = block_on(win.realpath(Path::new(&long), &o())).unwrap();
    assert_eq!(real, PathBuf::from(&long));
    let lin = fs_with(Platform::Linux, ops.clone(), None, None);
    block_on(lin.exists(Path::new(&long), &o()));
    assert_eq!(
        *lock(&ops.seen),
        [format!(r"\\?\{long}"), r"C:\short.txt".to_owned(), long]
    );
}

// --- basics -------------------------------------------------------------------------------

#[test]
fn writes_and_reads_bytes_and_text_with_spaces_and_non_ascii_names() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let sub = dir.path().join("dír with spaces");
    let p = sub.join("naïve – 文件.txt");
    block_on(fs.mkdirp(&sub, &o())).unwrap();
    block_on(fs.write_file_atomic(&p, "héllo\r\nwörld\n".as_bytes(), &o())).unwrap();
    assert_eq!(
        block_on(fs.read_text(&p, &o())).unwrap(),
        "héllo\r\nwörld\n"
    );
    assert_eq!(
        block_on(fs.read_file(&p, &o())).unwrap(),
        "héllo\r\nwörld\n".as_bytes()
    );
}

#[test]
fn writes_binary_data_verbatim_including_empty_and_large_payloads() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let p = dir.path().join("bin");
    let data: Vec<u8> = (0..3 * 1024 * 1024)
        .map(|i: usize| u8::try_from((i * 31) & 0xff).unwrap())
        .collect();
    block_on(fs.write_file_atomic(&p, &data, &o())).unwrap();
    assert_eq!(block_on(fs.read_file(&p, &o())).unwrap(), data);
    block_on(fs.write_file_atomic(&p, &[], &o())).unwrap();
    assert!(block_on(fs.read_file(&p, &o())).unwrap().is_empty());
    assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
}

#[test]
fn read_text_strips_a_bom_and_replaces_invalid_utf8() {
    let dir = tmp();
    let p = dir.path().join("bom.txt");
    std::fs::write(&p, [0xef, 0xbb, 0xbf, 0x61, 0xff, 0x62]).unwrap();
    assert_eq!(
        block_on(OsFileSystem::new().read_text(&p, &o())).unwrap(),
        "a\u{FFFD}b"
    );
}

#[test]
fn reports_not_found_for_missing_files_and_io_for_directories() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let missing = dir.path().join("nope");
    let e = block_on(fs.read_file(&missing, &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert_eq!(e.details().path(), Some(missing.to_string_lossy().as_ref()));
    let e = block_on(fs.read_file(dir.path(), &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    let e = block_on(fs.read_text(&dir.path().join("bin-missing").join("x"), &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[test]
fn write_file_atomic_needs_the_parent_directory() {
    let dir = tmp();
    let p = dir.path().join("no").join("such").join("f");
    let e = block_on(OsFileSystem::new().write_file_atomic(&p, b"x", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert!(list_dir(dir.path()).is_empty());
}

#[test]
fn write_file_atomic_replaces_content_and_keeps_the_permission_bits() {
    let dir = tmp();
    let p = dir.path().join("script.sh");
    std::fs::write(&p, "old").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o750)).unwrap();
    }
    block_on(OsFileSystem::new().write_file_atomic(&p, b"new", &o())).unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o750
        );
    }
    assert_eq!(list_dir(dir.path()), ["script.sh"]);
}

#[test]
fn stat_follows_links_reports_kinds_and_returns_none_for_missing_and_dangling() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let f = dir.path().join("f");
    std::fs::write(&f, "abc").unwrap();
    let s = block_on(fs.stat(&f, &o())).unwrap().unwrap();
    assert_eq!(s.kind, FileKind::File);
    assert_eq!(s.size, 3);
    assert!(s.mtime_ms > 0);
    let d = block_on(fs.stat(dir.path(), &o())).unwrap().unwrap();
    assert_eq!(d.kind, FileKind::Directory);
    assert_eq!(
        block_on(fs.stat(&dir.path().join("missing"), &o())).unwrap(),
        None
    );
    assert_eq!(
        block_on(fs.stat(&f.join("below-a-file"), &o())).unwrap(),
        None
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path().join("gone"), dir.path().join("dangling")).unwrap();
        assert_eq!(
            block_on(fs.stat(&dir.path().join("dangling"), &o())).unwrap(),
            None
        );
        std::os::unix::fs::symlink(&f, dir.path().join("link")).unwrap();
        let via = block_on(fs.stat(&dir.path().join("link"), &o()))
            .unwrap()
            .unwrap();
        assert_eq!(via.kind, FileKind::File);
    }
}

use gitaverse_ports::FileKind;

#[test]
fn read_dir_lists_entries_with_kinds_that_do_not_follow_links() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("a.txt"), "").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("a.txt", dir.path().join("ln")).unwrap();
    let mut entries = block_on(fs.read_dir(dir.path(), &o())).unwrap();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let got: Vec<(String, FileKind)> = entries
        .iter()
        .map(|e| (e.name.to_string_lossy().into_owned(), e.kind))
        .collect();
    let mut expected = vec![("a.txt".to_owned(), FileKind::File)];
    if cfg!(unix) {
        expected.push(("ln".to_owned(), FileKind::Symlink));
    }
    expected.push(("sub".to_owned(), FileKind::Directory));
    assert_eq!(got, expected);
    let e = block_on(fs.read_dir(&dir.path().join("none"), &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[test]
fn mkdirp_creates_parents_and_tolerates_existing_directories_fails_on_a_file() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let deep = dir.path().join("a").join("b").join("c");
    block_on(fs.mkdirp(&deep, &o())).unwrap();
    block_on(fs.mkdirp(&deep, &o())).unwrap();
    std::fs::write(dir.path().join("file"), "").unwrap();
    assert!(block_on(fs.mkdirp(&dir.path().join("file"), &o())).is_err());
}

#[test]
fn remove_handles_files_empty_and_non_empty_directories_and_missing_paths() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let flat = RemoveOptions { recursive: false };
    let deep = RemoveOptions { recursive: true };
    let f = dir.path().join("f");
    std::fs::write(&f, "").unwrap();
    block_on(fs.remove(&f, &flat, &o())).unwrap();
    block_on(fs.remove(&f, &flat, &o())).unwrap();
    std::fs::create_dir(dir.path().join("empty")).unwrap();
    block_on(fs.remove(&dir.path().join("empty"), &flat, &o())).unwrap();
    std::fs::create_dir_all(dir.path().join("full").join("x")).unwrap();
    std::fs::write(dir.path().join("full").join("x").join("y"), "").unwrap();
    let refused = block_on(fs.remove(&dir.path().join("full"), &flat, &o())).unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Io);
    block_on(fs.remove(&dir.path().join("full"), &deep, &o())).unwrap();
    // A file with `recursive` is removed too (TS `rm -rf` semantics).
    std::fs::write(&f, "").unwrap();
    block_on(fs.remove(&f, &deep, &o())).unwrap();
    assert!(list_dir(dir.path()).is_empty());
}

#[test]
fn realpath_resolves_links_rename_replaces_exists_never_throws() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let f = base.join("f");
    std::fs::write(&f, "1").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&f, base.join("l")).unwrap();
        assert_eq!(block_on(fs.realpath(&base.join("l"), &o())).unwrap(), f);
    }
    let missing = block_on(fs.realpath(&base.join("zz"), &o())).unwrap_err();
    assert_eq!(missing.code(), ErrorCode::NotFound);
    std::fs::write(base.join("g"), "2").unwrap();
    block_on(fs.rename(&f, &base.join("g"), &o())).unwrap();
    assert_eq!(std::fs::read_to_string(base.join("g")).unwrap(), "1");
    let gone = block_on(fs.rename(&f, &base.join("h"), &o())).unwrap_err();
    assert_eq!(gone.code(), ErrorCode::NotFound);
    assert!(block_on(fs.exists(&base.join("g"), &o())));
    assert!(!block_on(fs.exists(&base.join("nope"), &o())));
    assert!(!block_on(fs.exists(&base.join("g"), &cancelled())));
}

#[test]
fn append_file_creates_and_appends() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let p = dir.path().join("log.jsonl");
    block_on(fs.append_file(&p, b"a\n", &o())).unwrap();
    block_on(fs.append_file(&p, b"b\n", &o())).unwrap();
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\nb\n");
    let bad = block_on(fs.append_file(&dir.path().join("none").join("x"), b"a", &o())).unwrap_err();
    assert_eq!(bad.code(), ErrorCode::NotFound);
}

// --- atomic writes under failure ----------------------------------------------------------

/// `rename` fails with `code`.
struct FailingRename(&'static str);

impl FsOps for FailingRename {
    fn rename(&self, _from: &Path, _to: &Path) -> io::Result<()> {
        Err(Errno(self.0).io())
    }
}

#[test]
fn leaves_no_partial_or_temporary_file_when_rename_is_forced_to_fail() {
    let dir = tmp();
    let p = dir.path().join("settings.json");
    std::fs::write(&p, "old content").unwrap();
    let fs = fs_with(
        Platform::Linux,
        Arc::new(FailingRename("EACCES")),
        None,
        None,
    );
    let e =
        block_on(fs.write_file_atomic(&p, b"new content that must not appear", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "old content");
    assert_eq!(list_dir(dir.path()), ["settings.json"]);
}

#[test]
fn leaves_nothing_behind_when_the_target_does_not_exist_and_the_write_fails() {
    let dir = tmp();
    let fs = fs_with(Platform::Linux, Arc::new(FailingRename("EIO")), None, None);
    assert!(block_on(fs.write_file_atomic(&dir.path().join("new.json"), b"x", &o())).is_err());
    assert!(list_dir(dir.path()).is_empty());
}

/// Writing the data fails with `ENOSPC`.
struct FailingWrite;

impl FsOps for FailingWrite {
    fn write_data(&self, _file: &mut File, _data: &[u8]) -> io::Result<()> {
        Err(Errno("ENOSPC").io())
    }
}

#[test]
fn removes_the_temporary_file_when_writing_the_data_fails() {
    let dir = tmp();
    let fs = fs_with(Platform::Linux, Arc::new(FailingWrite), None, None);
    let e = block_on(fs.write_file_atomic(&dir.path().join("f"), b"x", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
    assert_eq!(
        e.details().get("errno").and_then(|v| v.as_str()),
        Some("ENOSPC")
    );
    assert!(list_dir(dir.path()).is_empty());
}

/// Writes the data, then cancels the call.
struct CancelAfterWrite(CancellationToken);

impl FsOps for CancelAfterWrite {
    fn write_data(&self, file: &mut File, data: &[u8]) -> io::Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        self.0.cancel();
        Ok(())
    }
}

#[test]
fn does_not_rename_when_cancelled_after_the_data_was_written() {
    let dir = tmp();
    let opts = CallOptions::default();
    let fs = fs_with(
        Platform::Linux,
        Arc::new(CancelAfterWrite(opts.cancel.clone())),
        None,
        None,
    );
    let e = block_on(fs.write_file_atomic(&dir.path().join("f"), b"x", &opts)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert!(list_dir(dir.path()).is_empty());
}

#[test]
fn concurrent_atomic_writes_never_interleave_content() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let p = dir.path().join("race");
    let payloads: Vec<String> = (0..20).map(|i| i.to_string().repeat(10_000)).collect();
    let results: Vec<Result<()>> = std::thread::scope(|scope| {
        let handles: Vec<_> = payloads
            .iter()
            .map(|d| {
                let (fs, p) = (fs.clone(), p.clone());
                scope.spawn(move || block_on(fs.write_file_atomic(&p, d.as_bytes(), &o())))
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(results.iter().all(Result::is_ok));
    assert!(payloads.contains(&std::fs::read_to_string(&p).unwrap()));
    assert_eq!(list_dir(dir.path()), ["race"]);
}

// --- retry with back-off ------------------------------------------------------------------

/// `rename` fails with the queued codes first, then renames for real.
struct FlakyRename {
    failures: Mutex<VecDeque<&'static str>>,
    calls: AtomicUsize,
}

impl FlakyRename {
    fn new(failures: &[&'static str]) -> Arc<Self> {
        Arc::new(Self {
            failures: Mutex::new(failures.iter().copied().collect()),
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl FsOps for FlakyRename {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(code) = lock(&self.failures).pop_front() {
            return Err(Errno(code).io());
        }
        std::fs::rename(from, to)
    }
}

#[test]
fn retries_ebusy_with_exponential_back_off_and_then_succeeds() {
    let dir = tmp();
    let delays = Arc::new(Mutex::new(Vec::new()));
    let ops = FlakyRename::new(&["EBUSY", "EBUSY", "EBUSY"]);
    let fs = fs_with(
        Platform::Linux,
        ops.clone(),
        Some(policy(5, 10)),
        Some(recording_delay(&delays)),
    );
    std::fs::write(dir.path().join("a"), "A").unwrap();
    block_on(fs.rename(&dir.path().join("a"), &dir.path().join("b"), &o())).unwrap();
    assert_eq!(ops.calls(), 4);
    assert_eq!(*lock(&delays), [10, 20, 40].map(Duration::from_millis));
}

#[test]
fn gives_up_after_attempts_and_reports_a_retryable_io_error() {
    let dir = tmp();
    let delays = Arc::new(Mutex::new(Vec::new()));
    let ops = FlakyRename::new(&["EBUSY"; 10]);
    let fs = fs_with(
        Platform::Linux,
        ops.clone(),
        Some(policy(3, 5)),
        Some(recording_delay(&delays)),
    );
    let e = block_on(fs.rename(&dir.path().join("a"), &dir.path().join("b"), &o())).unwrap_err();
    assert_eq!(ops.calls(), 3);
    assert_eq!(*lock(&delays), [5, 10].map(Duration::from_millis));
    assert_eq!(e.code(), ErrorCode::Io);
    assert!(e.is_retryable());
}

#[test]
fn caps_the_back_off_at_2_s() {
    let dir = tmp();
    let delays = Arc::new(Mutex::new(Vec::new()));
    let ops = FlakyRename::new(&["EBUSY"; 10]);
    let fs = fs_with(
        Platform::Linux,
        ops,
        Some(policy(6, 500)),
        Some(recording_delay(&delays)),
    );
    let _ = block_on(fs.rename(&dir.path().join("a"), &dir.path().join("b"), &o()));
    assert_eq!(
        *lock(&delays),
        [500, 1000, 2000, 2000, 2000].map(Duration::from_millis)
    );
}

#[test]
fn retries_eperm_on_win32_only() {
    let dir = tmp();
    std::fs::write(dir.path().join("a"), "A").unwrap();
    let win = FlakyRename::new(&["EPERM", "EPERM"]);
    let win_fs = fs_with(
        Platform::Win32,
        win.clone(),
        Some(policy(4, 1)),
        Some(no_delay()),
    );
    // The paths are short, so the win32 rules add no prefix and the real rename works here.
    block_on(win_fs.rename(&dir.path().join("a"), &dir.path().join("b"), &o())).unwrap();
    assert_eq!(win.calls(), 3);
    let lin = FlakyRename::new(&["EPERM", "EPERM"]);
    let lin_fs = fs_with(
        Platform::Linux,
        lin.clone(),
        Some(policy(4, 1)),
        Some(no_delay()),
    );
    let e =
        block_on(lin_fs.rename(&dir.path().join("b"), &dir.path().join("c"), &o())).unwrap_err();
    assert_eq!(lin.calls(), 1);
    assert!(!e.is_retryable());
}

#[test]
fn does_not_retry_permanent_errors() {
    let dir = tmp();
    let ops = FlakyRename::new(&["ENOENT"]);
    let fs = fs_with(Platform::Linux, ops.clone(), Some(policy(5, 1)), None);
    let e = block_on(fs.rename(&dir.path().join("a"), &dir.path().join("b"), &o())).unwrap_err();
    assert_eq!(ops.calls(), 1);
    assert_eq!(e.code(), ErrorCode::NotFound);
}

#[test]
fn retries_the_rename_step_of_write_file_atomic() {
    let dir = tmp();
    let ops = FlakyRename::new(&["EBUSY"]);
    let fs = fs_with(
        Platform::Linux,
        ops.clone(),
        Some(policy(3, 1)),
        Some(no_delay()),
    );
    let p = dir.path().join("x");
    block_on(fs.write_file_atomic(&p, b"ok", &o())).unwrap();
    assert_eq!(ops.calls(), 2);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), "ok");
}

#[test]
fn stops_retrying_when_cancelled_during_the_back_off() {
    let dir = tmp();
    let opts = CallOptions::default();
    let token = opts.cancel.clone();
    let ops = FlakyRename::new(&["EBUSY"; 10]);
    let delay: Delay = Arc::new(move |_, _| {
        token.cancel();
        Box::pin(async {})
    });
    let fs = fs_with(
        Platform::Linux,
        ops.clone(),
        Some(policy(10, 1)),
        Some(delay),
    );
    let e = block_on(fs.rename(&dir.path().join("a"), &dir.path().join("b"), &opts)).unwrap_err();
    assert_eq!(ops.calls(), 1);
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[test]
fn uses_platform_defaults_and_clamps_a_bad_policy() {
    let dir = tmp();
    let ops = FlakyRename::new(&["EBUSY"; 20]);
    let fs = fs_with(Platform::Win32, ops.clone(), None, Some(no_delay()));
    let _ = block_on(fs.rename(&dir.path().join("a"), &dir.path().join("b"), &o()));
    assert_eq!(ops.calls(), 6);
    let clamp = FlakyRename::new(&["EBUSY"; 20]);
    let one = fs_with(Platform::Linux, clamp.clone(), Some(policy(0, 0)), None);
    let _ = block_on(one.rename(&dir.path().join("a"), &dir.path().join("b"), &o()));
    assert_eq!(clamp.calls(), 1);
    let lin = FlakyRename::new(&["EBUSY"; 20]);
    let default_lin = fs_with(Platform::Linux, lin.clone(), None, Some(no_delay()));
    let _ = block_on(default_lin.rename(&dir.path().join("a"), &dir.path().join("b"), &o()));
    assert_eq!(lin.calls(), 3);
}

#[test]
fn retries_with_the_real_timer_by_default() {
    let dir = tmp();
    let ops = FlakyRename::new(&["EBUSY"]);
    let fs = fs_with(Platform::Linux, ops.clone(), Some(policy(2, 1)), None);
    std::fs::write(dir.path().join("a"), "A").unwrap();
    block_on(fs.rename(&dir.path().join("a"), &dir.path().join("b"), &o())).unwrap();
    assert_eq!(ops.calls(), 2);
}

// --- cancellation and timeouts ------------------------------------------------------------

#[test]
fn returns_cancelled_without_touching_the_disk_when_already_aborted() {
    let dir = tmp();
    let fs = OsFileSystem::new();
    let p = dir.path().join("f");
    let c = cancelled();
    let flat = RemoveOptions { recursive: true };
    let codes = vec![
        block_on(fs.write_file_atomic(&p, b"x", &c)).map(|_unit| ()),
        block_on(fs.read_file(&p, &c)).map(|_unit| ()),
        block_on(fs.stat(&p, &c)).map(|_unit| ()),
        block_on(fs.read_dir(dir.path(), &c)).map(|_unit| ()),
        block_on(fs.mkdirp(&dir.path().join("d"), &c)),
        block_on(fs.remove(&p, &flat, &c)),
        block_on(fs.realpath(dir.path(), &c)).map(|_unit| ()),
        block_on(fs.rename(&p, &dir.path().join("f2"), &c)),
        block_on(fs.append_file(&p, b"x", &c)),
    ];
    for r in codes {
        assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    }
    assert!(list_dir(dir.path()).is_empty());
}

#[test]
fn maps_a_deadline_to_timeout() {
    let dir = tmp();
    let opts = CallOptions {
        timeout: Some(Duration::ZERO),
        ..CallOptions::default()
    };
    let e = block_on(OsFileSystem::new().read_file(&dir.path().join("x"), &opts)).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout);
}

/// A read that blocks until released (at most 5 s).
struct SlowRead(Arc<(Mutex<bool>, std::sync::Condvar)>);

impl FsOps for SlowRead {
    fn read_file(&self, _path: &Path) -> io::Result<Vec<u8>> {
        let (done, cv) = &*self.0;
        let guard = lock(done);
        let _ = cv.wait_timeout_while(guard, Duration::from_secs(5), |d| !*d);
        Ok(Vec::new())
    }
}

#[test]
fn aborts_an_in_flight_read() {
    let dir = tmp();
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let fs = fs_with(
        Platform::Linux,
        Arc::new(SlowRead(Arc::clone(&gate))),
        None,
        None,
    );
    let opts = CallOptions::default();
    let canceller = opts.cancel.clone();
    let (r, ()) = block_on(futures_lite::future::zip(
        fs.read_file(&dir.path().join("x"), &opts),
        async move {
            futures_lite::future::yield_now().await;
            canceller.cancel();
        },
    ));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    *lock(&gate.0) = true;
    gate.1.notify_all();
}

#[test]
fn debug_output_names_the_platform() {
    let fs = OsFileSystem::with_options(OsFileSystemOptions::default());
    assert!(format!("{fs:?}").contains("platform"));
    assert!(format!("{:?}", OsFileSystemOptions::default()).contains("retry"));
}
