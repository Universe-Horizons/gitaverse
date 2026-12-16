//! Entry points: HTTP routes of Express, Fastify, Koa-router and Hono style in JavaScript and
//! TypeScript (`app.get('/path', …)`, `ordersRouter.post('/', …)`), webhooks among them, and
//! `BullMQ` or Bull queue workers and queues; in Python, Flask and `FastAPI` decorators
//! (`@app.get("/x")`, `@router.post("/x")`, `@app.route("/x", methods=[…])`), Django's `path` and
//! `re_path` in `urls.py`, and Celery tasks (`@app.task`, `@shared_task`) as queue consumers; in
//! Go, `http.HandleFunc("/x", …)` and the gin, echo, chi and fiber routers (`r.GET("/x", …)`) with
//! their groups; in Java and Kotlin, Spring's `@GetMapping`, `@PostMapping` and `@RequestMapping`
//! under the class's `@RequestMapping`; in C#, ASP.NET's `[HttpGet("x")]` and `[Route("x")]` under
//! the controller's `[Route]`, and minimal APIs (`app.MapGet("/x", …)`) with their `MapGroup`.
//!
//! A router mounted once under a prefix (`app.use('/webhooks', webhooksRouter)`) gives its routes
//! that prefix: the route's `path` is the whole path (`/webhooks/stripe`), and its evidence says
//! what the cited line holds and where the prefix comes from (`POST /stripe, mounted at /webhooks
//! (src/server.ts:8)`), because the line of the route registers only its own part. When that
//! text would be longer than a `matched` may be, the file and the line go first, then the path is
//! shortened. A router mounted under two prefixes or none keeps the paths it registers; so do a
//! Go group, a `FastAPI` router or Flask blueprint made with a prefix, a Spring controller's
//! `@RequestMapping`, an ASP.NET controller's `[Route]` and a minimal API's `MapGroup`, each
//! within its file. A route is a webhook when its path or its router's name says "webhook"; its
//! vendor is the catalogue product a path segment names, or else the one webhook-sending product
//! the file imports.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{
    Confidence, EntrypointFact, EntrypointKind, ExternalCategory, MAX_MATCHED_CHARS, RelationKind,
    UseFact, UseVia,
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

/// Where a router is mounted under a prefix: the file and the line of the `use` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Mount {
    /// The repository-relative path of the file.
    pub(crate) path: String,
    /// The 1-based line of the call.
    pub(crate) line: u32,
}

/// The prefixes under which routers are mounted, by router name: for each prefix (without its
/// final slash), the first call that mounts the router there.
pub(crate) type Mounts = BTreeMap<String, BTreeMap<String, Mount>>;

/// The prefixes under which routers are mounted (`app.use('/webhooks', …, webhooksRouter)`),
/// by router name, over every file, each with the file and the line of its first `use` call
/// (files in path order).
pub(crate) fn mounts(sources: &[Source<'_>]) -> Mounts {
    let mut out: Mounts = BTreeMap::new();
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
                    .entry(prefix.as_str().trim_end_matches('/').to_owned())
                    .or_insert_with(|| Mount {
                        path: src.path.to_owned(),
                        line: src.lines.line_of(all.start()),
                    });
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

/// The most bytes the arguments of one call, decorator or annotation are looked for in. A `(`
/// that no `)` closes within them is not closed: without the bound, a file of many unclosed calls
/// is read once per call to its end, which grows with the square of its size.
pub(crate) const MAX_CALL_BYTES: usize = 16 * 1024;

/// The index of the `)` that closes the `(` at `open`, within [`MAX_CALL_BYTES`] of it.
pub(crate) fn matching_paren(code: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let end = code.len().min(open.saturating_add(MAX_CALL_BYTES));
    for (k, &b) in code.iter().enumerate().take(end).skip(open) {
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

/// Where the arguments of the call whose `(` is at `open` end: its closing `)`, else (a call left
/// open) [`MAX_CALL_BYTES`] after it or the end of `code`, whichever comes first.
pub(crate) fn call_end(code: &[u8], open: usize) -> usize {
    matching_paren(code, open)
        .unwrap_or_else(|| code.len().min(open.saturating_add(MAX_CALL_BYTES)))
}

/// `prefix` and `path` joined (`/webhooks` and `/stripe` give `/webhooks/stripe`; `/orders` and
/// `/` give `/orders`).
pub(crate) fn join(prefix: &str, path: &str) -> String {
    let path = if path == "/" { "" } else { path };
    let joined = format!("{prefix}{path}");
    if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    }
}

/// The `matched` of a route registered as `own` on a router mounted at `prefix` by `at`:
/// `POST /stripe, mounted at /webhooks (src/server.ts:8)`. Within [`MAX_MATCHED_CHARS`]: the file
/// and the line are left out first, then the route's own path is shortened (ending in `…`).
fn mounted_matched(method: &str, own: &str, prefix: &str, at: &Mount) -> String {
    let prefix = if prefix.is_empty() { "/" } else { prefix };
    let fits = |s: &str| s.chars().count() <= MAX_MATCHED_CHARS;
    let placed = format!(
        "{method} {own}, mounted at {prefix} ({}:{})",
        at.path, at.line
    );
    if fits(&placed) {
        return placed;
    }
    let unplaced = format!("{method} {own}, mounted at {prefix}");
    if fits(&unplaced) {
        return unplaced;
    }
    let rest = unplaced.chars().count() - own.chars().count();
    let room = MAX_MATCHED_CHARS.saturating_sub(rest + 1);
    let short: String = own.chars().take(room).collect();
    let shortened = format!("{method} {short}…, mounted at {prefix}");
    // A prefix too long for any path: the end goes.
    shortened.chars().take(MAX_MATCHED_CHARS).collect()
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

/// The one webhook-sending product `src` imports, if there is exactly one.
fn imported_vendor(src: &Source<'_>, imports: &[Import], cat: &Catalogue) -> Option<Arc<str>> {
    let imported: BTreeSet<Arc<str>> = imports
        .iter()
        .filter_map(|i| import_product(src, cat, i))
        .filter(|p| sends_webhooks(p.category))
        .map(|p| p.id.clone())
        .collect();
    (imported.len() == 1)
        .then(|| imported.first().cloned())
        .flatten()
}

/// A route a scanner found: what its own line registers, and the prefix it is mounted under.
#[derive(Debug, Clone)]
pub(crate) struct RouteHit<'m> {
    /// The HTTP method in upper case; `None` for every method.
    pub(crate) method: Option<String>,
    /// The path its line registers (`/stripe`; `""` for the prefix itself).
    pub(crate) own: String,
    /// The prefix and where it comes from, when the route is mounted under one.
    pub(crate) mount: Option<(String, &'m Mount)>,
    /// The byte offset of the path (or of the registration when it has none).
    pub(crate) at: usize,
    /// Whether the name of its router says "webhook".
    pub(crate) webhook_name: bool,
}

/// `path` with a leading slash when it has a part (`orders/` gives `/orders/`), and without a
/// final slash when it is a prefix.
pub(crate) fn slashed(path: &str) -> String {
    if path.is_empty() || path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    }
}

/// The route `hit` of `src` as an entry point: a webhook when its path or its router's name says
/// so, with the vendor a path segment names or else `vendor`.
pub(crate) fn push_route(
    src: &Source<'_>,
    cat: &Catalogue,
    vendor: Option<&Arc<str>>,
    hit: RouteHit<'_>,
    out: &mut Vec<EntrypointFact>,
) {
    let own = slashed(&hit.own);
    let full = match &hit.mount {
        Some((prefix, _)) => join(prefix, &own),
        None if own.is_empty() => "/".to_owned(),
        None => own.clone(),
    };
    let shown = hit.method.as_deref().unwrap_or("ALL");
    let webhook = full.to_ascii_lowercase().contains("webhook") || hit.webhook_name;
    let vendor = if webhook {
        full.split('/')
            .find_map(|seg| vendor_of_segment(cat, seg))
            .or_else(|| vendor.cloned())
    } else {
        None
    };
    let matched = match &hit.mount {
        Some((prefix, at)) => {
            let own = if own.is_empty() { "/" } else { own.as_str() };
            mounted_matched(shown, own, prefix, at)
        }
        None => format!("{shown} {full}"),
    };
    out.push(EntrypointFact {
        kind: if webhook {
            EntrypointKind::Webhook
        } else {
            EntrypointKind::Http
        },
        method: hit.method.map(Arc::from),
        path: Arc::from(full.as_str()),
        vendor,
        evidence: evidence(
            src.path,
            Some(src.lines.at(hit.at)),
            &matched,
            "entrypoint.http",
            Confidence::Heuristic,
        ),
    });
}

/// The HTTP routes of `src`: Express style routers in JavaScript and TypeScript, Flask, `FastAPI`
/// and Django in Python, `net/http` and the gin, echo, chi and fiber routers in Go, Spring in
/// Java and Kotlin, ASP.NET in C#.
pub(crate) fn routes(
    src: &Source<'_>,
    imports: &[Import],
    cat: &Catalogue,
    mounts: &Mounts,
    out: &mut Vec<EntrypointFact>,
) {
    let vendor = imported_vendor(src, imports, cat);
    match src.lang {
        Lang::Js => js_routes(src, cat, vendor.as_ref(), mounts, out),
        Lang::Rust => {}
        Lang::Python => python::routes(src, cat, vendor.as_ref(), out),
        Lang::Go => golang::routes(src, cat, vendor.as_ref(), out),
        Lang::Java | Lang::Kotlin => spring::routes(src, cat, vendor.as_ref(), out),
        Lang::CSharp => aspnet::routes(src, cat, vendor.as_ref(), out),
    }
}

/// The routes of an Express, Fastify, Koa-router or Hono style router.
fn js_routes(
    src: &Source<'_>,
    cat: &Catalogue,
    vendor: Option<&Arc<str>>,
    mounts: &Mounts,
    out: &mut Vec<EntrypointFact>,
) {
    let Some(p) = patterns() else {
        return;
    };
    for c in p.route.captures_iter(&src.lexed.no_comments) {
        let (Some(recv), Some(method), Some(path)) = (c.get(1), c.get(2), c.get(3)) else {
            continue;
        };
        if !src.lexed.is_code(recv.start()) || !is_router(recv.as_str()) {
            continue;
        }
        let mount = mounts
            .get(recv.as_str())
            .filter(|prefixes| prefixes.len() == 1)
            .and_then(|prefixes| prefixes.first_key_value())
            .map(|(prefix, at)| (prefix.clone(), at));
        let method = match method.as_str() {
            "all" => None,
            "del" => Some("DELETE".to_owned()),
            m => Some(m.to_ascii_uppercase()),
        };
        push_route(
            src,
            cat,
            vendor,
            RouteHit {
                method,
                own: path.as_str().to_owned(),
                mount,
                at: path.start(),
                webhook_name: recv.as_str().to_ascii_lowercase().contains("webhook"),
            },
            out,
        );
    }
}

/// `BullMQ` and Bull: `new Worker('name', …)` consumes a queue, `new Queue('name', …)` publishes
/// to one; both on Redis. Celery tasks in Python (`@app.task`, `@shared_task`) consume one too.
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
    if src.lang == Lang::Python {
        python::tasks(src, entrypoints);
        return;
    }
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

mod aspnet;
mod golang;
mod python;
mod spring;

#[cfg(test)]
mod tests;
