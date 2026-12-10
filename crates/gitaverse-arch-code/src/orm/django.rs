//! Django models: `class X(models.Model)` with field assignments, the targets of `ForeignKey`,
//! `OneToOneField` and `ManyToManyField`, and `Meta.db_table`. A model without a primary key
//! field has Django's implicit `id`. Abstract models (`Meta.abstract = True`) are no tables; a
//! model whose base is one (in the same package) is a model, and has the base's fields first.
//!
//! A foreign key is the column Django makes for it (`customer` gives `customer_id`, or its
//! `db_column`); a many-to-many field keeps its own name and has no column of its own.

use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{
    Confidence, EntityFact, EntitySource, Evidence, FieldFact, LineSpan, guard_matched,
};
use regex::Regex;

use super::{
    Draft, Link, PyClass, Target, finish, kwarg, py_classes, py_statements, schema_root,
    split_args, unquote,
};
use crate::entrypoints::matching_paren;
use crate::externals::imports;
use crate::lex::Lang;
use crate::source::Source;
use crate::text::{dir_of, evidence};

/// The detector's name.
pub(crate) const DETECTOR: &str = "django";

struct Patterns {
    field: Regex,
    db_table: Regex,
    is_abstract: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            field: Regex::new(
                r"^([A-Za-z_][A-Za-z0-9_]*)[ \t]*=[ \t]*(?:[A-Za-z_][A-Za-z0-9_]*\.)*([A-Z][A-Za-z0-9_]*(?:Field|Key))[ \t]*\(",
            )
            .ok()?,
            db_table: Regex::new(r#"(?m)^[ \t]*db_table[ \t]*=[ \t]*['"]([^'"\n]+)['"]"#).ok()?,
            is_abstract: Regex::new(r"(?m)^[ \t]*abstract[ \t]*=[ \t]*True\b").ok()?,
        })
    })
    .as_ref()
}

/// The names of a class's bases (`models.Model` stays whole).
fn bases(text: &str) -> Vec<&str> {
    text.split(',')
        .map(str::trim)
        .filter(|b| !b.is_empty() && !b.contains('='))
        .collect()
}

/// A class of a file that imports Django, read.
struct Read {
    root: Arc<str>,
    name: String,
    bases: Vec<String>,
    abstract_model: bool,
    draft: Draft,
}

/// The models of the Python files of `sources` that import Django.
pub(crate) fn detect(sources: &[Source<'_>], roots: &[&str]) -> Vec<EntityFact> {
    let Some(p) = patterns() else {
        return Vec::new();
    };
    let mut read: Vec<Read> = Vec::new();
    for src in sources.iter().filter(|s| s.lang == Lang::Python) {
        if !imports(src)
            .iter()
            .any(|i| i.package == "django" || i.package.starts_with("django."))
        {
            continue;
        }
        let code = src.lexed.code.as_str();
        let classes = py_classes(code);
        for class in &classes {
            if class.name == "Meta" {
                continue;
            }
            let (draft, abstract_model) = model(src, p, class, &classes, roots);
            read.push(Read {
                root: draft.fact.schema_root.clone(),
                name: class.name.to_owned(),
                bases: bases(class.bases).into_iter().map(str::to_owned).collect(),
                abstract_model,
                draft,
            });
        }
    }
    // Which classes are models: `models.Model` among the bases, or a model of the same package.
    let mut is_model: Vec<bool> = read
        .iter()
        .map(|r| r.bases.iter().any(|b| b == "models.Model" || b == "Model"))
        .collect();
    for _ in 0..read.len() {
        let mut changed = false;
        for (i, r) in read.iter().enumerate() {
            if is_model.get(i).copied().unwrap_or(true) {
                continue;
            }
            let inherits = r.bases.iter().any(|b| {
                read.iter().enumerate().any(|(j, o)| {
                    o.root == r.root
                        && o.name == b.rsplit('.').next().unwrap_or(b)
                        && is_model.get(j).copied().unwrap_or(false)
                })
            });
            if inherits && let Some(m) = is_model.get_mut(i) {
                *m = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut drafts = Vec::new();
    for (i, r) in read.iter().enumerate() {
        if r.abstract_model || !is_model.get(i).copied().unwrap_or(false) {
            continue;
        }
        let mut draft = r.draft.clone();
        // The fields of the abstract bases come first, nearest base last.
        let mut inherited: Vec<(Vec<FieldFact>, Vec<Link>)> = Vec::new();
        let mut queue: Vec<&str> = r.bases.iter().map(String::as_str).collect();
        let mut seen: Vec<&str> = Vec::new();
        while let Some(b) = queue.pop() {
            let b = b.rsplit('.').next().unwrap_or(b);
            if seen.contains(&b) {
                continue;
            }
            seen.push(b);
            if let Some(base) = read
                .iter()
                .find(|o| o.root == r.root && o.name == b && o.abstract_model)
            {
                inherited.push((base.draft.fact.fields.clone(), base.draft.links.clone()));
                queue.extend(base.bases.iter().map(String::as_str));
            }
        }
        for (fields, links) in inherited {
            let shift = fields.len();
            for l in &mut draft.links {
                l.field += shift;
            }
            draft.links.extend(links);
            let mut all = fields;
            all.append(&mut draft.fact.fields);
            draft.fact.fields = all;
        }
        add_implicit_id(&mut draft, &r.draft.fact.evidence);
        drafts.push(draft);
    }
    finish(drafts)
}

/// Django's implicit `id`, first, when the model has no primary key.
fn add_implicit_id(draft: &mut Draft, class: &Evidence) {
    if draft.fact.fields.iter().any(|f| f.primary) {
        return;
    }
    let mut ev = class.clone();
    ev.lines = ev.lines.map(|l| LineSpan {
        start: l.start,
        lines: 1,
    });
    ev.matched = guard_matched("id = AutoField (implicit)");
    ev.detector = Arc::from("django.field");
    draft.fact.fields.insert(
        0,
        FieldFact {
            name: Arc::from("id"),
            ty: Arc::from("AutoField"),
            primary: true,
            unique: false,
            nullable: false,
            references: None,
            evidence: ev,
        },
    );
    for l in &mut draft.links {
        l.field += 1;
    }
}

/// The `Meta` class nested in `class`, if any.
fn meta<'c>(class: &PyClass<'_>, classes: &'c [PyClass<'c>]) -> Option<&'c PyClass<'c>> {
    classes
        .iter()
        .find(|m| m.name == "Meta" && m.start > class.body.0 && m.start < class.body.1)
}

/// A class as a model draft (its own fields), and whether it is abstract.
fn model(
    src: &Source<'_>,
    p: &Patterns,
    class: &PyClass<'_>,
    classes: &[PyClass<'_>],
    roots: &[&str],
) -> (Draft, bool) {
    let code = src.lexed.code.as_str();
    let text = src.lexed.no_comments.as_str();
    let meta = meta(class, classes);
    let meta_text = meta
        .and_then(|m| text.get(m.body.0..m.body.1))
        .unwrap_or("");
    let abstract_model = meta.is_some_and(|m| {
        p.is_abstract
            .is_match(code.get(m.body.0..m.body.1).unwrap_or(""))
    });
    let table = p
        .db_table
        .captures(meta_text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_owned());
    let mut fields: Vec<FieldFact> = Vec::new();
    let mut links = Vec::new();
    for (at, line) in py_statements(code, class) {
        let Some(c) = p.field.captures(line) else {
            continue;
        };
        let (Some(name), Some(kind), Some(all)) = (c.get(1), c.get(2), c.get(0)) else {
            continue;
        };
        let open = at + all.end() - 1;
        let close = matching_paren(code.as_bytes(), open).unwrap_or(code.len());
        let args = split_args(code, text, open + 1, close);
        let flag = |key: &str| {
            args.iter()
                .any(|(_, _, t)| kwarg(t).is_some_and(|(k, v)| k == key && v == "True"))
        };
        let value = |key: &str| {
            args.iter()
                .find_map(|(_, _, t)| kwarg(t).filter(|(k, _)| *k == key).map(|(_, v)| v))
        };
        let kind = kind.as_str();
        let relation = matches!(kind, "ForeignKey" | "OneToOneField" | "ManyToManyField");
        let target = if relation {
            args.first()
                .map(|(_, _, t)| *t)
                .filter(|t| kwarg(t).is_none())
                .or_else(|| value("to"))
                .and_then(|t| match unquote(t) {
                    // `"app_label.Model"` names a model of another app.
                    Some(q) => Some(q.rsplit('.').next().unwrap_or(q)),
                    // A bare class; an attribute (`settings.AUTH_USER_MODEL`) names no model.
                    None => t
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        .then_some(t),
                })
                .map(|t| if t == "self" { class.name } else { t })
        } else {
            None
        };
        let column = match kind {
            "ForeignKey" | "OneToOneField" => value("db_column")
                .and_then(unquote)
                .map_or_else(|| format!("{}_id", name.as_str()), str::to_owned),
            _ => value("db_column")
                .and_then(unquote)
                .map_or_else(|| name.as_str().to_owned(), str::to_owned),
        };
        let mut matched = format!("{} = {kind}", name.as_str());
        if let Some(t) = target {
            matched = format!("{matched}({t})");
        }
        if let Some(t) = target {
            links.push(Link {
                field: fields.len(),
                target: Target::Class(t.to_owned()),
                target_field: value("to_field").and_then(unquote).map(str::to_owned),
            });
        }
        fields.push(FieldFact {
            name: Arc::from(column.as_str()),
            ty: Arc::from(kind),
            primary: flag("primary_key"),
            unique: flag("unique") || kind == "OneToOneField",
            nullable: flag("null") || kind == "ManyToManyField",
            references: None,
            evidence: evidence(
                src.path,
                Some(src.lines.at(at)),
                &matched,
                "django.field",
                Confidence::Heuristic,
            ),
        });
    }
    let name = table.clone().unwrap_or_else(|| class.name.to_owned());
    let matched = match &table {
        Some(t) => format!("class {} (table {t})", class.name),
        None => format!("class {}", class.name),
    };
    let draft = Draft {
        key: class.name.to_owned(),
        dir: dir_of(src.path).to_owned(),
        fact: EntityFact {
            schema_root: schema_root(src.path, roots),
            source: EntitySource::Django,
            name: Arc::from(name.as_str()),
            provider: None,
            fields,
            evidence: evidence(
                src.path,
                Some(src.lines.span(class.start, class.body.1)),
                &matched,
                "django.model",
                Confidence::Heuristic,
            ),
        },
        links,
    };
    (draft, abstract_model)
}
