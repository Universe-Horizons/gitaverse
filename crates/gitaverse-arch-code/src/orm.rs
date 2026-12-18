//! Data schemas declared in code: `TypeORM` entities, Django models, `SQLAlchemy` models, Diesel
//! `table!` schemas and `SeaORM` entities, each read by a detector of its own.
//!
//! Every reader names, links and places its entities the same way, because the assembler keys an
//! entity by its schema root and its name, and looks a reference up under the same root:
//!
//! - `name` is the table the source declares (`__tablename__`, Meta `db_table`, `@Entity("x")`,
//!   `#[sea_orm(table_name = "x")]`, the name in `table!`), else the class's name; the class goes
//!   into `matched` (`class Order (table orders)`).
//! - A reference names its target by the name the target's own fact has (a class that declares a
//!   table is named by that table), and the target's field (its one primary key, else `id`).
//! - `schema_root` is the root of the package the file belongs to: the longest package root that
//!   is the file's directory or an ancestor of it, `""` when there is none. The models of one
//!   package often live in several folders, and an entity keeps its id when its file moves.
//!
//! A table with an ORM source and SQL migrations is two facts here, one from each reader.

pub(crate) mod diesel;
pub(crate) mod django;
pub(crate) mod seaorm;
pub(crate) mod sqlalchemy;
pub(crate) mod typeorm;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{EntityFact, PackageFact};
use regex::Regex;

use crate::source::Source;
use crate::text::dir_of;

/// The entities each reader found.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// `TypeORM` entities.
    pub(crate) typeorm: Vec<EntityFact>,
    /// Django models.
    pub(crate) django: Vec<EntityFact>,
    /// `SQLAlchemy` models.
    pub(crate) sqlalchemy: Vec<EntityFact>,
    /// Diesel tables.
    pub(crate) diesel: Vec<EntityFact>,
    /// `SeaORM` entities.
    pub(crate) sea_orm: Vec<EntityFact>,
}

/// Runs the five readers over `sources`.
pub(crate) fn detect(sources: &[Source<'_>], packages: &[PackageFact]) -> Found {
    let roots: Vec<&str> = packages.iter().map(|p| p.root.as_ref()).collect();
    Found {
        typeorm: typeorm::detect(sources, &roots),
        django: django::detect(sources, &roots),
        sqlalchemy: sqlalchemy::detect(sources, &roots),
        diesel: diesel::detect(sources, &roots),
        sea_orm: seaorm::detect(sources, &roots),
    }
}

/// The schema root of the file at `path`: the longest of `roots` that is its directory or an
/// ancestor of it, `""` when there is none.
pub(crate) fn schema_root(path: &str, roots: &[&str]) -> Arc<str> {
    let dir = dir_of(path);
    let best = roots
        .iter()
        .filter(|r| {
            r.is_empty()
                || dir == **r
                || dir
                    .strip_prefix(**r)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by(|a, b| a.len().cmp(&b.len()).then_with(|| b.cmp(a)));
    Arc::from(best.copied().unwrap_or(""))
}

/// What a reference points at, before the targets' names are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// A class (or a struct) by its name.
    Class(String),
    /// A table by its name.
    Table(String),
    /// A Rust module of entities by its name (`customer` of `super::customer::Entity`).
    Module(String),
}

/// A reference of a field, to resolve.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    /// The index of the field.
    pub(crate) field: usize,
    /// Its target.
    pub(crate) target: Target,
    /// The target's field, when the source names it.
    pub(crate) target_field: Option<String>,
}

/// An entity being read: its fact, the key its class is known by, and its references.
#[derive(Debug, Clone)]
pub(crate) struct Draft {
    /// The class, struct or module name references use.
    pub(crate) key: String,
    /// The directory of its file.
    pub(crate) dir: String,
    /// The fact, without its references.
    pub(crate) fact: EntityFact,
    /// The references of its fields.
    pub(crate) links: Vec<Link>,
}

/// A reference as a field holds it: the target's name and field.
type Reference = (Arc<str>, Arc<str>);

/// The facts of `drafts` with every reference named: by the target's fact name and field when
/// the target is among the drafts of the same schema root (one in the same directory first),
/// else by the name the source wrote and the field it named, or `id`.
pub(crate) fn finish(mut drafts: Vec<Draft>) -> Vec<EntityFact> {
    drafts.sort_by(|a, b| {
        (&a.fact.schema_root, &a.dir, &a.key, &a.fact.evidence.path).cmp(&(
            &b.fact.schema_root,
            &b.dir,
            &b.key,
            &b.fact.evidence.path,
        ))
    });
    let mut by_key: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    let mut by_table: BTreeMap<(&str, String), Vec<usize>> = BTreeMap::new();
    for (i, d) in drafts.iter().enumerate() {
        by_key
            .entry((d.fact.schema_root.as_ref(), d.key.as_str()))
            .or_default()
            .push(i);
        by_table
            .entry((
                d.fact.schema_root.as_ref(),
                d.fact.name.to_ascii_lowercase(),
            ))
            .or_default()
            .push(i);
    }
    let pick = |hits: Option<&Vec<usize>>, dir: &str| -> Option<usize> {
        let hits = hits?;
        hits.iter()
            .copied()
            .find(|&i| drafts.get(i).is_some_and(|d| d.dir == dir))
            .or_else(|| hits.first().copied())
    };
    let mut resolved: Vec<(usize, usize, Reference)> = Vec::new();
    for (i, d) in drafts.iter().enumerate() {
        let root = d.fact.schema_root.as_ref();
        for link in &d.links {
            let (hit, written) = match &link.target {
                Target::Class(c) | Target::Module(c) => {
                    (pick(by_key.get(&(root, c.as_str())), &d.dir), c.as_str())
                }
                Target::Table(t) => (
                    pick(by_table.get(&(root, t.to_ascii_lowercase())), &d.dir),
                    t.as_str(),
                ),
            };
            let target = hit.and_then(|h| drafts.get(h));
            let name = target.map_or_else(|| Arc::from(written), |t| t.fact.name.clone());
            let field = link
                .target_field
                .clone()
                .or_else(|| target.and_then(|t| primary_key(&t.fact)))
                .unwrap_or_else(|| "id".to_owned());
            resolved.push((i, link.field, (name, Arc::from(field.as_str()))));
        }
    }
    for (i, field, reference) in resolved {
        if let Some(f) = drafts.get_mut(i).and_then(|d| d.fact.fields.get_mut(field)) {
            f.references = Some(reference);
        }
    }
    drafts.into_iter().map(|d| d.fact).collect()
}

/// The one primary key of an entity, if it has exactly one.
fn primary_key(fact: &EntityFact) -> Option<String> {
    let mut keys = fact.fields.iter().filter(|f| f.primary);
    match (keys.next(), keys.next()) {
        (Some(only), None) => Some(only.name.to_string()),
        _ => None,
    }
}

/// `CamelCase` as `snake_case` (`CustomerId` gives `customer_id`).
pub(crate) fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The index of the brace that closes the `{` at `open` in masked code.
pub(crate) fn matching_brace(code: &[u8], open: usize) -> Option<usize> {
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

/// The arguments of a call, split at the commas outside brackets: each as `(offset, code, text)`
/// where `code` is the masked argument and `text` the argument with its strings, both trimmed.
pub(crate) fn split_args<'t>(
    code: &'t str,
    text: &'t str,
    from: usize,
    to: usize,
) -> Vec<(usize, &'t str, &'t str)> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = from;
    let bytes = code.as_bytes();
    let mut push = |a: usize, b: usize| {
        let (Some(c), Some(t)) = (code.get(a..b), text.get(a..b)) else {
            return;
        };
        let lead = c.len() - c.trim_start().len();
        let c = c.trim();
        if !c.is_empty() {
            out.push((a + lead, c, t.get(lead..lead + c.len()).unwrap_or(c).trim()));
        }
    };
    for i in from..to.min(bytes.len()) {
        match bytes.get(i) {
            Some(b'(' | b'[' | b'{') => depth += 1,
            Some(b')' | b']' | b'}') => depth -= 1,
            Some(b',') if depth == 0 => {
                push(start, i);
                start = i + 1;
            }
            _ => {}
        }
    }
    push(start, to.min(bytes.len()));
    out
}

/// A keyword argument `name=value` of a Python call: the name and the value's text.
pub(crate) fn kwarg(arg: &str) -> Option<(&str, &str)> {
    let (name, value) = arg.split_once('=')?;
    let name = name.trim();
    (!value.starts_with('=')
        && !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then(|| (name, value.trim()))
}

/// The contents of a quoted literal (`"x"`, `'x'`), or `None`.
pub(crate) fn unquote(text: &str) -> Option<&str> {
    let t = text.trim();
    let t = t.strip_prefix(['r', 'R']).unwrap_or(t);
    t.strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .or_else(|| t.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')))
}

/// A Python class: its name, its bases, the line it starts on and the range of its body.
#[derive(Debug, Clone)]
pub(crate) struct PyClass<'t> {
    /// The class's name.
    pub(crate) name: &'t str,
    /// The text of its bases.
    pub(crate) bases: &'t str,
    /// The offset of the `class` keyword.
    pub(crate) start: usize,
    /// The body: from its first line to the end of its last.
    pub(crate) body: (usize, usize),
    /// The indentation of the body's statements.
    pub(crate) indent: usize,
}

fn py_class_pattern() -> Option<&'static Regex> {
    static P: OnceLock<Option<Regex>> = OnceLock::new();
    P.get_or_init(|| {
        Regex::new(r"(?m)^([ \t]*)class[ \t]+([A-Za-z_][A-Za-z0-9_]*)[ \t]*(?:\(([^)]*)\))?[ \t]*:")
            .ok()
    })
    .as_ref()
}

/// The width of a line's indentation.
fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Every class of a Python file's masked `code`, nested ones included.
pub(crate) fn py_classes(code: &str) -> Vec<PyClass<'_>> {
    let Some(re) = py_class_pattern() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in re.captures_iter(code) {
        let (Some(all), Some(lead), Some(name)) = (c.get(0), c.get(1), c.get(2)) else {
            continue;
        };
        let class_indent = lead.as_str().len();
        let body_start = code
            .get(all.end()..)
            .and_then(|r| r.find('\n'))
            .map_or(code.len(), |p| all.end() + p + 1);
        let mut indent = None;
        let mut end = body_start;
        let mut offset = body_start;
        for line in code.get(body_start..).unwrap_or("").split_inclusive('\n') {
            let blank = line.trim().is_empty();
            if !blank {
                let ind = indent_of(line);
                if ind <= class_indent {
                    break;
                }
                indent.get_or_insert(ind);
                end = offset + line.trim_end().len();
            }
            offset += line.len();
        }
        out.push(PyClass {
            name: name.as_str(),
            bases: c.get(3).map_or("", |b| b.as_str()),
            start: lead.end(),
            body: (body_start, end.max(body_start)),
            indent: indent.unwrap_or(class_indent + 4),
        });
    }
    out
}

/// The statements at the top level of a class body: `(offset, line)` of each line indented as
/// the body is.
pub(crate) fn py_statements<'t>(code: &'t str, class: &PyClass<'_>) -> Vec<(usize, &'t str)> {
    let mut out = Vec::new();
    let mut offset = class.body.0;
    for line in code
        .get(class.body.0..class.body.1)
        .unwrap_or("")
        .split_inclusive('\n')
    {
        if !line.trim().is_empty() && indent_of(line) == class.indent {
            let lead = indent_of(line);
            out.push((offset + lead, line.trim_end().get(lead..).unwrap_or("")));
        }
        offset += line.len();
    }
    out
}

#[cfg(test)]
mod tests;
