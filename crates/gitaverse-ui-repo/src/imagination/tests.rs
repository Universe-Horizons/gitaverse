use std::sync::Arc;

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_ui_model::imagination::{FsErrorKind, ImaginationFs};

use super::PortImaginationFs;

fn port() -> PortImaginationFs {
    PortImaginationFs::new(Arc::new(OsFileSystem::new()))
}

#[test]
fn files_go_through_the_os_port() {
    let dir = tempfile::tempdir().unwrap();
    let fs = port();
    let root = dir.path().join(".imagination");
    let drawing = root.join("Moon base");
    let file = drawing.join("drawing.json");
    let missing = smol::block_on(fs.write_atomic(file.clone(), b"{}".to_vec())).unwrap_err();
    assert_eq!(missing.kind, FsErrorKind::NotFound);
    assert!(
        !missing.message.contains('{'),
        "rendered: {}",
        missing.message
    );
    assert_eq!(
        smol::block_on(fs.list_dirs(root.clone())).unwrap(),
        Vec::<String>::new()
    );

    smol::block_on(fs.create_dir_all(drawing.clone())).unwrap();
    smol::block_on(fs.write_atomic(file.clone(), b"{\"v\": 1}".to_vec())).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"{\"v\": 1}");
    assert_eq!(
        smol::block_on(fs.read(file.clone())).unwrap(),
        b"{\"v\": 1}"
    );
    assert!(smol::block_on(fs.exists(file.clone())));
    // Files are not listed as folders, and no temporary file is left behind.
    std::fs::write(root.join("stray.txt"), b"x").unwrap();
    assert_eq!(
        smol::block_on(fs.list_dirs(root.clone())).unwrap(),
        ["Moon base"]
    );
    let names: Vec<String> = std::fs::read_dir(&drawing)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["drawing.json"]);

    let renamed = root.join("Mars base");
    smol::block_on(fs.rename(drawing.clone(), renamed.clone())).unwrap();
    assert!(renamed.join("drawing.json").exists());
    assert!(!smol::block_on(fs.exists(drawing.clone())));
    assert_eq!(
        smol::block_on(fs.read(file)).unwrap_err().kind,
        FsErrorKind::NotFound
    );
    smol::block_on(fs.remove_dir_all(renamed.clone())).unwrap();
    assert!(!renamed.exists());
    smol::block_on(fs.remove_dir_all(renamed)).unwrap();
}
