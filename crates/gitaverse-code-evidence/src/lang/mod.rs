//! Per-language readers: what items a text defines (its outline) and what names its changed
//! regions refer to (its usage).
//!
//! - [`rust`]: syn for Rust files, and a heuristic token scanner when a side does not parse;
//! - [`fallback`]: one symbol per hunk, named from git's hunk header, for every other language;
//! - [`lexer`]: comment and string masking, tokens, line numbers and text normalisation.

use std::sync::Arc;

use crate::model::{LineRange, SymbolKind, Visibility};

pub(crate) mod fallback;
pub(crate) mod lexer;
pub(crate) mod rust;

use lexer::{display_form, fnv1a, hash_form};

/// Where an item's signature ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SigEnd {
    /// At the first `{` or `;` outside brackets (functions, types, traits, impls, modules).
    Brace,
    /// At the first `=` or `;` outside brackets (constants, statics, type aliases).
    Eq,
    /// The whole item (fields, variants).
    Whole,
}

/// One item of a text, with what matching and change detection need.
#[derive(Debug, Clone)]
pub(crate) struct Item {
    /// What it is.
    pub(crate) kind: SymbolKind,
    /// Its name.
    pub(crate) name: Arc<str>,
    /// Module path and type it is in.
    pub(crate) container: Option<Arc<str>>,
    /// A member of a type or trait (methods, associated items, fields, variants).
    pub(crate) member: bool,
    /// The index of the declaration it is part of (fields, variants, trait items): reported
    /// only when that declaration exists on both sides.
    pub(crate) parent: Option<usize>,
    /// Its visibility.
    pub(crate) vis: Visibility,
    /// Its lines, with doc comments and attributes.
    pub(crate) lines: LineRange,
    /// Its signature, normalised for display (not yet cut).
    pub(crate) sig: String,
    /// Hash of the normalised signature.
    pub(crate) sig_hash: u64,
    /// Hash of the attributes and the part after the signature (0-cost members excluded for
    /// impls and modules).
    pub(crate) body_hash: u64,
    /// Hash of the item with its name blanked: equal for a renamed item.
    pub(crate) shape_hash: u64,
    /// What qualifies a call of it: the type of a method, the module of a function.
    pub(crate) qualifier: Option<Arc<str>>,
}

/// The texts of one side of a file, as item builders need them.
#[derive(Debug)]
pub(crate) struct Texts<'a> {
    /// Comments blanked (hash and display input).
    pub(crate) comments: &'a str,
    /// Comments and string contents blanked (structure scans).
    pub(crate) structure: &'a str,
    /// Line numbers.
    pub(crate) lines: &'a lexer::LineIndex,
}

/// Where an item is: its byte range with attributes, where its code starts (after outer
/// attributes and doc comments) and where it ends.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Span3 {
    /// First byte of the item (its first attribute or doc comment).
    pub(crate) start: usize,
    /// First byte after the outer attributes.
    pub(crate) code: usize,
    /// One past the last byte.
    pub(crate) end: usize,
}

/// What an item builder needs besides the texts.
#[derive(Debug, Clone)]
pub(crate) struct ItemHead {
    /// What it is.
    pub(crate) kind: SymbolKind,
    /// Its name.
    pub(crate) name: Arc<str>,
    /// Module path and type it is in.
    pub(crate) container: Option<Arc<str>>,
    /// A member of a type or trait.
    pub(crate) member: bool,
    /// The declaration it is part of.
    pub(crate) parent: Option<usize>,
    /// Its visibility.
    pub(crate) vis: Visibility,
    /// What qualifies a call of it.
    pub(crate) qualifier: Option<Arc<str>>,
}

/// Builds an [`Item`]: line range, signature and hashes from the masked texts.
pub(crate) fn build_item(head: ItemHead, span: Span3, sig_end: SigEnd, t: &Texts<'_>) -> Item {
    let len = t.comments.len();
    let start = span.start.min(len);
    let end = span.end.clamp(start, len);
    let code = skip_space(t.structure, span.code.clamp(start, end), end);
    let sig_stop = match sig_end {
        SigEnd::Whole => end,
        SigEnd::Brace => find_stop(t.structure, code, end, false),
        SigEnd::Eq => find_stop(t.structure, code, end, true),
    };
    let sig_text = t.comments.get(code..sig_stop).unwrap_or_default();
    let attrs = t.comments.get(start..code).unwrap_or_default();
    let rest = t.comments.get(sig_stop..end).unwrap_or_default();
    let sig_hashed = hash_form(sig_text);
    let attrs_hashed = hash_form(attrs);
    let body_hashed = match head.kind {
        // An impl block or a module changes when its header or attributes do; its items are
        // symbols of their own.
        SymbolKind::Impl | SymbolKind::Module => attrs_hashed,
        _ => format!("{attrs_hashed}\u{0}{}", hash_form(rest)),
    };
    let shape = format!("{}\u{0}{body_hashed}", blank_word(&sig_hashed, &head.name));
    let last = end.saturating_sub(1).max(start);
    Item {
        lines: LineRange::between(t.lines.line_of(start), t.lines.line_of(last)),
        sig: display_form(sig_text),
        sig_hash: fnv1a(&sig_hashed),
        body_hash: fnv1a(&body_hashed),
        shape_hash: fnv1a(&shape),
        kind: head.kind,
        name: head.name,
        container: head.container,
        member: head.member,
        parent: head.parent,
        vis: head.vis,
        qualifier: head.qualifier,
    }
}

/// The first non-whitespace byte at or after `from` (before `end`).
fn skip_space(text: &str, from: usize, end: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < end && bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// Where a signature starting at `from` stops: the first `{` or `;` (or, with `eq`, a lone `=`)
/// outside `()` and `[]`, else `end`.
fn find_stop(structure: &str, from: usize, end: usize, eq: bool) -> usize {
    let bytes = structure.as_bytes();
    let mut depth = 0usize;
    let mut i = from;
    while i < end {
        match bytes.get(i).copied().unwrap_or(b' ') {
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth = depth.saturating_sub(1),
            b'{' | b';' if depth == 0 => return i,
            b'=' if eq && depth == 0 => {
                let prev = i.checked_sub(1).and_then(|p| bytes.get(p)).copied();
                let next = bytes.get(i + 1).copied();
                let compound = matches!(prev, Some(b'=' | b'!' | b'<' | b'>'))
                    || matches!(next, Some(b'=' | b'>'));
                if !compound {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    end
}

/// `text` with the first whole-word occurrence of `word` replaced by `_`.
fn blank_word(text: &str, word: &str) -> String {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(pos) = text.get(from..).and_then(|t| t.find(word)) {
        let at = from + pos;
        let before = at.checked_sub(1).and_then(|p| bytes.get(p)).copied();
        let after = bytes.get(at + word.len()).copied();
        let boundary = |b: Option<u8>| !b.is_some_and(lexer::is_ident_continue);
        if boundary(before) && boundary(after) {
            return format!("{}_{}", &text[..at], &text[at + word.len()..]);
        }
        from = at + word.len().max(1);
    }
    text.to_owned()
}

/// How a reference names a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum RefKind {
    /// `name(…)` or `path::name(…)`.
    Call,
    /// `.name(…)`.
    MethodCall,
    /// `name!(…)`.
    Macro,
    /// A path in a type, pattern or expression.
    Use,
}

/// A name referred to in a changed region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ref {
    /// The last path segment.
    pub(crate) name: Arc<str>,
    /// The segment before it.
    pub(crate) qualifier: Option<Arc<str>>,
    /// How it is used.
    pub(crate) kind: RefKind,
    /// Its line.
    pub(crate) line: u32,
}

/// One name a `use` brings into scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Import {
    /// The first path segment (`crate`, `self`, `super` or a crate name).
    pub(crate) root: Arc<str>,
    /// The segments between the root and the name.
    pub(crate) modules: Vec<Arc<str>>,
    /// The imported name (`*` for a glob).
    pub(crate) name: Arc<str>,
    /// The name it is known by in the file (`as` renames).
    pub(crate) binding: Arc<str>,
    /// A glob import.
    pub(crate) glob: bool,
    /// Its line.
    pub(crate) line: u32,
}

/// An `impl Trait for Type` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImplFact {
    /// The trait's last path segment.
    pub(crate) trait_name: Arc<str>,
    /// The trait path's first segment, when the path has more than one.
    pub(crate) trait_root: Option<Arc<str>>,
    /// The block's lines.
    pub(crate) lines: LineRange,
}

/// What a text's changed regions refer to.
#[derive(Debug, Clone, Default)]
pub(crate) struct Usage {
    /// Names referred to.
    pub(crate) refs: Vec<Ref>,
    /// `use` imports (anywhere in the text).
    pub(crate) imports: Vec<Import>,
    /// Trait impls (anywhere in the text).
    pub(crate) impls: Vec<ImplFact>,
}

/// Whether `line` is in one of `regions` (disjoint and sorted, as [`merge_regions`] gives
/// them), or `all`.
pub(crate) fn in_regions(regions: &[LineRange], all: bool, line: u32) -> bool {
    if all {
        return true;
    }
    let upto = regions.partition_point(|r| r.start <= line);
    upto > 0 && regions[upto - 1].contains(line)
}

/// `ranges` as disjoint ranges sorted by start (overlapping and touching ranges joined; empty
/// ranges dropped).
pub(crate) fn merge_regions(mut ranges: Vec<LineRange>) -> Vec<LineRange> {
    ranges.retain(|r| r.lines > 0);
    ranges.sort_unstable();
    let mut out: Vec<LineRange> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end().saturating_add(1) => {
                let end = last.end().max(r.end());
                *last = LineRange::between(last.start, end);
            }
            _ => out.push(r),
        }
    }
    out
}

/// The module name a file's free functions are called through: its stem, the directory of a
/// `mod.rs`, the crate (`crate_ident`) of a `lib.rs` or `main.rs`.
pub(crate) fn file_module(path: &str, crate_ident: &str) -> Arc<str> {
    let mut parts = path.rsplit('/');
    let name = parts.next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    match stem {
        "mod" => Arc::from(parts.next().unwrap_or(stem)),
        "lib" | "main" if !crate_ident.is_empty() => Arc::from(crate_ident),
        _ => Arc::from(stem),
    }
}

/// The last path segment of a type, without generic arguments (`a::Foo<T>` gives `Foo`).
pub(crate) fn type_last_segment(ty: &str) -> Arc<str> {
    let base = ty.split('<').next().unwrap_or(ty).trim();
    let base = base
        .trim_start_matches('&')
        .trim_start_matches("mut ")
        .trim();
    Arc::from(base.rsplit("::").next().unwrap_or(base).trim())
}
