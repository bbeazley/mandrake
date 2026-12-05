use mandrake_common::FourCC;
use mandrake_tag::m3::{
    GlliTag, GrspTag, LoliTag, M3JpegTag, M3MeshTag, M3MonsterVisuals, M3ProjectileTag,
    M3SceneryTag, M3UnitTag, MeefTag, SkanTag, SkmdTag, SpriTag, TxstTag,
};

#[path = "../../mandrake-common/tests/support/require_data.rs"]
mod test_data;

fn fc(s: &[u8; 4]) -> FourCC {
    FourCC(*s)
}

#[test]
fn synthetic_m3_parsers_reject_truncated_inputs() {
    assert!(M3JpegTag::from_bytes(&[]).is_err());
    assert!(M3JpegTag::from_bytes(b"not a jpeg").is_err());
    assert!(TxstTag::from_bytes(&[]).is_err());
    assert!(GlliTag::from_bytes(&[0u8; 10]).is_err());
    assert!(LoliTag::from_bytes(&[0u8; 10]).is_err());
    assert!(MeefTag::from_bytes(&[0u8; 10]).is_err());
    assert!(GrspTag::from_bytes(&[0u8; 100]).is_err());
    assert!(SpriTag::from_bytes(&[0u8; 8]).is_err());
    assert!(SkmdTag::from_bytes(&[0u8; 64]).is_err());
    assert!(SkanTag::from_bytes(&[0u8; 8]).is_err());
    assert!(M3UnitTag::from_bytes(&[0u8; 64]).is_err());
    assert!(M3SceneryTag::from_bytes(&[0u8; 64]).is_err());
    assert!(M3ProjectileTag::from_bytes(fc(b"test"), &[0u8; 64]).is_err());
    assert!(M3MonsterVisuals::from_bytes(&[0u8; 64]).is_err());
    assert!(M3MeshTag::from_bytes(&[0u8; 64]).is_err());

    let g56 = GlliTag::from_bytes(&[0u8; 56]).unwrap();
    assert_eq!(g56.extension, None);
    let g60 = GlliTag::from_bytes(&[0u8; 60]).unwrap();
    assert_eq!(g60.extension, Some(0));

    let l48 = LoliTag::from_bytes(&[0u8; 48]).unwrap();
    assert_eq!(l48.extension, None);
    let l60 = LoliTag::from_bytes(&[0u8; 60]).unwrap();
    assert_eq!(l60.extension, Some([0, 0, 0]));

    let m36 = MeefTag::from_bytes(&[0u8; 36]).unwrap();
    assert_eq!(m36.extension, None);
    let m40 = MeefTag::from_bytes(&[0u8; 40]).unwrap();
    assert_eq!(m40.extension, Some(0));
}
