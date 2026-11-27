//! SVG path data (`M 10 10 C 20 0 40 0 50 10`) flattened into polylines, one per subpath, for
//! `stroke_path`. Every command of the SVG 1.1 path grammar is read: `M L H V C S Q T A Z` and
//! their relative lower-case forms, implicit repeats, and numbers without separators
//! (`10-5`, `1.5.5`, arc flags written together).

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    reason = "curve maths with the usual one-letter names; segment counts are small"
)]

/// A point in canvas pixels.
pub type Pt = (f32, f32);

/// The longest chord of a flattened curve, canvas pixels.
const FLATTEN_STEP: f32 = 1.5;
/// The most segments one curve command may become.
const MAX_SEGMENTS: usize = 4000;

/// One subpath: the pen goes down at its first point and lifts at its last.
#[derive(Debug, Clone, PartialEq)]
pub struct Subpath {
    /// The flattened points, in drawing order (a closed subpath ends at its start).
    pub points: Vec<Pt>,
}

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lexer<'_> {
    fn skip(&mut self) {
        while self
            .s
            .get(self.i)
            .is_some_and(|c| c.is_ascii_whitespace() || *c == b',')
        {
            self.i += 1;
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip();
        self.i >= self.s.len()
    }

    fn command(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() && c != b'e' && c != b'E' {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }

    fn has_number(&mut self) -> bool {
        self.skip();
        self.s
            .get(self.i)
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, b'.' | b'-' | b'+'))
    }

    fn number(&mut self) -> Result<f32, String> {
        self.skip();
        let start = self.i;
        let mut j = self.i;
        if matches!(self.s.get(j), Some(b'-' | b'+')) {
            j += 1;
        }
        let mut digits = 0;
        while self.s.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
            digits += 1;
        }
        if self.s.get(j) == Some(&b'.') {
            j += 1;
            while self.s.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return Err(format!("expected a number at character {}", start + 1));
        }
        if matches!(self.s.get(j), Some(b'e' | b'E')) {
            let mut k = j + 1;
            if matches!(self.s.get(k), Some(b'-' | b'+')) {
                k += 1;
            }
            if self.s.get(k).is_some_and(u8::is_ascii_digit) {
                while self.s.get(k).is_some_and(u8::is_ascii_digit) {
                    k += 1;
                }
                j = k;
            }
        }
        let text = std::str::from_utf8(&self.s[start..j]).map_err(|e| e.to_string())?;
        let v: f32 = text
            .parse()
            .map_err(|_| format!("bad number `{text}` at character {}", start + 1))?;
        if !v.is_finite() {
            return Err(format!("number `{text}` is out of range"));
        }
        self.i = j;
        Ok(v)
    }

    fn flag(&mut self) -> Result<bool, String> {
        self.skip();
        match self.s.get(self.i) {
            Some(b'0') => {
                self.i += 1;
                Ok(false)
            }
            Some(b'1') => {
                self.i += 1;
                Ok(true)
            }
            _ => Err(format!(
                "expected an arc flag (0 or 1) at character {}",
                self.i + 1
            )),
        }
    }

    fn pair(&mut self) -> Result<Pt, String> {
        Ok((self.number()?, self.number()?))
    }
}

fn dist(a: Pt, b: Pt) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

fn segments(len: f32) -> usize {
    ((len / FLATTEN_STEP).ceil() as usize).clamp(2, MAX_SEGMENTS)
}

fn cubic(out: &mut Vec<Pt>, p0: Pt, p1: Pt, p2: Pt, p3: Pt) {
    let n = segments(dist(p0, p1) + dist(p1, p2) + dist(p2, p3));
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
        out.push((
            a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0,
            a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1,
        ));
    }
}

fn quad(out: &mut Vec<Pt>, p0: Pt, p1: Pt, p2: Pt) {
    let n = segments(dist(p0, p1) + dist(p1, p2));
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let (a, b, c) = (u * u, 2.0 * u * t, t * t);
        out.push((
            a * p0.0 + b * p1.0 + c * p2.0,
            a * p0.1 + b * p1.1 + c * p2.1,
        ));
    }
}

/// An elliptical arc from `p0` to `p1` (SVG 1.1 implementation notes F.6.5 and F.6.6).
fn arc(out: &mut Vec<Pt>, p0: Pt, radii: Pt, rotation_deg: f32, large: bool, sweep: bool, p1: Pt) {
    let (mut rx, mut ry) = (radii.0.abs(), radii.1.abs());
    if dist(p0, p1) <= f32::EPSILON {
        return;
    }
    if rx <= f32::EPSILON || ry <= f32::EPSILON {
        out.push(p1);
        return;
    }
    let phi = rotation_deg.to_radians();
    let (sin, cos) = phi.sin_cos();
    let dx = (p0.0 - p1.0) / 2.0;
    let dy = (p0.1 - p1.1) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let k = lambda.sqrt();
        rx *= k;
        ry *= k;
    }
    let num = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = if den > 0.0 { (num / den).sqrt() } else { 0.0 };
    if large == sweep {
        coef = -coef;
    }
    let cx1 = coef * rx * y1 / ry;
    let cy1 = -coef * ry * x1 / rx;
    let cx = cos * cx1 - sin * cy1 + f32::midpoint(p0.0, p1.0);
    let cy = sin * cx1 + cos * cy1 + f32::midpoint(p0.1, p1.1);
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        if a.is_finite() { a } else { 0.0 }
    };
    let theta1 = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut delta = angle(
        (x1 - cx1) / rx,
        (y1 - cy1) / ry,
        (-x1 - cx1) / rx,
        (-y1 - cy1) / ry,
    );
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }
    let n = segments(delta.abs() * rx.max(ry));
    for i in 1..=n {
        let th = theta1 + delta * i as f32 / n as f32;
        let (s, c) = th.sin_cos();
        out.push((
            cos * rx * c - sin * ry * s + cx,
            sin * rx * c + cos * ry * s + cy,
        ));
    }
    // The last point exactly where the command ends.
    if let Some(last) = out.last_mut() {
        *last = p1;
    }
}

/// Parses SVG path data into flattened subpaths. A subpath that is only a move (`M 5 5`) is
/// dropped; `M 5 5 Z` or `M 5 5 L 5 5` is a dot.
///
/// # Errors
///
/// A message naming the problem and its character position.
pub fn parse(d: &str) -> Result<Vec<Subpath>, String> {
    let mut lx = Lexer {
        s: d.as_bytes(),
        i: 0,
    };
    let mut out: Vec<Subpath> = Vec::new();
    let mut cur: Vec<Pt> = Vec::new();
    let mut drawn = false;
    let mut pos: Pt = (0.0, 0.0);
    let mut start: Pt = (0.0, 0.0);
    // The second control point of the last C/S (for S) or the control point of the last Q/T
    // (for T).
    let mut last_cubic: Option<Pt> = None;
    let mut last_quad: Option<Pt> = None;
    let mut prev: Option<u8> = None;
    let finish = |cur: &mut Vec<Pt>, drawn: &mut bool, out: &mut Vec<Subpath>| {
        if *drawn && !cur.is_empty() {
            out.push(Subpath {
                points: std::mem::take(cur),
            });
        }
        cur.clear();
        *drawn = false;
    };
    while !lx.at_end() {
        let cmd = match lx.command() {
            Some(c) => c,
            None => match prev {
                Some(b'M') if lx.has_number() => b'L',
                Some(b'm') if lx.has_number() => b'l',
                Some(c) if lx.has_number() && !matches!(c, b'Z' | b'z') => c,
                _ => {
                    return Err(format!(
                        "expected a path command (M, L, C, Q, A, Z, ...) at character {}",
                        lx.i + 1
                    ));
                }
            },
        };
        if prev.is_none() && !matches!(cmd, b'M' | b'm') {
            return Err("path data must start with M (move to)".to_owned());
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { pos } else { (0.0, 0.0) };
        let abs = |p: Pt| (p.0 + base.0, p.1 + base.1);
        let mut next_cubic = None;
        let mut next_quad = None;
        match cmd.to_ascii_uppercase() {
            b'M' => {
                finish(&mut cur, &mut drawn, &mut out);
                pos = abs(lx.pair()?);
                start = pos;
                cur.push(pos);
            }
            b'L' => {
                pos = abs(lx.pair()?);
                cur.push(pos);
                drawn = true;
            }
            b'H' => {
                let x = lx.number()? + base.0;
                pos = (x, pos.1);
                cur.push(pos);
                drawn = true;
            }
            b'V' => {
                let y = lx.number()? + base.1;
                pos = (pos.0, y);
                cur.push(pos);
                drawn = true;
            }
            b'C' => {
                let (c1, c2, p) = (abs(lx.pair()?), abs(lx.pair()?), abs(lx.pair()?));
                cubic(&mut cur, pos, c1, c2, p);
                next_cubic = Some(c2);
                pos = p;
                drawn = true;
            }
            b'S' => {
                let c1 = last_cubic.map_or(pos, |c| (2.0 * pos.0 - c.0, 2.0 * pos.1 - c.1));
                let (c2, p) = (abs(lx.pair()?), abs(lx.pair()?));
                cubic(&mut cur, pos, c1, c2, p);
                next_cubic = Some(c2);
                pos = p;
                drawn = true;
            }
            b'Q' => {
                let (c, p) = (abs(lx.pair()?), abs(lx.pair()?));
                quad(&mut cur, pos, c, p);
                next_quad = Some(c);
                pos = p;
                drawn = true;
            }
            b'T' => {
                let c = last_quad.map_or(pos, |c| (2.0 * pos.0 - c.0, 2.0 * pos.1 - c.1));
                let p = abs(lx.pair()?);
                quad(&mut cur, pos, c, p);
                next_quad = Some(c);
                pos = p;
                drawn = true;
            }
            b'A' => {
                let radii = lx.pair()?;
                let rotation = lx.number()?;
                let large = lx.flag()?;
                let sweep = lx.flag()?;
                let p = abs(lx.pair()?);
                arc(&mut cur, pos, radii, rotation, large, sweep, p);
                pos = p;
                drawn = true;
            }
            b'Z' => {
                if cur.last().is_some_and(|l| dist(*l, start) > f32::EPSILON) {
                    cur.push(start);
                }
                drawn = true;
                pos = start;
                finish(&mut cur, &mut drawn, &mut out);
                // A command after Z without a move starts a new subpath at the start point.
                cur.push(start);
            }
            other => {
                return Err(format!(
                    "unknown path command `{}` at character {}",
                    other as char, lx.i
                ));
            }
        }
        last_cubic = next_cubic;
        last_quad = next_quad;
        prev = Some(cmd);
    }
    finish(&mut cur, &mut drawn, &mut out);
    if out.is_empty() {
        return Err(
            "the path draws nothing (it has no line, curve or Z after its move)".to_owned(),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Pt, b: Pt) -> bool {
        dist(a, b) < 1e-3
    }

    #[test]
    fn lines_and_relative_commands() {
        let p = parse("M10 10 L20 10 l0 10 h-10 v-10 z").unwrap();
        assert_eq!(p.len(), 1);
        let pts = &p[0].points;
        assert!(close(pts[0], (10.0, 10.0)));
        assert!(close(pts[1], (20.0, 10.0)));
        assert!(close(pts[2], (20.0, 20.0)));
        assert!(close(pts[3], (10.0, 20.0)));
        assert!(close(*pts.last().unwrap(), (10.0, 10.0)));
    }

    #[test]
    fn implicit_repeats_and_packed_numbers() {
        let p = parse("M0,0 10-5.5.5 20 0 0").unwrap();
        let pts = &p[0].points;
        assert_eq!(pts.len(), 4);
        assert!(close(pts[1], (10.0, -5.5)));
        assert!(close(pts[2], (0.5, 20.0)));
        assert!(close(pts[3], (0.0, 0.0)));
    }

    #[test]
    fn curves_end_where_they_should() {
        let p = parse("M0 0 C 0 50 100 50 100 0 S 200 -50 200 0 Q 250 50 300 0 T 400 0").unwrap();
        let pts = &p[0].points;
        assert!(pts.len() > 50);
        assert!(close(*pts.last().unwrap(), (400.0, 0.0)));
        assert!(pts.iter().any(|q| close(*q, (100.0, 0.0))));
    }

    #[test]
    fn an_arc_is_a_half_circle() {
        let p = parse("M 0 0 A 50 50 0 0 1 100 0").unwrap();
        let pts = &p[0].points;
        assert!(close(*pts.last().unwrap(), (100.0, 0.0)));
        // Sweep 1 goes through negative y (clockwise on screen from the left point).
        let top = pts.iter().map(|q| q.1).fold(f32::INFINITY, f32::min);
        assert!((top + 50.0).abs() < 0.5, "{top}");
        for q in pts {
            assert!((dist(*q, (50.0, 0.0)) - 50.0).abs() < 0.5);
        }
        // Packed flags.
        assert!(parse("M0 0a50 50 0 01100 0").is_ok());
    }

    #[test]
    fn several_subpaths_and_errors() {
        let p = parse("M0 0 L10 0 M20 0 L30 0").unwrap();
        assert_eq!(p.len(), 2);
        assert!(parse("L10 10").is_err());
        assert!(parse("M10 10").is_err());
        assert!(parse("M10 10 X 5").is_err());
        assert!(parse("M10 10 L 5").is_err());
        // A dot.
        assert_eq!(parse("M5 5 Z").unwrap()[0].points, vec![(5.0, 5.0)]);
    }
}
