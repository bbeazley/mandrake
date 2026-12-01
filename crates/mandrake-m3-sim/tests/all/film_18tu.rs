#[test]
fn angle_delta_exact_180_is_positive() {
    assert_eq!(
        mandrake_m3_sim::monsters::angle_delta(45_758, 12_990),
        0x8000
    );
    assert_eq!(
        mandrake_m3_sim::monsters::angle_delta(12_990, 45_758),
        0x8000
    );
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0, 0x8000), 0x8000);
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0x8000, 0), 0x8000);
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0, 0x7fff), 0x7fff);
    assert_eq!(mandrake_m3_sim::monsters::angle_delta(0, 0x8001), -0x7fff);
}
