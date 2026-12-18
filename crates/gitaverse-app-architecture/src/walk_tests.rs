use std::sync::Mutex;

use futures_lite::future::{block_on, poll_once, yield_now, zip};
use gitaverse_arch_detect::Budget;
use gitaverse_kernel::{CancellationToken, Message};
use gitaverse_testing::InMemoryFileSystem;
use proptest::prelude::*;

use super::*;
use crate::fs_tests::{Call, Gated, Jittery, Probe, io_error, port};
use crate::model::Wanted;

fn o() -> CallOptions {
    CallOptions::default()
}

fn quiet(_: Progress) {}

fn paths(w: &Walked) -> Vec<&str> {
    w.tree.iter().map(|t| t.path.as_ref()).collect()
}

fn walk_all(fs: &Arc<dyn FileSystemPort>, ignored: &[&str], limits: Limits) -> Walked {
    let ignored: BTreeSet<String> = ignored.iter().map(|s| (*s).to_owned()).collect();
    let meta = Slots::new(META_SLOTS);
    smol::block_on(walk(
        fs,
        Path::new("/repo"),
        &ignored,
        limits,
        &meta,
        &quiet,
        &o(),
    ))
    .unwrap()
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
    let w = walk_all(&port(&fs), &[], Limits::default());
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
    let w = walk_all(&port(&fs), &["out", "vendor/lib"], Limits::default());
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
    let w = walk_all(&port(&fs), &[], Limits::default());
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
        &port(&fs),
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
    let w = walk_all(&port(&fs), &[], Limits::default());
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
        &port(&fs),
        Path::new("/repo"),
        &BTreeSet::new(),
        Limits::default(),
        &Slots::new(META_SLOTS),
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
        &port(&fs),
        Path::new("/repo"),
        &BTreeSet::new(),
        Limits::default(),
        &Slots::new(META_SLOTS),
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
        &port(&fs),
        Path::new("/repo"),
        &BTreeSet::new(),
        Limits::default(),
        &Slots::new(META_SLOTS),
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

// ------------------------------------------------------------------ listing ahead

/// The walk of one folder at a time, as it was before the listings ran ahead, kept verbatim as
/// the reference of the property below.
async fn walk_one_at_a_time(
    fs: &dyn FileSystemPort,
    root: &Path,
    ignored: &BTreeSet<String>,
    limits: Limits,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Walked> {
    let mut out = Walked::default();
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new()));
    let (mut dirs, mut dirs_left, mut files_left, mut unreadable) = (0_u64, 0_u64, 0_u64, 0_u64);
    let mut reported = 0_usize;
    progress(Progress {
        phase: Phase::Listing,
        files: 0,
    });
    while let Some((dir, rel)) = queue.pop_front() {
        opts.cancel.check()?;
        if dirs >= limits.max_dirs {
            dirs_left += 1;
            continue;
        }
        dirs += 1;
        let entries = match fs.read_dir(&dir, opts).await {
            Ok(entries) => entries,
            Err(e) if rel.is_empty() => return Err(e),
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            // It disappeared while the walk ran.
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Err(e) => {
                tracing::debug!(path = %rel, code = %e.code(), "architecture: a folder cannot be read");
                unreadable += 1;
                continue;
            }
        };
        let mut entries: Vec<(String, FileKind)> = entries
            .into_iter()
            .filter_map(|e| e.name.into_string().ok().map(|name| (name, e.kind)))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let tagged = entries
            .iter()
            .any(|(name, kind)| name == CACHE_TAG && *kind == FileKind::File);
        if tagged && !rel.is_empty() {
            continue;
        }
        for (name, kind) in entries {
            match kind {
                FileKind::Directory => {
                    let path = child(&rel, &name);
                    if !skip_dir(&name) && !ignored.contains(&path) {
                        queue.push_back((dir.join(&name), path));
                    }
                }
                FileKind::File => {
                    if u64::try_from(out.tree.len()).unwrap_or(u64::MAX) >= limits.max_files {
                        files_left += 1;
                        continue;
                    }
                    out.tree.push(TreeEntry {
                        path: Arc::from(child(&rel, &name)),
                        size: None,
                    });
                }
                // A symbolic link is neither followed nor read; sockets and devices are no files.
                FileKind::Symlink | FileKind::Other => {}
            }
        }
        if out.tree.len() >= reported + PROGRESS_EVERY as usize {
            reported = out.tree.len();
            progress(Progress {
                phase: Phase::Listing,
                files: to_u32(reported),
            });
        }
    }
    out.tree.sort();
    progress(Progress {
        phase: Phase::Listing,
        files: to_u32(out.tree.len()),
    });
    if dirs_left > 0 {
        out.cuts.push(cut(
            "directories",
            format!(
                "{} directories is the limit ({} left out)",
                limits.max_dirs,
                count(dirs_left, "was", "were")
            ),
        ));
    }
    if files_left > 0 {
        out.cuts.push(cut(
            "files listed",
            format!(
                "{} files is the limit ({} left out)",
                limits.max_files,
                count(files_left, "file was", "files were")
            ),
        ));
    }
    if unreadable > 0 {
        out.cuts.push(cut(
            "unreadable directories",
            format!(
                "{} could not be read",
                count(unreadable, "directory", "directories")
            ),
        ));
    }
    Ok(out)
}

/// The names of the folders of the property below: plain ones, one `skip_dir` names and a
/// hidden one.
const FOLDERS: [&str; 6] = ["a", "b", "c", "lib", "node_modules", ".cache"];

/// The names of its files: texts and the cache tag.
const FILES: [&str; 4] = ["f0.txt", "f1.txt", "f2.txt", CACHE_TAG];

/// A tree of the property below: files (their folders, by index into [`FOLDERS`], and their
/// name, by index into [`FILES`]), folders that cannot be listed and folders git ignores.
#[derive(Debug, Clone)]
struct TreeSpec {
    files: Vec<(Vec<usize>, usize)>,
    unreadable: Vec<Vec<usize>>,
    ignored: Vec<Vec<usize>>,
}

fn folder_path(segments: &[usize]) -> String {
    segments
        .iter()
        .map(|&i| FOLDERS[i % FOLDERS.len()])
        .collect::<Vec<_>>()
        .join("/")
}

fn tree_spec() -> impl Strategy<Value = TreeSpec> {
    let segments = |min: usize| proptest::collection::vec(0..FOLDERS.len(), min..=4);
    (
        proptest::collection::vec((segments(0), 0..FILES.len()), 0..60),
        proptest::collection::vec(segments(1), 0..4),
        proptest::collection::vec(segments(1), 0..3),
    )
        .prop_map(|(files, unreadable, ignored)| TreeSpec {
            files,
            unreadable,
            ignored,
        })
}

/// A file system holding the tree of `spec` below `/repo`, and the folders git ignores.
fn seeded_tree(spec: &TreeSpec, seed: u64) -> (Arc<Jittery>, BTreeSet<String>) {
    let fs = Jittery::new(seed);
    fs.inner.seed_dir("/repo");
    for (segments, file) in &spec.files {
        let dir = folder_path(segments);
        let name = FILES[file % FILES.len()];
        let path = if dir.is_empty() {
            format!("/repo/{name}")
        } else {
            format!("/repo/{dir}/{name}")
        };
        fs.inner.seed_file(&path, "x");
    }
    for segments in &spec.unreadable {
        fs.fail(
            Call::List,
            &format!("/repo/{}", folder_path(segments)),
            io_error(false),
        );
    }
    let ignored = spec.ignored.iter().map(|s| folder_path(s)).collect();
    (fs, ignored)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Listing ahead, with any completion order and any number of slots, keeps the tree, the
    /// cuts, the progress and the folders listed (in order) of listing one folder at a time.
    #[test]
    fn listing_ahead_walks_as_listing_one_folder_at_a_time(
        spec in tree_spec(),
        max_dirs in 0_u64..30,
        max_files in 0_u64..50,
        seed in any::<u64>(),
        slots in 1_usize..20,
    ) {
        let limits = Limits { max_dirs, max_files };
        let (fs, ignored) = seeded_tree(&spec, seed);
        let expected_events = Mutex::new(Vec::new());
        let expected = smol::block_on(walk_one_at_a_time(
            fs.as_ref(),
            Path::new("/repo"),
            &ignored,
            limits,
            &|p: Progress| expected_events.lock().unwrap().push(p),
            &o(),
        ))
        .unwrap();
        let expected_listed = fs.paths(Call::List);

        let (fs, ignored) = seeded_tree(&spec, seed);
        let events = Mutex::new(Vec::new());
        let got = smol::block_on(walk(
            &port(&fs),
            Path::new("/repo"),
            &ignored,
            limits,
            &Slots::new(slots),
            &|p: Progress| events.lock().unwrap().push(p),
            &o(),
        ))
        .unwrap();
        prop_assert_eq!(got, expected);
        prop_assert_eq!(events.into_inner().unwrap(), expected_events.into_inner().unwrap());
        prop_assert_eq!(fs.paths(Call::List), expected_listed);
        prop_assert!(fs.most(Call::List) <= LIST_AHEAD.min(slots));
    }
}

/// A tree of 6 folders, each with 6 folders, each with 6 folders and a file in each (259
/// folders listed in all).
fn wide_tree(fs: &Jittery) {
    for a in 0..6 {
        for b in 0..6 {
            for c in 0..6 {
                fs.inner
                    .seed_file(&format!("/repo/d{a}/d{b}/d{c}/f.txt"), "x");
            }
        }
    }
}

fn walk_with(fs: &Arc<Jittery>, limits: Limits, slots: usize) -> Walked {
    smol::block_on(walk(
        &port(fs),
        Path::new("/repo"),
        &BTreeSet::new(),
        limits,
        &Slots::new(slots),
        &quiet,
        &o(),
    ))
    .unwrap()
}

#[test]
fn listings_in_flight_never_exceed_the_lookahead_or_the_slots() {
    let fs = Jittery::new(41);
    wide_tree(&fs);
    let w = walk_with(&fs, Limits::default(), 64);
    assert_eq!(w.tree.len(), 216);
    assert_eq!(fs.paths(Call::List).len(), 1 + 6 + 36 + 216);
    let most = fs.most(Call::List);
    assert!((2..=LIST_AHEAD).contains(&most), "{most} listings at once");

    let fs = Jittery::new(43);
    wide_tree(&fs);
    walk_with(&fs, Limits::default(), 4);
    let most = fs.most(Call::List);
    assert!((2..=4).contains(&most), "{most} listings at once");
}

#[test]
fn no_listing_starts_past_the_directory_limit() {
    let fs = Jittery::new(47);
    wide_tree(&fs);
    let w = walk_with(
        &fs,
        Limits {
            max_dirs: 5,
            max_files: MAX_FILES,
        },
        META_SLOTS,
    );
    assert_eq!(
        fs.paths(Call::List),
        [
            PathBuf::from("/repo"),
            PathBuf::from("/repo/d0"),
            PathBuf::from("/repo/d1"),
            PathBuf::from("/repo/d2"),
            PathBuf::from("/repo/d3"),
        ]
    );
    assert_eq!(
        w.cuts.first().map(|c| c.limit.as_ref()),
        Some("directories")
    );
}

#[test]
fn a_transient_listing_error_is_listed_once_more() {
    let fs = Jittery::new(53);
    fs.inner
        .seed([("/repo/a/x.txt", "x"), ("/repo/b/y.txt", "y")]);
    // Once: the second attempt lists it.
    fs.fail(Call::List, "/repo/a", io_error(true));
    // Twice: the folder could not be read.
    fs.fail(Call::List, "/repo/b", io_error(true));
    fs.fail(Call::List, "/repo/b", io_error(true));
    let w = walk_with(&fs, Limits::default(), META_SLOTS);
    assert_eq!(paths(&w), ["a/x.txt"]);
    let cuts: Vec<(&str, &str)> = w
        .cuts
        .iter()
        .map(|c| (c.limit.as_ref(), c.detail.as_ref()))
        .collect();
    assert_eq!(
        cuts,
        [("unreadable directories", "1 directory could not be read")]
    );
    // The root's own transient error gets one more attempt too.
    let fs = Jittery::new(59);
    fs.inner.seed([("/repo/a/x.txt", "x")]);
    fs.fail(Call::List, "/repo", io_error(true));
    let w = walk_with(&fs, Limits::default(), META_SLOTS);
    assert_eq!(paths(&w), ["a/x.txt"]);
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
    fs: &Arc<dyn FileSystemPort>,
    plan: &ReadPlan,
    max_total: u64,
    slots: usize,
    progress: &(dyn Fn(Progress) + Send + Sync),
    opts: &CallOptions,
) -> Result<Read> {
    let meta = Slots::new(slots);
    let reads = Slots::new(slots);
    let root = Path::new("/repo");
    smol::block_on(async {
        let seen = stat_planned(fs, root, plan, &meta, opts).await?;
        read(fs, root, plan, &seen, &reads, max_total, progress, opts).await
    })
}

/// [`stat_then_read_with`] with the service's slots.
fn stat_then_read(
    fs: &Arc<dyn FileSystemPort>,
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

fn read_plan(fs: &Arc<dyn FileSystemPort>, wanted: Vec<Wanted>, max_total: u64) -> Read {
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
        &port(&fs),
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
        &port(&fs),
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
    let r = stat_then_read(&port(&fs), &plan_of(want), 1_105, &record, &o()).unwrap();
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
        &port(&fs),
        Path::new("/repo"),
        &plan,
        &Slots::new(1),
        &o(),
    ))
    .unwrap();
    token.cancel();
    let e = smol::block_on(read(
        &port(&fs),
        Path::new("/repo"),
        &plan,
        &seen,
        &Slots::new(1),
        10,
        &quiet,
        &CallOptions::with_cancel(token.clone()),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(fs.reads(), Vec::<PathBuf>::new(), "nothing was read");
    let e = stat_then_read(
        &port(&fs),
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
            &port(&fs),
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
    let r = stat_then_read_with(&port(&fs), &plan, u64::MAX, 4, &quiet, &o()).unwrap();
    assert_eq!(r.files.len(), 100);
    let most = fs.most(Call::Read);
    assert!((2..=4).contains(&most), "{most} reads at once");
}

#[test]
fn stats_in_flight_never_exceed_the_meta_slots() {
    let fs = Jittery::new(11);
    let plan = ten_byte_files(&fs, 100);
    let r = stat_then_read_with(&port(&fs), &plan, u64::MAX, 4, &quiet, &o()).unwrap();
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
    let r = stat_then_read(&port(&fs), &plan, 1_105, &quiet, &o()).unwrap();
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
        &port(&fs),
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
        &port(&fs),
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
        &port(&fs),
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

#[test]
fn a_folder_whose_name_only_starts_like_xcodes_build_folder_is_walked() {
    let fs = Probe::new();
    fs.inner.seed([
        (
            "/repo/DerivedData-gestures/SourcePackages/package.json",
            "{}",
        ),
        ("/repo/DerivedDataService/package.json", "{}"),
        ("/repo/ingest/package.json", "{}"),
    ]);
    let w = walk_all(&port(&fs), &[], Limits::default());
    assert_eq!(
        paths(&w),
        ["DerivedDataService/package.json", "ingest/package.json"]
    );
}

// ------------------------------------------------------------------ slow reads, two scans, Stop

/// `n` text files of 10 bytes below `root` in `fs` and the plan that reads them all, in order.
fn ten_byte_files_below(fs: &InMemoryFileSystem, root: &str, n: usize) -> ReadPlan {
    let files: Vec<(String, &str)> = (0..n)
        .map(|i| (format!("{root}/f{i:03}.ts"), "0123456789"))
        .collect();
    fs.seed(files);
    plan_of(
        (0..n)
            .map(|i| wanted(&format!("f{i:03}.ts"), FileRole::Source, 1024))
            .collect(),
    )
}

/// What the stats of `plan` below `root` find.
fn stats_below(fs: &Arc<dyn FileSystemPort>, root: &str, plan: &ReadPlan) -> Vec<Seen> {
    block_on(stat_planned(
        fs,
        Path::new(root),
        plan,
        &Slots::new(4),
        &o(),
    ))
    .unwrap()
}

/// Gives way until `done` holds, at most `most` times; answers whether it held.
async fn until(mut done: impl FnMut() -> bool, most: usize) -> bool {
    for _ in 0..most {
        if done() {
            return true;
        }
        yield_now().await;
    }
    done()
}

#[test]
fn a_slow_read_at_the_front_does_not_stop_the_reads_behind_it() {
    // The first planned file is a slow download; the 499 behind it answer at once.
    let fs = Gated::closed_for(&["/repo/f000.ts"]);
    let plan = ten_byte_files_below(&fs.inner, "/repo", 500);
    let port = port(&fs);
    let seen = stats_below(&port, "/repo", &plan);
    let slots = Slots::new(4);
    let (got, all_behind) = block_on(zip(
        read(
            &port,
            Path::new("/repo"),
            &plan,
            &seen,
            &slots,
            u64::MAX,
            &quiet,
            &o(),
        ),
        async {
            // While the first read waits, the other three slots read every file behind it.
            let all_behind = until(|| fs.reads().len() == 500, 100_000).await;
            fs.open();
            all_behind
        },
    ));
    assert!(
        all_behind,
        "{} files were read while the first one waited",
        fs.reads().len()
    );
    let got = got.unwrap();
    assert_eq!(got.files.len(), 500);
    assert_eq!(
        got.files.first().map(|f| f.path.as_ref()),
        Some("f000.ts"),
        "decided in plan order"
    );
    assert!(fs.most() <= 4, "{} reads at once", fs.most());
}

#[test]
fn two_scans_share_the_slots_and_a_small_one_is_not_kept_waiting_by_a_large_one() {
    let fs = Jittery::new(31);
    let large = ten_byte_files_below(&fs.inner, "/large", 400);
    let small = ten_byte_files_below(&fs.inner, "/small", 8);
    let port = port(&fs);
    let large_seen = stats_below(&port, "/large", &large);
    let small_seen = stats_below(&port, "/small", &small);
    let calls_before = fs.calls().len();
    let slots = Slots::new(4);
    let (a, b) = block_on(zip(
        read(
            &port,
            Path::new("/large"),
            &large,
            &large_seen,
            &slots,
            u64::MAX,
            &quiet,
            &o(),
        ),
        read(
            &port,
            Path::new("/small"),
            &small,
            &small_seen,
            &slots,
            u64::MAX,
            &quiet,
            &o(),
        ),
    ));
    assert_eq!((a.unwrap().files.len(), b.unwrap().files.len()), (400, 8));
    let reads: Vec<PathBuf> = fs
        .calls()
        .into_iter()
        .skip(calls_before)
        .filter(|(c, _)| *c == Call::Read)
        .map(|(_, p)| p)
        .collect();
    let last_small = reads.iter().rposition(|p| p.starts_with("/small")).unwrap();
    let large_before = reads
        .get(..last_small)
        .unwrap_or_default()
        .iter()
        .filter(|p| p.starts_with("/large"))
        .count();
    // Freed permits go to the two scans in turn: the small scan's eight reads are made among
    // the large scan's first ones, not after its reading drained.
    assert!(
        large_before <= 24,
        "{large_before} reads of the large scan came before the small scan's last"
    );
    assert!(fs.most(Call::Read) <= 4);
}

#[test]
fn reads_cut_short_by_stop_keep_their_slots_until_they_end() {
    // Every read is a download that ends only when the gate opens.
    let fs = Gated::all_closed();
    let plan = ten_byte_files_below(&fs.inner, "/repo", 100);
    let port = port(&fs);
    let seen = stats_below(&port, "/repo", &plan);
    let slots = Slots::new(4);
    let root = Path::new("/repo");
    // Four rounds of reading, then Stop while the reads wait, as quick Refresh clicks on a
    // folder in a cloud drive do.
    for round in 0..4 {
        let token = CancellationToken::new();
        let opts = CallOptions::with_cancel(token.clone());
        let mut reading = Box::pin(read(
            &port,
            root,
            &plan,
            &seen,
            &slots,
            u64::MAX,
            &quiet,
            &opts,
        ));
        for _ in 0..10 {
            assert!(block_on(poll_once(&mut reading)).is_none());
        }
        token.cancel();
        let e = block_on(reading).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Cancelled, "round {round}");
        assert_eq!(
            fs.in_flight(),
            4,
            "round {round}: the first four still download"
        );
    }
    // Stop answered at once, but the four downloads keep their slots: no later round started
    // a read.
    assert_eq!(fs.reads().len(), 4);
    assert_eq!(slots.kept(), 4);
    assert_eq!(slots.free(), 0);
    // The downloads end; a new scan reads every file, never more than four at once.
    fs.open();
    let got = block_on(read(
        &port,
        root,
        &plan,
        &seen,
        &slots,
        u64::MAX,
        &quiet,
        &o(),
    ))
    .unwrap();
    assert_eq!(got.files.len(), 100);
    assert_eq!(fs.most(), 4);
    assert_eq!(slots.kept(), 0);
    assert_eq!(slots.free(), 4);
}

/// A waker that counts its wakes.
#[derive(Default)]
struct Wakes(std::sync::atomic::AtomicUsize);

impl std::task::Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn stop_wakes_a_scan_that_waits_for_a_slot_kept_calls_hold() {
    let fs = Gated::all_closed();
    let plan = ten_byte_files_below(&fs.inner, "/repo", 20);
    let port = port(&fs);
    let seen = stats_below(&port, "/repo", &plan);
    let slots = Slots::new(2);
    let root = Path::new("/repo");
    // A first scan's two reads are cut short by Stop and keep both slots.
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let mut first = Box::pin(read(
        &port,
        root,
        &plan,
        &seen,
        &slots,
        u64::MAX,
        &quiet,
        &opts,
    ));
    assert!(block_on(poll_once(&mut first)).is_none());
    token.cancel();
    assert!(block_on(first).is_err());
    assert_eq!(slots.kept(), 2);
    // A second scan waits for a slot, which no call of its own will free: Stop must wake it.
    let token = CancellationToken::new();
    let opts = CallOptions::with_cancel(token.clone());
    let mut second = Box::pin(read(
        &port,
        root,
        &plan,
        &seen,
        &slots,
        u64::MAX,
        &quiet,
        &opts,
    ));
    let wakes = Arc::new(Wakes::default());
    let waker = std::task::Waker::from(Arc::clone(&wakes));
    let mut cx = Context::from_waker(&waker);
    assert!(second.as_mut().poll(&mut cx).is_pending());
    let before = wakes.0.load(std::sync::atomic::Ordering::SeqCst);
    token.cancel();
    assert!(
        wakes.0.load(std::sync::atomic::Ordering::SeqCst) > before,
        "Stop woke the scan"
    );
    match second.as_mut().poll(&mut cx) {
        Poll::Ready(Err(e)) => assert_eq!(e.code(), ErrorCode::Cancelled),
        other => panic!("{:?}", other.map(|r| r.map(|read| read.files.len()))),
    }
    assert_eq!(fs.reads().len(), 2, "the second scan made no read");
}
