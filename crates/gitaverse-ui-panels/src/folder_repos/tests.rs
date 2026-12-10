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
