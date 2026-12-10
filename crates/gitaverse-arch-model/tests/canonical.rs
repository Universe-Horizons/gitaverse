//! The canonical form and the rules of the model.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and helpers outside #[test] functions"
)]

mod support;

use gitaverse_arch_model::{
    ArchDocument, Confidence, ElementId, MAX_MATCHED_CHARS, REDACTED_MATCH, RelationKind,
    canonicalize, guard_matched, validate,
};
use gitaverse_kernel::ErrorCode;

use support::{api, ev, exact, relation, s, shop, stripe};

#[test]
fn the_shop_is_canonical_and_valid() {
    let model = shop();
    validate(&model).unwrap();
    let mut again = model.clone();
    canonicalize(&mut again);
    assert_eq!(again, model, "canonicalize is idempotent");
}

#[test]
fn a_hand_built_model_round_trips_to_identical_bytes() {
    let document = ArchDocument::new(shop());
    let text = document.to_json().unwrap();
    assert!(text.ends_with("}\n"));
    assert!(!text.contains('\r'));
    assert!(text.starts_with("{\n  \"schema\": \"gitaverse.architecture\",\n  \"version\": 1,\n"));
    let read = ArchDocument::from_json(&text).unwrap();
    assert_eq!(read, document);
    assert_eq!(read.to_json().unwrap(), text);
}

#[test]
fn a_dangling_reference_names_both_ids() {
    let mut model = shop();
    let gone = ElementId::external_product("gone");
    model
        .relations
        .push(relation(&api(), &gone, RelationKind::Calls, "nowhere"));
    canonicalize(&mut model);
    let error = validate(&model).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Internal);
    assert_eq!(error.message().key, "architecture.model.dangling");
    let text = format!("{:?}", error.message());
    assert!(text.contains("ext:gone"), "{text}");
    assert!(
        text.contains("rel:ctr:services/api#api->ext:gone#calls"),
        "{text}"
    );
}

#[test]
fn a_duplicate_id_is_refused() {
    let mut model = shop();
    let first = model.externals[0].clone();
    model.externals.insert(0, first);
    let error = validate(&model).unwrap_err();
    assert_eq!(error.message().key, "architecture.model.unsorted");
    // A job id that repeats across pipelines is a duplicate too.
    let mut model = shop();
    let mut copy = model.pipelines[0].clone();
    copy.id = ElementId::pipeline(".github/workflows/zz.yml");
    model.pipelines.push(copy);
    let error = validate(&model).unwrap_err();
    assert_eq!(error.message().key, "architecture.model.duplicate");
}

#[test]
fn unsorted_lists_and_ids_of_another_kind_are_refused() {
    let mut model = shop();
    model.containers.reverse();
    assert_eq!(
        validate(&model).unwrap_err().message().key,
        "architecture.model.unsorted"
    );
    let mut model = shop();
    model.externals[0].id = ElementId::environment("aaa");
    assert_eq!(
        validate(&model).unwrap_err().message().key,
        "architecture.model.wrongKind"
    );
}

#[test]
fn an_element_without_evidence_is_refused() {
    let mut model = shop();
    model.containers[0].evidence.clear();
    let error = validate(&model).unwrap_err();
    assert_eq!(error.message().key, "architecture.model.noEvidence");
    // The system and the actors need none.
    let mut model = shop();
    model.system.evidence.clear();
    for a in &mut model.actors {
        a.evidence.clear();
    }
    validate(&model).unwrap();
    // A flow is proven by its steps.
    let mut model = shop();
    for f in &mut model.flows {
        for st in &mut f.steps {
            st.evidence.clear();
        }
        for b in &mut f.branches {
            for st in &mut b.steps {
                st.evidence.clear();
            }
        }
    }
    assert_eq!(
        validate(&model).unwrap_err().message().key,
        "architecture.model.noEvidence"
    );
}

#[test]
fn a_component_layer_must_be_listed_once() {
    let mut model = shop();
    model.components[0].layer = Some(s("nowhere/"));
    assert_eq!(
        validate(&model).unwrap_err().message().key,
        "architecture.model.layer"
    );
    let mut model = shop();
    model.layers.push(s("services/"));
    assert_eq!(
        validate(&model).unwrap_err().message().key,
        "architecture.model.layer"
    );
}

#[test]
fn a_multi_line_or_long_matched_is_cut() {
    assert_eq!(&*guard_matched("one\ntwo"), "one");
    assert_eq!(&*guard_matched("one\r\ntwo"), "one");
    let long = "x".repeat(MAX_MATCHED_CHARS + 40);
    assert_eq!(guard_matched(&long).chars().count(), MAX_MATCHED_CHARS);
    let wide = "é".repeat(MAX_MATCHED_CHARS + 1);
    assert_eq!(guard_matched(&wide).chars().count(), MAX_MATCHED_CHARS);
    assert_eq!(&*guard_matched("dependency express"), "dependency express");

    let mut model = shop();
    model.containers[0].evidence[0].matched = s(&format!("first line\n{long}"));
    model.externals[0].evidence[0].matched = s(&long);
    assert!(
        validate(&model).is_err(),
        "validate refuses before the guard"
    );
    canonicalize(&mut model);
    validate(&model).unwrap();
    assert!(
        model
            .containers
            .iter()
            .flat_map(|c| &c.evidence)
            .any(|e| &*e.matched == "first line")
    );
    assert!(
        model
            .externals
            .iter()
            .flat_map(|c| &c.evidence)
            .all(|e| e.matched.chars().count() <= MAX_MATCHED_CHARS)
    );
}

#[test]
fn a_matched_url_with_a_user_and_password_is_redacted() {
    let url = "postgres://shop:placeholder-value@db/shop";
    assert_eq!(&*guard_matched(url), REDACTED_MATCH);
    assert_eq!(
        &*guard_matched(&format!("DATABASE_URL={url}")),
        REDACTED_MATCH
    );
    assert_eq!(&*guard_matched("postgres://db/shop"), "postgres://db/shop");

    let mut model = shop();
    model
        .containers
        .iter_mut()
        .find(|c| c.id == api())
        .unwrap()
        .entrypoints[0]
        .evidence
        .matched = s(url);
    model.notes[0]
        .evidence
        .push(ev("a.txt", 1, url, "test", Confidence::Guess));
    assert_eq!(
        validate(&model).unwrap_err().message().key,
        "architecture.model.matched"
    );
    canonicalize(&mut model);
    validate(&model).unwrap();
    let json = ArchDocument::new(model).to_json().unwrap();
    assert!(!json.contains("placeholder-value"));
    assert!(json.contains(REDACTED_MATCH));
}

#[test]
fn duplicates_merge_their_evidence_and_keep_the_best_confidence() {
    let mut model = shop();
    let mut twin = relation(&api(), &stripe(), RelationKind::Calls, "charges cards");
    twin.evidence = vec![exact("services/api/src/pay.ts", 3, "import stripe")];
    twin.confidence = Confidence::Exact;
    let original = model
        .relations
        .iter()
        .find(|r| r.id == twin.id)
        .unwrap()
        .clone();
    assert_eq!(original.confidence, Confidence::Heuristic);
    model.relations.push(twin.clone());
    model.relations.push(original.clone());
    canonicalize(&mut model);
    validate(&model).unwrap();
    let merged: Vec<_> = model.relations.iter().filter(|r| r.id == twin.id).collect();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].evidence.len(), 2);
    assert_eq!(merged[0].confidence, Confidence::Exact);
}

#[test]
fn layers_keep_their_order_and_lose_duplicates_and_unused_names() {
    let mut model = shop();
    model.layers = vec![s("services/"), s("unused/"), s("packages/"), s("services/")];
    canonicalize(&mut model);
    assert_eq!(model.layers, vec![s("services/"), s("packages/")]);
    let mut model = shop();
    model.layers = vec![s("packages/"), s("services/")];
    canonicalize(&mut model);
    assert_eq!(
        model.layers,
        vec![s("packages/"), s("services/")],
        "never sorted"
    );
}

#[test]
fn sequences_keep_their_order() {
    let model = shop();
    let deploy = &model.pipelines[0]
        .jobs
        .iter()
        .find(|j| &*j.name == "deploy")
        .unwrap();
    assert_eq!(deploy.steps, vec![s("flyctl deploy"), s("notify")]);
    let checkout = model
        .flows
        .iter()
        .find(|f| &*f.title == "Checkout")
        .unwrap();
    assert_eq!(checkout.participants[0], ElementId::actor("user"));
    assert_eq!(&*checkout.steps[0].message, "POST /orders");
    let order = &model.entities[0];
    assert_eq!(&*order.fields[0].name, "id", "primary keys first");
}

#[test]
fn configuration_names_are_sorted_by_their_ids() {
    let mut model = shop();
    let mut odd = model.config[0].clone();
    odd.name = s("a~");
    let mut plain = model.config[0].clone();
    plain.name = s("ab");
    model.config.push(odd);
    model.config.push(plain);
    canonicalize(&mut model);
    validate(&model).unwrap();
    let ids: Vec<String> = model.config.iter().map(|k| k.id().to_string()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted);
}
