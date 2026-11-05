//! The diff pane's pictures (Rust addition): a changed drawing (`.imagination/**/drawing.json`)
//! or PNG image shows its two versions side by side as pictures instead of only its text or a
//! "Binary file" note. A drawing also offers "Open in Imagination"; "Raw diff" switches to the
//! text (or the note) and back.
//!
//! The bytes of both versions come with the diff (`DiffState::versions`, loaded by the store
//! through `GitBridge::file_versions`). A drawing is drawn by the injected
//! [`DrawingRenderer`] (the view crate that draws drawings is not a dependency of this one), on
//! GPUI's background executor; a PNG is shown as it is.

use std::sync::Arc;

use gitaverse_ui_model::imagination::{DrawingRenderer, is_drawing_file, is_png_file};
use gitaverse_ui_model::{FileSource, FileVersions};
use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, labelled, static_text};
use gpui::{
    AnyElement, Image, ImageFormat, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    Role, SharedString, StatefulInteractiveElement as _, Styled, StyledImage, div, img,
    prelude::FluentBuilder as _,
};

/// The long side of a drawing's picture, in image pixels.
pub const PICTURE_SIDE: u32 = 720;

/// The label of the button that opens the drawing in its Imagination tab.
pub const OPEN_IN_IMAGINATION: &str = "Open in Imagination";

/// Whether the diff pane shows `path` as pictures.
pub fn is_pictured(path: &str) -> bool {
    is_drawing_file(path) || is_png_file(path)
}

/// The two pictures of a file, once made.
#[derive(Clone, Default)]
pub struct Pictures {
    /// The older side (`None`: the file did not exist, or could not be drawn).
    pub before: Option<Arc<Image>>,
    /// The newer side.
    pub after: Option<Arc<Image>>,
    /// The file existed on the older side.
    pub had_before: bool,
    /// The file exists on the newer side.
    pub has_after: bool,
}

/// The pictures of `versions` of `path`: PNG files as they are, drawings through `renderer`.
/// Runs on a background thread.
pub fn make_pictures(
    path: &str,
    versions: &FileVersions,
    renderer: Option<&Arc<dyn DrawingRenderer>>,
) -> Pictures {
    let drawing = is_drawing_file(path);
    let picture = |bytes: &Option<Arc<[u8]>>| -> Option<Arc<Image>> {
        let bytes = bytes.as_ref()?;
        let png = if drawing {
            renderer?.thumbnail_png(bytes, PICTURE_SIDE)?
        } else {
            bytes.to_vec()
        };
        Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
    };
    Pictures {
        before: picture(&versions.before),
        after: picture(&versions.after),
        had_before: versions.before.is_some(),
        has_after: versions.after.is_some(),
    }
}

/// What the older and newer sides are called for the selected file.
pub fn side_names(src: FileSource) -> (&'static str, &'static str) {
    match src {
        FileSource::Wip => ("HEAD", "Working copy"),
        FileSource::Commit => ("Before (parent)", "After (this commit)"),
    }
}

/// One side: its name and its picture, or why there is none.
fn side(
    key: &'static str,
    name: &'static str,
    picture: Option<Arc<Image>>,
    existed: bool,
    t: &Theme,
) -> AnyElement {
    let missing = if existed {
        "Cannot be drawn"
    } else {
        "No file"
    };
    let label = match &picture {
        Some(_) => format!("{name} picture"),
        None => format!("{name}: {missing}"),
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(space::PX6)
        .child(
            div()
                .text_size(font::SMALL)
                .text_color(t.muted)
                .font_weight(font::MEDIUM)
                .child(name),
        )
        .child(
            labelled(SharedString::from(format!("diff-picture-{key}")), label)
                .debug_selector(move || format!("diff-picture-{key}"))
                .role(Role::Image)
                .flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .rounded(radius::CARD)
                .border_1()
                .border_color(t.line2)
                .bg(t.panel)
                .overflow_hidden()
                .map(|d| match picture {
                    Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Contain)),
                    None => d.child(
                        div()
                            .text_size(font::SMALL)
                            .text_color(t.faint)
                            .child(missing),
                    ),
                }),
        )
        .into_any_element()
}

/// What "Open in Imagination" runs.
pub type OpenHandler = Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static>;

/// The pictures panel in place of the hunks; `None` pictures while they are being made.
pub fn pictures_panel(
    path: &str,
    names: (&'static str, &'static str),
    pictures: Option<&Pictures>,
    open: Option<OpenHandler>,
    t: &Theme,
) -> AnyElement {
    let drawing = is_drawing_file(path);
    let what = if drawing { "drawing" } else { "image" };
    let body: AnyElement = match pictures {
        None => static_text("diff-pictures-loading", format!("Drawing the {what}…"))
            .text_size(font::UI)
            .text_color(t.muted)
            .into_any_element(),
        Some(p) => div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap(space::PX16)
            .child(side("before", names.0, p.before.clone(), p.had_before, t))
            .child(side("after", names.1, p.after.clone(), p.has_after, t))
            .into_any_element(),
    };
    div()
        .id("diff-pictures")
        .debug_selector(|| "diff-pictures".to_owned())
        .role(Role::Region)
        .aria_label(format!("Versions of the {what} {path}"))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(space::PX12)
        .p(space::PX16)
        .bg(t.code)
        .font_family(gitaverse_ui_theme::fonts::SANS)
        .when_some(open.filter(|_| drawing), |d, open| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::PX12)
                    .child(
                        div()
                            .flex_1()
                            .text_size(font::SMALL)
                            .text_color(t.muted)
                            .child("A drawing of Imagination, the repository's sketchbook."),
                    )
                    .child(
                        Button::new("diff-open-imagination", OPEN_IN_IMAGINATION)
                            .icon(gitaverse_ui_theme::IconName::Edit)
                            .small()
                            .primary()
                            .on_click(open),
                    ),
            )
        })
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl DrawingRenderer for Fake {
        fn thumbnail_png(&self, json: &[u8], _max_side: u32) -> Option<Vec<u8>> {
            (json == b"ok").then(|| b"\x89PNG drawn".to_vec())
        }
    }

    #[test]
    fn drawings_and_pngs_are_pictured() {
        assert!(is_pictured(".imagination/Sketch/drawing.json"));
        assert!(is_pictured(".imagination/Sketch/preview.png"));
        assert!(!is_pictured("src/main.rs"));
        let renderer: Arc<dyn DrawingRenderer> = Arc::new(Fake);
        let v = FileVersions {
            before: Some(Arc::from(&b"bad"[..])),
            after: Some(Arc::from(&b"ok"[..])),
        };
        let p = make_pictures(".imagination/S/drawing.json", &v, Some(&renderer));
        assert!(p.before.is_none() && p.had_before, "unreadable: no picture");
        assert_eq!(p.after.unwrap().bytes, b"\x89PNG drawn");
        // A PNG is shown as it is, a missing side is no file.
        let png = FileVersions {
            before: None,
            after: Some(Arc::from(&b"\x89PNG raw"[..])),
        };
        let p = make_pictures("a/b.png", &png, None);
        assert!(p.before.is_none() && !p.had_before);
        assert_eq!(p.after.unwrap().bytes, b"\x89PNG raw");
        // Without a renderer a drawing cannot be drawn.
        assert!(
            make_pictures(".imagination/S/drawing.json", &v, None)
                .after
                .is_none()
        );
    }
}
