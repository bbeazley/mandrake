use crate::MovError;
use crate::bits::BitReader;

pub type FourCC = [u8; 4];

const MAX_NESTING_DEPTH: usize = 16;
const MAX_SAMPLE_COUNT: usize = 1_000_000;

const AAC_SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleEntry {
    pub offset: usize,
    pub size: usize,
    pub pts_ticks: u64,
    pub duration_ticks: u32,
    pub keyframe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoTrackInfo {
    pub track_id: u32,
    pub codec: FourCC,
    pub width: u32,
    pub height: u32,
    pub timescale: u32,
    pub duration: u64,
    pub esds_config: Vec<u8>,
    pub samples: Vec<SampleEntry>,
}

impl VideoTrackInfo {
    pub fn frame_count(&self) -> u32 {
        self.samples.len().min(u32::MAX as usize) as u32
    }

    pub fn frame_micros(&self) -> u32 {
        if self.samples.is_empty() || self.timescale == 0 {
            return 33_333;
        }
        let total_ticks: u128 = self
            .samples
            .iter()
            .map(|s| u128::from(s.duration_ticks))
            .sum();
        if total_ticks == 0 {
            return 33_333;
        }
        let denom = u128::from(self.timescale) * self.samples.len() as u128;
        let micros = (total_ticks * 1_000_000 + denom / 2) / denom;
        micros.clamp(1, u128::from(u32::MAX)) as u32
    }

    pub fn sample_data<'a>(&self, data: &'a [u8], index: usize) -> Option<&'a [u8]> {
        let entry = self.samples.get(index)?;
        data.get(entry.offset..entry.offset.checked_add(entry.size)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrackInfo {
    pub track_id: u32,
    pub codec: FourCC,
    pub sample_rate: u32,
    pub channels: u8,
    pub sample_bits: u16,
    pub timescale: u32,
    pub duration: u64,
    pub esds_config: Vec<u8>,
    pub samples: Vec<SampleEntry>,
}

impl AudioTrackInfo {
    pub fn sample_data<'a>(&self, data: &'a [u8], index: usize) -> Option<&'a [u8]> {
        let entry = self.samples.get(index)?;
        data.get(entry.offset..entry.offset.checked_add(entry.size)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovContainer {
    pub movie_timescale: u32,
    pub movie_duration: u64,
    pub video: Option<VideoTrackInfo>,
    pub audio: Option<AudioTrackInfo>,
}

impl MovContainer {
    pub fn parse(data: &[u8]) -> Result<Self, MovError> {
        if data.len() < 8 {
            return Err(MovError::BadFormat("not a QuickTime/ISO-BMFF container"));
        }

        let mut moov_payload = None;
        let mut saw_known_atom = false;
        let mut pos = 0usize;

        while pos < data.len() {
            if data.len() - pos < 8 {
                if !saw_known_atom {
                    return Err(MovError::BadFormat("not a QuickTime/ISO-BMFF container"));
                }
                return Err(MovError::Truncated("top-level atom header"));
            }
            let size32 = read_u32(data, pos)?;
            let fourcc = read_fourcc(data, pos + 4)?;
            let known = is_known_top_level_atom(fourcc);
            let (header_len, atom_size) = match decode_atom_size(data, pos, size32) {
                Ok(v) => v,
                Err(_) if !saw_known_atom && !known => {
                    return Err(MovError::BadFormat("not a QuickTime/ISO-BMFF container"));
                }
                Err(e) => return Err(e),
            };
            if known {
                saw_known_atom = true;
            }
            let end = pos
                .checked_add(atom_size)
                .ok_or(MovError::Corrupt("atom size overflow"))?;
            if end > data.len() {
                if !saw_known_atom {
                    return Err(MovError::BadFormat("not a QuickTime/ISO-BMFF container"));
                }
                return Err(MovError::Truncated("top-level atom payload"));
            }
            if fourcc == *b"moov" && moov_payload.is_none() {
                moov_payload = Some(&data[pos + header_len..end]);
            }
            pos = end;
        }

        let moov = moov_payload.ok_or(MovError::BadFormat("missing moov atom"))?;
        parse_moov(data, moov)
    }

    pub fn video_sample<'a>(
        &self,
        data: &'a [u8],
        index: usize,
    ) -> Option<(&'a [u8], SampleEntry)> {
        let track = self.video.as_ref()?;
        let entry = *track.samples.get(index)?;
        let slice = data.get(entry.offset..entry.offset.checked_add(entry.size)?)?;
        Some((slice, entry))
    }

    pub fn audio_sample<'a>(
        &self,
        data: &'a [u8],
        index: usize,
    ) -> Option<(&'a [u8], SampleEntry)> {
        let track = self.audio.as_ref()?;
        let entry = *track.samples.get(index)?;
        let slice = data.get(entry.offset..entry.offset.checked_add(entry.size)?)?;
        Some((slice, entry))
    }
}

fn is_known_top_level_atom(fourcc: FourCC) -> bool {
    matches!(
        &fourcc,
        b"ftyp"
            | b"moov"
            | b"mdat"
            | b"wide"
            | b"free"
            | b"skip"
            | b"pnot"
            | b"moof"
            | b"uuid"
            | b"meta"
            | b"junk"
            | b"pict"
    )
}

fn read_u16(data: &[u8], offset: usize) -> Result<u16, MovError> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or(MovError::Truncated("u16 field"))?;
    Ok(u16::from_be_bytes(bytes.try_into().unwrap()))
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32, MovError> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or(MovError::Truncated("u32 field"))?;
    Ok(u32::from_be_bytes(bytes.try_into().unwrap()))
}

fn read_u64(data: &[u8], offset: usize) -> Result<u64, MovError> {
    let bytes = data
        .get(offset..offset + 8)
        .ok_or(MovError::Truncated("u64 field"))?;
    Ok(u64::from_be_bytes(bytes.try_into().unwrap()))
}

fn read_fourcc(data: &[u8], offset: usize) -> Result<FourCC, MovError> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or(MovError::Truncated("fourcc"))?;
    Ok(bytes.try_into().unwrap())
}

fn decode_atom_size(data: &[u8], pos: usize, size32: u32) -> Result<(usize, usize), MovError> {
    match size32 {
        0 => Ok((8, data.len() - pos)),
        1 => {
            if data.len() - pos < 16 {
                return Err(MovError::Truncated("extended atom size"));
            }
            let ext = read_u64(data, pos + 8)?;
            let size = usize::try_from(ext).map_err(|_| MovError::Corrupt("extended atom size"))?;
            if size < 16 {
                return Err(MovError::Corrupt("extended atom size smaller than header"));
            }
            Ok((16, size))
        }
        2..=7 => Err(MovError::Corrupt("atom size smaller than header")),
        n => Ok((8, n as usize)),
    }
}

struct AtomIter<'a> {
    data: &'a [u8],
    pos: usize,
    allow_zero_tail: bool,
}

impl<'a> AtomIter<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            allow_zero_tail: false,
        }
    }

    fn new_lenient_tail(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            allow_zero_tail: true,
        }
    }
}

impl<'a> Iterator for AtomIter<'a> {
    type Item = Result<(FourCC, &'a [u8]), MovError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.data.len() {
            return None;
        }
        let rem = self.data.len() - self.pos;
        if rem < 8 {
            if self.allow_zero_tail && self.data[self.pos..].iter().all(|&b| b == 0) {
                self.pos = self.data.len();
                return None;
            }
            self.pos = self.data.len();
            return Some(Err(MovError::Truncated("atom header")));
        }

        let size32 = match read_u32(self.data, self.pos) {
            Ok(v) => v,
            Err(e) => {
                self.pos = self.data.len();
                return Some(Err(e));
            }
        };
        let fourcc = match read_fourcc(self.data, self.pos + 4) {
            Ok(v) => v,
            Err(e) => {
                self.pos = self.data.len();
                return Some(Err(e));
            }
        };

        // QuickTime sample extensions (such as `wave`) can end with an all-zero terminator.
        if size32 == 0 && fourcc == [0, 0, 0, 0] && self.allow_zero_tail {
            self.pos = self.data.len();
            return None;
        }

        let (header_len, atom_size) = match decode_atom_size(self.data, self.pos, size32) {
            Ok(v) => v,
            Err(e) => {
                self.pos = self.data.len();
                return Some(Err(e));
            }
        };
        let Some(end) = self.pos.checked_add(atom_size) else {
            self.pos = self.data.len();
            return Some(Err(MovError::Corrupt("atom size overflow")));
        };
        if end > self.data.len() {
            self.pos = self.data.len();
            return Some(Err(MovError::Truncated("atom payload")));
        }

        let payload = &self.data[self.pos + header_len..end];
        self.pos = end;
        Some(Ok((fourcc, payload)))
    }
}

fn parse_moov(file_data: &[u8], moov: &[u8]) -> Result<MovContainer, MovError> {
    let mut movie_timescale = 0u32;
    let mut movie_duration = 0u64;
    let mut video = None;
    let mut audio = None;

    for atom in AtomIter::new(moov) {
        let (fourcc, payload) = atom?;
        match &fourcc {
            b"mvhd" => {
                let (ts, dur) = parse_mvhd(payload)?;
                movie_timescale = ts;
                movie_duration = dur;
            }
            b"trak" => match parse_trak(file_data, payload)? {
                Some(ParsedTrack::Video(v)) if video.is_none() => video = Some(v),
                Some(ParsedTrack::Audio(a)) if audio.is_none() => audio = Some(a),
                _ => {}
            },
            _ => {}
        }
    }

    Ok(MovContainer {
        movie_timescale,
        movie_duration,
        video,
        audio,
    })
}

fn parse_mvhd(payload: &[u8]) -> Result<(u32, u64), MovError> {
    let version = *payload.first().ok_or(MovError::Truncated("mvhd"))?;
    match version {
        0 => {
            if payload.len() < 20 {
                return Err(MovError::Truncated("mvhd v0"));
            }
            Ok((read_u32(payload, 12)?, u64::from(read_u32(payload, 16)?)))
        }
        1 => {
            if payload.len() < 32 {
                return Err(MovError::Truncated("mvhd v1"));
            }
            Ok((read_u32(payload, 20)?, read_u64(payload, 24)?))
        }
        _ => Err(MovError::Unsupported("mvhd version")),
    }
}

struct TrackHeader {
    track_id: u32,
    width: u32,
    height: u32,
}

fn parse_tkhd(payload: &[u8]) -> Result<TrackHeader, MovError> {
    let version = *payload.first().ok_or(MovError::Truncated("tkhd"))?;
    match version {
        0 => {
            if payload.len() < 84 {
                return Err(MovError::Truncated("tkhd v0"));
            }
            Ok(TrackHeader {
                track_id: read_u32(payload, 12)?,
                width: read_u32(payload, 76)? >> 16,
                height: read_u32(payload, 80)? >> 16,
            })
        }
        1 => {
            if payload.len() < 96 {
                return Err(MovError::Truncated("tkhd v1"));
            }
            Ok(TrackHeader {
                track_id: read_u32(payload, 20)?,
                width: read_u32(payload, 88)? >> 16,
                height: read_u32(payload, 92)? >> 16,
            })
        }
        _ => Err(MovError::Unsupported("tkhd version")),
    }
}

fn parse_mdhd(payload: &[u8]) -> Result<(u32, u64), MovError> {
    let version = *payload.first().ok_or(MovError::Truncated("mdhd"))?;
    match version {
        0 => {
            if payload.len() < 20 {
                return Err(MovError::Truncated("mdhd v0"));
            }
            Ok((read_u32(payload, 12)?, u64::from(read_u32(payload, 16)?)))
        }
        1 => {
            if payload.len() < 32 {
                return Err(MovError::Truncated("mdhd v1"));
            }
            Ok((read_u32(payload, 20)?, read_u64(payload, 24)?))
        }
        _ => Err(MovError::Unsupported("mdhd version")),
    }
}

fn parse_hdlr(payload: &[u8]) -> Result<FourCC, MovError> {
    if payload.len() < 12 {
        return Err(MovError::Truncated("hdlr"));
    }
    read_fourcc(payload, 8)
}

enum ParsedTrack {
    Video(VideoTrackInfo),
    Audio(AudioTrackInfo),
}

fn parse_trak(file_data: &[u8], trak: &[u8]) -> Result<Option<ParsedTrack>, MovError> {
    let mut tkhd = None;
    let mut mdia = None;

    for atom in AtomIter::new(trak) {
        let (fourcc, payload) = atom?;
        match &fourcc {
            b"tkhd" => tkhd = Some(parse_tkhd(payload)?),
            b"mdia" => mdia = Some(payload),
            _ => {}
        }
    }

    let Some(mdia) = mdia else {
        return Ok(None);
    };

    let mut timescale = 0u32;
    let mut duration = 0u64;
    let mut handler: Option<FourCC> = None;
    let mut minf = None;

    for atom in AtomIter::new(mdia) {
        let (fourcc, payload) = atom?;
        match &fourcc {
            b"mdhd" => {
                let (ts, dur) = parse_mdhd(payload)?;
                timescale = ts;
                duration = dur;
            }
            b"hdlr" => handler = Some(parse_hdlr(payload)?),
            b"minf" => minf = Some(payload),
            _ => {}
        }
    }

    let Some(handler) = handler else {
        return Ok(None);
    };
    if handler != *b"vide" && handler != *b"soun" {
        return Ok(None);
    }

    let minf = minf.ok_or(MovError::Corrupt("track missing minf"))?;
    let mut stbl = None;
    for atom in AtomIter::new(minf) {
        let (fourcc, payload) = atom?;
        if fourcc == *b"stbl" {
            stbl = Some(payload);
        }
    }
    let stbl = stbl.ok_or(MovError::Corrupt("track missing stbl"))?;

    let mut stsd = None;
    let mut stts = None;
    let mut stsc = None;
    let mut stsz = None;
    let mut chunk_offsets = None;
    let mut stss = None;

    for atom in AtomIter::new(stbl) {
        let (fourcc, payload) = atom?;
        match &fourcc {
            b"stsd" => stsd = Some(payload),
            b"stts" => stts = Some(parse_stts(payload)?),
            b"stsc" => stsc = Some(parse_stsc(payload)?),
            b"stsz" => stsz = Some(parse_stsz(payload)?),
            b"stco" => chunk_offsets = Some(parse_stco(payload)?),
            b"co64" => chunk_offsets = Some(parse_co64(payload)?),
            b"stss" => stss = Some(parse_stss(payload)?),
            _ => {}
        }
    }

    let stsd = stsd.ok_or(MovError::Corrupt("stbl missing stsd"))?;
    let stts = stts.ok_or(MovError::Corrupt("stbl missing stts"))?;
    let stsc = stsc.ok_or(MovError::Corrupt("stbl missing stsc"))?;
    let stsz = stsz.ok_or(MovError::Corrupt("stbl missing stsz"))?;
    let chunk_offsets = chunk_offsets.ok_or(MovError::Corrupt("stbl missing stco/co64"))?;

    let track_id = tkhd.as_ref().map_or(0, |t| t.track_id);

    if handler == *b"vide" {
        let desc = parse_video_stsd(stsd)?;
        let width = if desc.width > 0 {
            desc.width
        } else {
            tkhd.as_ref().map_or(0, |t| t.width)
        };
        let height = if desc.height > 0 {
            desc.height
        } else {
            tkhd.as_ref().map_or(0, |t| t.height)
        };
        let samples = build_sample_entries(
            file_data.len(),
            &stts,
            &stsc,
            &stsz,
            &chunk_offsets,
            stss.as_deref(),
            None,
        )?;
        Ok(Some(ParsedTrack::Video(VideoTrackInfo {
            track_id,
            codec: desc.codec,
            width,
            height,
            timescale,
            duration,
            esds_config: desc.esds_config,
            samples,
        })))
    } else {
        let desc = parse_audio_stsd(stsd)?;
        let pcm_frame_bytes = raw_pcm_frame_bytes(&desc, &stsz);
        let samples = build_sample_entries(
            file_data.len(),
            &stts,
            &stsc,
            &stsz,
            &chunk_offsets,
            stss.as_deref(),
            pcm_frame_bytes,
        )?;
        Ok(Some(ParsedTrack::Audio(AudioTrackInfo {
            track_id,
            codec: desc.codec,
            sample_rate: desc.sample_rate,
            channels: desc.channels,
            sample_bits: desc.sample_bits,
            timescale,
            duration,
            esds_config: desc.esds_config,
            samples,
        })))
    }
}

struct VideoSampleDesc {
    codec: FourCC,
    width: u32,
    height: u32,
    esds_config: Vec<u8>,
}

fn parse_video_stsd(payload: &[u8]) -> Result<VideoSampleDesc, MovError> {
    let (codec, entry) = first_stsd_entry(payload)?;
    if entry.len() < 86 {
        return Err(MovError::Truncated("video sample entry"));
    }
    let width = u32::from(read_u16(entry, 32)?);
    let height = u32::from(read_u16(entry, 34)?);
    let esds_config = find_esds_config(&entry[86..])?;
    Ok(VideoSampleDesc {
        codec,
        width,
        height,
        esds_config,
    })
}

struct AudioSampleDesc {
    codec: FourCC,
    sample_rate: u32,
    channels: u8,
    sample_bits: u16,
    esds_config: Vec<u8>,
    qt_samples_per_packet: u32,
    qt_bytes_per_frame: u32,
}

fn parse_audio_stsd(payload: &[u8]) -> Result<AudioSampleDesc, MovError> {
    let (codec, entry) = first_stsd_entry(payload)?;
    if entry.len() < 36 {
        return Err(MovError::Truncated("audio sample entry"));
    }

    let version = read_u16(entry, 16)?;
    let (
        mut sample_rate,
        mut channels,
        mut sample_bits,
        qt_samples_per_packet,
        qt_bytes_per_frame,
        children,
    ) = match version {
        0 => {
            let channels = read_u16(entry, 24)?.min(255) as u8;
            let sample_bits = read_u16(entry, 26)?;
            let sample_rate = read_u32(entry, 32)? >> 16;
            (sample_rate, channels, sample_bits, 0, 0, &entry[36..])
        }
        1 => {
            if entry.len() < 52 {
                return Err(MovError::Truncated("audio sample entry v1"));
            }
            let channels = read_u16(entry, 24)?.min(255) as u8;
            let sample_bits = read_u16(entry, 26)?;
            let sample_rate = read_u32(entry, 32)? >> 16;
            let samples_per_packet = read_u32(entry, 36)?;
            let bytes_per_frame = read_u32(entry, 44)?;
            (
                sample_rate,
                channels,
                sample_bits,
                samples_per_packet,
                bytes_per_frame,
                &entry[52..],
            )
        }
        2 => {
            if entry.len() < 72 {
                return Err(MovError::Truncated("audio sample entry v2"));
            }
            let struct_size = read_u32(entry, 36)? as usize;
            let child_offset = if struct_size >= 72 && struct_size <= entry.len() {
                struct_size
            } else {
                72
            };
            let sr_f64 = f64::from_be_bytes(entry[40..48].try_into().unwrap());
            let sample_rate = if sr_f64.is_finite() && sr_f64 > 0.0 && sr_f64 <= f64::from(u32::MAX)
            {
                sr_f64.round() as u32
            } else {
                0
            };
            let channels = read_u32(entry, 48)?.min(255) as u8;
            let sample_bits = read_u32(entry, 56)?.min(u32::from(u16::MAX)) as u16;
            let bytes_per_packet = read_u32(entry, 64)?;
            let lpcm_frames_per_packet = read_u32(entry, 68)?;
            (
                sample_rate,
                channels,
                sample_bits,
                lpcm_frames_per_packet,
                bytes_per_packet,
                &entry[child_offset..],
            )
        }
        _ => return Err(MovError::Unsupported("audio sample entry version")),
    };

    let esds_config = find_esds_config(children)?;

    // ISO-BMFF `mp4a` sample entries commonly hardcode channelcount=2 and 16.16 fixed sample rate,
    // so AudioSpecificConfig is authoritative when present.
    if codec == *b"mp4a"
        && let Some((asc_rate, asc_channels)) = parse_audio_specific_config_summary(&esds_config)
    {
        if asc_rate > 0 {
            sample_rate = asc_rate;
        }
        if asc_channels > 0 {
            channels = asc_channels;
        }
    }

    if sample_bits == 0 {
        sample_bits = match &codec {
            b"raw " => 8,
            b"twos" | b"sowt" => 16,
            _ => 0,
        };
    }

    Ok(AudioSampleDesc {
        codec,
        sample_rate,
        channels,
        sample_bits,
        esds_config,
        qt_samples_per_packet,
        qt_bytes_per_frame,
    })
}

fn first_stsd_entry(payload: &[u8]) -> Result<(FourCC, &[u8]), MovError> {
    if payload.len() < 8 {
        return Err(MovError::Truncated("stsd header"));
    }
    let entry_count = read_u32(payload, 4)?;
    if entry_count == 0 {
        return Err(MovError::Corrupt("stsd has zero entries"));
    }
    let entries = &payload[8..];
    if entries.len() < 16 {
        return Err(MovError::Truncated("stsd entry"));
    }
    let entry_size = read_u32(entries, 0)? as usize;
    let codec = read_fourcc(entries, 4)?;
    if entry_size < 16 || entry_size > entries.len() {
        return Err(MovError::Truncated("stsd entry size"));
    }
    Ok((codec, &entries[..entry_size]))
}

fn find_esds_config(children: &[u8]) -> Result<Vec<u8>, MovError> {
    find_esds_config_depth(children, 0)
}

fn find_esds_config_depth(children: &[u8], depth: usize) -> Result<Vec<u8>, MovError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(MovError::Corrupt("nested wave atoms exceed depth limit"));
    }
    for atom in AtomIter::new_lenient_tail(children) {
        let (fourcc, payload) = atom?;
        match &fourcc {
            b"esds" => return parse_esds(payload),
            b"wave" => {
                let nested = find_esds_config_depth(payload, depth + 1)?;
                if !nested.is_empty() {
                    return Ok(nested);
                }
            }
            _ => {}
        }
    }
    Ok(Vec::new())
}

fn parse_esds(payload: &[u8]) -> Result<Vec<u8>, MovError> {
    if payload.len() < 4 {
        return Err(MovError::Truncated("esds header"));
    }
    find_decoder_specific_info(&payload[4..], 0)
}

fn read_descriptor_header(data: &[u8], pos: &mut usize) -> Result<(u8, usize), MovError> {
    let tag = *data.get(*pos).ok_or(MovError::Truncated("esds tag"))?;
    *pos += 1;
    let mut len = 0usize;
    for _ in 0..4 {
        let b = *data.get(*pos).ok_or(MovError::Truncated("esds length"))?;
        *pos += 1;
        len = (len << 7) | usize::from(b & 0x7f);
        if b & 0x80 == 0 {
            return Ok((tag, len));
        }
    }
    Err(MovError::Corrupt("esds descriptor length exceeds 4 bytes"))
}

fn find_decoder_specific_info(data: &[u8], depth: usize) -> Result<Vec<u8>, MovError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(MovError::Corrupt(
            "nested esds descriptors exceed depth limit",
        ));
    }
    let mut pos = 0usize;
    while pos < data.len() {
        let (tag, len) = read_descriptor_header(data, &mut pos)?;
        let end = pos
            .checked_add(len)
            .ok_or(MovError::Corrupt("esds descriptor overflow"))?;
        if end > data.len() {
            return Err(MovError::Truncated("esds descriptor payload"));
        }
        let body = &data[pos..end];
        pos = end;

        match tag {
            0x03 => {
                let mut inner = 0usize;
                if body.len() < 3 {
                    return Err(MovError::Truncated("ES_Descriptor"));
                }
                let flags = body[2];
                inner += 3;
                if flags & 0x80 != 0 {
                    inner += 2;
                }
                if flags & 0x40 != 0 {
                    let url_len = *body
                        .get(inner)
                        .ok_or(MovError::Truncated("ES_Descriptor URL length"))?
                        as usize;
                    inner = inner
                        .checked_add(1 + url_len)
                        .ok_or(MovError::Corrupt("ES_Descriptor URL overflow"))?;
                }
                if flags & 0x20 != 0 {
                    inner += 2;
                }
                if inner > body.len() {
                    return Err(MovError::Truncated("ES_Descriptor fields"));
                }
                let found = find_decoder_specific_info(&body[inner..], depth + 1)?;
                if !found.is_empty() {
                    return Ok(found);
                }
            }
            0x04 => {
                if body.len() < 13 {
                    return Err(MovError::Truncated("DecoderConfigDescriptor"));
                }
                let found = find_decoder_specific_info(&body[13..], depth + 1)?;
                if !found.is_empty() {
                    return Ok(found);
                }
            }
            0x05 => return Ok(body.to_vec()),
            _ => {}
        }
    }
    Ok(Vec::new())
}

fn parse_audio_specific_config_summary(config: &[u8]) -> Option<(u32, u8)> {
    if config.len() < 2 {
        return None;
    }
    let mut br = BitReader::new(config);
    let mut object_type = br.read_bits(5).ok()?;
    if object_type == 31 {
        object_type = 32 + br.read_bits(6).ok()?;
    }
    let _ = object_type;
    let freq_idx = br.read_bits(4).ok()? as usize;
    let sample_rate = if freq_idx == 15 {
        br.read_bits(24).ok()?
    } else {
        *AAC_SAMPLE_RATES.get(freq_idx)?
    };
    let channel_cfg = br.read_bits(4).ok()? as u8;
    let channels = match channel_cfg {
        1..=6 => channel_cfg,
        7 => 8,
        _ => 0,
    };
    Some((sample_rate, channels))
}

struct SttsEntry {
    sample_count: u32,
    sample_delta: u32,
}

fn parse_stts(payload: &[u8]) -> Result<Vec<SttsEntry>, MovError> {
    if payload.len() < 8 {
        return Err(MovError::Truncated("stts header"));
    }
    let count = read_u32(payload, 4)? as usize;
    let required = count
        .checked_mul(8)
        .and_then(|n| n.checked_add(8))
        .ok_or(MovError::Corrupt("stts table overflow"))?;
    if required > payload.len() {
        return Err(MovError::Truncated("stts entries"));
    }
    let mut entries = Vec::with_capacity(count);
    for i in 0..count {
        let base = 8 + i * 8;
        entries.push(SttsEntry {
            sample_count: read_u32(payload, base)?,
            sample_delta: read_u32(payload, base + 4)?,
        });
    }
    Ok(entries)
}

struct StscEntry {
    first_chunk: u32,
    samples_per_chunk: u32,
}

fn parse_stsc(payload: &[u8]) -> Result<Vec<StscEntry>, MovError> {
    if payload.len() < 8 {
        return Err(MovError::Truncated("stsc header"));
    }
    let count = read_u32(payload, 4)? as usize;
    let required = count
        .checked_mul(12)
        .and_then(|n| n.checked_add(8))
        .ok_or(MovError::Corrupt("stsc table overflow"))?;
    if required > payload.len() {
        return Err(MovError::Truncated("stsc entries"));
    }
    let mut entries = Vec::with_capacity(count);
    let mut prev_first = 0u32;
    for i in 0..count {
        let base = 8 + i * 12;
        let first_chunk = read_u32(payload, base)?;
        let samples_per_chunk = read_u32(payload, base + 4)?;
        if first_chunk == 0 || first_chunk < prev_first {
            return Err(MovError::Corrupt("stsc first_chunk order"));
        }
        prev_first = first_chunk;
        entries.push(StscEntry {
            first_chunk,
            samples_per_chunk,
        });
    }
    Ok(entries)
}

enum StszTable {
    Fixed { size: usize, count: usize },
    Variable(Vec<usize>),
}

impl StszTable {
    fn sample_count(&self) -> usize {
        match self {
            Self::Fixed { count, .. } => *count,
            Self::Variable(sizes) => sizes.len(),
        }
    }

    fn sample_size(&self, index: usize) -> Option<usize> {
        match self {
            Self::Fixed { size, count } => (index < *count).then_some(*size),
            Self::Variable(sizes) => sizes.get(index).copied(),
        }
    }
}

fn parse_stsz(payload: &[u8]) -> Result<StszTable, MovError> {
    if payload.len() < 12 {
        return Err(MovError::Truncated("stsz header"));
    }
    let fixed_size = read_u32(payload, 4)? as usize;
    let count = read_u32(payload, 8)? as usize;
    if fixed_size != 0 {
        return Ok(StszTable::Fixed {
            size: fixed_size,
            count,
        });
    }
    if count > MAX_SAMPLE_COUNT {
        return Err(MovError::Corrupt("stsz sample count exceeds limit"));
    }
    let required = count
        .checked_mul(4)
        .and_then(|n| n.checked_add(12))
        .ok_or(MovError::Corrupt("stsz table overflow"))?;
    if required > payload.len() {
        return Err(MovError::Truncated("stsz entries"));
    }
    let mut sizes = Vec::with_capacity(count);
    for i in 0..count {
        sizes.push(read_u32(payload, 12 + i * 4)? as usize);
    }
    Ok(StszTable::Variable(sizes))
}

fn parse_stco(payload: &[u8]) -> Result<Vec<usize>, MovError> {
    if payload.len() < 8 {
        return Err(MovError::Truncated("stco header"));
    }
    let count = read_u32(payload, 4)? as usize;
    let required = count
        .checked_mul(4)
        .and_then(|n| n.checked_add(8))
        .ok_or(MovError::Corrupt("stco table overflow"))?;
    if required > payload.len() {
        return Err(MovError::Truncated("stco entries"));
    }
    let mut offsets = Vec::with_capacity(count);
    for i in 0..count {
        offsets.push(read_u32(payload, 8 + i * 4)? as usize);
    }
    Ok(offsets)
}

fn parse_co64(payload: &[u8]) -> Result<Vec<usize>, MovError> {
    if payload.len() < 8 {
        return Err(MovError::Truncated("co64 header"));
    }
    let count = read_u32(payload, 4)? as usize;
    let required = count
        .checked_mul(8)
        .and_then(|n| n.checked_add(8))
        .ok_or(MovError::Corrupt("co64 table overflow"))?;
    if required > payload.len() {
        return Err(MovError::Truncated("co64 entries"));
    }
    let mut offsets = Vec::with_capacity(count);
    for i in 0..count {
        let raw = read_u64(payload, 8 + i * 8)?;
        let off = usize::try_from(raw).map_err(|_| MovError::Corrupt("co64 offset overflow"))?;
        offsets.push(off);
    }
    Ok(offsets)
}

fn parse_stss(payload: &[u8]) -> Result<Vec<u32>, MovError> {
    if payload.len() < 8 {
        return Err(MovError::Truncated("stss header"));
    }
    let count = read_u32(payload, 4)? as usize;
    let required = count
        .checked_mul(4)
        .and_then(|n| n.checked_add(8))
        .ok_or(MovError::Corrupt("stss table overflow"))?;
    if required > payload.len() {
        return Err(MovError::Truncated("stss entries"));
    }
    let mut sync_samples = Vec::with_capacity(count);
    for i in 0..count {
        sync_samples.push(read_u32(payload, 8 + i * 4)?);
    }
    if !sync_samples.is_sorted() {
        sync_samples.sort_unstable();
    }
    Ok(sync_samples)
}

fn raw_pcm_frame_bytes(desc: &AudioSampleDesc, stsz: &StszTable) -> Option<usize> {
    if !matches!(&desc.codec, b"raw " | b"twos" | b"sowt") {
        return None;
    }
    let StszTable::Fixed { size, .. } = *stsz else {
        return None;
    };
    if desc.qt_bytes_per_frame > 0 && desc.qt_samples_per_packet <= 1 {
        return Some(desc.qt_bytes_per_frame as usize);
    }
    if size == 1 {
        let bytes_per_sample = usize::from(desc.sample_bits.max(8) / 8).max(1);
        let channels = usize::from(desc.channels.max(1));
        return Some(channels * bytes_per_sample);
    }
    Some(size)
}

struct SttsCursor<'a> {
    entries: &'a [SttsEntry],
    entry_idx: usize,
    remaining_in_run: u32,
    pts: u64,
}

impl<'a> SttsCursor<'a> {
    fn new(entries: &'a [SttsEntry]) -> Self {
        let remaining_in_run = entries.first().map_or(0, |e| e.sample_count);
        Self {
            entries,
            entry_idx: 0,
            remaining_in_run,
            pts: 0,
        }
    }

    fn next_sample(&mut self) -> Result<(u64, u32), MovError> {
        while self.remaining_in_run == 0 {
            self.entry_idx += 1;
            let entry = self
                .entries
                .get(self.entry_idx)
                .ok_or(MovError::Corrupt("stts shorter than stsz"))?;
            self.remaining_in_run = entry.sample_count;
        }
        let delta = self.entries[self.entry_idx].sample_delta;
        let pts = self.pts;
        self.pts = self
            .pts
            .checked_add(u64::from(delta))
            .ok_or(MovError::Corrupt("sample pts overflow"))?;
        self.remaining_in_run -= 1;
        Ok((pts, delta))
    }

    fn advance_many(&mut self, mut count: usize) -> Result<(u64, u32), MovError> {
        let start_pts = self.pts;
        let mut total_delta = 0u64;
        while count > 0 {
            while self.remaining_in_run == 0 {
                self.entry_idx += 1;
                let entry = self
                    .entries
                    .get(self.entry_idx)
                    .ok_or(MovError::Corrupt("stts shorter than stsz"))?;
                self.remaining_in_run = entry.sample_count;
            }
            let take = count.min(self.remaining_in_run as usize);
            let delta = u64::from(self.entries[self.entry_idx].sample_delta);
            let run_ticks = delta
                .checked_mul(take as u64)
                .ok_or(MovError::Corrupt("sample duration overflow"))?;
            total_delta = total_delta
                .checked_add(run_ticks)
                .ok_or(MovError::Corrupt("sample duration overflow"))?;
            self.pts = self
                .pts
                .checked_add(run_ticks)
                .ok_or(MovError::Corrupt("sample pts overflow"))?;
            self.remaining_in_run -= take as u32;
            count -= take;
        }
        let duration = u32::try_from(total_delta).unwrap_or(u32::MAX);
        Ok((start_pts, duration))
    }
}

fn stsc_covered_samples(
    stsc: &[StscEntry],
    total_chunks: usize,
    sample_count: usize,
) -> Result<usize, MovError> {
    let mut covered = 0usize;
    for (entry_idx, run) in stsc.iter().enumerate() {
        if covered >= sample_count {
            break;
        }
        let start_chunk = (run.first_chunk as usize)
            .checked_sub(1)
            .ok_or(MovError::Corrupt("stsc first_chunk is zero"))?;
        if start_chunk >= total_chunks {
            break;
        }
        let end_chunk = stsc.get(entry_idx + 1).map_or(total_chunks, |next| {
            ((next.first_chunk as usize).saturating_sub(1)).min(total_chunks)
        });
        let chunks = end_chunk.saturating_sub(start_chunk);
        let run_samples = chunks.saturating_mul(run.samples_per_chunk as usize);
        covered = covered.saturating_add(run_samples).min(sample_count);
    }
    Ok(covered)
}

fn stts_total_samples(stts: &[SttsEntry]) -> u64 {
    stts.iter().fold(0u64, |acc, entry| {
        acc.saturating_add(u64::from(entry.sample_count))
    })
}

fn build_sample_entries(
    file_len: usize,
    stts: &[SttsEntry],
    stsc: &[StscEntry],
    stsz: &StszTable,
    chunk_offsets: &[usize],
    stss: Option<&[u32]>,
    pcm_chunk_frame_bytes: Option<usize>,
) -> Result<Vec<SampleEntry>, MovError> {
    let sample_count = stsz.sample_count();
    if sample_count == 0 {
        return Ok(Vec::new());
    }
    if stsc.is_empty() || chunk_offsets.is_empty() {
        return Err(MovError::Corrupt("missing stsc or chunk offsets"));
    }

    if let Some(frame_bytes) = pcm_chunk_frame_bytes {
        return build_pcm_chunk_entries(
            file_len,
            stts,
            stsc,
            sample_count,
            frame_bytes,
            chunk_offsets,
        );
    }

    if sample_count > MAX_SAMPLE_COUNT {
        return Err(MovError::Corrupt("sample count exceeds limit"));
    }

    let total_chunks = chunk_offsets.len();
    if stsc_covered_samples(stsc, total_chunks, sample_count)? < sample_count {
        return Err(MovError::Corrupt(
            "stsc/stco covers fewer samples than stsz",
        ));
    }
    if stts_total_samples(stts) < sample_count as u64 {
        return Err(MovError::Corrupt("stts shorter than stsz"));
    }

    if let StszTable::Fixed { size, count } = *stsz {
        let total_bytes = size
            .checked_mul(count)
            .ok_or(MovError::Corrupt("fixed sample size overflow"))?;
        if total_bytes > file_len {
            return Err(MovError::Truncated("fixed sample data"));
        }
    }

    let mut samples = Vec::with_capacity(sample_count);
    let mut cursor = SttsCursor::new(stts);

    for (entry_idx, run) in stsc.iter().enumerate() {
        if samples.len() >= sample_count {
            break;
        }
        let start_chunk = (run.first_chunk as usize)
            .checked_sub(1)
            .ok_or(MovError::Corrupt("stsc first_chunk is zero"))?;
        if start_chunk >= total_chunks {
            break;
        }
        let end_chunk = stsc.get(entry_idx + 1).map_or(total_chunks, |next| {
            ((next.first_chunk as usize).saturating_sub(1)).min(total_chunks)
        });

        for &chunk_offset in &chunk_offsets[start_chunk..end_chunk] {
            if samples.len() >= sample_count {
                break;
            }
            let mut offset = chunk_offset;
            for _ in 0..run.samples_per_chunk {
                let sample_idx = samples.len();
                if sample_idx >= sample_count {
                    break;
                }
                let size = stsz
                    .sample_size(sample_idx)
                    .ok_or(MovError::Corrupt("sample size lookup"))?;
                let sample_end = offset
                    .checked_add(size)
                    .ok_or(MovError::Corrupt("sample offset overflow"))?;
                if sample_end > file_len {
                    return Err(MovError::Truncated("sample data"));
                }
                let (pts_ticks, duration_ticks) = cursor.next_sample()?;
                let sample_num = u32::try_from(sample_idx + 1)
                    .map_err(|_| MovError::Corrupt("sample index overflow"))?;
                let keyframe = stss.is_none_or(|sync| sync.binary_search(&sample_num).is_ok());
                samples.push(SampleEntry {
                    offset,
                    size,
                    pts_ticks,
                    duration_ticks,
                    keyframe,
                });
                offset = sample_end;
            }
        }
    }

    if samples.len() != sample_count {
        return Err(MovError::Corrupt(
            "stsc/stco covers fewer samples than stsz",
        ));
    }

    Ok(samples)
}

fn build_pcm_chunk_entries(
    file_len: usize,
    stts: &[SttsEntry],
    stsc: &[StscEntry],
    sample_count: usize,
    frame_bytes: usize,
    chunk_offsets: &[usize],
) -> Result<Vec<SampleEntry>, MovError> {
    let total_chunks = chunk_offsets.len();
    if total_chunks > MAX_SAMPLE_COUNT {
        return Err(MovError::Corrupt("pcm chunk count exceeds limit"));
    }
    if stsc_covered_samples(stsc, total_chunks, sample_count)? < sample_count {
        return Err(MovError::Corrupt(
            "stsc/stco covers fewer pcm samples than stsz",
        ));
    }
    if stts_total_samples(stts) < sample_count as u64 {
        return Err(MovError::Corrupt("stts shorter than stsz"));
    }
    let mut entries = Vec::with_capacity(total_chunks);
    let mut cursor = SttsCursor::new(stts);
    let mut covered = 0usize;

    for (entry_idx, run) in stsc.iter().enumerate() {
        if covered >= sample_count {
            break;
        }
        let start_chunk = (run.first_chunk as usize)
            .checked_sub(1)
            .ok_or(MovError::Corrupt("stsc first_chunk is zero"))?;
        if start_chunk >= total_chunks {
            break;
        }
        let end_chunk = stsc.get(entry_idx + 1).map_or(total_chunks, |next| {
            ((next.first_chunk as usize).saturating_sub(1)).min(total_chunks)
        });

        for &chunk_offset in &chunk_offsets[start_chunk..end_chunk] {
            if covered >= sample_count {
                break;
            }
            let frames_in_chunk = (run.samples_per_chunk as usize).min(sample_count - covered);
            if frames_in_chunk == 0 {
                continue;
            }
            let size = frames_in_chunk
                .checked_mul(frame_bytes)
                .ok_or(MovError::Corrupt("pcm chunk size overflow"))?;
            let chunk_end = chunk_offset
                .checked_add(size)
                .ok_or(MovError::Corrupt("pcm chunk offset overflow"))?;
            if chunk_end > file_len {
                return Err(MovError::Truncated("pcm sample data"));
            }
            let (pts_ticks, duration_ticks) = cursor.advance_many(frames_in_chunk)?;
            entries.push(SampleEntry {
                offset: chunk_offset,
                size,
                pts_ticks,
                duration_ticks,
                keyframe: true,
            });
            covered += frames_in_chunk;
        }
    }

    if covered != sample_count {
        return Err(MovError::Corrupt(
            "stsc/stco covers fewer pcm samples than stsz",
        ));
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(body);
        out
    }

    fn atom_ext64(fourcc: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + body.len());
        out.extend_from_slice(&1u32.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(&((16 + body.len()) as u64).to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    fn full_atom(fourcc: &[u8; 4], version: u8, body: &[u8]) -> Vec<u8> {
        let mut payload = Vec::with_capacity(4 + body.len());
        payload.extend_from_slice(&[version, 0, 0, 0]);
        payload.extend_from_slice(body);
        atom(fourcc, &payload)
    }

    fn make_esds(dsi: &[u8]) -> Vec<u8> {
        let mut dec_spec = vec![0x05, dsi.len() as u8];
        dec_spec.extend_from_slice(dsi);

        let mut dec_cfg_body = vec![0x20, 0x11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        dec_cfg_body.extend_from_slice(&dec_spec);
        let mut dec_cfg = vec![0x04, dec_cfg_body.len() as u8];
        dec_cfg.extend_from_slice(&dec_cfg_body);

        let mut es_body = vec![0x00, 0x01, 0x00];
        es_body.extend_from_slice(&dec_cfg);
        let mut es = vec![0x03, 0x80, 0x80, 0x80, es_body.len() as u8];
        es.extend_from_slice(&es_body);

        full_atom(b"esds", 0, &es)
    }

    fn make_mvhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
        let mut body = vec![0u8; 96];
        body[8..12].copy_from_slice(&timescale.to_be_bytes());
        body[12..16].copy_from_slice(&duration.to_be_bytes());
        full_atom(b"mvhd", 0, &body)
    }

    fn make_tkhd_v0(track_id: u32, width: u16, height: u16) -> Vec<u8> {
        let mut body = vec![0u8; 80];
        body[8..12].copy_from_slice(&track_id.to_be_bytes());
        body[72..76].copy_from_slice(&(u32::from(width) << 16).to_be_bytes());
        body[76..80].copy_from_slice(&(u32::from(height) << 16).to_be_bytes());
        full_atom(b"tkhd", 0, &body)
    }

    fn make_mdhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
        let mut body = vec![0u8; 20];
        body[8..12].copy_from_slice(&timescale.to_be_bytes());
        body[12..16].copy_from_slice(&duration.to_be_bytes());
        full_atom(b"mdhd", 0, &body)
    }

    fn make_hdlr(handler: &[u8; 4]) -> Vec<u8> {
        let mut body = vec![0u8; 20];
        body[0..4].copy_from_slice(b"mhlr");
        body[4..8].copy_from_slice(handler);
        full_atom(b"hdlr", 0, &body)
    }

    fn make_video_stsd(codec: &[u8; 4], width: u16, height: u16, children: &[u8]) -> Vec<u8> {
        let mut entry = vec![0u8; 86];
        let entry_size = (86 + children.len()) as u32;
        entry[0..4].copy_from_slice(&entry_size.to_be_bytes());
        entry[4..8].copy_from_slice(codec);
        entry[32..34].copy_from_slice(&width.to_be_bytes());
        entry[34..36].copy_from_slice(&height.to_be_bytes());
        entry.extend_from_slice(children);

        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&entry);
        full_atom(b"stsd", 0, &body)
    }

    fn make_audio_stsd_v0(
        codec: &[u8; 4],
        channels: u16,
        sample_bits: u16,
        sample_rate: u32,
        children: &[u8],
    ) -> Vec<u8> {
        let mut entry = vec![0u8; 36];
        let entry_size = (36 + children.len()) as u32;
        entry[0..4].copy_from_slice(&entry_size.to_be_bytes());
        entry[4..8].copy_from_slice(codec);
        entry[24..26].copy_from_slice(&channels.to_be_bytes());
        entry[26..28].copy_from_slice(&sample_bits.to_be_bytes());
        entry[32..36].copy_from_slice(&(sample_rate << 16).to_be_bytes());
        entry.extend_from_slice(children);

        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&entry);
        full_atom(b"stsd", 0, &body)
    }

    fn make_audio_stsd_v1(
        codec: &[u8; 4],
        channels: u16,
        sample_bits: u16,
        sample_rate: u32,
        children: &[u8],
    ) -> Vec<u8> {
        let mut entry = vec![0u8; 52];
        let entry_size = (52 + children.len()) as u32;
        entry[0..4].copy_from_slice(&entry_size.to_be_bytes());
        entry[4..8].copy_from_slice(codec);
        entry[16..18].copy_from_slice(&1u16.to_be_bytes());
        entry[24..26].copy_from_slice(&channels.to_be_bytes());
        entry[26..28].copy_from_slice(&sample_bits.to_be_bytes());
        entry[32..36].copy_from_slice(&(sample_rate << 16).to_be_bytes());
        entry.extend_from_slice(children);

        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&entry);
        full_atom(b"stsd", 0, &body)
    }

    fn make_audio_stsd_v2(
        codec: &[u8; 4],
        channels: u32,
        sample_bits: u32,
        sample_rate: f64,
        children: &[u8],
    ) -> Vec<u8> {
        let mut entry = vec![0u8; 72];
        let entry_size = (72 + children.len()) as u32;
        entry[0..4].copy_from_slice(&entry_size.to_be_bytes());
        entry[4..8].copy_from_slice(codec);
        entry[16..18].copy_from_slice(&2u16.to_be_bytes());
        entry[36..40].copy_from_slice(&72u32.to_be_bytes());
        entry[40..48].copy_from_slice(&sample_rate.to_be_bytes());
        entry[48..52].copy_from_slice(&channels.to_be_bytes());
        entry[56..60].copy_from_slice(&sample_bits.to_be_bytes());
        entry.extend_from_slice(children);

        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&entry);
        full_atom(b"stsd", 0, &body)
    }

    fn make_stts(runs: &[(u32, u32)]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&(runs.len() as u32).to_be_bytes());
        for &(count, delta) in runs {
            body.extend_from_slice(&count.to_be_bytes());
            body.extend_from_slice(&delta.to_be_bytes());
        }
        full_atom(b"stts", 0, &body)
    }

    fn make_stsc(runs: &[(u32, u32, u32)]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&(runs.len() as u32).to_be_bytes());
        for &(first, spc, sdi) in runs {
            body.extend_from_slice(&first.to_be_bytes());
            body.extend_from_slice(&spc.to_be_bytes());
            body.extend_from_slice(&sdi.to_be_bytes());
        }
        full_atom(b"stsc", 0, &body)
    }

    fn make_stsz(fixed: u32, sizes: &[u32], count_override: Option<u32>) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&fixed.to_be_bytes());
        let count = count_override.unwrap_or(sizes.len() as u32);
        body.extend_from_slice(&count.to_be_bytes());
        if fixed == 0 {
            for &s in sizes {
                body.extend_from_slice(&s.to_be_bytes());
            }
        }
        full_atom(b"stsz", 0, &body)
    }

    fn make_stco(offsets: &[u32]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for &off in offsets {
            body.extend_from_slice(&off.to_be_bytes());
        }
        full_atom(b"stco", 0, &body)
    }

    fn make_co64(offsets: &[u64]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for &off in offsets {
            body.extend_from_slice(&off.to_be_bytes());
        }
        full_atom(b"co64", 0, &body)
    }

    fn make_stss(keyframes: &[u32]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&(keyframes.len() as u32).to_be_bytes());
        for &kf in keyframes {
            body.extend_from_slice(&kf.to_be_bytes());
        }
        full_atom(b"stss", 0, &body)
    }

    fn wrap_track(
        tkhd: Vec<u8>,
        mdhd: Vec<u8>,
        hdlr: Vec<u8>,
        stbl_parts: Vec<Vec<u8>>,
    ) -> Vec<u8> {
        let mut stbl_body = Vec::new();
        for p in stbl_parts {
            stbl_body.extend_from_slice(&p);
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
    }

    #[test]
    fn parses_synthetic_mov_with_qt_v1_wave_esds_and_co64() {
        let ftyp = atom(b"ftyp", b"qt  \x00\x00\x02\x00qt  ");
        let mdat_payload = b"VID0VID1VID2AUD0AUD1";
        let mdat = atom_ext64(b"mdat", mdat_payload);
        let mdat_data_start = ftyp.len() + 16;

        let vol_cfg = [0x00, 0x00, 0x01, 0x20, 0x00, 0xC4];
        let asc_cfg = [0x13, 0x90, 0x56, 0xE5, 0x00];

        let mut wave_body = Vec::new();
        wave_body.extend_from_slice(&atom(b"frma", b"mp4a"));
        wave_body.extend_from_slice(&make_esds(&asc_cfg));
        wave_body.extend_from_slice(&[0, 0, 0, 8, 0, 0, 0, 0]);
        let wave = atom(b"wave", &wave_body);

        let video_trak = wrap_track(
            make_tkhd_v0(1, 1024, 768),
            make_mdhd_v0(30_000, 3003),
            make_hdlr(b"vide"),
            vec![
                make_video_stsd(b"mp4v", 1024, 768, &make_esds(&vol_cfg)),
                make_stts(&[(3, 1001)]),
                make_stsc(&[(1, 2, 1), (2, 1, 1)]),
                make_stsz(0, &[4, 4, 4], None),
                make_co64(&[mdat_data_start as u64, (mdat_data_start + 8) as u64]),
                make_stss(&[1, 3]),
            ],
        );

        let audio_trak = wrap_track(
            make_tkhd_v0(2, 0, 0),
            make_mdhd_v0(22_050, 2048),
            make_hdlr(b"soun"),
            vec![
                make_audio_stsd_v1(b"mp4a", 2, 16, 22_050, &wave),
                make_stts(&[(2, 1024)]),
                make_stsc(&[(1, 1, 1)]),
                make_stsz(0, &[4, 4], None),
                make_stco(&[(mdat_data_start + 12) as u32, (mdat_data_start + 16) as u32]),
            ],
        );

        let mut moov_body = Vec::new();
        moov_body.extend_from_slice(&make_mvhd_v0(1000, 100));
        moov_body.extend_from_slice(&video_trak);
        moov_body.extend_from_slice(&audio_trak);
        let moov = atom(b"moov", &moov_body);

        let mut file = Vec::new();
        file.extend_from_slice(&ftyp);
        file.extend_from_slice(&mdat);
        file.extend_from_slice(&moov);

        let c = MovContainer::parse(&file).unwrap();
        assert_eq!(c.movie_timescale, 1000);
        assert_eq!(c.movie_duration, 100);

        let v = c.video.as_ref().unwrap();
        assert_eq!(v.codec, *b"mp4v");
        assert_eq!((v.width, v.height), (1024, 768));
        assert_eq!(v.esds_config, vol_cfg);
        assert_eq!(v.frame_count(), 3);
        assert_eq!(v.frame_micros(), 33_367);
        assert_eq!(c.video_sample(&file, 0).unwrap().0, b"VID0");
        assert_eq!(c.video_sample(&file, 1).unwrap().0, b"VID1");
        assert_eq!(c.video_sample(&file, 2).unwrap().0, b"VID2");
        assert!(v.samples[0].keyframe);
        assert!(!v.samples[1].keyframe);
        assert!(v.samples[2].keyframe);
        assert_eq!(v.samples[1].pts_ticks, 1001);
        assert_eq!(v.samples[2].pts_ticks, 2002);

        let a = c.audio.as_ref().unwrap();
        assert_eq!(a.codec, *b"mp4a");
        assert_eq!(a.sample_rate, 22_050);
        assert_eq!(a.channels, 2);
        assert_eq!(a.esds_config, asc_cfg);
        assert_eq!(c.audio_sample(&file, 0).unwrap().0, b"AUD0");
        assert_eq!(c.audio_sample(&file, 1).unwrap().0, b"AUD1");
        assert_eq!(a.samples[1].pts_ticks, 1024);
    }

    #[test]
    fn parses_qt_v2_sound_and_eof_sized_moov() {
        let mdat = atom(b"mdat", &[1, 2, 3, 4, 5, 6, 7, 8]);
        let asc_44100_mono = [0x12, 0x08];
        let audio_trak = wrap_track(
            make_tkhd_v0(1, 0, 0),
            make_mdhd_v0(44_100, 1024),
            make_hdlr(b"soun"),
            vec![
                make_audio_stsd_v2(b"mp4a", 1, 16, 44_100.0, &make_esds(&asc_44100_mono)),
                make_stts(&[(1, 1024)]),
                make_stsc(&[(1, 1, 1)]),
                make_stsz(8, &[], Some(1)),
                make_stco(&[8]),
            ],
        );
        let mut moov_body = make_mvhd_v0(1000, 23);
        moov_body.extend_from_slice(&audio_trak);

        let mut file = mdat;
        file.extend_from_slice(&0u32.to_be_bytes());
        file.extend_from_slice(b"moov");
        file.extend_from_slice(&moov_body);

        let c = MovContainer::parse(&file).unwrap();
        let a = c.audio.as_ref().unwrap();
        assert_eq!(a.sample_rate, 44_100);
        assert_eq!(a.channels, 1);
        assert_eq!(a.esds_config, asc_44100_mono);
        assert_eq!(
            c.audio_sample(&file, 0).unwrap().0,
            &[1, 2, 3, 4, 5, 6, 7, 8]
        );
    }

    #[test]
    fn parses_raw_pcm_twos_coalesced_by_chunk() {
        let pcm_bytes = [0x01u8, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
        let mdat = atom(b"mdat", &pcm_bytes);
        let audio_trak = wrap_track(
            make_tkhd_v0(1, 0, 0),
            make_mdhd_v0(22_050, 2),
            make_hdlr(b"soun"),
            vec![
                make_audio_stsd_v0(b"twos", 2, 16, 22_050, &[]),
                make_stts(&[(2, 1)]),
                make_stsc(&[(1, 2, 1)]),
                make_stsz(1, &[], Some(2)),
                make_stco(&[8]),
            ],
        );
        let mut moov_body = make_mvhd_v0(1000, 1);
        moov_body.extend_from_slice(&audio_trak);
        let mut file = mdat;
        file.extend_from_slice(&atom(b"moov", &moov_body));

        let c = MovContainer::parse(&file).unwrap();
        let a = c.audio.as_ref().unwrap();
        assert_eq!(a.codec, *b"twos");
        assert_eq!(a.samples.len(), 1);
        assert_eq!(a.samples[0].duration_ticks, 2);
        assert_eq!(c.audio_sample(&file, 0).unwrap().0, &pcm_bytes);
    }

    #[test]
    fn rejects_non_mov_and_truncated_inputs_without_panic() {
        assert!(matches!(
            MovContainer::parse(b""),
            Err(MovError::BadFormat(_))
        ));
        assert!(matches!(
            MovContainer::parse(b"SMK2\x00\x02\x00\x00\x00\x01\x00\x00"),
            Err(MovError::BadFormat(_))
        ));
        let truncated_ftyp = [0, 0, 0, 32, b'f', b't', b'y', b'p', 0, 0];
        assert!(matches!(
            MovContainer::parse(&truncated_ftyp),
            Err(MovError::Truncated(_))
        ));

        let huge_stsz = make_stsz(1, &[], Some(u32::MAX));
        let bad_trak = wrap_track(
            make_tkhd_v0(1, 16, 16),
            make_mdhd_v0(30, 1),
            make_hdlr(b"vide"),
            vec![
                make_video_stsd(b"mp4v", 16, 16, &[]),
                make_stts(&[(u32::MAX, 1)]),
                make_stsc(&[(1, 1, 1)]),
                huge_stsz,
                make_stco(&[0]),
            ],
        );
        let mut moov_body = make_mvhd_v0(1000, 1);
        moov_body.extend_from_slice(&bad_trak);
        let file = atom(b"moov", &moov_body);
        assert!(MovContainer::parse(&file).is_err());
    }

    #[test]
    fn parses_v1_headers_iso_mp4a_explicit_rate_and_sowt_raw() {
        let mut mvhd_v1 = vec![0u8; 108];
        mvhd_v1[16..20].copy_from_slice(&90_000u32.to_be_bytes());
        mvhd_v1[20..28].copy_from_slice(&180_000u64.to_be_bytes());

        let mut tkhd_v1 = vec![0u8; 92];
        tkhd_v1[16..20].copy_from_slice(&7u32.to_be_bytes());
        tkhd_v1[84..88].copy_from_slice(&(640u32 << 16).to_be_bytes());
        tkhd_v1[88..92].copy_from_slice(&(480u32 << 16).to_be_bytes());

        let mut mdhd_v1 = vec![0u8; 32];
        mdhd_v1[16..20].copy_from_slice(&48_000u32.to_be_bytes());
        mdhd_v1[20..28].copy_from_slice(&1024u64.to_be_bytes());

        // AAC-LC (2 = 00010), freq_idx = 15 (1111), 24-bit rate = 48000 (0x00BB80), channels = 1 (0001)
        let asc_explicit = [0x17, 0x80, 0x5D, 0xC0, 0x08];
        let mdat = atom(b"mdat", &[0xAA; 16]);
        let audio_trak = wrap_track(
            full_atom(b"tkhd", 1, &tkhd_v1),
            full_atom(b"mdhd", 1, &mdhd_v1),
            make_hdlr(b"soun"),
            vec![
                make_audio_stsd_v0(b"mp4a", 2, 16, 44_100, &make_esds(&asc_explicit)),
                make_stts(&[(1, 1024)]),
                make_stsc(&[(1, 1, 1)]),
                make_stsz(0, &[16], None),
                make_stco(&[8]),
            ],
        );
        let mut moov_body = full_atom(b"mvhd", 1, &mvhd_v1);
        moov_body.extend_from_slice(&audio_trak);
        let mut file = mdat;
        file.extend_from_slice(&atom(b"moov", &moov_body));

        let c = MovContainer::parse(&file).unwrap();
        assert_eq!(c.movie_timescale, 90_000);
        assert_eq!(c.movie_duration, 180_000);
        let a = c.audio.as_ref().unwrap();
        assert_eq!(a.track_id, 7);
        assert_eq!(a.sample_rate, 48_000);
        assert_eq!(a.channels, 1);

        for len in 0..file.len() {
            let _ = MovContainer::parse(&file[..len]);
        }

        for &(codec, expected_bits, frame_bytes) in &[(b"raw ", 8u16, 2usize), (b"sowt", 16u16, 4)]
        {
            let mdat_pcm = atom(b"mdat", &vec![0x55; frame_bytes * 3]);
            let trak = wrap_track(
                make_tkhd_v0(1, 0, 0),
                make_mdhd_v0(22_050, 3),
                make_hdlr(b"soun"),
                vec![
                    make_audio_stsd_v0(codec, 2, 0, 22_050, &[]),
                    make_stts(&[(3, 1)]),
                    make_stsc(&[(1, 3, 1)]),
                    make_stsz(1, &[], Some(3)),
                    make_stco(&[8]),
                ],
            );
            let mut body = make_mvhd_v0(1000, 1);
            body.extend_from_slice(&trak);
            let mut pcm_file = mdat_pcm;
            pcm_file.extend_from_slice(&atom(b"moov", &body));
            let parsed = MovContainer::parse(&pcm_file).unwrap();
            let track = parsed.audio.as_ref().unwrap();
            assert_eq!(track.codec, *codec);
            assert_eq!(track.sample_bits, expected_bits);
            assert_eq!(track.samples.len(), 1);
            assert_eq!(track.samples[0].size, frame_bytes * 3);
        }
    }

    #[test]
    fn caps_nested_wave_and_esds_descriptor_recursion_at_16() {
        let asc = [0x12, 0x10];
        let esds = make_esds(&asc);

        let wrap_waves = |depth: usize| {
            let mut cur = esds.clone();
            for _ in 0..depth {
                cur = atom(b"wave", &cur);
            }
            cur
        };

        assert_eq!(find_esds_config(&wrap_waves(16)).unwrap(), asc);
        assert!(matches!(
            find_esds_config(&wrap_waves(17)),
            Err(MovError::Corrupt(_))
        ));

        let wrap_esds_descriptors = |depth: usize| {
            let mut cur = vec![0x05, asc.len() as u8];
            cur.extend_from_slice(&asc);
            for i in 0..depth {
                let mut next = Vec::new();
                if i % 2 == 0 {
                    let body_len = 13 + cur.len();
                    next.push(0x04);
                    encode_desc_len(&mut next, body_len);
                    next.extend_from_slice(&[0u8; 13]);
                    next.extend_from_slice(&cur);
                } else {
                    let body_len = 3 + cur.len();
                    next.push(0x03);
                    encode_desc_len(&mut next, body_len);
                    next.extend_from_slice(&[0x00, 0x01, 0x00]);
                    next.extend_from_slice(&cur);
                }
                cur = next;
            }
            full_atom(b"esds", 0, &cur)
        };

        assert_eq!(find_esds_config(&wrap_esds_descriptors(16)).unwrap(), asc);
        assert!(matches!(
            find_esds_config(&wrap_esds_descriptors(17)),
            Err(MovError::Corrupt(_))
        ));
    }

    fn encode_desc_len(out: &mut Vec<u8>, len: usize) {
        let mut chunks = Vec::new();
        let mut rem = len;
        loop {
            chunks.push((rem & 0x7f) as u8);
            rem >>= 7;
            if rem == 0 {
                break;
            }
        }
        for i in (0..chunks.len()).rev() {
            let mut b = chunks[i];
            if i > 0 {
                b |= 0x80;
            }
            out.push(b);
        }
    }

    #[test]
    fn caps_stsz_fixed_sample_count_and_checks_stsc_coverage() {
        let over_limit = (MAX_SAMPLE_COUNT + 1) as u32;
        let mdat = atom(b"mdat", &[0xAA; 16]);

        let trak_over_cap = wrap_track(
            make_tkhd_v0(1, 16, 16),
            make_mdhd_v0(30, over_limit),
            make_hdlr(b"vide"),
            vec![
                make_video_stsd(b"mp4v", 16, 16, &[]),
                make_stts(&[(over_limit, 1)]),
                make_stsc(&[(1, over_limit, 1)]),
                make_stsz(1, &[], Some(over_limit)),
                make_stco(&[8]),
            ],
        );
        let mut moov_over = make_mvhd_v0(1000, 1);
        moov_over.extend_from_slice(&trak_over_cap);
        let mut file_over = mdat.clone();
        file_over.extend_from_slice(&atom(b"moov", &moov_over));
        assert!(matches!(
            MovContainer::parse(&file_over),
            Err(MovError::Corrupt(_))
        ));

        let trak_short_stsc = wrap_track(
            make_tkhd_v0(1, 16, 16),
            make_mdhd_v0(30, 500_000),
            make_hdlr(b"vide"),
            vec![
                make_video_stsd(b"mp4v", 16, 16, &[]),
                make_stts(&[(500_000, 1)]),
                make_stsc(&[(1, 1, 1)]),
                make_stsz(1, &[], Some(500_000)),
                make_stco(&[8]),
            ],
        );
        let mut moov_short = make_mvhd_v0(1000, 1);
        moov_short.extend_from_slice(&trak_short_stsc);
        let mut file_short = mdat;
        file_short.extend_from_slice(&atom(b"moov", &moov_short));
        assert!(matches!(
            MovContainer::parse(&file_short),
            Err(MovError::Corrupt(_))
        ));
    }
}
