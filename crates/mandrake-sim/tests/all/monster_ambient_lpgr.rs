use mandrake_common::FourCC;
use mandrake_sim::engine_rng::MonsterDefinition;

#[test]
fn monster_definition_parses_ambient_lpgr() {
    let mut raw = vec![0u8; 0x224];
    raw[0x208..0x20c].copy_from_slice(b"m&ff");
    let def = MonsterDefinition::from_bytes(FourCC::new(*b"m&7i"), &raw).unwrap();
    assert_eq!(def.local_projectile_group, Some(FourCC::new(*b"m&ff")));

    raw[0x208..0x20c].copy_from_slice(&[0; 4]);
    let zero = MonsterDefinition::from_bytes(FourCC::new(*b"m&7i"), &raw).unwrap();
    assert_eq!(zero.local_projectile_group, None);

    raw[0x208..0x20c].copy_from_slice(&[0xff; 4]);
    let none = MonsterDefinition::from_bytes(FourCC::new(*b"m&7i"), &raw).unwrap();
    assert_eq!(none.local_projectile_group, None);
}
