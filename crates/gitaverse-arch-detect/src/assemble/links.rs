//! Rule 3, external systems; entry points; rule 8, data; rule 4, configuration names.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_arch_model::{
    Confidence, ConfigKey, ElementId, Entity, EntityFact, EntitySource, Entrypoint, EntrypointKind,
    Evidence, External, ExternalCategory, Facts, Field, FieldRef, LineSpan, NoteKind, RelationKind,
    UseVia,
};

use super::places::contains;
use super::{Builder, NOTE_MANAGED, NOTE_ONLY_CONFIG, note, plural};

/// Adds the external system `ext:<product>`, or merges `evidence` into it.
pub(crate) fn external(
    b: &mut Builder,
    product: &str,
    name: &str,
    category: ExternalCategory,
    evidence: &Evidence,
) -> ElementId {
    let id = ElementId::external_product(product);
    add_external(b, &id, name, category, Some(product), evidence);
    id
}

fn add_external(
    b: &mut Builder,
    id: &ElementId,
    name: &str,
    category: ExternalCategory,
    product: Option<&str>,
    evidence: &Evidence,
) {
    let e = b.externals.entry(id.clone()).or_insert_with(|| External {
        id: id.clone(),
        name: Arc::from(name),
        category,
        product: product.map(Arc::from),
        evidence: Vec::new(),
        confidence: Confidence::Guess,
        note: None,
    });
    e.evidence.push(evidence.clone());
}

/// Rule 3: a use of a product a container runs links to that container; any other use makes or
/// joins its external system. The link starts at the container (else the component) the file
/// belongs to; a system that nothing is found to use gets a note instead.
///
/// A program does what the packages it is built from do: when the file belongs to the root of a
/// component, every container of that component (a program whose package depends on it,
/// directly or through other packages) that is not already a source of the use, and is not its
/// target, gets the same link, with the same kind, label and evidence. That evidence counts as
/// `Heuristic` at best for the container (see `Builder::lifted`), so the link is drawn as
/// inferred unless the container's own files prove it. The component keeps its own link.
///
/// An external system that infrastructure code declares (a use via `Infrastructure`: a managed
/// database, bucket or queue) gets the note [`NOTE_MANAGED`]; a product the repository also
/// runs as a container is that container, which gets no note.
pub(crate) fn uses(b: &mut Builder, facts: &Facts) {
    // The data store containers, by product (the first in id order).
    let mut stores: BTreeMap<Arc<str>, ElementId> = BTreeMap::new();
    for c in b.containers.values() {
        if let Some(p) = &c.product {
            stores.entry(Arc::clone(p)).or_insert_with(|| c.id.clone());
        }
    }
    let mut only_config: BTreeMap<ElementId, bool> = BTreeMap::new();
    let mut managed: BTreeSet<ElementId> = BTreeSet::new();
    let mut unplaced: BTreeMap<ElementId, BTreeSet<Arc<str>>> = BTreeMap::new();
    for u in &facts.uses {
        let target = if let Some(p) = &u.product {
            match stores.get(p) {
                Some(id) => id.clone(),
                None => external(b, p, &u.name, u.category, &u.evidence),
            }
        } else if let Some(host) = &u.host {
            let id = ElementId::external_host(host);
            add_external(b, &id, host, u.category, None, &u.evidence);
            id
        } else {
            continue;
        };
        let config = only_config.entry(target.clone()).or_insert(true);
        *config &= u.via == UseVia::EnvName;
        if u.via == UseVia::Infrastructure {
            managed.insert(target.clone());
        }
        let owners = b.places.owners_of(&u.evidence.path);
        if owners.is_empty() {
            unplaced
                .entry(target)
                .or_default()
                .insert(Arc::clone(&u.evidence.path));
            continue;
        }
        let built_from = programs_built_from(b, &u.evidence.path);
        for from in &owners {
            if *from != target {
                b.relate(
                    from,
                    &target,
                    u.relation,
                    None,
                    &u.label,
                    None,
                    u.evidence.clone(),
                );
            }
        }
        for from in built_from
            .iter()
            .filter(|c| **c != target && !owners.contains(c))
        {
            let id = b.relate(
                from,
                &target,
                u.relation,
                None,
                &u.label,
                None,
                u.evidence.clone(),
            );
            b.lifted.entry(id).or_default().insert(u.evidence.clone());
        }
    }
    for (id, only) in only_config {
        if only && let Some(e) = b.externals.get_mut(&id) {
            e.note = Some(Arc::from(NOTE_ONLY_CONFIG));
            b.fixed_confidence.insert(id, Confidence::Guess);
        }
    }
    for id in managed {
        if let Some(e) = b.externals.get_mut(&id) {
            e.note = Some(Arc::from(NOTE_MANAGED));
        }
    }
    let linked: BTreeSet<&ElementId> = b.relations.values().map(|r| &r.to).collect();
    let mut notes = Vec::new();
    for (id, files) in &unplaced {
        if linked.contains(id) {
            continue;
        }
        let name = b
            .externals
            .get(id)
            .map(|e| Arc::clone(&e.name))
            .or_else(|| b.containers.get(id).map(|c| Arc::clone(&c.name)))
            .unwrap_or_else(|| Arc::from(id.as_str()));
        let list: Vec<&str> = files.iter().map(AsRef::as_ref).collect();
        notes.push(note(
            NoteKind::Ambiguity,
            format!(
                "Which part uses {name} is not clear: only {} {} it.",
                list.join(", "),
                if list.len() == 1 { "names" } else { "name" }
            ),
            vec![id.clone()],
            Vec::new(),
        ));
    }
    b.notes.extend(notes);
}

/// The containers of the component whose root is the one `path` belongs to
/// ([`super::places::Places::owner_root`]): the programs built from that package. Empty when that
/// root is no component's.
fn programs_built_from(b: &Builder, path: &str) -> Vec<ElementId> {
    b.places
        .owner_root(path)
        .and_then(|root| b.places.components.get(root))
        .and_then(|id| b.components.get(id))
        .map(|c| c.containers.clone())
        .unwrap_or_default()
}

/// Entry points belong to the container of their file; a webhook of a known system is a link
/// from that system.
pub(crate) fn entrypoints(b: &mut Builder, facts: &Facts) {
    let mut outside: Vec<Evidence> = Vec::new();
    for e in &facts.entrypoints {
        let owners = b.places.containers_of(&e.evidence.path);
        if owners.is_empty() {
            outside.push(e.evidence.clone());
            continue;
        }
        for id in &owners {
            if let Some(c) = b.containers.get_mut(id) {
                c.entrypoints.push(Entrypoint {
                    kind: e.kind,
                    method: e.method.clone(),
                    path: Arc::clone(&e.path),
                    evidence: e.evidence.clone(),
                });
            }
        }
        if e.kind == EntrypointKind::Webhook
            && let Some(vendor) = &e.vendor
        {
            let from = ElementId::external_product(vendor);
            if b.externals.contains_key(&from) {
                let label = match &e.method {
                    Some(m) => format!("webhook {m} {}", e.path),
                    None => format!("webhook {}", e.path),
                };
                for to in &owners {
                    b.relate(
                        &from,
                        to,
                        RelationKind::Webhook,
                        None,
                        &label,
                        None,
                        e.evidence.clone(),
                    );
                }
            }
        }
    }
    if !outside.is_empty() {
        b.notes.push(note(
            NoteKind::Ambiguity,
            format!(
                "{} outside every deployable: which program serves {} is not clear.",
                plural(outside.len(), "entry point lies", "entry points lie"),
                if outside.len() == 1 { "it" } else { "them" }
            ),
            Vec::new(),
            outside,
        ));
    }
}

/// Whether a schema fact comes from an ORM's source (`TypeORM`, Django, `SQLAlchemy`, Diesel,
/// `SeaORM`): neither a SQL migration nor a Prisma schema.
fn is_orm(source: EntitySource) -> bool {
    !matches!(source, EntitySource::Sql | EntitySource::Prisma)
}

/// The entity each fact of `facts` belongs to, in their order: its own (`ent:<schema_root>#
/// <name>`), except for a SQL migration of an ORM entity, which belongs to that entity.
///
/// A SQL fact is the migration of an ORM entity when their names are equal ignoring case, the
/// root that owns the migration (`Places::owner_root` of its evidence path, the repository's
/// root when none does) is the ORM entity's schema root or an ancestor of it, and exactly one
/// ORM entity fits. A SQL fact that already shares its id with a fact of another source is
/// that entity already, and joins nothing else.
fn entity_ids(b: &Builder, facts: &Facts) -> Vec<ElementId> {
    let own: Vec<ElementId> = facts
        .entities
        .iter()
        .map(|e| ElementId::entity(&e.schema_root, &e.name))
        .collect();
    let mut not_sql: BTreeSet<&ElementId> = BTreeSet::new();
    // The ORM entities by their name in lower case: `(schema root, id)`.
    let mut orm: BTreeMap<String, BTreeSet<(&str, &ElementId)>> = BTreeMap::new();
    for (e, id) in facts.entities.iter().zip(&own) {
        if e.source != EntitySource::Sql {
            not_sql.insert(id);
        }
        if is_orm(e.source) {
            orm.entry(e.name.to_lowercase())
                .or_default()
                .insert((&e.schema_root, id));
        }
    }
    facts
        .entities
        .iter()
        .zip(&own)
        .map(|(e, id)| {
            if e.source != EntitySource::Sql || not_sql.contains(id) {
                return id.clone();
            }
            let owner = b.places.owner_root(&e.evidence.path).unwrap_or("");
            let fits: BTreeSet<&ElementId> = orm
                .get(&e.name.to_lowercase())
                .into_iter()
                .flatten()
                .filter(|(root, _)| contains(owner, root))
                .map(|(_, orm_id)| *orm_id)
                .collect();
            match fits.first() {
                Some(orm_id) if fits.len() == 1 => (*orm_id).clone(),
                _ => id.clone(),
            }
        })
        .collect()
}

/// Rule 8: entities, their fields and `References` links; the store of a schema's provider.
///
/// Facts with the same id are one entity, and so are an ORM entity and its SQL migration
/// ([`entity_ids`]): the id, name, source and fields of the fact that is not SQL, the evidence
/// of every fact. A migration joined to an ORM entity makes no entity of its own, and a
/// reference to its table from a table that stays SQL-only points at the joined entity.
pub(crate) fn entities(b: &mut Builder, facts: &Facts) {
    let ids = entity_ids(b, facts);
    let mut groups: BTreeMap<ElementId, Vec<&EntityFact>> = BTreeMap::new();
    // Where the own id of a joined migration leads.
    let mut follow: BTreeMap<ElementId, ElementId> = BTreeMap::new();
    for (e, id) in facts.entities.iter().zip(ids) {
        let own = ElementId::entity(&e.schema_root, &e.name);
        if own != id {
            follow.insert(own, id.clone());
        }
        groups.entry(id).or_default().push(e);
    }
    let mut refs: Vec<(ElementId, ElementId, Arc<str>, String, Evidence)> = Vec::new();
    for (id, group) in &groups {
        // The fields of an ORM or schema fact, the evidence of every fact.
        let Some(main) = group
            .iter()
            .find(|e| e.source != EntitySource::Sql)
            .or_else(|| group.first())
        else {
            continue;
        };
        let store = group
            .iter()
            .find_map(|e| e.provider.as_ref())
            .and_then(|p| {
                b.containers
                    .values()
                    .find(|c| c.product.as_deref() == Some(p.as_ref()))
                    .map(|c| c.id.clone())
                    .or_else(|| {
                        let ext = ElementId::external_product(p);
                        b.externals.contains_key(&ext).then_some(ext)
                    })
            });
        let mut fields = Vec::new();
        for f in &main.fields {
            let references = f.references.as_ref().and_then(|(entity, field)| {
                let target = ElementId::entity(&main.schema_root, entity);
                let target = follow.get(&target).cloned().unwrap_or(target);
                groups.contains_key(&target).then(|| FieldRef {
                    entity: target,
                    field: Arc::clone(field),
                })
            });
            if let Some(r) = &references {
                let from_side = if f.unique { "1" } else { "n" };
                let to_side = if f.nullable { "0" } else { "1" };
                refs.push((
                    id.clone(),
                    r.entity.clone(),
                    Arc::clone(&f.name),
                    format!("{from_side}..{to_side}"),
                    f.evidence.clone(),
                ));
            }
            fields.push(Field {
                name: Arc::clone(&f.name),
                ty: Arc::clone(&f.ty),
                primary: f.primary,
                unique: f.unique,
                nullable: f.nullable,
                references,
                evidence: Some(f.evidence.clone()),
            });
        }
        b.entities.insert(
            id.clone(),
            Entity {
                id: id.clone(),
                name: Arc::clone(&main.name),
                source: main.source,
                store,
                fields,
                evidence: group.iter().map(|e| e.evidence.clone()).collect(),
                confidence: Confidence::Exact,
            },
        );
    }
    for (from, to, field, cardinality, evidence) in refs {
        b.relate(
            &from,
            &to,
            RelationKind::References,
            Some(&field),
            &field,
            Some(&cardinality),
            evidence,
        );
    }
}

/// Rule 4: every configuration name, with the elements that declare or read it and the systems
/// it hints at. Names a variant file declares belong to that environment.
pub(crate) fn config(b: &mut Builder, facts: &Facts) {
    // The systems a name hints at: the uses found through a name, by the place of their evidence.
    let mut hints: BTreeMap<(&str, Option<LineSpan>), BTreeSet<ElementId>> = BTreeMap::new();
    for u in facts.uses.iter().filter(|u| u.via == UseVia::EnvName) {
        let target = u
            .product
            .as_deref()
            .map(|p| {
                b.containers
                    .values()
                    .find(|c| c.product.as_deref() == Some(p))
                    .map_or_else(|| ElementId::external_product(p), |c| c.id.clone())
            })
            .or_else(|| u.host.as_deref().map(ElementId::external_host));
        if let Some(t) = target {
            hints
                .entry((&u.evidence.path, u.evidence.lines))
                .or_default()
                .insert(t);
        }
    }
    let add = |b: &mut Builder, name: &Arc<str>, used_by: Vec<ElementId>, evidence: &Evidence| {
        let hinted: Vec<ElementId> = hints
            .get(&(evidence.path.as_ref(), evidence.lines))
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        for id in &used_by {
            if let Some(c) = b.containers.get_mut(id) {
                c.config.push(Arc::clone(name));
            }
        }
        let k = b
            .config
            .entry(Arc::clone(name))
            .or_insert_with(|| ConfigKey {
                name: Arc::clone(name),
                secret: is_secret(name),
                used_by: Vec::new(),
                hints: Vec::new(),
                evidence: Vec::new(),
            });
        k.used_by.extend(used_by);
        k.hints.extend(hinted);
        k.evidence.push(evidence.clone());
    };
    for e in &facts.env_names {
        let used_by = b.places.owners_of(&e.evidence.path);
        add(b, &e.name, used_by, &e.evidence);
        if let Some(variant) = &e.variant {
            let env = b.environment(variant, e.evidence.clone());
            if let Some(env) = b.environments.get_mut(&env) {
                env.config.push(Arc::clone(&e.name));
            }
        }
    }
    for s in &facts.services {
        // The container a service describes holds its evidence, or a deployment of it does.
        let mut owner: Vec<ElementId> = b
            .containers
            .values()
            .filter(|c| c.evidence.contains(&s.evidence))
            .map(|c| c.id.clone())
            .collect();
        owner.extend(
            b.deployments
                .iter()
                .filter(|(_, d)| d.evidence.contains(&s.evidence))
                .map(|((_, element), _)| element.clone()),
        );
        owner.sort();
        owner.dedup();
        for name in &s.env_names {
            add(b, name, owner.clone(), &s.evidence);
        }
        if s.variant.is_none() && s.definition.as_ref() == "compose" && !s.env_names.is_empty() {
            let local = ElementId::environment("local");
            if let Some(env) = b.environments.get_mut(&local) {
                env.config.extend(s.env_names.iter().cloned());
            }
        }
    }
    for img in &facts.images {
        let owner: Vec<ElementId> = b
            .containers
            .values()
            .filter(|c| c.evidence.contains(&img.evidence))
            .map(|c| c.id.clone())
            .collect();
        for name in &img.env_names {
            add(b, name, owner.clone(), &img.evidence);
        }
    }
}

/// A name is a secret's when it holds KEY, SECRET, TOKEN, PASSWORD, PASS or CREDENTIAL.
fn is_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    ["KEY", "SECRET", "TOKEN", "PASSWORD", "PASS", "CREDENTIAL"]
        .iter()
        .any(|w| upper.contains(w))
}
