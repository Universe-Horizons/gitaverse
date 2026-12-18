use std::sync::Mutex;

use gitaverse_arch_detect::Budget;
use gitaverse_kernel::{CancellationToken, Message};
use proptest::prelude::*;

use super::*;
use crate::fs_tests::{Call, Jittery, Probe, io_error};
use crate::model::Wanted;

fn o() -> CallOptions {
    CallOptions::default()
}

fn quiet(_: Progress) {}

fn paths(w: &Walked) -> Vec<&str> {
    w.tree.iter().map(|t| t.path.as_ref()).collect()
}

fn walk_all(fs: &dyn FileSystemPort, ignored: &[&str], limits: Limits) -> Walked {
    let ignored: BTreeSet<String> = ignored.iter().map(|s| (*s).to_owned()).collect();
    smol::block_on(walk(fs, Path::new("/repo"), &ignored, limits, &quiet, &o())).unwrap()
}

#[test]
fn the_walk_never_enters_a_folder_skip_dir_names() {
    let fs = Probe::new();
    fs.inner.seed([
        ("/repo/package.json", "{}"),
        ("/repo/.github/workflows/ci.yml", "on: push"),
        ("/repo/.docker/Dockerfile", "FROM x"),
        ("/repo/src/index.ts", "x"),
        ("/repo/.git/config", "x"),
        ("/repo/node_modules/a/package.json", "{}"),
        ("/repo/target/debug/x", "x"),
        ("/repo/target.nosync/debug/x", "x"),
        ("/repo/__pycache__/a.pyc", "x"),
        ("/repo/site-packages/a.py", "x"),
        ("/repo/venv/a.py", "x"),
        ("/repo/.venv/a.py", "x"),
        ("/repo/Pods/a", "x"),
        ("/repo/DerivedData/a", "x"),
        (
            "/repo/DerivedData-gestures/SourcePackages/checkouts/nio/docker/Dockerfile",
            "FROM swift",
        ),
        ("/repo/bower_components/a", "x"),
        ("/repo/.idea/a.xml", "x"),
        ("/repo/src/node_modules/b/package.json", "{}"),
    ]);
    let w = walk_all(fs.as_ref(), &[], Limits::default());
    assert_eq!(
        paths(&w),
        [
            ".docker/Dockerfile",
            ".github/workflows/ci.yml",
            "package.json",
            "src/index.ts"
        ]
    );
    assert_eq!(w.cuts, Vec::<Cut>::new());
    let entered = fs.reads();
    assert_eq!(
        entered,
        [
            PathBuf::from("/repo"),
            PathBuf::from("/repo/.docker"),
            PathBuf::from("/repo/.github"),
            PathBuf::from("/repo/src"),
            PathBuf::from("/repo/.github/workflows"),
        ]
    );
}

#[test]
fn a_folder_with_the_cache_tag_and_an_ignored_folder_are_never_entered() {
    let fs = Probe::new();
    fs.inner.seed([
        ("/repo/package.json", "{}"),
        (
            "/repo/build/CACHEDIR.TAG",
            "Signature: 8a477f597d28d172789f06886806bc55",
        ),
        ("/repo/build/inner/package.json", "{}"),
        ("/repo/out/package.json", "{}"),
        (
            "/repo/keep/CACHEDIR.TAG/note.txt",
            "a folder of that name is no tag",
        ),
        ("/repo/vendor/lib/package.json", "{}"),
    ]);
    let w = walk_all(fs.as_ref(), &["out", "vendor/lib"], Limits::default());
    assert_eq!(paths(&w), ["keep/CACHEDIR.TAG/note.txt", "package.json"]);
    let entered = fs.reads();
    assert!(!entered.contains(&PathBuf::from("/repo/build/inner")));
    assert!(!entered.contains(&PathBuf::from("/repo/out")));
    assert!(!entered.contains(&PathBuf::from("/repo/vendor/lib")));
}

#[test]
fn symbolic_links_to_folders_and_to_files_are_neither_followed_nor_listed() {
    let fs = Probe::new();
    fs.inner.seed([
        ("/repo/package.json", "{}"),
        ("/elsewhere/app/package.json", "{}"),
        ("/elsewhere/Dockerfile", "FROM x"),
    ]);
    fs.inner.symlink("/repo/app", "/elsewhere/app");
    fs.inner
        .symlink("/repo/Dockerfile", "/elsewhere/Dockerfile");
    fs.inner.symlink("/repo/loop", "/repo");
    let w = walk_all(fs.as_ref(), &[], Limits::default());
    assert_eq!(paths(&w), ["package.json"]);
    assert_eq!(fs.reads(), [PathBuf::from("/repo")]);
}

#[test]
fn the_budgets_of_the_walk_are_cuts() {
    let fs = Probe::new();
    fs.inner.seed([
        ("/repo/a.txt", "x"),
        ("/repo/b.txt", "x"),
        ("/repo/one/c.txt", "x"),
        ("/repo/one/d.txt", "x"),
        ("/repo/two/e.txt", "x"),
        ("/repo/three/f.txt", "x"),
    ]);
    let w = walk_all(
        fs.as_ref(),
        &[],
        Limits {
            max_dirs: 2,
            max_files: 3,
        },
    );
    assert_eq!(paths(&w), ["a.txt", "b.txt", "one/c.txt"]);
    let limits: Vec<&str> = w.cuts.iter().map(|c| c.limit.as_ref()).collect();
    assert_eq!(limits, ["directories", "files listed"]);
    assert_eq!(
        w.cuts.first().map(|c| c.detail.as_ref()),
        Some("2 directories is the limit (2 were left out)")
    );
    assert_eq!(
        w.cuts.get(1).map(|c| c.detail.as_ref()),
        Some("3 files is the limit (1 file was left out)")
    );
}

#[test]
fn an_unreadable_folder_is_skipped_and_counted_and_a_vanished_one_is_skipped() {
    let fs = Probe::new();
    fs.inner.seed([
        ("/repo/package.json", "{}"),
        ("/repo/locked/package.json", "{}"),
        ("/repo/open/package.json", "{}"),
    ]);
    fs.unreadable("/repo/locked");
    let w = walk_all(fs.as_ref(), &[], Limits::default());
    assert_eq!(paths(&w), ["open/package.json", "package.json"]);
    assert_eq!(w.cuts.len(), 1);
    assert_eq!(
        w.cuts
            .first()
            .map(|c| (c.limit.as_ref(), c.detail.as_ref())),
        Some(("unreadable directories", "1 directory could not be read"))
    );

    // The root itself must be readable.
    let fs = Probe::new();
    fs.inner.seed_dir("/repo");
    fs.unreadable("/repo");
    let e = smol::block_on(walk(
        fs.as_ref(),
        Path::new("/repo"),
        &BTreeSet::new(),
        Limits::default(),
        &quiet,
        &o(),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Io);
}

#[test]
fn the_walk_checks_cancellation_per_folder() {
    let fs = Probe::new();
    fs.inner
        .seed([("/repo/a/x.txt", "x"), ("/repo/b/y.txt", "y")]);
    let token = CancellationToken::new();
    fs.cancel_on("/repo", token.clone());
    let e = smol::block_on(walk(
        fs.as_ref(),
        Path::new("/repo"),
        &BTreeSet::new(),
        Limits::default(),
        &quiet,
        &CallOptions::with_cancel(token),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(fs.reads(), [PathBuf::from("/repo")]);
}

#[test]
fn the_walk_reports_the_files_it_listed() {
    let fs = Probe::new();
    let files: Vec<(String, &str)> = (0..120)
        .map(|i| (format!("/repo/d{}/f{i}.txt", i / 40), "x"))
        .collect();
    fs.inner.seed(files);
    let seen = Mutex::new(Vec::new());
    let record = |p: Progress| seen.lock().unwrap().push(p);
    let w = smol::block_on(walk(
        fs.as_ref(),
        Path::new("/repo"),
        &BTreeSet::new(),
        Limits::default(),
        &record,
        &o(),
    ))
    .unwrap();
    assert_eq!(w.tree.len(), 120);
    let seen = seen.into_inner().unwrap();
    assert!(seen.iter().all(|p| p.phase == Phase::Listing));
    let counts: Vec<u32> = seen.iter().map(|p| p.files).collect();
    assert_eq!(counts, [0, 80, 120]);
}

fn wanted(path: &str, role: FileRole, max_bytes: u64) -> Wanted {
    Wanted {
        path: Arc::from(path),
        role,
        max_bytes,
    }
}

/// Stats the files of `plan` below `/repo`, then reads them, `slots` stats and `slots` reads at
/// once.
fn stat_then_read_with(
    fs: &dyn FileSystemPort,
    plan: &ReadPlan,
    max_total: u64,
    slots: usize,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Read> {
    let meta = Semaphore::new(slots);
    let reads = Semaphore::new(slots);
    let root = Path::new("/repo");
    smol::block_on(async {
        let seen = stat_planned(fs, root, plan, &meta, opts).await?;
        read(fs, root, plan, &seen, &reads, max_total, progress, opts).await
    })
}

/// [`stat_then_read_with`] with the service's slots.
fn stat_then_read(
    fs: &dyn FileSystemPort,
    plan: &ReadPlan,
    max_total: u64,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Read> {
    stat_then_read_with(fs, plan, max_total, READ_SLOTS, progress, opts)
}

fn plan_of(wanted: Vec<Wanted>) -> ReadPlan {
    ReadPlan {
        wanted,
        ..ReadPlan::default()
    }
}

fn read_plan(fs: &dyn FileSystemPort, wanted: Vec<Wanted>, max_total: u64) -> Read {
    stat_then_read(fs, &plan_of(wanted), max_total, &quiet, &o()).unwrap()
}

#[test]
fn binary_oversized_unreadable_and_vanished_files_are_not_read() {
    let fs = Probe::new();
    fs.inner.seed([
        ("/repo/package.json", b"{\"name\":\"shop\"}".as_slice()),
        ("/repo/logo.ts", b"GIF89a\0\0binary".as_slice()),
        ("/repo/big.ts", [b'x'; 64].as_slice()),
        ("/repo/locked.ts", b"x".as_slice()),
    ]);
    fs.inner.seed_dir("/repo/folder.ts");
    fs.unreadable("/repo/locked.ts");
    let r = read_plan(
        fs.as_ref(),
        vec![
            wanted("package.json", FileRole::Manifest, 1024),
            wanted("logo.ts", FileRole::Source, 1024),
            wanted("big.ts", FileRole::Source, 32),
            wanted("locked.ts", FileRole::Source, 1024),
            wanted("gone.ts", FileRole::Source, 1024),
            wanted("folder.ts", FileRole::Source, 1024),
        ],
        Budget::default().max_total_bytes,
    );
    let read: Vec<&str> = r.files.iter().map(|f| f.path.as_ref()).collect();
    assert_eq!(read, ["package.json"]);
    assert_eq!(
        r.files.first().map(|f| f.text.as_ref()),
        Some("{\"name\":\"shop\"}")
    );
    let cuts: Vec<(&str, &str)> = r
        .cuts
        .iter()
        .map(|c| (c.limit.as_ref(), c.detail.as_ref()))
        .collect();
    assert_eq!(
        cuts,
        [
            ("bytes per file", "1 file was over the size limit"),
            ("binary files", "1 file was binary and not read"),
            ("unreadable files", "1 file could not be read"),
        ]
    );
}

#[test]
fn env_files_are_reduced_to_names_before_they_are_stored() {
    let fs = Probe::new();
    fs.inner.seed([(
        "/repo/.env",
        "# local\nAPI_TOKEN=placeholder-value\nexport PORT=placeholder-value\n",
    )]);
    let r = read_plan(
        fs.as_ref(),
        vec![wanted(".env", FileRole::EnvNames, 1024)],
        1024,
    );
    assert_eq!(
        r.files.first().map(|f| f.text.as_ref()),
        Some("\nAPI_TOKEN=\nPORT=\n")
    );
    assert_eq!(r.cuts, Vec::<Cut>::new());
}

#[test]
fn the_bytes_in_all_stay_within_the_budget_and_reading_reports_every_50_files() {
    let fs = Probe::new();
    let files: Vec<(String, &str)> = (0..120)
        .map(|i| (format!("/repo/f{i:03}.ts"), "0123456789"))
        .collect();
    fs.inner.seed(files);
    let want: Vec<Wanted> = (0..120)
        .map(|i| wanted(&format!("f{i:03}.ts"), FileRole::Source, 1024))
        .collect();
    let seen = Mutex::new(Vec::new());
    let record = |p: Progress| seen.lock().unwrap().push(p.files);
    let r = stat_then_read(fs.as_ref(), &plan_of(want), 1_105, &record, &o()).unwrap();
    assert_eq!(r.files.len(), 110);
    assert_eq!(seen.into_inner().unwrap(), [50, 100, 110]);
    assert_eq!(
        r.cuts
            .first()
            .map(|c| (c.limit.as_ref(), c.detail.as_ref())),
        Some((
            "bytes in all",
            "1105 bytes is the limit (10 files were left out)"
        ))
    );
}

#[test]
fn reading_checks_cancellation_per_file() {
    let fs = Probe::new();
    fs.inner.seed([("/repo/a.ts", "x")]);
    let token = CancellationToken::new();
    let plan = plan_of(vec![wanted("a.ts", FileRole::Source, 10)]);
    let seen = smol::block_on(stat_planned(
        fs.as_ref(),
        Path::new("/repo"),
        &plan,
        &Semaphore::new(1),
        &o(),
    ))
    .unwrap();
    token.cancel();
    let e = smol::block_on(read(
        fs.as_ref(),
        Path::new("/repo"),
        &plan,
        &seen,
        &Semaphore::new(1),
        10,
        &quiet,
        &CallOptions::with_cancel(token.clone()),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(fs.reads(), Vec::<PathBuf>::new(), "nothing was read");
    let e = stat_then_read(
        fs.as_ref(),
        &plan,
        10,
        &quiet,
        &CallOptions::with_cancel(token),
    )
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

// ------------------------------------------------------------------ reading ahead

/// The reading of one file at a time, as it was before the reads ran ahead, kept verbatim as
/// the reference of the property below: each file is stat-ed, then read, in plan order.
async fn one_at_a_time(
    fs: &dyn FileSystemPort,
    root: &Path,
    plan: &ReadPlan,
    max_total_bytes: u64,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Read> {
    let mut out = Read::default();
    let mut tally = Tally::default();
    for w in &plan.wanted {
        opts.cancel.check()?;
        let mut path = root.to_path_buf();
        path.extend(w.path.split('/'));
        let stat = match fs.stat(&path, opts).await {
            Ok(Some(stat)) => stat,
            Ok(None) => continue,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(_) => {
                tally.unreadable += 1;
                continue;
            }
        };
        if stat.kind != FileKind::File {
            continue;
        }
        if stat.size > w.max_bytes {
            tally.too_long += 1;
            continue;
        }
        if tally.over(stat.size, max_total_bytes) {
            continue;
        }
        let bytes = match fs.read_file(&path, opts).await {
            Ok(bytes) => bytes,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Err(e) => {
                tracing::debug!(path = %w.path, code = %e.code(), "architecture: a file cannot be read");
                tally.unreadable += 1;
                continue;
            }
        };
        // The file may have grown since it was stat-ed.
        let bytes = bytes
            .get(..usize::try_from(w.max_bytes).unwrap_or(usize::MAX))
            .unwrap_or(&bytes);
        if tally.keep(w, bytes, &mut out.files) {
            report_reading(out.files.len(), progress);
        }
    }
    report_read(out.files.len(), progress);
    out.cuts = tally.cuts(max_total_bytes);
    Ok(out)
}

/// One planned file of the property below.
#[derive(Debug, Clone)]
enum Planned {
    /// A text of this many bytes.
    Text(usize),
    /// Binary content of this many bytes (a NUL byte first).
    Binary(usize),
    /// Nothing at its path.
    Missing,
    /// A folder at its path.
    Folder,
    /// Its stat fails (not a transient error).
    StatFails,
    /// A text of this many bytes whose read fails (not a transient error).
    ReadFails(usize),
    /// A text of this many bytes that is gone when it is read.
    Vanishes(usize),
    /// A text whose stat says the first number of bytes and whose read finds the second more.
    Grew(usize, usize),
}

fn planned_file() -> impl Strategy<Value = Planned> {
    prop_oneof![
        6 => (0_usize..80).prop_map(Planned::Text),
        1 => (1_usize..60).prop_map(Planned::Binary),
        1 => Just(Planned::Missing),
        1 => Just(Planned::Folder),
        1 => Just(Planned::StatFails),
        1 => (0_usize..40).prop_map(Planned::ReadFails),
        1 => (0_usize..40).prop_map(Planned::Vanishes),
        1 => (0_usize..40, 1_usize..60).prop_map(|(n, more)| Planned::Grew(n, more)),
    ]
}

fn role() -> impl Strategy<Value = FileRole> {
    prop_oneof![
        Just(FileRole::Manifest),
        Just(FileRole::Deployment),
        Just(FileRole::EnvNames),
        Just(FileRole::Source),
    ]
}

/// `n` bytes of text that differ from file to file, in lines of `NAME=value` pairs.
fn text(i: usize, n: usize) -> Vec<u8> {
    let line = format!("KEY_{i}=value-{i}\n");
    line.bytes().cycle().take(n).collect()
}

fn not_found() -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("testing.jittery.gone", "It is gone."),
    )
}

/// A file system holding the files of `spec` below `/repo` (`f000.txt`, ...) and the plan that
/// reads them in that order, each with its role and limit.
fn seeded(spec: &[(Planned, FileRole, u64)], seed: u64) -> (Arc<Jittery>, ReadPlan) {
    let fs = Jittery::new(seed);
    fs.inner.seed_dir("/repo");
    let mut want = Vec::new();
    for (i, (planned, role, max_bytes)) in spec.iter().enumerate() {
        let rel = format!("f{i:03}.txt");
        let path = format!("/repo/{rel}");
        match planned {
            Planned::Text(n) => fs.inner.seed_file(&path, text(i, *n)),
            Planned::Binary(n) => {
                let mut bytes = text(i, *n);
                if let Some(first) = bytes.first_mut() {
                    *first = 0;
                }
                fs.inner.seed_file(&path, bytes);
            }
            Planned::Missing => {}
            Planned::Folder => fs.inner.seed_dir(&path),
            Planned::StatFails => {
                fs.inner.seed_file(&path, text(i, 3));
                fs.fail(Call::Stat, &path, io_error(false));
            }
            Planned::ReadFails(n) => {
                fs.inner.seed_file(&path, text(i, *n));
                fs.fail(Call::Read, &path, io_error(false));
            }
            Planned::Vanishes(n) => {
                fs.inner.seed_file(&path, text(i, *n));
                fs.fail(Call::Read, &path, not_found());
            }
            Planned::Grew(n, more) => {
                fs.inner.seed_file(&path, text(i, n + more));
                fs.stat_size(&path, u64::try_from(*n).unwrap());
            }
        }
        want.push(wanted(&rel, *role, *max_bytes));
    }
    (fs, plan_of(want))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Reading ahead, with any completion order and any number of slots, keeps the files, the
    /// cuts and the progress of reading one file at a time.
    #[test]
    fn reading_ahead_decides_as_reading_one_file_at_a_time(
        spec in proptest::collection::vec((planned_file(), role(), 4_u64..64), 0..80),
        max_total in 0_u64..3_000,
        seed in any::<u64>(),
        slots in 1_usize..6,
    ) {
        let (fs, plan) = seeded(&spec, seed);
        let expected_events = Mutex::new(Vec::new());
        let expected = smol::block_on(one_at_a_time(
            fs.as_ref(),
            Path::new("/repo"),
            &plan,
            max_total,
            &|p: Progress| expected_events.lock().unwrap().push(p),
            &o(),
        ))
        .unwrap();

        let (fs, plan) = seeded(&spec, seed);
        let events = Mutex::new(Vec::new());
        let got = stat_then_read_with(
            fs.as_ref(),
            &plan,
            max_total,
            slots,
            &|p: Progress| events.lock().unwrap().push(p),
            &o(),
        )
        .unwrap();
        prop_assert_eq!(&got.files, &expected.files);
        prop_assert_eq!(&got.cuts, &expected.cuts);
        prop_assert_eq!(events.into_inner().unwrap(), expected_events.into_inner().unwrap());
        prop_assert!(fs.most(Call::Read) <= slots);
        prop_assert!(fs.most(Call::Stat) <= slots);
    }
}

/// `n` text files of 10 bytes below `/repo` and the plan that reads them all.
fn ten_byte_files(fs: &Jittery, n: usize) -> ReadPlan {
    let files: Vec<(String, &str)> = (0..n)
        .map(|i| (format!("/repo/f{i:03}.ts"), "0123456789"))
        .collect();
    fs.inner.seed(files);
    plan_of(
        (0..n)
            .map(|i| wanted(&format!("f{i:03}.ts"), FileRole::Source, 1024))
            .collect(),
    )
}

#[test]
fn reads_in_flight_never_exceed_the_slots() {
    let fs = Jittery::new(7);
    let plan = ten_byte_files(&fs, 100);
    let r = stat_then_read_with(fs.as_ref(), &plan, u64::MAX, 4, &quiet, &o()).unwrap();
    assert_eq!(r.files.len(), 100);
    let most = fs.most(Call::Read);
    assert!((2..=4).contains(&most), "{most} reads at once");
}

#[test]
fn stats_in_flight_never_exceed_the_meta_slots() {
    let fs = Jittery::new(11);
    let plan = ten_byte_files(&fs, 100);
    let r = stat_then_read_with(fs.as_ref(), &plan, u64::MAX, 4, &quiet, &o()).unwrap();
    assert_eq!(r.files.len(), 100);
    let most = fs.most(Call::Stat);
    assert!((2..=4).contains(&most), "{most} stats at once");
    // Every stat came before the first read.
    let calls = fs.calls();
    let first_read = calls.iter().position(|(c, _)| *c == Call::Read).unwrap();
    assert!(calls[first_read..].iter().all(|(c, _)| *c == Call::Read));
}

#[test]
fn no_read_starts_for_a_file_the_bytes_in_all_leave_out() {
    let fs = Jittery::new(13);
    let plan = ten_byte_files(&fs, 120);
    let r = stat_then_read(fs.as_ref(), &plan, 1_105, &quiet, &o()).unwrap();
    assert_eq!(r.files.len(), 110);
    let read: Vec<PathBuf> = fs.paths(Call::Read);
    let kept: Vec<PathBuf> = r
        .files
        .iter()
        .map(|f| Path::new("/repo").join(&*f.path))
        .collect();
    assert_eq!(read, kept, "exactly the files kept were read");
}

#[test]
fn a_stop_while_reads_are_in_flight_returns_cancelled_and_starts_no_more() {
    let fs = Jittery::new(17);
    let plan = ten_byte_files(&fs, 60);
    let token = CancellationToken::new();
    fs.cancel_on_read(3, token.clone());
    let e = stat_then_read(
        fs.as_ref(),
        &plan,
        u64::MAX,
        &quiet,
        &CallOptions::with_cancel(token),
    )
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    let calls = fs.calls();
    let reads = calls.iter().filter(|(c, _)| *c == Call::Read).count();
    assert_eq!(reads, 3);
    assert_eq!(
        calls.last().map(|(c, _)| *c),
        Some(Call::Read),
        "no call was made after the third read"
    );
}

#[test]
fn a_transient_error_is_stat_ed_or_read_once_more() {
    let fs = Jittery::new(19);
    fs.inner.seed([
        ("/repo/a.ts", "aaa"),
        ("/repo/b.ts", "bbb"),
        ("/repo/c.ts", "ccc"),
        ("/repo/d.ts", "ddd"),
    ]);
    // Once: the second attempt succeeds.
    fs.fail(Call::Read, "/repo/a.ts", io_error(true));
    fs.fail(Call::Stat, "/repo/c.ts", io_error(true));
    // Twice: the file could not be read.
    fs.fail(Call::Read, "/repo/b.ts", io_error(true));
    fs.fail(Call::Read, "/repo/b.ts", io_error(true));
    fs.fail(Call::Stat, "/repo/d.ts", io_error(true));
    fs.fail(Call::Stat, "/repo/d.ts", io_error(true));
    let r = read_plan(
        fs.as_ref(),
        ["a.ts", "b.ts", "c.ts", "d.ts"]
            .iter()
            .map(|p| wanted(p, FileRole::Source, 1024))
            .collect(),
        u64::MAX,
    );
    let kept: Vec<(&str, &str)> = r
        .files
        .iter()
        .map(|f| (f.path.as_ref(), f.text.as_ref()))
        .collect();
    assert_eq!(kept, [("a.ts", "aaa"), ("c.ts", "ccc")]);
    let cuts: Vec<(&str, &str)> = r
        .cuts
        .iter()
        .map(|c| (c.limit.as_ref(), c.detail.as_ref()))
        .collect();
    assert_eq!(cuts, [("unreadable files", "2 files could not be read")]);
    let reads = fs.paths(Call::Read);
    let count = |p: &str| reads.iter().filter(|r| r.as_path() == Path::new(p)).count();
    assert_eq!(
        (
            count("/repo/a.ts"),
            count("/repo/b.ts"),
            count("/repo/d.ts")
        ),
        (2, 2, 0)
    );
    let stats = fs.paths(Call::Stat);
    assert_eq!(
        stats
            .iter()
            .filter(|p| p.as_path() == Path::new("/repo/d.ts"))
            .count(),
        2
    );
}

#[test]
fn a_file_that_grew_after_its_stat_is_kept_cut_at_its_limit() {
    let fs = Jittery::new(23);
    let content: String = "0123456789".repeat(10);
    fs.inner.seed([("/repo/grew.ts", content.as_str())]);
    fs.stat_size("/repo/grew.ts", 10);
    let r = read_plan(
        fs.as_ref(),
        vec![wanted("grew.ts", FileRole::Source, 32)],
        u64::MAX,
    );
    assert_eq!(
        r.files.first().map(|f| f.text.len()),
        Some(32),
        "the first 32 bytes are kept, as before"
    );
    assert_eq!(r.cuts, Vec::<Cut>::new());
}
