//! The lines of a sequence: a lifeline per participant and an arrow per message, its head at
//! the receiver.

use std::sync::Arc;

use gitaverse_ui_model::architecture::{
    ArchView, FlowRowKind, demo_flows, demo_model, flow_layout,
};

use super::SequenceGeometry;

#[test]
fn every_message_has_an_arrow_and_every_participant_a_lifeline() {
    let view = ArchView {
        model: Some(Arc::new(demo_model())),
        ..ArchView::default()
    };
    for flow in &demo_flows().flows {
        let layout = flow_layout(&view, flow, 0);
        let g = SequenceGeometry::of(&layout);
        assert_eq!(g.lifelines.len(), layout.participants.len());
        assert_eq!(g.arrows.len(), layout.messages().count());
        for a in &g.arrows {
            let r = layout.rows.get(a.row).expect("the arrow's row");
            let FlowRowKind::Message { from, to, .. } = r.kind else {
                panic!("an arrow on a message row");
            };
            let tip = a.head[0];
            #[expect(clippy::cast_possible_truncation, reason = "a test's coordinates")]
            let (x0, x1, y) = (r.from_x as f32, r.to_x as f32, r.y as f32);
            if from == to {
                assert!(tip.0 >= x0, "a loop comes back to its lifeline");
            } else {
                assert!((tip.0 - x1).abs() <= 1.0, "{tip:?} at the receiver {x1}");
                assert!((tip.1 - y).abs() < f32::EPSILON, "on the message's line");
                assert!(a.line.first().is_some_and(|p| (p.0 - x0).abs() < 1e-3));
            }
        }
    }
}
