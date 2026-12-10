use std::sync::Mutex;

use gitaverse_arch_detect::Budget;
use gitaverse_kernel::CancellationToken;

use super::*;
use crate::fs_tests::Probe;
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

fn read_plan(fs: &dyn FileSystemPort, wanted: Vec<Wanted>, max_total: u64) -> Read {
    let plan = ReadPlan {
        wanted,
        ..ReadPlan::default()
    };
    smol::block_on(read(fs, Path::new("/repo"), &plan, max_total, &quiet, &o())).unwrap()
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
    let plan = ReadPlan {
        wanted: want,
        ..ReadPlan::default()
    };
    let r = smol::block_on(read(
        fs.as_ref(),
        Path::new("/repo"),
        &plan,
        1_105,
        &record,
        &o(),
    ))
    .unwrap();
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
    token.cancel();
    let plan = ReadPlan {
        wanted: vec![wanted("a.ts", FileRole::Source, 10)],
        ..ReadPlan::default()
    };
    let e = smol::block_on(read(
        fs.as_ref(),
        Path::new("/repo"),
        &plan,
        10,
        &quiet,
        &CallOptions::with_cancel(token),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}
