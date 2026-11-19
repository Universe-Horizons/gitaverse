//! The diff pane's pictures (Rust addition): a changed drawing (`.imagination/**/drawing.json`)
//! or PNG image shows its two versions side by side as pictures instead of only its text or a
//! "Binary file" note. A drawing also offers "Open in Imagination"; "Raw diff" switches to the
//! text (or the note) and back.
//!
//! The bytes of both versions come with the diff (`DiffState::versions`, loaded by the store
//! through `GitBridge::file_versions`). A drawing is drawn by the injected
//! [`DrawingRenderer`] (the view crate that draws drawings is not a dependency of this one), on
//! GPUI's background executor; a PNG is shown as it is. A drawing with several pages shows the
//! pairs of its changed pages one under the other, each captioned with its page
//! ([`DrawingRenderer::page_pictures`]).

use std::sync::Arc;

use gitaverse_ui_model::imagination::{DrawingRenderer, is_drawing_file, is_png_file};
use gitaverse_ui_model::{FileSource, FileVersions};
use gitaverse_ui_theme::Theme;
use gitaverse_ui_theme::metrics::{font, radius, space};
use gitaverse_ui_theme::widgets::{Button, labelled, scroll_area, static_text};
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

/// The height of one page's pair of pictures when a drawing shows several pages.
const PAGE_ROW_HEIGHT: f32 = 300.0;

/// One picture of a file, once made.
pub type Picture = Option<Arc<Image>>;

/// The pictures of a file, once made.
#[derive(Clone, Default)]
pub struct Pictures {
    /// The older side of the first pair (`None`: the file did not exist, or could not be
    /// drawn).
    pub before: Picture,
    /// The newer side of the first pair.
    pub after: Picture,
    /// The file existed on the older side.
    pub had_before: bool,
    /// The file exists on the newer side.
    pub has_after: bool,
    /// Every pair shown: its caption (empty for a one-page drawing or an image), older and
    /// newer side. A drawing with several pages has one pair per changed page.
    pub pages: Vec<(String, Picture, Picture)>,
    /// How many pages changed (more than `pages` holds when the renderer caps them).
    pub changed: usize,
}

impl Pictures {
    /// Whether the pictures are one uncaptioned pair (an image, or a one-page drawing).
    pub fn is_single(&self) -> bool {
        self.pages.len() <= 1 && self.pages.first().is_none_or(|(l, _, _)| l.is_empty())
    }
}

/// The pictures of `versions` of `path`: PNG files as they are, drawings through `renderer`.
/// Runs on a background thread.
pub fn make_pictures(
    path: &str,
    versions: &FileVersions,
    renderer: Option<&Arc<dyn DrawingRenderer>>,
) -> Pictures {
    let image =
        |png: Option<Vec<u8>>| png.map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b)));
    let (pages, changed) = if is_drawing_file(path) {
        match renderer {
            Some(r) => {
                let paged = r.page_pictures(
                    versions.before.as_deref(),
                    versions.after.as_deref(),
                    PICTURE_SIDE,
                );
                let pages: Vec<(String, Picture, Picture)> = paged
                    .pages
                    .into_iter()
                    .map(|p| (p.label, image(p.before), image(p.after)))
                    .collect();
                (pages, paged.changed)
            }
            None => (vec![(String::new(), None, None)], 1),
        }
    } else {
        let raw = |b: &Option<Arc<[u8]>>| image(b.as_ref().map(|b| b.to_vec()));
        (
            vec![(String::new(), raw(&versions.before), raw(&versions.after))],
            1,
        )
    };
    let (before, after) = pages
        .first()
        .map(|(_, b, a)| (b.clone(), a.clone()))
        .unwrap_or_default();
    Pictures {
        before,
        after,
        had_before: versions.before.is_some(),
        has_after: versions.after.is_some(),
        pages,
        changed,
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
    key: &str,
    name: &'static str,
    picture: Option<Arc<Image>>,
    existed: bool,
    t: &Theme,
) -> AnyElement {
    let key = key.to_owned();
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
                .debug_selector({
                    let key = key.clone();
                    move || format!("diff-picture-{key}")
                })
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
        Some(p) if p.is_single() => div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap(space::PX16)
            .child(side("before", names.0, p.before.clone(), p.had_before, t))
            .child(side("after", names.1, p.after.clone(), p.has_after, t))
            .into_any_element(),
        Some(p) => paged_body(p, names, t),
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

/// The pairs of a drawing's changed pages, one under the other with their captions.
fn paged_body(p: &Pictures, names: (&'static str, &'static str), t: &Theme) -> AnyElement {
    let mut list = scroll_area("diff-pictures-pages")
        .flex_1()
        .min_h_0()
        .gap(space::PX16);
    if p.pages.len() < p.changed {
        list = list.child(
            static_text(
                "diff-pictures-count",
                format!("Showing {} of {} changed pages", p.pages.len(), p.changed),
            )
            .text_size(font::SMALL)
            .text_color(t.muted),
        );
    }
    for (k, (label, before, after)) in p.pages.iter().enumerate() {
        list = list.child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(space::PX6)
                .child(
                    static_text(SharedString::from(format!("diff-page-{k}")), label.clone())
                        .text_size(font::UI)
                        .font_weight(font::SEMIBOLD),
                )
                .child(
                    div()
                        .flex()
                        .h(gpui::px(PAGE_ROW_HEIGHT))
                        .gap(space::PX16)
                        .child(side(
                            &format!("before-{k}"),
                            names.0,
                            before.clone(),
                            before.is_some(),
                            t,
                        ))
                        .child(side(
                            &format!("after-{k}"),
                            names.1,
                            after.clone(),
                            after.is_some(),
                            t,
                        )),
                ),
        );
    }
    list.into_any_element()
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
        assert_eq!(p.after.as_ref().unwrap().bytes, b"\x89PNG raw");
        assert!(p.is_single());
        // Without a renderer a drawing cannot be drawn.
        assert!(
            make_pictures(".imagination/S/drawing.json", &v, None)
                .after
                .is_none()
        );
    }

    struct Paged;

    impl DrawingRenderer for Paged {
        fn thumbnail_png(&self, _json: &[u8], _max_side: u32) -> Option<Vec<u8>> {
            Some(b"\x89PNG one".to_vec())
        }

        fn page_pictures(
            &self,
            _before: Option<&[u8]>,
            _after: Option<&[u8]>,
            _max_side: u32,
        ) -> gitaverse_ui_model::imagination::PagedPictures {
            use gitaverse_ui_model::imagination::{PagePicture, PagedPictures};
            PagedPictures {
                pages: vec![
                    PagePicture {
                        label: "Page 1 · Cover".to_owned(),
                        before: Some(b"\x89PNG a".to_vec()),
                        after: Some(b"\x89PNG b".to_vec()),
                    },
                    PagePicture {
                        label: "Page 2 · Moon (added)".to_owned(),
                        before: None,
                        after: Some(b"\x89PNG c".to_vec()),
                    },
                ],
                changed: 3,
            }
        }
    }

    #[test]
    fn a_drawing_with_several_pages_has_one_captioned_pair_per_changed_page() {
        let v = FileVersions {
            before: Some(Arc::from(&b"{}"[..])),
            after: Some(Arc::from(&b"{}"[..])),
        };
        let paged: Arc<dyn DrawingRenderer> = Arc::new(Paged);
        let p = make_pictures(".imagination/S/drawing.json", &v, Some(&paged));
        assert!(!p.is_single());
        assert_eq!(p.changed, 3);
        let labels: Vec<&str> = p.pages.iter().map(|(l, _, _)| l.as_str()).collect();
        assert_eq!(labels, ["Page 1 · Cover", "Page 2 · Moon (added)"]);
        assert!(p.pages[1].1.is_none() && p.pages[1].2.is_some());
        assert_eq!(p.before.unwrap().bytes, b"\x89PNG a");
        // The trait's default (one page) keeps the single uncaptioned pair.
        let single: Arc<dyn DrawingRenderer> = Arc::new(Fake);
        let ok = FileVersions {
            before: Some(Arc::from(&b"ok"[..])),
            after: Some(Arc::from(&b"ok"[..])),
        };
        let p = make_pictures(".imagination/S/drawing.json", &ok, Some(&single));
        assert!(p.is_single());
        assert_eq!((p.pages.len(), p.changed), (1, 1));
    }
}
