use mandrake_m3_sim::M3Rng;
use mandrake_m3_sim::monsters::{ModelAnimationState, update_model_animations};

#[test]
fn update_model_animations_steps_and_rerolls() {
    let mut rng = M3Rng::new_recording(0x1234_5678);
    let mut state = Some(ModelAnimationState {
        timer_base: 10,
        timer_range: 5,
        step: 256,
        base: [0x100, 0x200, 0x300],
        range: [0x400, 0x400, 0x400],
        timer: 1,
        current: [0, 0, 0],
        target: [0, 0, 0],
    });
    update_model_animations(&mut state, &mut rng);
    let s = state.as_ref().unwrap();
    assert_eq!(rng.log.len(), 4);
    assert!(s.timer >= 10 && s.timer < 15);
    assert_eq!(s.current[0], 256.min(s.target[0]));
}
