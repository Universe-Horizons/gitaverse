//! `SeaORM` entities: `#[sea_orm(table_name = "x")]` on `struct Model`, its fields
//! (`#[sea_orm(primary_key)]`, `unique`, `nullable`, `column_name = "…"`; an `Option<…>` may be
//! null), and the `belongs_to` relations of its `Relation` enum, which make the `from` column
//! refer to the `to` column of the entity of another module (`super::customer::Entity`).

use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Confidence, EntityFact, EntitySource, FieldFact};
use regex::Regex;

use super::{Draft, Link, Target, finish, matching_brace, schema_root, snake_case};
use crate::lex::Lang;
use crate::source::Source;
use crate::text::{dir_of, evidence, file_name};

/// The detector's name.
pub(crate) const DETECTOR: &str = "sea-orm";

struct Patterns {
    table: Regex,
    model: Regex,
    field: Regex,
    relation: Regex,
    variant: Regex,
    belongs_to: Regex,
    from: Regex,
    to: Regex,
    column_name: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            table: Regex::new(r#"#\s*\[\s*sea_orm\s*\([^\]]*\btable_name\s*=\s*"([^"\n]+)""#).ok()?,
            model: Regex::new(r"\bstruct\s+Model\s*\{").ok()?,
            field: Regex::new(
                r"((?:#\s*\[[^\]]*\]\s*)*)(?:pub(?:\s*\([^)]*\))?\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([^,}]+)",
            )
            .ok()?,
            relation: Regex::new(r"\benum\s+Relation\s*\{").ok()?,
            variant: Regex::new(r"#\s*\[\s*sea_orm\s*\(([^\]]*)\)\s*\]").ok()?,
            belongs_to: Regex::new(r#"\bbelongs_to\s*=\s*"([^"\n]+)""#).ok()?,
            from: Regex::new(r#"\bfrom\s*=\s*"\(?\s*(?:[A-Za-z_][A-Za-z0-9_]*\s*::\s*)*([A-Za-z_][A-Za-z0-9_]*)"#)
                .ok()?,
            to: Regex::new(r#"\bto\s*=\s*"\(?\s*(?:[A-Za-z_][A-Za-z0-9_]*\s*::\s*)*([A-Za-z_][A-Za-z0-9_]*)"#)
                .ok()?,
            column_name: Regex::new(r#"\bcolumn_name\s*=\s*"([^"\n]+)""#).ok()?,
        })
    })
    .as_ref()
}

/// The module a Rust file is (`customer` for `entities/customer.rs` and `customer/mod.rs`).
fn module_of(path: &str) -> &str {
    let name = file_name(path);
    let stem = name.strip_suffix(".rs").unwrap_or(name);
    if stem == "mod" {
        file_name(dir_of(path))
    } else {
        stem
    }
}

/// Whether an attribute's text holds the word `word`.
fn has_word(attrs: &str, word: &str) -> bool {
    attrs.match_indices(word).any(|(i, _)| {
        let before = attrs.as_bytes().get(i.wrapping_sub(1)).copied();
        let after = attrs.as_bytes().get(i + word.len()).copied();
        !before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !after.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

/// The entities of the Rust files of `sources`.
pub(crate) fn detect(sources: &[Source<'_>], roots: &[&str]) -> Vec<EntityFact> {
    let Some(p) = patterns() else {
        return Vec::new();
    };
    let mut drafts = Vec::new();
    for src in sources.iter().filter(|s| s.lang == Lang::Rust) {
        let code = src.lexed.code.as_str();
        let text = src.lexed.no_comments.as_str();
        let bytes = code.as_bytes();
        let Some(table) = p.table.captures(text).and_then(|c| {
            let all = c.get(0)?;
            src.lexed.is_code(all.start()).then_some(())?;
            Some((all.start(), c.get(1)?.as_str().to_owned()))
        }) else {
            continue;
        };
        let Some(model) = p.model.find(code.get(table.0..).unwrap_or("")) else {
            continue;
        };
        let open = table.0 + model.end() - 1;
        let close = matching_brace(bytes, open).unwrap_or(code.len());
        let mut fields: Vec<FieldFact> = Vec::new();
        for c in p
            .field
            .captures_iter(code.get(open + 1..close).unwrap_or(""))
        {
            let (Some(attrs), Some(name), Some(ty)) = (c.get(1), c.get(2), c.get(3)) else {
                continue;
            };
            let attrs = text
                .get(open + 1 + attrs.start()..open + 1 + attrs.end())
                .unwrap_or("");
            let ty: String = ty.as_str().split_whitespace().collect::<Vec<_>>().join(" ");
            let column = p
                .column_name
                .captures(attrs)
                .and_then(|c| c.get(1))
                .map_or(name.as_str(), |m| m.as_str());
            let primary = has_word(attrs, "primary_key");
            fields.push(FieldFact {
                name: Arc::from(column),
                primary,
                unique: has_word(attrs, "unique"),
                nullable: !primary && (ty.starts_with("Option<") || has_word(attrs, "nullable")),
                references: None,
                evidence: evidence(
                    src.path,
                    Some(src.lines.at(open + 1 + name.start())),
                    &format!("{}: {ty}", name.as_str()),
                    "sea-orm.column",
                    Confidence::Heuristic,
                ),
                ty: Arc::from(ty.as_str()),
            });
        }
        let mut links = Vec::new();
        if let Some(rel) = p.relation.find(code) {
            let ropen = rel.end() - 1;
            let rclose = matching_brace(bytes, ropen).unwrap_or(code.len());
            let body = text.get(ropen..rclose).unwrap_or("");
            for v in p.variant.captures_iter(body) {
                let Some(args) = v.get(1).map(|a| a.as_str()) else {
                    continue;
                };
                let Some(target) = p.belongs_to.captures(args).and_then(|c| c.get(1)) else {
                    continue;
                };
                // `super::customer::Entity` names the module `customer`; `Entity`, this one.
                let segments: Vec<&str> = target
                    .as_str()
                    .split("::")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                let module = match segments.as_slice() {
                    [.., m, "Entity"] if *m != "super" && *m != "crate" && *m != "self" => *m,
                    _ => module_of(src.path),
                };
                let from = p
                    .from
                    .captures(args)
                    .and_then(|c| c.get(1))
                    .map(|m| snake_case(m.as_str()));
                let to =
                    p.to.captures(args)
                        .and_then(|c| c.get(1))
                        .map(|m| snake_case(m.as_str()));
                if let Some(i) = from.and_then(|f| fields.iter().position(|x| x.name.as_ref() == f))
                {
                    links.push(Link {
                        field: i,
                        target: Target::Module(module.to_owned()),
                        target_field: to,
                    });
                }
            }
        }
        drafts.push(Draft {
            key: module_of(src.path).to_owned(),
            dir: dir_of(src.path).to_owned(),
            fact: EntityFact {
                schema_root: schema_root(src.path, roots),
                source: EntitySource::SeaOrm,
                name: Arc::from(table.1.as_str()),
                provider: None,
                fields,
                evidence: evidence(
                    src.path,
                    Some(src.lines.span(table.0, close + 1)),
                    &format!("struct Model (table {})", table.1),
                    "sea-orm.entity",
                    Confidence::Heuristic,
                ),
            },
            links,
        });
    }
    finish(drafts)
}
