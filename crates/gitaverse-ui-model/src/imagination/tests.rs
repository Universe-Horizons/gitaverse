use std::path::{Path, PathBuf};

use super::{FsErrorKind, ImaginationFs, MemoryImaginationFs};

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

#[test]
fn memory_fs_writes_reads_and_lists_directories() {
    let fs = MemoryImaginationFs::new();
    let missing =
        smol::block_on(fs.write_atomic(p("/r/.imagination/a/drawing.json"), b"x".to_vec()));
    assert_eq!(missing.unwrap_err().kind, FsErrorKind::NotFound);
    smol::block_on(fs.create_dir_all(p("/r/.imagination/a"))).unwrap();
    smol::block_on(fs.create_dir_all(p("/r/.imagination/b c"))).unwrap();
    smol::block_on(fs.write_atomic(p("/r/.imagination/a/drawing.json"), b"one".to_vec())).unwrap();
    assert_eq!(
        smol::block_on(fs.read(p("/r/.imagination/a/drawing.json"))).unwrap(),
        b"one"
    );
    let mut dirs = smol::block_on(fs.list_dirs(p("/r/.imagination"))).unwrap();
    dirs.sort();
    assert_eq!(dirs, ["a", "b c"]);
    assert_eq!(
        smol::block_on(fs.list_dirs(p("/nowhere"))).unwrap(),
        Vec::<String>::new()
    );
    assert!(smol::block_on(
        fs.exists(p("/r/.imagination/a/drawing.json"))
    ));
    assert!(!smol::block_on(fs.exists(p("/r/.imagination/z"))));
    assert_eq!(
        smol::block_on(fs.read(p("/r/none"))).unwrap_err().kind,
        FsErrorKind::NotFound
    );
}

#[test]
fn memory_fs_renames_and_removes_whole_folders() {
    let fs = MemoryImaginationFs::new();
    fs.put(Path::new("/r/i/d/drawing.json"), b"d");
    fs.put(Path::new("/r/i/d/preview.png"), b"p");
    fs.put(Path::new("/r/i d/other.json"), b"o");
    smol::block_on(fs.rename(p("/r/i"), p("/r/j"))).unwrap();
    assert_eq!(fs.file(Path::new("/r/j/d/drawing.json")).unwrap(), b"d");
    assert_eq!(fs.file(Path::new("/r/j/d/preview.png")).unwrap(), b"p");
    assert!(fs.file(Path::new("/r/i/d/drawing.json")).is_none());
    // A sibling whose name starts like the moved folder stays.
    assert!(fs.file(Path::new("/r/i d/other.json")).is_some());
    assert_eq!(
        smol::block_on(fs.rename(p("/r/i"), p("/r/k")))
            .unwrap_err()
            .kind,
        FsErrorKind::NotFound
    );
    assert_eq!(
        smol::block_on(fs.rename(p("/r/j"), p("/r/i d")))
            .unwrap_err()
            .kind,
        FsErrorKind::Other
    );
    smol::block_on(fs.remove_dir_all(p("/r/j"))).unwrap();
    assert!(!fs.is_dir(Path::new("/r/j")));
    assert_eq!(fs.files(), [p("/r/i d/other.json")]);
    assert_eq!(fs.size_bytes(), 1);
    smol::block_on(fs.remove_dir_all(p("/r/j"))).unwrap();
}

// ------------------------------------------------------------------ history

use super::{
    BridgeImaginationGit, FsErrorKind as Kind, ImaginationGit, MemoryImaginationGit,
    is_drawing_file, is_png_file,
};

#[test]
fn memory_history_follows_renames_and_reads_old_versions() {
    let git = MemoryImaginationGit::new();
    let a = ".imagination/Sketch/drawing.json";
    let b = ".imagination/Idea/Sketch 2/drawing.json";
    let c1 = git.commit("first", "Ana", 1_000, &[], &[(a, Some(b"v1"))]);
    git.commit(
        "unrelated",
        "Ana",
        2_000,
        &[],
        &[("src/main.rs", Some(b"x"))],
    );
    let c3 = git.commit("second", "Bo", 3_000, &[], &[(a, Some(b"v2"))]);
    let c4 = git.commit("move", "Bo", 4_000, &[(a, b)], &[]);
    let c5 = git.commit("third", "Ana", 5_000, &[], &[(b, Some(b"v3"))]);
    let h = smol::block_on(git.history(b.to_owned())).unwrap();
    let got: Vec<(&str, &str)> = h
        .iter()
        .map(|c| (c.oid.as_str(), c.path.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (c5.as_str(), b),
            (c4.as_str(), b),
            (c3.as_str(), a),
            (c1.as_str(), a)
        ]
    );
    assert_eq!(h[0].summary, "third");
    assert_eq!(h[3].time_ms, 1_000);
    assert_eq!(
        smol::block_on(git.read_at(c3.clone(), a.to_owned()))
            .unwrap()
            .as_deref(),
        Some(&b"v2"[..])
    );
    assert_eq!(smol::block_on(git.read_at(c3, b.to_owned())).unwrap(), None);
    assert_eq!(
        smol::block_on(git.read_at("zz".to_owned(), a.to_owned()))
            .unwrap_err()
            .kind,
        Kind::NotFound
    );
    git.set_uncommitted(&[b, "src/lib.rs"]);
    assert_eq!(
        smol::block_on(git.uncommitted(".imagination/".to_owned())).unwrap(),
        [b]
    );
}

#[test]
fn the_bridge_history_reports_a_backend_without_it() {
    let bridge = crate::test_support::FakeBridge::new();
    let git = BridgeImaginationGit::new(bridge, "/home/ana/code/shop");
    let e = smol::block_on(git.history(".imagination/a/drawing.json".to_owned())).unwrap_err();
    assert_eq!(e.kind, Kind::Other);
    assert!(smol::block_on(git.read_at("c1".to_owned(), "x".to_owned())).is_err());
    assert!(smol::block_on(git.uncommitted(".imagination/".to_owned())).is_err());
    assert!(format!("{git:?}").contains("/home/ana/code/shop"));
}

#[test]
fn drawing_and_image_paths_are_recognized() {
    assert!(is_drawing_file(".imagination/Idea/Sketch/drawing.json"));
    assert!(!is_drawing_file("docs/drawing.json"));
    assert!(!is_drawing_file(".imagination/Idea/idea.json"));
    assert!(is_png_file(".imagination/Sketch/preview.png"));
    assert!(is_png_file("assets/Logo.PNG"));
    assert!(!is_png_file("src/png.rs"));
}

use super::{BridgeImaginationPrefs, ImaginationPrefs, MemoryImaginationPrefs};

#[test]
fn memory_prefs_keep_the_last_save() {
    let prefs = MemoryImaginationPrefs::new();
    assert_eq!(futures_ready(prefs.load()), None);
    assert_eq!(
        futures_ready(prefs.save("{\"puck\":false}".to_owned())),
        Ok(())
    );
    assert_eq!(
        futures_ready(prefs.load()).as_deref(),
        Some("{\"puck\":false}")
    );
    assert_eq!(prefs.saves(), 1);
    // Clones share the value.
    let other = prefs.clone();
    assert_eq!(other.value().as_deref(), Some("{\"puck\":false}"));
}

#[test]
fn bridge_prefs_answer_nothing_from_a_backend_without_them() {
    let bridge = crate::test_support::FakeBridge::new();
    let prefs = BridgeImaginationPrefs::new(bridge);
    assert_eq!(futures_ready(prefs.load()), None);
    assert_eq!(futures_ready(prefs.save("{}".to_owned())), Ok(()));
}

/// Polls a future that is ready when it is returned.
fn futures_ready<T>(f: gitaverse_kernel::BoxFuture<'static, T>) -> T {
    smol::block_on(f)
}
