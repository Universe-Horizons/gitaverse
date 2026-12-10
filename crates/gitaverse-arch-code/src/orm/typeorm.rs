//! `TypeORM` entities: classes under `@Entity`, their `@PrimaryGeneratedColumn`, `@PrimaryColumn`
//! and `@Column` properties (and the date and version columns), and the targets of `@ManyToOne`,
//! `@OneToOne`, `@OneToMany` and `@ManyToMany`.
//!
//! A `@ManyToOne`, or a `@OneToOne` with `@JoinColumn`, owns a foreign key column: its
//! `@JoinColumn({ name })`, else `<property>Id` as `TypeORM` names it; when the class declares
//! that column itself, the column gets the reference. A `@ManyToMany` with `@JoinTable` keeps
//! the property with its reference (the join table has the columns). The other sides
//! (`@OneToMany`, a `@OneToOne` or `@ManyToMany` without a join) hold no column.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Confidence, EntityFact, EntitySource, FieldFact};
use regex::Regex;

use super::{Draft, Link, Target, finish, matching_brace, schema_root};
use crate::entrypoints::matching_paren;
use crate::lex::Lang;
use crate::source::Source;
use crate::text::{dir_of, evidence, is_ident_byte};

/// The detector's name.
pub(crate) const DETECTOR: &str = "typeorm";

struct Patterns {
    entity: Regex,
    class: Regex,
    decorator: Regex,
    property: Regex,
    name_option: Regex,
    type_option: Regex,
    arrow: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            entity: Regex::new(r"@Entity\b").ok()?,
            class: Regex::new(r"\bclass\s+([A-Za-z_$][A-Za-z0-9_$]*)").ok()?,
            decorator: Regex::new(
                r"@(PrimaryGeneratedColumn|PrimaryColumn|Column|CreateDateColumn|UpdateDateColumn|DeleteDateColumn|VersionColumn|ManyToOne|OneToOne|OneToMany|ManyToMany|JoinColumn|JoinTable)\b",
            )
            .ok()?,
            property: Regex::new(
                r"^\s*(?:(?:public|private|protected|readonly|declare)\s+)*([A-Za-z_$][A-Za-z0-9_$]*)\s*([?!])?\s*:\s*([^;=\n]+)",
            )
            .ok()?,
            name_option: Regex::new(r#"\bname\s*:\s*['"`]([^'"`\n]+)['"`]"#).ok()?,
            type_option: Regex::new(r#"\btype\s*:\s*['"`]([^'"`\n]+)['"`]"#).ok()?,
            arrow: Regex::new(r"=>\s*([A-Za-z_$][A-Za-z0-9_$]*)").ok()?,
        })
    })
    .as_ref()
}

/// A decorator in a class body: its name and its arguments' text.
struct Decorator<'t> {
    name: &'t str,
    args: &'t str,
}

/// A decorated property: its decorators, name, optional mark and type.
struct Property<'t> {
    decorators: Vec<Decorator<'t>>,
    name: &'t str,
    optional: bool,
    ty: String,
    at: usize,
}

/// The end of the decorator whose name ends at `end`: after its arguments, if any.
fn decorator_end(code: &[u8], end: usize) -> (usize, Option<(usize, usize)>) {
    let mut i = end;
    while code.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    if code.get(i) == Some(&b'(') {
        let close = matching_paren(code, i).unwrap_or(code.len());
        (close + 1, Some((i + 1, close)))
    } else {
        (end, None)
    }
}

/// The offset after every decorator from `from` on (the property's start).
fn skip_decorators(code: &[u8], from: usize) -> usize {
    let mut i = from;
    loop {
        while code.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        if code.get(i) != Some(&b'@') {
            return i;
        }
        i += 1;
        while code.get(i).is_some_and(|&b| is_ident_byte(b) || b == b'.') {
            i += 1;
        }
        i = decorator_end(code, i).0;
    }
}

/// The properties of a class body `from..to`, with the decorators this reader knows.
fn properties<'t>(src: &'t Source<'_>, p: &Patterns, from: usize, to: usize) -> Vec<Property<'t>> {
    let code = src.lexed.code.as_str();
    let text = src.lexed.no_comments.as_str();
    let bytes = code.as_bytes();
    let mut by_start: BTreeMap<usize, Vec<Decorator<'t>>> = BTreeMap::new();
    for m in p.decorator.find_iter(code.get(from..to).unwrap_or("")) {
        let at = from + m.start();
        let name = text.get(at + 1..from + m.end()).unwrap_or("");
        let (end, args) = decorator_end(bytes, from + m.end());
        let args = args.and_then(|(a, b)| text.get(a..b)).unwrap_or("");
        by_start
            .entry(skip_decorators(bytes, end))
            .or_default()
            .push(Decorator { name, args });
    }
    let mut out = Vec::new();
    for (start, decorators) in by_start {
        let Some(c) = p.property.captures(code.get(start..to).unwrap_or("")) else {
            continue;
        };
        let (Some(name), Some(ty)) = (c.get(1), c.get(3)) else {
            continue;
        };
        out.push(Property {
            decorators,
            name: text
                .get(start + name.start()..start + name.end())
                .unwrap_or(""),
            optional: c.get(2).is_some_and(|m| m.as_str() == "?"),
            ty: text
                .get(start + ty.start()..start + ty.end())
                .unwrap_or("")
                .trim()
                .to_owned(),
            at: start + name.start(),
        });
    }
    out
}

/// The first string literal of a decorator's arguments, when it is the first argument.
fn first_string(args: &str) -> Option<&str> {
    let t = args.trim_start();
    let q = t.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
    t.get(1..)?.split(q).next()
}

/// The entity class a relation names: `() => Customer`, `"Customer"`, or the property's type.
fn relation_target(p: &Patterns, args: &str, ty: &str) -> String {
    if let Some(t) = p.arrow.captures(args).and_then(|c| c.get(1)) {
        return t.as_str().to_owned();
    }
    if let Some(t) = first_string(args) {
        return t.to_owned();
    }
    let t = ty.trim_end_matches("[]");
    let t = t
        .strip_prefix("Promise<")
        .and_then(|r| r.strip_suffix('>'))
        .unwrap_or(t);
    let t = t
        .strip_prefix("Relation<")
        .and_then(|r| r.strip_suffix('>'))
        .unwrap_or(t);
    t.split(['|', ' ']).next().unwrap_or(t).trim().to_owned()
}

/// The entities of the JavaScript and TypeScript files of `sources`.
pub(crate) fn detect(sources: &[Source<'_>], roots: &[&str]) -> Vec<EntityFact> {
    let Some(p) = patterns() else {
        return Vec::new();
    };
    let mut drafts = Vec::new();
    for src in sources.iter().filter(|s| s.lang == Lang::Js) {
        let code = src.lexed.code.as_str();
        let text = src.lexed.no_comments.as_str();
        let bytes = code.as_bytes();
        for m in p.entity.find_iter(code) {
            let (end, args) = decorator_end(bytes, m.end());
            let args = args.and_then(|(a, b)| text.get(a..b)).unwrap_or("");
            let Some(class) = p
                .class
                .captures(code.get(end..).unwrap_or(""))
                .and_then(|c| c.get(1))
            else {
                continue;
            };
            let class_name = class.as_str();
            let Some(open) = code
                .get(end + class.end()..)
                .and_then(|r| r.find('{'))
                .map(|o| end + class.end() + o)
            else {
                continue;
            };
            let close = matching_brace(bytes, open).unwrap_or(code.len());
            let table = first_string(args).map(str::to_owned).or_else(|| {
                p.name_option
                    .captures(args)
                    .and_then(|c| c.get(1))
                    .map(|m| m.as_str().to_owned())
            });
            let (fields, links) = columns(src, p, open + 1, close);
            let name = table.clone().unwrap_or_else(|| class_name.to_owned());
            let matched = match &table {
                Some(t) => format!("class {class_name} (table {t})"),
                None => format!("class {class_name}"),
            };
            drafts.push(Draft {
                key: class_name.to_owned(),
                dir: dir_of(src.path).to_owned(),
                fact: EntityFact {
                    schema_root: schema_root(src.path, roots),
                    source: EntitySource::TypeOrm,
                    name: Arc::from(name.as_str()),
                    provider: None,
                    fields,
                    evidence: evidence(
                        src.path,
                        Some(src.lines.span(m.start(), close + 1)),
                        &matched,
                        "typeorm.entity",
                        Confidence::Heuristic,
                    ),
                },
                links,
            });
        }
    }
    finish(drafts)
}

/// A relation that owns a column.
struct Relation {
    column: String,
    target: String,
    unique: bool,
    nullable: bool,
    matched: String,
    at: usize,
}

/// The columns and references of a class body.
fn columns(src: &Source<'_>, p: &Patterns, from: usize, to: usize) -> (Vec<FieldFact>, Vec<Link>) {
    let mut fields: Vec<FieldFact> = Vec::new();
    let mut links: Vec<Link> = Vec::new();
    // Relations, added after the columns so an explicit foreign key column takes the reference.
    let mut relations: Vec<Relation> = Vec::new();
    for prop in properties(src, p, from, to) {
        let has = |n: &str| prop.decorators.iter().any(|d| d.name == n);
        let main = prop
            .decorators
            .iter()
            .find(|d| !matches!(d.name, "JoinColumn" | "JoinTable"));
        let Some(main) = main else { continue };
        let line = Some(src.lines.at(prop.at));
        match main.name {
            "ManyToOne" | "OneToOne" | "ManyToMany" => {
                let owning = match main.name {
                    "ManyToOne" => true,
                    "OneToOne" => has("JoinColumn"),
                    _ => has("JoinTable"),
                };
                if !owning {
                    continue;
                }
                let target = relation_target(p, main.args, &prop.ty);
                let column = if main.name == "ManyToMany" {
                    prop.name.to_owned()
                } else {
                    prop.decorators
                        .iter()
                        .filter(|d| d.name == "JoinColumn")
                        .find_map(|d| p.name_option.captures(d.args).and_then(|c| c.get(1)))
                        .map_or_else(|| format!("{}Id", prop.name), |m| m.as_str().to_owned())
                };
                let nullable = main.name == "ManyToMany"
                    || !main
                        .args
                        .split_whitespace()
                        .collect::<String>()
                        .contains("nullable:false");
                relations.push(Relation {
                    column,
                    target,
                    unique: main.name == "OneToOne",
                    nullable,
                    matched: format!("@{} {}: {}", main.name, prop.name, prop.ty),
                    at: prop.at,
                });
            }
            "OneToMany" => {}
            _ => {
                let options = main.args;
                let ty = first_string(options)
                    .filter(|_| !matches!(main.name, "PrimaryGeneratedColumn"))
                    .map(str::to_owned)
                    .or_else(|| {
                        p.type_option
                            .captures(options)
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_owned())
                    })
                    .unwrap_or_else(|| prop.ty.clone());
                let squashed: String = options.split_whitespace().collect();
                let column = p
                    .name_option
                    .captures(options)
                    .and_then(|c| c.get(1))
                    .map_or_else(|| prop.name.to_owned(), |m| m.as_str().to_owned());
                let primary = matches!(main.name, "PrimaryGeneratedColumn" | "PrimaryColumn")
                    || squashed.contains("primary:true");
                fields.push(FieldFact {
                    name: Arc::from(column.as_str()),
                    ty: Arc::from(ty.as_str()),
                    primary,
                    unique: squashed.contains("unique:true"),
                    nullable: !primary && (prop.optional || squashed.contains("nullable:true")),
                    references: None,
                    evidence: evidence(
                        src.path,
                        line,
                        &format!("@{} {}: {}", main.name, prop.name, prop.ty),
                        "typeorm.column",
                        Confidence::Heuristic,
                    ),
                });
            }
        }
    }
    for r in relations {
        let index = if let Some(i) = fields.iter().position(|f| f.name.as_ref() == r.column) {
            i
        } else {
            fields.push(FieldFact {
                name: Arc::from(r.column.as_str()),
                ty: Arc::from(r.target.as_str()),
                primary: false,
                unique: r.unique,
                nullable: r.nullable,
                references: None,
                evidence: evidence(
                    src.path,
                    Some(src.lines.at(r.at)),
                    &r.matched,
                    "typeorm.column",
                    Confidence::Heuristic,
                ),
            });
            fields.len() - 1
        };
        links.push(Link {
            field: index,
            target: Target::Class(r.target),
            target_field: None,
        });
    }
    // Source order (a relation's column was added after the class's own columns).
    let mut order: Vec<usize> = (0..fields.len()).collect();
    order.sort_by_key(|&i| {
        fields
            .get(i)
            .and_then(|f| f.evidence.lines)
            .map(|l| l.start)
    });
    for link in &mut links {
        link.field = order
            .iter()
            .position(|&i| i == link.field)
            .unwrap_or(link.field);
    }
    let mut slots: Vec<Option<FieldFact>> = fields.into_iter().map(Some).collect();
    let fields = order
        .into_iter()
        .filter_map(|i| slots.get_mut(i).and_then(Option::take))
        .collect();
    (fields, links)
}
