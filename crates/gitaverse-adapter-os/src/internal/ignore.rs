//! Ignore patterns for worktree watching (port of `internal/ignore-matcher.ts`), with the
//! semantics `@parcel/watcher` applied natively: patterns are relative to the watched root; a
//! pattern without glob characters names a path (and everything below it); `*` and `?` stay
//! within one segment, `**` spans segments. A path is ignored when it or any of its ancestors
//! matches.
//!
//! TypeScript compiled each glob to a regular expression; this crate has no regex dependency,
//! so a glob is a token list matched by dynamic programming (same language: `[`, `]`, `{` and
//! `}` mark a pattern as a glob but match themselves, as the TS escaping did).

use std::collections::HashSet;

/// One element of a compiled glob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    /// A literal character.
    Char(char),
    /// `?`: one character other than `/`.
    One,
    /// `*`: any run of characters other than `/`.
    Segment,
    /// `**` not followed by `/`: any run of characters.
    Any,
    /// `**/`: nothing, or any run of characters ending with `/`.
    AnyDirs,
}

/// A compiled glob, anchored at both ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Glob {
    tokens: Vec<Token>,
}

impl Glob {
    /// Compiles one glob over `/`-separated relative paths.
    pub(crate) fn new(glob: &str) -> Self {
        let chars: Vec<char> = glob.chars().collect();
        let mut tokens = Vec::with_capacity(chars.len());
        let mut i = 0;
        while let Some(&c) = chars.get(i) {
            match c {
                '*' if chars.get(i + 1) == Some(&'*') => {
                    if chars.get(i + 2) == Some(&'/') {
                        tokens.push(Token::AnyDirs);
                        i += 3;
                    } else {
                        tokens.push(Token::Any);
                        i += 2;
                    }
                }
                '*' => {
                    tokens.push(Token::Segment);
                    i += 1;
                }
                '?' => {
                    tokens.push(Token::One);
                    i += 1;
                }
                other => {
                    tokens.push(Token::Char(other));
                    i += 1;
                }
            }
        }
        Self { tokens }
    }

    /// Whether the whole of `text` matches.
    pub(crate) fn is_match(&self, text: &str) -> bool {
        let s: Vec<char> = text.chars().collect();
        let n = s.len();
        // `next[j]`: tokens after the current one match `s[j..]`.
        let mut next = vec![false; n + 1];
        if let Some(last) = next.last_mut() {
            *last = true;
        }
        for token in self.tokens.iter().rev() {
            let mut cur = vec![false; n + 1];
            for j in (0..=n).rev() {
                let here = s.get(j).copied();
                let at = |k: usize| next.get(k).copied().unwrap_or(false);
                let cur_at = |cur: &[bool], k: usize| cur.get(k).copied().unwrap_or(false);
                let value = match *token {
                    Token::Char(c) => here == Some(c) && at(j + 1),
                    Token::One => here.is_some_and(|c| c != '/') && at(j + 1),
                    // Zero characters, or one non-`/` character and the same token again.
                    Token::Segment => {
                        at(j) || (here.is_some_and(|c| c != '/') && cur_at(&cur, j + 1))
                    }
                    Token::Any => at(j) || (here.is_some() && cur_at(&cur, j + 1)),
                    // Zero characters, or a run ending with `/` followed by the rest.
                    Token::AnyDirs => at(j) || (j..n).any(|k| s.get(k) == Some(&'/') && at(k + 1)),
                };
                if let Some(slot) = cur.get_mut(j) {
                    *slot = value;
                }
            }
            next = cur;
        }
        next.first().copied().unwrap_or(false)
    }
}

/// Normalises a relative pattern or path: forward slashes, no leading `./` or `/`, no trailing
/// `/`.
pub(crate) fn normalise_relative(p: &str) -> String {
    let replaced = p.replace('\\', "/");
    let mut s = replaced.as_str();
    loop {
        if let Some(rest) = s.strip_prefix("./") {
            s = rest;
        } else if let Some(rest) = s.strip_prefix('/') {
            s = rest;
        } else {
            break;
        }
    }
    while let Some(rest) = s.strip_suffix('/') {
        s = rest;
    }
    s.to_owned()
}

fn has_glob_chars(p: &str) -> bool {
    p.chars()
        .any(|c| matches!(c, '*' | '?' | '[' | ']' | '{' | '}'))
}

/// A compiled ignore list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct IgnoreMatcher {
    exact: HashSet<String>,
    globs: Vec<Glob>,
}

impl IgnoreMatcher {
    /// Compiles `patterns` (empty patterns are skipped).
    pub(crate) fn new<S: AsRef<str>>(patterns: &[S]) -> Self {
        let mut matcher = Self::default();
        for raw in patterns {
            let p = normalise_relative(raw.as_ref());
            if p.is_empty() {
                continue;
            }
            if has_glob_chars(&p) {
                matcher.globs.push(Glob::new(&p));
            } else {
                matcher.exact.insert(p);
            }
        }
        matcher
    }

    /// True when `relative` (`/` or `\` separated) or one of its ancestors is ignored.
    pub(crate) fn ignores(&self, relative: &str) -> bool {
        let rel = normalise_relative(relative);
        if rel.is_empty() {
            return false;
        }
        let mut prefix = String::with_capacity(rel.len());
        for segment in rel.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(segment);
            if self.exact.contains(&prefix) || self.globs.iter().any(|g| g.is_match(&prefix)) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
#[path = "ignore_tests.rs"]
mod tests;
