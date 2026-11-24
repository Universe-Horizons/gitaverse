//! Box blur of 4-byte-per-pixel pictures. It makes the page spread's soft neighbours: three
//! box passes approximate a Gaussian. Pure, no GPUI, deterministic integer arithmetic.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::chunks_exact_to_as_chunks,
    reason = "pixel indices and 8-bit channels: the values are bounded by the picture size and 255"
)]

/// The number of horizontal + vertical box passes: three approximate a Gaussian.
pub const PASSES: usize = 3;

/// One pixel while blurring: colour channels multiplied by alpha, then alpha, all scaled by
/// [`SCALE`] so that faint pixels keep their colour through the rounding of each pass.
type Px = [u64; 4];

/// Fixed-point scale of the working values.
const SCALE: u64 = 256;

/// `pixels` blurred. `pixels` holds `width` × `height` pixels of four bytes each, row by row
/// with no padding, alpha last, straight (not premultiplied) alpha. The order of the three
/// colour bytes does not matter (RGBA or BGRA): each is blurred the same way, so GPUI's BGRA
/// frames go in as they are. `radius` is the box radius in pixels of each of the [`PASSES`]
/// horizontal and vertical passes (a box of 2·radius+1 pixels). Radius 0 returns an exact
/// copy. Pixels beyond the border repeat the border pixel (clamped edges), so an opaque
/// picture stays opaque to its edges. Colour is blurred weighted by alpha and divided back,
/// so transparent pixels do not darken their neighbours. `None` when `pixels.len()` is not
/// `width * height * 4` (computed with checked arithmetic, no overflow).
#[must_use]
pub fn box_blur_rgba8(pixels: &[u8], width: u32, height: u32, radius: u32) -> Option<Vec<u8>> {
    let w = usize::try_from(width).ok()?;
    let h = usize::try_from(height).ok()?;
    let count = w.checked_mul(h)?;
    if count.checked_mul(4)? != pixels.len() {
        return None;
    }
    if radius == 0 || count == 0 {
        return Some(pixels.to_vec());
    }
    let r = usize::try_from(radius.min(width.max(height))).ok()?;

    let mut buf: Vec<Px> = pixels
        .chunks_exact(4)
        .map(|p| {
            let a = u64::from(p.get(3).copied().unwrap_or(0));
            let c = |i: usize| u64::from(p.get(i).copied().unwrap_or(0)) * a * SCALE;
            [c(0), c(1), c(2), a * SCALE]
        })
        .collect();

    // One scratch line (padded by the radius on both sides) and one output line.
    let longest = w.max(h);
    let mut padded: Vec<Px> = Vec::with_capacity(longest + 2 * r);
    let mut line: Vec<Px> = Vec::with_capacity(longest);
    for _ in 0..PASSES {
        for row in buf.chunks_exact_mut(w) {
            line.clear();
            line.extend_from_slice(row);
            box_line(&line, row.iter_mut(), r, &mut padded);
        }
        for x in 0..w {
            line.clear();
            line.extend(buf.iter().skip(x).step_by(w).copied());
            box_line(&line, buf.iter_mut().skip(x).step_by(w), r, &mut padded);
        }
    }

    let mut out = Vec::with_capacity(pixels.len());
    for p in &buf {
        let a = p[3];
        let alpha = ((a + SCALE / 2) / SCALE).min(255) as u8;
        if alpha == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let un = |c: u64| ((c + a / 2) / a).min(255) as u8;
            out.extend_from_slice(&[un(p[0]), un(p[1]), un(p[2]), alpha]);
        }
    }
    Some(out)
}

/// Writes the rounded box mean of `src` (clamped edges, radius `r`) into `dst`, with a
/// running sum: O(n) whatever the radius.
fn box_line<'a>(src: &[Px], dst: impl Iterator<Item = &'a mut Px>, r: usize, padded: &mut Vec<Px>) {
    let Some(&first) = src.first() else { return };
    let Some(&last) = src.last() else { return };
    padded.clear();
    padded.extend(std::iter::repeat_n(first, r));
    padded.extend_from_slice(src);
    padded.extend(std::iter::repeat_n(last, r));

    let n = 2 * r + 1;
    let n64 = n as u64;
    let mut sum = [0u64; 4];
    for p in padded.iter().take(n) {
        for (s, v) in sum.iter_mut().zip(p) {
            *s += v;
        }
    }
    let mut leaving = padded.iter();
    let mut entering = padded.iter().skip(n);
    for d in dst.take(src.len()) {
        for (o, s) in d.iter_mut().zip(&sum) {
            *o = (s + n64 / 2) / n64;
        }
        if let (Some(out_p), Some(in_p)) = (leaving.next(), entering.next()) {
            for ((s, o), i) in sum.iter_mut().zip(out_p).zip(in_p) {
                *s = *s + i - o;
            }
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::chunks_exact_to_as_chunks,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test data"
)]
mod tests {
    use super::*;

    fn noise(n: usize) -> Vec<u8> {
        let mut s = 12345u32;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (s >> 24) as u8
            })
            .collect()
    }

    fn at(p: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * w + x) * 4;
        [p[i], p[i + 1], p[i + 2], p[i + 3]]
    }

    #[test]
    fn radius_zero_is_a_copy() {
        let p = noise(7 * 5 * 4);
        assert_eq!(box_blur_rgba8(&p, 7, 5, 0).unwrap(), p);
    }

    #[test]
    fn a_wrong_length_is_refused() {
        let p = vec![0u8; 4 * 4 * 4];
        assert!(box_blur_rgba8(&p[..63], 4, 4, 1).is_none());
        let mut longer = p.clone();
        longer.push(0);
        assert!(box_blur_rgba8(&longer, 4, 4, 1).is_none());
        assert_eq!(box_blur_rgba8(&[], 0, 0, 3), Some(vec![]));
        assert!(box_blur_rgba8(&[], u32::MAX, u32::MAX, 3).is_none());
    }

    #[test]
    fn a_uniform_picture_stays_uniform() {
        for px in [[10u8, 200, 90, 255], [200, 100, 50, 128]] {
            let p: Vec<u8> = px.iter().copied().cycle().take(9 * 6 * 4).collect();
            assert_eq!(box_blur_rgba8(&p, 9, 6, 3).unwrap(), p);
        }
    }

    #[test]
    fn it_is_deterministic() {
        let p = noise(16 * 12 * 4);
        assert_eq!(box_blur_rgba8(&p, 16, 12, 3), box_blur_rgba8(&p, 16, 12, 3));
    }

    #[test]
    fn a_dot_spreads_symmetrically() {
        let w = 31;
        let mut p = [0u8, 0, 0, 255].repeat(w * w);
        let c = 15;
        p[(c * w + c) * 4..(c * w + c) * 4 + 3].fill(255);
        let r = 2;
        let o = box_blur_rgba8(&p, 31, 31, r as u32).unwrap();
        assert!(at(&o, w, c, c)[0] < 255);
        for d in 1..=PASSES * r {
            let l = at(&o, w, c - d, c);
            assert_eq!(l, at(&o, w, c + d, c));
            assert_eq!(l, at(&o, w, c, c - d));
            assert_eq!(l, at(&o, w, c, c + d));
        }
        for d in 1..=r {
            assert!(at(&o, w, c + d, c)[0] > 0);
        }
        let far = PASSES * r + 1;
        assert_eq!(at(&o, w, c + far, c + far), [0, 0, 0, 255]);
        assert_eq!(at(&o, w, c - far, c - far), [0, 0, 0, 255]);
    }

    #[test]
    fn mass_is_kept() {
        let w = 41;
        let mut p = [0u8, 0, 0, 255].repeat(w * w);
        for (x, y) in [(20, 20), (18, 22), (22, 19)] {
            p[(y * w + x) * 4] = 255;
        }
        let sum = |b: &[u8]| b.chunks_exact(4).map(|q| u64::from(q[0])).sum::<u64>() as f64;
        let o = box_blur_rgba8(&p, 41, 41, 2).unwrap();
        let (a, b) = (sum(&p), sum(&o));
        assert!((a - b).abs() / a < 0.01, "{a} vs {b}");
    }

    #[test]
    fn transparency_does_not_darken() {
        let w = 24;
        let mut p = vec![0u8; w * w * 4];
        for y in 8..16 {
            for x in 8..16 {
                let i = (y * w + x) * 4;
                p[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let o = box_blur_rgba8(&p, 24, 24, 2).unwrap();
        for q in o.chunks_exact(4).filter(|q| q[3] > 0) {
            assert!(q[0] >= 253 && q[1] <= 2 && q[2] <= 2, "{q:?}");
        }
        assert!(at(&o, w, 6, 12)[3] < 255);
        assert!(at(&o, w, 12, 12)[3] > at(&o, w, 6, 12)[3]);
        assert_eq!(at(&o, w, 0, 0)[3], 0);
    }

    #[test]
    fn channel_order_does_not_matter() {
        let p = noise(13 * 9 * 4);
        let swap = |v: &[u8]| {
            let mut s = v.to_vec();
            for q in s.chunks_exact_mut(4) {
                q.swap(0, 2);
            }
            s
        };
        assert_eq!(
            box_blur_rgba8(&swap(&p), 13, 9, 3).unwrap(),
            swap(&box_blur_rgba8(&p, 13, 9, 3).unwrap())
        );
    }

    #[test]
    fn an_opaque_picture_stays_opaque_at_its_edges() {
        let mut p = noise(20 * 20 * 4);
        for q in p.chunks_exact_mut(4) {
            q[3] = 255;
        }
        let o = box_blur_rgba8(&p, 20, 20, 5).unwrap();
        assert!(o.chunks_exact(4).all(|q| q[3] == 255));
    }

    #[test]
    fn a_radius_larger_than_the_picture_is_safe() {
        let p = noise(3 * 2 * 4);
        assert_eq!(box_blur_rgba8(&p, 3, 2, 100).unwrap().len(), p.len());
    }
}
