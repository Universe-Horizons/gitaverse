//! Phase 2: ids and links ([`link`]). Files are numbered by path, hunks in file order, symbols
//! in file then line order, links by `(from, to, kind, place)`; budgets cut the tail in id
//! order, so the same facts always give the same evidence, whatever order they came in.
//!
//! A reference in a changed region becomes a link to a changed symbol only when it resolves:
//! the name is defined in the same file, imported (`use`) from the symbol's package, written
//! with that package's path, or (as [`Confidence::Heuristic`]) unique among the changed symbols
//! of the referring file's own package. A method needs its type as the qualifier, or (method
//! calls) a unique name and its type imported or in the same package.

use std::collections::HashMap;

use gitaverse_change_map::{PathKind, tested_code_candidates};

use crate::extract::{Analysis, FileFacts, RawSymbol, package_key};
use crate::ids::{EvId, EvKind};
use crate::lang::{RefKind, fallback};
use crate::model::{
    Budget, Confidence, DependentQuery, Evidence, EvidenceStats, FileEv, HunkEv, Link, LinkKind,
    Location, Symbol, SymbolKind,
};

/// A symbol's place before ids: (file index, symbol index in the file's effective list).
type SymRef = (usize, usize);

/// One file during linking.
struct FileCtx<'a> {
    facts: &'a FileFacts,
    degraded: bool,
    pkg: String,
}

impl FileCtx<'_> {
    fn symbols(&self) -> &[RawSymbol] {
        self.facts.effective_symbols(self.degraded)
    }

    fn analysis(&self) -> Analysis {
        if self.degraded {
            Analysis::Fallback
        } else {
            self.facts.analysis
        }
    }

    fn reads_rust(&self) -> bool {
        matches!(self.analysis(), Analysis::Parsed | Analysis::Heuristic)
    }
}

/// The weaker of two confidences.
fn weakest(a: Confidence, b: Confidence) -> Confidence {
    a.max(b)
}

/// A link before ids.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RawLink {
    from: EvId,
    to: EvId,
    kind: LinkKind,
    at: Location,
    confidence: Confidence,
}

/// Numbers the facts of every file of a change and links them; see the module docs. Budgets:
/// files past `max_total_bytes` (in path order) fall back to their fallback symbols, symbols
/// past `max_symbols` and links past `max_links` are left out; each is reported in
/// [`EvidenceStats`].
pub fn link(mut facts: Vec<FileFacts>, budget: &Budget) -> Evidence {
    facts.sort_by(|a, b| a.path.cmp(&b.path));
    let mut stats = EvidenceStats::default();
    let mut total = 0usize;
    let files: Vec<FileCtx<'_>> = facts
        .iter()
        .map(|f| {
            let mut degraded = false;
            if matches!(f.analysis, Analysis::Parsed | Analysis::Heuristic) {
                if total + f.bytes > budget.max_total_bytes {
                    degraded = true;
                    stats.total_bytes_truncated = true;
                } else {
                    total += f.bytes;
                }
            }
            FileCtx {
                facts: f,
                degraded,
                pkg: package_key(f.package.as_deref()),
            }
        })
        .collect();
    for f in &files {
        match f.analysis() {
            Analysis::Parsed => stats.parsed += 1,
            Analysis::Heuristic => stats.heuristic += 1,
            Analysis::Fallback => stats.fallback += 1,
            Analysis::TooLarge => {
                stats.fallback += 1;
                stats.skipped_too_large.push(f.facts.path.clone());
            }
        }
    }

    let file_id = |i: usize| EvId::new(EvKind::File, u32::try_from(i + 1).unwrap_or(u32::MAX));
    let by_path: HashMap<&str, usize> = files
        .iter()
        .enumerate()
        .map(|(i, f)| (&*f.facts.path, i))
        .collect();

    // Hunk ids.
    let mut hunk_ids: Vec<Vec<EvId>> = Vec::with_capacity(files.len());
    let mut n = 0u32;
    for f in &files {
        hunk_ids.push(
            f.facts
                .hunks
                .iter()
                .map(|_| {
                    n += 1;
                    EvId::new(EvKind::Hunk, n)
                })
                .collect(),
        );
    }

    // Symbol ids, cut at the budget.
    let mut sym_ids: HashMap<SymRef, EvId> = HashMap::new();
    let mut order: Vec<SymRef> = Vec::new();
    'files: for (fi, f) in files.iter().enumerate() {
        for si in 0..f.symbols().len() {
            if order.len() >= budget.max_symbols {
                stats.symbols_truncated = true;
                break 'files;
            }
            order.push((fi, si));
        }
    }
    for (k, r) in order.iter().enumerate() {
        sym_ids.insert(
            *r,
            EvId::new(EvKind::Symbol, u32::try_from(k + 1).unwrap_or(u32::MAX)),
        );
    }

    // Files.
    let out_files: Vec<FileEv> = files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let tests_of = (f.facts.kind == PathKind::Test)
                .then(|| {
                    tested_code_candidates(&f.facts.path)
                        .iter()
                        .find_map(|c| by_path.get(c.as_str()).copied())
                })
                .flatten()
                .filter(|&j| j != i)
                .map(file_id);
            FileEv {
                id: file_id(i),
                path: f.facts.path.clone(),
                orig_path: f.facts.orig_path.clone(),
                status: f.facts.status,
                layer: f.facts.layer.clone(),
                package: f.facts.package.clone(),
                kind: f.facts.kind,
                language: f.facts.language,
                add: f.facts.add,
                del: f.facts.del,
                tests_of,
            }
        })
        .collect();

    // Symbols.
    let symbols: Vec<Symbol> = order
        .iter()
        .filter_map(|&(fi, si)| {
            let s = files[fi].symbols().get(si)?;
            Some(Symbol {
                id: sym_ids.get(&(fi, si))?.clone(),
                file: file_id(fi),
                kind: s.kind,
                name: s.name.clone(),
                container: s.container.clone(),
                change: s.change.clone(),
                visibility: s.visibility,
                sig_old: s.sig_old.clone(),
                sig_new: s.sig_new.clone(),
                old: s.old,
                new: s.new,
                hunks: s
                    .hunks
                    .iter()
                    .filter_map(|&h| hunk_ids[fi].get(usize::try_from(h).ok()?).cloned())
                    .collect(),
                confidence: s.confidence,
            })
        })
        .collect();

    // Hunks, with the symbols that touch them.
    let mut hunk_symbols: HashMap<EvId, Vec<EvId>> = HashMap::new();
    for s in &symbols {
        for h in &s.hunks {
            hunk_symbols
                .entry(h.clone())
                .or_default()
                .push(s.id.clone());
        }
    }
    let hunks: Vec<HunkEv> = files
        .iter()
        .enumerate()
        .flat_map(|(fi, f)| {
            let ids = &hunk_ids[fi];
            let hs = &mut hunk_symbols;
            f.facts
                .hunks
                .iter()
                .enumerate()
                .map(move |(hi, h)| {
                    let id = ids[hi].clone();
                    HunkEv {
                        symbols: hs.remove(&id).unwrap_or_default(),
                        id,
                        file: file_id(fi),
                        index: u32::try_from(hi).unwrap_or(u32::MAX),
                        old: h.old,
                        new: h.new,
                        section: h.section.clone(),
                        pure_deletion: h.pure_deletion,
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();

    let resolver = Resolver::new(&files, &sym_ids);
    let mut raw: Vec<RawLink> = Vec::new();
    for (fi, f) in files.iter().enumerate() {
        if f.reads_rust() {
            resolver.rust_links(fi, &out_files, &mut raw);
        } else {
            resolver.token_links(fi, &mut raw);
        }
    }
    // One link per (from, to, kind): the first place it was seen.
    raw.sort();
    raw.dedup_by(|b, a| a.from == b.from && a.to == b.to && a.kind == b.kind);
    if raw.len() > budget.max_links {
        raw.truncate(budget.max_links);
        stats.links_truncated = true;
    }
    let links: Vec<Link> = raw
        .into_iter()
        .enumerate()
        .map(|(k, l)| Link {
            id: EvId::new(EvKind::Link, u32::try_from(k + 1).unwrap_or(u32::MAX)),
            from: l.from,
            to: l.to,
            kind: l.kind,
            at: l.at,
            confidence: l.confidence,
        })
        .collect();

    let mut queries: Vec<DependentQuery> = order
        .iter()
        .filter_map(|&(fi, si)| {
            let s = files[fi].symbols().get(si)?;
            let q = s.query.as_ref()?;
            Some(DependentQuery {
                symbol: sym_ids.get(&(fi, si))?.clone(),
                needle: q.needle.clone(),
                qualifier: q.qualifier.clone(),
                kind: q.kind,
                language: files[fi].facts.language,
            })
        })
        .collect();
    queries.sort_by(|a, b| a.symbol.cmp(&b.symbol));

    Evidence {
        files: out_files,
        hunks,
        symbols,
        links,
        queries,
        stats,
    }
}

/// Name lookups over the changed symbols that kept an id.
struct Resolver<'a> {
    files: &'a [FileCtx<'a>],
    ids: &'a HashMap<SymRef, EvId>,
    /// Changed symbols by name.
    by_name: HashMap<&'a str, Vec<SymRef>>,
    /// How many free (non-member) changed symbols of a package have a name.
    free_count: HashMap<(&'a str, &'a str), u32>,
    /// How many member changed symbols of a package have a name.
    member_count: HashMap<(&'a str, &'a str), u32>,
}

impl<'a> Resolver<'a> {
    fn new(files: &'a [FileCtx<'a>], ids: &'a HashMap<SymRef, EvId>) -> Self {
        let mut by_name: HashMap<&str, Vec<SymRef>> = HashMap::new();
        let mut free_count = HashMap::new();
        let mut member_count = HashMap::new();
        let mut keys: Vec<&SymRef> = ids.keys().collect();
        keys.sort_unstable();
        for &(fi, si) in keys {
            let f = &files[fi];
            let Some(s) = f.symbols().get(si) else {
                continue;
            };
            if s.name.starts_with('@') || matches!(s.kind, SymbolKind::Impl | SymbolKind::Module) {
                continue;
            }
            by_name.entry(&*s.name).or_default().push((fi, si));
            let counts = if s.member {
                &mut member_count
            } else {
                &mut free_count
            };
            *counts.entry((f.pkg.as_str(), &*s.name)).or_insert(0) += 1;
        }
        Self {
            files,
            ids,
            by_name,
            free_count,
            member_count,
        }
    }

    fn sym(&self, r: SymRef) -> Option<&'a RawSymbol> {
        self.files.get(r.0)?.symbols().get(r.1)
    }

    /// Whether file `fi` imports `binding` from package `pkg` (or globs it).
    fn imported(&self, fi: usize, binding: &str, pkg: &str) -> Option<bool> {
        let f = &self.files[fi];
        let root_pkg = |root: &str| -> String {
            match root {
                "crate" | "self" | "super" => f.pkg.clone(),
                other => other.to_owned(),
            }
        };
        let mut glob = false;
        for imp in &f.facts.imports {
            if root_pkg(&imp.root) != pkg {
                continue;
            }
            if imp.glob {
                glob = true;
            } else if &*imp.binding == binding {
                return Some(true);
            }
        }
        glob.then_some(false)
    }

    /// The source of a link: the changed symbol the reference is in, else the file.
    fn source(&self, fi: usize, from: Option<usize>) -> EvId {
        from.and_then(|si| self.ids.get(&(fi, si)).cloned())
            .unwrap_or_else(|| EvId::new(EvKind::File, u32::try_from(fi + 1).unwrap_or(u32::MAX)))
    }

    /// Links of a Rust file: imports, references and trait impls.
    fn rust_links(&self, fi: usize, out_files: &[FileEv], raw: &mut Vec<RawLink>) {
        let f = &self.files[fi];
        let file_ev = EvId::new(EvKind::File, u32::try_from(fi + 1).unwrap_or(u32::MAX));
        let own = f.analysis().confidence();
        let tests_of = out_files
            .get(fi)
            .and_then(|e| e.tests_of.as_ref())
            .map(|id| {
                usize::try_from(id.number())
                    .unwrap_or(usize::MAX)
                    .wrapping_sub(1)
            });
        // Imports.
        for imp in &f.facts.imports {
            if imp.glob {
                continue;
            }
            let pkg = match &*imp.root {
                "crate" | "self" | "super" => f.pkg.clone(),
                other => other.to_owned(),
            };
            let cands: Vec<SymRef> = self
                .by_name
                .get(&*imp.name)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&(tfi, tsi)| {
                    tfi != fi
                        && self.files[tfi].pkg == pkg
                        && self.sym((tfi, tsi)).is_some_and(|s| !s.member)
                })
                .collect();
            // Several in the package: prefer the ones whose file path holds the use path's modules.
            let narrowed: Vec<SymRef> = cands
                .iter()
                .copied()
                .filter(|&(tfi, _)| {
                    !imp.modules.is_empty()
                        && imp
                            .modules
                            .iter()
                            .all(|m| self.files[tfi].facts.path.contains(&**m))
                })
                .collect();
            let (chosen, conf) = match (cands.len(), narrowed.len()) {
                (0, _) => continue,
                (1, _) => (cands, Confidence::Exact),
                (_, 1) => (narrowed, Confidence::Exact),
                _ => (cands, Confidence::Heuristic),
            };
            for t in chosen {
                if let Some(to) = self.ids.get(&t) {
                    raw.push(RawLink {
                        from: file_ev.clone(),
                        to: to.clone(),
                        kind: LinkKind::Imports,
                        at: Location {
                            file: file_ev.clone(),
                            line: imp.line,
                        },
                        confidence: weakest(
                            weakest(conf, own),
                            self.files[t.0].analysis().confidence(),
                        ),
                    });
                }
            }
        }
        // References.
        for rr in &f.facts.refs {
            let r = &rr.r;
            let from = self.source(fi, rr.from);
            for (t, conf) in self.resolve(fi, rr.from, r) {
                let Some(to) = self.ids.get(&t) else { continue };
                if *to == from {
                    continue;
                }
                let kind = if tests_of == Some(t.0) {
                    LinkKind::Tests
                } else if r.kind == RefKind::Use {
                    LinkKind::Uses
                } else {
                    LinkKind::Calls
                };
                raw.push(RawLink {
                    from: from.clone(),
                    to: to.clone(),
                    kind,
                    at: Location {
                        file: file_ev.clone(),
                        line: r.line,
                    },
                    confidence: weakest(
                        weakest(conf, own),
                        self.files[t.0].analysis().confidence(),
                    ),
                });
            }
        }
        // Trait impls.
        for im in &f.facts.impls {
            let name = &*im.fact.trait_name;
            let from = self.source(fi, im.from);
            for &t in self.by_name.get(name).into_iter().flatten() {
                let Some(s) = self.sym(t) else { continue };
                if s.kind != SymbolKind::Trait {
                    continue;
                }
                let tpkg = self.files[t.0].pkg.as_str();
                let conf = if t.0 == fi
                    || self.files[t.0].pkg == f.pkg
                    || self.imported(fi, name, tpkg) == Some(true)
                    || im.fact.trait_root.as_deref() == Some(tpkg)
                {
                    Confidence::Exact
                } else if self.by_name.get(name).is_some_and(|v| {
                    v.iter()
                        .filter(|&&r| self.sym(r).is_some_and(|s| s.kind == SymbolKind::Trait))
                        .count()
                        == 1
                }) {
                    Confidence::Heuristic
                } else {
                    continue;
                };
                let Some(to) = self.ids.get(&t) else { continue };
                raw.push(RawLink {
                    from: from.clone(),
                    to: to.clone(),
                    kind: LinkKind::Implements,
                    at: Location {
                        file: file_ev.clone(),
                        line: im.fact.lines.start,
                    },
                    confidence: weakest(
                        weakest(conf, own),
                        self.files[t.0].analysis().confidence(),
                    ),
                });
            }
        }
    }

    /// The changed symbols a reference resolves to, with how sure the resolution is.
    fn resolve(
        &self,
        fi: usize,
        from: Option<usize>,
        r: &crate::lang::Ref,
    ) -> Vec<(SymRef, Confidence)> {
        let f = &self.files[fi];
        let mut out = Vec::new();
        for &t in self.by_name.get(&*r.name).into_iter().flatten() {
            if t.0 == fi && Some(t.1) == from {
                continue;
            }
            let Some(s) = self.sym(t) else { continue };
            let tf = &self.files[t.0];
            let tpkg = tf.pkg.as_str();
            let same_file = t.0 == fi;
            let same_pkg = tf.pkg == f.pkg;
            let conf = match s.kind {
                SymbolKind::Field => continue,
                SymbolKind::Variant => {
                    let owner = s.qualifier.as_deref();
                    if r.qualifier.as_deref() != owner || owner.is_none() {
                        continue;
                    }
                    let owner = owner.unwrap_or_default();
                    if same_pkg || self.imported(fi, owner, tpkg).is_some() {
                        Confidence::Exact
                    } else {
                        continue;
                    }
                }
                _ if s.member => {
                    let owner = s.qualifier.as_deref().unwrap_or_default();
                    let owner_known = same_pkg || self.imported(fi, owner, tpkg) == Some(true);
                    if r.qualifier.as_deref() == Some(owner) && !owner.is_empty() {
                        if owner_known {
                            Confidence::Exact
                        } else {
                            Confidence::Heuristic
                        }
                    } else if r.kind == RefKind::MethodCall
                        && fallback::bare_allowed(&r.name)
                        && self.member_count.get(&(tpkg, &*r.name)).copied() == Some(1)
                        && owner_known
                    {
                        Confidence::Heuristic
                    } else {
                        continue;
                    }
                }
                _ => {
                    if r.kind == RefKind::MethodCall {
                        continue;
                    }
                    let unique = self.free_count.get(&(tpkg, &*r.name)).copied() == Some(1);
                    match r.qualifier.as_deref() {
                        _ if same_file
                            && r.qualifier
                                .as_deref()
                                .is_none_or(|q| q == "self" || q == "Self") =>
                        {
                            Confidence::Exact
                        }
                        Some(q) if q == tpkg && !tpkg.is_empty() => Confidence::Exact,
                        Some(q) if self.imported(fi, q, tpkg) == Some(true) && unique => {
                            Confidence::Exact
                        }
                        Some("crate" | "super" | "self") if same_pkg && unique => Confidence::Exact,
                        None if self.imported(fi, &r.name, tpkg) == Some(true) => Confidence::Exact,
                        None if (same_pkg || self.imported(fi, &r.name, tpkg).is_some())
                            && unique
                            && fallback::bare_allowed(&r.name) =>
                        {
                            Confidence::Heuristic
                        }
                        Some(q) if same_pkg && unique && file_has_module(&tf.facts.path, q) => {
                            Confidence::Heuristic
                        }
                        _ => continue,
                    }
                }
            };
            out.push((t, conf));
        }
        out
    }

    /// Bare token links of a file read without a parser: a changed-line identifier that is the
    /// name of a changed symbol in another file.
    fn token_links(&self, fi: usize, raw: &mut Vec<RawLink>) {
        let f = &self.files[fi];
        let file_ev = EvId::new(EvKind::File, u32::try_from(fi + 1).unwrap_or(u32::MAX));
        let symbols = f.symbols();
        for (word, line) in &f.facts.tokens {
            if !fallback::bare_allowed(word) {
                continue;
            }
            for &t in self.by_name.get(&**word).into_iter().flatten() {
                if t.0 == fi {
                    continue;
                }
                let Some(to) = self.ids.get(&t) else { continue };
                // The fallback symbol of the hunk the line is in, else the file.
                let from = symbols
                    .iter()
                    .position(|s| s.new.is_some_and(|r| r.contains(*line)))
                    .and_then(|si| self.ids.get(&(fi, si)).cloned())
                    .unwrap_or_else(|| file_ev.clone());
                raw.push(RawLink {
                    from,
                    to: to.clone(),
                    kind: LinkKind::Uses,
                    at: Location {
                        file: file_ev.clone(),
                        line: *line,
                    },
                    confidence: Confidence::Guess,
                });
            }
        }
    }
}

/// Whether `path` is the file of module `module` (`…/module.rs`, `…/module/mod.rs`).
fn file_has_module(path: &str, module: &str) -> bool {
    path.ends_with(&format!("/{module}.rs")) || path.ends_with(&format!("/{module}/mod.rs"))
}
