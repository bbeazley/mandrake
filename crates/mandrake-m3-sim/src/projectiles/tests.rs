use super::*;
use crate::physics::distance_3d;

#[test]
fn bezier_curve_hits_endpoints_and_midpoint() {
    let p0 = [0, 0, 0];
    let p1 = [256, 512, 128];
    let p2 = [768, 512, 128];
    let p3 = [1024, 0, 0];
    assert_eq!(evaluate_bezier_curve(0, p0, p1, p2, p3), p0);
    assert_eq!(evaluate_bezier_curve(256, p0, p1, p2, p3), p3);
    let mid = evaluate_bezier_curve(128, p0, p1, p2, p3);
    assert_eq!(mid[0], 512);
    assert!(mid[1] > 350 && mid[1] <= 400);
    assert!(mid[2] > 80 && mid[2] <= 100);
}

#[test]
fn distance_3d_matches_pythagorean_triple() {
    assert_eq!(distance_3d([0, 0, 0], [300, 400, 0]), 500);
    assert_eq!(distance_3d([100, 200, 300], [100, 200, 300]), 0);
}
