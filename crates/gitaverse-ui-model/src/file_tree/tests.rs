use proptest::prelude::*;

use super::*;

fn stat(path: &str, add: u32, del: u32) -> FileStat {
    FileStat::new(path, FileStatus::Modified, add, del)
}

fn tree(files: Vec<FileStat>, side: TreeSide, nest: bool) -> FileTree {
    FileTree::build(
        files.into(),
        side,
        BuildOptions {
            nest_tests: nest,
            grouped: true,
        },
        &LayerMap::default_rules(),
    )
}

fn labels(flat: &Flat) -> Vec<String> {
    flat.rows
        .iter()
        .map(|r| format!("{}{}", "  ".repeat(usize::from(r.depth)), r.label))
        .collect()
}

fn with_filter(filter: &str) -> TreeUi {
    TreeUi {
        filter: Arc::from(filter),
        ..TreeUi::default()
    }
}

#[test]
fn files_group_by_package_then_folder_then_file() {
    let t = tree(
        vec![
            stat("crates/gitaverse-ui-model/src/store/repos.rs", 10, 2),
            stat("crates/gitaverse-ui-model/src/bridge.rs", 5, 1),
            stat("crates/gitaverse-app-settings/src/model.rs", 3, 0),
            stat("docs/documentation/desktop-ui.md", 4, 4),
            stat("Cargo.toml", 1, 1),
        ],
        TreeSide::Commit,
        true,
    );
    let flat = t.flatten(&TreeUi::default());
    assert_eq!(
        labels(&flat),
        [
            "gitaverse-app-settings",
            "  src",
            "    model.rs",
            "gitaverse-ui-model",
            "  src",
            "    store",
            "      repos.rs",
            "    bridge.rs",
            "docs/documentation",
            "  desktop-ui.md",
            "Cargo.toml",
        ]
    );
    let ui = &flat.rows[3];
    assert_eq!(ui.kind, RowKind::Package);
    assert_eq!((ui.add, ui.del, ui.files), (15, 3, 2));
    assert_eq!(&*ui.key, "p:c:gitaverse-ui-model");
    assert_eq!(ui.expanded, Some(true));
    assert_eq!((ui.pos_in_set, ui.set_size), (1, 4));
    let repos = &flat.rows[6];
    assert_eq!(
        &*repos.key,
        "c:crates/gitaverse-ui-model/src/store/repos.rs"
    );
    assert_eq!(repos.file, Some(0));
    assert_eq!(repos.expanded, None);
    assert_eq!(repos.depth, 3);
    assert_eq!(flat.index_of(&repos.key), Some(6));
    assert_eq!(flat.index_of("nope"), None);
}

#[test]
fn single_child_folder_chains_are_compacted_under_the_deepest_key() {
    let t = tree(
        vec![stat("a/b/c/file.rs", 1, 0), stat("a/b/c/other.rs", 1, 0)],
        TreeSide::Commit,
        true,
    );
    let flat = t.flatten(&TreeUi::default());
    assert_eq!(labels(&flat), ["a/b/c", "  file.rs", "  other.rs"]);
    assert_eq!(&*flat.rows[0].key, "d:c:a/b/c");
    assert_eq!(
        t.ancestors_of("a/b/c/file.rs"),
        vec![Arc::<str>::from("d:c:a/b/c")]
    );
    assert_eq!(t.ancestors_of("nope"), Vec::<Arc<str>>::new());
}

#[test]
fn file_badges_name_new_deleted_renamed_binary_untracked_and_uncounted_files() {
    let mut renamed = FileStat::new("src/new.rs", FileStatus::Renamed, 1, 1);
    renamed.orig_path = Some(Arc::from("src/old.rs"));
    renamed.similarity = Some(70);
    let mut binary = stat("img/logo.png", 0, 0);
    binary.binary = true;
    let mut untracked = FileStat::new("notes.txt", FileStatus::Added, 3, 0);
    untracked.untracked = true;
    let uncounted = FileStat::uncounted("big.log", FileStatus::Added);
    let files = vec![
        FileStat::new("src/added.rs", FileStatus::Added, 4, 0),
        FileStat::new("src/gone.rs", FileStatus::Deleted, 0, 9),
        renamed,
        binary,
        untracked,
        stat("src/plain.rs", 1, 1),
    ];
    let badges: Vec<Option<Badge>> = files.iter().map(Badge::of).collect();
    assert_eq!(badges[0], Some(Badge::New));
    assert_eq!(badges[1], Some(Badge::Deleted));
    assert_eq!(
        badges[2],
        Some(Badge::Renamed {
            from: Arc::from("src/old.rs"),
            similarity: Some(70)
        })
    );
    assert_eq!(badges[3], Some(Badge::Binary));
    assert_eq!(badges[4], Some(Badge::Untracked));
    assert_eq!(badges[5], None);
    // An uncounted untracked file says untracked; the row's name adds "not counted".
    assert_eq!(Badge::of(&uncounted), Some(Badge::New));
    let mut plain_uncounted = FileStat::uncounted("x.rs", FileStatus::Modified);
    assert_eq!(Badge::of(&plain_uncounted), Some(Badge::Uncounted));
    plain_uncounted.untracked = true;
    assert_eq!(Badge::of(&plain_uncounted).unwrap().text(), "untracked");
    let t = tree(files, TreeSide::Commit, true);
    let flat = t.flatten(&TreeUi::default());
    let row = flat.rows.iter().find(|r| &*r.label == "new.rs").unwrap();
    assert!(matches!(row.badge, Some(Badge::Renamed { .. })));
}

#[test]
fn a_partly_staged_file_has_distinct_keys_per_side() {
    let staged = tree(vec![stat("src/a.rs", 1, 0)], TreeSide::Staged, true);
    let unstaged = tree(vec![stat("src/a.rs", 2, 0)], TreeSide::Unstaged, true);
    let s = staged.flatten(&TreeUi::default());
    let u = unstaged.flatten(&TreeUi::default());
    assert_eq!(&*s.rows[1].key, "s:src/a.rs");
    assert_eq!(&*u.rows[1].key, "u:src/a.rs");
    assert_eq!(&*s.rows[0].key, "d:s:src");
    assert_ne!(s.rows[0].key, u.rows[0].key);
    assert_eq!(TreeSide::Unstaged.file_key("x"), Arc::from("u:x"));
}

#[test]
fn rust_tests_nest_under_their_code_only_when_asked() {
    let files = vec![
        stat("crates/c/src/store.rs", 10, 0),
        stat("crates/c/src/store/tests.rs", 5, 0),
        stat("crates/c/tests/views.rs", 2, 0),
    ];
    let nested = tree(files.clone(), TreeSide::Commit, true).flatten(&TreeUi::default());
    assert_eq!(
        labels(&nested),
        [
            "c",
            "  src",
            "    store.rs",
            "    Tests of store.rs",
            "      tests.rs",
            "  tests",
            "    views.rs",
        ]
    );
    let group = &nested.rows[3];
    assert_eq!(group.kind, RowKind::TestsGroup);
    assert_eq!(&*group.key, "t:c:crates/c/src/store.rs");
    assert!(nested.rows[4].nested_test);
    assert!(
        !nested.rows[6].nested_test,
        "an unpaired test stays in place"
    );
    let flat = tree(files, TreeSide::Commit, false).flatten(&TreeUi::default());
    assert_eq!(
        labels(&flat),
        [
            "c",
            "  src",
            "    store",
            "      tests.rs",
            "    store.rs",
            "  tests",
            "    views.rs",
        ]
    );
    assert!(flat.rows.iter().all(|r| !r.nested_test));
}

#[test]
fn the_filter_matches_text_layers_kinds_and_packages_and_opens_their_groups() {
    let files = vec![
        stat("crates/gitaverse-ui-model/src/bridge.rs", 1, 0),
        stat("crates/gitaverse-app-settings/src/model.rs", 1, 0),
        stat("crates/gitaverse-app-settings/src/model_tests.rs", 1, 0),
        stat("docs/x.md", 1, 0),
    ];
    let t = tree(files, TreeSide::Commit, false);
    let collapsed = TreeUi {
        overrides: Arc::new(
            [(Arc::from("p:c:gitaverse-ui-model"), false)]
                .into_iter()
                .collect(),
        ),
        ..with_filter("BRIDGE")
    };
    assert_eq!(
        labels(&t.flatten(&collapsed)),
        ["gitaverse-ui-model", "  src", "    bridge.rs"]
    );
    assert_eq!(
        labels(&t.flatten(&with_filter("layer:core"))),
        [
            "gitaverse-app-settings",
            "  src",
            "    model.rs",
            "    model_tests.rs"
        ]
    );
    assert_eq!(
        labels(&t.flatten(&with_filter("kind:test"))),
        ["gitaverse-app-settings", "  src", "    model_tests.rs"]
    );
    assert_eq!(
        labels(&t.flatten(&with_filter("package:-"))),
        ["docs", "  x.md"]
    );
    assert_eq!(
        t.flatten(&with_filter("package:gitaverse-ui-model"))
            .rows
            .len(),
        3
    );
    assert_eq!(t.flatten(&with_filter("zzz")).rows.len(), 0);
    assert_eq!(t.layer_of(1), Some("Core"));
}

#[test]
fn groups_start_open_only_for_small_changes_and_overrides_win() {
    let small = tree(vec![stat("a/x.rs", 1, 0)], TreeSide::Commit, true);
    assert_eq!(small.flatten(&TreeUi::default()).rows.len(), 2);
    let closed = TreeUi {
        overrides: Arc::new([(Arc::from("d:c:a"), false)].into_iter().collect()),
        ..TreeUi::default()
    };
    let flat = small.flatten(&closed);
    assert_eq!(flat.rows.len(), 1);
    assert_eq!(flat.rows[0].expanded, Some(false));

    let many: Vec<FileStat> = (0..=AUTO_EXPAND_LIMIT)
        .map(|i| stat(&format!("crates/c{}/src/f{i}.rs", i % 3), 1, 0))
        .collect();
    let big = tree(many, TreeSide::Commit, true);
    let flat = big.flatten(&TreeUi::default());
    assert_eq!(labels(&flat), ["c0", "c1", "c2"]);
    let open = TreeUi {
        overrides: Arc::new([(Arc::from("p:c:c1"), true)].into_iter().collect()),
        ..TreeUi::default()
    };
    assert_eq!(big.flatten(&open).rows.len(), 4);
}

#[test]
fn ten_thousand_files_collapsed_flatten_to_their_packages() {
    let files: Vec<FileStat> = (0..10_000)
        .map(|i| stat(&format!("crates/p{}/src/m{}/f{i}.rs", i % 40, i % 7), 1, 1))
        .collect();
    let t = tree(files, TreeSide::Commit, true);
    let flat = t.flatten(&TreeUi::default());
    assert_eq!(flat.rows.len(), 40);
    assert_eq!(flat.rows.iter().map(|r| r.files).sum::<u32>(), 10_000);
}

#[test]
fn the_list_mode_is_flat_and_sorted_by_path() {
    let t = FileTree::build(
        vec![stat("b/z.rs", 1, 0), stat("a/y.rs", 1, 0)].into(),
        TreeSide::Commit,
        BuildOptions {
            nest_tests: true,
            grouped: false,
        },
        &LayerMap::default_rules(),
    );
    assert_eq!(labels(&t.flatten(&TreeUi::default())), ["a/y.rs", "b/z.rs"]);
    assert_eq!(t.side(), TreeSide::Commit);
    assert_eq!(t.files().len(), 2);
    assert_eq!(t.node_count(), 2);
}

#[test]
fn bar_widths_are_permille_of_the_largest_row() {
    assert_eq!(bar_widths(0, 0, 0), (0, 0));
    assert_eq!(bar_widths(50, 25, 100), (500, 250));
    assert_eq!(bar_widths(1, 0, 1_000_000), (1, 0));
    assert_eq!(bar_widths(100, 0, 100), (1000, 0));
}

fn arb_files() -> impl Strategy<Value = Vec<FileStat>> {
    proptest::collection::btree_map(
        "(crates/[a-c]/)?(src/)?[a-d]{1,2}/[a-e]{1,3}(_tests)?\\.rs",
        (0_u32..50, 0_u32..50),
        1..40,
    )
    .prop_map(|m| m.into_iter().map(|(p, (a, d))| stat(&p, a, d)).collect())
}

proptest! {
    #[test]
    fn group_counts_are_the_sums_of_their_files(files in arb_files(), nest in any::<bool>()) {
        let total_add: u32 = files.iter().map(|f| f.add).sum();
        let total_files = u32::try_from(files.len()).unwrap();
        let t = tree(files, TreeSide::Commit, nest);
        let flat = t.flatten(&TreeUi::default());
        let tops: Vec<&TreeRow> = flat.rows.iter().filter(|r| r.depth == 0).collect();
        prop_assert_eq!(tops.iter().map(|r| r.add).sum::<u32>(), total_add);
        prop_assert_eq!(tops.iter().map(|r| r.files).sum::<u32>(), total_files);
        prop_assert_eq!(
            flat.rows.iter().filter(|r| r.kind == RowKind::File).count(),
            usize::try_from(total_files).unwrap()
        );
        // Every group's count is the sum of its direct children's.
        for (i, row) in flat.rows.iter().enumerate() {
            if row.expanded != Some(true) {
                continue;
            }
            let children: u32 = flat.rows[i + 1..]
                .iter()
                .take_while(|r| r.depth > row.depth)
                .filter(|r| r.depth == row.depth + 1)
                .map(|r| r.files)
                .sum();
            prop_assert_eq!(children, row.files);
        }
    }

    #[test]
    fn flatten_is_deterministic(files in arb_files()) {
        let t = tree(files, TreeSide::Unstaged, true);
        prop_assert_eq!(t.flatten(&TreeUi::default()), t.flatten(&TreeUi::default()));
    }
}
