//! Image MIME sniffing by magic number (the path is only consulted for SVG, which has no
//! magic). Port of `text/sniff-mime.ts`.

use crate::js;

const BMP_DIB_SIZES: [u32; 7] = [12, 40, 52, 56, 64, 108, 124];
/// Bytes of the head inspected for SVG markup.
const SVG_WINDOW: usize = 4096;

/// Whether `bytes` holds the ASCII `text` at `offset`.
fn ascii_at(bytes: &[u8], offset: usize, text: &str) -> bool {
    bytes
        .get(offset..)
        .is_some_and(|rest| rest.starts_with(text.as_bytes()))
}

/// Removes every non-overlapping match of `open … close` (shortest match, like the regex
/// `open[\s\S]*?close`), scanning left to right.
fn remove_delimited(text: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        let after_open = start + open.len();
        match rest.get(after_open..).and_then(|tail| tail.find(close)) {
            Some(close_at) => {
                out.push_str(rest.get(..start).unwrap_or_default());
                rest = rest
                    .get(after_open + close_at + close.len()..)
                    .unwrap_or_default();
            }
            // No closing delimiter after this opening, so none after any later one either.
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// Length of a doctype match starting at `s` (which starts with `<!doctype`), following the
/// regex `<!doctype(?:[^>[]|\[[\s\S]*?])*>`, or `None` when it does not match there.
fn doctype_len(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = "<!doctype".len();
    loop {
        match bytes.get(i)? {
            b'>' => return Some(i + 1),
            b'[' => {
                let close = memchr::memchr(b']', bytes.get(i + 1..)?)?;
                i += close + 2;
            }
            _ => i += 1,
        }
    }
}

/// Removes every match of `<!doctype(?:[^>[]|\[[\s\S]*?])*>`, scanning left to right.
fn remove_doctypes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut search_from = 0;
    while let Some(found) = rest.get(search_from..).and_then(|t| t.find("<!doctype")) {
        let start = search_from + found;
        match rest.get(start..).and_then(doctype_len) {
            Some(len) => {
                out.push_str(rest.get(..start).unwrap_or_default());
                rest = rest.get(start + len..).unwrap_or_default();
                search_from = 0;
            }
            // A later `<!doctype` may still match (e.g. inside an unclosed bracket).
            None => search_from = start + 1,
        }
    }
    out.push_str(rest);
    out
}

fn looks_like_svg(bytes: &[u8], path_hint: bool) -> bool {
    let head = bytes.get(..SVG_WINDOW).unwrap_or(bytes);
    // TextDecoder's default strips a leading BOM; invalid sequences become U+FFFD.
    let head = head.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(head);
    let lower = String::from_utf8_lossy(head).to_lowercase();
    let Some(idx) = lower.find("<svg") else {
        return false;
    };
    let next = lower.get(idx + 4..).and_then(|t| t.chars().next());
    if let Some(c) = next
        && !(js::is_js_whitespace(c) || matches!(c, '>' | '/' | ':'))
    {
        return false;
    }
    if path_hint {
        return true;
    }
    // Without a path hint the document prolog may only hold an XML declaration, comments, a
    // doctype (possibly with an internal subset in brackets) or whitespace.
    let prolog = lower.get(..idx).unwrap_or_default();
    let prolog = remove_delimited(prolog, "<?xml", "?>");
    let prolog = remove_delimited(&prolog, "<!--", "-->");
    let prolog = remove_doctypes(&prolog);
    js::trim(&prolog).is_empty()
}

/// Returns the image MIME type of a buffer by its magic number (PNG, JPEG, GIF, WebP, AVIF,
/// TIFF, BMP, ICO), or `image/svg+xml` for SVG markup, or `None` for anything else. `path` is
/// only used to accept an SVG root element after other markup when the file is named `*.svg`;
/// extensionless or mislabelled raster images are still recognised by content.
pub fn sniff_mime(bytes: &[u8], path: Option<&str>) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if ascii_at(bytes, 0, "GIF87a") || ascii_at(bytes, 0, "GIF89a") {
        return Some("image/gif");
    }
    if ascii_at(bytes, 0, "RIFF") && ascii_at(bytes, 8, "WEBP") {
        return Some("image/webp");
    }
    if ascii_at(bytes, 4, "ftyp") && (ascii_at(bytes, 8, "avif") || ascii_at(bytes, 8, "avis")) {
        return Some("image/avif");
    }
    if bytes.starts_with(&[0x49, 0x49, 0x2a, 0x00]) || bytes.starts_with(&[0x4d, 0x4d, 0x00, 0x2a])
    {
        return Some("image/tiff");
    }
    if ascii_at(bytes, 0, "BM")
        && let Some(&[a, b, c, d]) = bytes.get(14..18)
        && BMP_DIB_SIZES.contains(&u32::from_le_bytes([a, b, c, d]))
    {
        return Some("image/bmp");
    }
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00])
        && let Some(&[lo, hi]) = bytes.get(4..6)
        && u16::from_le_bytes([lo, hi]) > 0
    {
        return Some("image/x-icon");
    }
    // `.svgz` is gzip-compressed and would never contain readable markup.
    let svg_path = path.is_some_and(|p| {
        p.len() >= 4
            && p.get(p.len() - 4..)
                .is_some_and(|ext| ext.eq_ignore_ascii_case(".svg"))
    });
    let head = bytes.get(..SVG_WINDOW).unwrap_or(bytes);
    if memchr::memchr(0, head).is_none() && looks_like_svg(bytes, svg_path) {
        return Some("image/svg+xml");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn padded(head: &[u8], len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        b[..head.len()].copy_from_slice(head);
        b
    }

    fn sniff(bytes: &[u8]) -> Option<&'static str> {
        sniff_mime(bytes, None)
    }

    fn text(s: &str) -> &[u8] {
        s.as_bytes()
    }

    #[test]
    fn detects_png_jpeg_gif87a_89a_webp() {
        assert_eq!(
            sniff(&padded(
                &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
                64
            )),
            Some("image/png")
        );
        assert_eq!(
            sniff(&padded(&[0xff, 0xd8, 0xff, 0xe0], 64)),
            Some("image/jpeg")
        );
        assert_eq!(sniff(text("GIF87a......")), Some("image/gif"));
        assert_eq!(sniff(text("GIF89a......")), Some("image/gif"));
        assert_eq!(
            sniff(text("RIFF\u{1}\u{2}\u{3}\u{4}WEBPVP8 ")),
            Some("image/webp")
        );
    }

    #[test]
    fn does_not_confuse_other_riff_containers_with_webp() {
        assert_eq!(sniff(text("RIFF\u{1}\u{2}\u{3}\u{4}WAVEfmt ")), None);
    }

    #[test]
    fn detects_bmp_only_with_a_plausible_dib_header_ico_tiff_and_avif() {
        let mut bmp = padded(&[0x42, 0x4d], 30);
        bmp[14] = 40;
        assert_eq!(sniff(&bmp), Some("image/bmp"));
        assert_eq!(
            sniff(text(
                "BM is a text file starting with BM, nothing more here"
            )),
            None
        );
        assert_eq!(sniff(text("BM")), None);
        assert_eq!(sniff(&[0, 0, 1, 0, 2, 0, 0, 0]), Some("image/x-icon"));
        assert_eq!(sniff(&[0, 0, 1, 0, 0, 0, 0, 0]), None);
        assert_eq!(sniff(&[0x49, 0x49, 0x2a, 0]), Some("image/tiff"));
        assert_eq!(sniff(&[0x4d, 0x4d, 0, 0x2a]), Some("image/tiff"));
        assert_eq!(sniff(text("\0\0\0 ftypavif")), Some("image/avif"));
        assert_eq!(sniff(text("\0\0\0 ftypavis")), Some("image/avif"));
        assert_eq!(sniff(text("\0\0\0 ftypisom")), None);
    }

    #[test]
    fn detects_svg_with_and_without_prolog_bom_and_path() {
        assert_eq!(
            sniff(text("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>")),
            Some("image/svg+xml")
        );
        assert_eq!(
            sniff(text(
                "<?xml version=\"1.0\"?>\n<!-- c -->\n<!DOCTYPE svg PUBLIC \"x\" \"y\">\n<svg width=\"1\"/>"
            )),
            Some("image/svg+xml")
        );
        assert_eq!(sniff(text("\u{feff}<SVG></SVG>")), Some("image/svg+xml"));
        assert_eq!(
            sniff(text("<svg:svg xmlns:svg=\"x\"/>")),
            Some("image/svg+xml")
        );
        assert_eq!(
            sniff(text(
                "<!DOCTYPE svg [ <!ENTITY ns \"http://www.w3.org/2000/svg\"> ]>\n<svg/>"
            )),
            Some("image/svg+xml")
        );
    }

    #[test]
    fn rejects_svg_lookalikes() {
        assert_eq!(sniff(text("<svgfoo/>")), None);
        assert_eq!(sniff(text("<html><body><svg></svg></body></html>")), None);
        assert_eq!(sniff(text("this mentions <svg> in prose")), None);
    }

    #[test]
    fn accepts_svg_after_other_content_only_when_the_path_says_svg() {
        let doc = text("<html><svg></svg></html>");
        assert_eq!(sniff_mime(doc, Some("icons/a.svg")), Some("image/svg+xml"));
        assert_eq!(sniff_mime(doc, Some("icons/A.SVG")), Some("image/svg+xml"));
        assert_eq!(sniff_mime(doc, Some("icons/a.txt")), None);
        assert_eq!(sniff_mime(doc, Some("a.svgz")), None);
    }

    #[test]
    fn sniffs_extensionless_and_mislabelled_images_by_content() {
        let png = padded(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], 64);
        assert_eq!(sniff_mime(&png, Some("LICENSE")), Some("image/png"));
        assert_eq!(sniff_mime(&png, Some("photo.jpg")), Some("image/png"));
        assert_eq!(
            sniff_mime(&png, Some("dir with spaces/img")),
            Some("image/png")
        );
    }

    #[test]
    fn returns_none_for_text_empty_and_truncated_input() {
        assert_eq!(sniff(text("hello")), None);
        assert_eq!(sniff(&[]), None);
        assert_eq!(sniff(&[0x89, 0x50]), None);
        assert_eq!(sniff(&[0xff, 0xd8]), None);
        assert_eq!(sniff(text("GIF8")), None);
    }

    #[test]
    fn does_not_call_binary_data_with_nuls_svg() {
        assert_eq!(sniff(&[0, 0x3c, 0x73, 0x76, 0x67]), None);
    }

    #[test]
    fn prolog_removal_follows_the_ts_regexes() {
        assert_eq!(
            remove_delimited("a<?xml x?>b<?xml y", "<?xml", "?>"),
            "ab<?xml y"
        );
        assert_eq!(remove_delimited("<!-->-->x", "<!--", "-->"), "x");
        assert_eq!(remove_doctypes("<!doctype [a>]>x"), "x");
        // The first doctype's bracket never closes before the end; the second one matches.
        assert_eq!(
            remove_doctypes("<!doctype [ <!doctype > x"),
            "<!doctype [  x"
        );
        assert_eq!(remove_doctypes("<!doctype a"), "<!doctype a");
    }
}
