//! Dependents: unchanged code whose behaviour a changed public symbol may change, found by text
//! match. Every hit is a candidate, never a fact: the caller shows it as "candidate: text
//! match" with its [`MatchStrength`].
//!
//! [`match_dependents`] reads one unchanged file (comments and string contents blanked, so a
//! name in a comment or a string never matches); [`rank_dependents`] orders hits from many
//! files; [`assign_dependent_ids`] numbers the ones kept (`D1`…).

use std::cmp::Reverse;
use std::sync::Arc;

use crate::ids::{EvId, EvKind};
use crate::lang::fallback::bare_allowed;
use crate::lang::lexer::{LineIndex, Mask, Tok, Token, display_form, mask, tokens, truncate_chars};
use crate::model::{Dependent, DependentHit, DependentQuery, Language, MatchStrength, QueryKind};

/// The longest label kept (characters).
const MAX_LABEL_CHARS: usize = 120;

/// Keywords before a name that make it a definition, not a use.
const DEFINERS: &[&str] = &[
    "fn", "struct", "enum", "union", "trait", "type", "mod", "const", "static",
];

/// The places in `text` (the unchanged file at `path`) that match query `q`, at most one per
/// line (the strongest). Only Rust files are searched in this build.
///
/// - implementers: `impl … <path ending in the needle> … for`, [`MatchStrength::Structural`];
/// - callers: `qualifier::needle(` is qualified; `needle(` or `.needle(` is qualified in a file
///   that imports the needle (or, for a method, its type), else bare;
/// - consumers: `Needle {` and `Needle::Variant` are qualified, any other mention bare.
///
/// A bare hit is never reported for a stoplisted needle (`new`, `get`, `default`, …) or one
/// shorter than four characters.
pub fn match_dependents(q: &DependentQuery, path: &str, text: &str) -> Vec<DependentHit> {
    if q.language != Language::Rust || Language::of(path) != Language::Rust || q.needle.is_empty() {
        return Vec::new();
    }
    let masked = mask(text, Mask::CommentsAndStrings);
    let toks = tokens(&masked);
    let lines = LineIndex::new(&masked);
    let needle = &*q.needle;
    let imports_needle = imports(&toks, needle);
    let imports_qualifier = q.qualifier.as_deref().is_some_and(|ql| imports(&toks, ql));
    let mut hits: Vec<(u32, MatchStrength)> = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let strength = match q.kind {
            QueryKind::Implementers if t.is_ident("impl") => implementer_at(&toks, i, needle),
            QueryKind::Implementers => None,
            _ if !t.is_ident(needle) => None,
            _ if is_definition(&toks, i) || in_use_statement(&toks, i) => None,
            QueryKind::Callers => caller_at(
                &toks,
                i,
                q.qualifier.as_deref(),
                imports_needle,
                imports_qualifier,
            ),
            QueryKind::Consumers => Some(consumer_at(&toks, i)),
        };
        let Some(strength) = strength else { continue };
        if strength == MatchStrength::Bare && !bare_allowed(needle) {
            continue;
        }
        hits.push((lines.line_of(t.at), strength));
    }
    // The strongest hit of each line.
    hits.sort_by_key(|&(line, s)| (line, s));
    hits.dedup_by_key(|&mut (line, _)| line);
    let path: Arc<str> = Arc::from(path);
    hits.into_iter()
        .map(|(line, strength)| {
            let (s, e) = lines.line_span(line, masked.len());
            DependentHit {
                path: path.clone(),
                line,
                label: Arc::from(truncate_chars(
                    &display_form(masked.get(s..e).unwrap_or_default()),
                    MAX_LABEL_CHARS,
                )),
                kind: q.kind,
                strength,
                needle: q.needle.clone(),
            }
        })
        .collect()
}

/// Whether the file has a `use` whose path names `name`.
fn imports(toks: &[Token<'_>], name: &str) -> bool {
    let mut in_use = false;
    for t in toks {
        if t.is_ident("use") {
            in_use = true;
        } else if t.is_punct(b';') {
            in_use = false;
        } else if in_use && t.is_ident(name) {
            return true;
        }
    }
    false
}

/// Whether the token at `i` is the name in a definition (`fn name`, `struct Name`, …).
fn is_definition(toks: &[Token<'_>], i: usize) -> bool {
    i.checked_sub(1)
        .and_then(|p| toks.get(p))
        .and_then(Token::ident)
        .is_some_and(|k| DEFINERS.contains(&k))
}

/// Whether the token at `i` is inside a `use` statement (looking back at most 64 tokens).
fn in_use_statement(toks: &[Token<'_>], i: usize) -> bool {
    for t in toks[..i].iter().rev().take(64) {
        if t.is_ident("use") {
            return true;
        }
        if matches!(t.tok, Tok::Punct(b';' | b'(' | b'=' | b'.'))
            || t.ident().is_some_and(|k| {
                matches!(
                    k,
                    "fn" | "let" | "impl" | "struct" | "enum" | "mod" | "match" | "if" | "return"
                )
            })
        {
            return false;
        }
    }
    false
}

/// `impl [<…>] [!]path[<…>] for` with the path ending in `needle`.
fn implementer_at(toks: &[Token<'_>], i: usize, needle: &str) -> Option<MatchStrength> {
    let mut j = i + 1;
    if toks.get(j).is_some_and(|t| t.is_punct(b'<')) {
        j = skip_angles(toks, j);
    }
    if toks.get(j).is_some_and(|t| t.is_punct(b'!')) {
        return None;
    }
    let mut last: Option<&str> = None;
    while let Some(t) = toks.get(j) {
        if let Some(id) = t.ident() {
            if id == "for" {
                break;
            }
            last = Some(id);
            j += 1;
        } else if t.is_punct(b':') {
            j += 1;
        } else if t.is_punct(b'<') {
            j = skip_angles(toks, j);
        } else {
            return None;
        }
    }
    (toks.get(j).is_some_and(|t| t.is_ident("for")) && last == Some(needle))
        .then_some(MatchStrength::Structural)
}

/// The index past the `>` that closes the `<` at `open`.
fn skip_angles(toks: &[Token<'_>], open: usize) -> usize {
    let mut depth = 0usize;
    for (k, t) in toks.iter().enumerate().skip(open) {
        if t.is_punct(b'<') {
            depth += 1;
        } else if t.is_punct(b'>')
            && !(k > 0 && (toks[k - 1].is_punct(b'-') || toks[k - 1].is_punct(b'=')))
        {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return k + 1;
            }
        } else if t.is_punct(b'{') || t.is_punct(b';') {
            return k;
        }
    }
    toks.len()
}

/// Whether the needle at `i` is called: followed by `(` or a turbofish `::<…>(`.
fn is_called(toks: &[Token<'_>], i: usize) -> bool {
    match toks.get(i + 1) {
        Some(t) if t.is_punct(b'(') => true,
        Some(t) if t.is_punct(b':') => {
            toks.get(i + 2).is_some_and(|t| t.is_punct(b':'))
                && toks.get(i + 3).is_some_and(|t| t.is_punct(b'<'))
                && toks
                    .get(skip_angles(toks, i + 3))
                    .is_some_and(|t| t.is_punct(b'('))
        }
        _ => false,
    }
}

/// The path segment before the needle at `i` (`seg::needle`).
fn qualifier_before<'a>(toks: &[Token<'a>], i: usize) -> Option<&'a str> {
    if i >= 3 && toks[i - 1].is_punct(b':') && toks[i - 2].is_punct(b':') {
        toks[i - 3].ident()
    } else {
        None
    }
}

fn caller_at(
    toks: &[Token<'_>],
    i: usize,
    qualifier: Option<&str>,
    imports_needle: bool,
    imports_qualifier: bool,
) -> Option<MatchStrength> {
    if !is_called(toks, i) {
        return None;
    }
    let method = i > 0 && toks[i - 1].is_punct(b'.');
    match qualifier_before(toks, i) {
        Some(q) if Some(q) == qualifier => Some(MatchStrength::Qualified),
        // Another type's or module's function of the same name.
        Some(q) if q != "self" && q != "Self" && q != "crate" && q != "super" => None,
        None if method && imports_qualifier => Some(MatchStrength::Qualified),
        None if !method && imports_needle => Some(MatchStrength::Qualified),
        // `self::`, `crate::`, … or no qualifier.
        Some(_) | None => Some(MatchStrength::Bare),
    }
}

fn consumer_at(toks: &[Token<'_>], i: usize) -> MatchStrength {
    let prev = i
        .checked_sub(1)
        .and_then(|p| toks.get(p))
        .and_then(Token::ident);
    if matches!(prev, Some("impl" | "for")) {
        // `impl Name {` and `impl Trait for Name {` are blocks, not constructions.
        return MatchStrength::Bare;
    }
    let next = toks.get(i + 1);
    let path_next = next.is_some_and(|t| t.is_punct(b':'))
        && toks.get(i + 2).is_some_and(|t| t.is_punct(b':'))
        && toks
            .get(i + 3)
            .and_then(Token::ident)
            .is_some_and(|n| n.chars().next().is_some_and(char::is_uppercase));
    if next.is_some_and(|t| t.is_punct(b'{')) || path_next {
        MatchStrength::Qualified
    } else {
        MatchStrength::Bare
    }
}

/// Orders hits from many files: strongest first, then longer (more specific) needles, then path
/// and line. The `EvId` is the changed symbol each hit was searched for.
pub fn rank_dependents(mut hits: Vec<(EvId, DependentHit)>) -> Vec<(EvId, DependentHit)> {
    hits.sort_by(|(sa, a), (sb, b)| {
        (
            a.strength,
            Reverse(a.needle.chars().count()),
            &a.path,
            a.line,
            sa,
        )
            .cmp(&(
                b.strength,
                Reverse(b.needle.chars().count()),
                &b.path,
                b.line,
                sb,
            ))
    });
    hits
}

/// Numbers ranked hits `D{start}`, `D{start + 1}`, … in their order.
pub fn assign_dependent_ids(hits: Vec<(EvId, DependentHit)>, start: u32) -> Vec<Dependent> {
    hits.into_iter()
        .zip(start.max(1)..)
        .map(|((symbol, h), n)| Dependent {
            id: EvId::new(EvKind::Dependent, n),
            symbol,
            path: h.path,
            line: h.line,
            label: h.label,
            kind: h.kind,
            strength: h.strength,
        })
        .collect()
}

#[cfg(test)]
mod tests;
