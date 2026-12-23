//! The embedded icons, the asset source and the badge and path helpers of `Icon.tsx`.

use gpui::AssetSource;

use super::*;

/// Every Material Symbols name the TS components and store pass to `Icon`, `icon-btn` and
/// toasts (`apps/desktop/src`, collected from `name=`, `icon:` and the ligature text of icon
/// buttons).
const TS_ICON_NAMES: [&str; 70] = [
    "account_tree",
    "add",
    "add_box",
    "alt_route",
    "arrow_forward",
    "auto_awesome",
    "block",
    "bolt",
    "call_merge",
    "cancel",
    "check",
    "check_circle",
    "chevron_left",
    "chevron_right",
    "close",
    "cloud",
    "cloud_done",
    "construction",
    "content_copy",
    "contrast",
    "delete",
    "description",
    "desktop_windows",
    "difference",
    "download",
    "drag_indicator",
    "edit",
    "error",
    "expand_more",
    "fast_forward",
    "fiber_manual_record",
    "filter_center_focus",
    "filter_list",
    "fingerprint",
    "folder",
    "folder_open",
    "fork_right",
    "history",
    "hourglass_top",
    "info",
    "inventory_2",
    "key",
    "more_horiz",
    "my_location",
    "north",
    "open_in_new",
    "person",
    "priority_high",
    "radio_button_checked",
    "radio_button_unchecked",
    "redo",
    "remove",
    "reorder",
    "restart_alt",
    "restore_page",
    "search",
    "sell",
    "south",
    "star",
    "star_outline",
    "sync",
    "terminal",
    "tune",
    "unarchive",
    "undo",
    "verified",
    "visibility",
    "visibility_off",
    "warning",
    "widgets",
];

/// Imagination's drawing and navigation tools, the architecture's kinds, the padlock, the worktree
/// and the panels (Rust additions): drawn for Gitaverse.
const GITAVERSE_ICON_NAMES: [&str; 18] = [
    "brush_airbrush",
    "brush_eraser",
    "brush_ink",
    "brush_marker",
    "brush_pencil",
    "paint_bucket",
    "nav_pan",
    "nav_zoom",
    "nav_rotate",
    "kind_database",
    "kind_frontend",
    "kind_storage",
    "kind_worker",
    "lock",
    "worktree",
    "panel_bottom",
    "panel_left",
    "panel_right",
];

#[test]
fn every_icon_the_prototype_uses_is_embedded() {
    for name in TS_ICON_NAMES {
        let icon = IconName::from_name(name);
        assert!(icon.is_some(), "missing icon {name}");
        assert_eq!(icon.map(IconName::as_str), Some(name));
    }
    for name in GITAVERSE_ICON_NAMES {
        assert!(IconName::from_name(name).is_some(), "missing icon {name}");
    }
    assert_eq!(
        IconName::ALL.len(),
        TS_ICON_NAMES.len() + GITAVERSE_ICON_NAMES.len()
    );
    // In name order.
    assert!(
        IconName::ALL
            .windows(2)
            .all(|w| w[0].as_str() < w[1].as_str())
    );
    assert_eq!(IconName::from_name("no_such_icon"), None);
}

#[test]
fn every_icon_is_an_svg_path_in_the_material_em_box() {
    for icon in IconName::ALL {
        for fill in [false, true] {
            let svg = std::str::from_utf8(icon.svg(fill)).unwrap();
            assert!(
                svg.starts_with(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="M"#
                ),
                "{icon:?} {fill}"
            );
            assert!(svg.trim_end().ends_with("Z\"/></svg>"), "{icon:?} {fill}");
        }
    }
    // The filled variant differs where the font has a filled glyph.
    assert_ne!(IconName::Star.svg(false), IconName::Star.svg(true));
    // `star_outline` is the outlined star.
    assert_eq!(IconName::StarOutline.svg(false), IconName::Star.svg(false));
}

/// The numbers of an icon's path, as (x, y) pairs.
fn points(svg: &str) -> Vec<(f64, f64)> {
    let d = svg
        .split("d=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap();
    let numbers: Vec<f64> = d
        .split(['M', 'L', 'Z', ' '])
        .filter(|t| !t.is_empty())
        .map(|t| t.parse().unwrap())
        .collect();
    numbers.chunks(2).map(|p| (p[0], p[1])).collect()
}

#[test]
fn the_four_kind_icons_of_the_architecture_view_are_embedded_in_name_order_in_the_em_box() {
    let kinds = [
        (IconName::KindDatabase, "kind_database"),
        (IconName::KindFrontend, "kind_frontend"),
        (IconName::KindStorage, "kind_storage"),
        (IconName::KindWorker, "kind_worker"),
    ];
    for (icon, name) in kinds {
        assert_eq!(icon.as_str(), name);
        assert_eq!(IconName::from_name(name), Some(icon));
        for fill in [false, true] {
            let svg = std::str::from_utf8(icon.svg(fill)).unwrap();
            let points = points(svg);
            assert!(points.len() >= 4, "{name} {fill}");
            for (x, y) in points {
                assert!((0.0..=960.0).contains(&x), "{name} {fill}: x {x}");
                assert!((-960.0..=0.0).contains(&y), "{name} {fill}: y {y}");
            }
        }
        // The outlined and the filled glyphs differ.
        assert_ne!(icon.svg(false), icon.svg(true), "{name}");
    }
    let at = |icon: IconName| IconName::ALL.iter().position(|i| *i == icon).unwrap();
    assert_eq!(
        kinds.map(|(icon, _)| at(icon)),
        [
            at(IconName::Key) + 1,
            at(IconName::Key) + 2,
            at(IconName::Key) + 3,
            at(IconName::Key) + 4
        ]
    );
}

#[test]
fn asset_paths_round_trip() {
    assert_eq!(
        IconName::CallMerge.path(false),
        "icons/gitaverse/call_merge.svg"
    );
    assert_eq!(
        IconName::CallMerge.path(true),
        "icons/gitaverse/call_merge-fill.svg"
    );
    for icon in IconName::ALL {
        for fill in [false, true] {
            assert_eq!(IconName::from_path(icon.path(fill)), Some((*icon, fill)));
        }
    }
    assert_eq!(IconName::from_path("icons/check.svg"), None);
    assert_eq!(IconName::from_path("icons/gitaverse/nope.svg"), None);
}

struct Fallback;

impl AssetSource for Fallback {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok((path == "icons/check.svg").then_some(Cow::Borrowed(b"<svg/>".as_slice())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(if "icons/check.svg".starts_with(path) {
            vec!["icons/check.svg".into()]
        } else {
            Vec::new()
        })
    }
}

#[test]
fn the_asset_source_serves_icons_and_forwards_the_rest() {
    let alone = Assets::new();
    let close = alone.load(IconName::Close.path(false)).unwrap();
    assert_eq!(close.as_deref(), Some(IconName::Close.svg(false)));
    assert_eq!(alone.load("icons/check.svg").unwrap(), None);
    assert_eq!(alone.list(ICON_DIR).unwrap().len(), IconName::ALL.len() * 2);

    let both = Assets::new().with_fallback(Fallback);
    assert_eq!(
        both.load("icons/check.svg").unwrap().as_deref(),
        Some(b"<svg/>".as_slice())
    );
    assert!(
        both.list("icons/")
            .unwrap()
            .contains(&SharedString::from("icons/check.svg"))
    );
    assert_eq!(
        gpui_component::IconNamed::path(IconName::Undo),
        SharedString::from("icons/gitaverse/undo.svg")
    );
}

#[test]
fn badges_use_the_ts_colours_and_names() {
    let t = Theme::DARK;
    assert_eq!(badge_colors("A", &t), (t.add_bg, t.add));
    assert_eq!(badge_colors("M", &t), (t.warn_bg, t.warn));
    assert_eq!(badge_colors("D", &t), (t.del_bg, t.del));
    assert_eq!(badge_colors("R", &t), (t.accent_soft, t.accent));
    assert_eq!(badge_colors("C", &t), (t.del_bg, t.del));
    assert_eq!(badge_colors("!", &t), (t.del_bg, t.del));
    assert_eq!(badge_colors("?", &t), (t.surface, t.muted));
    assert_eq!(status_name("A"), Some("Added"));
    assert_eq!(status_name("!"), Some("Conflicted"));
    assert_eq!(status_name("?"), None);
}

#[test]
fn path_labels_split_the_directory_from_the_name() {
    assert_eq!(split_path("src/model/diff.ts"), ("src/model/", "diff.ts"));
    assert_eq!(split_path("README.md"), ("", "README.md"));
    assert_eq!(split_path("dir/"), ("dir/", ""));
}
