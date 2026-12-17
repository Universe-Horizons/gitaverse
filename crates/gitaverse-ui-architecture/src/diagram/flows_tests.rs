//! The heading of a flow.

use gitaverse_ui_model::architecture::FlowKind;

use super::flow_heading;

#[test]
fn a_deploy_flow_reads_deploy_then_its_title() {
    assert_eq!(
        flow_heading(FlowKind::Deploy, "Release to staging"),
        "Deploy · Release to staging"
    );
}

#[test]
fn a_deploy_flow_titled_deploy_reads_it_once() {
    assert_eq!(flow_heading(FlowKind::Deploy, "Deploy"), "Deploy");
    assert_eq!(flow_heading(FlowKind::Deploy, "  deploy "), "  deploy ");
    assert_eq!(flow_heading(FlowKind::Deploy, "DEPLOY"), "DEPLOY");
}

#[test]
fn other_kinds_read_their_title() {
    assert_eq!(flow_heading(FlowKind::Core, "Deploy"), "Deploy");
    assert_eq!(flow_heading(FlowKind::Core, "Checkout"), "Checkout");
}
