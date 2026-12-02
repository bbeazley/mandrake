use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, mpsc};

use mandrake_audio::{EngineChannelStatus, REVERB_PRESETS, ReverbPreset, SharedAudio, SoundBuffer};
use mandrake_common::FourCC;
use mandrake_m3_sim::M3SoundEvent;
use mandrake_session::SoundCue;
use mandrake_tag::m3::M3MeshTag;
use mandrake_tag::mesh::MeshTag;
use mandrake_tag::sound::PermutationHistory;
use mandrake_tag::sound_manager::{
    AmbientSoundSource, DEFAULT_SOUND_PREFERENCE_FLAGS, FULL_VOLUME, LocalRandom, SoundListener,
    SoundManager, WorldPoint, archive_resolver, device_gain, sound_preference_flags,
};
use mandrake_tag::{AmbientSoundTag, SoundTag, TagArchive};
use mandrake_view::camera::Camera;

use crate::args::ReverbMode;
use crate::audio_out::AudioLink;
use crate::map_sound::MapSound;

const LOCAL_SEED: u32 = 0x1337_cafe;
const MARKER_TYPE_SOUND_SOURCE: i16 = 5;

pub(crate) const M3_GAME_SOUND_LIST: FourCC = FourCC(*b"inns");
pub(crate) const M3_GAME_SOUND_GAME_OVER: usize = 6;
pub(crate) const M3_GAME_SOUND_CASUALTY: usize = 7;
pub(crate) const M3_GAME_SOUND_CASUALTIES: usize = 8;

pub(crate) const M3_UI_SOUND_MENU_IN: FourCC = FourCC(*b"inmi");
pub(crate) const M3_UI_SOUND_MENU_OUT: FourCC = FourCC(*b"inmo");
pub(crate) const M3_UI_SOUND_OK: FourCC = FourCC(*b"inok");
pub(crate) const M3_UI_SOUND_CANCEL: FourCC = FourCC(*b"incb");
pub(crate) const M3_MENU_MUSIC_TRACKS: [FourCC; 3] =
    [FourCC(*b"tit1"), FourCC(*b"tit2"), FourCC(*b"tit3")];
pub(crate) const M3_EPILOGUE_MUSIC: FourCC = FourCC(*b"epil");

pub(crate) fn resolve_m3_movie_mp3(game_dir: &Path, id: FourCC) -> Option<PathBuf> {
    let movies_dir = game_dir.join("movies");
    let target_lower = if id == M3_EPILOGUE_MUSIC {
        "epilogue.mp3".to_owned()
    } else if id.0.iter().all(u8::is_ascii_alphanumeric) {
        format!("{}.mp3", id.as_str().to_ascii_lowercase())
    } else {
        return None;
    };

    let direct = if id == M3_EPILOGUE_MUSIC {
        movies_dir.join("Epilogue.mp3")
    } else {
        movies_dir.join(format!("{}.mp3", id.as_str()))
    };
    if direct.is_file() {
        return Some(direct);
    }

    let entries = std::fs::read_dir(&movies_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.to_ascii_lowercase() == target_lower
        {
            return Some(path);
        }
    }
    None
}

pub(crate) fn decode_m3_mp3(path: &Path, target_rate: u32) -> Option<SoundBuffer> {
    let decoded = mandrake_audio::decode_mp3_file(path).ok()?;
    let buffer = decoded.into_sound_buffer();
    Some(mandrake_audio::resample_buffer(&buffer, target_rate))
}

const STEREO_CHANNEL: usize = 7;
const UI_SFX_CHANNEL: usize = 6;
const MS_PER_TICK: u64 = 1000 / 30;

#[derive(Clone, Copy, Debug)]
struct Fade {
    from_ms: u64,
    length_ms: u64,
}

#[cfg(not(target_arch = "wasm32"))]
struct Mp3DecodeJob {
    generation: u64,
    tag: FourCC,
    path: PathBuf,
    target_rate: u32,
    looping: bool,
    audio: SharedAudio,
}

#[cfg(not(target_arch = "wasm32"))]
enum Mp3DecodeResult {
    Ready {
        generation: u64,
        buffer: Arc<SoundBuffer>,
        looping: bool,
    },
    Failed {
        generation: u64,
        tag: FourCC,
    },
}

pub(crate) struct M3MenuSound {
    link: Option<AudioLink>,
    archive: Arc<TagArchive>,
    game_dir: PathBuf,
    random: LocalRandom,
    histories: HashMap<FourCC, PermutationHistory>,
    failed: HashSet<FourCC>,
    playing: Option<FourCC>,
    gain: f32,
    looping: Option<Arc<SoundBuffer>>,
    fade: Option<Fade>,
    #[cfg(not(target_arch = "wasm32"))]
    generation: u64,
    #[cfg(not(target_arch = "wasm32"))]
    channel_gen: Arc<Mutex<u64>>,
    #[cfg(not(target_arch = "wasm32"))]
    pending_mp3: Option<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    job_tx: Option<mpsc::Sender<Mp3DecodeJob>>,
    #[cfg(not(target_arch = "wasm32"))]
    result_rx: Option<mpsc::Receiver<Mp3DecodeResult>>,
}

impl M3MenuSound {
    pub(crate) fn new(
        link: Option<AudioLink>,
        archive: Arc<TagArchive>,
        game_dir: PathBuf,
        seed: u32,
    ) -> Self {
        Self {
            link,
            archive,
            game_dir,
            random: LocalRandom::new(seed),
            histories: HashMap::new(),
            failed: HashSet::new(),
            playing: None,
            gain: 0.0,
            looping: None,
            fade: None,
            #[cfg(not(target_arch = "wasm32"))]
            generation: 0,
            #[cfg(not(target_arch = "wasm32"))]
            channel_gen: Arc::new(Mutex::new(0)),
            #[cfg(not(target_arch = "wasm32"))]
            pending_mp3: None,
            #[cfg(not(target_arch = "wasm32"))]
            job_tx: None,
            #[cfg(not(target_arch = "wasm32"))]
            result_rx: None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.pending_mp3.is_some() {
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
        match cue {
            SoundCue::Music(tag) | SoundCue::Narration(tag) => self.play(tag, false),
            SoundCue::Ambient(tag) => self.play_ambient(tag),
            SoundCue::FadeOut { ticks } => self.fade_out(ticks, now_ms),
            SoundCue::Stop => self.stop(),
        }
    }

    pub(crate) fn update(&mut self, now_ms: u64) {
        #[cfg(not(target_arch = "wasm32"))]
        self.drain_mp3_results();

        let Some(link) = &self.link else { return };
        if let Some(fade) = self.fade {
            let elapsed = now_ms.saturating_sub(fade.from_ms);
            if elapsed >= fade.length_ms {
                self.stop();
                return;
            }
            let gain = self.gain * (1.0 - elapsed as f32 / fade.length_ms as f32);
            link.audio.channel_set_gains(STEREO_CHANNEL, gain, gain);
        }
        if self.playing.is_none() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.pending_mp3.is_some() {
            return;
        }
        match link.audio.channel_status(STEREO_CHANNEL) {
            EngineChannelStatus::Queued => {}
            status => match &self.looping {
                Some(buffer) => link
                    .audio
                    .channel_queue_resampled(STEREO_CHANNEL, buffer.clone()),
                None if status == EngineChannelStatus::Idle => self.playing = None,
                None => {}
            },
        }
    }

    pub(crate) fn stop(&mut self) {
        self.fade = None;
        self.looping = None;
        self.playing = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pending_mp3 = None;
            let mut guard = self.channel_gen.lock().unwrap_or_else(|e| e.into_inner());
            self.generation = self.generation.wrapping_add(1);
            *guard = self.generation;
            if let Some(link) = &self.link {
                link.audio.channel_stop(STEREO_CHANNEL);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(link) = &self.link {
            link.audio.channel_stop(STEREO_CHANNEL);
        }
    }

    pub(crate) fn play_ui_sfx(&mut self, id: FourCC) {
        let Some(rate) = self.link.as_ref().map(|l| l.audio.device_rate()) else {
            return;
        };
        let Some((buffer, gain)) = self.load_soun_tag(id, rate) else {
            return;
        };
        if let Some(link) = &self.link {
            link.audio.channel_stop(UI_SFX_CHANNEL);
            link.audio.channel_set_gains(UI_SFX_CHANNEL, gain, gain);
            link.audio.channel_queue_resampled(UI_SFX_CHANNEL, buffer);
        }
    }

    fn fade_out(&mut self, ticks: u16, now_ms: u64) {
        if self.playing.is_none() {
            return;
        }
        let length_ms = u64::from(ticks) * MS_PER_TICK;
        let sooner = self
            .fade
            .is_none_or(|fade| fade.from_ms + fade.length_ms > now_ms + length_ms);
        if sooner {
            self.fade = Some(Fade {
                from_ms: now_ms,
                length_ms,
            });
        }
    }

    fn play_ambient(&mut self, tag: FourCC) {
        if resolve_m3_movie_mp3(&self.game_dir, tag).is_some() {
            self.play(tag, true);
            return;
        }
        let continuous = self
            .archive
            .find_tag_by_id(FourCC(*b"amso"), tag)
            .and_then(|entry| self.archive.get_tag_data(entry).ok())
            .and_then(|data| AmbientSoundTag::from_bytes(&data).ok())
            .and_then(|amso| amso.continuous_sound());
        let Some(sound_id) = continuous else {
            return;
        };
        self.play(sound_id, true);
    }

    fn play(&mut self, tag: FourCC, looping: bool) {
        if self.playing == Some(tag) && self.fade.is_none() {
            return;
        }
        if self.failed.contains(&tag) {
            return;
        }
        let Some(rate) = self.link.as_ref().map(|l| l.audio.device_rate()) else {
            return;
        };
        if let Some(mp3_path) = resolve_m3_movie_mp3(&self.game_dir, tag) {
            self.play_mp3(tag, mp3_path, rate, looping);
            return;
        }
        let Some((buffer, gain)) = self.load_soun_tag(tag, rate) else {
            return;
        };
        self.start_sync(tag, buffer, gain, looping);
    }

    fn start_sync(&mut self, tag: FourCC, buffer: Arc<SoundBuffer>, gain: f32, looping: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pending_mp3 = None;
            let mut guard = self.channel_gen.lock().unwrap_or_else(|e| e.into_inner());
            self.generation = self.generation.wrapping_add(1);
            *guard = self.generation;
            if let Some(link) = &self.link {
                link.audio.channel_stop(STEREO_CHANNEL);
                link.audio.channel_set_gains(STEREO_CHANNEL, gain, gain);
                link.audio
                    .channel_queue_resampled(STEREO_CHANNEL, buffer.clone());
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(link) = &self.link {
            link.audio.channel_stop(STEREO_CHANNEL);
            link.audio.channel_set_gains(STEREO_CHANNEL, gain, gain);
            link.audio
                .channel_queue_resampled(STEREO_CHANNEL, buffer.clone());
        }
        self.playing = Some(tag);
        self.gain = gain;
        self.fade = None;
        self.looping = looping.then_some(buffer);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn play_mp3(&mut self, tag: FourCC, path: PathBuf, target_rate: u32, looping: bool) {
        let Some(audio) = self.link.as_ref().map(|l| l.audio.clone()) else {
            return;
        };
        let generation = {
            let mut guard = self.channel_gen.lock().unwrap_or_else(|e| e.into_inner());
            self.generation = self.generation.wrapping_add(1);
            *guard = self.generation;
            audio.channel_stop(STEREO_CHANNEL);
            self.generation
        };
        self.playing = Some(tag);
        self.gain = 1.0;
        self.fade = None;
        self.looping = None;
        self.pending_mp3 = Some(generation);

        let tx = self.ensure_worker();
        if tx
            .send(Mp3DecodeJob {
                generation,
                tag,
                path,
                target_rate,
                looping,
                audio,
            })
            .is_err()
        {
            self.pending_mp3 = None;
            self.playing = None;
            self.failed.insert(tag);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn play_mp3(&mut self, tag: FourCC, path: PathBuf, target_rate: u32, looping: bool) {
        match decode_m3_mp3(&path, target_rate) {
            Some(buffer) => self.start_sync(tag, Arc::new(buffer), 1.0, looping),
            None => {
                self.failed.insert(tag);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ensure_worker(&mut self) -> &mpsc::Sender<Mp3DecodeJob> {
        if self.job_tx.is_none() {
            let (job_tx, job_rx) = mpsc::channel::<Mp3DecodeJob>();
            let (result_tx, result_rx) = mpsc::channel::<Mp3DecodeResult>();
            let channel_gen = Arc::clone(&self.channel_gen);
            let _ = std::thread::Builder::new()
                .name("m3-mp3-decode".to_owned())
                .spawn(move || {
                    while let Ok(job) = job_rx.recv() {
                        let stale = {
                            let g = channel_gen.lock().unwrap_or_else(|e| e.into_inner());
                            *g != job.generation
                        };
                        if stale {
                            continue;
                        }
                        let decoded = decode_m3_mp3(&job.path, job.target_rate);
                        let result = {
                            let g = channel_gen.lock().unwrap_or_else(|e| e.into_inner());
                            if *g != job.generation {
                                None
                            } else if let Some(buf) = decoded {
                                let buf = Arc::new(buf);
                                job.audio.channel_stop(STEREO_CHANNEL);
                                job.audio.channel_set_gains(STEREO_CHANNEL, 1.0, 1.0);
                                job.audio
                                    .channel_queue_resampled(STEREO_CHANNEL, buf.clone());
                                Some(Mp3DecodeResult::Ready {
                                    generation: job.generation,
                                    buffer: buf,
                                    looping: job.looping,
                                })
                            } else {
                                Some(Mp3DecodeResult::Failed {
                                    generation: job.generation,
                                    tag: job.tag,
                                })
                            }
                        };
                        if let Some(res) = result {
                            let _ = result_tx.send(res);
                        }
                    }
                });
            self.job_tx = Some(job_tx);
            self.result_rx = Some(result_rx);
        }
        self.job_tx.as_ref().expect("worker channel initialized")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn drain_mp3_results(&mut self) {
        let Some(rx) = &self.result_rx else { return };
        while let Ok(res) = rx.try_recv() {
            match res {
                Mp3DecodeResult::Ready {
                    generation,
                    buffer,
                    looping,
                } => {
                    if self.pending_mp3 == Some(generation) {
                        self.pending_mp3 = None;
                        if looping {
                            self.looping = Some(buffer);
                        }
                    }
                }
                Mp3DecodeResult::Failed { generation, tag } => {
                    if self.pending_mp3 == Some(generation) {
                        self.pending_mp3 = None;
                        self.playing = None;
                        self.failed.insert(tag);
                    }
                }
            }
        }
    }

    fn load_soun_tag(&mut self, id: FourCC, rate: u32) -> Option<(Arc<SoundBuffer>, f32)> {
        let Some(tag) = self
            .archive
            .find_tag_by_id(FourCC(*b"soun"), id)
            .and_then(|entry| self.archive.get_tag_data(entry).ok())
            .and_then(|data| SoundTag::from_bytes(&data).ok())
        else {
            self.failed.insert(id);
            return None;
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
        let permutation = tag.choose_permutation(history, || random.next_u16())?;
        let Some(buffer) = tag.decode_permutation(permutation).and_then(|pcm| {
            SoundBuffer::from_pcm16_interleaved(pcm.channels, pcm.sample_rate, pcm.samples)
        }) else {
            self.failed.insert(id);
            return None;
        };
        let pitch = pitch.max(1) as f32 / f32::from(FULL_VOLUME);
        Some((
            Arc::new(mandrake_audio::resample_buffer_with_pitch(
                &buffer, rate, pitch,
            )),
            device_gain(volume as i16),
        ))
    }
}

fn parse_soli_tags(list: &[u8]) -> Vec<Option<FourCC>> {
    list.get(0x10..)
        .unwrap_or_default()
        .as_chunks::<8>()
        .0
        .iter()
        .map(|e| {
            let tag = [e[0], e[1], e[2], e[3]];
            (tag != [0xff; 4] && tag != [0; 4]).then_some(FourCC(tag))
        })
        .collect()
}

pub(crate) fn m3_point_to_sound_world(pos: [i32; 3]) -> WorldPoint {
    WorldPoint::new(pos[0], pos[1], pos[2])
}

pub(crate) fn m3_listener(mesh: &MeshTag, camera: &Camera) -> SoundListener {
    let half_w = f32::from(mesh.cell_width) * 0.5;
    let half_d = f32::from(mesh.cell_height) * 0.5;
    let eye = camera.eye_position();
    let location = WorldPoint::new(
        ((half_w - eye[0]) * 512.0).round() as i32,
        ((eye[2] + half_d) * 512.0).round() as i32,
        (eye[1] * 512.0).round() as i32,
    );
    let facing = (camera.yaw - std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU);
    let facing = ((facing / std::f32::consts::TAU) * 65536.0).round() as i64 as u16;
    SoundListener::from_observer(location, facing)
}

pub(crate) fn m3_sound_preference_flags(game_dir: &Path) -> u16 {
    crate::game_files::read(&game_dir.join("preferences/sound"))
        .ok()
        .and_then(|file| sound_preference_flags(&file))
        .unwrap_or(DEFAULT_SOUND_PREFERENCE_FLAGS)
}

pub(crate) fn m3_reverb_preset(mesh_reverb: Option<i32>) -> Option<&'static ReverbPreset> {
    // Unconfigured Myth III meshes carry 0 in the environment slot; only explicit presets 1..=21 activate reverb.
    match mesh_reverb {
        Some(id @ 1..=21) => REVERB_PRESETS.get(id as usize),
        _ => None,
    }
}

pub(crate) struct M3AudioPlayer {
    audio: Option<SharedAudio>,
    sound: MapSound,
}

impl M3AudioPlayer {
    #[cfg(test)]
    pub(crate) fn new(
        audio: Option<SharedAudio>,
        archive: &TagArchive,
        mesh: &M3MeshTag,
        game_dir: &Path,
    ) -> Self {
        Self::new_with_config(audio, archive, mesh, game_dir, true, ReverbMode::Auto)
    }

    pub(crate) fn new_with_config(
        audio: Option<SharedAudio>,
        archive: &TagArchive,
        mesh: &M3MeshTag,
        game_dir: &Path,
        sound_3d: bool,
        reverb_mode: ReverbMode,
    ) -> Self {
        let mut manager = SoundManager::new(LOCAL_SEED);
        manager.map_size = (
            i32::from(mesh.mesh.cell_width),
            i32::from(mesh.mesh.cell_height),
        );
        let reverb_preset = m3_reverb_preset(mesh.mesh.reverb);
        let mut sound = MapSound::with_manager(manager);
        sound.mesh_reverb = reverb_preset.and(mesh.mesh.reverb);
        sound.apply_sound_preferences(m3_sound_preference_flags(game_dir));
        sound.apply_sound_config(sound_3d, reverb_mode);
        if let Some(entry) = archive.find_tag_by_id(FourCC(*b"soli"), M3_GAME_SOUND_LIST)
            && let Ok(raw) = archive.get_tag_data(entry)
        {
            sound.game_sound_tags = parse_soli_tags(&raw);
        }
        if let Some(audio) = audio.as_ref() {
            sound.sync_reverb(audio);
            let archives = [archive];
            let mut resolver = archive_resolver(&archives);
            if let Some(amso_id) = mesh.ambient_sound_tag {
                sound.manager.global_ambient = sound.load_ambient_with(amso_id, &mut resolver);
            }
            for marker in mesh
                .mesh
                .markers
                .iter()
                .filter(|m| m.marker_type == MARKER_TYPE_SOUND_SOURCE)
            {
                let Some(palette) = mesh
                    .mesh
                    .palettes
                    .iter()
                    .filter(|p| p.marker_type == MARKER_TYPE_SOUND_SOURCE)
                    .nth(marker.palette_index as usize)
                else {
                    continue;
                };
                if let Some(definition) = sound.load_ambient_with(palette.tag_id, &mut resolver) {
                    sound.manager.sources.push(AmbientSoundSource {
                        definition,
                        location: m3_point_to_sound_world([marker.x, marker.y, marker.z]),
                        volume: FULL_VOLUME,
                    });
                }
            }
        }
        Self { audio, sound }
    }

    #[cfg(test)]
    pub(crate) fn apply_sound_preferences(&mut self, flags: u16) {
        self.sound.apply_sound_preferences(flags);
        if let Some(audio) = self.audio.as_ref() {
            self.sound.sync_reverb(audio);
        }
    }

    #[cfg(test)]
    pub(crate) fn apply_sound_config(&mut self, sound_3d: bool, reverb_mode: ReverbMode) {
        self.sound.apply_sound_config(sound_3d, reverb_mode);
        if let Some(audio) = self.audio.as_ref() {
            self.sound.sync_reverb(audio);
        }
    }

    fn resolve_sound(&mut self, archive: &TagArchive, sound_id: FourCC) -> Option<usize> {
        if let Some(index) = self.sound.manager.sound_index(sound_id) {
            return Some(index);
        }
        let archives = [archive];
        let mut resolver = archive_resolver(&archives);
        self.sound.load_sound_with(sound_id, &mut resolver)
    }

    pub(crate) fn play_events(
        &mut self,
        archive: &TagArchive,
        events: &[M3SoundEvent],
        listener: &SoundListener,
    ) {
        let Some(audio) = self.audio.clone() else {
            return;
        };
        for ev in events {
            let Some(index) = self.resolve_sound(archive, ev.sound_tag) else {
                continue;
            };
            let location = ev.position.map(m3_point_to_sound_world);
            self.sound
                .play_object(index, location, None, [0; 3], listener, &audio);
        }
    }

    pub(crate) fn game_sound_tag(&self, index: usize) -> Option<FourCC> {
        self.sound
            .game_sound_tags
            .get(index)
            .copied()
            .flatten()
            .or(match index {
                M3_GAME_SOUND_GAME_OVER => Some(FourCC(*b"gaov")),
                M3_GAME_SOUND_CASUALTY => Some(FourCC(*b"casu")),
                M3_GAME_SOUND_CASUALTIES => Some(FourCC(*b"casv")),
                _ => None,
            })
    }

    pub(crate) fn play_game_sound(
        &mut self,
        archive: &TagArchive,
        index: usize,
        listener: &SoundListener,
    ) -> Option<FourCC> {
        let sound_id = self.game_sound_tag(index)?;
        if let Some(audio) = self.audio.clone()
            && let Some(sound_idx) = self.resolve_sound(archive, sound_id)
        {
            self.sound.play_game_sound(sound_idx, listener, &audio);
        }
        Some(sound_id)
    }

    pub(crate) fn update(&mut self, ticks: i32, listener: &SoundListener) {
        let Some(audio) = self.audio.clone() else {
            return;
        };
        self.sound.update(ticks, listener, &audio);
    }

    pub(crate) fn stop_all(&mut self) {
        if let Some(audio) = self.audio.as_ref() {
            self.sound.stop_all(audio);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandrake_audio::{EngineChannelStatus, SharedAudio};

    fn dummy_m3_mesh() -> M3MeshTag {
        let mut raw = vec![0u8; M3MeshTag::HEADER_SIZE + 1024 * 32];
        raw[0x08..0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw[0x18..0x1c].copy_from_slice(&(M3MeshTag::HEADER_SIZE as u32).to_be_bytes());
        raw[0x1c..0x20].copy_from_slice(&((1024 * 32) as u32).to_be_bytes());
        let mut mesh = M3MeshTag::from_bytes(&raw).expect("valid minimal M3 mesh");
        mesh.mesh.mesh_id = FourCC(*b"01yu");
        mesh
    }

    #[test]
    fn briefing_mp3_is_not_played_in_level() {
        let dir = std::env::temp_dir().join("mandrake_m3_audio_no_briefing_test");
        let movies = dir.join("movies");
        let _ = std::fs::create_dir_all(&movies);
        let mp3_path = movies.join("01yu.mp3");
        let _ = std::fs::write(&mp3_path, b"not-even-read");

        let archive = TagArchive::from_tfl_tags("test", Vec::new());
        let mesh = dummy_m3_mesh();
        let shared = SharedAudio::new(44_100, 1.0);
        let mut player = M3AudioPlayer::new(Some(shared.clone()), &archive, &mesh, &dir);
        let listener = m3_listener(&mesh.mesh, &Camera::new([0.0, 0.0, 0.0], 12.0, 0.0, 0.6));
        player.update(1, &listener);

        for ch in 0..8 {
            assert_eq!(shared.channel_status(ch), EngineChannelStatus::Idle);
        }

        let _ = std::fs::remove_file(&mp3_path);
        let _ = std::fs::remove_dir(&movies);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn m3_menu_sound_worker_clears_busy_on_failed_mp3() {
        let dir =
            std::env::temp_dir().join(format!("mandrake_m3_audio_bad_mp3_{}", std::process::id()));
        let movies = dir.join("movies");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&movies).unwrap();
        std::fs::write(movies.join("bad1.mp3"), b"not valid mp3 data").unwrap();

        let archive = Arc::new(TagArchive::from_tfl_tags("empty", Vec::new()));
        let shared = SharedAudio::new(44_100, 1.0);
        let link = AudioLink {
            audio: shared.clone(),
            stats: Arc::new(crate::audio_out::CallbackStats::default()),
        };
        let mut sound = M3MenuSound::new(Some(link), archive, dir.clone(), 1);
        sound.cue(SoundCue::Narration(FourCC(*b"bad1")), 0);
        assert!(sound.busy());

        for i in 0..200 {
            sound.update(i * 10);
            if !sound.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(
            !sound.busy(),
            "failed background decode should clear busy()"
        );
        assert_eq!(
            shared.channel_status(STEREO_CHANNEL),
            EngineChannelStatus::Idle
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn m3_reverb_preset_maps_explicit_presets_and_disables_zero_absent_or_invalid() {
        assert_eq!(m3_reverb_preset(None), None);
        assert_eq!(m3_reverb_preset(Some(-1)), None);
        assert_eq!(m3_reverb_preset(Some(0)), None);
        assert_eq!(m3_reverb_preset(Some(22)), None);
        assert_eq!(m3_reverb_preset(Some(25)), None);
        assert_eq!(m3_reverb_preset(Some(REVERB_PRESETS.len() as i32)), None);
        assert_eq!(m3_reverb_preset(Some(99)), None);
        for id in [1, 6, 8, 15, 18, 19, 21] {
            assert_eq!(
                m3_reverb_preset(Some(id)),
                Some(&REVERB_PRESETS[id as usize])
            );
        }
    }

    #[test]
    fn m3_sound_preferences_default_to_3d_off_and_read_file() {
        let dir =
            std::env::temp_dir().join(format!("mandrake_m3_sound_prefs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            m3_sound_preference_flags(&dir),
            DEFAULT_SOUND_PREFERENCE_FLAGS
        );
        assert_eq!(
            m3_sound_preference_flags(&dir) & mandrake_tag::sound_manager::SOUND_PREFERENCE_3D,
            0
        );

        let prefs_dir = dir.join("preferences");
        std::fs::create_dir_all(&prefs_dir).unwrap();
        let mut file = vec![0u8; 0x48];
        file[0x24..0x2c].copy_from_slice(b"prefsoun");
        file[0x38..0x3a].copy_from_slice(&[0, 1]);
        file[0x40..0x42].copy_from_slice(&3u16.to_be_bytes());
        std::fs::write(prefs_dir.join("sound"), &file).unwrap();
        assert_eq!(m3_sound_preference_flags(&dir), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn synthetic_soun_bytes() -> Vec<u8> {
        let mut raw = vec![0u8; 64 + 32 + 32 + 34];
        raw[0x06..0x08].copy_from_slice(&0xffffu16.to_be_bytes());
        raw[0x0a..0x0c].copy_from_slice(&0x0100i16.to_be_bytes());
        raw[0x0e..0x10].copy_from_slice(&0x0100i16.to_be_bytes());
        raw[0x14..0x18].copy_from_slice(&96u32.to_be_bytes());
        raw[0x18..0x1c].copy_from_slice(&66u32.to_be_bytes());
        raw[0x24..0x28].copy_from_slice(&1u32.to_be_bytes());
        raw[0x28..0x2c].copy_from_slice(&64u32.to_be_bytes());
        raw[0x2c..0x30].copy_from_slice(&32u32.to_be_bytes());
        let hdr = 96;
        raw[hdr..hdr + 4].copy_from_slice(&1u32.to_be_bytes());
        raw[hdr + 4..hdr + 6].copy_from_slice(&16u16.to_be_bytes());
        raw[hdr + 6..hdr + 8].copy_from_slice(&1u16.to_be_bytes());
        raw[hdr + 8..hdr + 10].copy_from_slice(&1u16.to_be_bytes());
        raw[hdr + 12..hdr + 16].copy_from_slice(&0x5622_0000u32.to_be_bytes());
        raw[hdr + 16..hdr + 20].copy_from_slice(&1u32.to_be_bytes());
        raw[hdr + 32..hdr + 66].fill(0x5a);
        raw
    }

    #[test]
    fn m3_audio_respects_3d_preference_disables_zero_and_clears_on_stop_and_drop() {
        use mandrake_tag::sound_manager::{SOUND_PREFERENCE_3D, SOUND_PREFERENCE_AMBIENT};

        let archive = TagArchive::from_tfl_tags("empty", Vec::new());
        let dir = Path::new("/nonexistent_m3_dir");
        let listener = m3_listener(
            &dummy_m3_mesh().mesh,
            &Camera::new([0.0, 0.0, 0.0], 10.0, 0.0, 0.6),
        );

        let mut cave_mesh = dummy_m3_mesh();
        cave_mesh.mesh.reverb = Some(8);
        let shared = SharedAudio::new(44_100, 1.0);
        shared.set_reverb(Some(&REVERB_PRESETS[0]));
        let mut player = M3AudioPlayer::new(Some(shared.clone()), &archive, &cave_mesh, dir);
        assert!(player.sound.manager.sound_3d);
        assert_eq!(shared.reverb_preset(), Some(REVERB_PRESETS[8]));

        player.apply_sound_preferences(SOUND_PREFERENCE_AMBIENT);
        assert!(!player.sound.manager.sound_3d);
        assert_eq!(shared.reverb_preset(), None);
        player.update(1, &listener);
        assert_eq!(shared.reverb_preset(), None);

        player.apply_sound_preferences(SOUND_PREFERENCE_3D | SOUND_PREFERENCE_AMBIENT);
        assert!(player.sound.manager.sound_3d);
        assert_eq!(shared.reverb_preset(), Some(REVERB_PRESETS[8]));
        player.update(1, &listener);
        assert_eq!(shared.reverb_preset(), Some(REVERB_PRESETS[8]));
        player.stop_all();
        assert_eq!(shared.reverb_preset(), None);

        player.update(1, &listener);
        assert_eq!(shared.reverb_preset(), Some(REVERB_PRESETS[8]));
        drop(player);
        assert_eq!(shared.reverb_preset(), None);

        for disabled in [None, Some(-1), Some(0), Some(22), Some(99)] {
            let mut no_reverb_mesh = dummy_m3_mesh();
            no_reverb_mesh.mesh.reverb = disabled;
            let shared = SharedAudio::new(44_100, 1.0);
            let mut player =
                M3AudioPlayer::new(Some(shared.clone()), &archive, &no_reverb_mesh, dir);
            player.apply_sound_preferences(SOUND_PREFERENCE_3D | SOUND_PREFERENCE_AMBIENT);
            assert_eq!(shared.reverb_preset(), None);
            player.update(1, &listener);
            assert_eq!(shared.reverb_preset(), None);
        }
    }

    fn synthetic_soun_archive(id: FourCC) -> TagArchive {
        let header = mandrake_tag::tfl::GorTagHeader {
            name: "test".to_owned(),
            name_bytes: [0; 32],
            group: FourCC(*b"soun"),
            id,
            reserved: 0,
            version: 1,
            unknown_2c: 0,
            flags: 0,
            offset: 0,
            size: 0,
            user_data: 0,
        };
        TagArchive::from_tfl_tags("synth", vec![(header, synthetic_soun_bytes())])
    }

    #[test]
    fn m3_audio_matrix_of_sound_3d_and_reverb_modes() {
        let archive = synthetic_soun_archive(FourCC(*b"test"));
        let dir = Path::new("/nonexistent_m3_dir");
        let base_mesh = dummy_m3_mesh();
        let listener = m3_listener(
            &base_mesh.mesh,
            &Camera::new([0.0, 0.0, 0.0], 10.0, 0.0, 0.6),
        );

        let cases = [
            (true, ReverbMode::Auto, Some(0), None),
            (true, ReverbMode::Auto, Some(8), Some(REVERB_PRESETS[8])),
            (true, ReverbMode::On, Some(0), None),
            (true, ReverbMode::On, Some(8), Some(REVERB_PRESETS[8])),
            (true, ReverbMode::Off, Some(0), None),
            (true, ReverbMode::Off, Some(8), None),
            (false, ReverbMode::Auto, Some(0), None),
            (false, ReverbMode::Auto, Some(8), None),
            (false, ReverbMode::On, Some(0), None),
            (false, ReverbMode::On, Some(8), None),
            (false, ReverbMode::Off, Some(0), None),
            (false, ReverbMode::Off, Some(8), None),
        ];

        for (sound_3d, reverb_mode, mesh_reverb, expected_reverb) in cases {
            let mut mesh = dummy_m3_mesh();
            mesh.mesh.reverb = mesh_reverb;
            let shared = SharedAudio::new(44_100, 1.0);
            let mut player = M3AudioPlayer::new_with_config(
                Some(shared.clone()),
                &archive,
                &mesh,
                dir,
                sound_3d,
                reverb_mode,
            );
            assert_eq!(player.sound.manager.sound_3d, sound_3d);
            assert_eq!(
                shared.reverb_preset(),
                expected_reverb,
                "sound_3d={sound_3d} reverb={reverb_mode:?} mesh_reverb={mesh_reverb:?}"
            );

            player.play_events(
                &archive,
                &[M3SoundEvent {
                    tick: 1,
                    sound_tag: FourCC(*b"test"),
                    position: Some([
                        listener.location.x - 512,
                        listener.location.y,
                        listener.location.z,
                    ]),
                }],
                &listener,
            );
            let ch = (0..5)
                .find(|&c| shared.channel_status(c) != EngineChannelStatus::Idle)
                .expect("sound queued");
            if sound_3d {
                assert!(shared.channel_space(ch).is_some());
            } else {
                assert_eq!(shared.channel_space(ch), None);
            }

            player.apply_sound_config(!sound_3d, ReverbMode::Off);
            assert_eq!(player.sound.manager.sound_3d, !sound_3d);
            assert_eq!(shared.reverb_preset(), None);
        }
    }
}
