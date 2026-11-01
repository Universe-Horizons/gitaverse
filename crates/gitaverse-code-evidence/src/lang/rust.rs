//! Rust: items and usage from syn, or from a token scanner when a side does not parse.
//!
//! syn gives exact items (with their members) and resolves what a changed region calls, names
//! and imports. Spans carry byte offsets because proc-macro2's `span-locations` feature is on;
//! proc-macro2 then keeps a copy of every parsed text in a thread-local source map, which
//! [`release_spans`] empties once a file's syntax trees are dropped.

use std::sync::Arc;

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use super::lexer::{LineIndex, Tok, Token, display_form, tokens};
use super::{
    ImplFact, Import, Item, ItemHead, Ref, RefKind, SigEnd, Span3, Texts, Usage, build_item,
    in_regions, type_last_segment,
};
use crate::model::{LineRange, SymbolKind, Visibility};

/// A parsed file and the byte offset of its first parsed byte (after a BOM or shebang line).
pub(crate) struct Parsed {
    /// The syntax tree.
    pub(crate) file: syn::File,
    /// Bytes stripped before parsing.
    pub(crate) offset: usize,
}

/// Parses `text`; `None` when it is not valid Rust.
pub(crate) fn parse(text: &str) -> Option<Parsed> {
    let mut offset = 0;
    if text.starts_with('\u{feff}') {
        offset = '\u{feff}'.len_utf8();
    }
    let rest = text.get(offset..)?;
    if rest.starts_with("#!") && !rest[2..].trim_start().starts_with('[') {
        offset += rest.find('\n').unwrap_or(rest.len());
    }
    let file = syn::parse_str::<syn::File>(text.get(offset..)?).ok()?;
    Some(Parsed { file, offset })
}

/// Empties proc-macro2's thread-local source map. Call it only when no span of this thread is
/// in use any more (after the file's syntax trees are dropped).
pub(crate) fn release_spans() {
    proc_macro2::extra::invalidate_current_thread_spans();
}

/// The byte range of a syntax node.
fn bytes_of<T: Spanned>(node: &T, offset: usize) -> (usize, usize) {
    let r = node.span().byte_range();
    (r.start + offset, r.end + offset)
}

/// The visibility of a syn item.
fn vis_of(v: &syn::Visibility) -> Visibility {
    match v {
        syn::Visibility::Public(_) => Visibility::Public,
        syn::Visibility::Restricted(_) => Visibility::Restricted,
        syn::Visibility::Inherited => Visibility::Private,
    }
}

/// The items of a parsed file, in source order (members follow their declaration).
pub(crate) fn outline(p: &Parsed, t: &Texts<'_>, module: &Arc<str>) -> Vec<Item> {
    let mut w = OutlineWalker {
        t,
        offset: p.offset,
        out: Vec::new(),
        file_module: module.clone(),
    };
    w.items(&p.file.items, &[]);
    w.out
}

struct OutlineWalker<'a, 'b> {
    t: &'a Texts<'b>,
    offset: usize,
    out: Vec<Item>,
    file_module: Arc<str>,
}

/// `a::b::name`, or `name` with no modules.
fn join(mods: &[Arc<str>], name: &str) -> Arc<str> {
    if mods.is_empty() {
        return Arc::from(name);
    }
    let mut s = mods.join("::");
    s.push_str("::");
    s.push_str(name);
    Arc::from(s)
}

/// The module path as a container (`None` at the top level).
fn mod_container(mods: &[Arc<str>]) -> Option<Arc<str>> {
    (!mods.is_empty()).then(|| Arc::from(mods.join("::")))
}

impl OutlineWalker<'_, '_> {
    /// Adds an item; returns its index.
    fn push(&mut self, head: ItemHead, span: Span3, sig: SigEnd) -> usize {
        self.out.push(build_item(head, span, sig, self.t));
        self.out.len() - 1
    }

    /// The span of a node whose outer attributes are `attrs`.
    fn span3<T: Spanned>(&self, node: &T, attrs: &[syn::Attribute]) -> Span3 {
        let (start, end) = bytes_of(node, self.offset);
        let code = attrs
            .iter()
            .filter(|a| matches!(a.style, syn::AttrStyle::Outer))
            .map(|a| bytes_of(a, self.offset).1)
            .filter(|&e| e <= end)
            .max()
            .unwrap_or(start);
        Span3 { start, code, end }
    }

    /// The display text of a node (comments blanked, whitespace normalised).
    fn text_of<T: Spanned>(&self, node: &T) -> String {
        let (s, e) = bytes_of(node, self.offset);
        display_form(self.t.comments.get(s..e).unwrap_or_default())
    }

    fn items(&mut self, items: &[syn::Item], mods: &[Arc<str>]) {
        let module = mods
            .last()
            .cloned()
            .unwrap_or_else(|| self.file_module.clone());
        for item in items {
            let head = |kind, name: String, vis| ItemHead {
                kind,
                name: Arc::from(name),
                container: mod_container(mods),
                member: false,
                parent: None,
                vis,
                qualifier: Some(module.clone()),
            };
            match item {
                syn::Item::Fn(f) => {
                    let span = self.span3(f, &f.attrs);
                    self.push(
                        head(SymbolKind::Fn, f.sig.ident.to_string(), vis_of(&f.vis)),
                        span,
                        SigEnd::Brace,
                    );
                }
                syn::Item::Struct(s) => {
                    let span = self.span3(s, &s.attrs);
                    let vis = vis_of(&s.vis);
                    let name = s.ident.to_string();
                    let idx = self.push(
                        head(SymbolKind::Struct, name.clone(), vis),
                        span,
                        SigEnd::Brace,
                    );
                    self.fields(&s.fields, idx, &join(mods, &name));
                }
                syn::Item::Union(u) => {
                    let span = self.span3(u, &u.attrs);
                    let name = u.ident.to_string();
                    let idx = self.push(
                        head(SymbolKind::Struct, name.clone(), vis_of(&u.vis)),
                        span,
                        SigEnd::Brace,
                    );
                    for f in &u.fields.named {
                        self.field(f, idx, &join(mods, &name), String::new());
                    }
                }
                syn::Item::Enum(e) => {
                    let span = self.span3(e, &e.attrs);
                    let vis = vis_of(&e.vis);
                    let name = e.ident.to_string();
                    let idx = self.push(
                        head(SymbolKind::Enum, name.clone(), vis),
                        span,
                        SigEnd::Brace,
                    );
                    let container = join(mods, &name);
                    for v in &e.variants {
                        let span = self.span3(v, &v.attrs);
                        self.push(
                            ItemHead {
                                kind: SymbolKind::Variant,
                                name: Arc::from(v.ident.to_string()),
                                container: Some(container.clone()),
                                member: true,
                                parent: Some(idx),
                                vis,
                                qualifier: Some(Arc::from(name.as_str())),
                            },
                            span,
                            SigEnd::Whole,
                        );
                    }
                }
                syn::Item::Trait(tr) => {
                    let span = self.span3(tr, &tr.attrs);
                    let vis = vis_of(&tr.vis);
                    let name = tr.ident.to_string();
                    let idx = self.push(
                        head(SymbolKind::Trait, name.clone(), vis),
                        span,
                        SigEnd::Brace,
                    );
                    let container = join(mods, &name);
                    for ti in &tr.items {
                        let (kind, ident, sig, attrs) = match ti {
                            syn::TraitItem::Fn(f) => {
                                (SymbolKind::Method, &f.sig.ident, SigEnd::Brace, &f.attrs)
                            }
                            syn::TraitItem::Const(c) => {
                                (SymbolKind::Const, &c.ident, SigEnd::Eq, &c.attrs)
                            }
                            syn::TraitItem::Type(ty) => {
                                (SymbolKind::TypeAlias, &ty.ident, SigEnd::Eq, &ty.attrs)
                            }
                            _ => continue,
                        };
                        let span = self.span3(ti, attrs);
                        self.push(
                            ItemHead {
                                kind,
                                name: Arc::from(ident.to_string()),
                                container: Some(container.clone()),
                                member: true,
                                parent: Some(idx),
                                vis,
                                qualifier: Some(Arc::from(name.as_str())),
                            },
                            span,
                            sig,
                        );
                    }
                }
                syn::Item::TraitAlias(ta) => {
                    let span = self.span3(ta, &ta.attrs);
                    self.push(
                        head(SymbolKind::Trait, ta.ident.to_string(), vis_of(&ta.vis)),
                        span,
                        SigEnd::Eq,
                    );
                }
                syn::Item::Impl(im) => self.impl_block(im, mods),
                syn::Item::Mod(m) => {
                    let span = self.span3(m, &m.attrs);
                    let name = m.ident.to_string();
                    self.push(
                        head(SymbolKind::Module, name.clone(), vis_of(&m.vis)),
                        span,
                        SigEnd::Brace,
                    );
                    if let Some((_, inner)) = &m.content {
                        let mut path = mods.to_vec();
                        path.push(Arc::from(name));
                        self.items(inner, &path);
                    }
                }
                syn::Item::Const(c) => {
                    let span = self.span3(c, &c.attrs);
                    self.push(
                        head(SymbolKind::Const, c.ident.to_string(), vis_of(&c.vis)),
                        span,
                        SigEnd::Eq,
                    );
                }
                syn::Item::Static(s) => {
                    let span = self.span3(s, &s.attrs);
                    self.push(
                        head(SymbolKind::Static, s.ident.to_string(), vis_of(&s.vis)),
                        span,
                        SigEnd::Eq,
                    );
                }
                syn::Item::Type(ty) => {
                    let span = self.span3(ty, &ty.attrs);
                    self.push(
                        head(SymbolKind::TypeAlias, ty.ident.to_string(), vis_of(&ty.vis)),
                        span,
                        SigEnd::Eq,
                    );
                }
                syn::Item::Macro(m) => {
                    if let Some(ident) = &m.ident {
                        let span = self.span3(m, &m.attrs);
                        let vis = if m.attrs.iter().any(|a| a.path().is_ident("macro_export")) {
                            Visibility::Public
                        } else {
                            Visibility::Private
                        };
                        self.push(
                            head(SymbolKind::Macro, ident.to_string(), vis),
                            span,
                            SigEnd::Brace,
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn fields(&mut self, fields: &syn::Fields, parent: usize, container: &Arc<str>) {
        for (i, f) in fields.iter().enumerate() {
            self.field(f, parent, container, i.to_string());
        }
    }

    fn field(&mut self, f: &syn::Field, parent: usize, container: &Arc<str>, index: String) {
        let span = self.span3(f, &f.attrs);
        let name = f.ident.as_ref().map_or(index, ToString::to_string);
        self.push(
            ItemHead {
                kind: SymbolKind::Field,
                name: Arc::from(name),
                container: Some(container.clone()),
                member: true,
                parent: Some(parent),
                vis: vis_of(&f.vis),
                qualifier: Some(type_last_segment(container)),
            },
            span,
            SigEnd::Whole,
        );
    }

    fn impl_block(&mut self, im: &syn::ItemImpl, mods: &[Arc<str>]) {
        let span = self.span3(im, &im.attrs);
        let ty = self.text_of(&*im.self_ty);
        let trait_text = im.trait_.as_ref().map(|(bang, path, _)| {
            let t = self.text_of(path);
            if bang.is_some() { format!("!{t}") } else { t }
        });
        let name = match &trait_text {
            Some(t) => format!("impl {t} for {ty}"),
            None => format!("impl {ty}"),
        };
        self.push(
            ItemHead {
                kind: SymbolKind::Impl,
                name: Arc::from(name),
                container: mod_container(mods),
                member: false,
                parent: None,
                vis: Visibility::Unknown,
                qualifier: None,
            },
            span,
            SigEnd::Brace,
        );
        let inner = match &trait_text {
            Some(t) => format!("{t} for {ty}"),
            None => ty.clone(),
        };
        let container = join(mods, &inner);
        let ty_name = type_last_segment(&ty);
        for ii in &im.items {
            let (kind, ident, vis, sig, attrs) = match ii {
                syn::ImplItem::Fn(f) => (
                    SymbolKind::Method,
                    &f.sig.ident,
                    &f.vis,
                    SigEnd::Brace,
                    &f.attrs,
                ),
                syn::ImplItem::Const(c) => {
                    (SymbolKind::Const, &c.ident, &c.vis, SigEnd::Eq, &c.attrs)
                }
                syn::ImplItem::Type(t) => (
                    SymbolKind::TypeAlias,
                    &t.ident,
                    &t.vis,
                    SigEnd::Eq,
                    &t.attrs,
                ),
                _ => continue,
            };
            let span = self.span3(ii, attrs);
            self.push(
                ItemHead {
                    kind,
                    name: Arc::from(ident.to_string()),
                    container: Some(container.clone()),
                    member: true,
                    parent: None,
                    vis: vis_of(vis),
                    qualifier: Some(ty_name.clone()),
                },
                span,
                sig,
            );
        }
    }
}

/// The usage of a parsed file's changed regions (`regions` sorted by start; `all` for every
/// line, as for a deleted file).
pub(crate) fn usage(p: &Parsed, lines: &LineIndex, regions: &[LineRange], all: bool) -> Usage {
    let mut v = UsageVisitor {
        lines,
        offset: p.offset,
        regions,
        all,
        out: Usage::default(),
    };
    v.visit_file(&p.file);
    v.out
}

/// The line of a node. A stripped BOM or shebang line keeps the line numbers (the shebang's line
/// break is parsed), so proc-macro2's line is the file's; reading lines instead of byte offsets
/// keeps proc-macro2's byte offset cache small.
fn line_of<T: Spanned>(node: &T) -> u32 {
    u32::try_from(node.span().start().line)
        .unwrap_or(u32::MAX)
        .max(1)
}

struct UsageVisitor<'a> {
    lines: &'a LineIndex,
    offset: usize,
    regions: &'a [LineRange],
    all: bool,
    out: Usage,
}

/// Whether a name looks like a type, trait, variant or constant (not a local binding).
fn capitalised(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}

impl UsageVisitor<'_> {
    fn record(&mut self, name: String, qualifier: Option<String>, kind: RefKind, line: u32) {
        if in_regions(self.regions, self.all, line) {
            self.out.refs.push(Ref {
                name: Arc::from(name),
                qualifier: qualifier.map(Arc::from),
                kind,
                line,
            });
        }
    }

    fn path_ref(&mut self, path: &syn::Path, kind: RefKind) {
        let segs: Vec<&syn::Ident> = path.segments.iter().map(|s| &s.ident).collect();
        let Some((last, before)) = segs.split_last() else {
            return;
        };
        let line = line_of(*last);
        let name = last.to_string();
        let qualifier = before.last().map(ToString::to_string);
        if kind == RefKind::Use && qualifier.is_none() && !capitalised(&name) {
            // A local binding or a parameter.
            return;
        }
        if let Some(q) = &qualifier
            && capitalised(q)
        {
            let outer = before
                .len()
                .checked_sub(2)
                .and_then(|i| before.get(i))
                .map(ToString::to_string);
            self.record(q.clone(), outer, RefKind::Use, line);
        }
        self.record(name, qualifier, kind, line);
    }
}

impl<'ast> Visit<'ast> for UsageVisitor<'_> {
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            self.path_ref(&p.path, RefKind::Call);
        } else {
            self.visit_expr(&c.func);
        }
        for a in &c.args {
            self.visit_expr(a);
        }
    }

    fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
        let line = line_of(&m.method);
        self.record(m.method.to_string(), None, RefKind::MethodCall, line);
        self.visit_expr(&m.receiver);
        for a in &m.args {
            self.visit_expr(a);
        }
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        self.path_ref(&m.path, RefKind::Macro);
        // A macro's arguments are tokens to syn (`format!("{}", total(x))`): read calls, method
        // calls, macro calls and capitalised names from them.
        self.macro_tokens(&m.tokens);
    }

    fn visit_path(&mut self, p: &'ast syn::Path) {
        self.path_ref(p, RefKind::Use);
        visit::visit_path(self, p);
    }

    fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
        let mut prefix = Vec::new();
        self.use_tree(&u.tree, &mut prefix);
    }

    fn visit_item_impl(&mut self, im: &'ast syn::ItemImpl) {
        if let Some((None, path, _)) = &im.trait_
            && let Some(last) = path.segments.last()
        {
            let (s, e) = bytes_of(im, self.offset);
            let root = (path.segments.len() > 1)
                .then(|| {
                    path.segments
                        .first()
                        .map(|f| Arc::from(f.ident.to_string()))
                })
                .flatten();
            self.out.impls.push(ImplFact {
                trait_name: Arc::from(last.ident.to_string()),
                trait_root: root,
                lines: LineRange::between(
                    self.lines.line_of(s),
                    self.lines.line_of(e.saturating_sub(1)),
                ),
            });
        }
        visit::visit_item_impl(self, im);
    }
}

impl UsageVisitor<'_> {
    fn macro_tokens(&mut self, ts: &proc_macro2::TokenStream) {
        use proc_macro2::{Delimiter, TokenTree};
        let tts: Vec<TokenTree> = ts.clone().into_iter().collect();
        let punct =
            |k: usize, c: char| matches!(tts.get(k), Some(TokenTree::Punct(p)) if p.as_char() == c);
        for (k, tt) in tts.iter().enumerate() {
            match tt {
                TokenTree::Group(g) => self.macro_tokens(&g.stream()),
                TokenTree::Ident(id) => {
                    let name = id.to_string();
                    if NOT_NAMES.contains(&name.as_str()) {
                        continue;
                    }
                    let called = matches!(tts.get(k + 1), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis);
                    let method = k > 0 && punct(k - 1, '.');
                    let kind = if punct(k + 1, '!') {
                        RefKind::Macro
                    } else if called && method {
                        RefKind::MethodCall
                    } else if called {
                        RefKind::Call
                    } else if capitalised(&name) {
                        RefKind::Use
                    } else {
                        continue;
                    };
                    let qualifier = (k >= 3 && punct(k - 1, ':') && punct(k - 2, ':'))
                        .then(|| match tts.get(k - 3) {
                            Some(TokenTree::Ident(q)) => Some(q.to_string()),
                            _ => None,
                        })
                        .flatten();
                    let line = u32::try_from(id.span().start().line)
                        .unwrap_or(u32::MAX)
                        .max(1);
                    self.record(name, qualifier, kind, line);
                }
                _ => {}
            }
        }
    }

    fn use_tree(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>) {
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.use_tree(&p.tree, prefix);
                prefix.pop();
            }
            syn::UseTree::Name(n) => {
                let line = line_of(&n.ident);
                let name = n.ident.to_string();
                self.import(prefix, &name, &name, false, line);
            }
            syn::UseTree::Rename(r) => {
                let line = line_of(&r.ident);
                self.import(
                    prefix,
                    &r.ident.to_string(),
                    &r.rename.to_string(),
                    false,
                    line,
                );
            }
            syn::UseTree::Glob(g) => {
                let line = line_of(g);
                self.import(prefix, "*", "*", true, line);
            }
            syn::UseTree::Group(g) => {
                for t in &g.items {
                    self.use_tree(t, prefix);
                }
            }
        }
    }

    fn import(&mut self, prefix: &[String], name: &str, binding: &str, glob: bool, line: u32) {
        self.out
            .imports
            .push(make_import(prefix, name, binding, glob, line));
    }
}

/// An [`Import`] from a `use` path prefix and its last part (`self` names the prefix's last
/// module).
fn make_import(prefix: &[String], name: &str, binding: &str, glob: bool, line: u32) -> Import {
    let mut segs: Vec<&str> = prefix.iter().map(String::as_str).collect();
    let (name, binding) = if name == "self" {
        let last = segs.pop().unwrap_or("self");
        (last, if binding == "self" { last } else { binding })
    } else {
        (name, binding)
    };
    let (root, modules) = match segs.split_first() {
        Some((r, rest)) => (*r, rest.to_vec()),
        None => (name, Vec::new()),
    };
    Import {
        root: Arc::from(root),
        modules: modules.into_iter().map(Arc::from).collect(),
        name: Arc::from(name),
        binding: Arc::from(binding),
        glob,
        line,
    }
}

// ---------------------------------------------------------------------------------------------
// The heuristic scanner: a side that does not parse.
// ---------------------------------------------------------------------------------------------

/// Keywords that are never the name a call or a use refers to.
const NOT_NAMES: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "Self", "static", "struct", "super", "trait", "type", "unsafe", "use",
    "where", "while",
];

/// The items of a text that does not parse, found by its tokens: functions, types, traits,
/// impls, modules, constants, statics, type aliases and `macro_rules!` macros (no fields or
/// variants). Bodies are matched by brace depth.
pub(crate) fn scan_outline(t: &Texts<'_>, module: &Arc<str>) -> (Vec<Item>, Vec<ImplFact>) {
    let toks = tokens(t.structure);
    let mut s = Scanner {
        toks: &toks,
        t,
        out: Vec::new(),
        impls: Vec::new(),
        end_byte: t.structure.len(),
    };
    s.level(0, toks.len(), &Frame::default(), module);
    (s.out, s.impls)
}

/// The container a scanned item is in.
#[derive(Debug, Clone, Default)]
struct Frame {
    mods: Vec<Arc<str>>,
    /// The type or trait (container text) and its qualifier, inside an impl or a trait.
    owner: Option<(Arc<str>, Arc<str>)>,
    /// Inside a trait: its index and visibility.
    trait_of: Option<(usize, Visibility)>,
}

/// Container, qualifier, declaration index and visibility of a scanned item.
type MemberPlace = (
    Option<Arc<str>>,
    Option<Arc<str>>,
    Option<usize>,
    Visibility,
);

impl Frame {
    /// Container, qualifier, declaration and visibility of an item at this level with
    /// visibility `vis`: a trait's items take the trait's visibility.
    fn member_place(
        &self,
        vis: Visibility,
        mod_container: Option<&Arc<str>>,
        module: &Arc<str>,
    ) -> MemberPlace {
        match (&self.owner, self.trait_of) {
            (Some((owner, qual)), Some((trait_idx, trait_vis))) => (
                Some(owner.clone()),
                Some(qual.clone()),
                Some(trait_idx),
                trait_vis,
            ),
            (Some((owner, qual)), None) => (Some(owner.clone()), Some(qual.clone()), None, vis),
            (None, _) => (mod_container.cloned(), Some(module.clone()), None, vis),
        }
    }
}

struct Scanner<'a, 'b> {
    toks: &'a [Token<'a>],
    t: &'a Texts<'b>,
    out: Vec<Item>,
    impls: Vec<ImplFact>,
    end_byte: usize,
}

impl Scanner<'_, '_> {
    fn byte_after(&self, i: usize) -> usize {
        self.toks.get(i).map_or(self.end_byte, |t| t.at + 1)
    }

    /// The index just past the bracket that closes the one at `open` (`(`, `[`, `{`, `<`).
    fn close_of(&self, open: usize, end: usize) -> usize {
        let Some(Tok::Punct(o)) = self.toks.get(open).map(|t| t.tok) else {
            return open + 1;
        };
        let c = match o {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            b'<' => b'>',
            _ => return open + 1,
        };
        let mut depth = 0usize;
        let mut i = open;
        while i < end {
            let tok = self.toks[i].tok;
            if tok == Tok::Punct(o) {
                depth += 1;
            } else if tok == Tok::Punct(c) {
                // `->` and `=>` are not closing angle brackets.
                let arrow =
                    c == b'>' && i > 0 && matches!(self.toks[i - 1].tok, Tok::Punct(b'-' | b'='));
                if !arrow {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
            }
            i += 1;
        }
        end
    }

    /// The first `{` or `;` at bracket depth 0 from `i`, as an index (`end` when none).
    fn body_or_semi(&self, mut i: usize, end: usize) -> usize {
        while i < end {
            match self.toks[i].tok {
                Tok::Punct(b'(' | b'[') => i = self.close_of(i, end),
                Tok::Punct(b'{' | b';') => return i,
                _ => i += 1,
            }
        }
        end
    }

    /// The `;` that ends a constant, static or alias from `i` (skipping every bracket).
    fn semi(&self, mut i: usize, end: usize) -> usize {
        while i < end {
            match self.toks[i].tok {
                Tok::Punct(b'(' | b'[' | b'{') => i = self.close_of(i, end),
                Tok::Punct(b';') => return i + 1,
                _ => i += 1,
            }
        }
        end
    }

    /// Scans tokens `from..to` at one container level.
    fn level(&mut self, from: usize, to: usize, frame: &Frame, module: &Arc<str>) {
        let mut i = from;
        while i < to {
            let start_tok = i;
            // Outer attributes.
            while i < to && self.toks[i].is_punct(b'#') {
                let mut j = i + 1;
                if self.toks.get(j).is_some_and(|t| t.is_punct(b'!')) {
                    j += 1;
                }
                if self.toks.get(j).is_some_and(|t| t.is_punct(b'[')) {
                    i = self.close_of(j, to);
                } else {
                    break;
                }
            }
            let code_tok = i;
            let mut vis = Visibility::Private;
            if self.toks.get(i).is_some_and(|t| t.is_ident("pub")) {
                vis = Visibility::Public;
                i += 1;
                if self.toks.get(i).is_some_and(|t| t.is_punct(b'(')) {
                    vis = Visibility::Restricted;
                    i = self.close_of(i, to);
                }
            }
            while self.toks.get(i).and_then(Token::ident).is_some_and(|k| {
                matches!(k, "async" | "unsafe" | "extern" | "default")
                    || (k == "const"
                        && self
                            .toks
                            .get(i + 1)
                            .and_then(Token::ident)
                            .is_some_and(|n| matches!(n, "fn" | "unsafe" | "async" | "extern")))
            }) {
                i += 1;
            }
            let Some(kw) = self.toks.get(i).and_then(Token::ident) else {
                if self.toks.get(i).is_some_and(|t| t.is_punct(b'{')) {
                    i = self.close_of(i, to);
                } else {
                    i = (i + 1).max(start_tok + 1);
                }
                continue;
            };
            let name_tok = self
                .toks
                .get(i + 1)
                .and_then(Token::ident)
                .map(Arc::<str>::from);
            let span = |s: &Self, end_tok: usize| Span3 {
                start: s.toks[start_tok].at,
                code: s.toks.get(code_tok).map_or(s.end_byte, |t| t.at),
                end: s.byte_after(end_tok.saturating_sub(1)),
            };
            let in_owner = frame.owner.is_some();
            let mod_container = (!frame.mods.is_empty()).then(|| Arc::from(frame.mods.join("::")));
            match (kw, name_tok) {
                ("fn", Some(name)) => {
                    let stop = self.body_or_semi(i + 2, to);
                    let end = if self.toks.get(stop).is_some_and(|t| t.is_punct(b'{')) {
                        self.close_of(stop, to)
                    } else {
                        stop + 1
                    };
                    let (container, qualifier, parent, vis) =
                        frame.member_place(vis, mod_container.as_ref(), module);
                    let kind = if in_owner {
                        SymbolKind::Method
                    } else {
                        SymbolKind::Fn
                    };
                    let head = ItemHead {
                        kind,
                        name,
                        container,
                        member: in_owner,
                        parent,
                        vis,
                        qualifier,
                    };
                    let sp = span(self, end);
                    self.out.push(build_item(head, sp, SigEnd::Brace, self.t));
                    i = end;
                }
                ("struct" | "union" | "enum", Some(name)) => {
                    let stop = self.body_or_semi(i + 2, to);
                    let end = if self.toks.get(stop).is_some_and(|t| t.is_punct(b'{')) {
                        self.close_of(stop, to)
                    } else {
                        stop + 1
                    };
                    let kind = if kw == "enum" {
                        SymbolKind::Enum
                    } else {
                        SymbolKind::Struct
                    };
                    let head = ItemHead {
                        kind,
                        name,
                        container: mod_container.clone(),
                        member: false,
                        parent: None,
                        vis,
                        qualifier: Some(module.clone()),
                    };
                    let sp = span(self, end);
                    self.out.push(build_item(head, sp, SigEnd::Brace, self.t));
                    i = end;
                }
                ("trait", Some(name)) => {
                    let stop = self.body_or_semi(i + 2, to);
                    let end = if self.toks.get(stop).is_some_and(|t| t.is_punct(b'{')) {
                        self.close_of(stop, to)
                    } else {
                        stop + 1
                    };
                    let head = ItemHead {
                        kind: SymbolKind::Trait,
                        name: name.clone(),
                        container: mod_container.clone(),
                        member: false,
                        parent: None,
                        vis,
                        qualifier: Some(module.clone()),
                    };
                    let sp = span(self, end);
                    self.out.push(build_item(head, sp, SigEnd::Brace, self.t));
                    let idx = self.out.len() - 1;
                    if self.toks.get(stop).is_some_and(|t| t.is_punct(b'{')) {
                        let inner = Frame {
                            mods: frame.mods.clone(),
                            owner: Some((join(&frame.mods, &name), name.clone())),
                            trait_of: Some((idx, vis)),
                        };
                        self.level(stop + 1, end.saturating_sub(1), &inner, module);
                    }
                    i = end;
                }
                ("impl", _) => {
                    let stop = self.body_or_semi(i + 1, to);
                    let end = if self.toks.get(stop).is_some_and(|t| t.is_punct(b'{')) {
                        self.close_of(stop, to)
                    } else {
                        stop + 1
                    };
                    let header_from = self.toks.get(i + 1).map_or(self.end_byte, |t| t.at);
                    let header_to = self.toks.get(stop).map_or(self.end_byte, |t| t.at);
                    let (trait_text, ty) = split_impl_header(
                        self.t
                            .comments
                            .get(header_from..header_to)
                            .unwrap_or_default(),
                    );
                    let name = match &trait_text {
                        Some(tr) => format!("impl {tr} for {ty}"),
                        None => format!("impl {ty}"),
                    };
                    let head = ItemHead {
                        kind: SymbolKind::Impl,
                        name: Arc::from(name),
                        container: mod_container.clone(),
                        member: false,
                        parent: None,
                        vis: Visibility::Unknown,
                        qualifier: None,
                    };
                    let sp = span(self, end);
                    let item = build_item(head, sp, SigEnd::Brace, self.t);
                    if let Some(tr) = &trait_text
                        && !tr.starts_with('!')
                    {
                        let root = tr
                            .contains("::")
                            .then(|| Arc::from(tr.split("::").next().unwrap_or(tr).trim()));
                        self.impls.push(ImplFact {
                            trait_name: type_last_segment(tr),
                            trait_root: root,
                            lines: item.lines,
                        });
                    }
                    self.out.push(item);
                    if self.toks.get(stop).is_some_and(|t| t.is_punct(b'{')) {
                        let inner_name = match &trait_text {
                            Some(tr) => format!("{tr} for {ty}"),
                            None => ty.clone(),
                        };
                        let inner = Frame {
                            mods: frame.mods.clone(),
                            owner: Some((join(&frame.mods, &inner_name), type_last_segment(&ty))),
                            trait_of: None,
                        };
                        self.level(stop + 1, end.saturating_sub(1), &inner, module);
                    }
                    i = end;
                }
                ("mod", Some(name)) => {
                    let stop = self.body_or_semi(i + 2, to);
                    let braced = self.toks.get(stop).is_some_and(|t| t.is_punct(b'{'));
                    let end = if braced {
                        self.close_of(stop, to)
                    } else {
                        stop + 1
                    };
                    let head = ItemHead {
                        kind: SymbolKind::Module,
                        name: name.clone(),
                        container: mod_container.clone(),
                        member: false,
                        parent: None,
                        vis,
                        qualifier: Some(module.clone()),
                    };
                    let sp = span(self, end);
                    self.out.push(build_item(head, sp, SigEnd::Brace, self.t));
                    if braced {
                        let mut mods = frame.mods.clone();
                        mods.push(name.clone());
                        let inner = Frame {
                            mods,
                            owner: None,
                            trait_of: None,
                        };
                        self.level(stop + 1, end.saturating_sub(1), &inner, &name);
                    }
                    i = end;
                }
                ("const" | "static" | "type", Some(_)) => {
                    let mut name_at = i + 1;
                    if self.toks.get(name_at).is_some_and(|t| t.is_ident("mut")) {
                        name_at += 1;
                    }
                    let Some(name) = self
                        .toks
                        .get(name_at)
                        .and_then(Token::ident)
                        .map(Arc::<str>::from)
                    else {
                        i += 1;
                        continue;
                    };
                    let end = self.semi(name_at + 1, to);
                    let kind = match kw {
                        "const" => SymbolKind::Const,
                        "static" => SymbolKind::Static,
                        _ => SymbolKind::TypeAlias,
                    };
                    let (container, qualifier, parent, vis) =
                        frame.member_place(vis, mod_container.as_ref(), module);
                    let head = ItemHead {
                        kind,
                        name,
                        container,
                        member: in_owner,
                        parent,
                        vis,
                        qualifier,
                    };
                    let sp = span(self, end);
                    self.out.push(build_item(head, sp, SigEnd::Eq, self.t));
                    i = end;
                }
                ("macro_rules", _) if self.toks.get(i + 1).is_some_and(|t| t.is_punct(b'!')) => {
                    let Some(name) = self
                        .toks
                        .get(i + 2)
                        .and_then(Token::ident)
                        .map(Arc::<str>::from)
                    else {
                        i += 1;
                        continue;
                    };
                    let open = i + 3;
                    let mut end = self.close_of(open, to);
                    if self.toks.get(end).is_some_and(|t| t.is_punct(b';')) {
                        end += 1;
                    }
                    let head = ItemHead {
                        kind: SymbolKind::Macro,
                        name,
                        container: mod_container.clone(),
                        member: false,
                        parent: None,
                        vis,
                        qualifier: Some(module.clone()),
                    };
                    let sp = span(self, end);
                    self.out.push(build_item(head, sp, SigEnd::Brace, self.t));
                    i = end;
                }
                ("use", _) => i = self.semi(i + 1, to),
                _ => {
                    // A macro call item, a stray token, or text the scanner does not know.
                    let mut j = i + 1;
                    if self.toks.get(j).is_some_and(|t| t.is_punct(b'!')) {
                        j += 1;
                        if self.toks.get(j).is_some_and(Token::ident_like) {
                            j += 1;
                        }
                        if self
                            .toks
                            .get(j)
                            .is_some_and(|t| matches!(t.tok, Tok::Punct(b'(' | b'[' | b'{')))
                        {
                            j = self.close_of(j, to);
                        }
                    }
                    i = j.max(start_tok + 1);
                }
            }
        }
    }
}

impl Token<'_> {
    /// Whether this is an identifier (a macro invocation's optional name).
    fn ident_like(&self) -> bool {
        self.ident().is_some()
    }
}

/// `(trait, type)` of an impl header (`<T> Trait<T> for Type<T> where …`).
fn split_impl_header(header: &str) -> (Option<String>, String) {
    let h = display_form(header);
    let mut h = h.as_str();
    // Leading generics.
    if h.starts_with('<') {
        let mut depth = 0i32;
        for (i, c) in h.char_indices() {
            match c {
                '<' => depth += 1,
                '>' => {
                    depth -= 1;
                    if depth == 0 {
                        h = h[i + 1..].trim_start();
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    let h = h.split(" where ").next().unwrap_or(h).trim();
    match h.split_once(" for ") {
        Some((tr, ty)) => (Some(tr.trim().to_owned()), ty.trim().to_owned()),
        None => (None, h.to_owned()),
    }
}

/// The usage of a text that does not parse, from its tokens in the changed regions.
pub(crate) fn scan_usage(t: &Texts<'_>, regions: &[LineRange], all: bool) -> Usage {
    let toks = tokens(t.structure);
    let mut out = Usage::default();
    let mut i = 0;
    while i < toks.len() {
        let tok = toks[i];
        let Some(name) = tok.ident() else {
            i += 1;
            continue;
        };
        if name == "use" {
            let end = toks[i..]
                .iter()
                .position(|t| t.is_punct(b';'))
                .map_or(toks.len(), |p| i + p);
            let mut prefix = Vec::new();
            let mut j = i + 1;
            use_tokens(&toks[..end], &mut j, &mut prefix, t.lines, &mut out.imports);
            i = end + 1;
            continue;
        }
        let line = t.lines.line_of(tok.at);
        if NOT_NAMES.contains(&name) || !in_regions(regions, all, line) {
            i += 1;
            continue;
        }
        let prev = i.checked_sub(1).map(|p| toks[p]);
        let next = toks.get(i + 1).copied();
        let qualifier = (i >= 3 && toks[i - 1].is_punct(b':') && toks[i - 2].is_punct(b':'))
            .then(|| toks[i - 3].ident())
            .flatten()
            .map(Arc::from);
        let call = next.is_some_and(|n| n.is_punct(b'('))
            || (next.is_some_and(|n| n.is_punct(b':'))
                && toks.get(i + 3).is_some_and(|n| n.is_punct(b'<')));
        let kind = if next.is_some_and(|n| n.is_punct(b'!')) {
            Some(RefKind::Macro)
        } else if call && prev.is_some_and(|p| p.is_punct(b'.')) {
            Some(RefKind::MethodCall)
        } else if call && !prev.is_some_and(|p| p.is_ident("fn")) {
            Some(RefKind::Call)
        } else if capitalised(name) {
            Some(RefKind::Use)
        } else {
            None
        };
        if let Some(kind) = kind {
            out.refs.push(Ref {
                name: Arc::from(name),
                qualifier,
                kind,
                line,
            });
        }
        i += 1;
    }
    out
}

/// Reads a `use` tree from tokens (after `use`, up to its `;`).
fn use_tokens(
    toks: &[Token<'_>],
    i: &mut usize,
    prefix: &mut Vec<String>,
    lines: &LineIndex,
    out: &mut Vec<Import>,
) {
    let depth = prefix.len();
    while *i < toks.len() {
        let tok = toks[*i];
        match tok.tok {
            Tok::Ident(s) => {
                let next_is_path = toks.get(*i + 1).is_some_and(|t| t.is_punct(b':'))
                    && toks.get(*i + 2).is_some_and(|t| t.is_punct(b':'));
                if next_is_path {
                    prefix.push(s.to_owned());
                    *i += 3;
                    continue;
                }
                let line = lines.line_of(tok.at);
                let mut binding = s;
                if toks.get(*i + 1).is_some_and(|t| t.is_ident("as"))
                    && let Some(b) = toks.get(*i + 2).and_then(Token::ident)
                {
                    binding = b;
                    *i += 2;
                }
                out.push(make_import(prefix, s, binding, false, line));
                *i += 1;
                prefix.truncate(depth);
            }
            Tok::Punct(b'*') => {
                out.push(make_import(prefix, "*", "*", true, lines.line_of(tok.at)));
                *i += 1;
                prefix.truncate(depth);
            }
            Tok::Punct(b'{') => {
                *i += 1;
                let mut inner = prefix.clone();
                use_tokens(toks, i, &mut inner, lines, out);
                prefix.truncate(depth);
            }
            Tok::Punct(b'}') => {
                *i += 1;
                return;
            }
            Tok::Punct(b',') => {
                prefix.truncate(depth);
                *i += 1;
            }
            Tok::Punct(_) => *i += 1,
        }
    }
}

#[cfg(test)]
mod tests;
