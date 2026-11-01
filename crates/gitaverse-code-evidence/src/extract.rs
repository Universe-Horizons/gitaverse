//! Phase 1: the facts of one changed file ([`extract_file`]), parsed and dropped before the next
//! file is read, so a caller on a blocking pool holds one syntax tree at a time.

use std::collections::HashMap;
use std::sync::Arc;

use gitaverse_change_map::{LayerMap, PathKind, package_of, path_kind};
use gitaverse_domain::{DiffLineKind, DiffStatus, Hunk};

use crate::lang::lexer::{LineIndex, Mask, mask, truncate_chars};
use crate::lang::{
    ImplFact, Import, Item, Ref, Texts, Usage, fallback, file_module, merge_regions, rust,
};
use crate::model::{
    Budget, Change, ChangedFile, Confidence, Language, LineRange, QueryKind, SymbolKind, Visibility,
};

/// The longest signature kept (characters).
pub(crate) const MAX_SIG_CHARS: usize = 200;

/// How a file was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Analysis {
    /// Both sides parsed with syn.
    Parsed,
    /// A side did not parse: the token scanner read both.
    Heuristic,
    /// Fallback symbols only (another language, or no text).
    Fallback,
    /// A text was over `max_file_bytes`: fallback symbols only.
    TooLarge,
}

impl Analysis {
    /// The confidence of what this reading found.
    pub(crate) fn confidence(self) -> Confidence {
        match self {
            Self::Parsed => Confidence::Exact,
            Self::Heuristic => Confidence::Heuristic,
            Self::Fallback | Self::TooLarge => Confidence::Guess,
        }
    }
}

/// A hunk with its changed line numbers.
#[derive(Debug, Clone)]
pub(crate) struct RawHunk {
    pub(crate) old: LineRange,
    pub(crate) new: LineRange,
    pub(crate) section: Option<Arc<str>>,
    pub(crate) pure_deletion: bool,
    /// Line numbers of deleted lines (old text).
    pub(crate) del_lines: Vec<u32>,
    /// Line numbers of added lines (new text).
    pub(crate) add_lines: Vec<u32>,
}

/// A search for dependents, before ids.
#[derive(Debug, Clone)]
pub(crate) struct RawQuery {
    pub(crate) needle: Arc<str>,
    pub(crate) qualifier: Option<Arc<str>>,
    pub(crate) kind: QueryKind,
}

/// A changed symbol, before ids.
#[derive(Debug, Clone)]
pub(crate) struct RawSymbol {
    pub(crate) kind: SymbolKind,
    pub(crate) name: Arc<str>,
    pub(crate) container: Option<Arc<str>>,
    pub(crate) member: bool,
    pub(crate) change: Change,
    pub(crate) visibility: Visibility,
    pub(crate) sig_old: Option<Arc<str>>,
    pub(crate) sig_new: Option<Arc<str>>,
    pub(crate) old: Option<LineRange>,
    pub(crate) new: Option<LineRange>,
    /// Indexes into the file's hunks.
    pub(crate) hunks: Vec<u32>,
    pub(crate) confidence: Confidence,
    pub(crate) query: Option<RawQuery>,
    /// The qualifier of a call of it (the type of a method).
    pub(crate) qualifier: Option<Arc<str>>,
}

impl RawSymbol {
    /// The range a reference in the scanned text falls in.
    pub(crate) fn scan_range(&self, old_side: bool) -> Option<LineRange> {
        if old_side { self.old } else { self.new }
    }

    /// Its first line, for ordering.
    pub(crate) fn first_line(&self) -> u32 {
        self.new.or(self.old).map_or(0, |r| r.start)
    }
}

/// A reference in a changed region, with the changed symbol it is in.
#[derive(Debug, Clone)]
pub(crate) struct RawRef {
    pub(crate) r: Ref,
    /// Index into the file's symbols.
    pub(crate) from: Option<usize>,
}

/// An impl of a trait, with the changed impl symbol it is.
#[derive(Debug, Clone)]
pub(crate) struct RawImpl {
    pub(crate) fact: ImplFact,
    pub(crate) from: Option<usize>,
}

/// What [`extract_file`] found in one file: its symbols and what its changed regions refer to,
/// without ids. [`crate::link`] numbers and links the facts of every file of a change.
#[derive(Debug, Clone)]
pub struct FileFacts {
    pub(crate) path: Arc<str>,
    pub(crate) orig_path: Option<Arc<str>>,
    pub(crate) status: DiffStatus,
    pub(crate) layer: Arc<str>,
    pub(crate) package: Option<Arc<str>>,
    pub(crate) kind: PathKind,
    pub(crate) language: Language,
    pub(crate) add: u32,
    pub(crate) del: u32,
    pub(crate) hunks: Vec<RawHunk>,
    pub(crate) analysis: Analysis,
    pub(crate) symbols: Vec<RawSymbol>,
    pub(crate) fallback: Vec<RawSymbol>,
    pub(crate) refs: Vec<RawRef>,
    pub(crate) imports: Vec<Import>,
    pub(crate) impls: Vec<RawImpl>,
    /// Identifiers of changed lines with their line (fallback files).
    pub(crate) tokens: Vec<(Arc<str>, u32)>,
    /// Bytes of text parsed or scanned.
    pub(crate) bytes: usize,
    /// References and locations are in the old text (a deleted file).
    pub(crate) old_side: bool,
}

impl FileFacts {
    /// The file's path.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The bytes of text read for it (both sides): what `max_total_bytes` counts. A caller that
    /// parses files one by one can stop passing texts once the sum reaches its budget.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The symbols [`crate::link`] uses: the parsed ones, or the fallback ones when `degrade`.
    pub(crate) fn effective_symbols(&self, degrade: bool) -> &[RawSymbol] {
        if degrade || matches!(self.analysis, Analysis::Fallback | Analysis::TooLarge) {
            &self.fallback
        } else {
            &self.symbols
        }
    }
}

/// The crate identifier of a package (`gitaverse-ui-model` gives `gitaverse_ui_model`; no
/// package gives the empty string).
pub(crate) fn package_key(package: Option<&str>) -> String {
    package.map(|p| p.replace('-', "_")).unwrap_or_default()
}

/// Reads one changed file: its hunks, its changed symbols (syn for Rust, else the fallback),
/// what its changed regions call, name and import, and the dependent queries of its changed
/// public symbols. The syntax trees are dropped before it returns.
pub fn extract_file(file: &ChangedFile<'_>, layers: &LayerMap, budget: &Budget) -> FileFacts {
    let path: Arc<str> = Arc::from(file.path);
    let package = package_of(file.path).map(|p| Arc::<str>::from(p.name));
    let language = Language::of(file.path);
    let hunks: Vec<RawHunk> = file.hunks.iter().map(raw_hunk).collect();
    let add = hunks
        .iter()
        .map(|h| u32::try_from(h.add_lines.len()).unwrap_or(u32::MAX))
        .sum();
    let del = hunks
        .iter()
        .map(|h| u32::try_from(h.del_lines.len()).unwrap_or(u32::MAX))
        .sum();
    let fallback = fallback_symbols(&hunks, file.status);
    let mut facts = FileFacts {
        orig_path: file.orig_path.map(Arc::from),
        status: file.status,
        layer: Arc::from(layers.layer_of(file.path)),
        kind: path_kind(file.path),
        language,
        add,
        del,
        analysis: Analysis::Fallback,
        symbols: Vec::new(),
        fallback,
        refs: Vec::new(),
        imports: Vec::new(),
        impls: Vec::new(),
        tokens: Vec::new(),
        bytes: 0,
        old_side: file.new_text.is_none() && file.old_text.is_some(),
        hunks,
        package,
        path,
    };
    let has_text = file.old_text.is_some() || file.new_text.is_some();
    if language == Language::Rust && has_text {
        let too_large = [file.old_text, file.new_text]
            .iter()
            .flatten()
            .any(|t| t.len() > budget.max_file_bytes);
        if too_large {
            facts.analysis = Analysis::TooLarge;
        } else {
            let use_syn = [file.old_text, file.new_text]
                .iter()
                .flatten()
                .all(|t| t.len() <= budget.max_parse_bytes);
            read_rust(file, &mut facts, use_syn);
        }
    }
    // Parsed files need them too: `link` falls back to them when the total budget runs out.
    facts.tokens = changed_tokens(file.hunks);
    facts
}

/// A domain hunk with its changed line numbers (counted from the header, as git does).
fn raw_hunk(h: &Hunk) -> RawHunk {
    let mut old_no = h.header.old_start;
    let mut new_no = h.header.new_start;
    let mut del_lines = Vec::new();
    let mut add_lines = Vec::new();
    for l in &h.lines {
        match l.kind {
            DiffLineKind::Context => {
                old_no += 1;
                new_no += 1;
            }
            DiffLineKind::Del => {
                del_lines.push(old_no);
                old_no += 1;
            }
            DiffLineKind::Add => {
                add_lines.push(new_no);
                new_no += 1;
            }
        }
    }
    RawHunk {
        old: LineRange {
            start: h.header.old_start,
            lines: h.header.old_lines,
        },
        new: LineRange {
            start: h.header.new_start,
            lines: h.header.new_lines,
        },
        section: h
            .header
            .section
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Arc::from(truncate_chars(s, MAX_SIG_CHARS))),
        pure_deletion: add_lines.is_empty() && !del_lines.is_empty(),
        del_lines,
        add_lines,
    }
}

/// One fallback symbol per hunk.
fn fallback_symbols(hunks: &[RawHunk], status: DiffStatus) -> Vec<RawSymbol> {
    hunks
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let name = h
                .section
                .as_deref()
                .and_then(fallback::section_name)
                .unwrap_or_else(|| {
                    format!(
                        "@{}",
                        if h.new.lines > 0 {
                            h.new.start
                        } else {
                            h.old.start
                        }
                    )
                });
            let change = match status {
                DiffStatus::Added => Change::Added,
                DiffStatus::Deleted => Change::Removed,
                _ => Change::Modified {
                    signature: false,
                    body: true,
                },
            };
            RawSymbol {
                kind: SymbolKind::Other,
                name: Arc::from(name),
                container: None,
                member: false,
                change,
                visibility: Visibility::Unknown,
                sig_old: None,
                sig_new: None,
                old: (h.old.lines > 0).then_some(h.old),
                new: (h.new.lines > 0).then_some(h.new),
                hunks: vec![u32::try_from(i).unwrap_or(u32::MAX)],
                confidence: Confidence::Guess,
                query: None,
                qualifier: None,
            }
        })
        .collect()
}

/// The identifiers of changed lines a bare token link may use, each once (its first line: the
/// new line of an added line, the hunk's new start for a deleted one).
fn changed_tokens(hunks: &[Hunk]) -> Vec<(Arc<str>, u32)> {
    let mut seen: HashMap<&str, u32> = HashMap::new();
    let mut order = Vec::new();
    for h in hunks {
        let mut new_no = h.header.new_start;
        for l in &h.lines {
            let line = new_no;
            if l.kind != DiffLineKind::Del {
                new_no += 1;
            }
            if l.kind == DiffLineKind::Context {
                continue;
            }
            for w in fallback::line_tokens(&l.text) {
                if !seen.contains_key(w) {
                    seen.insert(w, line);
                    order.push(w);
                }
            }
        }
    }
    order
        .into_iter()
        .map(|w| (Arc::from(w), seen.get(w).copied().unwrap_or(0)))
        .collect()
}

/// One side of a Rust file, read.
struct Side {
    items: Vec<Item>,
    impls: Vec<ImplFact>,
}

/// A side's masked texts and line index.
type Masked = (String, String, LineIndex);

/// The [`Texts`] view of a side's masked texts.
fn texts(m: &Masked) -> Texts<'_> {
    Texts {
        comments: &m.0,
        structure: &m.1,
        lines: &m.2,
    }
}

/// One side read with syn: its items, and its syntax tree when `keep` (the side whose usage is
/// read); `Some((vec![], None))` for a missing side, `None` when the text does not parse.
fn syn_side(
    text: Option<&str>,
    m: Option<&Masked>,
    module: &Arc<str>,
    keep: bool,
) -> Option<(Vec<Item>, Option<rust::Parsed>)> {
    let (Some(text), Some(m)) = (text, m) else {
        return Some((Vec::new(), None));
    };
    let tree = rust::parse(text)?;
    let items = rust::outline(&tree, &texts(m), module);
    if keep {
        return Some((items, Some(tree)));
    }
    drop(tree);
    rust::release_spans();
    Some((items, None))
}

/// Reads a Rust file's changed symbols and usage into `facts`: with syn when `use_syn`, else
/// (or when a side does not parse) with the token scanner.
fn read_rust(file: &ChangedFile<'_>, facts: &mut FileFacts, use_syn: bool) {
    let crate_ident = package_key(facts.package.as_deref());
    let module = file_module(file.path, &crate_ident);
    let old_module = file_module(file.orig_path.unwrap_or(file.path), &crate_ident);
    facts.bytes = file.old_text.map_or(0, str::len) + file.new_text.map_or(0, str::len);
    let masked = |t: &str| {
        (
            mask(t, Mask::Comments),
            mask(t, Mask::CommentsAndStrings),
            LineIndex::new(t),
        )
    };
    let old_m = file.old_text.map(masked);
    let new_m = file.new_text.map(masked);
    // syn, one side at a time: a side's syntax tree is dropped (and proc-macro2's source map
    // emptied) before the next side is parsed, unless its usage is read later. One side that
    // does not parse sends both to the scanner, so the two sides are compared the same way.
    let old_read = use_syn
        .then(|| syn_side(file.old_text, old_m.as_ref(), &old_module, facts.old_side))
        .flatten();
    let new_read = old_read
        .as_ref()
        .and_then(|_| syn_side(file.new_text, new_m.as_ref(), &module, !facts.old_side));
    let usage =
        if let (Some((old_items, old_tree)), Some((new_items, new_tree))) = (old_read, new_read) {
            facts.analysis = Analysis::Parsed;
            facts.symbols = diff_items(
                &old_items,
                &new_items,
                &facts.hunks,
                Confidence::Exact,
                &crate_ident,
            );
            drop((old_items, new_items));
            let (tree, m) = if facts.old_side {
                (old_tree, &old_m)
            } else {
                (new_tree, &new_m)
            };
            let usage = match (&tree, m) {
                (Some(p), Some(m)) => {
                    let regions = regions(&facts.symbols, &facts.hunks, facts.old_side);
                    rust::usage(p, &m.2, &regions, facts.old_side)
                }
                _ => Usage::default(),
            };
            drop(tree);
            rust::release_spans();
            usage
        } else {
            rust::release_spans();
            let side = |m: &Option<Masked>, module: &Arc<str>| match m {
                Some(m) => {
                    let (items, impls) = rust::scan_outline(&texts(m), module);
                    Side { items, impls }
                }
                None => Side {
                    items: Vec::new(),
                    impls: Vec::new(),
                },
            };
            let old = side(&old_m, &old_module);
            let new = side(&new_m, &module);
            facts.analysis = Analysis::Heuristic;
            facts.symbols = diff_items(
                &old.items,
                &new.items,
                &facts.hunks,
                Confidence::Heuristic,
                &crate_ident,
            );
            let scan_m = if facts.old_side { &old_m } else { &new_m };
            let mut usage = match scan_m {
                Some(m) => {
                    let regions = regions(&facts.symbols, &facts.hunks, facts.old_side);
                    rust::scan_usage(&texts(m), &regions, facts.old_side)
                }
                None => Usage::default(),
            };
            usage.impls = if facts.old_side { old.impls } else { new.impls };
            usage
        };
    let symbols = &facts.symbols;
    let old_side = facts.old_side;
    facts.refs = usage
        .refs
        .into_iter()
        .map(|r| RawRef {
            from: innermost(symbols, old_side, r.line),
            r,
        })
        .collect();
    facts.impls = usage
        .impls
        .into_iter()
        .map(|fact| RawImpl {
            from: symbols.iter().position(|s| {
                s.kind == SymbolKind::Impl
                    && s.scan_range(old_side)
                        .is_some_and(|r| r.start == fact.lines.start)
            }),
            fact,
        })
        .collect();
    facts.imports = usage.imports;
}

/// The changed regions of the scanned side: changed symbols' ranges and the hunks' ranges,
/// merged into disjoint ranges sorted by start.
fn regions(symbols: &[RawSymbol], hunks: &[RawHunk], old_side: bool) -> Vec<LineRange> {
    merge_regions(
        symbols
            .iter()
            .filter_map(|s| s.scan_range(old_side))
            .chain(hunks.iter().map(|h| if old_side { h.old } else { h.new }))
            .collect(),
    )
}

/// The innermost changed symbol whose range on the scanned side holds `line` (impl blocks and
/// modules only when nothing smaller does).
fn innermost(symbols: &[RawSymbol], old_side: bool, line: u32) -> Option<usize> {
    symbols
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            s.scan_range(old_side)
                .filter(|r| r.contains(line))
                .map(|r| (i, s, r))
        })
        .min_by_key(|(_, s, r)| {
            (
                matches!(s.kind, SymbolKind::Impl | SymbolKind::Module),
                r.lines,
            )
        })
        .map(|(i, _, _)| i)
}

/// The key an item is matched by across the two sides: (container, kind, name).
type ItemKey = (Option<String>, SymbolKind, String);

/// Whether a range holds one of `lines`, or overlaps one of `ranges`.
fn touched(range: LineRange, lines: &[u32], ranges: &[LineRange]) -> bool {
    lines.iter().any(|&l| range.contains(l)) || ranges.iter().any(|r| range.overlaps(r))
}

/// The changed symbols of a file: items matched old to new by (container, kind, name) and
/// occurrence, compared by signature and body hash, and kept only where a hunk touches them.
/// An added and a removed item of the same kind and container with the same shape (the item
/// with its name blanked) are one renamed symbol. Fields, variants and trait items are kept
/// only when their declaration exists on both sides.
pub(crate) fn diff_items(
    old: &[Item],
    new: &[Item],
    hunks: &[RawHunk],
    confidence: Confidence,
    crate_ident: &str,
) -> Vec<RawSymbol> {
    let old_changed: Vec<u32> = hunks
        .iter()
        .flat_map(|h| h.del_lines.iter().copied())
        .collect();
    let new_changed: Vec<u32> = hunks
        .iter()
        .flat_map(|h| h.add_lines.iter().copied())
        .collect();
    let old_ranges: Vec<LineRange> = hunks.iter().map(|h| h.old).collect();
    let new_ranges: Vec<LineRange> = hunks.iter().map(|h| h.new).collect();
    let key = |it: &Item| -> ItemKey {
        (
            it.container.as_deref().map(str::to_owned),
            it.kind,
            it.name.to_string(),
        )
    };
    // Old items by key, in order: the nth new item with a key pairs with the nth old one.
    let mut old_by_key: HashMap<ItemKey, Vec<usize>> = HashMap::new();
    for (i, it) in old.iter().enumerate() {
        old_by_key.entry(key(it)).or_default().push(i);
    }
    let mut seen: HashMap<ItemKey, usize> = HashMap::new();
    let mut old_match: Vec<Option<usize>> = vec![None; old.len()];
    let mut new_match: Vec<Option<usize>> = vec![None; new.len()];
    for (j, it) in new.iter().enumerate() {
        let k = key(it);
        let n = seen.entry(k.clone()).or_insert(0);
        if let Some(&i) = old_by_key.get(&k).and_then(|v| v.get(*n)) {
            old_match[i] = Some(j);
            new_match[j] = Some(i);
        }
        *n += 1;
    }
    // A field, variant or trait item whose declaration is only on one side goes with it.
    let orphan_new = |it: &Item| {
        it.parent
            .is_some_and(|p| new_match.get(p).copied().flatten().is_none())
    };
    let orphan_old = |it: &Item| {
        it.parent
            .is_some_and(|p| old_match.get(p).copied().flatten().is_none())
    };
    let hunks_of = |old_r: Option<LineRange>, new_r: Option<LineRange>| -> Vec<u32> {
        let mut out: Vec<u32> = hunks
            .iter()
            .enumerate()
            .filter(|(_, h)| {
                old_r.is_some_and(|r| h.del_lines.iter().any(|&l| r.contains(l)))
                    || new_r.is_some_and(|r| h.add_lines.iter().any(|&l| r.contains(l)))
            })
            .map(|(i, _)| u32::try_from(i).unwrap_or(u32::MAX))
            .collect();
        if out.is_empty() {
            out = hunks
                .iter()
                .enumerate()
                .filter(|(_, h)| {
                    old_r.is_some_and(|r| r.overlaps(&h.old))
                        || new_r.is_some_and(|r| r.overlaps(&h.new))
                })
                .map(|(i, _)| u32::try_from(i).unwrap_or(u32::MAX))
                .collect();
        }
        out
    };
    let sig = |s: &str| Some(Arc::<str>::from(truncate_chars(s, MAX_SIG_CHARS)));
    let symbol = |o: Option<&Item>, n: Option<&Item>, change: Change| -> Option<RawSymbol> {
        let base = n.or(o)?;
        let old_r = o.map(|i| i.lines);
        let new_r = n.map(|i| i.lines);
        Some(RawSymbol {
            kind: base.kind,
            name: base.name.clone(),
            container: base.container.clone(),
            member: base.member,
            visibility: base.vis,
            sig_old: o.and_then(|i| sig(&i.sig)),
            sig_new: n.and_then(|i| sig(&i.sig)),
            old: old_r,
            new: new_r,
            hunks: hunks_of(old_r, new_r),
            confidence,
            query: None,
            qualifier: base.qualifier.clone(),
            change,
        })
    };
    let mut out = Vec::new();
    let mut added: Vec<usize> = Vec::new();
    let mut removed: Vec<usize> = Vec::new();
    for (j, it) in new.iter().enumerate() {
        match new_match[j] {
            Some(i) => {
                let o = &old[i];
                let signature = o.sig_hash != it.sig_hash;
                let body = o.body_hash != it.body_hash;
                let hit = touched(o.lines, &old_changed, &old_ranges)
                    || touched(it.lines, &new_changed, &new_ranges);
                if (signature || body) && hit {
                    out.extend(symbol(
                        Some(o),
                        Some(it),
                        Change::Modified { signature, body },
                    ));
                }
            }
            None if !orphan_new(it) && touched(it.lines, &new_changed, &new_ranges) => {
                added.push(j);
            }
            None => {}
        }
    }
    for (i, it) in old.iter().enumerate() {
        if old_match[i].is_none() && !orphan_old(it) && touched(it.lines, &old_changed, &old_ranges)
        {
            removed.push(i);
        }
    }
    // Renames: an added and a removed item of the same kind and container, same shape.
    let mut renamed_old = vec![false; old.len()];
    for &j in &added {
        let n = &new[j];
        let pair = removed.iter().copied().find(|&i| {
            let o = &old[i];
            !renamed_old[i]
                && o.kind == n.kind
                && o.container == n.container
                && o.shape_hash == n.shape_hash
        });
        match pair {
            Some(i) => {
                renamed_old[i] = true;
                out.extend(symbol(
                    Some(&old[i]),
                    Some(n),
                    Change::Renamed {
                        from: old[i].name.clone(),
                    },
                ));
            }
            None => out.extend(symbol(None, Some(n), Change::Added)),
        }
    }
    for &i in &removed {
        if !renamed_old[i] {
            out.extend(symbol(Some(&old[i]), None, Change::Removed));
        }
    }
    for s in &mut out {
        s.query = query_of(s, crate_ident);
    }
    out.sort_by(|a, b| (a.first_line(), a.kind, &a.name).cmp(&(b.first_line(), b.kind, &b.name)));
    out
}

/// The dependent query of a changed public Rust symbol: implementers of a changed or removed
/// trait, callers of a function whose signature changed or that was removed or renamed,
/// consumers of a struct or enum whose fields or variants changed.
fn query_of(s: &RawSymbol, crate_ident: &str) -> Option<RawQuery> {
    if s.visibility != Visibility::Public {
        return None;
    }
    let needle = match &s.change {
        Change::Renamed { from } => from.clone(),
        _ => s.name.clone(),
    };
    let gone = matches!(s.change, Change::Removed | Change::Renamed { .. });
    let kind = match (s.kind, &s.change) {
        (SymbolKind::Trait, Change::Modified { .. }) => QueryKind::Implementers,
        (SymbolKind::Trait, _) if gone => QueryKind::Implementers,
        (
            SymbolKind::Fn | SymbolKind::Method,
            Change::Modified {
                signature: true, ..
            },
        ) => QueryKind::Callers,
        (SymbolKind::Fn | SymbolKind::Method, _) if gone => QueryKind::Callers,
        (SymbolKind::Struct | SymbolKind::Enum, Change::Modified { body: true, .. }) => {
            QueryKind::Consumers
        }
        (SymbolKind::Struct | SymbolKind::Enum, _) if gone => QueryKind::Consumers,
        _ => return None,
    };
    let qualifier = match kind {
        QueryKind::Implementers => (!crate_ident.is_empty()).then(|| Arc::from(crate_ident)),
        QueryKind::Callers | QueryKind::Consumers => s.qualifier.clone(),
    };
    Some(RawQuery {
        needle,
        qualifier,
        kind,
    })
}
