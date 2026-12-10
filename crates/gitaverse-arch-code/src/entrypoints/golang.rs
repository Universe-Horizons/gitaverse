//! Go entry points: `net/http` handlers (`http.HandleFunc("/x", …)`, with Go 1.22's
//! `"POST /x"` patterns) and the gin, echo, chi and fiber routers (`r.GET("/x", …)`,
//! `r.Get("/x", …)`), under the prefix of a group made in the same file
//! (`v1 := r.Group("/api/v1")`).

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::EntrypointFact;
use regex::Regex;

use super::{Mount, RouteHit, push_route};
use crate::catalogue::Catalogue;
use crate::source::Source;

struct Patterns {
    route: Regex,
    group: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            route: Regex::new(
                r#"\b([A-Za-z_][A-Za-z0-9_]*)\s*\.\s*(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|Any|Get|Post|Put|Patch|Delete|Head|Options|All|Handle|HandleFunc)\s*\(\s*"((?:[A-Z]+[ \t]+)?/[^"\n]*)""#,
            )
            .ok()?,
            group: Regex::new(
                r#"\b([A-Za-z_][A-Za-z0-9_]*)\s*:?=\s*([A-Za-z_][A-Za-z0-9_]*)\s*\.\s*Group\s*\(\s*"(/[^"\n]*)""#,
            )
            .ok()?,
        })
    })
    .as_ref()
}

/// The most groups one prefix is built from.
const MAX_NESTING: usize = 8;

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
    let text = src.lexed.no_comments.as_str();
    // Groups by variable: the parent, the prefix and the line (every assignment).
    let mut groups: BTreeMap<&str, Vec<(&str, &str, u32)>> = BTreeMap::new();
    for c in p.group.captures_iter(text) {
        let (Some(all), Some(var), Some(parent), Some(prefix)) =
            (c.get(0), c.get(1), c.get(2), c.get(3))
        else {
            continue;
        };
        if src.lexed.is_code(all.start()) {
            groups.entry(var.as_str()).or_default().push((
                parent.as_str(),
                prefix.as_str(),
                src.lines.line_of(var.start()),
            ));
        }
    }
    // The whole prefix of a variable assigned once, through its parents.
    let resolve = |var: &str| -> Option<(String, u32)> {
        let mut parts: Vec<&str> = Vec::new();
        let mut line = None;
        let mut name = var;
        for _ in 0..MAX_NESTING {
            let Some([(parent, prefix, at)]) = groups.get(name).map(Vec::as_slice) else {
                break;
            };
            line.get_or_insert(*at);
            parts.push(prefix.trim_end_matches('/'));
            name = parent;
        }
        parts.reverse();
        line.map(|l| (parts.concat(), l))
    };
    let mounts: BTreeMap<&str, (String, Mount)> = groups
        .keys()
        .filter_map(|var| {
            resolve(var).map(|(prefix, line)| {
                (
                    *var,
                    (
                        prefix,
                        Mount {
                            path: src.path.to_owned(),
                            line,
                        },
                    ),
                )
            })
        })
        .collect();
    for c in p.route.captures_iter(text) {
        let (Some(recv), Some(verb), Some(pattern)) = (c.get(1), c.get(2), c.get(3)) else {
            continue;
        };
        let handler = matches!(verb.as_str(), "Handle" | "HandleFunc");
        let receiver = recv.as_str();
        // `http.Get` and a client's `Get` call out; they register nothing.
        if !src.lexed.is_code(recv.start())
            || receiver.to_ascii_lowercase().contains("client")
            || (receiver == "http" && !handler)
        {
            continue;
        }
        let (in_pattern, path) = match pattern.as_str().split_once([' ', '\t']) {
            Some((m, rest)) => (Some(m.to_owned()), rest.trim_start()),
            None => (None, pattern.as_str()),
        };
        let method = match verb.as_str() {
            "Any" | "All" => None,
            "Handle" | "HandleFunc" => in_pattern,
            m => Some(m.to_ascii_uppercase()),
        };
        let at = pattern.start() + (pattern.as_str().len() - path.len());
        push_route(
            src,
            cat,
            vendor,
            RouteHit {
                method,
                own: path.to_owned(),
                mount: mounts.get(receiver).map(|(prefix, m)| (prefix.clone(), m)),
                at,
                webhook_name: receiver.to_ascii_lowercase().contains("webhook"),
            },
            out,
        );
    }
}
