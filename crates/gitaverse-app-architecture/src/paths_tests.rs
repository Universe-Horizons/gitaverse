use std::sync::Arc;

use gitaverse_kernel::CancellationToken;
use gitaverse_testing::InMemoryFileSystem;

use super::*;

fn o() -> CallOptions {
    CallOptions::default()
}

fn root_of(fs: &InMemoryFileSystem, path: &str) -> Root {
    smol::block_on(check_root(fs, path, &o())).unwrap()
}

#[test]
fn a_relative_path_has_no_empty_dot_or_parent_segment() {
    for good in [
        "README.md",
        "docs/architecture.md",
        ".gitaverse/architecture.json",
        "a b/ü.md",
    ] {
        assert!(check_relative(good).is_ok(), "{good}");
    }
    for bad in [
        "",
        "/etc/passwd",
        "../x.md",
        "docs/../../x.md",
        "docs//x.md",
        "./x.md",
        "docs/",
        "a\\b.md",
        "C:/x.md",
    ] {
        let e = check_relative(bad).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad}");
        assert_eq!(e.message().key, "architecture.invalidPath");
    }
}

#[test]
fn a_document_path_ends_in_md() {
    assert!(check_document_path("docs/system.md").is_ok());
    assert!(check_document_path("docs/SYSTEM.MD").is_ok());
    let e = check_document_path("docs/system.txt").unwrap_err();
    assert_eq!(e.message().key, "architecture.export.notMarkdown");
    let e = check_document_path("../system.md").unwrap_err();
    assert_eq!(e.message().key, "architecture.invalidPath");
}

#[test]
fn the_root_is_an_absolute_existing_folder() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/repo/README.md", "x")]);
    let root = root_of(&fs, "/repo");
    assert_eq!(root.real, PathBuf::from("/repo"));
    assert_eq!(root.name().as_deref(), Some("repo"));
    assert_eq!(root.join("docs/a.md"), PathBuf::from("/repo/docs/a.md"));

    let e = smol::block_on(check_root(&fs, "repo", &o())).unwrap_err();
    assert_eq!(e.message().key, "architecture.rootNotAbsolute");
    let e = smol::block_on(check_root(&fs, "", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    let e = smol::block_on(check_root(&fs, "/nowhere", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
    let e = smol::block_on(check_root(&fs, "/repo/README.md", &o())).unwrap_err();
    assert_eq!(e.message().key, "architecture.rootNotFolder");

    let cancel = CancellationToken::new();
    cancel.cancel();
    let e =
        smol::block_on(check_root(&fs, "/repo", &CallOptions::with_cancel(cancel))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[test]
fn a_root_behind_a_link_is_compared_by_its_real_path() {
    let fs = InMemoryFileSystem::new();
    fs.seed([("/real/repo/README.md", "x")]);
    fs.symlink("/link", "/real/repo");
    let root = root_of(&fs, "/link");
    assert_eq!(root.real, PathBuf::from("/real/repo"));
    assert!(smol::block_on(ensure_inside(&fs, &root, "README.md", &o())).is_ok());
    assert!(smol::block_on(ensure_inside(&fs, &root, "docs/new/a.md", &o())).is_ok());
}

#[test]
fn a_target_stays_inside_unless_a_link_leads_out_or_is_the_target() {
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed([
        ("/repo/README.md", "x"),
        ("/repo/inner/doc.md", "x"),
        ("/outside/docs/a.md", "x"),
        ("/outside/file.md", "x"),
    ]);
    fs.symlink("/repo/docs", "/outside/docs");
    fs.symlink("/repo/alias", "/repo/inner");
    fs.symlink("/repo/LINKED.md", "/outside/file.md");
    fs.symlink("/repo/inner/self.md", "/repo/README.md");
    let root = root_of(&fs, "/repo");
    let check = |rel: &str| smol::block_on(ensure_inside(fs.as_ref(), &root, rel, &o()));

    // Missing folders on the way are fine: the nearest existing one is inside.
    assert!(check("README.md").is_ok());
    assert!(check("new/deeper/x.md").is_ok());
    // A link to a folder inside the root is inside.
    assert!(check("alias/doc.md").is_ok());
    for rel in [
        "docs/architecture.md",
        "docs/new/a.md",
        "LINKED.md",
        "inner/self.md",
    ] {
        let e = check(rel).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{rel}");
        assert_eq!(e.message().key, OUTSIDE_FOLDER, "{rel}");
    }
}

#[test]
fn a_dangling_link_on_the_way_is_outside() {
    let fs = InMemoryFileSystem::new();
    fs.seed_dir("/repo");
    fs.symlink("/repo/docs", "/gone");
    let root = root_of(&fs, "/repo");
    // `docs` does not resolve, so the nearest existing folder is the root itself: inside.
    assert!(smol::block_on(ensure_inside(&fs, &root, "docs/a.md", &o())).is_ok());
    // A dangling link as the target is still a link.
    fs.symlink("/repo/README.md", "/gone/readme");
    let e = smol::block_on(ensure_inside(&fs, &root, "README.md", &o())).unwrap_err();
    assert_eq!(e.message().key, OUTSIDE_FOLDER);
}

#[test]
fn binary_means_a_nul_in_the_first_8_kib() {
    assert!(!is_binary(b"plain text\n"));
    assert!(is_binary(b"a\0b"));
    let mut late = vec![b'a'; 8 * 1024];
    late.push(0);
    assert!(!is_binary(&late));
}
