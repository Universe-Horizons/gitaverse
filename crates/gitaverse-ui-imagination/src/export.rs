//! Flattening a drawing without the layer cache: the PNG export, the history's thumbnails and
//! the compare picture.
//!
//! [`render_flat`] draws the visible layers of one page at any scale (a layer's visibility and
//! opacity combined with its groups', [`Drawing::layer_effect`]). Strokes are scaled as vectors (their
//! points and sizes), so an export at 2× stays sharp, and a thumbnail is drawn small instead of
//! being drawn at full size and shrunk. A layer that is translucent or holds eraser strokes is
//! drawn on its own first, as the layer cache does, so its eraser strokes cut through that
//! layer only.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "pixel sizes of a canvas of at most 8192 per side, scaled at most 2×"
)]

use std::path::{Path, PathBuf};

use gitaverse_ui_model::imagination::{PagePicture, PagedPictures};
use image::ImageEncoder as _;
use tiny_skia::{BlendMode, Color, Pixmap, PixmapPaint, Transform};

use crate::diff::diff_notebooks;
use crate::format;
use crate::model::{BrushKind, Drawing, Layer, Notebook};
use crate::raster;

/// The most pages the diff pane shows pictures of.
pub const MAX_DIFF_PAGES: usize = 6;

/// The export scales offered.
pub const SCALES: [u32; 2] = [1, 2];

/// The options of a PNG export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportOptions {
    /// 1 or 2: the image is the canvas size times this.
    pub scale: u32,
    /// Leave the paper out (transparent where nothing is drawn).
    pub transparent: bool,
    /// Export every page (one file each, [`page_export_paths`]) instead of the current one.
    /// [`export_png`] draws one page whatever this says: the caller loops.
    pub all_pages: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            scale: 1,
            transparent: false,
            all_pages: false,
        }
    }
}

/// The files an export of `count` pages to `path` writes: `path` itself for one page, else
/// `<stem>-01.<ext>`, `<stem>-02.<ext>`, ... next to it (numbered from 1, zero-padded to at
/// least two digits; `png` when `path` has no extension).
pub fn page_export_paths(path: &Path, count: usize) -> Vec<PathBuf> {
    if count <= 1 {
        return vec![path.to_path_buf()];
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path.file_stem().map_or_else(
        || "drawing".to_owned(),
        |s| s.to_string_lossy().into_owned(),
    );
    let ext = path
        .extension()
        .map_or_else(|| "png".to_owned(), |s| s.to_string_lossy().into_owned());
    let width = count.to_string().len().max(2);
    (1..=count)
        .map(|n| parent.join(format!("{stem}-{n:0width$}.{ext}")))
        .collect()
}

/// How many other names [`page_export_choices`] tries before giving up.
pub const MAX_EXPORT_RENAMES: usize = 99;

/// The sets of files an export of `count` pages to `path` may write, in order of preference:
/// [`page_export_paths`] of `path`, then of `<stem>-2.<ext>`, `<stem>-3.<ext>`, ... (up to
/// [`MAX_EXPORT_RENAMES`] more). The save dialog only asked about `path`, which a multi-page
/// export never writes, so the export takes the first set none of whose files exist.
pub fn page_export_choices(path: &Path, count: usize) -> Vec<Vec<PathBuf>> {
    let mut out = vec![page_export_paths(path, count)];
    if count <= 1 {
        return out;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path.file_stem().map_or_else(
        || "drawing".to_owned(),
        |s| s.to_string_lossy().into_owned(),
    );
    let ext = path
        .extension()
        .map_or_else(|| "png".to_owned(), |s| s.to_string_lossy().into_owned());
    out.extend(
        (2..=MAX_EXPORT_RENAMES + 1)
            .map(|k| page_export_paths(&parent.join(format!("{stem}-{k}.{ext}")), count)),
    );
    out
}

/// Whether `layer` holds eraser strokes.
pub fn has_eraser(layer: &Layer) -> bool {
    layer
        .strokes
        .iter()
        .any(|s| s.brush == BrushKind::Eraser && !s.is_fill())
}

/// The scale that fits a `width` × `height` canvas in `max_side` pixels (never above 1).
pub fn fit_scale(width: u32, height: u32, max_side: u32) -> f32 {
    let long = width.max(height).max(1);
    (max_side as f32 / long as f32).min(1.0)
}

/// The visible layers of `d` composited at `scale`, on its paper when `background`.
pub fn render_flat(d: &Drawing, scale: f32, background: bool) -> Option<Pixmap> {
    let w = ((d.width as f32 * scale).round() as u32).max(1);
    let h = ((d.height as f32 * scale).round() as u32).max(1);
    let mut out = Pixmap::new(w, h)?;
    if background {
        let bg = d.background;
        out.fill(Color::from_rgba8(bg.r, bg.g, bg.b, 255));
    }
    let mut temp: Option<Pixmap> = None;
    for (i, layer) in d.layers.iter().enumerate() {
        let effect = d.layer_effect(i);
        if !effect.visible || effect.opacity <= 0.0 || layer.strokes.is_empty() {
            continue;
        }
        if effect.opacity >= 1.0 && !has_eraser(layer) {
            raster::render_layer_scaled(&mut out, layer, scale);
            continue;
        }
        if temp.is_none() {
            temp = Pixmap::new(w, h);
        }
        let Some(t) = temp.as_mut() else { continue };
        t.fill(Color::TRANSPARENT);
        raster::render_layer_scaled(t, layer, scale);
        out.draw_pixmap(
            0,
            0,
            t.as_ref(),
            &PixmapPaint {
                opacity: effect.opacity.clamp(0.0, 1.0),
                blend_mode: BlendMode::SourceOver,
                quality: tiny_skia::FilterQuality::Nearest,
            },
            Transform::identity(),
            None,
        );
    }
    Some(out)
}

/// Encodes a premultiplied pixmap as an RGBA PNG (straight alpha).
pub fn encode_rgba_png(p: &Pixmap) -> Option<Vec<u8>> {
    let mut rgba = Vec::with_capacity(p.data().len());
    for c in p.pixels() {
        let c = c.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &rgba,
            p.width(),
            p.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(out)
}

/// The PNG export of `d`: its visible layers flattened at `options.scale`, on its paper unless
/// `options.transparent`.
pub fn export_png(d: &Drawing, options: ExportOptions) -> Option<Vec<u8>> {
    let scale = options.scale.clamp(1, 2) as f32;
    encode_rgba_png(&render_flat(d, scale, !options.transparent)?)
}

/// A thumbnail of `d`, `max_side` pixels on its long side at most (on its paper).
pub fn thumbnail(d: &Drawing, max_side: u32) -> Option<Pixmap> {
    render_flat(d, fit_scale(d.width, d.height, max_side), true)
}

/// A PNG thumbnail of the first page of the `drawing.json` in `json`, `None` when it cannot
/// be read.
pub fn thumbnail_png(json: &[u8], max_side: u32) -> Option<Vec<u8>> {
    let nb = format::from_json(json).ok()?;
    thumbnail_page_png(&nb.pages.first()?.drawing, max_side)
}

fn thumbnail_page_png(d: &Drawing, max_side: u32) -> Option<Vec<u8>> {
    crate::preview::encode_png(&thumbnail(d, max_side)?)
}

/// The diff pane's pictures of two versions of a `drawing.json` (see
/// [`gitaverse_ui_model::imagination::DrawingRenderer::page_pictures`]): one unlabelled pair
/// for a one-page drawing (on both sides, or on the only side there is), when either side
/// exists but cannot be read, or when nothing changed, else a labelled pair per changed page, at most [`MAX_DIFF_PAGES`].
pub fn page_pictures(before: Option<&[u8]>, after: Option<&[u8]>, max_side: u32) -> PagedPictures {
    let read = |b: Option<&[u8]>| b.and_then(|b| format::from_json(b).ok());
    let (old, new) = (read(before), read(after));
    // A side whose bytes exist but cannot be read (corrupt, or from a newer format) is not
    // a missing file: show one unlabelled pair, so that side says it cannot be drawn instead
    // of every page of the other side passing for added or removed.
    let unreadable = (before.is_some() && old.is_none()) || (after.is_some() && new.is_none());
    let empty = Notebook { pages: Vec::new() };
    let first = |nb: &Option<Notebook>| {
        nb.as_ref()
            .and_then(|n| n.pages.first())
            .and_then(|p| thumbnail_page_png(&p.drawing, max_side))
    };
    let single = |nb: &Option<Notebook>| nb.as_ref().is_some_and(|n| n.pages.len() == 1);
    let one_pair = || PagedPictures {
        pages: vec![PagePicture {
            label: String::new(),
            before: first(&old),
            after: first(&new),
        }],
        changed: 1,
    };
    let same_single_page = match (&old, &new) {
        (Some(o), Some(n)) => {
            single(&old)
                && single(&new)
                && o.pages.first().map(|p| p.id) == n.pages.first().map(|p| p.id)
        }
        (None, Some(_)) => single(&new),
        (Some(_), None) => single(&old),
        (None, None) => true,
    };
    if unreadable || same_single_page {
        return one_pair();
    }
    let (o, n) = (
        old.as_ref().unwrap_or(&empty),
        new.as_ref().unwrap_or(&empty),
    );
    let diff = diff_notebooks(o, n);
    let changed: Vec<_> = diff.changed().map(|(_, p)| p).collect();
    if changed.is_empty() {
        return one_pair();
    }
    let pages = changed
        .iter()
        .take(MAX_DIFF_PAGES)
        .map(|p| PagePicture {
            label: p.label(),
            before: p
                .old
                .and_then(|i| o.pages.get(i))
                .and_then(|page| thumbnail_page_png(&page.drawing, max_side)),
            after: p
                .new
                .and_then(|i| n.pages.get(i))
                .and_then(|page| thumbnail_page_png(&page.drawing, max_side)),
        })
        .collect();
    PagedPictures {
        pages,
        changed: changed.len(),
    }
}

/// The renderer `gitaverse-desktop` hands the diff pane: thumbnails of `drawing.json` versions
/// (the diff view crate cannot depend on this one).
#[derive(Debug, Clone, Copy, Default)]
pub struct ThumbnailRenderer;

impl gitaverse_ui_model::imagination::DrawingRenderer for ThumbnailRenderer {
    fn thumbnail_png(&self, drawing_json: &[u8], max_side: u32) -> Option<Vec<u8>> {
        thumbnail_png(drawing_json, max_side)
    }

    fn page_pictures(
        &self,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
        max_side: u32,
    ) -> PagedPictures {
        page_pictures(before, after, max_side)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Rgb8, Stroke, StrokePoint};

    fn drawing() -> Drawing {
        let mut d = Drawing::new(200, 100);
        d.background = Rgb8::new(250, 250, 240);
        let mut s = Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::new(255, 0, 0),
            size: 20.0,
            opacity: 1.0,
            points: vec![
                StrokePoint::new(20.0, 50.0, 1.0),
                StrokePoint::new(180.0, 50.0, 1.0),
            ],
            fill: None,
            dynamics: None,
        };
        s.quantize();
        d.layers[0].strokes.push(s);
        let mut hidden = Layer::new("Hidden");
        hidden.visible = false;
        hidden.strokes.push(Stroke {
            color: Rgb8::new(0, 0, 255),
            ..d.layers[0].strokes[0].clone()
        });
        d.layers.push(hidden);
        d
    }

    #[test]
    fn exports_are_flattened_pngs_at_1x_and_2x() {
        let d = drawing();
        let one = export_png(&d, ExportOptions::default()).unwrap();
        let img = image::load_from_memory(&one).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (200, 100));
        // The paper, opaque; the red line; the hidden blue layer left out.
        assert_eq!(img.get_pixel(2, 2).0, [250, 250, 240, 255]);
        assert_eq!(img.get_pixel(100, 50).0, [255, 0, 0, 255]);
        let two = export_png(
            &d,
            ExportOptions {
                scale: 2,
                ..ExportOptions::default()
            },
        )
        .unwrap();
        let img2 = image::load_from_memory(&two).unwrap().to_rgba8();
        assert_eq!(img2.dimensions(), (400, 200));
        assert_eq!(img2.get_pixel(200, 100).0, [255, 0, 0, 255]);
        // Twice the size: the line is twice as thick (radius 10 at 1×, 20 at 2×).
        assert_eq!(img2.get_pixel(200, 100 + 17).0[0], 255);
        assert_eq!(img.get_pixel(100, 50 + 17).0, [250, 250, 240, 255]);
        // The same drawing gives the same bytes.
        assert_eq!(export_png(&d, ExportOptions::default()).unwrap(), one);
    }

    #[test]
    fn a_transparent_export_has_no_paper() {
        let img = image::load_from_memory(
            &export_png(
                &drawing(),
                ExportOptions {
                    transparent: true,
                    ..ExportOptions::default()
                },
            )
            .unwrap(),
        )
        .unwrap()
        .to_rgba8();
        assert_eq!(img.get_pixel(2, 2).0[3], 0);
        assert_eq!(img.get_pixel(100, 50).0, [255, 0, 0, 255]);
    }

    #[test]
    fn page_export_paths_are_numbered_and_padded() {
        let p = Path::new("/out/moon.png");
        assert_eq!(page_export_paths(p, 1), [PathBuf::from("/out/moon.png")]);
        assert_eq!(page_export_paths(p, 0), [PathBuf::from("/out/moon.png")]);
        let nine = page_export_paths(p, 9);
        assert_eq!(nine.len(), 9);
        assert_eq!(nine[0], PathBuf::from("/out/moon-01.png"));
        assert_eq!(nine[8], PathBuf::from("/out/moon-09.png"));
        let many = page_export_paths(p, 120);
        assert_eq!(many[0], PathBuf::from("/out/moon-001.png"));
        assert_eq!(many[119], PathBuf::from("/out/moon-120.png"));
        assert_eq!(
            page_export_paths(Path::new("/out/moon"), 2),
            [
                PathBuf::from("/out/moon-01.png"),
                PathBuf::from("/out/moon-02.png")
            ]
        );
    }

    #[test]
    fn page_export_choices_try_other_names_for_several_pages() {
        let p = Path::new("/out/moon.png");
        assert_eq!(
            page_export_choices(p, 1),
            [vec![PathBuf::from("/out/moon.png")]]
        );
        let choices = page_export_choices(p, 2);
        assert_eq!(choices.len(), MAX_EXPORT_RENAMES + 1);
        assert_eq!(choices[0], page_export_paths(p, 2));
        assert_eq!(
            choices[1],
            [
                PathBuf::from("/out/moon-2-01.png"),
                PathBuf::from("/out/moon-2-02.png")
            ]
        );
        assert_eq!(choices[2][1], PathBuf::from("/out/moon-3-02.png"));
    }

    #[test]
    fn hidden_and_translucent_groups_apply_to_their_layers() {
        use crate::model::{Group, GroupId};
        let mut d = drawing();
        d.background = Rgb8::WHITE;
        d.layers[0].group = Some(GroupId(1));
        d.groups.push(Group::new(GroupId(1), "G", None));
        let px = |d: &Drawing| {
            let p = render_flat(d, 1.0, true).unwrap();
            raster::pixel_rgba(&p, 100, 50).unwrap()
        };
        assert_eq!(px(&d), [255, 0, 0, 255]);
        d.groups[0].opacity = 0.5;
        let half = px(&d);
        assert!(
            (126..=129).contains(&half[1]),
            "red at 50 % over white: {half:?}"
        );
        assert_eq!(half[0], 255);
        d.groups[0].visible = false;
        assert_eq!(
            px(&d),
            [255, 255, 255, 255],
            "a hidden group hides its layer"
        );
    }

    fn two_page_json(change_second: bool) -> Vec<u8> {
        let mut nb = Notebook::from_drawing(drawing());
        let mut second = nb.blank_page();
        second.name = "Cover".into();
        if change_second {
            second.drawing.layers[0].strokes = drawing().layers[0].strokes.clone();
        }
        nb.pages.push(second);
        format::to_json(&nb).into_bytes()
    }

    #[test]
    fn page_pictures_show_the_changed_pages() {
        use gitaverse_ui_model::imagination::DrawingRenderer as _;
        // One page on both sides: one unlabelled pair, as the default.
        let one = format::to_json(&Notebook::from_drawing(drawing())).into_bytes();
        let mut moved = drawing();
        moved.layers[0].strokes.clear();
        let other = format::to_json(&Notebook::from_drawing(moved)).into_bytes();
        let p = page_pictures(Some(&one), Some(&other), 64);
        assert_eq!(p.changed, 1);
        assert_eq!(p.pages.len(), 1);
        assert_eq!(p.pages[0].label, "");
        assert!(p.pages[0].before.is_some() && p.pages[0].after.is_some());
        // An added one-page file: no before.
        let added = page_pictures(None, Some(&one), 64);
        assert_eq!(added.pages.len(), 1);
        assert!(added.pages[0].before.is_none());
        assert!(added.pages[0].after.is_some());
        // Two pages, only the second changed: its pair, labelled.
        let p = page_pictures(Some(&two_page_json(false)), Some(&two_page_json(true)), 64);
        assert_eq!(p.changed, 1);
        assert_eq!(p.pages.len(), 1);
        assert_eq!(p.pages[0].label, "Page 2 · Cover");
        // From one page to two: the added page, with no before.
        let p = page_pictures(Some(&one), Some(&two_page_json(true)), 64);
        assert_eq!(p.changed, 1);
        assert_eq!(p.pages[0].label, "Page 2 · Cover (added)");
        assert!(p.pages[0].before.is_none() && p.pages[0].after.is_some());
        // An added multi-page file: every page, at most MAX_DIFF_PAGES pictures.
        let mut nb = Notebook::from_drawing(drawing());
        for _ in 0..8 {
            let page = nb.blank_page();
            nb.pages.push(page);
        }
        let big = format::to_json(&nb).into_bytes();
        let p = page_pictures(None, Some(&big), 32);
        assert_eq!(p.changed, 9);
        assert_eq!(p.pages.len(), MAX_DIFF_PAGES);
        assert!(p.pages.iter().all(|x| x.before.is_none()));
        // Nothing changed: the first page, unlabelled.
        let two = two_page_json(true);
        let p = page_pictures(Some(&two), Some(&two), 32);
        assert_eq!(p.pages.len(), 1);
        assert_eq!(p.pages[0].label, "");
        // Through the trait.
        assert_eq!(
            ThumbnailRenderer.page_pictures(Some(&two), Some(&two), 32),
            p
        );
    }

    #[test]
    fn an_unreadable_side_gives_one_unlabelled_pair() {
        // A multi-page drawing against a corrupt (or newer-format) version: not every page
        // added, but one pair whose unreadable side has no picture.
        let two = two_page_json(true);
        let corrupt = b"{ not a drawing".as_slice();
        for (before, after) in [
            (Some(corrupt), Some(&two[..])),
            (Some(&two[..]), Some(corrupt)),
        ] {
            let p = page_pictures(before, after, 32);
            assert_eq!(p.changed, 1);
            assert_eq!(p.pages.len(), 1);
            assert_eq!(p.pages[0].label, "");
            assert_eq!(p.pages[0].before.is_some(), before != Some(corrupt));
            assert_eq!(p.pages[0].after.is_some(), after != Some(corrupt));
        }
    }

    #[test]
    fn thumbnails_fit_and_read_drawing_json() {
        let json = format::to_json(&Notebook::from_drawing(drawing()));
        let png = thumbnail_png(json.as_bytes(), 50).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (50, 25));
        assert!(thumbnail_png(b"not json", 50).is_none());
        assert_eq!(fit_scale(2560, 1600, 5120), 1.0);
    }
}
