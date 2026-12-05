mod filterbank;
mod huffman;
mod syntax;
mod tables;

use crate::MovError;
use crate::bits::BitReader;
use crate::container::AudioTrackInfo;

use filterbank::ChannelFilterbank;
use syntax::{IcsInfo, NoiseRng, apply_pns_single, apply_stereo_tools, apply_tns, decode_ics};
use tables::{SAMPLE_RATES, rate_index_from_hz};

const ID_SCE: u32 = 0;
const ID_CPE: u32 = 1;
const ID_DSE: u32 = 4;
const ID_FIL: u32 = 6;
const ID_END: u32 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioSpecificConfig {
    pub sample_rate: u32,
    pub rate_index: usize,
    pub channels: u8,
}

impl AudioSpecificConfig {
    pub fn parse(data: &[u8]) -> Result<Self, MovError> {
        if data.len() < 2 {
            return Err(MovError::BadFormat("missing AudioSpecificConfig"));
        }
        let mut reader = BitReader::new(data);

        let mut object_type = reader.read_bits(5)?;
        if object_type == 31 {
            object_type = 32 + reader.read_bits(6)?;
        }
        if object_type != 2 {
            return Err(MovError::Unsupported("non-AAC-LC audio object type"));
        }

        let freq_index = reader.read_bits(4)? as usize;
        let (sample_rate, rate_index) = match freq_index {
            0..=12 => (SAMPLE_RATES[freq_index], freq_index.min(11)),
            15 => {
                let hz = reader.read_bits(24)?;
                if hz == 0 {
                    return Err(MovError::Corrupt("zero AAC sample rate"));
                }
                (hz, rate_index_from_hz(hz))
            }
            _ => {
                return Err(MovError::Unsupported(
                    "reserved AAC sampling frequency index",
                ));
            }
        };

        let channel_config = reader.read_bits(4)?;
        let channels = match channel_config {
            1 => 1u8,
            2 => 2u8,
            _ => return Err(MovError::Unsupported("AAC channel configuration")),
        };

        let frame_length_flag = reader.read_bit()?;
        if frame_length_flag {
            return Err(MovError::Unsupported("960-sample AAC frame length"));
        }
        let depends_on_core_coder = reader.read_bit()?;
        if depends_on_core_coder {
            reader.skip_bits(14)?;
        }
        let extension_flag = reader.read_bit()?;
        if extension_flag {
            return Err(MovError::Unsupported("AAC GASpecificConfig extension"));
        }

        if reader.remaining_bits() >= 17 && reader.peek_bits(11)? == 0x2b7 {
            reader.skip_bits(11)?;
            let ext_object_type = reader.read_bits(5)?;
            if ext_object_type == 5 && reader.read_bit()? {
                return Err(MovError::Unsupported("HE-AAC SBR extension"));
            }
        }

        Ok(Self {
            sample_rate,
            rate_index,
            channels,
        })
    }
}

struct AacState {
    rate_index: usize,
    channels: u8,
    filterbanks: [ChannelFilterbank; 2],
    rng: NoiseRng,
}

enum DecoderKind {
    PcmRawU8,
    PcmBeI16,
    PcmLeI16,
    Aac(Box<AacState>),
}

pub struct AudioDecoder {
    sample_rate: u32,
    channels: u8,
    kind: DecoderKind,
}

impl AudioDecoder {
    pub fn validate(track: &AudioTrackInfo) -> Result<(), MovError> {
        match &track.codec {
            b"raw " | b"twos" | b"sowt" => {
                if track.sample_rate == 0 {
                    return Err(MovError::Corrupt("zero PCM sample rate"));
                }
                if track.channels == 0 || track.channels > 2 {
                    return Err(MovError::Unsupported("PCM channel count"));
                }
                Ok(())
            }
            b"mp4a" => {
                AudioSpecificConfig::parse(&track.esds_config)?;
                Ok(())
            }
            _ => Err(MovError::Unsupported("audio codec")),
        }
    }

    pub fn new(track: &AudioTrackInfo) -> Result<Self, MovError> {
        match &track.codec {
            b"raw " => Self::new_pcm(track, DecoderKind::PcmRawU8),
            b"twos" => Self::new_pcm(track, DecoderKind::PcmBeI16),
            b"sowt" => Self::new_pcm(track, DecoderKind::PcmLeI16),
            b"mp4a" => {
                let cfg = AudioSpecificConfig::parse(&track.esds_config)?;
                Ok(Self {
                    sample_rate: cfg.sample_rate,
                    channels: cfg.channels,
                    kind: DecoderKind::Aac(Box::new(AacState {
                        rate_index: cfg.rate_index,
                        channels: cfg.channels,
                        filterbanks: [ChannelFilterbank::new(), ChannelFilterbank::new()],
                        rng: NoiseRng::new(),
                    })),
                })
            }
            _ => Err(MovError::Unsupported("audio codec")),
        }
    }

    fn new_pcm(track: &AudioTrackInfo, kind: DecoderKind) -> Result<Self, MovError> {
        if track.sample_rate == 0 {
            return Err(MovError::Corrupt("zero PCM sample rate"));
        }
        if track.channels == 0 || track.channels > 2 {
            return Err(MovError::Unsupported("PCM channel count"));
        }
        Ok(Self {
            sample_rate: track.sample_rate,
            channels: track.channels,
            kind,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> u8 {
        self.channels
    }

    pub fn decode_frame(&mut self, sample: &[u8], out_pcm: &mut Vec<i16>) -> Result<(), MovError> {
        out_pcm.clear();
        self.decode_frame_append(sample, out_pcm)
    }

    pub fn decode_frame_append(
        &mut self,
        sample: &[u8],
        out_pcm: &mut Vec<i16>,
    ) -> Result<(), MovError> {
        match &mut self.kind {
            DecoderKind::PcmRawU8 => {
                out_pcm.reserve(sample.len());
                for &b in sample {
                    out_pcm.push((i16::from(b) - 128) << 8);
                }
                Ok(())
            }
            DecoderKind::PcmBeI16 => {
                let (pairs, rem) = sample.as_chunks::<2>();
                if !rem.is_empty() {
                    return Err(MovError::Truncated("twos PCM sample"));
                }
                out_pcm.reserve(pairs.len());
                for &pair in pairs {
                    out_pcm.push(i16::from_be_bytes(pair));
                }
                Ok(())
            }
            DecoderKind::PcmLeI16 => {
                let (pairs, rem) = sample.as_chunks::<2>();
                if !rem.is_empty() {
                    return Err(MovError::Truncated("sowt PCM sample"));
                }
                out_pcm.reserve(pairs.len());
                for &pair in pairs {
                    out_pcm.push(i16::from_le_bytes(pair));
                }
                Ok(())
            }
            DecoderKind::Aac(state) => decode_aac_frame(state, sample, out_pcm),
        }
    }
}

fn decode_aac_frame(
    state: &mut AacState,
    sample: &[u8],
    out_pcm: &mut Vec<i16>,
) -> Result<(), MovError> {
    if sample.is_empty() {
        return Err(MovError::Truncated("empty AAC frame"));
    }
    let mut reader = BitReader::new(sample);
    let mut pcm_channels = [[0.0f32; 1024]; 2];
    let mut decoded_channels = 0usize;
    let target_channels = usize::from(state.channels);

    loop {
        let id = reader.read_bits(3)?;
        match id {
            ID_SCE => {
                let _tag = reader.read_bits(4)?;
                if decoded_channels >= target_channels {
                    return Err(MovError::Corrupt("AAC frame exceeds configured channels"));
                }
                let mut ch = decode_ics(&mut reader, state.rate_index, None)?;
                apply_pns_single(&mut ch, &mut state.rng);
                apply_tns(&mut ch, state.rate_index);
                state.filterbanks[decoded_channels].synthesize(
                    &ch.spec,
                    ch.ics.window_sequence,
                    ch.ics.window_shape,
                    &mut pcm_channels[decoded_channels],
                );
                decoded_channels += 1;
            }
            ID_CPE => {
                let _tag = reader.read_bits(4)?;
                if decoded_channels + 2 > target_channels {
                    return Err(MovError::Corrupt("AAC CPE exceeds configured channels"));
                }
                let common_window = reader.read_bit()?;
                let (mut left, mut right) = if common_window {
                    let shared_ics = IcsInfo::parse(&mut reader, state.rate_index)?;
                    let ms_mask_present = reader.read_bits(2)? as u8;
                    if ms_mask_present == 3 {
                        return Err(MovError::Corrupt("reserved ms_mask_present"));
                    }
                    let mut ms_used = [[false; 51]; 8];
                    if ms_mask_present == 1 {
                        for row in ms_used.iter_mut().take(shared_ics.num_window_groups) {
                            for slot in row.iter_mut().take(shared_ics.max_sfb) {
                                *slot = reader.read_bit()?;
                            }
                        }
                    }
                    let mut left =
                        decode_ics(&mut reader, state.rate_index, Some(shared_ics.clone()))?;
                    let mut right = decode_ics(&mut reader, state.rate_index, Some(shared_ics))?;
                    apply_stereo_tools(
                        &mut left,
                        &mut right,
                        ms_mask_present,
                        &ms_used,
                        &mut state.rng,
                    );
                    (left, right)
                } else {
                    let mut left = decode_ics(&mut reader, state.rate_index, None)?;
                    let mut right = decode_ics(&mut reader, state.rate_index, None)?;
                    apply_pns_single(&mut left, &mut state.rng);
                    apply_pns_single(&mut right, &mut state.rng);
                    (left, right)
                };

                apply_tns(&mut left, state.rate_index);
                apply_tns(&mut right, state.rate_index);

                state.filterbanks[decoded_channels].synthesize(
                    &left.spec,
                    left.ics.window_sequence,
                    left.ics.window_shape,
                    &mut pcm_channels[decoded_channels],
                );
                state.filterbanks[decoded_channels + 1].synthesize(
                    &right.spec,
                    right.ics.window_sequence,
                    right.ics.window_shape,
                    &mut pcm_channels[decoded_channels + 1],
                );
                decoded_channels += 2;
            }
            ID_DSE => {
                let _tag = reader.read_bits(4)?;
                let align = reader.read_bit()?;
                let mut count = reader.read_bits(8)? as usize;
                if count == 255 {
                    count += reader.read_bits(8)? as usize;
                }
                if align {
                    reader.byte_align();
                }
                reader.skip_bits(count * 8)?;
            }
            ID_FIL => {
                let mut count = reader.read_bits(4)? as usize;
                if count == 15 {
                    count = 14 + reader.read_bits(8)? as usize;
                }
                reader.skip_bits(count * 8)?;
            }
            ID_END => break,
            _ => return Err(MovError::Unsupported("AAC syntactic element")),
        }
    }

    if decoded_channels == 0 {
        return Err(MovError::Corrupt("AAC frame contains no audio elements"));
    }

    out_pcm.reserve(1024 * target_channels);
    if target_channels == 1 {
        for &s in &pcm_channels[0] {
            out_pcm.push(float_to_i16(s));
        }
    } else if decoded_channels == 1 {
        for &s in &pcm_channels[0] {
            let v = float_to_i16(s);
            out_pcm.push(v);
            out_pcm.push(v);
        }
    } else {
        for i in 0..1024 {
            out_pcm.push(float_to_i16(pcm_channels[0][i]));
            out_pcm.push(float_to_i16(pcm_channels[1][i]));
        }
    }

    Ok(())
}

#[inline]
fn float_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    sample.round().clamp(-32768.0, 32767.0) as i16
}
