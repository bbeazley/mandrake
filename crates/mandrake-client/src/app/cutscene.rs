#[cfg(not(target_arch = "wasm32"))]
use super::cutscene_hd::{self, HdGpu, HdShown, HdStream};
use crate::audio_out::AudioLink;
use crate::clock::Instant;
use mandrake_audio::SoundBuffer;
use mandrake_dialogs::canvas::CanvasFit;
use mandrake_render::{InterfaceScaler, OverlayDraw, OverlayImage, OverlayLayer, OverlayRenderer};
use mandrake_view::interface_picture::InterfaceFilter;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::time::Duration;
use tracing::{info, warn};
use winit::event::{ElementState, WindowEvent};

pub(crate) const FOLDER: &str = "cutscenes";
pub(crate) const EXTENSIONS: [&str; 2] = ["mov", "smk"];
const UNSUPPORTED_EXTENSIONS: [&str; 1] = ["mpg"];
const CHANNEL: usize = 7;
const LEAD_FRAMES: usize = 8;

fn lead_frames(frame_micros: u32) -> usize {
    const TARGET_LEAD_MICROS: u32 = 500_000;
    const MAX_LEAD_FRAMES: usize = 16;
    (TARGET_LEAD_MICROS.div_ceil(frame_micros.max(1)) as usize).clamp(LEAD_FRAMES, MAX_LEAD_FRAMES)
}

fn resolve_cutscene_target<'a>(
    vfs: &dyn mandrake_common::VirtualFileSystem,
    game_dir: &Path,
    name: &'a str,
) -> Option<(PathBuf, &'a str)> {
    let parts: Vec<&str> = name
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    let (&file_name, sub_dirs) = parts.split_last()?;
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem);
    if stem.is_empty() {
        return None;
    }
    let mut dir = mandrake_common::fs_ci::vfs_find_ci_child_dir(vfs, game_dir, FOLDER)?;
    for sub in sub_dirs {
        dir = mandrake_common::fs_ci::vfs_find_ci_child_dir(vfs, &dir, sub)?;
    }
    Some((dir, stem))
}

fn find_with_extensions(game_dir: &Path, name: &str, extensions: &[&str]) -> Vec<PathBuf> {
    let vfs = mandrake_common::game_vfs();
    let Some((dir, stem)) = resolve_cutscene_target(vfs, game_dir, name) else {
        return Vec::new();
    };
    extensions
        .iter()
        .filter_map(|ext| {
            mandrake_common::fs_ci::vfs_find_ci_child_file(vfs, &dir, &format!("{stem}.{ext}"))
        })
        .collect()
}

pub(crate) fn candidates(game_dir: &Path, name: &str) -> Vec<PathBuf> {
    find_with_extensions(game_dir, name, &EXTENSIONS)
}

fn unsupported_candidates(game_dir: &Path, name: &str) -> Vec<PathBuf> {
    find_with_extensions(game_dir, name, &UNSUPPORTED_EXTENSIONS)
}

fn warn_unsupported_format(name: &str, path: &Path) {
    let file = path.file_name().map_or_else(
        || path.display().to_string(),
        |f| f.to_string_lossy().into_owned(),
    );
    warn!(
        "Warning: Skipping cutscene '{name}': '{file}' uses unsupported MPEG-1 (.mpg) format (supported: .mov, .smk)."
    );
}

pub(crate) fn found(game_dir: &Path, name: &str) -> bool {
    let found = !candidates(game_dir, name).is_empty();
    if !found {
        if let Some(path) = unsupported_candidates(game_dir, name).first() {
            warn_unsupported_format(name, path);
        } else {
            warn!("Warning: Unable to find cutscene '{name}'.");
        }
    }
    found
}

pub(crate) fn is_skip(event: &WindowEvent) -> bool {
    match event {
        WindowEvent::KeyboardInput { event, .. } => event.state == ElementState::Pressed,
        WindowEvent::MouseInput { state, .. } => *state == ElementState::Pressed,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Schedule {
    pub frame_micros: u32,
    pub frame_count: u32,
}

impl Schedule {
    pub(crate) fn frame_at(&self, elapsed: Duration) -> Option<u32> {
        let frame = elapsed.as_micros() / u128::from(self.frame_micros.max(1));
        (frame < u128::from(self.frame_count)).then_some(frame as u32)
    }
}

pub(crate) fn display_size(header: &mandrake_smacker::Header) -> (u32, u32) {
    let doubled = header.y_doubled || header.y_interlaced;
    (header.width, header.height * if doubled { 2 } else { 1 })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HdLookup {
    Off,
    File(Option<PathBuf>),
}

impl HdLookup {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn of_smk(smk: &Path) -> Self {
        Self::File(cutscene_hd::hd_path(smk))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn tfl_movie(id: mandrake_common::FourCC, on: bool) -> Self {
        if on {
            Self::File(cutscene_hd::tfl_hd_path(id))
        } else {
            Self::Off
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn of_smk(_smk: &Path) -> Self {
        Self::File(None)
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn tfl_movie(_id: mandrake_common::FourCC, _on: bool) -> Self {
        Self::Off
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn hd_display_size(hd: (u32, u32), stored: (u32, u32), display: (u32, u32)) -> (u32, u32) {
    let scale = |h: u32, s: u32, d: u32| {
        if s == 0 {
            h
        } else {
            (u64::from(h) * u64::from(d) / u64::from(s)) as u32
        }
    };
    (
        scale(hd.0, stored.0, display.0),
        scale(hd.1, stored.1, display.1),
    )
}

struct Decoded {
    index: u32,
    rgba: Vec<u8>,
    sound: Vec<Arc<SoundBuffer>>,
}

#[derive(Clone, Copy)]
enum CutsceneFormat {
    Smacker,
    Mov,
}

struct FilmInfo {
    format: CutsceneFormat,
    schedule: Schedule,
    size: (u32, u32),
    stored: (u32, u32),
    fps: f64,
    rows_doubled: bool,
}

fn format_fourcc(code: [u8; 4]) -> String {
    if code.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
        String::from_utf8_lossy(&code).into_owned()
    } else {
        format!(
            "0x{:02X}{:02X}{:02X}{:02X}",
            code[0], code[1], code[2], code[3]
        )
    }
}

fn describe_mov_error(mov: &mandrake_mov::Mov<'_>, err: mandrake_mov::MovError) -> String {
    match err {
        mandrake_mov::MovError::Unsupported(reason) if reason.contains("video codec") => {
            if let Some(video) = &mov.container().video {
                return format!(
                    "unsupported MOV video codec '{}' (supported: mp4v)",
                    format_fourcc(video.codec)
                );
            }
            err.to_string()
        }
        mandrake_mov::MovError::Unsupported(reason) if reason.contains("audio codec") => {
            if let Some(audio) = &mov.container().audio {
                return format!(
                    "unsupported MOV audio codec '{}' (supported: mp4a, raw , twos, sowt)",
                    format_fourcc(audio.codec)
                );
            }
            err.to_string()
        }
        other => other.to_string(),
    }
}

fn open_film(data: &[u8]) -> Result<FilmInfo, String> {
    match mandrake_smacker::Smacker::open(data) {
        Ok(smk) => {
            let header = smk.header();
            Ok(FilmInfo {
                format: CutsceneFormat::Smacker,
                schedule: Schedule {
                    frame_micros: header.frame_micros,
                    frame_count: header.frame_count,
                },
                size: display_size(header),
                stored: (header.width, header.height),
                fps: header.fps(),
                rows_doubled: header.y_doubled || header.y_interlaced,
            })
        }
        Err(smk_err) => match mandrake_mov::Mov::open(data) {
            Ok(mov) => {
                mov.validate_codecs()
                    .map_err(|e| describe_mov_error(&mov, e))?;
                let header = mov.header();
                Ok(FilmInfo {
                    format: CutsceneFormat::Mov,
                    schedule: Schedule {
                        frame_micros: header.frame_micros,
                        frame_count: header.frame_count,
                    },
                    size: (header.width, header.height),
                    stored: (header.width, header.height),
                    fps: header.fps(),
                    rows_doubled: false,
                })
            }
            Err(mandrake_mov::MovError::BadFormat(reason)) => {
                Err(format!("{smk_err}; invalid MOV container: {reason}"))
            }
            Err(mov_err) => Err(mov_err.to_string()),
        },
    }
}

fn pcm16_sound(
    channels: u8,
    sample_rate: u32,
    samples: Vec<i16>,
    device_rate: u32,
) -> Option<Arc<SoundBuffer>> {
    let buffer = SoundBuffer::from_pcm16_interleaved(u16::from(channels), sample_rate, samples)?;
    let buffer = if sample_rate == device_rate || device_rate == 0 {
        buffer
    } else {
        mandrake_audio::resample_buffer(&buffer, device_rate)
    };
    Some(Arc::new(buffer))
}

fn decode(
    format: CutsceneFormat,
    data: Vec<u8>,
    device_rate: Option<u32>,
    out: SyncSender<Decoded>,
    recycle: Receiver<Vec<u8>>,
) {
    match format {
        CutsceneFormat::Smacker => decode_smacker(&data, device_rate, out, recycle),
        CutsceneFormat::Mov => decode_mov(&data, device_rate, out, recycle),
    }
}

fn decode_smacker(
    data: &[u8],
    device_rate: Option<u32>,
    out: SyncSender<Decoded>,
    recycle: Receiver<Vec<u8>>,
) {
    let Ok(smk) = mandrake_smacker::Smacker::open(data) else {
        return;
    };
    let mut decoder = smk.decoder();
    loop {
        let frame = match decoder.next_frame() {
            Ok(Some(frame)) => frame,
            Ok(None) => return,
            Err(e) => {
                warn!("cutscene: frame {}: {e}", decoder.position());
                return;
            }
        };
        let sound = device_rate.map_or_else(Vec::new, |rate| {
            frame
                .audio
                .iter()
                .take(1)
                .filter_map(|chunk| {
                    pcm16_sound(
                        chunk.channels,
                        chunk.sample_rate,
                        chunk.samples.to_i16(),
                        rate,
                    )
                })
                .collect()
        });
        let mut rgba = recycle.try_recv().unwrap_or_default();
        decoder.rgba_into(&mut rgba);
        let decoded = Decoded {
            index: frame.index,
            rgba,
            sound,
        };
        if out.send(decoded).is_err() {
            return;
        }
    }
}

fn decode_mov(
    data: &[u8],
    device_rate: Option<u32>,
    out: SyncSender<Decoded>,
    recycle: Receiver<Vec<u8>>,
) {
    let Ok(mov) = mandrake_mov::Mov::open(data) else {
        return;
    };
    let Ok(mut decoder) = mov.decoder() else {
        return;
    };
    loop {
        let mut rgba = recycle.try_recv().unwrap_or_default();
        let frame = match decoder.next_frame_into(&mut rgba) {
            Ok(Some(frame)) => frame,
            Ok(None) => return,
            Err(e) => {
                warn!("cutscene: frame {}: {e}", decoder.position());
                return;
            }
        };
        let sound = device_rate.map_or_else(Vec::new, |rate| {
            frame
                .audio
                .into_iter()
                .filter_map(|chunk| {
                    pcm16_sound(chunk.channels, chunk.sample_rate, chunk.samples, rate)
                })
                .collect()
        });
        let decoded = Decoded {
            index: frame.index,
            rgba,
            sound,
        };
        if out.send(decoded).is_err() {
            return;
        }
    }
}

fn validate_frame_upload(
    stored: (u32, u32),
    display: (u32, u32),
    rgba_len: usize,
    max_texture_dim: u32,
) -> Result<(), String> {
    let (w, h) = stored;
    if w == 0 || h == 0 || display.0 == 0 || display.1 == 0 {
        return Err(format!(
            "zero dimensions stored={w}x{h} display={}x{}",
            display.0, display.1
        ));
    }
    if w.max(h) > max_texture_dim || display.0.max(display.1) > max_texture_dim {
        return Err(format!(
            "dimensions stored={w}x{h} display={}x{} exceed max texture dimension {max_texture_dim}",
            display.0, display.1
        ));
    }
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(4));
    if expected != Some(rgba_len) {
        return Err(format!(
            "RGBA byte count {rgba_len} does not match stored {w}x{h}"
        ));
    }
    Ok(())
}

#[derive(Debug, Default, Clone, Copy)]
struct Cost {
    frames: u32,
    total: Duration,
    max: Duration,
    last: Duration,
}

struct FilmGpu {
    overlay: OverlayRenderer,
    scaler: InterfaceScaler,
    image: OverlayImage,
    drawn: Option<u32>,
}

#[cfg(not(target_arch = "wasm32"))]
struct Hd {
    stream: HdStream,
    frame: Option<HdShown>,
    fresh: bool,
    gpu: Option<HdGpu>,
    late: u32,
    first_late: Option<u32>,
    uploads: u32,
    upload_total: Duration,
    upload_max: Duration,
    opened: Instant,
}

#[cfg(not(target_arch = "wasm32"))]
const HD_FIRST_FRAME_WAIT: Duration = Duration::from_secs(3);

pub(crate) struct Cutscene {
    path: PathBuf,
    schedule: Schedule,
    size: (u32, u32),
    stored: (u32, u32),
    frames: Receiver<Decoded>,
    recycle: SyncSender<Vec<u8>>,
    ahead: VecDeque<Decoded>,
    lead_frames: usize,
    showing: Option<(u32, Vec<u8>)>,
    started: Option<Instant>,
    decoder_done: bool,
    over: bool,
    link: Option<AudioLink>,
    gpu: Option<FilmGpu>,
    cost: Cost,
    #[cfg(not(target_arch = "wasm32"))]
    hd: Option<Hd>,
}

impl Cutscene {
    pub(crate) fn open(
        game_dir: &Path,
        name: &str,
        link: Option<AudioLink>,
        hd: bool,
    ) -> Option<Self> {
        let playable = candidates(game_dir, name);
        if playable.is_empty() {
            if let Some(path) = unsupported_candidates(game_dir, name).first() {
                warn_unsupported_format(name, path);
            }
            return None;
        }
        for path in playable {
            match Self::start(&path, link.clone(), hd) {
                Ok(cutscene) => return Some(cutscene),
                Err(e) => {
                    let file = path.file_name().map_or_else(
                        || path.display().to_string(),
                        |f| f.to_string_lossy().into_owned(),
                    );
                    warn!("Warning: Skipping cutscene '{file}' ({e}).");
                }
            }
        }
        None
    }

    pub(crate) fn from_data(
        name: &str,
        data: Vec<u8>,
        link: Option<AudioLink>,
        hd: HdLookup,
    ) -> Option<Self> {
        match Self::start_data(Path::new(name), data, link, hd) {
            Ok(cutscene) => Some(cutscene),
            Err(e) => {
                warn!("Warning: Failed to play cutscene '{name}' ({e}).");
                None
            }
        }
    }

    fn start(path: &Path, link: Option<AudioLink>, hd: bool) -> Result<Self, String> {
        let data = crate::game_files::read(path).map_err(|e| e.to_string())?;
        let hd = if hd {
            HdLookup::of_smk(path)
        } else {
            HdLookup::Off
        };
        Self::start_data(path, data, link, hd)
    }

    fn start_data(
        path: &Path,
        data: Vec<u8>,
        link: Option<AudioLink>,
        hd: HdLookup,
    ) -> Result<Self, String> {
        let info = open_film(&data)?;
        let hd = match info.format {
            CutsceneFormat::Smacker => hd,
            CutsceneFormat::Mov => HdLookup::Off,
        };
        let lead = lead_frames(info.schedule.frame_micros);
        let device_rate = link.as_ref().map(|link| link.audio.device_rate());
        let (send, frames) = sync_channel(lead);
        let (recycle, recycle_rx) = sync_channel(lead + 2);
        let format = info.format;
        std::thread::Builder::new()
            .name("cutscene".to_owned())
            .spawn(move || decode(format, data, device_rate, send, recycle_rx))
            .map_err(|e| e.to_string())?;
        if let Some(link) = &link {
            link.audio.channel_stop(CHANNEL);
            link.audio.channel_set_gains(CHANNEL, 1.0, 1.0);
        }
        info!(
            "cutscene: {} ({}x{}, {} frames at {:.2} fps{})",
            path.display(),
            info.stored.0,
            info.stored.1,
            info.schedule.frame_count,
            info.fps,
            if info.rows_doubled {
                ", rows doubled"
            } else {
                ""
            }
        );
        #[cfg(target_arch = "wasm32")]
        let _ = hd;
        Ok(Self {
            #[cfg(not(target_arch = "wasm32"))]
            hd: match hd {
                HdLookup::Off => None,
                HdLookup::File(hd_path) => Self::start_hd(hd_path, info.schedule.frame_count),
            },
            path: path.to_path_buf(),
            schedule: info.schedule,
            size: info.size,
            stored: info.stored,
            frames,
            recycle,
            ahead: VecDeque::new(),
            lead_frames: lead,
            showing: None,
            started: None,
            decoder_done: false,
            over: false,
            link,
            gpu: None,
            cost: Cost::default(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_hd(hd_path: Option<PathBuf>, frame_count: u32) -> Option<Hd> {
        let (data, ivf) = match cutscene_hd::choose(hd_path.as_deref(), frame_count) {
            cutscene_hd::Choice::Hd { data, ivf } => (data, ivf),
            cutscene_hd::Choice::Smk(why) => {
                match why {
                    Some(why) => cutscene_hd::warn_fallback(&why),
                    None => info!(
                        "cutscene-hd: no HD film at {}",
                        hd_path
                            .map_or_else(|| "(no data folder)".into(), |p| p.display().to_string())
                    ),
                }
                return None;
            }
        };
        let (w, h) = (ivf.header.width, ivf.header.height);
        let stream = match HdStream::start(data, ivf) {
            Ok(stream) => stream,
            Err(e) => {
                cutscene_hd::warn_fallback(&e);
                return None;
            }
        };
        info!(
            "cutscene-hd: {} ({w}x{h}, {frame_count} frames) in place of the .smk's pictures",
            hd_path.map(|p| p.display().to_string()).unwrap_or_default()
        );
        Some(Hd {
            stream,
            frame: None,
            fresh: false,
            gpu: None,
            late: 0,
            first_late: None,
            uploads: 0,
            upload_total: Duration::ZERO,
            upload_max: Duration::ZERO,
            opened: Instant::now(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn drop_hd(&mut self, why: &str) {
        cutscene_hd::warn_fallback(why);
        self.hd = None;
        if let Some(gpu) = &mut self.gpu {
            gpu.drawn = None;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn fill_hd(&mut self) -> bool {
        let Some(hd) = &mut self.hd else {
            return true;
        };
        if let Err(e) = hd.stream.fill() {
            self.drop_hd(&e);
            return true;
        }
        if self.started.is_some() || hd.stream.has_first() {
            return true;
        }
        if hd.stream.is_drained() {
            self.drop_hd("the decoder gave no frames");
            return true;
        }
        if hd.opened.elapsed() > HD_FIRST_FRAME_WAIT {
            self.drop_hd("its first frame took too long");
            return true;
        }
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn show_hd(&mut self, due: u32) {
        let Some(hd) = &mut self.hd else {
            return;
        };
        if let Some(frame) = hd.stream.take_due(due) {
            if frame.index < due {
                hd.late += 1;
                hd.first_late.get_or_insert(frame.index);
            }
            if let Some(old) = hd.frame.replace(frame) {
                hd.stream.release(old);
            }
            hd.fresh = true;
        } else if hd.stream.is_drained() && hd.frame.as_ref().is_none_or(|f| f.index < due) {
            self.drop_hd("the decoder stopped before the film's end");
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.over
    }

    pub(crate) fn skip(&mut self) {
        if !self.over {
            info!(
                "cutscene: skipped at frame {:?}",
                self.showing.as_ref().map(|s| s.0)
            );
        }
        self.finish();
    }

    fn finish(&mut self) {
        if self.over {
            return;
        }
        self.over = true;
        if let Some(link) = &self.link {
            link.audio.channel_stop(CHANNEL);
        }
        if self.cost.frames > 0 {
            let mean = self.cost.total / self.cost.frames;
            info!(
                "cutscene: {} over; main-thread cost per frame {:.3} ms mean, {:.3} ms max ({:.1}% / {:.1}% of 4 ms)",
                self.path.display(),
                mean.as_secs_f64() * 1e3,
                self.cost.max.as_secs_f64() * 1e3,
                mean.as_secs_f64() / 0.004 * 100.0,
                self.cost.max.as_secs_f64() / 0.004 * 100.0,
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(hd) = &self.hd
            && hd.uploads > 0
        {
            info!(
                "cutscene-hd: {} frames converted, {:.3} ms mean, {:.3} ms max on the main thread; {} shown late (the first: {:?})",
                hd.uploads,
                hd.upload_total.as_secs_f64() * 1e3 / f64::from(hd.uploads),
                hd.upload_max.as_secs_f64() * 1e3,
                hd.late,
                hd.first_late,
            );
        }
    }

    fn fill(&mut self) {
        while !self.decoder_done && self.ahead.len() < self.lead_frames {
            match self.frames.try_recv() {
                Ok(frame) => {
                    if let Some(link) = &self.link {
                        for sound in &frame.sound {
                            link.audio.channel_queue_resampled(CHANNEL, sound.clone());
                        }
                    }
                    self.ahead.push_back(frame);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.decoder_done = true,
            }
        }
    }

    pub(crate) fn update(&mut self, now: Instant) {
        if self.over {
            return;
        }
        let started = Instant::now();
        #[cfg(not(target_arch = "wasm32"))]
        if !self.fill_hd() {
            return;
        }
        self.fill();
        let start = match self.started {
            Some(start) => start,
            None if !self.ahead.is_empty() => *self.started.insert(now),
            None if self.decoder_done => {
                warn!("cutscene: {} has no frames", self.path.display());
                self.finish();
                return;
            }
            None => return,
        };
        let Some(due) = self.schedule.frame_at(now.saturating_duration_since(start)) else {
            self.finish();
            return;
        };
        while let Some(next) = self.ahead.front() {
            if next.index > due {
                break;
            }
            let frame = self.ahead.pop_front().expect("front was there");
            if let Some((_, old_rgba)) = self.showing.replace((frame.index, frame.rgba)) {
                let _ = self.recycle.try_send(old_rgba);
            }
        }
        if self.decoder_done
            && self.ahead.is_empty()
            && self
                .showing
                .as_ref()
                .is_some_and(|s| s.0 + 1 < self.schedule.frame_count && due > s.0)
        {
            warn!(
                "cutscene: {} ended early after frame {} of {}",
                self.path.display(),
                self.showing.as_ref().map_or(0, |s| s.0 + 1),
                self.schedule.frame_count,
            );
            self.finish();
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.show_hd(due);
        self.fill();
        self.note_cost(started.elapsed());
    }

    fn note_cost(&mut self, spent: Duration) {
        self.cost.frames += 1;
        self.cost.total += spent;
        self.cost.max = self.cost.max.max(spent);
        self.cost.last = spent;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        window: (u32, u32),
        filter: InterfaceFilter,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(hd) = &mut self.hd {
            hd.stream.attach(device, queue);
        }
        let Some((_, rgba)) = &self.showing else {
            return;
        };
        let max_dim = device.limits().max_texture_dimension_2d;
        if let Err(reason) = validate_frame_upload(self.stored, self.size, rgba.len(), max_dim) {
            warn!("cutscene: {} invalid frame ({reason})", self.path.display());
            self.finish();
            return;
        }
        let started = Instant::now();
        let (w, h) = self.stored;
        self.gpu.get_or_insert_with(|| {
            let overlay = OverlayRenderer::new(device, format);
            let image = overlay.create_image(device, queue, w, h, rgba);
            FilmGpu {
                overlay,
                scaler: InterfaceScaler::new(device, format),
                image,
                drawn: None,
            }
        });
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut size = self.size;
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut hd_shows = false;
        #[cfg(not(target_arch = "wasm32"))]
        let mut hd_bad_dim = None;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(hd) = &mut self.hd
            && let Some(frame) = &hd.frame
        {
            if frame.size.0 == 0 || frame.size.1 == 0 || frame.size.0.max(frame.size.1) > max_dim {
                hd_bad_dim = Some(frame.size);
            } else {
                let gpu = self.gpu.as_mut().expect("initialized above");
                size = hd_display_size(frame.size, self.stored, self.size);
                hd_shows = true;
                if hd.fresh
                    && let Some(layout) = hd.stream.layout()
                {
                    let t = Instant::now();
                    let hd_gpu = hd
                        .gpu
                        .get_or_insert_with(|| HdGpu::new(device, gpu.scaler.format, layout));
                    let layer = gpu.scaler.layer_view(device, frame.size);
                    hd_gpu.draw(encoder, layer, frame);
                    hd.fresh = false;
                    gpu.drawn = None;
                    let spent = t.elapsed();
                    hd.uploads += 1;
                    hd.upload_total += spent;
                    hd.upload_max = hd.upload_max.max(spent);
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((hd_w, hd_h)) = hd_bad_dim {
            self.drop_hd(&format!(
                "HD frame {hd_w}x{hd_h} exceeds max texture dimension {max_dim}"
            ));
        }
        let Some((index, rgba)) = &self.showing else {
            return;
        };
        let gpu = self.gpu.as_mut().expect("initialized above");
        gpu.overlay.begin_frame();
        gpu.scaler.begin_frame();
        if !hd_shows && gpu.drawn != Some(*index) {
            OverlayRenderer::update_image(queue, &gpu.image, rgba);
            let mut draw = OverlayDraw::at(OverlayLayer::Dialog, &gpu.image, 0, 0, 0xff);
            draw.dst = [0, 0, self.size.0 as i32, self.size.1 as i32];
            let layer = gpu.scaler.layer_view(device, self.size);
            gpu.overlay
                .encode_cleared(device, queue, encoder, layer, self.size, &[draw]);
            gpu.drawn = Some(*index);
        }
        let fit = CanvasFit::new(window, size);
        gpu.scaler.composite_into(
            queue,
            encoder,
            target,
            Some([fit.origin.0, fit.origin.1, fit.size.0, fit.size.1]),
            window,
            filter,
        );
        let spent = started.elapsed();
        self.cost.total += spent;
        self.cost.max = self.cost.max.max(self.cost.last + spent);
    }
}

impl Drop for Cutscene {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::event::{DeviceId, MouseButton};

    const FILM_FPS15: Schedule = Schedule {
        frame_micros: 66_660,
        frame_count: 892,
    };

    #[test]
    fn frames_show_at_their_time_and_the_film_ends_after_the_last() {
        let s = FILM_FPS15;
        let at = |ms: u64| s.frame_at(Duration::from_millis(ms));
        assert_eq!(at(0), Some(0));
        assert_eq!(at(66), Some(0));
        assert_eq!(at(67), Some(1));
        assert_eq!(at(1000), Some(15));
        assert_eq!(at(59_390), Some(890));
        assert_eq!(at(59_400), Some(891));
        assert_eq!(at(59_460), Some(891));
        assert_eq!(at(59_461), None);
        let ten = Schedule {
            frame_micros: 100_000,
            frame_count: 3,
        };
        assert_eq!(ten.frame_at(Duration::from_millis(299)), Some(2));
        assert_eq!(ten.frame_at(Duration::from_millis(300)), None);
    }

    #[test]
    fn a_press_of_a_button_skips_and_a_release_or_a_move_doesnt() {
        let device_id = DeviceId::dummy();
        let mouse = |state| WindowEvent::MouseInput {
            device_id,
            state,
            button: MouseButton::Right,
        };
        assert!(is_skip(&mouse(ElementState::Pressed)));
        assert!(!is_skip(&mouse(ElementState::Released)));
        assert!(!is_skip(&WindowEvent::CursorMoved {
            device_id,
            position: winit::dpi::PhysicalPosition::new(1.0, 2.0),
        }));
        assert!(!is_skip(&WindowEvent::Focused(true)));
    }

    #[test]
    fn an_hd_frame_shows_in_the_films_shape() {
        assert_eq!(
            hd_display_size((2560, 1056), (640, 264), (640, 264)),
            (2560, 1056)
        );
        assert_eq!(
            hd_display_size((2560, 768), (640, 192), (640, 384)),
            (2560, 1536)
        );
        assert_eq!(hd_display_size((8, 8), (0, 0), (0, 0)), (8, 8));
    }

    fn synthetic_smk4() -> Vec<u8> {
        let mut f = vec![0u8; 104];
        f[0..4].copy_from_slice(b"SMK4");
        f[4] = 4;
        f[8] = 4;
        f[12] = 1;
        f[16] = 100;
        let mut bits = vec![0u8, 0, 0, 1, 1, 0];
        bits.extend((0..8).map(|i| (0x03u8 >> i) & 1));
        bits.extend([0, 1, 0]);
        bits.extend((0..8).map(|i| (0x2au8 >> i) & 1));
        bits.push(0);
        for _ in 0..3 {
            bits.extend((0..16).map(|i| ((0x0101u16 >> i) & 1) as u8));
        }
        bits.extend([0, 0]);
        let mut trees = vec![0u8; bits.len().div_ceil(8)];
        for (i, &b) in bits.iter().enumerate() {
            trees[i / 8] |= b << (i % 8);
        }
        f[52..56].copy_from_slice(&(trees.len() as u32).to_le_bytes());
        f.extend(4u32.to_le_bytes());
        f.push(0);
        f.extend(&trees);
        f.extend([0u8; 4]);
        f
    }

    #[test]
    fn the_name_takes_each_extension_in_the_engines_order() {
        let dir = std::env::temp_dir().join(format!("m2-cutscene-{}", std::process::id()));
        let folder = dir.join(FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        assert!(candidates(&dir, "prologue.smk").is_empty());
        assert!(!found(&dir, "prologue.smk"));
        std::fs::write(folder.join("prologue.mpg"), b"").unwrap();
        assert!(candidates(&dir, "prologue.smk").is_empty());
        assert!(!found(&dir, "prologue"));
        assert!(Cutscene::open(&dir, "prologue", None, false).is_none());

        std::fs::write(folder.join("prologue.smk"), b"").unwrap();
        std::fs::write(folder.join("prologue.mov"), b"").unwrap();
        let names: Vec<_> = candidates(&dir, "prologue.smk")
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["prologue.mov", "prologue.smk"]);
        assert!(found(&dir, "prologue"));
        assert!(Cutscene::open(&dir, "prologue.smk", None, false).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn candidates_resolve_case_insensitively_and_support_subpaths() {
        let dir = std::env::temp_dir().join(format!("m2-cutscene-ci-{}", std::process::id()));
        let folder = dir.join("Cutscenes");
        let sub = folder.join("Bonus");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(folder.join("PROLOGUE.SMK"), b"").unwrap();
        std::fs::write(folder.join("Prologue.Mov"), b"").unwrap();
        std::fs::write(folder.join("ONLY_MPG.MPG"), b"").unwrap();
        std::fs::write(sub.join("01_Intro.SMK"), b"").unwrap();

        let names: Vec<_> = candidates(&dir, "prologue.smk")
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Prologue.Mov", "PROLOGUE.SMK"]);
        assert!(found(&dir, "PROLOGUE"));

        let sub_names: Vec<_> = candidates(&dir, "bonus/01_intro.smk")
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(sub_names, ["01_Intro.SMK"]);
        assert!(found(&dir, "bonus\\01_intro"));

        assert!(!found(&dir, "only_mpg"));
        assert_eq!(
            unsupported_candidates(&dir, "only_mpg")
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            ["ONLY_MPG.MPG"]
        );
        assert!(candidates(&dir, "../escape").is_empty());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unsupported_mov_falls_back_to_playable_smk() {
        let unsupported = synthetic_mov_with_video_codec(b"SVQ3");
        let err = open_film(&unsupported)
            .err()
            .expect("SVQ3 must be rejected");
        assert!(err.contains("SVQ3"), "{err}");

        let dir = std::env::temp_dir().join(format!("m2-cutscene-fallback-{}", std::process::id()));
        let folder = dir.join("Cutscenes");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Intro.Mov"), &unsupported).unwrap();
        std::fs::write(folder.join("INTRO.SMK"), synthetic_smk4()).unwrap();

        let found_candidates: Vec<_> = candidates(&dir, "intro")
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(found_candidates, ["Intro.Mov", "INTRO.SMK"]);

        let film = Cutscene::open(&dir, "intro", None, false)
            .expect("should fall through from unsupported .mov to playable .smk");
        assert_eq!(
            film.path.file_name().and_then(|n| n.to_str()),
            Some("INTRO.SMK")
        );
        drop(film);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn early_decoder_stop_ends_after_last_decoded_frame() {
        let (send, frames) = sync_channel(4);
        send.send(Decoded {
            index: 0,
            rgba: vec![0; 4],
            sound: Vec::new(),
        })
        .unwrap();
        send.send(Decoded {
            index: 1,
            rgba: vec![0; 4],
            sound: Vec::new(),
        })
        .unwrap();
        drop(send);

        let mut film = Cutscene {
            path: PathBuf::from("damaged.smk"),
            schedule: Schedule {
                frame_count: 100,
                ..FILM_FPS15
            },
            size: (1, 1),
            stored: (1, 1),
            frames,
            recycle: sync_channel(4).0,
            ahead: VecDeque::new(),
            lead_frames: LEAD_FRAMES,
            showing: None,
            started: None,
            decoder_done: false,
            over: false,
            link: None,
            gpu: None,
            cost: Cost::default(),
            #[cfg(not(target_arch = "wasm32"))]
            hd: None,
        };
        let t0 = Instant::now();
        film.update(t0);
        assert!(!film.is_over());
        assert_eq!(film.showing.as_ref().map(|s| s.0), Some(0));

        film.update(t0 + Duration::from_millis(70));
        assert!(!film.is_over());
        assert_eq!(film.showing.as_ref().map(|s| s.0), Some(1));

        film.update(t0 + Duration::from_millis(140));
        assert!(film.is_over());
    }

    #[test]
    fn lead_frames_scales_with_frame_rate() {
        assert_eq!(lead_frames(66_660), 8);
        assert_eq!(lead_frames(33_367), 15);
        assert_eq!(lead_frames(16_667), 16);
        assert_eq!(lead_frames(100_000), 8);
    }

    fn synthetic_mov_with_video_codec(codec: &[u8; 4]) -> Vec<u8> {
        let atom = |fourcc: &[u8; 4], body: &[u8]| {
            let mut out = Vec::with_capacity(8 + body.len());
            out.extend_from_slice(&((8 + body.len()) as u32).to_be_bytes());
            out.extend_from_slice(fourcc);
            out.extend_from_slice(body);
            out
        };
        let full_atom = |fourcc: &[u8; 4], body: &[u8]| {
            let mut full = Vec::with_capacity(4 + body.len());
            full.extend_from_slice(&[0u8; 4]);
            full.extend_from_slice(body);
            atom(fourcc, &full)
        };

        let mdat = atom(b"mdat", &[0xAA; 4]);

        let mut mvhd_body = vec![0u8; 96];
        mvhd_body[8..12].copy_from_slice(&1000u32.to_be_bytes());
        mvhd_body[12..16].copy_from_slice(&33u32.to_be_bytes());
        let mvhd = full_atom(b"mvhd", &mvhd_body);

        let mut tkhd_body = vec![0u8; 80];
        tkhd_body[8..12].copy_from_slice(&1u32.to_be_bytes());
        tkhd_body[72..76].copy_from_slice(&(16u32 << 16).to_be_bytes());
        tkhd_body[76..80].copy_from_slice(&(16u32 << 16).to_be_bytes());
        let tkhd = full_atom(b"tkhd", &tkhd_body);

        let mut mdhd_body = vec![0u8; 20];
        mdhd_body[8..12].copy_from_slice(&30u32.to_be_bytes());
        mdhd_body[12..16].copy_from_slice(&1u32.to_be_bytes());
        let mdhd = full_atom(b"mdhd", &mdhd_body);

        let mut hdlr_body = vec![0u8; 20];
        hdlr_body[0..4].copy_from_slice(b"mhlr");
        hdlr_body[4..8].copy_from_slice(b"vide");
        let hdlr = full_atom(b"hdlr", &hdlr_body);

        let mut entry = vec![0u8; 86];
        entry[0..4].copy_from_slice(&86u32.to_be_bytes());
        entry[4..8].copy_from_slice(codec);
        entry[32..34].copy_from_slice(&16u16.to_be_bytes());
        entry[34..36].copy_from_slice(&16u16.to_be_bytes());
        let mut stsd_body = Vec::with_capacity(4 + entry.len());
        stsd_body.extend_from_slice(&1u32.to_be_bytes());
        stsd_body.extend_from_slice(&entry);
        let stsd = full_atom(b"stsd", &stsd_body);

        let mut stts_body = Vec::new();
        stts_body.extend_from_slice(&1u32.to_be_bytes());
        stts_body.extend_from_slice(&1u32.to_be_bytes());
        stts_body.extend_from_slice(&1u32.to_be_bytes());
        let stts = full_atom(b"stts", &stts_body);

        let mut stsc_body = Vec::new();
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        stsc_body.extend_from_slice(&1u32.to_be_bytes());
        let stsc = full_atom(b"stsc", &stsc_body);

        let mut stsz_body = Vec::new();
        stsz_body.extend_from_slice(&4u32.to_be_bytes());
        stsz_body.extend_from_slice(&1u32.to_be_bytes());
        let stsz = full_atom(b"stsz", &stsz_body);

        let mut stco_body = Vec::new();
        stco_body.extend_from_slice(&1u32.to_be_bytes());
        stco_body.extend_from_slice(&8u32.to_be_bytes());
        let stco = full_atom(b"stco", &stco_body);

        let mut stbl_body = Vec::new();
        for table in [stsd, stts, stsc, stsz, stco] {
            stbl_body.extend_from_slice(&table);
        }
        let minf = atom(b"minf", &atom(b"stbl", &stbl_body));

        let mut mdia_body = Vec::new();
        mdia_body.extend_from_slice(&mdhd);
        mdia_body.extend_from_slice(&hdlr);
        mdia_body.extend_from_slice(&minf);
        let mdia = atom(b"mdia", &mdia_body);

        let mut trak_body = Vec::new();
        trak_body.extend_from_slice(&tkhd);
        trak_body.extend_from_slice(&mdia);
        let trak = atom(b"trak", &trak_body);

        let mut moov_body = Vec::new();
        moov_body.extend_from_slice(&mvhd);
        moov_body.extend_from_slice(&trak);
        let moov = atom(b"moov", &moov_body);

        let mut file = mdat;
        file.extend_from_slice(&moov);
        file
    }

    #[test]
    fn corrupt_and_unsupported_mov_skip_cleanly() {
        let corrupt = b"\x00\x00\x00\x18ftypqt  \x00\x00\x00\x00truncated".to_vec();
        assert!(Cutscene::from_data("corrupt.mov", corrupt, None, HdLookup::Off).is_none());

        let unsupported = synthetic_mov_with_video_codec(b"SVQ3");
        let parsed = mandrake_mov::Mov::open(&unsupported).unwrap();
        assert!(matches!(
            parsed.validate_codecs(),
            Err(mandrake_mov::MovError::Unsupported(_))
        ));
        assert!(matches!(
            parsed.decoder(),
            Err(mandrake_mov::MovError::Unsupported(_))
        ));
        assert!(
            Cutscene::from_data("unsupported.mov", unsupported.clone(), None, HdLookup::Off)
                .is_none()
        );

        let dir = std::env::temp_dir().join(format!("m2-cutscene-mov-skip-{}", std::process::id()));
        let folder = dir.join(FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("intro.mov"), &unsupported).unwrap();
        std::fs::write(folder.join("intro.smk"), b"not-smacker").unwrap();
        assert!(Cutscene::open(&dir, "intro", None, false).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn frame_upload_guard_rejects_mismatched_rgba_and_oversized_dims() {
        assert!(validate_frame_upload((16, 16), (16, 16), 16 * 16 * 4, 2048).is_ok());
        assert!(validate_frame_upload((16, 16), (16, 16), 16 * 16 * 4 - 4, 2048).is_err());
        assert!(validate_frame_upload((16, 16), (16, 16), 16 * 16 * 4 + 4, 2048).is_err());
        assert!(validate_frame_upload((0, 16), (16, 16), 0, 2048).is_err());
        assert!(validate_frame_upload((16, 16), (16, 0), 16 * 16 * 4, 2048).is_err());
        assert!(validate_frame_upload((4096, 16), (4096, 16), 4096 * 16 * 4, 2048).is_err());
        assert!(validate_frame_upload((16, 16), (16, 4096), 16 * 16 * 4, 2048).is_err());
    }

    #[test]
    fn replaced_showing_buffer_is_returned_on_recycle_channel() {
        let (send, frames) = sync_channel(4);
        let (recycle_tx, recycle_rx) = sync_channel(4);
        let buf0 = vec![1u8; 16];
        let buf0_ptr = buf0.as_ptr();
        send.send(Decoded {
            index: 0,
            rgba: buf0,
            sound: Vec::new(),
        })
        .unwrap();
        send.send(Decoded {
            index: 1,
            rgba: vec![2u8; 16],
            sound: Vec::new(),
        })
        .unwrap();
        drop(send);

        let mut film = Cutscene {
            path: PathBuf::from("recycle.mov"),
            schedule: Schedule {
                frame_count: 2,
                ..FILM_FPS15
            },
            size: (2, 2),
            stored: (2, 2),
            frames,
            recycle: recycle_tx,
            ahead: VecDeque::new(),
            lead_frames: LEAD_FRAMES,
            showing: None,
            started: None,
            decoder_done: false,
            over: false,
            link: None,
            gpu: None,
            cost: Cost::default(),
            #[cfg(not(target_arch = "wasm32"))]
            hd: None,
        };
        let t0 = Instant::now();
        film.update(t0);
        assert!(recycle_rx.try_recv().is_err());

        film.update(t0 + Duration::from_millis(70));
        let recycled = recycle_rx.try_recv().expect("frame 0 buffer recycled");
        assert_eq!(recycled.as_ptr(), buf0_ptr);
    }
}
