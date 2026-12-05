use mandrake_mov::mp4v::VideoDecoder;
use mandrake_mov::{Mov, MovError, VideoTrackInfo};

struct BitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bits: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            cur: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, val: u32, n: u32) {
        for i in (0..n).rev() {
            let bit = ((val >> i) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.bits += 1;
            if self.bits == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits = 0;
            }
        }
    }

    fn write_start_code(&mut self, code: u8) {
        assert_eq!(self.bits, 0);
        self.bytes.extend_from_slice(&[0x00, 0x00, 0x01, code]);
    }

    fn finish_stuffing(&mut self) {
        self.write_bits(0, 1);
        while self.bits != 0 {
            self.write_bits(1, 1);
        }
    }

    fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

fn build_simple_vol(width: u32, height: u32, mpeg_quant: bool) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write_start_code(0x20);
    w.write_bits(0, 1);
    w.write_bits(1, 8);
    w.write_bits(0, 1);
    w.write_bits(1, 4);
    w.write_bits(0, 1);
    w.write_bits(0, 2);
    w.write_bits(1, 1);
    w.write_bits(30, 16);
    w.write_bits(1, 1);
    w.write_bits(0, 1);
    w.write_bits(1, 1);
    w.write_bits(width, 13);
    w.write_bits(1, 1);
    w.write_bits(height, 13);
    w.write_bits(1, 1);
    w.write_bits(0, 1);
    w.write_bits(1, 1);
    w.write_bits(0, 1);
    w.write_bits(0, 1);
    w.write_bits(u32::from(mpeg_quant), 1);
    if mpeg_quant {
        w.write_bits(0, 1);
        w.write_bits(0, 1);
    }
    w.write_bits(1, 1);
    w.write_bits(1, 1);
    w.write_bits(0, 1);
    w.write_bits(0, 1);
    w.finish_stuffing();
    w.into_bytes()
}

fn synthetic_track(width: u32, height: u32, esds_config: Vec<u8>) -> VideoTrackInfo {
    VideoTrackInfo {
        track_id: 1,
        codec: *b"mp4v",
        width,
        height,
        timescale: 30,
        duration: 30,
        esds_config,
        samples: Vec::new(),
    }
}

#[test]
fn decodes_synthetic_ivop_pvop_and_uncoded_nvop() {
    let vol = build_simple_vol(16, 16, false);
    let track = synthetic_track(16, 16, vol);
    let mut dec = VideoDecoder::new(&track).unwrap();

    let mut iw = BitWriter::new();
    iw.write_start_code(0xB6);
    iw.write_bits(0, 2);
    iw.write_bits(0, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 5);
    iw.write_bits(1, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 3);
    iw.write_bits(4, 5);
    iw.write_bits(0b1, 1);
    iw.write_bits(0, 1);
    iw.write_bits(0b0011, 4);
    for _ in 0..4 {
        iw.write_bits(0b011, 3);
    }
    for _ in 0..2 {
        iw.write_bits(0b11, 2);
    }
    iw.finish_stuffing();

    let mut rgba_i = Vec::new();
    dec.decode_frame(&iw.into_bytes(), &mut rgba_i).unwrap();
    assert_eq!(rgba_i.len(), 16 * 16 * 4);
    for px in rgba_i.as_chunks::<4>().0 {
        assert!((i32::from(px[0]) - 130).abs() <= 2);
        assert_eq!(px[0], px[1]);
        assert_eq!(px[1], px[2]);
        assert_eq!(px[3], 255);
    }

    let mut pw = BitWriter::new();
    pw.write_start_code(0xB6);
    pw.write_bits(1, 2);
    pw.write_bits(0, 1);
    pw.write_bits(1, 1);
    pw.write_bits(1, 5);
    pw.write_bits(1, 1);
    pw.write_bits(1, 1);
    pw.write_bits(0, 1);
    pw.write_bits(0, 3);
    pw.write_bits(4, 5);
    pw.write_bits(1, 3);
    pw.write_bits(1, 1);
    pw.finish_stuffing();

    let mut rgba_p = Vec::new();
    dec.decode_frame(&pw.into_bytes(), &mut rgba_p).unwrap();
    assert_eq!(rgba_p, rgba_i);

    let mut nw = BitWriter::new();
    nw.write_start_code(0xB6);
    nw.write_bits(1, 2);
    nw.write_bits(0, 1);
    nw.write_bits(1, 1);
    nw.write_bits(2, 5);
    nw.write_bits(1, 1);
    nw.write_bits(0, 1);
    nw.finish_stuffing();

    let mut rgba_n = Vec::new();
    dec.decode_frame(&nw.into_bytes(), &mut rgba_n).unwrap();
    assert_eq!(rgba_n, rgba_i);
}

#[test]
fn decodes_synthetic_mpeg_quant_with_inline_vol() {
    let track = synthetic_track(16, 16, Vec::new());
    let mut dec = VideoDecoder::new(&track).unwrap();

    let mut sample = build_simple_vol(16, 16, true);
    let mut iw = BitWriter::new();
    iw.write_start_code(0xB6);
    iw.write_bits(0, 2);
    iw.write_bits(0, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 5);
    iw.write_bits(1, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 3);
    iw.write_bits(8, 5);
    iw.write_bits(0b1, 1);
    iw.write_bits(0, 1);
    iw.write_bits(0b0011, 4);
    for _ in 0..4 {
        iw.write_bits(0b011, 3);
    }
    for _ in 0..2 {
        iw.write_bits(0b11, 2);
    }
    iw.finish_stuffing();
    sample.extend_from_slice(&iw.into_bytes());

    let mut rgba = Vec::new();
    dec.decode_frame(&sample, &mut rgba).unwrap();
    assert_eq!(rgba.len(), 16 * 16 * 4);
    assert_eq!(rgba[3], 255);
}

#[test]
fn decodes_non_multiple_of_16_dimensions_and_inter4v() {
    let vol = build_simple_vol(20, 12, false);
    let mut dec = VideoDecoder::new(&synthetic_track(20, 12, vol)).unwrap();

    let mut iw = BitWriter::new();
    iw.write_start_code(0xB6);
    iw.write_bits(0, 2);
    iw.write_bits(0, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 5);
    iw.write_bits(1, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 3);
    iw.write_bits(4, 5);
    for _ in 0..2 {
        iw.write_bits(0b1, 1);
        iw.write_bits(1, 1);
        iw.write_bits(0b0011, 4);
        for _ in 0..4 {
            iw.write_bits(0b011, 3);
        }
        for _ in 0..2 {
            iw.write_bits(0b11, 2);
        }
    }
    iw.finish_stuffing();

    let mut rgba_i = Vec::new();
    dec.decode_frame(&iw.into_bytes(), &mut rgba_i).unwrap();
    assert_eq!(rgba_i.len(), 20 * 12 * 4);

    let mut pw = BitWriter::new();
    pw.write_start_code(0xB6);
    pw.write_bits(1, 2);
    pw.write_bits(0, 1);
    pw.write_bits(1, 1);
    pw.write_bits(1, 5);
    pw.write_bits(1, 1);
    pw.write_bits(1, 1);
    pw.write_bits(1, 1);
    pw.write_bits(7, 3);
    pw.write_bits(4, 5);
    pw.write_bits(1, 3);
    pw.write_bits(0, 1);
    pw.write_bits(0b010, 3);
    pw.write_bits(0b11, 2);
    pw.write_bits(0b010, 3);
    pw.write_bits(0b1, 1);
    pw.write_bits(0b0011, 4);
    pw.write_bits(0b1, 1);
    pw.write_bits(0b1, 1);
    pw.write_bits(0b010, 3);
    pw.write_bits(0b1, 1);
    pw.write_bits(0b011, 3);
    pw.write_bits(0, 1);
    pw.write_bits(0b00011, 5);
    pw.write_bits(0, 1);
    pw.write_bits(0b0011, 4);
    pw.finish_stuffing();

    let mut rgba_p = Vec::new();
    dec.decode_frame(&pw.into_bytes(), &mut rgba_p).unwrap();
    assert_eq!(rgba_p.len(), 20 * 12 * 4);
}

#[test]
fn rejects_unsupported_vol_features_cleanly() {
    fn vol_with_flags(
        verid: u32,
        interlaced: bool,
        sprite: u32,
        qpel: bool,
        data_part: bool,
    ) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.write_start_code(0x20);
        w.write_bits(0, 1);
        w.write_bits(1, 8);
        if verid != 1 {
            w.write_bits(1, 1);
            w.write_bits(verid, 4);
            w.write_bits(1, 3);
        } else {
            w.write_bits(0, 1);
        }
        w.write_bits(1, 4);
        w.write_bits(0, 1);
        w.write_bits(0, 2);
        w.write_bits(1, 1);
        w.write_bits(30, 16);
        w.write_bits(1, 1);
        w.write_bits(0, 1);
        w.write_bits(1, 1);
        w.write_bits(16, 13);
        w.write_bits(1, 1);
        w.write_bits(16, 13);
        w.write_bits(1, 1);
        w.write_bits(u32::from(interlaced), 1);
        w.write_bits(1, 1);
        w.write_bits(sprite, if verid == 1 { 1 } else { 2 });
        w.write_bits(0, 1);
        w.write_bits(0, 1);
        if verid != 1 {
            w.write_bits(u32::from(qpel), 1);
        }
        w.write_bits(1, 1);
        w.write_bits(1, 1);
        w.write_bits(u32::from(data_part), 1);
        if verid != 1 {
            w.write_bits(0, 1);
            w.write_bits(0, 1);
        }
        w.write_bits(0, 1);
        w.finish_stuffing();
        w.into_bytes()
    }

    for (name, esds) in [
        ("interlaced", vol_with_flags(1, true, 0, false, false)),
        ("gmc", vol_with_flags(2, false, 2, false, false)),
        ("qpel", vol_with_flags(2, false, 0, true, false)),
        ("data_part", vol_with_flags(1, false, 0, false, true)),
    ] {
        let res = VideoDecoder::new(&synthetic_track(16, 16, esds));
        assert!(
            matches!(res, Err(MovError::Unsupported(_))),
            "{name} should return Unsupported"
        );
    }
}

#[test]
fn rejects_unsupported_codecs_and_malformed_samples_without_panic() {
    let mut bad_codec = synthetic_track(16, 16, Vec::new());
    bad_codec.codec = *b"avc1";
    assert!(matches!(
        VideoDecoder::new(&bad_codec),
        Err(MovError::Unsupported(_))
    ));

    let vol = build_simple_vol(16, 16, false);
    let mut dec = VideoDecoder::new(&synthetic_track(16, 16, vol)).unwrap();
    let mut out = Vec::new();
    assert!(dec.decode_frame(&[], &mut out).is_err());
    assert!(dec.decode_frame(&[0, 0, 1, 0xB6], &mut out).is_err());
    assert!(
        dec.decode_frame(&[0, 0, 1, 0xB6, 0xFF, 0xFF, 0xFF], &mut out)
            .is_err()
    );
    assert!(matches!(
        dec.decode_frame(&[0, 0, 1, 0xB6, 0b1001_0000, 0b0110_0000], &mut out),
        Err(MovError::Unsupported(_))
    ));
}

fn build_intra_vop_16x16_grid(mb_count: usize, quant: u32) -> Vec<u8> {
    let mut iw = BitWriter::new();
    iw.write_start_code(0xB6);
    iw.write_bits(0, 2);
    iw.write_bits(0, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 5);
    iw.write_bits(1, 1);
    iw.write_bits(1, 1);
    iw.write_bits(0, 3);
    iw.write_bits(quant, 5);
    for _ in 0..mb_count {
        iw.write_bits(0b1, 1);
        iw.write_bits(0, 1);
        iw.write_bits(0b0011, 4);
        for _ in 0..4 {
            iw.write_bits(0b011, 3);
        }
        for _ in 0..2 {
            iw.write_bits(0b11, 2);
        }
    }
    iw.finish_stuffing();
    iw.into_bytes()
}

struct SyntheticAudio<'a> {
    codec: &'a [u8; 4],
    rate: u32,
    channels: u8,
    esds: &'a [u8],
    samples: &'a [&'a [u8]],
}

fn build_synthetic_mov(
    video_codec: &[u8; 4],
    stsd_w: u16,
    stsd_h: u16,
    video_esds: &[u8],
    video_samples: &[&[u8]],
    audio: Option<SyntheticAudio<'_>>,
) -> Vec<u8> {
    let atom = |fourcc: &[u8; 4], body: &[u8]| {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(body);
        out
    };
    let full_atom = |fourcc: &[u8; 4], body: &[u8]| {
        let mut payload = Vec::with_capacity(4 + body.len());
        payload.extend_from_slice(&[0u8; 4]);
        payload.extend_from_slice(body);
        atom(fourcc, &payload)
    };
    let make_esds = |dsi: &[u8]| {
        let mut dec_spec = vec![0x05, dsi.len() as u8];
        dec_spec.extend_from_slice(dsi);
        let mut dec_cfg_body = vec![0x20, 0x11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        dec_cfg_body.extend_from_slice(&dec_spec);
        let mut dec_cfg = vec![0x04, dec_cfg_body.len() as u8];
        dec_cfg.extend_from_slice(&dec_cfg_body);
        let mut es_body = vec![0x00, 0x01, 0x00];
        es_body.extend_from_slice(&dec_cfg);
        let mut es = vec![0x03, es_body.len() as u8];
        es.extend_from_slice(&es_body);
        full_atom(b"esds", &es)
    };

    let mut mdat_body = Vec::new();
    let mut video_offsets = Vec::new();
    let mut video_sizes = Vec::new();
    for s in video_samples {
        video_offsets.push((8 + mdat_body.len()) as u32);
        video_sizes.push(s.len() as u32);
        mdat_body.extend_from_slice(s);
    }

    let mut audio_offsets = Vec::new();
    let mut audio_sizes = Vec::new();
    if let Some(ref a) = audio {
        for s in a.samples {
            audio_offsets.push((8 + mdat_body.len()) as u32);
            audio_sizes.push(s.len() as u32);
            mdat_body.extend_from_slice(s);
        }
    }
    let mdat = atom(b"mdat", &mdat_body);

    let mut mvhd_body = vec![0u8; 96];
    mvhd_body[8..12].copy_from_slice(&1000u32.to_be_bytes());
    mvhd_body[12..16].copy_from_slice(&100u32.to_be_bytes());
    let mvhd = full_atom(b"mvhd", &mvhd_body);

    let build_track = |track_id: u32,
                       w: u16,
                       h: u16,
                       timescale: u32,
                       handler: &[u8; 4],
                       stsd: Vec<u8>,
                       sample_delta: u32,
                       offsets: &[u32],
                       sizes: &[u32]| {
        let mut tkhd_body = vec![0u8; 80];
        tkhd_body[8..12].copy_from_slice(&track_id.to_be_bytes());
        tkhd_body[72..76].copy_from_slice(&(u32::from(w) << 16).to_be_bytes());
        tkhd_body[76..80].copy_from_slice(&(u32::from(h) << 16).to_be_bytes());
        let tkhd = full_atom(b"tkhd", &tkhd_body);

        let mut mdhd_body = vec![0u8; 20];
        mdhd_body[8..12].copy_from_slice(&timescale.to_be_bytes());
        mdhd_body[12..16].copy_from_slice(&(sizes.len() as u32 * sample_delta).to_be_bytes());
        let mdhd = full_atom(b"mdhd", &mdhd_body);

        let mut hdlr_body = vec![0u8; 20];
        hdlr_body[0..4].copy_from_slice(b"mhlr");
        hdlr_body[4..8].copy_from_slice(handler);
        let hdlr = full_atom(b"hdlr", &hdlr_body);

        let mut stts_body = Vec::new();
        stts_body.extend_from_slice(&1u32.to_be_bytes());
        stts_body.extend_from_slice(&(sizes.len() as u32).to_be_bytes());
        stts_body.extend_from_slice(&sample_delta.to_be_bytes());
        let stts = full_atom(b"stts", &stts_body);

        let mut stsc_body = Vec::new();
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        let stsc = full_atom(b"stsc", &stsc_body);

        let mut stsz_body = Vec::new();
        stsz_body.extend_from_slice(&0u32.to_be_bytes());
        stsz_body.extend_from_slice(&(sizes.len() as u32).to_be_bytes());
        for &sz in sizes {
            stsz_body.extend_from_slice(&sz.to_be_bytes());
        }
        let stsz = full_atom(b"stsz", &stsz_body);

        let mut stco_body = Vec::new();
        stco_body.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for &off in offsets {
            stco_body.extend_from_slice(&off.to_be_bytes());
        }
        let stco = full_atom(b"stco", &stco_body);

        let mut stbl_body = Vec::new();
        for t in [stsd, stts, stsc, stsz, stco] {
            stbl_body.extend_from_slice(&t);
        }
        let minf = atom(b"minf", &atom(b"stbl", &stbl_body));
        let mut mdia_body = Vec::new();
        mdia_body.extend_from_slice(&mdhd);
        mdia_body.extend_from_slice(&hdlr);
        mdia_body.extend_from_slice(&minf);
        let mut trak_body = Vec::new();
        trak_body.extend_from_slice(&tkhd);
        trak_body.extend_from_slice(&atom(b"mdia", &mdia_body));
        atom(b"trak", &trak_body)
    };

    let v_children = if video_esds.is_empty() {
        Vec::new()
    } else {
        make_esds(video_esds)
    };
    let mut v_entry = vec![0u8; 86];
    v_entry[0..4].copy_from_slice(&((86 + v_children.len()) as u32).to_be_bytes());
    v_entry[4..8].copy_from_slice(video_codec);
    v_entry[32..34].copy_from_slice(&stsd_w.to_be_bytes());
    v_entry[34..36].copy_from_slice(&stsd_h.to_be_bytes());
    v_entry.extend_from_slice(&v_children);
    let mut v_stsd_body = Vec::new();
    v_stsd_body.extend_from_slice(&1u32.to_be_bytes());
    v_stsd_body.extend_from_slice(&v_entry);
    let v_stsd = full_atom(b"stsd", &v_stsd_body);

    let video_trak = build_track(
        1,
        stsd_w,
        stsd_h,
        30,
        b"vide",
        v_stsd,
        1,
        &video_offsets,
        &video_sizes,
    );

    let mut moov_body = Vec::new();
    moov_body.extend_from_slice(&mvhd);
    moov_body.extend_from_slice(&video_trak);

    if let Some(a) = audio {
        let a_children = if a.esds.is_empty() {
            Vec::new()
        } else {
            make_esds(a.esds)
        };
        let mut a_entry = vec![0u8; 36];
        a_entry[0..4].copy_from_slice(&((36 + a_children.len()) as u32).to_be_bytes());
        a_entry[4..8].copy_from_slice(a.codec);
        a_entry[24..26].copy_from_slice(&u16::from(a.channels).to_be_bytes());
        a_entry[26..28].copy_from_slice(&16u16.to_be_bytes());
        a_entry[32..36].copy_from_slice(&(a.rate << 16).to_be_bytes());
        a_entry.extend_from_slice(&a_children);
        let mut a_stsd_body = Vec::new();
        a_stsd_body.extend_from_slice(&1u32.to_be_bytes());
        a_stsd_body.extend_from_slice(&a_entry);
        let a_stsd = full_atom(b"stsd", &a_stsd_body);
        let audio_trak = build_track(
            2,
            0,
            0,
            a.rate,
            b"soun",
            a_stsd,
            1024,
            &audio_offsets,
            &audio_sizes,
        );
        moov_body.extend_from_slice(&audio_trak);
    }

    let mut file = mdat;
    file.extend_from_slice(&atom(b"moov", &moov_body));
    file
}

#[test]
fn reconciles_esds_vol_dims_into_mov_header() {
    let vol_32x24 = build_simple_vol(32, 24, false);
    let ivop = build_intra_vop_16x16_grid(4, 4);
    let bytes = build_synthetic_mov(b"mp4v", 16, 16, &vol_32x24, &[&ivop], None);

    let mov = Mov::open(&bytes).unwrap();
    assert_eq!((mov.header().width, mov.header().height), (32, 24));
    mov.validate_codecs().unwrap();

    let mut dec = mov.decoder().unwrap();
    let mut rgba = Vec::new();
    dec.next_frame_into(&mut rgba).unwrap().unwrap();
    assert_eq!(rgba.len(), 32 * 24 * 4);
}

#[test]
fn rejects_midstream_inline_vol_resize_and_zero_dims() {
    let vol_16 = build_simple_vol(16, 16, false);
    let mut dec = VideoDecoder::new(&synthetic_track(16, 16, vol_16)).unwrap();

    let mut resize_sample = build_simple_vol(32, 32, false);
    resize_sample.extend_from_slice(&build_intra_vop_16x16_grid(4, 4));
    let mut out = Vec::new();
    assert!(matches!(
        dec.decode_frame(&resize_sample, &mut out),
        Err(MovError::Unsupported(_))
    ));

    let mut zero_sample = build_simple_vol(0, 16, false);
    zero_sample.extend_from_slice(&build_intra_vop_16x16_grid(1, 4));
    assert!(matches!(
        dec.decode_frame(&zero_sample, &mut out),
        Err(MovError::Corrupt(_))
    ));

    let mut same_sample = build_simple_vol(16, 16, false);
    same_sample.extend_from_slice(&build_intra_vop_16x16_grid(1, 4));
    dec.decode_frame(&same_sample, &mut out).unwrap();
    assert_eq!(out.len(), 16 * 16 * 4);
}

#[test]
fn validate_codecs_and_next_frame_into_match_next_frame() {
    let vol = build_simple_vol(16, 16, false);
    let frame0 = build_intra_vop_16x16_grid(1, 4);
    let frame1 = build_intra_vop_16x16_grid(1, 8);
    let pcm_a = [0x01u8, 0x02, 0x03, 0x04];
    let pcm_b = [0x05u8, 0x06, 0x07, 0x08];
    let bytes = build_synthetic_mov(
        b"mp4v",
        16,
        16,
        &vol,
        &[&frame0, &frame1],
        Some(SyntheticAudio {
            codec: b"twos",
            rate: 48_000,
            channels: 1,
            esds: &[],
            samples: &[&pcm_a, &pcm_b],
        }),
    );

    let mov = Mov::open(&bytes).unwrap();
    mov.validate_codecs().unwrap();

    let mut dec_a = mov.decoder().unwrap();
    let mut dec_b = mov.decoder().unwrap();
    let mut reusable = Vec::with_capacity(16 * 16 * 4);
    let initial_ptr = reusable.as_ptr();
    let initial_cap = reusable.capacity();

    for expected_idx in 0..2u32 {
        let fa = dec_a.next_frame().unwrap().unwrap();
        let fb = dec_b.next_frame_into(&mut reusable).unwrap().unwrap();
        assert_eq!(fa.index, expected_idx);
        assert_eq!(fb.index, expected_idx);
        assert_eq!(fa.audio, fb.audio);
        assert_eq!(dec_a.rgba(), reusable.as_slice());
        assert_eq!(reusable.as_ptr(), initial_ptr);
        assert_eq!(reusable.capacity(), initial_cap);
    }
    assert!(dec_a.next_frame().unwrap().is_none());
    assert!(dec_b.next_frame_into(&mut reusable).unwrap().is_none());

    let bad_video = build_synthetic_mov(b"SVQ3", 16, 16, &[], &[&frame0], None);
    let bad_v_mov = Mov::open(&bad_video).unwrap();
    assert!(matches!(
        bad_v_mov.validate_codecs(),
        Err(MovError::Unsupported(_))
    ));

    let bad_audio = build_synthetic_mov(
        b"mp4v",
        16,
        16,
        &vol,
        &[&frame0],
        Some(SyntheticAudio {
            codec: b"alaw",
            rate: 22_050,
            channels: 1,
            esds: &[],
            samples: &[&pcm_a],
        }),
    );
    let bad_a_mov = Mov::open(&bad_audio).unwrap();
    assert!(matches!(
        bad_a_mov.validate_codecs(),
        Err(MovError::Unsupported(_))
    ));
}
