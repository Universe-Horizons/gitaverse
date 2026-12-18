//! Prisma schemas: the datasource's provider and an entity per model, with its fields, keys and
//! references.
//!
//! A field of a model type is a relation, not a column: it is left out, and its
//! `@relation(fields: [...], references: [...])` sets the references of the fields it names.
//! List fields are left out too. `@id`, `@@id([...])`, `@unique` and a one-field
//! `@@unique([...])` mark keys; `@map` and `@@map` names appear in `matched`. The files of one
//! directory form one schema (Prisma's multi-file schemas), sharing its provider.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Confidence, EntityFact, EntitySource, EnvNameFact, FieldFact};
use regex::Regex;

use crate::lex::{Lang, lex};
use crate::text::{Lines, dir_of, evidence};

struct Patterns {
    block: Regex,
    provider: Regex,
    field: Regex,
    list: Regex,
    map: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            block: Regex::new(r"(?m)^[ \t]*(model|enum|datasource|generator|view|type)[ \t]+([A-Za-z_][A-Za-z0-9_]*)\s*\{").ok()?,
            provider: Regex::new(r#"\bprovider\s*=\s*"([^"\n]*)""#).ok()?,
            field: Regex::new(
                r"^([A-Za-z_][A-Za-z0-9_]*)\s+([A-Za-z_][A-Za-z0-9_.]*(?:\([^)]*\))?)(\[\])?(\?)?(.*)$",
            )
            .ok()?,
            list: Regex::new(r"\[([^\]]*)\]").ok()?,
            map: Regex::new(r#"@map\s*\(\s*(?:name\s*:\s*)?"([^"]*)""#).ok()?,
        })
    })
    .as_ref()
}

/// A block of a schema file.
struct Block<'t> {
    keyword: &'t str,
    name: &'t str,
    start: usize,
    /// The body between the braces.
    body: (usize, usize),
    end: usize,
}

/// A schema file, read.
struct Schema<'f> {
    path: &'f str,
    text: String,
    lines: Lines,
}

impl Schema<'_> {
    fn blocks(&self, code: &str) -> Vec<Block<'_>> {
        let Some(p) = patterns() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for c in p.block.captures_iter(&self.text) {
            let (Some(all), Some(kw), Some(name)) = (c.get(0), c.get(1), c.get(2)) else {
                continue;
            };
            let open = all.end().saturating_sub(1);
            let close = matching_brace(code.as_bytes(), open).unwrap_or(self.text.len());
            out.push(Block {
                keyword: kw.as_str(),
                name: name.as_str(),
                start: kw.start(),
                body: (all.end(), close),
                end: (close + 1).min(self.text.len()),
            });
        }
        out
    }
}

fn matching_brace(code: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &b) in code.iter().enumerate().skip(open) {
        match b {
            b'{' => depth += 1,
            b'}' => {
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

/// The names of a `[a, b]` list.
fn names_in(list: &str) -> Vec<String> {
    list.split(',')
        .map(|s| s.trim().trim_matches('"').to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The entities of the Prisma schemas among `files` (`(path, text)`), and the configuration
/// names their datasources read.
pub(crate) fn detect(
    files: &[(&str, &str)],
    entities: &mut Vec<EntityFact>,
    env: &mut Vec<EnvNameFact>,
) {
    let Some(p) = patterns() else {
        return;
    };
    let schemas: Vec<Schema<'_>> = files
        .iter()
        .map(|&(path, text)| {
            let lexed = lex(text, Lang::Js);
            Schema {
                path,
                lines: Lines::new(&lexed.no_comments),
                text: lexed.no_comments,
            }
        })
        .collect();
    // Providers and model names per directory.
    let mut providers: BTreeMap<&str, Arc<str>> = BTreeMap::new();
    let mut models: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut parsed = Vec::new();
    for s in &schemas {
        let code = lex(&s.text, Lang::Js).code;
        let blocks = s.blocks(&code);
        let dir = dir_of(s.path);
        for b in &blocks {
            let body = s.text.get(b.body.0..b.body.1).unwrap_or("");
            match b.keyword {
                "datasource" => {
                    if let Some(v) = p.provider.captures(body).and_then(|c| c.get(1)) {
                        providers
                            .entry(dir)
                            .or_insert_with(|| Arc::from(v.as_str()));
                    }
                    crate::env::prisma_facts(s.path, &s.text, &s.lines, env);
                }
                "model" => {
                    models.entry(dir).or_default().insert(b.name.to_owned());
                }
                _ => {}
            }
        }
        parsed.push((s, blocks));
    }
    for (s, blocks) in &parsed {
        let dir = dir_of(s.path);
        let model_names = models.get(dir).cloned().unwrap_or_default();
        for b in blocks.iter().filter(|b| b.keyword == "model") {
            entities.push(model(s, b, &model_names, providers.get(dir).cloned(), p));
        }
    }
}

/// One model as an entity.
fn model(
    s: &Schema<'_>,
    b: &Block<'_>,
    models: &BTreeSet<String>,
    provider: Option<Arc<str>>,
    p: &Patterns,
) -> EntityFact {
    let mut fields: Vec<FieldFact> = Vec::new();
    let mut map_name: Option<String> = None;
    let mut primary: Vec<String> = Vec::new();
    let mut unique: Vec<String> = Vec::new();
    let mut references: Vec<(String, (String, String))> = Vec::new();
    let mut offset = b.body.0;
    let body = s.text.get(b.body.0..b.body.1).unwrap_or("");
    for raw in body.split('\n') {
        let line_at = offset + (raw.len() - raw.trim_start().len());
        offset += raw.len() + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(attr) = line.strip_prefix("@@") {
            let lists: Vec<Vec<String>> = p
                .list
                .captures_iter(attr)
                .filter_map(|c| c.get(1).map(|m| names_in(m.as_str())))
                .collect();
            if attr.starts_with("id") {
                primary.extend(lists.into_iter().next().unwrap_or_default());
            } else if attr.starts_with("unique") {
                if let Some(cols) = lists.into_iter().next().filter(|c| c.len() == 1) {
                    unique.extend(cols);
                }
            } else if attr.starts_with("map") {
                map_name = attr.split('"').nth(1).map(str::to_owned);
            }
            continue;
        }
        let Some(c) = p.field.captures(line) else {
            continue;
        };
        let (Some(name), Some(ty)) = (c.get(1), c.get(2)) else {
            continue;
        };
        let list = c.get(3).is_some();
        let optional = c.get(4).is_some();
        let attrs = c.get(5).map_or("", |m| m.as_str());
        if models.contains(ty.as_str()) {
            // A relation field: it names the foreign keys of this model.
            if let Some(rel) = attrs.find("@relation") {
                let rel = attrs.get(rel..).unwrap_or("");
                let fields_list = list_after(rel, "fields", p);
                let refs_list = list_after(rel, "references", p);
                for (f, r) in fields_list.iter().zip(refs_list.iter()) {
                    references.push((f.clone(), (ty.as_str().to_owned(), r.clone())));
                }
            }
            continue;
        }
        if list {
            continue;
        }
        let mapped = p
            .map
            .captures(attrs)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_owned());
        let mut matched = format!(
            "{} {}{}",
            name.as_str(),
            ty.as_str(),
            if optional { "?" } else { "" }
        );
        if let Some(m) = &mapped {
            let _ = write!(matched, " @map(\"{m}\")");
        }
        fields.push(FieldFact {
            name: Arc::from(name.as_str()),
            ty: Arc::from(ty.as_str()),
            primary: has_attr(attrs, "@id"),
            unique: has_attr(attrs, "@unique"),
            nullable: optional,
            references: None,
            evidence: evidence(
                s.path,
                Some(s.lines.at(line_at)),
                &matched,
                "prisma.field",
                Confidence::Exact,
            ),
        });
    }
    for f in &mut fields {
        if primary.iter().any(|n| n.as_str() == f.name.as_ref()) {
            f.primary = true;
        }
        if unique.iter().any(|n| n.as_str() == f.name.as_ref()) {
            f.unique = true;
        }
        if let Some((_, (e, r))) = references
            .iter()
            .find(|(n, _)| n.as_str() == f.name.as_ref())
        {
            f.references = Some((Arc::from(e.as_str()), Arc::from(r.as_str())));
        }
    }
    let mut matched = format!("model {}", b.name);
    if let Some(m) = &map_name {
        let _ = write!(matched, " @@map(\"{m}\")");
    }
    EntityFact {
        schema_root: Arc::from(dir_of(s.path)),
        source: EntitySource::Prisma,
        name: Arc::from(b.name),
        provider,
        fields,
        evidence: evidence(
            s.path,
            Some(s.lines.span(b.start, b.end)),
            &matched,
            "prisma.model",
            Confidence::Exact,
        ),
    }
}

/// Whether `attrs` holds the attribute `name` (`@id`, not `@idx`).
fn has_attr(attrs: &str, name: &str) -> bool {
    attrs.match_indices(name).any(|(i, _)| {
        !attrs
            .as_bytes()
            .get(i + name.len())
            .is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
    })
}

/// The names of the list that follows `key:` in a `@relation(...)`.
fn list_after(rel: &str, key: &str, p: &Patterns) -> Vec<String> {
    let mut from = 0;
    while let Some(i) = rel.get(from..).and_then(|r| r.find(key)).map(|i| from + i) {
        from = i + key.len();
        let rest = rel.get(from..).unwrap_or("").trim_start();
        if let Some(rest) = rest.strip_prefix(':') {
            return p
                .list
                .captures(rest)
                .and_then(|c| c.get(1))
                .map(|m| names_in(m.as_str()))
                .unwrap_or_default();
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests;
