//! Spring entry points in Java and Kotlin: `@GetMapping`, `@PostMapping`, `@PutMapping`,
//! `@DeleteMapping`, `@PatchMapping` and `@RequestMapping` (with `method = RequestMethod.X`) on
//! handlers, under the path of the class's own `@RequestMapping`.

use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::EntrypointFact;
use regex::Regex;

use super::{Mount, RouteHit, call_end, push_route};
use crate::catalogue::Catalogue;
use crate::source::Source;

struct Patterns {
    mapping: Regex,
    named: Regex,
    method: Regex,
    class: Regex,
    any_class: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            mapping: Regex::new(
                r"@(?:org\.springframework\.web\.bind\.annotation\.)?(GetMapping|PostMapping|PutMapping|DeleteMapping|PatchMapping|RequestMapping)\b",
            )
            .ok()?,
            named: Regex::new(r"\b(?:value|path)\s*=\s*").ok()?,
            method: Regex::new(r"\bRequestMethod\s*\.\s*([A-Z]+)").ok()?,
            class: Regex::new(
                r"^\s*(?:@[A-Za-z_][A-Za-z0-9_.]*(?:\s*\([^()]*\))?\s*|(?:public|private|protected|internal|abstract|final|open|data|sealed|static)\s+)*(class|interface)\b",
            )
            .ok()?,
            any_class: Regex::new(r"\b(?:class|interface)\s+[A-Za-z_]").ok()?,
        })
    })
    .as_ref()
}

/// A mapping annotation, read.
struct Mapping {
    /// The annotation's name.
    name: String,
    /// Its paths, each with the byte offset of its text (none: the annotation has no path).
    paths: Vec<(String, usize)>,
    /// The methods of a `@RequestMapping`.
    methods: Vec<String>,
    /// Where it starts.
    at: usize,
    /// The offset of the `class` keyword of the class it annotates, if it annotates one.
    on_class: Option<usize>,
}

/// The string literals of `src` that start inside `from..to`.
fn strings_in<'s>(src: &'s Source<'_>, from: usize, to: usize) -> Vec<(&'s str, usize)> {
    let strings = &src.lexed.strings;
    // The literals are in the order of the text: start at the first after `from`, stop at `to`.
    let first = strings.partition_point(|&(a, _)| a <= from);
    strings
        .get(first..)
        .unwrap_or_default()
        .iter()
        .take_while(|(a, _)| *a < to)
        .filter_map(|&(a, b)| src.lexed.no_comments.get(a..b).map(|t| (t, a)))
        .collect()
}

/// Every mapping annotation of `src`, in order.
fn mappings(src: &Source<'_>, p: &Patterns) -> Vec<Mapping> {
    let code = src.lexed.code.as_str();
    let mut out = Vec::new();
    let found: Vec<_> = p.mapping.captures_iter(code).collect();
    for (k, c) in found.iter().enumerate() {
        let (Some(all), Some(name)) = (c.get(0), c.get(1)) else {
            continue;
        };
        // A call left open ends at the next mapping annotation at the latest.
        let next = found
            .get(k + 1)
            .and_then(|n| n.get(0))
            .map_or(code.len(), |n| n.start());
        let rest = code.get(all.end()..).unwrap_or("");
        let lead = rest.len() - rest.trim_start().len();
        let open = all.end() + lead;
        let (paths, methods, end) = if code.as_bytes().get(open) == Some(&b'(') {
            let close = call_end(code.as_bytes(), open).min(next.max(open));
            let args = code.get(open + 1..close).unwrap_or("");
            // The path is the first argument, or the value of `value =` or `path =`.
            let region = p.named.find(args).map_or(open + 1, |m| open + 1 + m.end());
            let head = code.get(region..close).unwrap_or("").trim_start();
            let region = region + (code.get(region..close).unwrap_or("").len() - head.len());
            let strings = strings_in(src, region, close);
            let paths: Vec<(String, usize)> = if head.starts_with(['{', '[']) {
                // An array of paths, up to its closing bracket: literals one after the other,
                // apart only by commas and spaces (an array left open ends at its last path).
                let end = head.find(['}', ']']).map_or(close, |e| region + e);
                let mut after = region + 1;
                strings
                    .into_iter()
                    .take_while(|&(t, a)| {
                        let apart = code.get(after..a.saturating_sub(1)).is_some_and(|gap| {
                            gap.trim_matches([',', ' ', '\t', '\r', '\n']).is_empty()
                        });
                        after = a + t.len() + 1;
                        a < end && apart
                    })
                    .map(|(t, a)| (t.to_owned(), a))
                    .collect()
            } else if head.starts_with('"') {
                strings
                    .into_iter()
                    .take(1)
                    .map(|(t, a)| (t.to_owned(), a))
                    .collect()
            } else {
                Vec::new()
            };
            let methods = p
                .method
                .captures_iter(args)
                .filter_map(|m| m.get(1))
                .map(|m| m.as_str().to_owned())
                .collect();
            (paths, methods, close + 1)
        } else {
            (Vec::new(), Vec::new(), all.end())
        };
        out.push(Mapping {
            name: name.as_str().to_owned(),
            paths,
            methods,
            at: all.start(),
            on_class: p
                .class
                .captures(code.get(end..).unwrap_or(""))
                .and_then(|c| c.get(1))
                .map(|k| end + k.start()),
        });
    }
    out
}

/// The routes of `src`.
pub(super) fn routes(
    src: &Source<'_>,
    cat: &Catalogue,
    vendor: Option<&Arc<str>>,
    out: &mut Vec<EntrypointFact>,
) {
    let Some(p) = patterns() else {
        return;
    };
    // Where each class starts; a handler takes the mapping of its own class only.
    let code = src.lexed.code.as_str();
    let classes: Vec<usize> = p.any_class.find_iter(code).map(|m| m.start()).collect();
    let class_of = |at: usize| classes.iter().rev().find(|&&c| c < at).copied();
    // The prefix of the class being read, where it comes from, and the class.
    let mut prefix: Option<(String, Mount)> = None;
    let mut prefix_class: Option<usize> = None;
    for m in mappings(src, p) {
        if let Some(class) = m.on_class {
            prefix_class = Some(class);
            prefix = if m.name == "RequestMapping" {
                m.paths
                    .first()
                    .map(|(path, at)| {
                        (
                            super::slashed(path.trim_end_matches('/')),
                            Mount {
                                path: src.path.to_owned(),
                                line: src.lines.line_of(*at),
                            },
                        )
                    })
                    .filter(|(path, _)| !path.is_empty())
            } else {
                None
            };
            continue;
        }
        let methods: Vec<Option<String>> = match m.name.as_str() {
            "RequestMapping" if m.methods.is_empty() => vec![None],
            "RequestMapping" => m.methods.iter().cloned().map(Some).collect(),
            other => vec![Some(
                other
                    .strip_suffix("Mapping")
                    .unwrap_or(other)
                    .to_ascii_uppercase(),
            )],
        };
        let paths = if m.paths.is_empty() {
            vec![(String::new(), m.at)]
        } else {
            m.paths.clone()
        };
        for (path, at) in &paths {
            for method in &methods {
                push_route(
                    src,
                    cat,
                    vendor,
                    RouteHit {
                        method: method.clone(),
                        own: path.clone(),
                        mount: prefix
                            .as_ref()
                            .filter(|_| class_of(m.at) == prefix_class)
                            .map(|(p, at)| (p.clone(), at)),
                        at: *at,
                        webhook_name: false,
                    },
                    out,
                );
            }
        }
    }
}
