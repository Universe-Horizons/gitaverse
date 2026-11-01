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
