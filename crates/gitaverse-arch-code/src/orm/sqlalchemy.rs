//! `SQLAlchemy` models: classes with `__tablename__`, their `Column(…)` and `mapped_column(…)`
//! assignments and their annotated `Mapped[…]` columns, `ForeignKey("table.column")` targets, and
//! the targets of many-to-many `relationship(…, secondary=…)` (the other relationships stand on a
//! foreign key column, which already holds the reference).
//!
//! A `Column` may be null unless it is a primary key or says `nullable=False`; a `mapped_column`
//! or a `Mapped[…]` may be null when its type is `Optional[…]` or `… | None`, or it says
//! `nullable=True`.

use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Confidence, EntityFact, EntitySource, FieldFact};
use regex::Regex;

use super::{
    Draft, Link, Target, finish, kwarg, py_classes, py_statements, schema_root, split_args, unquote,
};
use crate::entrypoints::matching_paren;
use crate::externals::imports;
use crate::lex::Lang;
use crate::source::Source;
use crate::text::{dir_of, evidence};

/// The detector's name.
pub(crate) const DETECTOR: &str = "sqlalchemy";

struct Patterns {
    tablename: Regex,
    statement: Regex,
    mapped: Regex,
    foreign: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            tablename: Regex::new(r#"^__tablename__[ \t]*(?::[^=]*)?=[ \t]*['"]([^'"\n]+)['"]"#).ok()?,
            statement: Regex::new(
                r"^([A-Za-z_][A-Za-z0-9_]*)[ \t]*(?::[ \t]*([^=]+?))?[ \t]*(?:=[ \t]*(?:[A-Za-z_][A-Za-z0-9_]*\.)*(Column|mapped_column|relationship)[ \t]*\(|$)",
            )
            .ok()?,
            mapped: Regex::new(r"^(?:[A-Za-z_][A-Za-z0-9_]*\.)*Mapped\[(.*)\]$").ok()?,
            foreign: Regex::new(r#"\bForeignKey\s*\(\s*(?:['"]([^'"\n]+)['"]|([A-Za-z_][A-Za-z0-9_.]*))"#)
                .ok()?,
        })
    })
    .as_ref()
}

/// An annotation `Mapped[T]`, read.
#[derive(Debug, Clone, Default)]
struct Mapped {
    /// `T` as written.
    written: String,
    /// `T` without `Optional[…]` or `| None`.
    ty: String,
    /// Whether it may be null.
    optional: bool,
}

/// The type inside an annotation `Mapped[T]` and whether it may be null.
fn mapped_type(p: &Patterns, annotation: &str) -> Option<Mapped> {
    let written = p
        .mapped
        .captures(annotation.trim())?
        .get(1)?
        .as_str()
        .trim();
    let inner = unquote(written).unwrap_or(written);
    let (ty, optional) = if let Some(t) = inner
        .strip_prefix("Optional[")
        .and_then(|r| r.strip_suffix(']'))
    {
        (t.trim().to_owned(), true)
    } else {
        let parts: Vec<&str> = inner.split('|').map(str::trim).collect();
        if parts.len() > 1 && parts.contains(&"None") {
            let t: Vec<&str> = parts.into_iter().filter(|p| *p != "None").collect();
            (t.join(" | "), true)
        } else {
            (inner.to_owned(), false)
        }
    };
    Some(Mapped {
        written: written.to_owned(),
        ty,
        optional,
    })
}

/// The last segment of a dotted name (`sa.Integer` gives `Integer`).
fn last_segment(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// A column type as written, without its module (`sa.String(50)` gives `String(50)`).
fn type_name(text: &str) -> String {
    let (head, rest) = text.split_at(text.find('(').unwrap_or(text.len()));
    format!("{}{rest}", last_segment(head.trim()))
}

/// The models of the Python files of `sources` that import `SQLAlchemy`.
pub(crate) fn detect(sources: &[Source<'_>], roots: &[&str]) -> Vec<EntityFact> {
    let Some(pat) = patterns() else {
        return Vec::new();
    };
    let mut drafts = Vec::new();
    for src in sources.iter().filter(|s| s.lang == Lang::Python) {
        let uses_it = imports(src).iter().any(|i| {
            let top = i.package.split('.').next().unwrap_or("");
            top == "sqlalchemy" || top == "flask_sqlalchemy" || top == "sqlmodel"
        });
        if !uses_it {
            continue;
        }
        let code = src.lexed.code.as_str();
        let text = src.lexed.no_comments.as_str();
        for class in py_classes(code) {
            let statements = py_statements(code, &class);
            let Some(table) = statements.iter().find_map(|(at, _)| {
                let line = text.get(*at..).and_then(|t| t.lines().next()).unwrap_or("");
                pat.tablename
                    .captures(line)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().to_owned())
            }) else {
                continue;
            };
            let mut fields: Vec<FieldFact> = Vec::new();
            let mut links = Vec::new();
            for (at, line) in &statements {
                let Some(caps) = pat.statement.captures(line) else {
                    continue;
                };
                let Some(name) = caps.get(1) else { continue };
                if name.as_str().starts_with("__") {
                    continue;
                }
                let annotation = caps
                    .get(2)
                    .and_then(|a| text.get(at + a.start()..at + a.end()))
                    .and_then(|a| mapped_type(pat, a));
                let call = caps.get(3).map(|m| m.as_str());
                let (args, from_column) = match (call, caps.get(0)) {
                    (Some(_), Some(all)) => {
                        let open = at + all.end() - 1;
                        let close = matching_paren(code.as_bytes(), open).unwrap_or(code.len());
                        (split_args(code, text, open + 1, close), true)
                    }
                    _ => (Vec::new(), false),
                };
                let flag = |key: &str, want: &str| {
                    args.iter()
                        .any(|(_, _, t)| kwarg(t).is_some_and(|(k, v)| k == key && v == want))
                };
                let positional: Vec<&str> = args
                    .iter()
                    .map(|(_, _, t)| *t)
                    .filter(|t| kwarg(t).is_none())
                    .collect();
                match call {
                    Some("relationship") => {
                        if !args
                            .iter()
                            .any(|(_, _, t)| kwarg(t).is_some_and(|(k, _)| k == "secondary"))
                        {
                            continue;
                        }
                        let target = positional
                            .first()
                            .map(|t| unquote(t).unwrap_or(t).to_owned())
                            .or_else(|| {
                                annotation.as_ref().map(|m| {
                                    let t = m.ty.as_str();
                                    let t =
                                        t.trim_start_matches("List[").trim_start_matches("list[");
                                    let t = t.trim_end_matches(']');
                                    unquote(t).unwrap_or(t).to_owned()
                                })
                            });
                        let Some(target) = target else { continue };
                        links.push(Link {
                            field: fields.len(),
                            target: Target::Class(last_segment(&target).to_owned()),
                            target_field: None,
                        });
                        fields.push(field(
                            src,
                            *at,
                            name.as_str(),
                            "relationship",
                            (false, false, true),
                            &format!("{} = relationship({target})", name.as_str()),
                        ));
                    }
                    None if annotation.is_none() => {}
                    _ => {
                        // A column: its name, its type, its keys.
                        let mut column = name.as_str().to_owned();
                        let mut ty: Option<String> = None;
                        for t in &positional {
                            if let Some(n) = unquote(t) {
                                n.clone_into(&mut column);
                            } else if !t.contains("ForeignKey") && ty.is_none() {
                                ty = Some(type_name(t));
                            }
                        }
                        let mapped = annotation.clone().unwrap_or_default();
                        let optional = mapped.optional;
                        let ty = ty.unwrap_or_else(|| mapped.ty.clone());
                        let primary = flag("primary_key", "True");
                        let nullable = !(flag("nullable", "False") || primary)
                            && (flag("nullable", "True") || call == Some("Column") || optional);
                        if let Some(fk) = args.iter().find_map(|(_, _, t)| pat.foreign.captures(t))
                        {
                            let (target, field) = match (fk.get(1), fk.get(2)) {
                                (Some(s), _) => {
                                    let s = s.as_str();
                                    match s.rsplit_once('.') {
                                        Some((t, f)) => (
                                            Target::Table(last_segment(t).to_owned()),
                                            Some(f.to_owned()),
                                        ),
                                        None => (Target::Table(s.to_owned()), None),
                                    }
                                }
                                (None, Some(attr)) => match attr.as_str().rsplit_once('.') {
                                    Some((class, f)) => (
                                        Target::Class(last_segment(class).to_owned()),
                                        Some(f.to_owned()),
                                    ),
                                    None => (Target::Class(attr.as_str().to_owned()), None),
                                },
                                (None, None) => continue,
                            };
                            links.push(Link {
                                field: fields.len(),
                                target,
                                target_field: field,
                            });
                        }
                        let call_name = call.unwrap_or("Column");
                        let shown = match (&annotation, from_column) {
                            (Some(m), true) => {
                                format!("{}: Mapped[{}] = {call_name}(…)", name.as_str(), m.written)
                            }
                            (Some(m), false) => format!("{}: Mapped[{}]", name.as_str(), m.written),
                            (None, _) => format!("{} = {call_name}({ty})", name.as_str()),
                        };
                        fields.push(field(
                            src,
                            *at,
                            &column,
                            &ty,
                            (primary, flag("unique", "True"), nullable),
                            &shown,
                        ));
                    }
                }
            }
            drafts.push(Draft {
                key: class.name.to_owned(),
                dir: dir_of(src.path).to_owned(),
                fact: EntityFact {
                    schema_root: schema_root(src.path, roots),
                    source: EntitySource::SqlAlchemy,
                    name: Arc::from(table.as_str()),
                    provider: None,
                    fields,
                    evidence: evidence(
                        src.path,
                        Some(src.lines.span(class.start, class.body.1)),
                        &format!("class {} (table {table})", class.name),
                        "sqlalchemy.model",
                        Confidence::Heuristic,
                    ),
                },
                links,
            });
        }
    }
    finish(drafts)
}

/// A field at `at` of `src`; `keys` is (primary, unique, nullable).
fn field(
    src: &Source<'_>,
    at: usize,
    name: &str,
    ty: &str,
    keys: (bool, bool, bool),
    matched: &str,
) -> FieldFact {
    FieldFact {
        name: Arc::from(name),
        ty: Arc::from(ty),
        primary: keys.0,
        unique: keys.1,
        nullable: keys.2,
        references: None,
        evidence: evidence(
            src.path,
            Some(src.lines.at(at)),
            matched,
            "sqlalchemy.column",
            Confidence::Heuristic,
        ),
    }
}
