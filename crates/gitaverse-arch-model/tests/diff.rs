//! What changed between two models.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and helpers outside #[test] functions"
)]

mod support;

use gitaverse_arch_model::{
    ArchModel, ElementId, ElementKind, ModelDiff, RelationKind, Status, canonicalize, diff,
    same_architecture, validate, with_removed,
};

use support::{api, container, db, exact, mirrored, redis, relation, s, sendgrid, shop, worker};

fn statuses(d: &ModelDiff) -> Vec<(String, Status)> {
    d.changes
        .iter()
        .filter(|(_, c)| c.status != Status::Unchanged)
        .map(|(id, c)| (id.to_string(), c.status))
        .collect()
}

#[test]
fn a_model_compared_with_itself_is_all_unchanged() {
    let model = shop();
    let d = diff(&model, &model);
    assert!(d.is_unchanged());
    assert!(d.changes.values().all(|c| c.status == Status::Unchanged));
    assert_eq!(d.counts.new + d.counts.changed + d.counts.removed, 0);
    let elements = 1
        + model.actors.len()
        + model.externals.len()
        + model.containers.len()
        + model.components.len()
        + model.entities.len()
        + model.relations.len()
        + model.environments.len()
        + model.pipelines.len()
        + model.pipelines.iter().map(|p| p.jobs.len()).sum::<usize>()
        + model.flows.len()
        + model.config.len();
    assert_eq!(d.changes.len(), elements);
    assert_eq!(d.counts.unchanged as usize, elements);
}

/// The shop's previous version: no worker (and so no email service), Postgres 15, and a mailer.
fn before() -> ArchModel {
    let mut model = shop();
    model.containers.retain(|c| c.id != worker());
    model.externals.retain(|e| e.id != sendgrid());
    model
        .relations
        .retain(|r| r.from != worker() && r.to != sendgrid());
    for c in &mut model.components {
        c.containers.retain(|x| *x != worker());
    }
    for c in &mut model.containers {
        if c.id == db() {
            c.image = Some(s("postgres:15"));
        }
    }
    let mailer = container(
        "services/mailer",
        "mailer",
        gitaverse_arch_model::ContainerKind::Worker,
    );
    model.relations.push(relation(
        &api(),
        &mailer.id,
        RelationKind::Calls,
        "send mail",
    ));
    model.containers.push(mailer);
    canonicalize(&mut model);
    validate(&model).unwrap();
    model
}

#[test]
fn new_changed_and_removed_parts_are_reported() {
    let base = before();
    let head = shop();
    let d = diff(&base, &head);
    let mailer = ElementId::container("services/mailer", "mailer");
    assert_eq!(d.status_of(&worker()), Some(Status::New));
    assert_eq!(d.status_of(&sendgrid()), Some(Status::New));
    assert_eq!(d.status_of(&mailer), Some(Status::Removed));
    assert_eq!(d.status_of(&db()), Some(Status::Changed));
    assert_eq!(d.status_of(&redis()), Some(Status::Unchanged));
    let image = &d.changes[&db()].attrs;
    assert_eq!(image.len(), 1);
    assert_eq!(&*image[0].key, "image");
    assert_eq!(image[0].before.as_deref(), Some("postgres:15"));
    assert_eq!(image[0].after.as_deref(), Some("postgres:16"));
    assert_eq!(d.changes[&mailer].kind, ElementKind::Container);
    assert_eq!(&*d.changes[&mailer].name, "mailer");
    // The shared package is now part of the worker too.
    assert_eq!(
        d.status_of(&ElementId::component_package("packages/shared")),
        Some(Status::Unchanged),
        "a component's containers are not a semantic attribute"
    );
    assert_eq!(d.counts.removed, 2, "{:?}", statuses(&d));
    assert!(!same_architecture(&base, &head));
}

#[test]
fn a_diff_mirrors_the_diff_the_other_way() {
    let base = before();
    let head = shop();
    assert_eq!(diff(&head, &base), mirrored(&diff(&base, &head)));
}

#[test]
fn evidence_coverage_confidence_and_detectors_alone_change_nothing() {
    let base = shop();
    let changes: [fn(&mut ArchModel); 5] = [
        |m| {
            for c in &mut m.containers {
                for e in &mut c.evidence {
                    if let Some(l) = &mut e.lines {
                        l.start += 10;
                    }
                }
            }
        },
        |m| {
            m.coverage.files_listed += 5;
            m.coverage.files_read += 1;
            m.coverage.bytes_read += 99;
            m.coverage.detectors.push(s("zz"));
        },
        |m| {
            for r in &mut m.relations {
                r.confidence = gitaverse_arch_model::Confidence::Guess;
            }
        },
        |m| m.detectors += 1,
        |m| {
            m.containers[0]
                .evidence
                .push(exact("elsewhere/new.ts", 1, "import x"));
            m.notes.clear();
        },
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut head = shop();
        change(&mut head);
        canonicalize(&mut head);
        let d = diff(&base, &head);
        assert!(d.is_unchanged(), "change {i}: {:?}", statuses(&d));
        assert!(same_architecture(&base, &head), "change {i}");
    }
}

#[test]
fn a_directory_rename_pairs_by_secondary_key_and_reports_where_it_came_from() {
    let base = shop();
    let mut head = shop();
    let old = worker();
    let new = ElementId::container("apps/worker", "worker");
    for c in &mut head.containers {
        if c.id == old {
            c.id = new.clone();
            c.root = Some(s("apps/worker"));
        }
    }
    for r in &mut head.relations {
        if r.from == old {
            r.from = new.clone();
            r.id = ElementId::relation(&new, &r.to, r.kind, None);
        }
    }
    for c in &mut head.components {
        for x in &mut c.containers {
            if *x == old {
                *x = new.clone();
            }
        }
    }
    canonicalize(&mut head);
    validate(&head).unwrap();
    let d = diff(&base, &head);
    let change = &d.changes[&new];
    assert_eq!(change.status, Status::Changed);
    assert_eq!(change.moved_from.as_ref(), Some(&old));
    assert_eq!(change.attrs.len(), 0);
    assert!(!d.changes.contains_key(&old), "not removed");
    // Its relations follow it.
    let sends = ElementId::relation(&new, &sendgrid(), RelationKind::Sends, None);
    assert_eq!(d.changes[&sends].status, Status::Changed);
    assert_eq!(
        d.changes[&sends].moved_from,
        Some(ElementId::relation(
            &old,
            &sendgrid(),
            RelationKind::Sends,
            None
        ))
    );
    assert_eq!(d.counts.new, 0);
    assert_eq!(d.counts.removed, 0);
    assert_eq!(diff(&head, &base), mirrored(&d));
}

#[test]
fn two_candidates_are_not_paired() {
    let mut base = shop();
    let a = container(
        "services/a",
        "twin",
        gitaverse_arch_model::ContainerKind::Api,
    );
    let b = container(
        "services/b",
        "twin",
        gitaverse_arch_model::ContainerKind::Api,
    );
    base.containers.push(a.clone());
    base.containers.push(b.clone());
    canonicalize(&mut base);
    let mut head = shop();
    head.containers.push(container(
        "apps/x",
        "twin",
        gitaverse_arch_model::ContainerKind::Api,
    ));
    canonicalize(&mut head);
    let d = diff(&base, &head);
    assert_eq!(d.status_of(&a.id), Some(Status::Removed));
    assert_eq!(d.status_of(&b.id), Some(Status::Removed));
    assert_eq!(
        d.status_of(&ElementId::container("apps/x", "twin")),
        Some(Status::New)
    );
}

#[test]
fn with_removed_holds_the_removed_parts_and_validates() {
    let base = before();
    let head = shop();
    let d = diff(&base, &head);
    let merged = with_removed(&base, &head, &d);
    validate(&merged).unwrap();
    let mailer = ElementId::container("services/mailer", "mailer");
    assert!(merged.containers.iter().any(|c| c.id == mailer));
    assert!(merged.relations.iter().any(|r| r.to == mailer));
    // Every element of the diff is in the merged model.
    let merged_ids = diff(&merged, &merged);
    for id in d.changes.keys() {
        assert!(merged_ids.changes.contains_key(id), "{id}");
    }
    // A removed relation from an element that moved points at the element's new id.
    let mut moved_head = shop();
    moved_head.containers.retain(|c| c.id != api());
    let mut api_moved = base
        .containers
        .iter()
        .find(|c| c.id == api())
        .unwrap()
        .clone();
    let new_api = ElementId::container("apps/api", "api");
    api_moved.id = new_api.clone();
    api_moved.root = Some(s("apps/api"));
    moved_head.containers.push(api_moved);
    moved_head
        .relations
        .retain(|r| r.from != api() && r.to != api());
    for c in &mut moved_head.components {
        for x in &mut c.containers {
            if *x == api() {
                *x = new_api.clone();
            }
        }
    }
    for e in &mut moved_head.environments {
        for dep in &mut e.deployments {
            if dep.element == api() {
                dep.element = new_api.clone();
            }
        }
    }
    for k in &mut moved_head.config {
        for x in &mut k.used_by {
            if *x == api() {
                *x = new_api.clone();
            }
        }
    }
    moved_head.flows.clear();
    canonicalize(&mut moved_head);
    validate(&moved_head).unwrap();
    let d = diff(&base, &moved_head);
    assert_eq!(d.changes[&new_api].moved_from, Some(api()));
    let merged = with_removed(&base, &moved_head, &d);
    validate(&merged).unwrap();
    assert!(
        merged
            .relations
            .iter()
            .any(|r| r.from == new_api && r.to == mailer)
    );
    assert!(!merged.containers.iter().any(|c| c.id == api()));
}
