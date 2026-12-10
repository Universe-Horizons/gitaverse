//! Diesel schemas: `table! { name (pk) { column -> Type, } }` (its tables, their primary keys and
//! columns; a `Nullable<…>` column may be null) and `joinable!(child -> parent (column))`, which
//! makes `column` of `child` refer to the primary key of `parent`. Exact: the schema is the
//! macro's input, written by `diesel print-schema`.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Confidence, EntityFact, EntitySource, FieldFact};
use regex::Regex;

use super::{Draft, Link, Target, finish, matching_brace, schema_root};
use crate::lex::Lang;
use crate::source::Source;
use crate::text::{dir_of, evidence};

/// The detector's name.
pub(crate) const DETECTOR: &str = "diesel";

struct Patterns {
    table_macro: Regex,
    table: Regex,
    column: Regex,
    joinable: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            table_macro: Regex::new(r"\btable\s*!\s*\{").ok()?,
            table: Regex::new(
                r"(?:#\s*\[[^\]]*\]\s*)*([A-Za-z_][A-Za-z0-9_]*(?:\s*\.\s*[A-Za-z_][A-Za-z0-9_]*)?)\s*(?:\(([^)]*)\))?\s*\{",
            )
            .ok()?,
            column: Regex::new(r"(?m)^\s*(?:#\s*\[[^\]]*\]\s*)*([A-Za-z_][A-Za-z0-9_]*)\s*->\s*([^,\n]+?)\s*,?\s*$")
                .ok()?,
            joinable: Regex::new(
                r"\bjoinable\s*!\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*->\s*([A-Za-z_][A-Za-z0-9_]*)\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)\s*\)",
            )
            .ok()?,
        })
    })
    .as_ref()
}

/// The tables of the Rust files of `sources`.
pub(crate) fn detect(sources: &[Source<'_>], roots: &[&str]) -> Vec<EntityFact> {
    let Some(p) = patterns() else {
        return Vec::new();
    };
    let mut drafts: Vec<Draft> = Vec::new();
    // Joins by schema root: (child, column, parent).
    let mut joins: BTreeMap<Arc<str>, Vec<(String, String, String)>> = BTreeMap::new();
    for src in sources.iter().filter(|s| s.lang == Lang::Rust) {
        let code = src.lexed.code.as_str();
        let bytes = code.as_bytes();
        let root = schema_root(src.path, roots);
        for m in p.table_macro.find_iter(code) {
            let open = m.end() - 1;
            let close = matching_brace(bytes, open).unwrap_or(code.len());
            let mut from = open + 1;
            while let Some(c) = code
                .get(from..close)
                .and_then(|body| p.table.captures(body))
            {
                let (Some(all), Some(name)) = (c.get(0), c.get(1)) else {
                    break;
                };
                let table_open = from + all.end() - 1;
                let table_close = matching_brace(bytes, table_open).unwrap_or(close);
                let name: String = name
                    .as_str()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                let name = name.rsplit('.').next().unwrap_or(&name).to_owned();
                let keys: Vec<String> = c.get(2).map_or_else(
                    || vec!["id".to_owned()],
                    |k| {
                        k.as_str()
                            .split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect()
                    },
                );
                let body = code.get(table_open + 1..table_close).unwrap_or("");
                let fields: Vec<FieldFact> = p
                    .column
                    .captures_iter(body)
                    .filter_map(|c| {
                        let (col, ty) = (c.get(1)?, c.get(2)?);
                        let ty: String =
                            ty.as_str().split_whitespace().collect::<Vec<_>>().join(" ");
                        let at = table_open + 1 + col.start();
                        Some(FieldFact {
                            name: Arc::from(col.as_str()),
                            primary: keys.iter().any(|k| k == col.as_str()),
                            unique: false,
                            nullable: ty.starts_with("Nullable<"),
                            references: None,
                            evidence: evidence(
                                src.path,
                                Some(src.lines.at(at)),
                                &format!("{} -> {ty}", col.as_str()),
                                "diesel.column",
                                Confidence::Exact,
                            ),
                            ty: Arc::from(ty.as_str()),
                        })
                    })
                    .collect();
                let start = from + all.start() + (all.len() - all.as_str().trim_start().len());
                drafts.push(Draft {
                    key: name.clone(),
                    dir: dir_of(src.path).to_owned(),
                    fact: EntityFact {
                        schema_root: root.clone(),
                        source: EntitySource::Diesel,
                        name: Arc::from(name.as_str()),
                        provider: None,
                        fields,
                        evidence: evidence(
                            src.path,
                            Some(src.lines.span(start, table_close + 1)),
                            &format!("table! {name}"),
                            "diesel.table",
                            Confidence::Exact,
                        ),
                    },
                    links: Vec::new(),
                });
                from = table_close + 1;
            }
        }
        for c in p.joinable.captures_iter(code) {
            if let (Some(child), Some(parent), Some(column)) = (c.get(1), c.get(2), c.get(3)) {
                joins.entry(root.clone()).or_default().push((
                    child.as_str().to_owned(),
                    column.as_str().to_owned(),
                    parent.as_str().to_owned(),
                ));
            }
        }
    }
    for d in &mut drafts {
        let Some(list) = joins.get(&d.fact.schema_root) else {
            continue;
        };
        for (_, column, parent) in list.iter().filter(|(c, _, _)| *c == d.key) {
            if let Some(i) = d.fact.fields.iter().position(|f| f.name.as_ref() == column) {
                d.links.push(Link {
                    field: i,
                    target: Target::Table(parent.clone()),
                    target_field: None,
                });
            }
        }
    }
    finish(drafts)
}
