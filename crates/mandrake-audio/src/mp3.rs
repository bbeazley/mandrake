use std::fmt;
use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek};
use std::path::Path;

use crate::mixer::{Channels, EngineChannelStatus, SoundBuffer};
use crate::output::SharedAudio;

#[derive(Debug)]
pub enum Mp3Error {
    Io(std::io::Error),
    FormatChanged,
    Empty,
}

impl fmt::Display for Mp3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "mp3 io error: {err}"),
            Self::FormatChanged => write!(f, "mp3 stream format changed mid-stream"),
            Self::Empty => write!(f, "mp3 stream contains no decodable audio frames"),
        }
    }
}

impl std::error::Error for Mp3Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::FormatChanged | Self::Empty => None,
        }
    }
}

impl From<std::io::Error> for Mp3Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<nanomp3::Error> for Mp3Error {
    fn from(err: nanomp3::Error) -> Self {
        match err {
            nanomp3::Error::Io(io_err) => Self::Io(io_err),
            nanomp3::Error::FormatChanged => Self::FormatChanged,
            _ => Self::Empty,
        }
    }
}

fn map_channels(channels: nanomp3::Channels) -> Channels {
    match channels {
        nanomp3::Channels::Mono => Channels::Mono,
        nanomp3::Channels::Stereo => Channels::Stereo,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedMp3 {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: Channels,
}

impl DecodedMp3 {
    pub fn frame_count(&self) -> usize {
        match self.channels {
            Channels::Mono => self.samples.len(),
            Channels::Stereo => self.samples.len() / 2,
        }
    }

    pub fn duration_secs(&self) -> f64 {
        if self.sample_rate == 0 {
            return 0.0;
        }
        self.frame_count() as f64 / self.sample_rate as f64
    }

    pub fn into_sound_buffer(self) -> SoundBuffer {
        SoundBuffer::F32 {
            channels: self.channels,
            sample_rate: self.sample_rate,
            samples: self.samples,
        }
    }

    pub fn to_sound_buffer(&self) -> SoundBuffer {
        SoundBuffer::F32 {
            channels: self.channels,
            sample_rate: self.sample_rate,
            samples: self.samples.clone(),
        }
    }

    pub fn to_pcm16(&self) -> Vec<i16> {
        self.samples
            .iter()
            .map(|&s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16)
            .collect()
    }
}

fn finish_decoded(decoded: nanomp3::Decoded<f32>) -> Result<DecodedMp3, Mp3Error> {
    if decoded.format_changed {
        return Err(Mp3Error::FormatChanged);
    }
    let channels = decoded.channels.map(map_channels).ok_or(Mp3Error::Empty)?;
    if decoded.sample_rate == 0 || decoded.samples.is_empty() {
        return Err(Mp3Error::Empty);
    }
    Ok(DecodedMp3 {
        samples: decoded.samples,
        sample_rate: decoded.sample_rate,
        channels,
    })
}

pub fn decode_mp3_bytes(bytes: &[u8]) -> Result<DecodedMp3, Mp3Error> {
    finish_decoded(nanomp3::decode_all::<f32>(bytes))
}

pub fn decode_mp3_file(path: impl AsRef<Path>) -> Result<DecodedMp3, Mp3Error> {
    let file = File::open(path)?;
    let decoded = nanomp3::decode_all_reader::<f32, _>(BufReader::new(file))?;
    finish_decoded(decoded)
}

pub struct Mp3Stream<R> {
    reader: nanomp3::Reader<R, f32>,
    sample_rate: u32,
    channels: Channels,
    eof: bool,
}

impl<R: Read + Seek> Mp3Stream<R> {
    pub fn from_reader(reader: R) -> Result<Self, Mp3Error> {
        let reader = nanomp3::Reader::<R, f32>::new(reader)?;
        let channels = reader.channels().map(map_channels).ok_or(Mp3Error::Empty)?;
        let sample_rate = reader.sample_rate();
        if sample_rate == 0 {
            return Err(Mp3Error::Empty);
        }
        Ok(Self {
            reader,
            sample_rate,
            channels,
            eof: false,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> Channels {
        self.channels
    }

    pub fn total_frames(&self) -> Option<u64> {
        self.reader.total_samples()
    }

    pub fn is_eof(&self) -> bool {
        self.eof
    }

    pub fn read_samples(&mut self, out: &mut [f32]) -> Result<usize, Mp3Error> {
        let count = self.reader.read(out)?;
        if count == 0 {
            self.eof = true;
        }
        Ok(count)
    }

    pub fn next_chunk(&mut self, max_frames: usize) -> Result<Option<SoundBuffer>, Mp3Error> {
        if self.eof || max_frames == 0 {
            return Ok(None);
        }
        let stride = self.channels as usize;
        let mut samples = vec![0.0f32; max_frames.saturating_mul(stride)];
        let mut filled = 0;
        while filled < samples.len() {
            let n = self.reader.read(&mut samples[filled..])?;
            if n == 0 {
                self.eof = true;
                break;
            }
            filled += n;
        }
        if filled == 0 {
            return Ok(None);
        }
        samples.truncate(filled - (filled % stride));
        if samples.is_empty() {
            return Ok(None);
        }
        Ok(Some(SoundBuffer::F32 {
            channels: self.channels,
            sample_rate: self.sample_rate,
            samples,
        }))
    }

    pub fn seek_frame(&mut self, frame: u64) -> Result<(), Mp3Error> {
        self.reader.seek(frame)?;
        self.eof = false;
        Ok(())
    }

    pub fn pump_channel(
        &mut self,
        audio: &SharedAudio,
        channel: usize,
        chunk_frames: usize,
    ) -> Result<bool, Mp3Error> {
        while !self.eof && audio.channel_status(channel) != EngineChannelStatus::Queued {
            match self.next_chunk(chunk_frames)? {
                Some(chunk) => audio.channel_queue(channel, &chunk, 1.0),
                None => break,
            }
        }
        Ok(!self.eof || audio.channel_status(channel) != EngineChannelStatus::Idle)
    }
}

impl Mp3Stream<Cursor<Vec<u8>>> {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, Mp3Error> {
        Self::from_reader(Cursor::new(bytes))
    }
}

impl Mp3Stream<BufReader<File>> {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, Mp3Error> {
        let file = File::open(path)?;
        Self::from_reader(BufReader::new(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_garbage_bytes_return_empty_error() {
        assert!(matches!(decode_mp3_bytes(&[]), Err(Mp3Error::Empty)));
        assert!(matches!(
            decode_mp3_bytes(b"not an mp3 stream at all"),
            Err(Mp3Error::Empty)
        ));
        assert!(matches!(
            Mp3Stream::from_bytes(Vec::new()),
            Err(Mp3Error::Empty)
        ));
    }

    #[test]
    fn decoded_mp3_helpers_and_pcm16_conversion() {
        let decoded = DecodedMp3 {
            samples: vec![-1.5, -1.0, 0.0, 0.5, 1.0, 1.5],
            sample_rate: 44_100,
            channels: Channels::Stereo,
        };
        assert_eq!(decoded.frame_count(), 3);
        assert!((decoded.duration_secs() - 3.0 / 44_100.0).abs() < 1e-9);
        let pcm16 = decoded.to_pcm16();
        assert_eq!(pcm16, vec![-32767, -32767, 0, 16384, 32767, 32767]);
        let buf = decoded.into_sound_buffer();
        assert_eq!(buf.channels(), Channels::Stereo);
        assert_eq!(buf.sample_rate(), 44_100);
        assert_eq!(buf.frame_count(), 3);
    }
}
