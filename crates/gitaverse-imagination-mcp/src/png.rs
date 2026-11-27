//! The pictures the server returns: PNG encoding, the scaled-down copy for the client, and
//! base64.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "image sizes are small positive integers"
)]

use image::{ImageEncoder, RgbImage, imageops};
use tiny_skia::Pixmap;

/// The longest side of the image returned in a tool result by default (the full size goes to
/// disk); `render`'s `max_side` changes it.
pub const MAX_RETURNED_SIDE: u32 = 1024;
/// The smallest `max_side` accepted.
pub const MIN_MAX_SIDE: u32 = 128;
/// The largest `max_side` accepted (larger images cost the client a lot and gain little).
pub const MAX_MAX_SIDE: u32 = 4096;

/// The opaque RGB pixels of a frame (the viewport's frames are opaque).
fn rgb(p: &Pixmap) -> Vec<u8> {
    p.pixels()
        .iter()
        .flat_map(|c| {
            let c = c.demultiply();
            [c.red(), c.green(), c.blue()]
        })
        .collect()
}

fn encode(rgb: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgb, width, height, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(out)
}

/// A frame encoded for `render`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame {
    /// The full-size PNG.
    pub full: Vec<u8>,
    /// The copy for the client.
    pub returned: Vec<u8>,
    /// The copy's size.
    pub returned_size: (u32, u32),
}

/// A frame as a PNG, full size, and the copy for the client (at most [`MAX_RETURNED_SIDE`]
/// on its long side, area-averaged), with that copy's size.
pub fn encode_frame(p: &Pixmap) -> Option<EncodedFrame> {
    encode_frame_within(p, MAX_RETURNED_SIDE)
}

/// [`encode_frame`] with the client's copy at most `max_side` on its long side.
pub fn encode_frame_within(p: &Pixmap, max_side: u32) -> Option<EncodedFrame> {
    let max_side = max_side.max(1);
    let (w, h) = (p.width(), p.height());
    let pixels = rgb(p);
    let full = encode(&pixels, w, h)?;
    let long = w.max(h);
    if long <= max_side {
        return Some(EncodedFrame {
            returned: full.clone(),
            full,
            returned_size: (w, h),
        });
    }
    let scale = max_side as f32 / long as f32;
    let (sw, sh) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    let img = RgbImage::from_raw(w, h, pixels)?;
    let small = imageops::resize(&img, sw, sh, imageops::FilterType::Triangle);
    let returned = encode(small.as_raw(), sw, sh)?;
    Some(EncodedFrame {
        full,
        returned,
        returned_size: (sw, sh),
    })
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding (RFC 4648 §4).
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let sextet = |shift: u32| char::from(ALPHABET[((n >> shift) & 63) as usize]);
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if chunk.len() > 1 { sextet(6) } else { '=' });
        out.push(if chunk.len() > 2 { sextet(0) } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn a_large_frame_is_returned_scaled_down() {
        let mut p = Pixmap::new(2048, 1000).unwrap();
        p.fill(tiny_skia::Color::WHITE);
        let e = encode_frame(&p).unwrap();
        assert_eq!(e.returned_size, (1024, 500));
        assert!(e.returned.len() < e.full.len());
        let p = Pixmap::new(300, 200).unwrap();
        let e = encode_frame(&p).unwrap();
        assert_eq!(e.returned_size, (300, 200));
        assert_eq!(e.full, e.returned);
        let p = Pixmap::new(2048, 1000).unwrap();
        let e = encode_frame_within(&p, 2048).unwrap();
        assert_eq!(e.returned_size, (2048, 1000));
        let e = encode_frame_within(&p, 512).unwrap();
        assert_eq!(e.returned_size, (512, 250));
    }
}
