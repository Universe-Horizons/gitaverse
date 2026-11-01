//! A small glob matcher over `/`-separated repository paths, linear in the path's length.
//!
//! Supported: `*` (any run of characters inside one segment), `?` (one character), `**` as a
//! whole segment (any number of segments, none included) and `{a,b}` alternatives. Everything
//! else is literal. A pattern matches the whole path.
//!
//! The matcher never backtracks exponentially, so a pattern from a user's settings cannot stall
//! the window:
//!
//! - `{a,b}` is expanded when the pattern is compiled, bounded by [`MAX_ALTERNATIVES`] per
//!   group and [`MAX_EXPANSIONS`] in all; braces do not nest;
//! - segments are matched by a dynamic program over (pattern segment, path segment), so `**`
//!   costs O(pattern segments × path segments);
//! - inside one segment, `*` and `?` use the greedy two-pointer wildcard algorithm, which
//!   returns to the last `*` only, so a segment costs O(pattern length × segment length).

use std::sync::Arc;

/// The longest pattern accepted, in bytes.
pub const MAX_GLOB_LEN: usize = 256;
/// The most alternatives one `{…}` group may hold.
pub const MAX_ALTERNATIVES: usize = 8;
/// The most patterns the `{…}` groups of one pattern may expand to.
pub const MAX_EXPANSIONS: usize = 64;

/// Why a pattern was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobError {
    /// The pattern is empty.
    Empty,
    /// Longer than [`MAX_GLOB_LEN`].
    TooLong,
    /// A `{` inside a `{…}` group.
    NestedBraces,
    /// A `{` without its `}`, or a `}` without its `{`.
    UnbalancedBraces,
    /// A group with more than [`MAX_ALTERNATIVES`] alternatives.
    TooManyAlternatives,
    /// The groups expand to more than [`MAX_EXPANSIONS`] patterns.
    TooManyExpansions,
    /// An empty segment (`a//b`, a leading or trailing `/`).
    EmptySegment,
}

impl GlobError {
    /// A sentence for settings errors.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Empty => "the pattern is empty",
            Self::TooLong => "the pattern is longer than 256 characters",
            Self::NestedBraces => "braces inside braces are not supported",
            Self::UnbalancedBraces => "a brace is not closed",
            Self::TooManyAlternatives => "a {…} group has more than 8 alternatives",
            Self::TooManyExpansions => "the {…} groups expand to more than 64 patterns",
            Self::EmptySegment => "the pattern has an empty path segment",
        }
    }
}

impl std::fmt::Display for GlobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.describe())
    }
}

impl std::error::Error for GlobError {}

/// One token of a segment pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    /// A literal byte.
    Lit(u8),
    /// `?`: one character.
    Any,
    /// `*`: any run of characters.
    Star,
}

/// One segment of a pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    /// `**`.
    GlobStar,
    /// A segment pattern.
    Pattern(Box<[Tok]>),
}

/// A compiled pattern.
#[derive(Debug, Clone)]
pub struct Glob {
    source: Arc<str>,
    alternatives: Box<[Box<[Seg]>]>,
}

impl PartialEq for Glob {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

impl Eq for Glob {}

impl Glob {
    /// Compiles `pattern`.
    ///
    /// # Errors
    ///
    /// [`GlobError`] for a pattern outside the limits above.
    pub fn new(pattern: &str) -> Result<Self, GlobError> {
        if pattern.is_empty() {
            return Err(GlobError::Empty);
        }
        if pattern.len() > MAX_GLOB_LEN {
            return Err(GlobError::TooLong);
        }
        let alternatives = expand(pattern)?
            .iter()
            .map(|p| compile(p))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            source: Arc::from(pattern),
            alternatives: alternatives.into(),
        })
    }

    /// The pattern as written.
    pub fn as_str(&self) -> &str {
        &self.source
    }

    /// Whether `path` (`/`-separated, relative to the repository) matches.
    pub fn matches(&self, path: &str) -> bool {
        self.matches_segments(&split_path(path))
    }

    /// Whether the path split into `segments` ([`split_path`]) matches: several patterns tried
    /// on one path split it once.
    pub fn matches_segments(&self, segments: &[&[u8]]) -> bool {
        self.alternatives
            .iter()
            .any(|segs| match_segments(segs, segments))
    }
}

/// The segments of a `/`-separated path, for [`Glob::matches_segments`].
pub fn split_path(path: &str) -> Vec<&[u8]> {
    path.split('/').map(str::as_bytes).collect()
}

/// The patterns `{…}` groups expand to, in order.
fn expand(pattern: &str) -> Result<Vec<String>, GlobError> {
    let mut out = vec![String::new()];
    let mut rest = pattern;
    while let Some(open) = rest.find(['{', '}']) {
        if rest.as_bytes()[open] == b'}' {
            return Err(GlobError::UnbalancedBraces);
        }
        let (head, tail) = rest.split_at(open);
        let tail = &tail[1..];
        let close = tail.find('}').ok_or(GlobError::UnbalancedBraces)?;
        let group = &tail[..close];
        if group.contains('{') {
            return Err(GlobError::NestedBraces);
        }
        let options: Vec<&str> = group.split(',').collect();
        if options.len() > MAX_ALTERNATIVES {
            return Err(GlobError::TooManyAlternatives);
        }
        if out.len() * options.len() > MAX_EXPANSIONS {
            return Err(GlobError::TooManyExpansions);
        }
        out = out
            .iter()
            .flat_map(|prefix| {
                options
                    .iter()
                    .map(move |option| format!("{prefix}{head}{option}"))
            })
            .collect();
        rest = &tail[close + 1..];
    }
    for p in &mut out {
        p.push_str(rest);
    }
    Ok(out)
}

/// The segments of one brace-free pattern.
fn compile(pattern: &str) -> Result<Box<[Seg]>, GlobError> {
    pattern
        .split('/')
        .map(|seg| match seg {
            "" => Err(GlobError::EmptySegment),
            "**" => Ok(Seg::GlobStar),
            _ => {
                let mut toks: Vec<Tok> = Vec::with_capacity(seg.len());
                for b in seg.bytes() {
                    match b {
                        // `**` inside a segment is one `*`.
                        b'*' if toks.last() == Some(&Tok::Star) => {}
                        b'*' => toks.push(Tok::Star),
                        b'?' => toks.push(Tok::Any),
                        _ => toks.push(Tok::Lit(b)),
                    }
                }
                Ok(Seg::Pattern(toks.into()))
            }
        })
        .collect()
}

/// Whether `pattern` matches all of `path`: a dynamic program over the two segment lists,
/// one row at a time (`next` is the row of the following pattern segment).
///
/// A pattern segment before the first `**` (or after the last) matches exactly one path segment
/// at its place, so those are compared first: most patterns that fail, fail there, without the
/// table.
fn match_segments(pattern: &[Seg], path: &[&[u8]]) -> bool {
    let (mut pattern, mut path) = (pattern, path);
    while let (Some(Seg::Pattern(toks)), Some(first)) = (pattern.first(), path.first()) {
        if !match_segment(toks, first) {
            return false;
        }
        pattern = &pattern[1..];
        path = &path[1..];
    }
    while let (Some(Seg::Pattern(toks)), Some(last)) = (pattern.last(), path.last()) {
        if !match_segment(toks, last) {
            return false;
        }
        pattern = &pattern[..pattern.len() - 1];
        path = &path[..path.len() - 1];
    }
    if pattern.is_empty() {
        return path.is_empty();
    }
    let n = path.len();
    // `next[j]`: the pattern segments after the current one match `path[j..]`.
    let mut next = vec![false; n + 1];
    next[n] = true;
    let mut row = vec![false; n + 1];
    for seg in pattern.iter().rev() {
        match seg {
            Seg::GlobStar => {
                row[n] = next[n];
                for j in (0..n).rev() {
                    step();
                    row[j] = next[j] || row[j + 1];
                }
            }
            Seg::Pattern(toks) => {
                row[n] = false;
                for j in (0..n).rev() {
                    step();
                    row[j] = next[j + 1] && match_segment(toks, path[j]);
                }
            }
        }
        std::mem::swap(&mut row, &mut next);
    }
    next[0]
}

/// The start of the character after the one at `i`.
fn next_char(text: &[u8], i: usize) -> usize {
    let mut j = i + 1;
    while j < text.len() && (text[j] & 0xC0) == 0x80 {
        j += 1;
    }
    j
}

/// Whether `toks` match all of `text`: the greedy two-pointer wildcard match, which only ever
/// returns to the last `*` (enough for patterns of `*`, `?` and literals).
fn match_segment(toks: &[Tok], text: &[u8]) -> bool {
    let (mut pi, mut ti) = (0, 0);
    // After the last `*`: the token that follows it and where the text resumes.
    let mut star: Option<(usize, usize)> = None;
    while ti < text.len() {
        step();
        match toks.get(pi) {
            Some(Tok::Star) => {
                star = Some((pi + 1, ti));
                pi += 1;
                continue;
            }
            Some(Tok::Any) => {
                pi += 1;
                ti = next_char(text, ti);
                continue;
            }
            Some(Tok::Lit(b)) if *b == text[ti] => {
                pi += 1;
                ti += 1;
                continue;
            }
            _ => {}
        }
        let Some((after, from)) = star else {
            return false;
        };
        let resume = next_char(text, from);
        star = Some((after, resume));
        pi = after;
        ti = resume;
    }
    toks[pi.min(toks.len())..].iter().all(|t| *t == Tok::Star)
}

#[cfg(test)]
thread_local! {
    static STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one step of the matcher (tests bound the work instead of timing it).
#[cfg(test)]
fn step() {
    STEPS.with(|s| s.set(s.get() + 1));
}

#[cfg(not(test))]
#[inline]
fn step() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps_of(f: impl FnOnce()) -> u64 {
        STEPS.with(|s| s.set(0));
        f();
        STEPS.with(std::cell::Cell::get)
    }

    fn m(pattern: &str, path: &str) -> bool {
        Glob::new(pattern).unwrap().matches(path)
    }

    #[test]
    fn literals_stars_and_question_marks_match_within_a_segment() {
        assert!(m("Cargo.toml", "Cargo.toml"));
        assert!(!m("Cargo.toml", "crates/x/Cargo.toml"));
        assert!(m("*.md", "README.md"));
        assert!(!m("*.md", "docs/README.md"));
        assert!(m(
            "crates/*-ui-*/**",
            "crates/gitaverse-ui-model/src/lib.rs"
        ));
        assert!(!m("crates/*-ui-*/**", "crates/gitaverse-app-ui/src/lib.rs"));
        assert!(m("rust-toolchain*", "rust-toolchain.toml"));
        assert!(m("a?c", "abc"));
        assert!(m("a?c", "aéc"));
        assert!(!m("a?c", "ac"));
        assert!(m("*", "anything"));
        assert!(!m("*", "two/segments"));
    }

    #[test]
    fn a_globstar_spans_any_number_of_segments() {
        assert!(m("**/*.md", "README.md"));
        assert!(m("**/*.md", "a/b/c/README.md"));
        assert!(m("docs/**", "docs/a.md"));
        assert!(m("docs/**", "docs"));
        assert!(m("a/**/b", "a/b"));
        assert!(m("a/**/b", "a/x/y/b"));
        assert!(!m("a/**/b", "a/x/y/c"));
        assert!(m("**", "x/y"));
    }

    #[test]
    fn anchored_segments_are_compared_in_place() {
        assert!(!m("a/b", "a"));
        assert!(!m("a", "a/b"));
        assert!(m("a/**/b/c", "a/b/c"));
        assert!(m("a/**/b/c", "a/x/b/c"));
        assert!(!m("a/**/b/c", "a/x/c"));
        assert!(!m("a/*/c", "a/c"));
        let g = Glob::new("crates/*-git-engine/**").unwrap();
        let path = split_path("crates/gitaverse-ui-panels/src/a/b/c.rs");
        let steps = steps_of(|| assert!(!g.matches_segments(&path)));
        // "crates", then one failing segment: no table over the path.
        assert!(steps < 40, "{steps}");
    }

    #[test]
    fn braces_expand_to_alternatives() {
        let g = Glob::new("crates/*-{kernel,domain}/**").unwrap();
        assert!(g.matches("crates/gitaverse-kernel/src/lib.rs"));
        assert!(g.matches("crates/gitaverse-domain/Cargo.toml"));
        assert!(!g.matches("crates/gitaverse-graph/Cargo.toml"));
        assert!(m("{a,b}/{c,d}.rs", "b/c.rs"));
        assert!(m("x{,y}", "x"));
        assert_eq!(g.as_str(), "crates/*-{kernel,domain}/**");
    }

    #[test]
    fn patterns_outside_the_limits_are_refused() {
        assert_eq!(Glob::new(""), Err(GlobError::Empty));
        assert_eq!(
            Glob::new(&"a".repeat(MAX_GLOB_LEN + 1)),
            Err(GlobError::TooLong)
        );
        assert!(Glob::new(&"a".repeat(MAX_GLOB_LEN)).is_ok());
        assert_eq!(Glob::new("{a,{b}}"), Err(GlobError::NestedBraces));
        assert_eq!(Glob::new("{a,b"), Err(GlobError::UnbalancedBraces));
        assert_eq!(Glob::new("a}"), Err(GlobError::UnbalancedBraces));
        assert_eq!(
            Glob::new("{1,2,3,4,5,6,7,8,9}"),
            Err(GlobError::TooManyAlternatives)
        );
        assert!(Glob::new("{1,2,3,4,5,6,7,8}").is_ok());
        assert_eq!(
            Glob::new("{1,2,3,4}{1,2,3,4}{1,2,3,4,5}"),
            Err(GlobError::TooManyExpansions)
        );
        assert_eq!(Glob::new("a//b"), Err(GlobError::EmptySegment));
        assert_eq!(Glob::new("/a"), Err(GlobError::EmptySegment));
        assert_eq!(
            GlobError::TooLong.to_string(),
            GlobError::TooLong.describe()
        );
    }

    /// Patterns that make a backtracking matcher exponential finish here within a bound that is
    /// a product of the pattern and path sizes (a step count, not a time).
    #[test]
    fn pathological_patterns_stay_within_a_linear_bound() {
        let deep = vec!["aaaa"; 64].join("/");
        let g = Glob::new("**/**/**/**/a*a*a*a*a*b").unwrap();
        let steps = steps_of(|| assert!(!g.matches(&deep)));
        // 5 pattern segments × 65 path positions, each segment match ≤ 12 × 4 × 2 steps.
        assert!(steps < 5 * 65 * 100, "{steps}");

        let name = "a".repeat(10_000);
        let g = Glob::new("*a*a*a*a*a*a*a*a*b").unwrap();
        let steps = steps_of(|| assert!(!g.matches(&name)));
        // The greedy match costs at most (stars + 1) passes over the name.
        assert!(steps < 20 * 10_000, "{steps}");
        let g = Glob::new("*a*a*a*a*a*a*a*a*a").unwrap();
        assert!(g.matches(&name));
    }
}
