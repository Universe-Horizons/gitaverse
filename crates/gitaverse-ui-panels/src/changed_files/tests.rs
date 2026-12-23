use gitaverse_ui_model::file_tree::{Badge, RowKind};
use gitaverse_ui_model::{SelectedFile, initial_state};

use super::*;

fn file_row(label: &str) -> TreeRow {
    TreeRow {
        key: Arc::from(format!("c:src/{label}")),
        depth: 1,
        kind: RowKind::File,
        label: Arc::from(label),
        add: 12,
        del: 3,
        files: 1,
        badge: None,
        expanded: None,
        file: Some(0),
        pos_in_set: 0,
        set_size: 1,
        nested_test: false,
    }
}

#[test]
fn rows_are_named_with_their_status_counts_and_badges() {
    let r = file_row("store.rs");
    let f = FileStat::new("src/store.rs", FileStatus::Modified, 12, 3);
    assert_eq!(
        row_name(&r, Some(&f)),
        "store.rs, modified, 12 added, 3 deleted"
    );
    let mut renamed = FileStat::new("src/b.rs", FileStatus::Renamed, 1, 1);
    renamed.orig_path = Some(Arc::from("src/a.rs"));
    assert_eq!(
        row_name(&file_row("b.rs"), Some(&renamed)),
        "b.rs, renamed, from src/a.rs, 1 added, 1 deleted"
    );
    // The letter `C` is a file with conflicts, or a copy when it has a source.
    let mut c = FileStat::new("menu.txt", FileStatus::Copied, 4, 0);
    assert_eq!(
        row_name(&file_row("menu.txt"), Some(&c)),
        "menu.txt, conflicted, 4 added, 0 deleted"
    );
    c.orig_path = Some(Arc::from("card.txt"));
    assert_eq!(
        row_name(&file_row("menu.txt"), Some(&c)),
        "menu.txt, copied, from card.txt, 4 added, 0 deleted"
    );
    let mut big = FileStat::uncounted("big.log", FileStatus::Added);
    big.untracked = true;
    assert_eq!(
        row_name(&file_row("big.log"), Some(&big)),
        "big.log, added, untracked, not counted"
    );
    let mut bin = FileStat::new("logo.png", FileStatus::Added, 0, 0);
    bin.binary = true;
    assert_eq!(
        row_name(&file_row("logo.png"), Some(&bin)),
        "logo.png, added, binary"
    );
    let folder = TreeRow {
        kind: RowKind::Folder,
        label: Arc::from("src/store"),
        files: 4,
        add: 1_240,
        del: 2,
        expanded: Some(true),
        file: None,
        badge: Some(Badge::New),
        ..file_row("x")
    };
    assert_eq!(
        row_name(&folder, None),
        "src/store, folder, 4 files, 1,240 added, 2 deleted"
    );
    let package = TreeRow {
        kind: RowKind::Package,
        files: 1,
        ..folder.clone()
    };
    assert!(row_name(&package, None).contains(", crate, 1 file, "));
    assert_eq!(
        tree_name(TreeSide::Commit, "1a2b3c4"),
        "Changed files in 1a2b3c4"
    );
    assert_eq!(tree_name(TreeSide::Staged, ""), "Staged changes");
    assert_eq!(tree_name(TreeSide::Unstaged, ""), "Unstaged changes");
}

#[test]
fn inputs_are_the_loaded_counts_or_what_they_are_made_from() {
    let mut s = initial_state(false);
    // The demo's working copy: counts from demo hunks, a partly staged file on both sides.
    let staged = input_key(&s, TreeSide::Staged);
    let unstaged = input_key(&s, TreeSide::Unstaged);
    assert!(matches!(
        staged,
        InputKey::Wip {
            demo: true,
            staged: true,
            ..
        }
    ));
    let files = input_files(&s, &unstaged).unwrap();
    assert!(files.iter().all(|f| !f.uncounted));
    assert!(files.iter().any(|f| &*f.path == "src/palette/rank.ts"));
    // Equal inputs compare equal; loaded counts compare by identity.
    assert_eq!(input_key(&s, TreeSide::Staged), staged);
    let loaded: Arc<[FileStat]> = vec![FileStat::new("a", FileStatus::Added, 1, 0)].into();
    let snap = gitaverse_ui_model::test_support::snapshot();
    s.repo = Some(gitaverse_ui_model::RepoMeta {
        path: snap.path,
        name: snap.name,
        head_name: snap.head_name,
        head_state: snap.head_state,
        branches: snap.branches,
        tags: snap.tags,
        remotes: snap.remotes,
        operation: snap.operation,
        conflicted: snap.conflicted,
        journal: snap.journal,
        complete: snap.complete,
    });
    s.wip_stats.unstaged = Some(Arc::clone(&loaded));
    assert_eq!(
        input_key(&s, TreeSide::Unstaged),
        InputKey::Stats(Arc::clone(&loaded))
    );
    assert_ne!(
        InputKey::Stats(Arc::clone(&loaded)),
        InputKey::Stats(loaded.iter().cloned().collect::<Vec<_>>().into())
    );
    // A real repository before its counts load: the files, not counted yet.
    let pending = input_key(&s, TreeSide::Staged);
    let files = input_files(&s, &pending).unwrap();
    assert!(files.iter().all(|f| f.uncounted));
    // A demo commit's counts come from its hunks.
    let id = s.commits[5].id.clone();
    s.sel = Selection::Commit(id.clone());
    assert_eq!(input_key(&s, TreeSide::Commit), InputKey::DemoCommit(id));
    s.sel = Selection::Wip;
    assert_eq!(input_key(&s, TreeSide::Commit), InputKey::Loading);
    assert_eq!(input_files(&s, &InputKey::Loading), None);
}

#[test]
fn the_selected_file_belongs_to_the_tree_of_its_side() {
    let mut s = initial_state(false);
    s.sel_file = Some(SelectedFile {
        p: "a.rs".to_owned(),
        s: FileStatus::Modified,
        src: FileSource::Wip,
        area: Some(FileArea::Staged),
    });
    assert_eq!(
        selected_key(&s, TreeSide::Staged),
        Some(Arc::from("s:a.rs"))
    );
    assert_eq!(selected_key(&s, TreeSide::Unstaged), None);
    assert_eq!(selected_key(&s, TreeSide::Commit), None);
    s.sel_file = Some(SelectedFile {
        area: None,
        ..s.sel_file.clone().unwrap()
    });
    assert_eq!(
        selected_key(&s, TreeSide::Unstaged),
        Some(Arc::from("u:a.rs"))
    );
    s.sel_file = Some(SelectedFile {
        src: FileSource::Commit,
        ..s.sel_file.clone().unwrap()
    });
    assert_eq!(
        selected_key(&s, TreeSide::Commit),
        Some(Arc::from("c:a.rs"))
    );
}
