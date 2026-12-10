//! The fixed labels and names of the Repositories section.

use super::*;

#[test]
fn a_rows_check_box_menu_button_and_menu_are_named_after_its_path() {
    assert_eq!(check_name("shop/api"), "Select shop/api");
    assert_eq!(more_name("shop/api"), "More actions for shop/api");
    assert_eq!(menu_name("shop/api"), "Actions for shop/api");
}

#[test]
fn the_row_menu_offers_open_architecture_terminal_reveal_and_copy() {
    assert_eq!(
        menu_actions(false),
        vec![
            RowAction::Open,
            RowAction::Architecture,
            RowAction::Terminal,
            RowAction::Reveal,
            RowAction::CopyPath
        ]
    );
    let labels: Vec<&str> = menu_actions(false)
        .into_iter()
        .map(RowAction::label)
        .collect();
    assert_eq!(
        labels,
        [
            "Open",
            "Architecture",
            "Open in terminal",
            "Reveal in file browser",
            "Copy path"
        ]
    );
}

#[test]
fn a_bare_repository_has_nothing_to_open() {
    assert_eq!(
        menu_actions(true),
        vec![RowAction::Terminal, RowAction::Reveal, RowAction::CopyPath]
    );
}

#[test]
fn every_menu_entry_has_its_own_id() {
    let ids: BTreeSet<&str> = menu_actions(false).into_iter().map(RowAction::id).collect();
    assert_eq!(ids.len(), 5);
    assert!(ids.iter().all(|id| id.starts_with("folder-repo-menu-")));
}

#[test]
fn the_section_and_its_filter_are_named() {
    assert_eq!(HEADING, "Repositories");
    assert_eq!(FILTER_LABEL, "Filter repositories");
}

// ------------------------------------------------------------------ the row's look

const THEMES: [Theme; 3] = [Theme::DARK, Theme::LIGHT, Theme::HIGH_CONTRAST];

fn repo(kind: FolderRepoKind, via_symlink: bool) -> FolderRepo {
    FolderRepo {
        path: "/home/ana/code/x".to_owned(),
        rel: "x".to_owned(),
        kind,
        via_symlink,
        depth: 1,
    }
}

#[test]
fn a_rows_glyph_says_folder_worktree_or_link() {
    assert_eq!(
        kind_icon(&repo(FolderRepoKind::Repository, false)),
        IconName::Folder
    );
    assert_eq!(
        kind_icon(&repo(FolderRepoKind::Bare, false)),
        IconName::Folder
    );
    // ui-spec §0: a link is `OpenInNew`.
    assert_eq!(
        kind_icon(&repo(FolderRepoKind::Repository, true)),
        IconName::OpenInNew
    );
    let worktree = FolderRepoKind::LinkedWorktree { main: None };
    assert_eq!(
        kind_icon(&repo(worktree.clone(), false)),
        IconName::ForkRight
    );
    assert_eq!(kind_icon(&repo(worktree, true)), IconName::ForkRight);
}

/// A row's inner width in the folder home's column: the list's border, the row's border and
/// its padding come off.
fn row_inner() -> Pixels {
    sizes::FOLDER_HOME_WIDTH - px(2.0) - px(2.0) - space::PX10 * 2.0
}

fn rows(repos: Vec<FolderRepo>) -> Vec<FolderRepoRow> {
    repos.into_iter().map(FolderRepoRow::new).collect()
}

fn with_kind(kind: FolderRepoKind) -> FolderRepo {
    repo(kind, false)
}

fn linked() -> FolderRepo {
    repo(FolderRepoKind::Repository, true)
}

fn plain() -> FolderRepo {
    repo(FolderRepoKind::Repository, false)
}

fn worktree() -> FolderRepo {
    with_kind(FolderRepoKind::LinkedWorktree {
        main: Some("shop/api".to_owned()),
    })
}

#[test]
fn the_columns_are_steps_of_the_theme_spacing_and_leave_room_for_the_last_commit() {
    let step = f32::from(sizes::FOLDER_REPO_COLUMN_STEP);
    assert_eq!(step, f32::from(space::PX12));
    for chips in [4.0, 8.0, 10.0] {
        let c = Columns::new(chips);
        for width in [c.path, c.chips, c.branch, c.state, c.age] {
            let steps = f32::from(width) / step;
            assert!((steps - steps.round()).abs() < f32::EPSILON, "{width:?}");
        }
        assert_eq!(c.gap, space::PX8);
    }
    // `open` alone, with `bare` or `link`, with `worktree` or `submodule`.
    assert_eq!(Columns::new(4.0).chips, px(48.0));
    assert_eq!(Columns::new(4.0).last_commit(row_inner()), px(145.0));
    assert_eq!(Columns::new(8.0).last_commit(row_inner()), px(97.0));
    assert_eq!(Columns::new(10.0).last_commit(row_inner()), px(73.0));
}

#[test]
fn the_chips_column_fits_open_and_the_widest_kind_chip_listed() {
    // No row, or no row with a kind's chip: `open` alone, always there.
    assert!((chips_steps(&[]) - 4.0).abs() < f32::EPSILON);
    assert!((chips_steps(&rows(vec![plain(), plain()])) - 4.0).abs() < f32::EPSILON);
    let open = chip_width(RowChip::Open);
    assert!(Columns::new(chips_steps(&[])).chips >= open);
    // The widest kind's chip of any row sets it, with `open` before it.
    for (repo, steps) in [
        (linked(), 8.0),
        (with_kind(FolderRepoKind::Bare), 8.0),
        (worktree(), 10.0),
        (with_kind(FolderRepoKind::Submodule), 10.0),
    ] {
        let listed = rows(vec![plain(), repo.clone(), plain()]);
        let got = chips_steps(&listed);
        assert!((got - steps).abs() < f32::EPSILON, "{:?}: {got}", repo.kind);
    }
    let all = rows(vec![
        linked(),
        worktree(),
        with_kind(FolderRepoKind::Bare),
        with_kind(FolderRepoKind::Submodule),
    ]);
    assert!((chips_steps(&all) - 10.0).abs() < f32::EPSILON);
}

#[test]
fn only_a_row_with_three_chips_lets_its_kind_chip_give_way() {
    let kinds = [
        RowChip::Worktree,
        RowChip::Submodule,
        RowChip::Bare,
        RowChip::Link,
    ];
    for kind in kinds {
        // A list whose widest kind's chip is `kind`: `open` and `kind` fit whole.
        let mut r = plain();
        match kind {
            RowChip::Worktree => r = worktree(),
            RowChip::Submodule => r.kind = FolderRepoKind::Submodule,
            RowChip::Bare => r.kind = FolderRepoKind::Bare,
            _ => r.via_symlink = true,
        }
        let column = Columns::new(chips_steps(&rows(vec![r]))).chips;
        assert!(chips_width(&[RowChip::Open, kind]) <= column, "{kind:?}");
        // A kind and `link`, without `open`, fit whole too.
        if kind != RowChip::Link {
            let mut both = worktree();
            both.kind = match kind {
                RowChip::Submodule => FolderRepoKind::Submodule,
                RowChip::Bare => FolderRepoKind::Bare,
                _ => both.kind,
            };
            both.via_symlink = true;
            let column = Columns::new(chips_steps(&rows(vec![both.clone()]))).chips;
            assert!(
                chips_width(&kind_chips(&both)) <= column,
                "{kind:?} and link"
            );
            // A bare repository never opens in a tab, so it never has three chips.
            if kind == RowChip::Bare {
                continue;
            }
            // With `open` too, three chips: the kind's gives way, `open` and `link` stay whole,
            // and some of the kind's word still shows.
            let three = chips_width(&[RowChip::Open, kind, RowChip::Link]);
            assert!(three > column, "{kind:?}");
            let left = column
                - chip_width(RowChip::Open)
                - chip_width(RowChip::Link)
                - sizes::FOLDER_REPO_CHIP_GAP * 2.0;
            assert!(left > px(20.0), "{kind:?}: {left:?}");
        }
    }
}

#[test]
fn the_chips_column_does_not_depend_on_the_filter_or_the_tabs() {
    // The column is sized from every row listed (filtered out or not) and never reads which
    // rows a tab shows: the same rows always give the same column.
    let listed = rows(vec![plain(), worktree()]);
    let narrowed = rows(vec![plain()]);
    assert!(chips_steps(&listed) > chips_steps(&narrowed));
    assert!((chips_steps(&listed) - chips_steps(&listed.clone())).abs() < f32::EPSILON);
}

#[test]
fn the_open_chip_is_filled_and_the_branch_pill_is_an_outline_in_every_theme() {
    for t in THEMES {
        let open = chip_look(&t, true);
        let pill = branch_pill_look(&t);
        let plain = chip_look(&t, false);
        // Filled in the accent, with a check.
        assert_eq!(open.bg, t.accent, "{:?}", t.kind);
        assert!((open.bg.a - 1.0).abs() < f32::EPSILON);
        assert!(open.check && !open.mono);
        assert_eq!(open.text, t.ink);
        // The pill: a mono outline over a see-through tint.
        assert!(pill.mono && !pill.check);
        assert_eq!(pill.border, t.accent);
        assert!(pill.bg.a < 0.5, "{:?}", t.kind);
        assert_ne!(open.bg, pill.bg);
        assert_ne!(open.text, pill.text);
        // The other chips are outlined, muted.
        assert!(!plain.check && !plain.mono);
        assert_eq!(plain.bg, palette::TRANSPARENT);
    }
}

fn warn_text() -> RowText {
    RowText {
        state: "● 3 changed".to_owned(),
        state_warn: true,
        ..RowText::default()
    }
}

#[test]
fn changed_files_never_look_like_the_accent_or_the_selected_tint() {
    for t in THEMES {
        let look = state_look(&t, &warn_text());
        assert_eq!(look.dot, t.warn, "{:?}", t.kind);
        assert_ne!(look.words, t.accent_soft, "{:?}", t.kind);
        if t.warn == t.accent {
            // High contrast: the words in the text colour, semibold.
            assert_eq!(t.kind, gitaverse_ui_model::ThemeKind::HighContrast);
            assert_eq!(look.words, t.text);
            assert_ne!(look.words, t.accent);
            assert_eq!(look.weight, font::SEMIBOLD);
        } else {
            assert_eq!(look.words, t.warn);
            assert_ne!(look.words, t.accent);
        }
    }
}

#[test]
fn every_state_has_a_dot_coloured_by_what_it_says() {
    for t in THEMES {
        let clean = RowText {
            state: "clean".to_owned(),
            state_clean: true,
            ..RowText::default()
        };
        let look = state_look(&t, &clean);
        assert_eq!(look.dot, t.add, "{:?}", t.kind);
        assert_eq!(look.words, t.muted, "{:?}", t.kind);
        let error = RowText {
            state_error: true,
            ..RowText::default()
        };
        let look = state_look(&t, &error);
        assert_eq!((look.dot, look.words), (t.del, t.del), "{:?}", t.kind);
        let faint = RowText {
            state_faint: true,
            ..RowText::default()
        };
        let look = state_look(&t, &faint);
        assert_eq!((look.dot, look.words), (t.faint, t.faint), "{:?}", t.kind);
    }
    assert_eq!(STATE_DOT, "●");
}

#[test]
fn a_check_box_that_cannot_be_ticked_has_the_faint_border() {
    for t in THEMES {
        assert_eq!(check_border(&t, true, true), t.accent);
        assert_eq!(check_border(&t, true, false), t.line2);
        assert_eq!(check_border(&t, false, false), t.line);
        assert_ne!(t.line, t.line2, "{:?}", t.kind);
    }
}

#[test]
fn every_chip_is_a_pill_as_high_as_the_branch_and_open_stays_solid() {
    // One pill size per row: the chips are drawn `BRANCH_PILL_HEIGHT` high in `font::PILL`
    // (the view tests measure it); `open` is solid with its check, the kinds outlined and
    // muted.
    assert_eq!(sizes::BRANCH_PILL_HEIGHT, px(15.0));
    for t in THEMES {
        let open = chip_look(&t, true);
        let kind = chip_look(&t, false);
        assert!(open.check && open.bg == t.accent);
        assert!(!kind.check && kind.text == t.muted && kind.bg == palette::TRANSPARENT);
    }
    for chip in RowChip::ALL {
        assert!(chip_width(chip) >= px(28.0), "{chip:?}");
    }
}

#[test]
fn a_check_box_that_cannot_be_ticked_shows_the_arrow_not_the_rows_hand() {
    assert_eq!(check_cursor(true), CursorStyle::PointingHand);
    assert_eq!(check_cursor(false), CursorStyle::Arrow);
}
