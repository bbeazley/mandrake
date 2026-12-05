pub mod aac;
pub mod bits;
pub mod container;
pub mod mp4v;

use std::fmt;

pub use container::{AudioTrackInfo, FourCC, MovContainer, SampleEntry, VideoTrackInfo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovError {
    BadFormat(&'static str),
    Truncated(&'static str),
    Corrupt(&'static str),
    Unsupported(&'static str),
}

impl fmt::Display for MovError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MovError::BadFormat(what) => write!(f, "invalid MOV container: {what}"),
            MovError::Truncated(what) => write!(f, "MOV data truncated: {what}"),
            MovError::Corrupt(what) => write!(f, "corrupt MOV data: {what}"),
            MovError::Unsupported(what) => write!(f, "unsupported MOV feature: {what}"),
        }
    }
}

impl std::error::Error for MovError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovHeader {
    pub width: u32,
    pub height: u32,
    pub frame_count: u32,
    pub frame_micros: u32,
    pub sample_rate: u32,
    pub channels: u8,
}

impl MovHeader {
    pub fn fps(&self) -> f64 {
        if self.frame_micros == 0 {
            0.0
        } else {
            1_000_000.0 / f64::from(self.frame_micros)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioChunk {
    pub sample_rate: u32,
    pub channels: u8,
    pub samples: Vec<i16>,
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub index: u32,
    pub audio: Vec<AudioChunk>,
}

#[derive(Debug, Clone)]
pub struct Mov<'a> {
    data: &'a [u8],
    container: MovContainer,
    header: MovHeader,
}

impl<'a> Mov<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, MovError> {
        let container = MovContainer::parse(data)?;
        let video = container
            .video
            .as_ref()
            .ok_or(MovError::BadFormat("missing video track"))?;
        let (width, height) = if video.codec == *b"mp4v" && !video.esds_config.is_empty() {
            match mp4v::vol_dimensions(&video.esds_config)? {
                Some(dims) => dims,
                None => (video.width, video.height),
            }
        } else {
            (video.width, video.height)
        };
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(MovError::Corrupt("video dimensions"));
        }
        let (sample_rate, channels) = container
            .audio
            .as_ref()
            .map_or((0, 0), |a| (a.sample_rate, a.channels));
        let header = MovHeader {
            width,
            height,
            frame_count: video.frame_count(),
            frame_micros: video.frame_micros(),
            sample_rate,
            channels,
        };
        Ok(Self {
            data,
            container,
            header,
        })
    }

    pub fn header(&self) -> &MovHeader {
        &self.header
    }

    pub fn container(&self) -> &MovContainer {
        &self.container
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    pub fn validate_codecs(&self) -> Result<(), MovError> {
        let video_track = self
            .container
            .video
            .as_ref()
            .ok_or(MovError::BadFormat("missing video track"))?;
        mp4v::VideoDecoder::validate(video_track)?;
        if let Some(audio_track) = &self.container.audio {
            aac::AudioDecoder::validate(audio_track)?;
        }
        (self.header.width as usize)
            .checked_mul(self.header.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(MovError::Corrupt("frame buffer size overflow"))?;
        Ok(())
    }

    pub fn decoder(&self) -> Result<MovDecoder<'_>, MovError> {
        let video_track = self
            .container
            .video
            .as_ref()
            .ok_or(MovError::BadFormat("missing video track"))?;
        let video = mp4v::VideoDecoder::new(video_track)?;
        let audio = match &self.container.audio {
            Some(track) => Some(aac::AudioDecoder::new(track)?),
            None => None,
        };
        (self.header.width as usize)
            .checked_mul(self.header.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or(MovError::Corrupt("frame buffer size overflow"))?;
        Ok(MovDecoder {
            data: self.data,
            container: &self.container,
            video,
            audio,
            next_video: 0,
            next_audio: 0,
            rgba: Vec::new(),
        })
    }
}

pub struct MovDecoder<'a> {
    data: &'a [u8],
    container: &'a MovContainer,
    video: mp4v::VideoDecoder,
    audio: Option<aac::AudioDecoder>,
    next_video: usize,
    next_audio: usize,
    rgba: Vec<u8>,
}

impl MovDecoder<'_> {
    pub fn next_frame(&mut self) -> Result<Option<VideoFrame>, MovError> {
        let mut rgba = std::mem::take(&mut self.rgba);
        let res = self.next_frame_into(&mut rgba);
        self.rgba = rgba;
        res
    }

    pub fn next_frame_into(
        &mut self,
        out_rgba: &mut Vec<u8>,
    ) -> Result<Option<VideoFrame>, MovError> {
        let video_track = self
            .container
            .video
            .as_ref()
            .ok_or(MovError::BadFormat("missing video track"))?;
        let Some(&entry) = video_track.samples.get(self.next_video) else {
            return Ok(None);
        };
        let index = self.next_video as u32;
        self.next_video += 1;

        let sample_end = entry
            .offset
            .checked_add(entry.size)
            .ok_or(MovError::Corrupt("video sample offset overflow"))?;
        let sample = self
            .data
            .get(entry.offset..sample_end)
            .ok_or(MovError::Truncated("video sample"))?;
        self.video.decode_frame(sample, out_rgba)?;

        let mut audio = Vec::new();
        if let (Some(audio_dec), Some(audio_track)) = (&mut self.audio, &self.container.audio) {
            let mut frame_pcm = Vec::new();
            let video_ts = u128::from(video_track.timescale.max(1));
            let audio_ts = u128::from(audio_track.timescale.max(1));
            let video_end = u128::from(
                entry
                    .pts_ticks
                    .saturating_add(u64::from(entry.duration_ticks)),
            );

            while let Some(&a_entry) = audio_track.samples.get(self.next_audio) {
                if u128::from(a_entry.pts_ticks) * video_ts >= video_end * audio_ts {
                    break;
                }
                self.next_audio += 1;
                let a_end = a_entry
                    .offset
                    .checked_add(a_entry.size)
                    .ok_or(MovError::Corrupt("audio sample offset overflow"))?;
                let a_sample = self
                    .data
                    .get(a_entry.offset..a_end)
                    .ok_or(MovError::Truncated("audio sample"))?;
                audio_dec.decode_frame_append(a_sample, &mut frame_pcm)?;
            }

            if !frame_pcm.is_empty() {
                audio.push(AudioChunk {
                    sample_rate: audio_dec.sample_rate(),
                    channels: audio_dec.channels(),
                    samples: frame_pcm,
                });
            }
        }

        Ok(Some(VideoFrame { index, audio }))
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    pub fn position(&self) -> u32 {
        self.next_video as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mov_error_displays_cleanly() {
        let e = MovError::Unsupported("codec");
        assert!(e.to_string().contains("codec"));
    }

    #[test]
    fn rejects_invalid_data() {
        assert!(matches!(Mov::open(b"SMK2"), Err(MovError::BadFormat(_))));
    }
}
