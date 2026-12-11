use crate::audio_out::AudioLink;
use mandrake_audio::SoundBuffer;
use mandrake_audio::sound_manager::{FULL_VOLUME, device_gain};
use mandrake_common::{FourCC, LocalRandom};
use mandrake_session::SoundCue;
use mandrake_tag::sound::PermutationHistory;
use mandrake_tag::tag_files::engine_interface_tag_files_with_options;
use mandrake_tag::{AmbientSoundTag, SoundTag, TagArchive, TagLookup};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{self, Receiver, Sender};
use tracing::{debug, warn};

const STEREO_CHANNEL: usize = 7;
const MS_PER_TICK: u64 = 1000 / 30;
pub(crate) const NO_MENU_MUSIC: u16 = 8;

trait SoundSource: Send {
    fn sound(&mut self, plugins: &[String], id: FourCC, rate: u32) -> Reading;
    fn ambient(&mut self, plugins: &[String], id: FourCC) -> Option<FourCC>;
}

pub(crate) enum Reading {
    Sound(Loaded),
    NotThisTime,
    Failed,
}

pub(crate) struct Loaded {
    pub(crate) buffer: Arc<SoundBuffer>,
    pub(crate) gain: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Fade {
    from_ms: u64,
    length_ms: u64,
}

impl Fade {
    pub(crate) fn merge(current: Option<Self>, ticks: u16, now_ms: u64) -> Self {
        let candidate = Self {
            from_ms: now_ms,
            length_ms: u64::from(ticks) * MS_PER_TICK,
        };
        match current {
            Some(existing)
                if existing.from_ms.saturating_add(existing.length_ms)
                    <= candidate.from_ms.saturating_add(candidate.length_ms) =>
            {
                existing
            }
            _ => candidate,
        }
    }

    pub(crate) fn gain_at(self, base_gain: f32, now_ms: u64) -> Option<f32> {
        let elapsed = now_ms.saturating_sub(self.from_ms);
        if elapsed >= self.length_ms {
            return None;
        }
        Some(base_gain * (1.0 - elapsed as f32 / self.length_ms as f32))
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct AsyncSoundRequest {
    generation: u64,
    plugins: Vec<String>,
    tag: FourCC,
    rate: u32,
    looping: bool,
}

#[cfg(not(target_arch = "wasm32"))]
struct AsyncSoundResponse {
    generation: u64,
    plugins: Vec<String>,
    tag: FourCC,
    looping: bool,
    reading: Reading,
}

#[cfg(not(target_arch = "wasm32"))]
struct AsyncSoundLoader {
    req_tx: Sender<AsyncSoundRequest>,
    resp_rx: Receiver<AsyncSoundResponse>,
    latest_generation: Arc<AtomicU64>,
}

#[cfg(not(target_arch = "wasm32"))]
impl AsyncSoundLoader {
    fn spawn(mut source: Box<dyn SoundSource>) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<AsyncSoundRequest>();
        let (resp_tx, resp_rx) = mpsc::channel::<AsyncSoundResponse>();
        let latest_generation = Arc::new(AtomicU64::new(0));
        let worker_generation = Arc::clone(&latest_generation);
        let spawned = std::thread::Builder::new()
            .name("menu-sound".to_owned())
            .spawn(move || {
                while let Ok(req) = req_rx.recv() {
                    if worker_generation.load(Ordering::Acquire) != req.generation {
                        continue;
                    }
                    let started = crate::clock::Instant::now();
                    let reading = if req.looping {
                        match source.ambient(&req.plugins, req.tag) {
                            Some(continuous) => {
                                if worker_generation.load(Ordering::Acquire) != req.generation {
                                    continue;
                                }
                                source.sound(&req.plugins, continuous, req.rate)
                            }
                            None => Reading::Failed,
                        }
                    } else {
                        source.sound(&req.plugins, req.tag, req.rate)
                    };
                    debug!(
                        "menu sound: {} read in {} ms (async)",
                        req.tag.as_str(),
                        started.elapsed().as_millis()
                    );
                    if worker_generation.load(Ordering::Acquire) != req.generation {
                        continue;
                    }
                    if resp_tx
                        .send(AsyncSoundResponse {
                            generation: req.generation,
                            plugins: req.plugins,
                            tag: req.tag,
                            looping: req.looping,
                            reading,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
        if let Err(e) = spawned {
            warn!("menu sound: failed to spawn worker thread: {e}");
        }
        Self {
            req_tx,
            resp_rx,
            latest_generation,
        }
    }

    fn cancel(&self, generation: u64) {
        self.latest_generation.store(generation, Ordering::Release);
    }

    fn request(&self, req: AsyncSoundRequest) -> bool {
        self.latest_generation
            .store(req.generation, Ordering::Release);
        self.req_tx.send(req).is_ok()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for AsyncSoundLoader {
    fn drop(&mut self) {
        self.latest_generation.fetch_add(1, Ordering::AcqRel);
    }
}

enum SoundLoader {
    Sync(Box<dyn SoundSource>),
    #[cfg(not(target_arch = "wasm32"))]
    Async(AsyncSoundLoader),
}

impl SoundLoader {
    fn sync_mut(&mut self) -> Option<&mut dyn SoundSource> {
        match self {
            Self::Sync(source) => Some(source.as_mut()),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Async(_) => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct PendingSound {
    plugins: Vec<String>,
    tag: FourCC,
    looping: bool,
    fade: Option<Fade>,
}

pub(crate) struct MenuSound {
    link: Option<AudioLink>,
    loader: SoundLoader,
    plugins: Vec<String>,
    failed: HashSet<(Vec<String>, FourCC)>,
    failed_ambients: HashSet<(Vec<String>, FourCC)>,
    playing: Option<FourCC>,
    gain: f32,
    looping: Option<Arc<SoundBuffer>>,
    fade: Option<Fade>,
    #[cfg(not(target_arch = "wasm32"))]
    generation: u64,
    #[cfg(not(target_arch = "wasm32"))]
    pending: Option<PendingSound>,
}

impl MenuSound {
    pub(super) fn new(
        link: Option<AudioLink>,
        game_dir: PathBuf,
        interface_plugin: Option<String>,
        seed: u32,
    ) -> Self {
        Self::new_with_metaserver(link, game_dir, interface_plugin, None, seed)
    }

    pub(super) fn new_with_metaserver(
        link: Option<AudioLink>,
        game_dir: PathBuf,
        interface_plugin: Option<String>,
        metaserver_plugin: Option<String>,
        seed: u32,
    ) -> Self {
        Self::with_source(
            link,
            Box::new(GameSounds {
                game_dir,
                interface_plugin,
                metaserver_plugin,
                lookup: None,
                draw: Draw::new(seed),
            }),
        )
    }

    pub(crate) fn tfl(link: Option<AudioLink>, archive: Arc<TagArchive>, seed: u32) -> Self {
        Self::with_source(
            link,
            Box::new(TflSounds {
                archive,
                draw: Draw::new(seed),
            }),
        )
    }

    fn with_source(link: Option<AudioLink>, source: Box<dyn SoundSource>) -> Self {
        Self {
            link,
            loader: SoundLoader::Sync(source),
            plugins: Vec::new(),
            failed: HashSet::new(),
            failed_ambients: HashSet::new(),
            playing: None,
            gain: 0.0,
            looping: None,
            fade: None,
            #[cfg(not(target_arch = "wasm32"))]
            generation: 0,
            #[cfg(not(target_arch = "wasm32"))]
            pending: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn into_async(mut self) -> Self {
        if self.link.is_some()
            && let SoundLoader::Sync(_) = self.loader
        {
            let prev = std::mem::replace(
                &mut self.loader,
                SoundLoader::Sync(Box::new(GameSounds {
                    game_dir: PathBuf::new(),
                    interface_plugin: None,
                    metaserver_plugin: None,
                    lookup: None,
                    draw: Draw::new(0),
                })),
            );
            if let SoundLoader::Sync(source) = prev {
                self.loader = SoundLoader::Async(AsyncSoundLoader::spawn(source));
            }
        }
        self
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn into_async(self) -> Self {
        self
    }

    pub(crate) fn set_plugins(&mut self, plugins: &[String]) {
        if self.plugins != plugins {
            self.plugins = plugins.to_vec();
        }
    }

    pub(crate) fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.pending.is_some() {
            return true;
        }
        self.link
            .as_ref()
            .is_some_and(|link| link.audio.sounding_channel_count() > 0)
    }

    pub(crate) fn cue(&mut self, cue: SoundCue, now_ms: u64) {
        if self.link.is_none() {
            return;
        }
        debug!("menu sound: {cue:?}");
        match cue {
            SoundCue::Music(tag) | SoundCue::Narration(tag) => self.play(tag),
            SoundCue::Ambient(tag) => self.play_ambient(tag),
            SoundCue::FadeOut { ticks } => self.fade_out(ticks, now_ms),
            SoundCue::Stop => self.stop(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn poll_async(&mut self, now_ms: u64) {
        let mut ready = Vec::new();
        if let SoundLoader::Async(loader) = &self.loader {
            while let Ok(resp) = loader.resp_rx.try_recv() {
                ready.push(resp);
            }
        }
        for resp in ready {
            if resp.generation != self.generation {
                continue;
            }
            let pending_fade = self.pending.take().and_then(|p| p.fade);
            match resp.reading {
                Reading::Sound(sound) => match pending_fade {
                    Some(fade) => {
                        if let Some(gain) = fade.gain_at(sound.gain, now_ms) {
                            self.start_with_fade(resp.tag, sound, resp.looping, gain, Some(fade));
                        } else {
                            self.stop_playing();
                        }
                    }
                    None => self.start(resp.tag, sound, resp.looping),
                },
                Reading::NotThisTime => {
                    if resp.looping {
                        warn!("menu sound: no ambient {}", resp.tag.as_str());
                    }
                    if self.playing != Some(resp.tag) || self.looping.is_some() != resp.looping {
                        self.stop_playing();
                    }
                }
                Reading::Failed => {
                    if resp.looping {
                        warn!("menu sound: no ambient {}", resp.tag.as_str());
                        self.failed_ambients.insert((resp.plugins, resp.tag));
                    } else {
                        warn!("menu sound: sound {} won't read", resp.tag.as_str());
                        self.failed.insert((resp.plugins, resp.tag));
                    }
                    if self.playing != Some(resp.tag) || self.looping.is_some() != resp.looping {
                        self.stop_playing();
                    }
                }
            }
        }
        if let Some(pending) = &self.pending
            && let Some(fade) = pending.fade
            && fade.gain_at(1.0, now_ms).is_none()
        {
            self.cancel_pending();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn cancel_pending(&mut self) {
        self.pending = None;
        self.generation = self.generation.wrapping_add(1);
        if let SoundLoader::Async(loader) = &self.loader {
            loader.cancel(self.generation);
        }
    }

    pub(crate) fn update(&mut self, now_ms: u64) {
        #[cfg(not(target_arch = "wasm32"))]
        self.poll_async(now_ms);
        let Some(link) = &self.link else { return };
        if let Some(fade) = self.fade {
            let Some(gain) = fade.gain_at(self.gain, now_ms) else {
                self.stop_playing();
                return;
            };
            link.audio.channel_set_gains(STEREO_CHANNEL, gain, gain);
        }
        if self.playing.is_none() {
            return;
        }
        match link.audio.channel_status(STEREO_CHANNEL) {
            mandrake_audio::EngineChannelStatus::Queued => {}
            status => match &self.looping {
                Some(buffer) => link
                    .audio
                    .channel_queue_resampled(STEREO_CHANNEL, buffer.clone()),
                None if status == mandrake_audio::EngineChannelStatus::Idle => self.playing = None,
                None => {}
            },
        }
    }

    fn fade_out(&mut self, ticks: u16, now_ms: u64) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(pending) = &mut self.pending {
            pending.fade = Some(Fade::merge(pending.fade, ticks, now_ms));
        }
        if self.playing.is_none() {
            return;
        }
        self.fade = Some(Fade::merge(self.fade, ticks, now_ms));
    }

    fn stop_playing(&mut self) {
        self.fade = None;
        self.looping = None;
        if self.playing.take().is_some()
            && let Some(link) = &self.link
        {
            link.audio.channel_stop(STEREO_CHANNEL);
        }
    }

    pub(crate) fn stop(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.cancel_pending();
        self.stop_playing();
    }

    pub(crate) fn end_ambient(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        let pending_ambient = self.pending.as_ref().is_some_and(|p| p.looping);
        #[cfg(target_arch = "wasm32")]
        let pending_ambient = false;
        if self.looping.is_some() || pending_ambient {
            self.stop();
        }
    }

    fn play(&mut self, tag: FourCC) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.pending.as_ref().is_some_and(|p| {
            !p.looping && p.tag == tag && p.plugins == self.plugins && p.fade.is_none()
        }) {
            return;
        }
        if self.playing == Some(tag) && self.looping.is_none() && self.fade.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            if self.pending.is_some() {
                self.cancel_pending();
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.loader, SoundLoader::Async(_)) {
            self.queue_async(tag, false);
            return;
        }
        let Some(sound) = self.load(tag) else {
            if self.playing != Some(tag) || self.looping.is_some() {
                self.stop_playing();
            }
            return;
        };
        self.start(tag, sound, false);
    }

    fn play_ambient(&mut self, tag: FourCC) {
        if self.playing == Some(tag) && self.looping.is_some() && self.fade.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            if self.pending.is_some() {
                self.cancel_pending();
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.loader, SoundLoader::Async(_)) {
            if self.pending.as_ref().is_some_and(|p| {
                p.looping && p.tag == tag && p.plugins == self.plugins && p.fade.is_none()
            }) {
                return;
            }
            self.queue_async(tag, true);
            return;
        }
        let key = (self.plugins.clone(), tag);
        if self.failed_ambients.contains(&key) {
            if self.playing != Some(tag) || self.looping.is_none() {
                self.stop_playing();
            }
            return;
        }
        let Some(rate) = self.link.as_ref().map(|link| link.audio.device_rate()) else {
            return;
        };
        let Some(source) = self.loader.sync_mut() else {
            return;
        };
        let reading = match source.ambient(&self.plugins, tag) {
            Some(continuous) => source.sound(&self.plugins, continuous, rate),
            None => Reading::Failed,
        };
        match reading {
            Reading::Sound(sound) => self.start(tag, sound, true),
            Reading::NotThisTime => {
                warn!("menu sound: no ambient {}", tag.as_str());
                if self.playing != Some(tag) || self.looping.is_none() {
                    self.stop_playing();
                }
            }
            Reading::Failed => {
                warn!("menu sound: no ambient {}", tag.as_str());
                self.failed_ambients.insert(key);
                if self.playing != Some(tag) || self.looping.is_none() {
                    self.stop_playing();
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn queue_async(&mut self, tag: FourCC, looping: bool) {
        let already_failed = if looping {
            self.failed_ambients.contains(&(self.plugins.clone(), tag))
        } else {
            self.failed.contains(&(self.plugins.clone(), tag))
        };
        if already_failed {
            self.cancel_pending();
            if self.playing != Some(tag) || self.looping.is_some() != looping {
                self.stop_playing();
            }
            return;
        }
        let Some(rate) = self.link.as_ref().map(|link| link.audio.device_rate()) else {
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let plugins = self.plugins.clone();
        let SoundLoader::Async(loader) = &self.loader else {
            return;
        };
        let sent = loader.request(AsyncSoundRequest {
            generation,
            plugins: plugins.clone(),
            tag,
            rate,
            looping,
        });
        if sent {
            self.pending = Some(PendingSound {
                plugins,
                tag,
                looping,
                fade: None,
            });
        } else {
            self.pending = None;
            if self.playing != Some(tag) || self.looping.is_some() != looping {
                self.stop_playing();
            }
        }
    }

    fn start(&mut self, tag: FourCC, sound: Loaded, looping: bool) {
        let gain = sound.gain;
        self.start_with_fade(tag, sound, looping, gain, None);
    }

    fn start_with_fade(
        &mut self,
        tag: FourCC,
        sound: Loaded,
        looping: bool,
        initial_gain: f32,
        fade: Option<Fade>,
    ) {
        let Some(link) = &self.link else { return };
        link.audio.channel_stop(STEREO_CHANNEL);
        link.audio
            .channel_set_gains(STEREO_CHANNEL, initial_gain, initial_gain);
        link.audio
            .channel_queue_resampled(STEREO_CHANNEL, sound.buffer.clone());
        self.playing = Some(tag);
        self.gain = sound.gain;
        self.fade = fade;
        self.looping = looping.then_some(sound.buffer);
    }

    fn load(&mut self, id: FourCC) -> Option<Loaded> {
        let key = (self.plugins.clone(), id);
        if self.failed.contains(&key) {
            return None;
        }
        let rate = self.link.as_ref()?.audio.device_rate();
        let source = self.loader.sync_mut()?;
        let started = crate::clock::Instant::now();
        let reading = source.sound(&self.plugins, id, rate);
        debug!(
            "menu sound: {} read in {} ms",
            id.as_str(),
            started.elapsed().as_millis()
        );
        match reading {
            Reading::Sound(sound) => Some(sound),
            Reading::NotThisTime => None,
            Reading::Failed => {
                warn!("menu sound: sound {} won't read", id.as_str());
                self.failed.insert(key);
                None
            }
        }
    }
}

struct GameSounds {
    game_dir: PathBuf,
    interface_plugin: Option<String>,
    metaserver_plugin: Option<String>,
    lookup: Option<(Vec<String>, TagLookup)>,
    draw: Draw,
}

pub(crate) struct Draw {
    random: LocalRandom,
    histories: HashMap<FourCC, PermutationHistory>,
}

impl Draw {
    pub(crate) fn new(seed: u32) -> Self {
        Self {
            random: LocalRandom::new(seed),
            histories: HashMap::new(),
        }
    }

    pub(crate) fn play(&mut self, id: FourCC, tag: Option<SoundTag>, rate: u32) -> Reading {
        let Some(tag) = tag else {
            return Reading::Failed;
        };
        let random = &mut self.random;
        let mut draw = |low: i16, delta: i16| {
            if delta > 0 {
                low as i32 + ((random.next_u16() as i32 * delta as i32) >> 16)
            } else {
                low as i32
            }
        };
        let pitch = draw(tag.pitch_lower_bound, tag.pitch_delta);
        let volume = draw(tag.volume_lower_bound, tag.volume_delta);
        let history = self.histories.entry(id).or_default();
        let Some(permutation) = tag.choose_permutation(history, || random.next_u16()) else {
            return Reading::NotThisTime;
        };
        let Some(buffer) = tag.decode_permutation(permutation).and_then(|pcm| {
            SoundBuffer::from_pcm16_interleaved(pcm.channels, pcm.sample_rate, pcm.samples)
        }) else {
            return Reading::Failed;
        };
        let pitch = pitch.max(1) as f32 / f32::from(FULL_VOLUME);
        Reading::Sound(Loaded {
            buffer: Arc::new(mandrake_audio::resample_buffer_with_pitch(
                &buffer, rate, pitch,
            )),
            gain: device_gain(volume as i16),
        })
    }
}

impl GameSounds {
    fn tag(&mut self, plugins: &[String], group: FourCC, id: FourCC) -> Option<Vec<u8>> {
        let matches = self
            .lookup
            .as_ref()
            .is_some_and(|(keys, _)| keys.as_slice() == plugins);
        if !matches {
            let names: Vec<&str> = plugins.iter().map(String::as_str).collect();
            self.lookup = Some((
                plugins.to_vec(),
                TagLookup::open(&engine_interface_tag_files_with_options(
                    &self.game_dir,
                    &names,
                    self.interface_plugin.as_deref(),
                    self.metaserver_plugin.as_deref(),
                )),
            ));
        }
        self.lookup.as_ref()?.1.get(group, id)
    }
}

impl SoundSource for GameSounds {
    fn sound(&mut self, plugins: &[String], id: FourCC, rate: u32) -> Reading {
        let tag = self
            .tag(plugins, FourCC(*b"soun"), id)
            .and_then(|data| SoundTag::from_bytes(&data).ok());
        self.draw.play(id, tag, rate)
    }

    fn ambient(&mut self, plugins: &[String], id: FourCC) -> Option<FourCC> {
        self.tag(plugins, FourCC(*b"amso"), id)
            .and_then(|data| AmbientSoundTag::from_bytes(&data).ok())
            .and_then(|tag| tag.continuous_sound())
    }
}

struct TflSounds {
    archive: Arc<TagArchive>,
    draw: Draw,
}

impl SoundSource for TflSounds {
    fn sound(&mut self, _: &[String], id: FourCC, rate: u32) -> Reading {
        let tag = mandrake_session::tfl::tfl_tag(&self.archive, b"soun", id).and_then(
            |(version, data)| mandrake_tag::tfl::menus::tfl_menu_sound(id, version, &data).ok(),
        );
        self.draw.play(id, tag, rate)
    }

    fn ambient(&mut self, _: &[String], id: FourCC) -> Option<FourCC> {
        let (_, data) = mandrake_session::tfl::tfl_tag(&self.archive, b"amso", id)?;
        AmbientSoundTag::from_bytes(&data)
            .ok()
            .and_then(|tag| tag.continuous_sound())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_out::CallbackStats;
    use mandrake_audio::SharedAudio;

    const RATE: u32 = 48_000;

    struct Fake {
        frames: usize,
    }

    impl SoundSource for Fake {
        fn sound(&mut self, _: &[String], id: FourCC, _: u32) -> Reading {
            if id == FourCC(*b"none") {
                return Reading::Failed;
            }
            Reading::Sound(Loaded {
                buffer: Arc::new(SoundBuffer::from_f32_stereo(
                    vec![0.25; self.frames * 2],
                    RATE,
                )),
                gain: 1.0,
            })
        }

        fn ambient(&mut self, _: &[String], _: FourCC) -> Option<FourCC> {
            Some(FourCC(*b"loop"))
        }
    }

    fn rig(frames: usize) -> (MenuSound, SharedAudio) {
        let audio = SharedAudio::new(RATE, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: Arc::new(CallbackStats::default()),
        };
        (
            MenuSound::with_source(Some(link), Box::new(Fake { frames })),
            audio,
        )
    }

    const TRACK: FourCC = FourCC(*b"mamm");

    fn mix(audio: &SharedAudio, frames: usize) -> f32 {
        let mut out = vec![0.0; frames * 2];
        audio.fill_stereo(&mut out);
        out.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn a_cue_plays_on_the_stereo_channel_until_it_ends() {
        let (mut sound, audio) = rig(RATE as usize / 10);
        assert!(!sound.busy());
        sound.cue(SoundCue::Music(TRACK), 0);
        assert!(sound.busy());
        assert_eq!(
            audio.channel_status(STEREO_CHANNEL),
            mandrake_audio::EngineChannelStatus::Playing
        );
        assert!(mix(&audio, 100) > 0.0, "it reaches the mixer");
        mix(&audio, RATE as usize);
        sound.update(100);
        assert!(!sound.busy(), "over, and another may be picked");
    }

    #[test]
    fn a_fade_runs_down_and_stops() {
        let (mut sound, audio) = rig(RATE as usize * 10);
        sound.cue(SoundCue::Narration(TRACK), 0);
        mix(&audio, 512);
        let full = mix(&audio, 512);
        sound.cue(SoundCue::FadeOut { ticks: 15 }, 1000);
        sound.update(1000 + 250);
        mix(&audio, 512);
        let half = mix(&audio, 512);
        assert!(half < full * 0.6 && half > full * 0.4, "{half} of {full}");
        assert!(sound.busy(), "it's still sounding");
        sound.update(1000 + 15 * MS_PER_TICK);
        assert!(!sound.busy());
    }

    #[test]
    fn the_sooner_fade_wins() {
        let (mut sound, _audio) = rig(RATE as usize * 10);
        sound.cue(SoundCue::Narration(TRACK), 0);
        sound.cue(SoundCue::FadeOut { ticks: 15 }, 0);
        sound.cue(SoundCue::FadeOut { ticks: 60 }, 16);
        sound.update(15 * MS_PER_TICK);
        assert!(!sound.busy());
    }

    #[test]
    fn a_fade_leaves_a_maps_sound_alone() {
        let (mut sound, audio) = rig(RATE as usize);
        let buffer = Arc::new(SoundBuffer::from_f32_stereo(vec![0.1; 48_000], RATE));
        audio.channel_queue_resampled(STEREO_CHANNEL, buffer);
        sound.cue(SoundCue::FadeOut { ticks: 60 }, 0);
        sound.update(3000);
        assert!(sound.busy(), "still playing");
        sound.stop();
        assert!(sound.busy(), "stop too");
    }

    #[test]
    fn a_missing_tag_is_asked_for_once() {
        let (mut sound, _audio) = rig(100);
        let none = FourCC(*b"none");
        sound.cue(SoundCue::Music(none), 0);
        assert!(!sound.busy());
        assert_eq!(sound.failed.len(), 1);
        sound.cue(SoundCue::Music(none), 0);
        assert!(!sound.busy());
    }

    #[test]
    fn no_device_is_never_busy() {
        let mut sound = MenuSound::new(None, PathBuf::new(), None, 0);
        sound.cue(SoundCue::Music(TRACK), 0);
        sound.update(1);
        assert!(!sound.busy());
    }

    #[test]
    fn a_new_sound_cuts_the_last() {
        let (mut sound, audio) = rig(RATE as usize * 10);
        sound.cue(SoundCue::Music(TRACK), 0);
        mix(&audio, 512);
        sound.cue(SoundCue::Narration(FourCC(*b"na01")), 0);
        assert_eq!(sound.playing, Some(FourCC(*b"na01")));
        assert_eq!(
            audio.channel_status(STEREO_CHANNEL),
            mandrake_audio::EngineChannelStatus::Playing,
            "not queued behind it"
        );
    }

    #[test]
    fn an_ambient_loops() {
        let (mut sound, audio) = rig(4800);
        sound.cue(SoundCue::Ambient(FourCC(*b"wisc")), 0);
        for at in 0..20 {
            sound.update(at);
            assert!(mix(&audio, 960) > 0.0, "still going at {at}");
        }
        sound.cue(SoundCue::Stop, 20);
        assert!(!sound.busy());
    }

    struct TempGameDir(PathBuf);

    impl TempGameDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "mandrake-menu-sound-{label}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("tags")).unwrap();
            std::fs::create_dir_all(dir.join("plugins")).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempGameDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn synthetic_soun(volume: i16) -> Vec<u8> {
        let perm_off = 0x40usize;
        let data_off = perm_off + 32;
        let data_size = 32 + 34;
        let mut d = vec![0u8; data_off + data_size];
        d[0..4].copy_from_slice(&1u32.to_be_bytes());
        d[4..6].copy_from_slice(&2i16.to_be_bytes());
        d[6..8].copy_from_slice(&0xffffu16.to_be_bytes());
        d[8..10].copy_from_slice(&FULL_VOLUME.to_be_bytes());
        d[10..12].copy_from_slice(&FULL_VOLUME.to_be_bytes());
        d[14..16].copy_from_slice(&volume.to_be_bytes());
        d[18..20].copy_from_slice(&(-2i16).to_be_bytes());
        d[20..24].copy_from_slice(&(data_off as u32).to_be_bytes());
        d[24..28].copy_from_slice(&(data_size as u32).to_be_bytes());
        d[28..32].copy_from_slice(&[0xff; 4]);
        d[36..40].copy_from_slice(&1u32.to_be_bytes());
        d[40..44].copy_from_slice(&(perm_off as u32).to_be_bytes());
        d[44..48].copy_from_slice(&32u32.to_be_bytes());
        d[perm_off + 6..perm_off + 10].copy_from_slice(b"tone");
        d[data_off..data_off + 4].copy_from_slice(&1u32.to_be_bytes());
        d[data_off + 4..data_off + 6].copy_from_slice(&16u16.to_be_bytes());
        d[data_off + 6..data_off + 8].copy_from_slice(&1u16.to_be_bytes());
        d[data_off + 8..data_off + 10].copy_from_slice(&1u16.to_be_bytes());
        d[data_off + 12..data_off + 16].copy_from_slice(&0x5622_0000u32.to_be_bytes());
        d[data_off + 16..data_off + 20].copy_from_slice(&1u32.to_be_bytes());
        d[data_off + 32..data_off + 34].copy_from_slice(&0x2000u16.to_be_bytes());
        d
    }

    fn write_soun_archive(path: &std::path::Path, file_type: i16, id: FourCC, payload: Vec<u8>) {
        let header = mandrake_tag::SBMonoHeader {
            r#type: file_type,
            version: 1,
            name: mandrake_tag::encode_c_string("synthetic"),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 1,
            checksum: [0; 4],
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: mandrake_tag::SBMonoHeader::SIG_MTH2,
        };
        let tag = mandrake_tag::MonolithTag {
            header: mandrake_tag::SBTagHeader {
                identifier: 0,
                flags: 0,
                tag_type_idx: 0,
                name: mandrake_tag::encode_c_string("menu music"),
                tag_type: FourCC(*b"soun"),
                tag_id: id,
                tag_data_offset: 0,
                tag_data_size: 0,
                user_data: 0,
                version: 1,
                destination: -1,
                owner_index: -1,
                signature: mandrake_tag::SBTagHeader::SIGNATURE,
            },
            data: payload,
        };
        let bytes = mandrake_tag::write_monolith(&header, &[], &[tag]).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn game_rig(
        game_dir: &std::path::Path,
        interface_plugin: Option<&str>,
    ) -> (MenuSound, SharedAudio) {
        let audio = SharedAudio::new(RATE, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: Arc::new(CallbackStats::default()),
        };
        (
            MenuSound::new(
                Some(link),
                game_dir.to_path_buf(),
                interface_plugin.map(str::to_owned),
                1,
            ),
            audio,
        )
    }

    #[test]
    fn interface_plugin_overrides_stock_menu_sound() {
        let dir = TempGameDir::new("iface-override");
        let stock_vol: i16 = 0x0040;
        let iface_vol: i16 = 0x00c0;
        write_soun_archive(
            &dir.0.join("tags/small install"),
            0,
            TRACK,
            synthetic_soun(stock_vol),
        );
        write_soun_archive(
            &dir.0.join("plugins/Custom Interface"),
            mandrake_tag::tag_files::TYPE_INTERFACE,
            TRACK,
            synthetic_soun(iface_vol),
        );

        let (mut stock, stock_audio) = game_rig(&dir.0, None);
        stock.cue(SoundCue::Music(TRACK), 0);
        assert!(stock.busy());
        assert_eq!(stock.gain, device_gain(stock_vol));
        assert!(mix(&stock_audio, 64) > 0.0);

        let (mut custom, custom_audio) = game_rig(&dir.0, Some("Custom Interface"));
        custom.cue(SoundCue::Music(TRACK), 0);
        assert!(custom.busy());
        assert_eq!(custom.gain, device_gain(iface_vol));
        assert!(mix(&custom_audio, 64) > 0.0);
    }

    #[test]
    fn campaign_plugin_overrides_interface_plugin_when_active() {
        let dir = TempGameDir::new("campaign-override");
        let stock_vol: i16 = 0x0040;
        let iface_vol: i16 = 0x00a0;
        let campaign_vol: i16 = 0x0100;
        write_soun_archive(
            &dir.0.join("tags/small install"),
            0,
            TRACK,
            synthetic_soun(stock_vol),
        );
        write_soun_archive(
            &dir.0.join("plugins/Custom Interface"),
            mandrake_tag::tag_files::TYPE_INTERFACE,
            TRACK,
            synthetic_soun(iface_vol),
        );
        write_soun_archive(
            &dir.0.join("plugins/Campaign Mod"),
            mandrake_tag::tag_files::TYPE_PLUGIN,
            TRACK,
            synthetic_soun(campaign_vol),
        );

        let (mut sound, audio) = game_rig(&dir.0, Some("Custom Interface"));
        sound.cue(SoundCue::Music(TRACK), 0);
        assert_eq!(sound.gain, device_gain(iface_vol));
        assert!(mix(&audio, 64) > 0.0);

        sound.set_plugins(&["Campaign Mod".to_owned()]);
        sound.stop();
        sound.cue(SoundCue::Music(TRACK), 1);
        assert_eq!(sound.gain, device_gain(campaign_vol));
        assert!(mix(&audio, 64) > 0.0);

        sound.set_plugins(&[]);
        sound.stop();
        sound.cue(SoundCue::Music(TRACK), 2);
        assert_eq!(sound.gain, device_gain(iface_vol));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn async_cue_does_not_block_ui_thread_and_plays_on_update() {
        struct Gated {
            entered_tx: Sender<FourCC>,
            release_rx: Receiver<()>,
            frames: usize,
        }

        impl SoundSource for Gated {
            fn sound(&mut self, _: &[String], id: FourCC, _: u32) -> Reading {
                let _ = self.entered_tx.send(id);
                let _ = self.release_rx.recv();
                if id == FourCC(*b"none") {
                    return Reading::Failed;
                }
                Reading::Sound(Loaded {
                    buffer: Arc::new(SoundBuffer::from_f32_stereo(
                        vec![0.25; self.frames * 2],
                        RATE,
                    )),
                    gain: 1.0,
                })
            }

            fn ambient(&mut self, _: &[String], _: FourCC) -> Option<FourCC> {
                Some(FourCC(*b"loop"))
            }
        }

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let audio = SharedAudio::new(RATE, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: Arc::new(CallbackStats::default()),
        };
        let mut sound = MenuSound::with_source(
            Some(link),
            Box::new(Gated {
                entered_tx,
                release_rx,
                frames: RATE as usize / 10,
            }),
        )
        .into_async();

        let narration = FourCC(*b"na01");
        sound.cue(SoundCue::Narration(narration), 0);
        assert!(sound.busy(), "pending async decode counts as busy");
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("worker started decoding"),
            narration
        );
        assert_eq!(
            audio.channel_status(STEREO_CHANNEL),
            mandrake_audio::EngineChannelStatus::Idle,
            "not queued before worker finishes"
        );

        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.playing != Some(narration) {
            assert!(
                std::time::Instant::now() < deadline,
                "async sound never arrived"
            );
            sound.update(10);
            std::thread::yield_now();
        }
        assert!(sound.busy());
        assert!(mix(&audio, 100) > 0.0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn async_stop_and_supersede_discard_stale_loads() {
        struct Gated {
            entered_tx: Sender<FourCC>,
            release_rx: Receiver<()>,
        }

        impl SoundSource for Gated {
            fn sound(&mut self, _: &[String], id: FourCC, _: u32) -> Reading {
                let _ = self.entered_tx.send(id);
                let _ = self.release_rx.recv();
                Reading::Sound(Loaded {
                    buffer: Arc::new(SoundBuffer::from_f32_stereo(vec![0.25; 9600], RATE)),
                    gain: 1.0,
                })
            }

            fn ambient(&mut self, _: &[String], _: FourCC) -> Option<FourCC> {
                None
            }
        }

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let audio = SharedAudio::new(RATE, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: Arc::new(CallbackStats::default()),
        };
        let mut sound = MenuSound::with_source(
            Some(link),
            Box::new(Gated {
                entered_tx,
                release_rx,
            }),
        )
        .into_async();

        let first = FourCC(*b"na01");
        let second = FourCC(*b"na02");
        sound.cue(SoundCue::Narration(first), 0);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            first
        );
        sound.stop();
        assert!(!sound.busy());
        release_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        sound.update(20);
        assert_eq!(sound.playing, None);
        assert_eq!(
            audio.channel_status(STEREO_CHANNEL),
            mandrake_audio::EngineChannelStatus::Idle,
            "stopped load must never play"
        );

        sound.cue(SoundCue::Narration(first), 30);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            first
        );
        sound.cue(SoundCue::Narration(second), 35);
        release_tx.send(()).unwrap();
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            second
        );
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.playing != Some(second) {
            assert!(
                std::time::Instant::now() < deadline,
                "superseding sound never arrived"
            );
            sound.update(40);
            std::thread::yield_now();
        }
        assert_eq!(sound.playing, Some(second));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn async_fade_out_while_pending_applies_and_missing_tag_clears_busy() {
        struct Gated {
            entered_tx: Sender<FourCC>,
            release_rx: Receiver<()>,
        }

        impl SoundSource for Gated {
            fn sound(&mut self, _: &[String], id: FourCC, _: u32) -> Reading {
                let _ = self.entered_tx.send(id);
                let _ = self.release_rx.recv();
                if id == FourCC(*b"none") {
                    return Reading::Failed;
                }
                Reading::Sound(Loaded {
                    buffer: Arc::new(SoundBuffer::from_f32_stereo(
                        vec![0.5; RATE as usize * 2],
                        RATE,
                    )),
                    gain: 1.0,
                })
            }

            fn ambient(&mut self, _: &[String], _: FourCC) -> Option<FourCC> {
                None
            }
        }

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let audio = SharedAudio::new(RATE, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: Arc::new(CallbackStats::default()),
        };
        let mut sound = MenuSound::with_source(
            Some(link),
            Box::new(Gated {
                entered_tx,
                release_rx,
            }),
        )
        .into_async();

        let track = FourCC(*b"na01");
        sound.cue(SoundCue::Narration(track), 0);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            track
        );
        sound.cue(SoundCue::FadeOut { ticks: 15 }, 100);
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.playing != Some(track) {
            assert!(std::time::Instant::now() < deadline);
            sound.update(100 + 250);
            std::thread::yield_now();
        }
        assert!(sound.fade.is_some());
        sound.update(100 + 15 * MS_PER_TICK);
        assert!(!sound.busy());

        let missing = FourCC(*b"none");
        sound.cue(SoundCue::Narration(missing), 1000);
        assert!(sound.busy());
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            missing
        );
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.busy() {
            assert!(std::time::Instant::now() < deadline);
            sound.update(1010);
            std::thread::yield_now();
        }
        assert_eq!(sound.failed.len(), 1);
    }

    #[test]
    fn sync_ambient_idempotency_failed_cache_and_failed_replacement_stop_previous() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Counting {
            sound_calls: Arc<AtomicUsize>,
            ambient_calls: Arc<AtomicUsize>,
        }

        impl SoundSource for Counting {
            fn sound(&mut self, _: &[String], id: FourCC, _: u32) -> Reading {
                self.sound_calls.fetch_add(1, Ordering::AcqRel);
                if id == FourCC(*b"none") {
                    return Reading::Failed;
                }
                Reading::Sound(Loaded {
                    buffer: Arc::new(SoundBuffer::from_f32_stereo(vec![0.25; 4800], RATE)),
                    gain: 1.0,
                })
            }

            fn ambient(&mut self, _: &[String], id: FourCC) -> Option<FourCC> {
                self.ambient_calls.fetch_add(1, Ordering::AcqRel);
                if id == FourCC(*b"wisc") {
                    Some(FourCC(*b"loop"))
                } else {
                    None
                }
            }
        }

        let sound_calls = Arc::new(AtomicUsize::new(0));
        let ambient_calls = Arc::new(AtomicUsize::new(0));
        let audio = SharedAudio::new(RATE, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: Arc::new(CallbackStats::default()),
        };
        let mut sound = MenuSound::with_source(
            Some(link),
            Box::new(Counting {
                sound_calls: Arc::clone(&sound_calls),
                ambient_calls: Arc::clone(&ambient_calls),
            }),
        );

        let ambient = FourCC(*b"wisc");
        sound.cue(SoundCue::Ambient(ambient), 0);
        sound.cue(SoundCue::Ambient(ambient), 1);
        sound.cue(SoundCue::Ambient(ambient), 2);
        assert_eq!(ambient_calls.load(Ordering::Acquire), 1);
        assert_eq!(sound_calls.load(Ordering::Acquire), 1);
        assert_eq!(sound.playing, Some(ambient));

        let shared_tag = FourCC(*b"same");
        sound.cue(SoundCue::Ambient(shared_tag), 3);
        assert!(
            !sound.busy(),
            "failed ambient replacement must stop previous"
        );
        assert_eq!(sound.playing, None);
        assert_eq!(sound.failed_ambients.len(), 1);
        assert!(sound.failed.is_empty());
        let calls_after_first = ambient_calls.load(Ordering::Acquire);
        sound.cue(SoundCue::Ambient(shared_tag), 4);
        assert_eq!(
            ambient_calls.load(Ordering::Acquire),
            calls_after_first,
            "cached failed ambient must not re-query source"
        );

        sound.cue(SoundCue::Music(shared_tag), 5);
        assert!(
            sound.busy(),
            "failed ambient cache must not block soun with identical FourCC"
        );
        assert_eq!(sound.playing, Some(shared_tag));

        let missing = FourCC(*b"none");
        sound.cue(SoundCue::Narration(missing), 6);
        assert!(!sound.busy(), "failed replacement must stop previous track");
        assert_eq!(sound.playing, None);

        sound.cue(SoundCue::Music(TRACK), 7);
        assert!(sound.busy());
        sound.cue(SoundCue::Narration(missing), 8);
        assert!(
            !sound.busy(),
            "cached failed replacement must also stop previous track"
        );
        assert_eq!(sound.playing, None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn async_ambient_idempotency_failed_cache_and_failed_replacement_behavior() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct GatedCounting {
            entered_tx: Sender<(bool, FourCC)>,
            release_rx: Receiver<()>,
            sound_calls: Arc<AtomicUsize>,
            ambient_calls: Arc<AtomicUsize>,
        }

        impl SoundSource for GatedCounting {
            fn sound(&mut self, _: &[String], id: FourCC, _: u32) -> Reading {
                self.sound_calls.fetch_add(1, Ordering::AcqRel);
                let _ = self.entered_tx.send((false, id));
                let _ = self.release_rx.recv();
                if id == FourCC(*b"none") {
                    return Reading::Failed;
                }
                Reading::Sound(Loaded {
                    buffer: Arc::new(SoundBuffer::from_f32_stereo(vec![0.25; 9600], RATE)),
                    gain: 1.0,
                })
            }

            fn ambient(&mut self, _: &[String], id: FourCC) -> Option<FourCC> {
                self.ambient_calls.fetch_add(1, Ordering::AcqRel);
                let _ = self.entered_tx.send((true, id));
                let _ = self.release_rx.recv();
                if id == FourCC(*b"wisc") {
                    Some(FourCC(*b"loop"))
                } else {
                    None
                }
            }
        }

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let sound_calls = Arc::new(AtomicUsize::new(0));
        let ambient_calls = Arc::new(AtomicUsize::new(0));
        let audio = SharedAudio::new(RATE, 1.0);
        let link = AudioLink {
            audio: audio.clone(),
            stats: Arc::new(CallbackStats::default()),
        };
        let mut sound = MenuSound::with_source(
            Some(link),
            Box::new(GatedCounting {
                entered_tx,
                release_rx,
                sound_calls: Arc::clone(&sound_calls),
                ambient_calls: Arc::clone(&ambient_calls),
            }),
        )
        .into_async();

        let ambient = FourCC(*b"wisc");
        sound.cue(SoundCue::Ambient(ambient), 0);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            (true, ambient)
        );
        release_tx.send(()).unwrap();
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            (false, FourCC(*b"loop"))
        );
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.playing != Some(ambient) {
            assert!(std::time::Instant::now() < deadline);
            sound.update(10);
            std::thread::yield_now();
        }
        sound.cue(SoundCue::Ambient(ambient), 11);
        sound.cue(SoundCue::Ambient(ambient), 12);
        assert_eq!(ambient_calls.load(Ordering::Acquire), 1);
        assert_eq!(sound_calls.load(Ordering::Acquire), 1);

        let missing_ambient = FourCC(*b"bad1");
        sound.cue(SoundCue::Ambient(missing_ambient), 20);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            (true, missing_ambient)
        );
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.busy() {
            assert!(std::time::Instant::now() < deadline);
            sound.update(25);
            std::thread::yield_now();
        }
        assert_eq!(sound.playing, None);
        assert_eq!(sound.failed_ambients.len(), 1);
        assert!(sound.failed.is_empty());
        let calls_before = ambient_calls.load(Ordering::Acquire);
        sound.cue(SoundCue::Ambient(missing_ambient), 30);
        assert!(!sound.busy());
        assert_eq!(ambient_calls.load(Ordering::Acquire), calls_before);

        let missing_soun = FourCC(*b"none");
        sound.cue(SoundCue::Music(TRACK), 40);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            (false, TRACK)
        );
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.playing != Some(TRACK) {
            assert!(std::time::Instant::now() < deadline);
            sound.update(45);
            std::thread::yield_now();
        }
        sound.cue(SoundCue::Narration(missing_soun), 50);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            (false, missing_soun)
        );
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while sound.busy() {
            assert!(std::time::Instant::now() < deadline);
            sound.update(55);
            std::thread::yield_now();
        }
        assert_eq!(sound.playing, None);
        assert_eq!(sound.failed.len(), 1);

        sound.cue(SoundCue::Music(TRACK), 60);
        assert_eq!(
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            (false, TRACK)
        );
        sound.cue(SoundCue::Narration(missing_soun), 65);
        assert!(
            !sound.busy(),
            "cached failed replacement must cancel pending track immediately"
        );
        release_tx.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        sound.update(70);
        assert_eq!(
            sound.playing, None,
            "cancelled pending track must not start after cached failure"
        );
        assert_eq!(
            audio.channel_status(STEREO_CHANNEL),
            mandrake_audio::EngineChannelStatus::Idle
        );
    }
}
