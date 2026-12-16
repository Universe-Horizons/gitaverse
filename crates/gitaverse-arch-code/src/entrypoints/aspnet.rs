//! ASP.NET entry points in C#: controller actions (`[HttpGet("x")]`, `[HttpPost]`, `[Route("x")]`)
//! under the controller's `[Route("api/[controller]")]`, and minimal APIs (`app.MapGet("/x", …)`)
//! under the prefix of a `MapGroup("/p")` made in the same file.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::EntrypointFact;
use regex::Regex;

use super::{Mount, RouteHit, call_end, push_route, slashed};
use crate::catalogue::Catalogue;
use crate::source::Source;

struct Patterns {
    attribute: Regex,
    class: Regex,
    any_class: Regex,
    map: Regex,
    group: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            attribute: Regex::new(
                r"\b(HttpGet|HttpPost|HttpPut|HttpDelete|HttpPatch|HttpHead|HttpOptions|Route)(?:Attribute)?\b",
            )
            .ok()?,
            class: Regex::new(
                r"^(?:(?:public|private|protected|internal|abstract|sealed|static|partial)\s+)*class\s+([A-Za-z_][A-Za-z0-9_]*)",
            )
            .ok()?,
            any_class: Regex::new(r"\bclass\s+[A-Za-z_]").ok()?,
            map: Regex::new(
                r#"\b([A-Za-z_][A-Za-z0-9_]*)\s*\.\s*Map(Get|Post|Put|Delete|Patch)\s*\(\s*"([^"\n]*)""#,
            )
            .ok()?,
            group: Regex::new(
                r#"\b([A-Za-z_][A-Za-z0-9_]*)\s*=\s*([A-Za-z_][A-Za-z0-9_]*)\s*\.\s*MapGroup\s*\(\s*"([^"\n]*)""#,
            )
            .ok()?,
        })
    })
    .as_ref()
}

/// A template and the offset of its text.
type Template = (String, usize);

/// An attribute of a run, read.
struct Attribute {
    /// `HttpGet` … or `Route`.
    name: String,
    /// Its template and the offset of its text.
    template: Option<Template>,
    /// Where it starts.
    at: usize,
}

/// The end of the run of attributes that holds the byte at `from` (inside an attribute's
/// brackets): the first byte after them that is neither blank nor inside further brackets.
fn run_end(code: &[u8], from: usize) -> usize {
    let mut depth = 1usize;
    let mut i = from;
    while let Some(&b) = code.get(i) {
        match b {
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            _ if depth == 0 && !b.is_ascii_whitespace() => return i,
            _ => {}
        }
        i += 1;
    }
    code.len()
}

/// Whether the byte before `at` (blanks skipped) opens an attribute or separates two.
fn in_attribute(code: &[u8], at: usize) -> bool {
    code.get(..at)
        .and_then(|head| head.iter().rev().find(|b| !b.is_ascii_whitespace()))
        .is_some_and(|&b| b == b'[' || b == b',')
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
    controller_routes(src, cat, vendor, p, out);
    minimal_routes(src, cat, vendor, p, out);
}

fn controller_routes(
    src: &Source<'_>,
    cat: &Catalogue,
    vendor: Option<&Arc<str>>,
    p: &Patterns,
    out: &mut Vec<EntrypointFact>,
) {
    let code = src.lexed.code.as_str();
    let bytes = code.as_bytes();
    // Attributes grouped by the declaration they stand on (the end of their run).
    let mut runs: BTreeMap<usize, Vec<Attribute>> = BTreeMap::new();
    for c in p.attribute.captures_iter(code) {
        let (Some(all), Some(name)) = (c.get(0), c.get(1)) else {
            continue;
        };
        if !in_attribute(bytes, all.start()) {
            continue;
        }
        let rest = code.get(all.end()..).unwrap_or("");
        let lead = rest.len() - rest.trim_start().len();
        let open = all.end() + lead;
        let (template, after) = if bytes.get(open) == Some(&b'(') {
            let close = call_end(bytes, open);
            let strings = &src.lexed.strings;
            // The literals are in the order of the text: the first after `open`.
            let first = strings
                .get(strings.partition_point(|&(a, _)| a <= open))
                .filter(|(a, _)| *a < close)
                .filter(|(a, _)| {
                    // Only a first, positional argument is the template.
                    code.get(open + 1..a.saturating_sub(1))
                        .is_some_and(|between| between.trim().is_empty())
                })
                .and_then(|&(a, b)| src.lexed.no_comments.get(a..b).map(|t| (t.to_owned(), a)));
            (first, close + 1)
        } else {
            (None, all.end())
        };
        runs.entry(run_end(bytes, after))
            .or_default()
            .push(Attribute {
                name: name.as_str().to_owned(),
                template,
                at: all.start(),
            });
    }
    // Where each class starts; an action takes the route of its own controller only.
    let classes: Vec<usize> = p.any_class.find_iter(code).map(|m| m.start()).collect();
    let class_of = |at: usize| classes.iter().rev().find(|&&c| c < at).copied();
    // The prefix of the controller being read, with the start of its class.
    let mut prefix: Option<(String, Mount)> = None;
    let mut prefix_class: Option<usize> = None;
    for (target, attrs) in &runs {
        let declaration = code.get(*target..).unwrap_or("");
        if let Some(class) = p.class.captures(declaration).and_then(|c| c.get(1)) {
            prefix_class = class_of(*target + class.start());
            let controller = class.as_str();
            let controller = controller
                .strip_suffix("Controller")
                .filter(|c| !c.is_empty())
                .unwrap_or(controller);
            prefix = attrs
                .iter()
                .filter(|a| a.name == "Route")
                .find_map(|a| a.template.as_ref())
                .map(|(t, at)| {
                    (
                        slashed(t.replace("[controller]", controller).trim_end_matches('/')),
                        Mount {
                            path: src.path.to_owned(),
                            line: src.lines.line_of(*at),
                        },
                    )
                })
                .filter(|(t, _)| !t.is_empty());
            continue;
        }
        let route = attrs
            .iter()
            .filter(|a| a.name == "Route")
            .find_map(|a| a.template.clone());
        let verbs: Vec<&Attribute> = attrs.iter().filter(|a| a.name != "Route").collect();
        let mut hits: Vec<(Option<String>, Option<Template>, usize)> = verbs
            .iter()
            .map(|v| {
                let method = v.name.strip_prefix("Http").unwrap_or(&v.name);
                (
                    Some(method.to_ascii_uppercase()),
                    v.template.clone().or_else(|| route.clone()),
                    v.at,
                )
            })
            .collect();
        if verbs.is_empty() {
            hits.extend(
                attrs
                    .iter()
                    .filter_map(|a| a.template.clone().map(|t| (None, Some(t), a.at))),
            );
        }
        for (method, template, at) in hits {
            let (own, at) = template.unwrap_or((String::new(), at));
            // A template that starts with `/` or `~/` ignores the controller's route.
            let absolute = own.starts_with('/') || own.starts_with("~/");
            let own = own.strip_prefix('~').unwrap_or(&own).to_owned();
            push_route(
                src,
                cat,
                vendor,
                RouteHit {
                    method,
                    own,
                    mount: if absolute || class_of(at) != prefix_class {
                        None
                    } else {
                        prefix.as_ref().map(|(p, m)| (p.clone(), m))
                    },
                    at,
                    webhook_name: false,
                },
                out,
            );
        }
    }
}

fn minimal_routes(
    src: &Source<'_>,
    cat: &Catalogue,
    vendor: Option<&Arc<str>>,
    p: &Patterns,
    out: &mut Vec<EntrypointFact>,
) {
    let text = src.lexed.no_comments.as_str();
    let mut groups: BTreeMap<&str, Vec<(String, Mount)>> = BTreeMap::new();
    for c in p.group.captures_iter(text) {
        let (Some(all), Some(var), Some(prefix)) = (c.get(0), c.get(1), c.get(3)) else {
            continue;
        };
        if !src.lexed.is_code(all.start()) {
            continue;
        }
        // A group of a group adds its parent's prefix.
        let parent = c
            .get(2)
            .and_then(|parent| groups.get(parent.as_str()))
            .filter(|g| g.len() == 1)
            .and_then(|g| g.first())
            .map_or(String::new(), |(p, _)| p.clone());
        let whole = format!("{parent}{}", slashed(prefix.as_str()).trim_end_matches('/'));
        groups.entry(var.as_str()).or_default().push((
            whole,
            Mount {
                path: src.path.to_owned(),
                line: src.lines.line_of(var.start()),
            },
        ));
    }
    for c in p.map.captures_iter(text) {
        let (Some(recv), Some(verb), Some(path)) = (c.get(1), c.get(2), c.get(3)) else {
            continue;
        };
        if !src.lexed.is_code(recv.start()) {
            continue;
        }
        let mount = groups
            .get(recv.as_str())
            .filter(|g| g.len() == 1)
            .and_then(|g| g.first())
            .filter(|(p, _)| !p.is_empty())
            .map(|(p, m)| (p.clone(), m));
        push_route(
            src,
            cat,
            vendor,
            RouteHit {
                method: Some(verb.as_str().to_ascii_uppercase()),
                own: path.as_str().to_owned(),
                mount,
                at: path.start(),
                webhook_name: recv.as_str().to_ascii_lowercase().contains("webhook"),
            },
            out,
        );
    }
}
