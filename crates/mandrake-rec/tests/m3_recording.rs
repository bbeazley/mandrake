use mandrake_common::FourCC;
use mandrake_rec::m3::{
    M3MonsterInitializer, M3PlayerInfo, M3Recording, M3RecordingHeader, M3Thumbnail,
};
use mandrake_rec::{CommandPayload, CommandType};

#[path = "../../mandrake-common/tests/support/require_data.rs"]
mod test_data;

fn synthetic_m3_film(
    init_records: &[[u8; M3MonsterInitializer::SIZE]],
    commands: &[(u32, u8, &[u8])],
) -> Vec<u8> {
    let mut cmd_body = Vec::new();
    for (tick, kind, payload) in commands {
        cmd_body.extend_from_slice(&(8 + payload.len() as i16).to_be_bytes());
        cmd_body.extend_from_slice(&[*kind, 0]);
        cmd_body.extend_from_slice(&tick.to_be_bytes());
        cmd_body.extend_from_slice(payload);
    }

    let thumb_w = M3Thumbnail::EXPECTED_WIDTH;
    let thumb_h = M3Thumbnail::EXPECTED_HEIGHT;
    let thumb_pixels = usize::from(thumb_w) * usize::from(thumb_h) * 4;
    let thumb_hdr_len = 0xa34usize;
    let thumb_block_len = thumb_hdr_len + thumb_pixels;
    let thumb_off = M3RecordingHeader::FIXED_HEADER_SIZE;
    let init_off = thumb_off + thumb_block_len;
    let init_size = init_records.len() * M3MonsterInitializer::SIZE;
    let cmd_off = init_off + init_size;

    let mut out = vec![0u8; M3RecordingHeader::TAG_HEADER_SIZE + cmd_off];
    out[4..13].copy_from_slice(b"Synthetic");
    out[36..40].copy_from_slice(b"reco");
    out[40..44].copy_from_slice(b"synt");
    out[44..48].copy_from_slice(&(M3RecordingHeader::TAG_HEADER_SIZE as u32).to_be_bytes());
    out[60..64].copy_from_slice(b"mth2");

    let body = &mut out[M3RecordingHeader::TAG_HEADER_SIZE..];
    body[0..2].copy_from_slice(&3u16.to_be_bytes());
    body[4..8].copy_from_slice(&(cmd_off as u32).to_be_bytes());
    body[8..12].copy_from_slice(&722u32.to_be_bytes());
    body[0x0c..0x10].copy_from_slice(&(thumb_off as u32).to_be_bytes());
    body[0x10..0x14].copy_from_slice(&(thumb_block_len as u32).to_be_bytes());
    body[0x14..0x18].copy_from_slice(&(init_off as u32).to_be_bytes());
    body[0x18..0x1c].copy_from_slice(&(init_size as u32).to_be_bytes());
    body[0x24..0x26].copy_from_slice(&2i16.to_be_bytes());
    body[0x26..0x28].copy_from_slice(&13i16.to_be_bytes());
    body[0x30..0x34].copy_from_slice(b"02ci");

    body[M3RecordingHeader::PLAYERS_COUNT_OFFSET..M3RecordingHeader::PLAYERS_COUNT_OFFSET + 2]
        .copy_from_slice(&3i16.to_be_bytes());
    for (slot, (team, name)) in [(0i16, b"Light" as &[u8]), (1, b"Dark"), (2, b"Neutral")]
        .into_iter()
        .enumerate()
    {
        let p = M3RecordingHeader::PLAYERS_OFFSET + slot * M3PlayerInfo::SIZE;
        body[p..p + 2].copy_from_slice(&team.to_be_bytes());
        body[p + M3PlayerInfo::NAME_OFFSET..p + M3PlayerInfo::NAME_OFFSET + name.len()]
            .copy_from_slice(name);
    }

    body[thumb_off..thumb_off + 2].copy_from_slice(&thumb_w.to_be_bytes());
    body[thumb_off + 2..thumb_off + 4].copy_from_slice(&thumb_h.to_be_bytes());
    for px in body[thumb_off + thumb_hdr_len..thumb_off + thumb_block_len]
        .as_chunks_mut::<4>()
        .0
    {
        px.copy_from_slice(&[0xff, 0x11, 0x22, 0x33]);
    }

    for (i, rec) in init_records.iter().enumerate() {
        let start = init_off + i * M3MonsterInitializer::SIZE;
        body[start..start + M3MonsterInitializer::SIZE].copy_from_slice(rec);
    }

    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&(cmd_body.len() as i16).to_be_bytes());
    out.extend_from_slice(&(commands.len() as i16).to_be_bytes());
    out.extend_from_slice(&cmd_body);
    out
}

#[test]
fn synthetic_m3_film_parses_and_rejects_malformed() {
    let mut init = [0u8; M3MonsterInitializer::SIZE];
    init[0x04..0x08].copy_from_slice(&0u32.to_be_bytes());
    init[0x08..0x0c].copy_from_slice(b"alri");
    init[0x0c..0x10].copy_from_slice(b"alri");
    init[0x10] = 5;
    init[0x54..0x59].copy_from_slice(b"Alric");

    let sync_payload = [0u8; 12];
    let mut move_payload = Vec::new();
    move_payload.extend_from_slice(&0x0008u16.to_be_bytes());
    move_payload.extend_from_slice(&0i16.to_be_bytes());
    move_payload.extend_from_slice(&0x4000u16.to_be_bytes());
    move_payload.extend_from_slice(&0u16.to_be_bytes());
    move_payload.extend_from_slice(&1u16.to_be_bytes());
    move_payload.extend_from_slice(&0x27a2u16.to_be_bytes());
    move_payload.extend_from_slice(&1u16.to_be_bytes());
    move_payload.extend_from_slice(&0x0001_0000i32.to_be_bytes());
    move_payload.extend_from_slice(&0x0002_0000i32.to_be_bytes());

    let bytes = synthetic_m3_film(
        &[init],
        &[
            (171, CommandType::Sync.to_u8(), &sync_payload),
            (342, CommandType::Sync.to_u8(), &sync_payload),
            (520, CommandType::Movement.to_u8(), &move_payload),
        ],
    );
    assert!(M3RecordingHeader::is_m3_film(&bytes));
    assert!(mandrake_rec::Recording::from_bytes(&bytes).is_err());

    let rec = M3Recording::from_bytes(&bytes).unwrap();
    assert_eq!(rec.header.name, "Synthetic");
    assert_eq!(rec.header.mesh_tag_id, FourCC(*b"02ci"));
    let names: Vec<&str> = rec.header.players.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Light", "Dark", "Neutral"]);
    assert_eq!(rec.header.monster_initializers.len(), 1);
    assert_eq!(
        rec.header.monster_initializers[0].unit_tag,
        FourCC(*b"alri")
    );
    assert_eq!(rec.header.monster_initializers[0].name, "Alric");

    let thumb = rec.header.thumbnail.as_ref().unwrap();
    assert_eq!((thumb.width, thumb.height), (320, 240));
    assert_eq!(thumb.argb.len(), 320 * 240 * 4);
    assert_eq!(&thumb.to_rgba()[0..4], &[0x11, 0x22, 0x33, 0xff]);

    assert_eq!(rec.total_command_count(), 3);
    let counts = rec.command_count_by_type();
    assert_eq!(counts.get(&CommandType::Sync), Some(&2));
    assert_eq!(counts.get(&CommandType::Movement), Some(&1));

    let mv = rec
        .iter_commands()
        .find(|c| c.command_type == CommandType::Movement)
        .unwrap();
    if let CommandPayload::Movement(m) = &mv.payload {
        assert_eq!(m.unit_ids, vec![0x27a2]);
        assert_eq!(m.waypoints.len(), 1);
    } else {
        panic!("expected Movement payload");
    }

    assert!(M3Recording::from_bytes(&[0u8; 32]).is_err());
    let mut bad_init = bytes.clone();
    bad_init[64 + 0x18..64 + 0x1c].copy_from_slice(&103u32.to_be_bytes());
    assert!(M3Recording::from_bytes(&bad_init).is_err());
}
