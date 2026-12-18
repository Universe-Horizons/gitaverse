//! Verification: every rule with its dropped count, the calling container, the branches, the
//! limits, the texts, the automatic note and the ids.

use serde_json::{Value, json};

use super::*;
use crate::flows::prompt::Catalogue;
use crate::flows::tests::{
    CHECKOUT, ORDERS, WEBHOOKS, api, api_db, container, ev, good_answer, relation, shop_model,
    stripe, user,
};
use crate::flows::windows::Window;
use crate::model::{ArchModel, ContainerKind, RelationKind};

fn worker() -> ElementId {
    ElementId::container("services/worker", "worker")
}

fn window(c: &ElementId, path: &str, start: u32, lines: u32) -> Window {
    Window {
        container: c.clone(),
        path: Arc::from(path),
        start,
        lines: (0..lines).map(|i| format!("line {i}")).collect(),
        whole_file: false,
    }
}

/// The shop plus a worker (W5 is its window) and a relation between the user and Stripe (two
/// non-containers).
fn model() -> ArchModel {
    let mut m = shop_model();
    m.containers.push(container(
        worker(),
        "worker",
        ContainerKind::Worker,
        Some("services/worker"),
    ));
    m.relations.push(relation(
        &user(),
        &stripe(),
        RelationKind::Uses,
        vec![ev(CHECKOUT, 1)],
    ));
    m.relations.push(relation(
        &worker(),
        &stripe(),
        RelationKind::Calls,
        vec![ev("services/worker/src/index.ts", 3)],
    ));
    m
}

fn cat_of(m: &ArchModel) -> Catalogue {
    Catalogue::new(
        m,
        vec![
            window(&api(), CHECKOUT, 1, 24),
            window(&api(), ORDERS, 8, 35),
            window(&api(), ORDERS, 138, 25),
            window(&api(), WEBHOOKS, 1, 21),
            window(&worker(), "services/worker/src/index.ts", 1, 15),
        ],
    )
}

fn cat() -> Catalogue {
    cat_of(&model())
}

fn step(from: &ElementId, to: &ElementId, cites: &[&str]) -> Value {
    json!({ "from": from.as_str(), "to": to.as_str(), "message": "m", "kind": "request", "cites": cites })
}

fn flow(title: &str, kind: &str, steps: Vec<Value>, branches: Vec<Value>, note: &str) -> Value {
    json!({
        "title": title,
        "kind": kind,
        "steps": Value::Array(steps),
        "branches": Value::Array(branches),
        "note": note
    })
}

/// Two steps that always pass.
fn good_steps() -> Vec<Value> {
    vec![
        step(&user(), &api(), &["P1"]),
        step(&api(), &stripe(), &["W1"]),
    ]
}

fn answer(flows: Vec<Value>) -> String {
    json!({ "flows": Value::Array(flows), "descriptions": [] }).to_string()
}

fn verified(flows: Vec<Value>) -> Verified {
    verify(&answer(flows), &cat()).unwrap()
}

#[test]
fn a_good_answer_keeps_every_flow_with_its_evidence() {
    let v = verify(&good_answer(), &cat()).unwrap();
    assert_eq!(v.dropped, FlowsDropped::default());
    assert_eq!(v.flows.len(), 2);
    let checkout = &v.flows[0];
    assert_eq!(checkout.id.as_str(), "flow:checkout");
    assert_eq!(checkout.kind, FlowKind::Payment);
    assert_eq!(checkout.origin, Origin::Model);
    assert_eq!(checkout.participants, [user(), api(), stripe()]);
    assert_eq!(checkout.steps.len(), 4);
    assert_eq!(
        checkout.steps[0].evidence,
        [ev(CHECKOUT, 10)],
        "P1's evidence"
    );
    let w1 = &checkout.steps[1].evidence[0];
    assert_eq!(
        (&*w1.path, w1.lines.map(|l| (l.start, l.lines))),
        (CHECKOUT, Some((1, 24)))
    );
    assert_eq!(checkout.branches.len(), 1);
    let b = &checkout.branches[0];
    assert_eq!((b.after_step, b.kind), (1, BranchKind::Failure));
    assert_eq!(&*b.condition, "the payment fails");
    assert_eq!(b.steps.len(), 1);
    assert_ne!(b.evidence.len(), 0);
    assert_eq!(checkout.note, None, "a failure branch is cited");
    assert_eq!(checkout.confidence, Confidence::Heuristic);
    let webhook = &v.flows[1];
    assert_eq!(
        webhook.steps[1].evidence,
        [ev("services/api/package.json", 11)]
    );
    assert_eq!(v.descriptions, [(api(), "The shop's HTTP API.".to_owned())]);
    assert_eq!(v.notes.len(), 0);
}

#[test]
fn every_step_rule_drops_the_step_and_counts_it() {
    let mut steps = good_steps();
    let bad = [
        json!({ "from": "ext:nope", "to": api().as_str(), "message": "m", "kind": "request", "cites": ["W1"] }),
        json!({ "from": "nonsense", "to": api().as_str(), "message": "m", "kind": "request", "cites": ["W1"] }),
        // No relation joins the user and the database.
        step(&user(), &crate::flows::tests::db(), &["W1"]),
        // A relation joins the user and Stripe, but neither is a container.
        step(&user(), &stripe(), &["W1"]),
        // The same non-container at both ends.
        step(&user(), &user(), &["W1"]),
        // Unknown, empty and partly unknown citations.
        step(&api(), &stripe(), &["W9"]),
        step(&api(), &stripe(), &[]),
        step(&api(), &stripe(), &["W1", "W9"]),
        // An element id is not a citation.
        step(&api(), &stripe(), &[api().as_str()]),
        // A window of another container's source.
        step(&api(), &stripe(), &["W5"]),
        // An unknown kind, and a step that is not an object of the schema.
        json!({ "from": api().as_str(), "to": stripe().as_str(), "message": "m", "kind": "teleport", "cites": ["W1"] }),
        json!({ "from": api().as_str(), "to": stripe().as_str(), "cites": ["W1"] }),
        json!("a step"),
    ];
    let n = u32::try_from(bad.len()).unwrap();
    steps.extend(bad);
    let v = verified(vec![flow("Checkout", "core", steps, vec![], "")]);
    assert_eq!(v.flows.len(), 1);
    assert_eq!(v.flows[0].steps.len(), 2);
    assert_eq!(
        v.dropped,
        FlowsDropped {
            steps: n,
            flows: 0,
            descriptions: 0
        }
    );
}

#[test]
fn the_calling_container_is_the_from_else_the_to() {
    // Stripe calls the api's webhook: the api is the calling container, its window and its
    // entry point qualify, the worker's window does not.
    let steps = vec![
        step(&stripe(), &api(), &["W4"]),
        step(&stripe(), &api(), &["P5"]),
        step(&stripe(), &api(), &["W5"]),
        // The worker calls Stripe: the worker's window qualifies, the api's does not.
        step(&worker(), &stripe(), &["W5"]),
        step(&worker(), &stripe(), &["W1"]),
        // Work inside one container needs no relation.
        step(&api(), &api(), &["W2"]),
    ];
    let v = verified(vec![flow("Webhook", "other", steps, vec![], "")]);
    let kept: Vec<(&str, &str)> = v.flows[0]
        .steps
        .iter()
        .map(|s| (s.from.as_str(), s.to.as_str()))
        .collect();
    let (s, a, w) = (stripe(), api(), worker());
    assert_eq!(
        kept,
        [
            (s.as_str(), a.as_str()),
            (s.as_str(), a.as_str()),
            (w.as_str(), s.as_str()),
            (a.as_str(), a.as_str())
        ]
    );
    assert_eq!(v.dropped.steps, 2);
}

#[test]
fn a_flow_with_fewer_than_two_kept_steps_or_an_unknown_kind_is_dropped() {
    let v = verified(vec![
        flow(
            "Short",
            "core",
            vec![
                step(&user(), &api(), &["P1"]),
                step(&api(), &stripe(), &["W9"]),
            ],
            vec![],
            "",
        ),
        flow("Deploy", "deploy", good_steps(), vec![], ""),
        flow("Odd", "dance", good_steps(), vec![], ""),
        flow("   ", "core", good_steps(), vec![], ""),
        json!({ "title": "No steps" }),
        flow("Kept", "core", good_steps(), vec![], ""),
    ]);
    let titles: Vec<&str> = v.flows.iter().map(|f| &*f.title).collect();
    assert_eq!(titles, ["Kept"]);
    assert_eq!(v.dropped.flows, 5);
    assert_eq!(v.dropped.steps, 1);
}

#[test]
fn at_most_four_flows_and_twelve_steps_are_kept() {
    let flows: Vec<Value> = (0..6)
        .map(|i| flow(&format!("Flow {i}"), "core", good_steps(), vec![], ""))
        .collect();
    let v = verified(flows);
    assert_eq!(v.flows.len(), MAX_FLOWS);
    assert_eq!(v.dropped.flows, 2);
    let many: Vec<Value> = (0..14).map(|_| step(&api(), &stripe(), &["W1"])).collect();
    let v = verified(vec![flow("Long", "core", many, vec![], "")]);
    assert_eq!(v.flows[0].steps.len(), MAX_STEPS);
    assert_eq!(v.dropped.steps, 2);
}

#[test]
fn a_branch_needs_a_citation_a_known_kind_and_a_step_it_follows() {
    let mut steps = good_steps();
    // Step 2 is dropped: a branch after it follows the step kept before it.
    steps.insert(1, step(&api(), &stripe(), &["W9"]));
    let branches = vec![
        json!({ "after_step": 1, "kind": "retry", "condition": "on a timeout", "steps": [], "cites": ["W1"] }),
        json!({ "after_step": 2, "kind": "failure", "condition": "c", "steps": [step(&api(), &user(), &["W1"]), step(&api(), &user(), &["W9"])], "cites": ["W1"] }),
        json!({ "after_step": 0, "kind": "failure", "condition": "no citation", "steps": [], "cites": [] }),
        json!({ "after_step": 0, "kind": "failure", "condition": "unknown", "steps": [], "cites": ["W7"] }),
        json!({ "after_step": 9, "kind": "failure", "condition": "past the end", "steps": [], "cites": ["W1"] }),
        json!({ "after_step": 0, "kind": "explode", "condition": "c", "steps": [], "cites": ["W1"] }),
        json!({ "after_step": -1, "kind": "failure", "condition": "c", "steps": [], "cites": ["W1"] }),
    ];
    let v = verified(vec![flow("Checkout", "payment", steps, branches, "")]);
    let f = &v.flows[0];
    let kept: Vec<(u32, BranchKind, usize)> = f
        .branches
        .iter()
        .map(|b| (b.after_step, b.kind, b.steps.len()))
        .collect();
    assert_eq!(
        kept,
        [(0, BranchKind::Retry, 0), (1, BranchKind::Failure, 1)],
        "after_step follows the kept steps"
    );
    // One dropped main step, one dropped branch step, five dropped branches.
    assert_eq!(v.dropped.steps, 7);
    assert_eq!(f.note, None);
}

#[test]
fn texts_are_cut_and_stripped_of_control_characters() {
    let long = "t".repeat(300);
    let mut steps = good_steps();
    steps[0]["message"] = json!(format!("line one\nline\u{0}two {long}"));
    let branches = vec![
        json!({ "after_step": 0, "kind": "failure", "condition": long, "steps": [], "cites": ["W1"] }),
    ];
    let v = verified(vec![flow(
        &format!("  Title\twith tab {long}"),
        "payment",
        steps,
        branches,
        &format!("note\r\n{long}"),
    )]);
    let f = &v.flows[0];
    assert_eq!(f.title.chars().count(), MAX_TITLE);
    assert!(f.title.starts_with("Title with tab "));
    assert!(f.steps[0].message.starts_with("line one line two "));
    assert_eq!(f.steps[0].message.chars().count(), MAX_TEXT);
    assert_eq!(f.branches[0].condition.chars().count(), MAX_TEXT);
    let note = f.note.as_deref().unwrap();
    assert!(note.starts_with("note  t"));
    assert_eq!(note.chars().count(), MAX_TEXT);
    assert!(
        [&*f.title, &*f.steps[0].message, note]
            .iter()
            .all(|t| !t.chars().any(char::is_control))
    );
    assert_eq!(clean("  a\u{2028}b  ", 10), "a b");
}

#[test]
fn money_authentication_and_webhooks_without_failure_handling_get_the_note() {
    let alternative = vec![
        json!({ "after_step": 0, "kind": "alternative", "condition": "c", "steps": [], "cites": ["W1"] }),
    ];
    let timeout = vec![
        json!({ "after_step": 0, "kind": "timeout", "condition": "c", "steps": [], "cites": ["W1"] }),
    ];
    let v = verified(vec![
        flow(
            "Pay",
            "payment",
            good_steps(),
            alternative,
            "The model's note.",
        ),
        flow("Sign in", "auth", good_steps(), vec![], ""),
        flow("Hook", "webhook", good_steps(), timeout, ""),
        flow("Browse", "core", good_steps(), vec![], "The model's note."),
    ]);
    let notes: Vec<Option<&str>> = v.flows.iter().map(|f| f.note.as_deref()).collect();
    assert_eq!(
        notes,
        [
            Some(NO_FAILURE_NOTE),
            Some(NO_FAILURE_NOTE),
            None,
            Some("The model's note.")
        ]
    );
    assert_eq!(
        v.notes,
        [
            format!("Pay: {NO_FAILURE_NOTE}"),
            format!("Sign in: {NO_FAILURE_NOTE}")
        ]
    );
}

#[test]
fn flows_get_slug_ids_never_taken_twice_nor_from_the_model() {
    let mut m = model();
    m.flows.push(Flow {
        id: ElementId::flow("checkout"),
        title: Arc::from("Checkout"),
        kind: FlowKind::Deploy,
        participants: Vec::new(),
        steps: Vec::new(),
        branches: Vec::new(),
        origin: Origin::Detected,
        confidence: Confidence::Exact,
        note: None,
    });
    let text = answer(vec![
        flow("Checkout", "core", good_steps(), vec![], ""),
        flow("Checkout!", "core", good_steps(), vec![], ""),
        flow("Sign in / Log-in!!", "auth", good_steps(), vec![], ""),
        flow("¿¿??", "other", good_steps(), vec![], ""),
    ]);
    let v = verify(&text, &cat_of(&m)).unwrap();
    let ids: Vec<&str> = v.flows.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "flow:checkout-2",
            "flow:checkout-3",
            "flow:sign-in-log-in",
            "flow:flow"
        ]
    );
    assert_eq!(slug(&"a".repeat(100)).len(), 60);
    assert_eq!(slug("--A  b--"), "a-b");
}

#[test]
fn descriptions_need_a_container_a_text_and_a_citation_of_it() {
    let text = json!({
        "flows": [],
        "descriptions": [
            { "container": api().as_str(), "text": "The API.", "cites": ["W1"] },
            { "container": api().as_str(), "text": "Again.", "cites": ["W1"] },
            { "container": worker().as_str(), "text": "The worker.", "cites": ["W1"] },
            { "container": stripe().as_str(), "text": "Payments.", "cites": ["W1"] },
            { "container": "ctr:nope#x", "text": "Nothing.", "cites": ["W1"] },
            { "container": worker().as_str(), "text": " ", "cites": ["W5"] },
            { "container": worker().as_str(), "text": "Unknown.", "cites": ["W9"] },
            { "container": worker().as_str(), "text": "Queue worker.", "cites": [api_db(), "W5"] },
            { "text": "No container." }
        ]
    })
    .to_string();
    let v = verify(&text, &cat()).unwrap();
    assert_eq!(
        v.descriptions,
        [
            (api(), "The API.".to_owned()),
            (worker(), "Queue worker.".to_owned())
        ]
    );
    assert_eq!(v.dropped.descriptions, 7);
}

#[test]
fn an_answer_that_is_not_an_object_is_unusable_and_a_wrong_list_is_counted() {
    assert_eq!(verify("not json", &cat()), None);
    assert_eq!(verify("[1, 2]", &cat()), None);
    let v = verify(r#"{ "flows": 3, "descriptions": "x" }"#, &cat()).unwrap();
    assert_eq!(v.flows.len(), 0);
    assert_eq!(
        v.dropped,
        FlowsDropped {
            steps: 0,
            flows: 1,
            descriptions: 1
        }
    );
    let v = verify("{}", &cat()).unwrap();
    assert_eq!(v.dropped, FlowsDropped::default());
}

#[test]
fn an_answer_citing_unknown_ids_keeps_the_valid_flows_and_counts_the_rest() {
    let v = verified(vec![
        flow(
            "Ghost",
            "core",
            vec![
                step(&api(), &stripe(), &["W42"]),
                step(&user(), &api(), &["P42"]),
            ],
            vec![],
            "",
        ),
        flow("Real", "core", good_steps(), vec![], ""),
    ]);
    assert_eq!(v.flows.len(), 1);
    assert_eq!(&*v.flows[0].title, "Real");
    assert_eq!(
        v.dropped,
        FlowsDropped {
            steps: 2,
            flows: 1,
            descriptions: 0
        }
    );
}
