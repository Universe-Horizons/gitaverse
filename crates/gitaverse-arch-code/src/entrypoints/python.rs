//! Python entry points: Flask and `FastAPI` route decorators, Django URL patterns and Celery tasks.
//!
//! A decorator registers a route when its receiver is named like an application, a router or a
//! blueprint (`app`, `router`, `bp`, `orders_router`), or is one the file makes (`admin =
//! Blueprint(…)`); a router or blueprint made with a prefix (`APIRouter(prefix="/orders")`,
//! `Blueprint(…, url_prefix="/admin")`) gives its routes that prefix. `@app.route` without
//! `methods` is a GET route.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Confidence, EntrypointFact, EntrypointKind};
use regex::Regex;

use super::{Mount, RouteHit, matching_paren, push_route};
use crate::catalogue::Catalogue;
use crate::source::Source;
use crate::text::{evidence, file_name};

struct Patterns {
    decorator: Regex,
    router: Regex,
    prefix: Regex,
    methods: Regex,
    word: Regex,
    django: Regex,
    task: Regex,
    def: Regex,
    task_name: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            decorator: Regex::new(
                r#"@[ \t]*([A-Za-z_][A-Za-z0-9_]*)[ \t]*\.[ \t]*(get|post|put|patch|delete|head|options|route|api_route)[ \t]*\(\s*['"]((?:/[^'"\n]*)?)['"]"#,
            )
            .ok()?,
            router: Regex::new(
                r"(?m)^[ \t]*([A-Za-z_][A-Za-z0-9_]*)[ \t]*(?::[^=\n]*)?=[ \t]*(?:[A-Za-z_][A-Za-z0-9_]*\.)*(APIRouter|Blueprint|FastAPI|Flask)[ \t]*\(",
            )
            .ok()?,
            prefix: Regex::new(r#"\b(?:url_)?prefix\s*=\s*['"](/[^'"\n]*)['"]"#).ok()?,
            methods: Regex::new(r"\bmethods\s*=\s*[\[(]([^\])]*)[\])]").ok()?,
            word: Regex::new(r#"['"]([A-Za-z]+)['"]"#).ok()?,
            django: Regex::new(r#"\b(path|re_path)\s*\(\s*[rR]?['"]([^'"\n]*)['"]\s*(,\s*include\b)?"#)
                .ok()?,
            task: Regex::new(
                r"(?m)^[ \t]*@[ \t]*(?:([A-Za-z_][A-Za-z0-9_]*)[ \t]*\.[ \t]*task|(shared_task))\b",
            )
            .ok()?,
            def: Regex::new(r"(?m)^[ \t]*(?:async[ \t]+)?def[ \t]+([A-Za-z_][A-Za-z0-9_]*)").ok()?,
            task_name: Regex::new(r#"\bname\s*=\s*['"]([^'"\n]+)['"]"#).ok()?,
        })
    })
    .as_ref()
}

/// Whether a receiver name is a Flask or `FastAPI` application, router or blueprint.
fn is_router(name: &str) -> bool {
    matches!(
        name,
        "app" | "application" | "router" | "api" | "bp" | "blueprint" | "server"
    ) || [
        "_router",
        "_app",
        "_api",
        "_bp",
        "_blueprint",
        "Router",
        "App",
    ]
    .iter()
    .any(|s| name.len() > s.len() && name.ends_with(s))
}

/// The routes of `src`: Flask and `FastAPI` decorators, and Django URL patterns in `urls.py`.
pub(super) fn routes(
    src: &Source<'_>,
    cat: &Catalogue,
    vendor: Option<&Arc<str>>,
    out: &mut Vec<EntrypointFact>,
) {
    let Some(p) = patterns() else {
        return;
    };
    let text = src.lexed.no_comments.as_str();
    let code = src.lexed.code.as_bytes();
    // Applications, routers and blueprints made in this file, and the prefixes they are made
    // with, by name (one prefix each).
    let mut known: Vec<&str> = Vec::new();
    let mut made: BTreeMap<&str, Vec<(String, Mount)>> = BTreeMap::new();
    for c in p.router.captures_iter(&src.lexed.code) {
        let (Some(name), Some(class)) = (c.get(1), c.get(2)) else {
            continue;
        };
        known.push(name.as_str());
        let open = class.end()
            + text
                .get(class.end()..)
                .and_then(|t| t.find('('))
                .unwrap_or(0);
        let close = matching_paren(code, open).unwrap_or(text.len());
        let args = text.get(open..close).unwrap_or("");
        let prefix = p
            .prefix
            .captures(args)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim_end_matches('/').to_owned());
        if let Some(prefix) = prefix {
            made.entry(name.as_str()).or_default().push((
                prefix,
                Mount {
                    path: src.path.to_owned(),
                    line: src.lines.line_of(name.start()),
                },
            ));
        }
    }
    for c in p.decorator.captures_iter(text) {
        let (Some(all), Some(recv), Some(verb), Some(path)) =
            (c.get(0), c.get(1), c.get(2), c.get(3))
        else {
            continue;
        };
        if !src.lexed.is_code(all.start())
            || !(is_router(recv.as_str()) || known.contains(&recv.as_str()))
        {
            continue;
        }
        let methods: Vec<Option<String>> = match verb.as_str() {
            "route" | "api_route" => {
                let open = verb.end()
                    + text
                        .get(verb.end()..)
                        .and_then(|t| t.find('('))
                        .unwrap_or(0);
                let close = matching_paren(code, open).unwrap_or(text.len());
                let args = text.get(open..close).unwrap_or("");
                let listed: Vec<Option<String>> = p
                    .methods
                    .captures(args)
                    .and_then(|c| c.get(1))
                    .map(|list| {
                        p.word
                            .captures_iter(list.as_str())
                            .filter_map(|w| w.get(1))
                            .map(|w| Some(w.as_str().to_ascii_uppercase()))
                            .collect()
                    })
                    .unwrap_or_default();
                if listed.is_empty() {
                    vec![Some("GET".to_owned())]
                } else {
                    listed
                }
            }
            m => vec![Some(m.to_ascii_uppercase())],
        };
        let mount = made
            .get(recv.as_str())
            .filter(|m| m.len() == 1)
            .and_then(|m| m.first())
            .map(|(prefix, at)| (prefix.clone(), at));
        for method in methods {
            push_route(
                src,
                cat,
                vendor,
                RouteHit {
                    method,
                    own: path.as_str().to_owned(),
                    mount: mount.clone(),
                    at: path.start(),
                    webhook_name: recv.as_str().to_ascii_lowercase().contains("webhook"),
                },
                out,
            );
        }
    }
    if file_name(src.path) == "urls.py" {
        for c in p.django.captures_iter(text) {
            let (Some(all), Some(kind), Some(path)) = (c.get(0), c.get(1), c.get(2)) else {
                continue;
            };
            // `include(…)` mounts other patterns: it is no entry point of its own.
            if !src.lexed.is_code(all.start()) || c.get(3).is_some() {
                continue;
            }
            let own = if kind.as_str() == "re_path" {
                path.as_str().trim_start_matches('^').trim_end_matches('$')
            } else {
                path.as_str()
            };
            push_route(
                src,
                cat,
                vendor,
                RouteHit {
                    method: None,
                    own: own.to_owned(),
                    mount: None,
                    at: path.start(),
                    webhook_name: false,
                },
                out,
            );
        }
    }
}

/// Celery tasks (`@app.task`, `@celery.task(…)`, `@shared_task`): queue consumers named after
/// the task's `name=` or its function.
pub(super) fn tasks(src: &Source<'_>, out: &mut Vec<EntrypointFact>) {
    let Some(p) = patterns() else {
        return;
    };
    let code = src.lexed.code.as_str();
    let text = src.lexed.no_comments.as_str();
    for c in p.task.captures_iter(code) {
        let Some(all) = c.get(0) else { continue };
        // The decorator's arguments, when it has some.
        let rest = code.get(all.end()..).unwrap_or("");
        let lead = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let open = all.end() + lead;
        let (args, after) = if code.as_bytes().get(open) == Some(&b'(') {
            let close = matching_paren(code.as_bytes(), open).unwrap_or(code.len());
            (text.get(open..close).unwrap_or(""), close)
        } else {
            ("", all.end())
        };
        let Some(def) = p
            .def
            .captures(code.get(after..).unwrap_or(""))
            .and_then(|d| d.get(1))
        else {
            continue;
        };
        let name = p
            .task_name
            .captures(args)
            .and_then(|n| n.get(1))
            .map_or(def.as_str(), |n| n.as_str());
        let at = all.start() + (all.as_str().len() - all.as_str().trim_start().len());
        out.push(EntrypointFact {
            kind: EntrypointKind::QueueConsumer,
            method: None,
            path: Arc::from(name),
            vendor: None,
            evidence: evidence(
                src.path,
                Some(src.lines.at(at)),
                &format!("task {name}"),
                "entrypoint.queue",
                Confidence::Heuristic,
            ),
        });
    }
}
