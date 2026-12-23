use super::NoLane;

#[test]
fn a_plain_lane_binds_nothing() {
    let lane: &dyn xd_core::lane::Lane = &NoLane;
    assert!(lane.binding().is_none());
}

include!("drive_body.rs");
