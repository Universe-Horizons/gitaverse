//! The fixed labels and names of the Repositories section.

use super::*;

#[test]
fn a_rows_check_box_menu_button_and_menu_are_named_after_its_path() {
    assert_eq!(check_name("shop/api"), "Select shop/api");
    assert_eq!(more_name("shop/api"), "More actions for shop/api");
    assert_eq!(menu_name("shop/api"), "Actions for shop/api");
}

#[test]
fn the_row_menu_offers_open_terminal_reveal_and_copy() {
    assert_eq!(
        menu_actions(false),
        vec![
            RowAction::Open,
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
    assert_eq!(ids.len(), 4);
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

#[test]
fn the_columns_are_steps_of_the_theme_spacing_and_leave_room_for_the_last_commit() {
    let step = f32::from(sizes::FOLDER_REPO_COLUMN_STEP);
    assert_eq!(step, f32::from(space::PX12));
    for chips in [true, false] {
        let c = Columns::new(chips);
        for width in [
            Some(c.path),
            c.chips,
            Some(c.branch),
            Some(c.state),
            Some(c.age),
        ]
        .into_iter()
        .flatten()
        {
            let steps = f32::from(width) / step;
            assert!((steps - steps.round()).abs() < f32::EPSILON, "{width:?}");
        }
        assert_eq!(c.gap, space::PX8);
    }
    let with = Columns::new(true);
    let without = Columns::new(false);
    assert_eq!(with.chips, Some(px(84.0)));
    assert_eq!(without.chips, None);
    assert_eq!(with.last_commit(row_inner()), px(109.0));
    assert_eq!(without.last_commit(row_inner()), px(201.0));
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
fn the_other_states_keep_their_colours() {
    let t = Theme::HIGH_CONTRAST;
    let error = RowText {
        state_error: true,
        ..RowText::default()
    };
    assert_eq!(state_look(&t, &error).words, t.del);
    let faint = RowText {
        state_faint: true,
        ..RowText::default()
    };
    assert_eq!(state_look(&t, &faint).words, t.faint);
    assert_eq!(state_look(&t, &RowText::default()).words, t.muted);
}
