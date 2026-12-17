//! The sequence of a flow (ui-spec.md sections 10 and 15.6 to 15.8): its participants with the
//! tone, icon, status and age of their parts, its rows and blocks, its geometry, what lights
//! up, the Details of a message and the dot along the lit messages.

#![expect(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::state::AppState;

use super::super::tests::view_of;
use super::*;
use crate::architecture::{
    ArchStatus, BranchKind, Diagram, ElementKind, FLOW_LIT_RADIUS, NO_FAILURE_NOTE, compare,
    demo_baseline, demo_flows, demo_model, flow_level, shown_model, tone_and_icon, tone_of,
};

const COMPOSE: &str = "docker-compose.yml";

/// The demo model with the demo's two flows from Claude, on its Flows tab.
fn flows_view() -> ArchView {
    let flows = demo_flows();
    let (model, _) = shown_model(&demo_model(), None, &flows.flows, &BTreeMap::new());
    let mut v = view_of(model);
    v.diagram = Diagram::Flows;
    v.repository = true;
    v.status = ArchStatus::Ready;
    v
}

fn layout_of(v: &ArchView, slug: &str) -> FlowLayout {
    let model = v.model.as_deref().unwrap();
    let flow = model
        .flows
        .iter()
        .find(|f| f.id == ElementId::flow(slug))
        .unwrap();
    flow_layout(v, flow, 0)
}

fn checkout(v: &ArchView) -> FlowLayout {
    layout_of(v, "checkout")
}

fn emails(v: &ArchView) -> FlowLayout {
    layout_of(v, "order-emails")
}

fn db() -> ElementId {
    ElementId::container(COMPOSE, "db")
}

fn api() -> ElementId {
    ElementId::container("services/api", "api")
}

/// The participant of `layout` named `name`.
fn p(layout: &FlowLayout, name: &str) -> usize {
    layout
        .participants
        .iter()
        .position(|x| x.title == name)
        .unwrap_or_else(|| panic!("no participant {name}"))
}

#[test]
fn a_flow_with_a_failure_branch_is_laid_out_as_numbered_rows_and_a_framed_block() {
    let v = flows_view();
    let l = checkout(&v);
    assert_eq!(l.title, "Checkout");
    assert_eq!(l.marker, Some("AI, cited"));
    let names: Vec<&str> = l.participants.iter().map(|p| p.title.as_str()).collect();
    assert_eq!(
        names,
        ["Customer", "web", "api", "PostgreSQL", "Stripe", "RabbitMQ"]
    );
    // 7 messages on the main path, 2 in the failure block, framed by a start and an end row.
    assert_eq!(l.rows.len(), 11);
    let numbers: Vec<Option<usize>> = l
        .rows
        .iter()
        .map(|r| match r.kind {
            FlowRowKind::Message { number, .. } => Some(number),
            _ => None,
        })
        .collect();
    assert_eq!(
        numbers,
        [
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            None,
            Some(5),
            Some(6),
            None,
            Some(7),
            Some(8),
            Some(9)
        ]
    );
    assert_eq!(l.rows[4].kind, FlowRowKind::BlockStart(BranchKind::Failure));
    assert_eq!(l.rows[4].text, "if payment fails");
    assert_eq!(l.rows[7].kind, FlowRowKind::BlockEnd(BranchKind::Failure));
    for r in &l.rows[4..=7] {
        assert_eq!(r.block, Some(4), "{}", r.text);
    }
    assert!(l.rows[..4].iter().all(|r| r.block.is_none()));
    assert!(l.rows[8..].iter().all(|r| r.block.is_none()));
    // Responses are dashed, requests are not.
    let dashed = |i: usize| match l.rows[i].kind {
        FlowRowKind::Message { dashed, .. } => dashed,
        _ => panic!("a message"),
    };
    assert!(!dashed(1), "POST /checkout is a request");
    assert!(dashed(6), "402 payment failed is a response");
    assert!(dashed(9), "201 with the new order is a response");
    assert_eq!(l.rows[1].text, "POST /checkout");
    assert_eq!(l.note, None);
}

#[test]
fn a_retry_branch_is_titled_retry_and_its_condition() {
    let v = flows_view();
    let l = emails(&v);
    let start = l
        .rows
        .iter()
        .find(|r| matches!(r.kind, FlowRowKind::BlockStart(_)))
        .unwrap();
    assert_eq!(start.kind, FlowRowKind::BlockStart(BranchKind::Retry));
    assert_eq!(start.text, "retry, 3 times");
    // The retry follows step 3 and comes before step 4.
    let texts: Vec<&str> = l.rows.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "deliver order-events",
            "read the order",
            "send the receipt",
            "retry, 3 times",
            "send again after a back-off",
            "",
            "note the email as sent"
        ]
    );
    assert_eq!(
        block_title(BranchKind::Failure, "payment fails"),
        "if payment fails"
    );
    assert_eq!(
        block_title(BranchKind::Timeout, "it times out"),
        "if it times out"
    );
}

#[test]
fn each_participant_wears_the_tone_and_icon_of_its_kind() {
    let v = flows_view();
    let model = v.model.as_deref().unwrap();
    let l = checkout(&v);
    for part in &l.participants {
        assert_eq!(part.tone, tone_of(model, &part.id), "{}", part.title);
        assert_eq!(
            (part.tone, part.icon),
            tone_and_icon(model, &part.id),
            "{}",
            part.title
        );
        assert!(!part.subtitle.is_empty(), "{}", part.title);
        assert_eq!(part.status, None, "no baseline, no status");
    }
    assert_eq!(l.participants[p(&l, "Customer")].tone, Tone::Actor);
    assert_eq!(l.participants[p(&l, "PostgreSQL")].tone, Tone::Database);
    assert_eq!(l.participants[p(&l, "RabbitMQ")].tone, Tone::Queue);
    assert_eq!(l.participants[p(&l, "Stripe")].tone, Tone::External);
    assert_eq!(
        l.participants[p(&l, "Stripe")].id.kind(),
        ElementKind::External
    );
}

#[test]
fn with_a_baseline_a_new_participant_says_so_in_its_status_and_name() {
    let mut v = flows_view();
    let (diff, merged) = compare(
        &demo_baseline(),
        &BTreeMap::new(),
        v.model.as_deref().unwrap(),
    );
    v.diff = Some(Arc::new(diff));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some("30 days ago".to_owned());
    let l = emails(&v);
    let worker = &l.participants[p(&l, "worker")];
    assert_eq!(worker.status, Some(Status::New));
    assert!(
        worker.name.contains("new since 30 days ago"),
        "{}",
        worker.name
    );
    assert_eq!(l.participants[p(&l, "RabbitMQ")].status, Some(Status::New));
    assert_eq!(
        l.participants[p(&l, "PostgreSQL")].status,
        None,
        "unchanged"
    );
}

#[test]
fn the_geometry_puts_columns_left_to_right_and_rows_top_to_bottom() {
    let v = flows_view();
    let l = checkout(&v);
    for (i, part) in l.participants.iter().enumerate() {
        let i = f64::from(u32::try_from(i).unwrap());
        assert_eq!(part.x, SEQUENCE_MARGIN + SEQUENCE_COLUMN_W * (i + 0.5));
    }
    assert!(
        l.participants.windows(2).all(|w| w[0].x < w[1].x),
        "columns left to right"
    );
    assert!(
        l.rows.windows(2).all(|w| w[0].y < w[1].y),
        "rows top to bottom"
    );
    assert_eq!(
        l.rows[0].y,
        SEQUENCE_MARGIN + SEQUENCE_HEAD_H + SEQUENCE_ROW_H / 2.0
    );
    for r in &l.rows {
        if let Some((from, to)) = r.ends() {
            assert_eq!(r.from_x, l.participants[from].x, "{}", r.text);
            assert_eq!(r.to_x, l.participants[to].x, "{}", r.text);
        }
    }
    // The failure block's frame spans its messages' participants: web to db.
    let block = &l.rows[4];
    assert_eq!(block.from_x, l.participants[p(&l, "web")].x);
    assert_eq!(block.to_x, l.participants[p(&l, "PostgreSQL")].x);
    assert_eq!(l.rows[7].from_x, block.from_x);
    assert_eq!(l.width, 2.0 * SEQUENCE_MARGIN + 6.0 * SEQUENCE_COLUMN_W);
    assert_eq!(
        l.height,
        2.0 * SEQUENCE_MARGIN + SEQUENCE_HEAD_H + 11.0 * SEQUENCE_ROW_H
    );
}

#[test]
fn a_note_of_the_flow_is_carried() {
    let v = flows_view();
    let model = v.model.as_deref().unwrap();
    let mut flow = model
        .flows
        .iter()
        .find(|f| f.id == ElementId::flow("checkout"))
        .unwrap()
        .clone();
    flow.note = Some(NO_FAILURE_NOTE.into());
    assert_eq!(
        flow_layout(&v, &flow, 0).note.as_deref(),
        Some(NO_FAILURE_NOTE)
    );
}

/// The message rows of `layout` that `who` sends or receives.
fn rows_of(layout: &FlowLayout, who: usize) -> Vec<usize> {
    layout
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.ends().is_some_and(|(f, t)| f == who || t == who))
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn a_hovered_participant_lights_its_messages_in_order() {
    let mut v = flows_view();
    let l = checkout(&v);
    assert_eq!(sequence_highlight(&v, &l), None, "nothing applies");
    v.hover = Some(db());
    let hl = sequence_highlight(&v, &l).unwrap();
    let at = p(&l, "PostgreSQL");
    assert_eq!(hl.participant, Some(at));
    assert_eq!(hl.lit, [2, 5]);
    assert_eq!(hl.lit, rows_of(&l, at));
    // A hover wins over a selected message.
    v.flows.step = Some(1);
    assert_eq!(sequence_highlight(&v, &l).unwrap().participant, Some(at));
}

#[test]
fn the_keyboards_participant_lights_only_while_the_canvas_has_the_focus() {
    let mut v = flows_view();
    let l = checkout(&v);
    v.cursor = Some(api());
    assert_eq!(sequence_highlight(&v, &l), None, "no focus");
    v.canvas_focus = true;
    let hl = sequence_highlight(&v, &l).unwrap();
    let at = l.participant_of(&api()).unwrap();
    assert_eq!(hl.participant, Some(at));
    assert_eq!(hl.lit, rows_of(&l, at));
    assert_eq!(hl.lit, [1, 2, 3, 5, 6, 8, 9]);
}

#[test]
fn the_keyboards_message_or_else_the_selected_one_lights_itself() {
    let mut v = flows_view();
    let l = checkout(&v);
    v.flows.step = Some(3);
    assert_eq!(
        sequence_highlight(&v, &l),
        Some(SequenceHighlight {
            participant: None,
            lit: vec![3]
        })
    );
    v.flows.step_cursor = Some(5);
    assert_eq!(sequence_highlight(&v, &l).unwrap().lit, [3], "no focus");
    v.canvas_focus = true;
    assert_eq!(sequence_highlight(&v, &l).unwrap().lit, [5]);
    // A block's row is not a message.
    v.flows.step_cursor = Some(4);
    v.flows.step = Some(7);
    assert_eq!(sequence_highlight(&v, &l), None);
}

#[test]
fn the_strengths_of_every_row_and_participant() {
    use Strength::{Lit, Stepped};
    let mut v = flows_view();
    let l = checkout(&v);
    for i in 0..l.rows.len() {
        assert_eq!(sequence_row_strength(&l, None, i), Strength::Normal);
    }
    for i in 0..l.participants.len() {
        assert_eq!(sequence_participant_strength(&l, None, i), Strength::Normal);
    }
    v.hover = Some(db());
    let hl = sequence_highlight(&v, &l).unwrap();
    let rows: Vec<Strength> = (0..l.rows.len())
        .map(|i| sequence_row_strength(&l, Some(&hl), i))
        .collect();
    assert_eq!(
        rows,
        [
            Stepped, Stepped, Lit, Stepped, Lit, Lit, Stepped, Lit, Stepped, Stepped, Stepped
        ],
        "db's two messages, and the frame of the block that holds one"
    );
    let parts: Vec<(&str, Strength)> = l
        .participants
        .iter()
        .enumerate()
        .map(|(i, x)| {
            (
                x.title.as_str(),
                sequence_participant_strength(&l, Some(&hl), i),
            )
        })
        .collect();
    assert_eq!(
        parts,
        [
            ("Customer", Stepped),
            ("web", Stepped),
            ("api", Lit),
            ("PostgreSQL", Lit),
            ("Stripe", Stepped),
            ("RabbitMQ", Stepped),
        ]
    );
    // A selected message lights its two ends.
    let one = SequenceHighlight {
        participant: None,
        lit: vec![3],
    };
    assert_eq!(
        sequence_participant_strength(&l, Some(&one), p(&l, "Stripe")),
        Lit
    );
    assert_eq!(
        sequence_participant_strength(&l, Some(&one), p(&l, "PostgreSQL")),
        Stepped
    );
    assert_eq!(sequence_row_strength(&l, Some(&one), 3), Lit);
    assert_eq!(sequence_row_strength(&l, Some(&one), 4), Stepped);
    assert_eq!(sequence_row_strength(&l, Some(&one), 99), Stepped);
}

#[test]
fn step_details_give_a_messages_evidence_and_nothing_for_a_block_row() {
    let v = flows_view();
    let l = checkout(&v);
    let d = step_details(&v, &l, 3).unwrap();
    assert_eq!(d.number, 4);
    assert_eq!((d.from.as_str(), d.to.as_str()), ("api", "Stripe"));
    assert_eq!(d.text, "create the payment");
    assert_eq!(d.kind, StepKind::Request);
    assert_eq!(d.kind_word, "request");
    assert_eq!(d.evidence.len(), 1);
    let e = &d.evidence[0];
    assert_eq!(e.index, 0);
    assert_eq!(e.place, "services/api/src/routes/orders.ts:15");
    assert_eq!(e.place_file, "orders.ts:15");
    assert_eq!(e.matched, "create the payment");
    assert_eq!(e.confidence_word, "exact");
    assert_eq!(step_details(&v, &l, 4), None, "a block's start");
    assert_eq!(step_details(&v, &l, 7), None, "a block's end");
    assert_eq!(step_details(&v, &l, 11), None, "out of range");
    assert_eq!(step_kind_word(StepKind::Response), "response");
}

#[test]
fn no_dot_when_the_level_is_zero_or_nothing_is_lit() {
    let mut v = flows_view();
    let l = checkout(&v);
    v.hover = Some(api());
    let hl = sequence_highlight(&v, &l).unwrap();
    assert!(!sequence_marks(&l, &hl, 1.0, 0, 350).is_empty());
    assert!(sequence_marks(&l, &hl, 0.0, 0, 350).is_empty(), "at rest");
    let none = SequenceHighlight::default();
    assert!(sequence_marks(&l, &none, 1.0, 0, 350).is_empty());
    // Motion off, or reduced motion: the level of the view is 0.0, so no dot.
    let state = AppState::start_screen();
    v.flow_since_ms = 0;
    assert_eq!(flow_level(&state, &v, 100), 1.0);
    v.motion = false;
    assert_eq!(flow_level(&state, &v, 100), 0.0);
    v.motion = true;
    let mut reduced = AppState::start_screen();
    reduced.reduce_motion = true;
    assert_eq!(flow_level(&reduced, &v, 100), 0.0);
    // Ten seconds after the last touch the diagram rests.
    assert_eq!(flow_level(&state, &v, 10_000), 0.0);
}

#[test]
fn one_dot_travels_the_lit_messages_in_order_then_rests_for_a_step() {
    let mut v = flows_view();
    let l = checkout(&v);
    v.hover = Some(db());
    let hl = sequence_highlight(&v, &l).unwrap();
    assert_eq!(hl.lit, [2, 5]);
    let since = 1_000;
    let at = |ms: i64| sequence_marks(&l, &hl, 1.0, since, since + ms);
    // When the highlight begins: on the first lit message, at its start, fading in.
    let m = at(0);
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].edge, 2);
    assert_eq!(m[0].at.x, l.rows[2].from_x);
    assert_eq!(m[0].at.y, l.rows[2].y);
    assert_eq!(m[0].opacity, 0.0);
    // Half way along the first, at full strength, in the tone of the participant it leaves.
    let m = at(350);
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].edge, 2);
    assert_eq!(m[0].at.x, f64::midpoint(l.rows[2].from_x, l.rows[2].to_x));
    assert_eq!(m[0].opacity, 1.0);
    assert_eq!(m[0].radius, FLOW_LIT_RADIUS);
    assert_eq!(m[0].tone, Some(l.participants[p(&l, "api")].tone));
    // 700 ms after the start, on the second, between its ends.
    let m = at(SEQUENCE_STEP_MS.into());
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].edge, 5);
    let m = at(1_050);
    let r = &l.rows[5];
    let (lo, hi) = (r.from_x.min(r.to_x), r.from_x.max(r.to_x));
    assert!(m[0].at.x > lo && m[0].at.x < hi);
    assert_eq!(m[0].at.y, r.y);
    // At rest during the last step.
    assert!(at(1_400).is_empty());
    assert!(at(2_050).is_empty());
    // Back on the first after a whole cycle.
    assert_eq!(at(2_100)[0].edge, 2);
    assert_eq!(at(2_100 + 350)[0].at.x, at(350)[0].at.x);
    // It fades out near the end of a message, and carries the level.
    let near_end = at(690);
    assert!(near_end[0].opacity > 0.0 && near_end[0].opacity < 1.0);
    assert_eq!(
        sequence_marks(&l, &hl, 0.5, since, since + 350)[0].opacity,
        0.5
    );
}
