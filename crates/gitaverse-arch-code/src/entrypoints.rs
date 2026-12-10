//! Entry points in JavaScript and TypeScript: HTTP routes of Express, Fastify, Koa-router and
//! Hono style (`app.get('/path', …)`, `ordersRouter.post('/', …)`), webhooks among them, and
//! `BullMQ` or Bull queue workers and queues.
//!
//! A router mounted once under a prefix (`app.use('/webhooks', webhooksRouter)`) gives its routes
//! that prefix. A route is a webhook when its path or its router's name says "webhook"; its
//! vendor is the catalogue product a path segment names, or else the one webhook-sending product
//! the file imports.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{
    Confidence, EntrypointFact, EntrypointKind, ExternalCategory, RelationKind, UseFact, UseVia,
};
use regex::Regex;

use crate::catalogue::Catalogue;
use crate::externals::{Import, import_product, use_fact};
use crate::lex::Lang;
use crate::source::Source;
use crate::text::evidence;

struct Patterns {
    route: Regex,
    mount: Regex,
    queue: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            route: Regex::new(
                r#"\b([A-Za-z_$][A-Za-z0-9_$]*)\s*\.\s*(get|post|put|patch|delete|del|head|options|all)\s*\(\s*['"`](/[^'"`\n$]*)['"`]"#,
            )
            .ok()?,
            mount: Regex::new(r#"\.\s*use\s*\(\s*['"`](/[^'"`\n$]*)['"`]\s*,"#).ok()?,
            queue: Regex::new(
                r#"\bnew\s+(Worker|Queue)\s*(?:<[^<>()]*>)?\s*\(\s*['"`]([^'"`\n$]+)['"`]"#,
            )
            .ok()?,
        })
    })
    .as_ref()
}

/// Whether a receiver name is a server, an app or a router.
fn is_router(name: &str) -> bool {
    matches!(
        name,
        "app" | "router" | "server" | "fastify" | "api" | "routes" | "hono"
    ) || ["Router", "router", "Routes", "routes", "App", "Server"]
        .iter()
        .any(|s| name.len() > s.len() && name.ends_with(s))
}

/// The prefixes under which routers are mounted (`app.use('/webhooks', …, webhooksRouter)`),
/// by router name, over every file.
pub(crate) fn mounts(sources: &[Source<'_>]) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let Some(p) = patterns() else {
        return out;
    };
    for src in sources.iter().filter(|s| s.lang == Lang::Js) {
        let text = src.lexed.no_comments.as_str();
        let code = src.lexed.code.as_bytes();
        for c in p.mount.captures_iter(text) {
            let (Some(all), Some(prefix)) = (c.get(0), c.get(1)) else {
                continue;
            };
            if !src.lexed.is_code(all.start()) {
                continue;
            }
            // The last argument of the call, when it is a bare name.
            let Some(open) = text.get(all.start()..).and_then(|t| t.find('(')) else {
                continue;
            };
            let open = all.start() + open;
            let Some(close) = matching_paren(code, open) else {
                continue;
            };
            let args = src.lexed.code.get(open + 1..close).unwrap_or("");
            let last = last_argument(args).trim();
            if !last.is_empty()
                && last
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
            {
                out.entry(last.to_owned())
                    .or_default()
                    .insert(prefix.as_str().trim_end_matches('/').to_owned());
            }
        }
    }
    out
}

/// The argument after the last comma at depth 0 of `args`.
fn last_argument(args: &str) -> &str {
    let mut depth = 0i32;
    let mut start = 0;
    for (i, b) in args.bytes().enumerate() {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => start = i + 1,
            _ => {}
        }
    }
    args.get(start..).unwrap_or("")
}

fn matching_paren(code: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &b) in code.iter().enumerate().skip(open) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(k);
                }
            }
            _ => {}
        }
    }
    None
}

/// `prefix` and `path` joined (`/webhooks` and `/stripe` give `/webhooks/stripe`; `/orders` and
/// `/` give `/orders`).
fn join(prefix: &str, path: &str) -> String {
    let path = if path == "/" { "" } else { path };
    let joined = format!("{prefix}{path}");
    if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    }
}

/// Categories of products that may call a webhook.
fn sends_webhooks(category: ExternalCategory) -> bool {
    !matches!(
        category,
        ExternalCategory::Database
            | ExternalCategory::Cache
            | ExternalCategory::Queue
            | ExternalCategory::ObjectStorage
            | ExternalCategory::Search
            | ExternalCategory::Monitoring
            | ExternalCategory::Analytics
            | ExternalCategory::LocalProgram
            | ExternalCategory::OsService
    )
}

/// The catalogue id a path segment names (`stripe`, `github` for `github-api`).
fn vendor_of_segment(cat: &Catalogue, segment: &str) -> Option<Arc<str>> {
    let s = segment.to_ascii_lowercase();
    cat.products
        .iter()
        .find(|p| p.id.as_ref() == s || p.id.strip_suffix("-api") == Some(s.as_str()))
        .map(|p| p.id.clone())
}

/// The HTTP routes of `src`.
pub(crate) fn routes(
    src: &Source<'_>,
    imports: &[Import],
    cat: &Catalogue,
    mounts: &BTreeMap<String, BTreeSet<String>>,
    out: &mut Vec<EntrypointFact>,
) {
    let Some(p) = patterns() else {
        return;
    };
    if src.lang != Lang::Js {
        return;
    }
    // The one webhook-sending product the file imports, if there is exactly one.
    let imported: BTreeSet<Arc<str>> = imports
        .iter()
        .filter_map(|i| import_product(src, cat, i))
        .filter(|p| sends_webhooks(p.category))
        .map(|p| p.id.clone())
        .collect();
    let imported_vendor = (imported.len() == 1)
        .then(|| imported.first().cloned())
        .flatten();
    for c in p.route.captures_iter(&src.lexed.no_comments) {
        let (Some(recv), Some(method), Some(path)) = (c.get(1), c.get(2), c.get(3)) else {
            continue;
        };
        if !src.lexed.is_code(recv.start()) || !is_router(recv.as_str()) {
            continue;
        }
        let full = match mounts.get(recv.as_str()) {
            Some(prefixes) if prefixes.len() == 1 => {
                join(prefixes.first().map_or("", String::as_str), path.as_str())
            }
            _ => path.as_str().to_owned(),
        };
        let method = match method.as_str() {
            "all" => None,
            "del" => Some("DELETE".to_owned()),
            m => Some(m.to_ascii_uppercase()),
        };
        let webhook = full.to_ascii_lowercase().contains("webhook")
            || recv.as_str().to_ascii_lowercase().contains("webhook");
        let vendor = if webhook {
            full.split('/')
                .find_map(|seg| vendor_of_segment(cat, seg))
                .or_else(|| imported_vendor.clone())
        } else {
            None
        };
        let matched = format!("{} {full}", method.as_deref().unwrap_or("ALL"));
        out.push(EntrypointFact {
            kind: if webhook {
                EntrypointKind::Webhook
            } else {
                EntrypointKind::Http
            },
            method: method.map(Arc::from),
            path: Arc::from(full.as_str()),
            vendor,
            evidence: evidence(
                src.path,
                Some(src.lines.at(path.start())),
                &matched,
                "entrypoint.http",
                Confidence::Heuristic,
            ),
        });
    }
}

/// `BullMQ` and Bull: `new Worker('name', …)` consumes a queue, `new Queue('name', …)` publishes
/// to one; both on Redis.
pub(crate) fn queues(
    src: &Source<'_>,
    imports: &[Import],
    cat: &Catalogue,
    entrypoints: &mut Vec<EntrypointFact>,
    uses: &mut Vec<UseFact>,
) {
    let Some(p) = patterns() else {
        return;
    };
    if src.lang != Lang::Js
        || !imports
            .iter()
            .any(|i| i.package == "bullmq" || i.package == "bull")
    {
        return;
    }
    let Some(redis) = cat.by_id("redis") else {
        return;
    };
    for c in p.queue.captures_iter(&src.lexed.no_comments) {
        let (Some(all), Some(class), Some(name)) = (c.get(0), c.get(1), c.get(2)) else {
            continue;
        };
        if !src.lexed.is_code(all.start()) {
            continue;
        }
        let line = Some(src.lines.at(name.start()));
        let label = format!("queue \"{}\"", name.as_str());
        let consumer = class.as_str() == "Worker";
        if consumer {
            entrypoints.push(EntrypointFact {
                kind: EntrypointKind::QueueConsumer,
                method: None,
                path: Arc::from(name.as_str()),
                vendor: None,
                evidence: evidence(
                    src.path,
                    line,
                    &format!("worker \"{}\"", name.as_str()),
                    "entrypoint.queue",
                    Confidence::Heuristic,
                ),
            });
        }
        let mut fact = use_fact(
            redis,
            UseVia::Import,
            evidence(
                src.path,
                line,
                &label,
                "externals.queue",
                Confidence::Heuristic,
            ),
        );
        fact.relation = if consumer {
            RelationKind::Consumes
        } else {
            RelationKind::Publishes
        };
        fact.label = Arc::from(label.as_str());
        uses.push(fact);
    }
}

#[cfg(test)]
mod tests;
