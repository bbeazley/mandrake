use mandrake_mov::aac::{AudioDecoder, AudioSpecificConfig};
use mandrake_mov::{AudioTrackInfo, MovError};

fn dummy_track(codec: [u8; 4], sample_rate: u32, channels: u8, esds: Vec<u8>) -> AudioTrackInfo {
    AudioTrackInfo {
        track_id: 2,
        codec,
        sample_rate,
        channels,
        sample_bits: 16,
        timescale: sample_rate,
        duration: 0,
        esds_config: esds,
        samples: Vec::new(),
    }
}

#[test]
fn decodes_uncompressed_pcm_formats() {
    let mut pcm = Vec::new();

    let mut raw_dec = AudioDecoder::new(&dummy_track(*b"raw ", 22_050, 1, Vec::new())).unwrap();
    assert_eq!(raw_dec.sample_rate(), 22_050);
    assert_eq!(raw_dec.channels(), 1);
    raw_dec.decode_frame(&[0, 128, 255, 64], &mut pcm).unwrap();
    assert_eq!(pcm, vec![-32768, 0, 32512, -16384]);

    let mut twos_dec = AudioDecoder::new(&dummy_track(*b"twos", 44_100, 2, Vec::new())).unwrap();
    assert_eq!(twos_dec.sample_rate(), 44_100);
    assert_eq!(twos_dec.channels(), 2);
    let be_bytes = [0x12, 0x34, 0xFF, 0xFE, 0x80, 0x00, 0x7F, 0xFF];
    twos_dec.decode_frame(&be_bytes, &mut pcm).unwrap();
    assert_eq!(pcm, vec![0x1234, -2, i16::MIN, i16::MAX]);
    assert!(matches!(
        twos_dec.decode_frame(&[0x12, 0x34, 0x56], &mut pcm),
        Err(MovError::Truncated(_))
    ));

    let mut sowt_dec = AudioDecoder::new(&dummy_track(*b"sowt", 48_000, 2, Vec::new())).unwrap();
    let le_bytes = [0x34, 0x12, 0xFE, 0xFF, 0x00, 0x80, 0xFF, 0x7F];
    sowt_dec.decode_frame(&le_bytes, &mut pcm).unwrap();
    assert_eq!(pcm, vec![0x1234, -2, i16::MIN, i16::MAX]);
    assert!(matches!(
        sowt_dec.decode_frame(&[0x34], &mut pcm),
        Err(MovError::Truncated(_))
    ));

    assert!(matches!(
        AudioDecoder::new(&dummy_track(*b"alaw", 8_000, 1, Vec::new())),
        Err(MovError::Unsupported(_))
    ));
    assert!(matches!(
        AudioDecoder::new(&dummy_track(*b"twos", 0, 2, Vec::new())),
        Err(MovError::Corrupt(_))
    ));
    assert!(matches!(
        AudioDecoder::new(&dummy_track(*b"sowt", 44_100, 6, Vec::new())),
        Err(MovError::Unsupported(_))
    ));
}

#[test]
fn parses_and_validates_audio_specific_config() {
    let cfg_22k = AudioSpecificConfig::parse(&[0x13, 0x90, 0x56, 0xe5, 0x00]).unwrap();
    assert_eq!(cfg_22k.sample_rate, 22_050);
    assert_eq!(cfg_22k.channels, 2);

    let cfg_44k = AudioSpecificConfig::parse(&[0x12, 0x10, 0x56, 0xe5, 0x00]).unwrap();
    assert_eq!(cfg_44k.sample_rate, 44_100);
    assert_eq!(cfg_44k.channels, 2);

    let cfg_mono_48k = AudioSpecificConfig::parse(&[0x11, 0x88]).unwrap();
    assert_eq!(cfg_mono_48k.sample_rate, 48_000);
    assert_eq!(cfg_mono_48k.channels, 1);

    let explicit_30k_mono = [0x17, 0x80, 0x3A, 0x98, 0x08];
    let cfg_exp = AudioSpecificConfig::parse(&explicit_30k_mono).unwrap();
    assert_eq!(cfg_exp.sample_rate, 30_000);
    assert_eq!(cfg_exp.channels, 1);

    assert!(matches!(
        AudioSpecificConfig::parse(&[]),
        Err(MovError::BadFormat(_))
    ));
    assert!(matches!(
        AudioSpecificConfig::parse(&[0x0A, 0x10]),
        Err(MovError::Unsupported(_))
    ));
    assert!(matches!(
        AudioSpecificConfig::parse(&[0x12, 0x14]),
        Err(MovError::Unsupported(_))
    ));
    assert!(matches!(
        AudioSpecificConfig::parse(&[0x12, 0x30]),
        Err(MovError::Unsupported(_))
    ));
    assert!(matches!(
        AudioSpecificConfig::parse(&[0x12, 0x10, 0x56, 0xe5, 0x80]),
        Err(MovError::Unsupported(_))
    ));
}

#[test]
fn decodes_minimal_silent_aac_frames_and_rejects_malformed_input() {
    let mono_silent = [0x00, 0x00, 0x00, 0x07];
    let mut mono_dec =
        AudioDecoder::new(&dummy_track(*b"mp4a", 48_000, 1, vec![0x11, 0x88])).unwrap();
    let mut pcm = Vec::new();
    mono_dec.decode_frame(&mono_silent, &mut pcm).unwrap();
    assert_eq!(pcm.len(), 1024);
    assert!(pcm.iter().all(|&s| s == 0));

    // ID_FIL(110) with count=15(1111) and esc=0(00000000) -> 14 fill bytes, then truncated
    let fil_esc_zero = [0xDE, 0x00, 0x00];
    assert!(matches!(
        mono_dec.decode_frame(&fil_esc_zero, &mut pcm),
        Err(MovError::Truncated(_))
    ));

    let mut stereo_dec =
        AudioDecoder::new(&dummy_track(*b"mp4a", 44_100, 2, vec![0x12, 0x10])).unwrap();
    assert!(stereo_dec.decode_frame(&[], &mut pcm).is_err());
    assert!(stereo_dec.decode_frame(&[0xE0], &mut pcm).is_err());
    assert!(stereo_dec.decode_frame(&[0xFF; 32], &mut pcm).is_err());

    let mut seed = 0x9E37_79B9u32;
    for len in [1usize, 2, 4, 8, 16, 64, 128] {
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *b = (seed >> 24) as u8;
        }
        let _ = stereo_dec.decode_frame(&buf, &mut pcm);
    }
}
