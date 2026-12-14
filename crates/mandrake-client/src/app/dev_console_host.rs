use std::path::PathBuf;

use mandrake_tag::tfl::Game;
use winit::event::KeyEvent;

use crate::app::ClientApp;
use crate::app::fps_cap::FpsCap;
use crate::args::{ReverbMode, Water};
use crate::controls::{Modifiers, MouseWheel};
use crate::dev_console::{
    ConsoleStats, ConsoleStreamStats, CvarRegistry, CvarValue, DevConsoleAction, DevConsoleHost,
    DevConsoleKeyEvent, PluginInfo, PresetDumpData, SyncHealth,
};
use crate::lighting::{
    DEFAULT_SUN_AZIMUTH, DEFAULT_SUN_COLOR, DEFAULT_SUN_ELEVATION, DirectionalSun,
};
use crate::ui_scale::{Sampling, UiFilter, UiScaleMode};

pub(crate) fn sampling_to_cvar(s: Sampling) -> &'static str {
    match s {
        Sampling::Software => "nearest",
        Sampling::Linear => "linear",
        Sampling::Bicubic => "bicubic",
        Sampling::Sharp => "sharp",
    }
}

pub(crate) fn parse_sampling_cvar(s: &str) -> Result<Sampling, String> {
    match s {
        "nearest" | "software" => Ok(Sampling::Software),
        "linear" => Ok(Sampling::Linear),
        "bicubic" => Ok(Sampling::Bicubic),
        "sharp" => Ok(Sampling::Sharp),
        _ => Err(format!("unknown sampling mode '{s}'")),
    }
}

pub(crate) fn sprite_filter_to_cvar(f: Option<UiFilter>) -> &'static str {
    match f.unwrap_or(UiFilter::Sharp) {
        UiFilter::Nearest => "nearest",
        UiFilter::Linear => "linear",
        UiFilter::Sharp => "sharp",
        UiFilter::Lanczos2 => "lanczos2",
    }
}

pub(crate) fn parse_sprite_filter_cvar(s: &str) -> Result<UiFilter, String> {
    match s {
        "nearest" => Ok(UiFilter::Nearest),
        "linear" => Ok(UiFilter::Linear),
        "sharp" => Ok(UiFilter::Sharp),
        "lanczos2" => Ok(UiFilter::Lanczos2),
        _ => Err(format!("unknown sprite filter '{s}'")),
    }
}

pub(crate) fn reverb_to_cvar(r: ReverbMode) -> &'static str {
    match r {
        ReverbMode::Auto => "auto",
        ReverbMode::On => "on",
        ReverbMode::Off => "off",
    }
}

pub(crate) fn parse_reverb_cvar(s: &str) -> Result<ReverbMode, String> {
    match s {
        "auto" => Ok(ReverbMode::Auto),
        "on" => Ok(ReverbMode::On),
        "off" => Ok(ReverbMode::Off),
        _ => Err(format!("unknown reverb mode '{s}'")),
    }
}

pub(crate) fn parse_mouse_wheel_cvar(s: &str) -> Result<MouseWheel, String> {
    match s {
        "ignored" => Ok(MouseWheel::Ignored),
        "move" => Ok(MouseWheel::Move),
        "zoom" => Ok(MouseWheel::Zoom),
        "cycle_presets" => Ok(MouseWheel::CyclePresets),
        "cycle_inventory" => Ok(MouseWheel::CycleInventory),
        _ => Err(format!("unknown mouse_wheel mode '{s}'")),
    }
}

pub(crate) fn fps_cap_to_int(cap: FpsCap) -> i32 {
    match cap {
        FpsCap::Off | FpsCap::Auto => 0,
        FpsCap::Fixed(n) => n.min(1000) as i32,
    }
}

pub(crate) fn int_to_fps_cap(v: i32) -> FpsCap {
    if v <= 0 {
        FpsCap::Off
    } else {
        FpsCap::Fixed(v as u32)
    }
}

pub(crate) fn sync_ao_cvars(r: &mut CvarRegistry, cfg: mandrake_render::GtaoConfig) {
    r.sync_initial(
        "render.ao",
        CvarValue::enum_val(cfg.quality.as_str(), crate::dev_console::cvar::AO_CHOICES),
    );
    r.sync_initial("render.ao_radius", CvarValue::Float(cfg.sanitized_radius()));
    r.sync_initial(
        "render.ao_strength",
        CvarValue::Float(cfg.sanitized_strength()),
    );
}

pub(crate) fn sync_stream_cvars(r: &mut CvarRegistry, enabled: bool, budget_mb: f32) {
    r.sync_initial("stream.enabled", CvarValue::Bool(enabled));
    r.sync_initial(
        "stream.budget_mb",
        CvarValue::Float(budget_mb.clamp(
            crate::args::MIN_STREAM_BUDGET_MB,
            crate::args::MAX_STREAM_BUDGET_MB,
        )),
    );
}

pub(crate) fn apply_ao_cvar(
    cfg: &mut mandrake_render::GtaoConfig,
    name: &str,
    value: &CvarValue,
) -> Option<Result<(), String>> {
    match name {
        "render.ao" => {
            let Some(mode) = value.as_str() else {
                return Some(Err("expected string".to_owned()));
            };
            let Some(quality) = mandrake_render::AoQuality::parse(mode) else {
                return Some(Err(format!("invalid ao mode '{mode}'")));
            };
            cfg.quality = quality;
            Some(Ok(()))
        }
        "render.ao_radius" => {
            let Some(radius) = value.as_float() else {
                return Some(Err("expected number".to_owned()));
            };
            cfg.radius = radius.clamp(
                mandrake_render::AO_RADIUS_MIN,
                mandrake_render::AO_RADIUS_MAX,
            );
            Some(Ok(()))
        }
        "render.ao_strength" => {
            let Some(strength) = value.as_float() else {
                return Some(Err("expected number".to_owned()));
            };
            cfg.strength = strength.clamp(
                mandrake_render::AO_STRENGTH_MIN,
                mandrake_render::AO_STRENGTH_MAX,
            );
            Some(Ok(()))
        }
        _ => None,
    }
}

impl ClientApp {
    pub(crate) fn sync_dev_console_initial(&mut self, initial_fps_cap: FpsCap) {
        let r = &mut self.dev_console.registry;
        r.sync_initial(
            "display.night_brightness",
            CvarValue::Int(i32::from(self.lighting.night_brightness)),
        );
        r.sync_initial(
            "display.ui_zoom",
            CvarValue::Int(i32::from(self.ui.zoom.unwrap_or(100))),
        );
        r.sync_initial(
            "display.fps_cap",
            CvarValue::Int(fps_cap_to_int(initial_fps_cap)),
        );
        r.sync_initial(
            "display.frame_budget",
            CvarValue::Bool(self.frame_budget.is_some()),
        );
        r.sync_initial(
            "render.sampling",
            CvarValue::enum_val(
                sampling_to_cvar(self.sampling),
                crate::dev_console::cvar::SAMPLING_CHOICES,
            ),
        );
        r.sync_initial(
            "render.sprites",
            CvarValue::enum_val(
                sprite_filter_to_cvar(self.sprite_filter),
                crate::dev_console::cvar::SPRITE_FILTER_CHOICES,
            ),
        );
        r.sync_initial(
            "render.lighting",
            CvarValue::Bool(self.lighting.enabled || self.lighting.point_shadows),
        );
        r.sync_initial(
            "render.sun_shadows",
            CvarValue::Bool(self.lighting.sun.is_some()),
        );
        r.sync_initial("render.fog", CvarValue::Bool(self.fog.is_enabled()));
        let water_mode = match self.console_view_water {
            Some(Water::Enhanced) => "enhanced",
            Some(Water::Off) => "off",
            None => "auto",
        };
        r.sync_initial(
            "render.water",
            CvarValue::enum_val(water_mode, crate::dev_console::cvar::WATER_CHOICES),
        );
        r.sync_initial(
            "render.fire",
            CvarValue::enum_val(
                if self.fire_enhanced {
                    "enhanced"
                } else {
                    "off"
                },
                crate::dev_console::cvar::FIRE_CHOICES,
            ),
        );
        sync_ao_cvars(r, self.ao_config);
        r.sync_initial(
            "render.resolution_scale",
            CvarValue::Float(self.resolution_scale),
        );
        let sun = self.lighting.sun.unwrap_or(DirectionalSun {
            elevation: DEFAULT_SUN_ELEVATION,
            azimuth: DEFAULT_SUN_AZIMUTH,
            color: DEFAULT_SUN_COLOR,
            intensity: 0.0,
            shadow_strength: 0.0,
        });
        r.sync_initial("lighting.sun_azimuth", CvarValue::Float(sun.azimuth));
        r.sync_initial("lighting.sun_elevation", CvarValue::Float(sun.elevation));
        r.sync_initial("lighting.sun_intensity", CvarValue::Float(sun.intensity));
        r.sync_initial(
            "lighting.sun_shadow_strength",
            CvarValue::Float(sun.shadow_strength),
        );
        r.sync_initial("fog.density", CvarValue::Float(self.fog.density()));
        r.sync_initial("fog.height", CvarValue::Float(self.fog.height_base()));

        let volume = self
            .audio
            .as_ref()
            .map_or(1.0, crate::audio_out::AudioLink::master_volume)
            .clamp(0.0, 1.0);
        r.sync_initial("audio.volume", CvarValue::Float(volume));
        let sound_3d = self.map_sound.as_ref().is_none_or(|ms| ms.sound_3d());
        let hrtf = self.audio.as_ref().is_some_and(|a| a.audio.hrtf());
        let reverb = self
            .map_sound
            .as_ref()
            .map_or(ReverbMode::Auto, |ms| ms.reverb_mode());
        r.sync_initial("audio.sound_3d", CvarValue::Bool(sound_3d));
        r.sync_initial("audio.hrtf", CvarValue::Bool(hrtf));
        r.sync_initial(
            "audio.reverb",
            CvarValue::enum_val(
                reverb_to_cvar(reverb),
                crate::dev_console::cvar::REVERB_CHOICES,
            ),
        );
        r.sync_initial(
            "camera.edge_scroll",
            CvarValue::Bool(self.controls.options.enable_mouse_movement),
        );
        r.sync_initial(
            "camera.confine_cursor",
            CvarValue::Bool(self.controls.options.confine_cursor),
        );
        r.sync_initial(
            "camera.mouse_wheel",
            CvarValue::enum_val(
                self.controls.options.mouse_wheel.as_str(),
                crate::dev_console::cvar::MOUSE_WHEEL_CHOICES,
            ),
        );
        sync_stream_cvars(r, self.async_streaming, self.stream_budget_mb);
    }

    pub(crate) fn handle_dev_console_key(&mut self, event: &KeyEvent) -> bool {
        let mods = Modifiers {
            ctrl: self.winit_modifiers.control_key() || self.held_keys.modifiers().ctrl,
            shift: self.winit_modifiers.shift_key() || self.held_keys.modifiers().shift,
            alt: self.winit_modifiers.alt_key()
                || self.winit_modifiers.super_key()
                || self.held_keys.modifiers().alt,
        };
        let ev = DevConsoleKeyEvent::from_winit(event, mods);
        let action = self.dev_console.handle_key(ev);
        match action {
            DevConsoleAction::Ignored => false,
            DevConsoleAction::Opened => {
                self.clear_held_input();
                true
            }
            DevConsoleAction::Closed | DevConsoleAction::Consumed => true,
            DevConsoleAction::Submit(line) => {
                self.execute_dev_console_line(&line);
                true
            }
        }
    }

    pub(crate) fn execute_dev_console_line(&mut self, line: &str) {
        let mut console = std::mem::take(&mut self.dev_console);
        console.execute(line, self);
        self.dev_console = console;
    }

    fn sync_water_sun_light(&mut self) {
        if self.water_explicit_light {
            return;
        }
        if let Some(settings) = self.water.as_mut() {
            settings.light_direction = None;
            crate::water_config::align_with_sun(settings, self.lighting.sun);
            if let Some(gpu) = self.gpu_state.as_mut()
                && let Some(water) = gpu.rig.water.as_mut()
            {
                water.set_light_direction(&gpu.rig.queue, settings.light_direction);
            }
        }
    }

    fn ensure_sun_mut(&mut self) -> &mut DirectionalSun {
        if self.lighting.sun.is_none() {
            let sun = self.saved_sun.unwrap_or(DirectionalSun {
                elevation: DEFAULT_SUN_ELEVATION,
                azimuth: DEFAULT_SUN_AZIMUTH,
                color: DEFAULT_SUN_COLOR,
                intensity: 0.6,
                shadow_strength: 0.5,
            });
            self.lighting.sun = Some(sun);
        }
        self.lighting.sun.as_mut().expect("sun initialized")
    }
}

impl DevConsoleHost for ClientApp {
    fn apply_cvar(&mut self, name: &str, value: &CvarValue) -> Result<Option<String>, String> {
        match name {
            "display.night_brightness" => {
                let pct = value
                    .as_int()
                    .ok_or_else(|| "expected integer".to_owned())? as i16;
                let clamped = mandrake_conf::clamp_night_brightness(pct);
                self.lighting.set_night_brightness(clamped);
                self.night_brightness_override = Some(clamped);
                return Ok(None);
            }
            "display.ui_zoom" => {
                let wanted = value
                    .as_int()
                    .ok_or_else(|| "expected integer".to_owned())?
                    as u16;
                let level = crate::ui_scale::effective_zoom(
                    wanted,
                    (self.width, self.height),
                    crate::ui_scale::ZOOM_REFERENCE,
                );
                self.ui_mode = UiScaleMode::from_zoom(level);
                self.set_screen_size(self.width, self.height);
                if level != wanted {
                    return Ok(Some(format!("snapped to {level}% for current viewport")));
                }
                return Ok(None);
            }
            "display.fps_cap" => {
                let cap = int_to_fps_cap(
                    value
                        .as_int()
                        .ok_or_else(|| "expected integer".to_owned())?,
                );
                self.fps_cap_override = Some(cap);
                return Ok(None);
            }
            "display.frame_budget" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                if let Some(hud) = self.hud.as_mut() {
                    hud.fps.set_shown(on);
                }
                return Ok(None);
            }
            "render.sampling" => {
                let s = value.as_str().ok_or_else(|| "expected string".to_owned())?;
                self.sampling = parse_sampling_cvar(s)?;
                return Ok(None);
            }
            "render.sprites" => {
                let s = value.as_str().ok_or_else(|| "expected string".to_owned())?;
                self.sprite_filter = Some(parse_sprite_filter_cvar(s)?);
                return Ok(None);
            }
            "render.lighting" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.lighting.point_shadows = on;
                if on {
                    self.lighting.enabled = self.lighting_base_enabled;
                    self.lighting
                        .set_night_brightness(self.lighting.night_brightness);
                } else {
                    if self.lighting.enabled {
                        self.lighting_base_enabled = true;
                    }
                    self.lighting.enabled = false;
                    self.lighting.ambient_tint = [1.0, 1.0, 1.0];
                }
                return Ok(None);
            }
            "render.sun_shadows" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                if on {
                    let sun = self.ensure_sun_mut();
                    if sun.intensity <= 0.0 && sun.shadow_strength <= 0.0 {
                        sun.intensity = 0.6;
                        sun.shadow_strength = 0.5;
                    }
                    self.sync_water_sun_light();
                } else if let Some(sun) = self.lighting.sun.take() {
                    self.saved_sun = Some(sun);
                    self.sync_water_sun_light();
                }
                return Ok(None);
            }
            "render.fog" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.fog.set_enabled(on);
                return Ok(None);
            }
            "render.water" => {
                let mode = value.as_str().ok_or_else(|| "expected string".to_owned())?;
                self.console_view_water = match mode {
                    "enhanced" => Some(Water::Enhanced),
                    "off" => Some(Water::Off),
                    "auto" => None,
                    _ => return Err(format!("invalid water mode '{mode}'")),
                };
                let want_enabled = mode != "off";
                let live_ok = self
                    .gpu_state
                    .as_mut()
                    .is_some_and(|gpu| gpu.rig.set_water_enabled(want_enabled));
                if want_enabled && !live_ok {
                    return Ok(Some("takes effect on next map load".to_owned()));
                }
                return Ok(None);
            }
            "render.fire" => {
                let mode = value.as_str().ok_or_else(|| "expected string".to_owned())?;
                let enabled = match mode {
                    "enhanced" => true,
                    "off" => false,
                    _ => return Err(format!("invalid fire mode '{mode}'")),
                };
                self.fire_enhanced = enabled;
                if let Some(gpu) = self.gpu_state.as_mut() {
                    gpu.rig.set_fire_enhanced(enabled);
                }
                return Ok(None);
            }
            "render.ao" | "render.ao_radius" | "render.ao_strength" => {
                if let Some(res) = apply_ao_cvar(&mut self.ao_config, name, value) {
                    res?;
                    if let Some(gpu) = self.gpu_state.as_mut() {
                        gpu.rig.set_ao_config(self.ao_config);
                    }
                    return Ok(None);
                }
            }
            "render.resolution_scale" => {
                let scale = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                self.resolution_scale = scale.clamp(0.25, 2.0);
                return Ok(None);
            }
            "lighting.sun_azimuth" => {
                let az = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                self.ensure_sun_mut().azimuth = az;
                self.sync_water_sun_light();
                return Ok(None);
            }
            "lighting.sun_elevation" => {
                let el = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                self.ensure_sun_mut().elevation = el;
                self.sync_water_sun_light();
                return Ok(None);
            }
            "lighting.sun_intensity" => {
                let intensity = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                self.ensure_sun_mut().intensity = intensity;
                self.sync_water_sun_light();
                return Ok(None);
            }
            "lighting.sun_shadow_strength" => {
                let strength = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                self.ensure_sun_mut().shadow_strength = strength;
                self.sync_water_sun_light();
                return Ok(None);
            }
            "fog.density" => {
                let density = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                self.fog.set_density(density);
                return Ok(None);
            }
            "fog.height" => {
                let height = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                self.fog.set_height_base(height);
                return Ok(None);
            }
            "audio.volume" => {
                let vol = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(audio) = self.audio.as_ref() {
                    audio.set_master_volume(vol);
                    return Ok(None);
                }
                return Ok(Some("audio device unavailable".to_owned()));
            }
            "audio.sound_3d" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                if let (Some(ms), Some(audio)) = (self.map_sound.as_mut(), self.audio.as_ref()) {
                    let reverb = ms.reverb_mode();
                    ms.set_sound_config(on, reverb, &audio.audio);
                    return Ok(None);
                }
                return Ok(Some("takes effect on next map load".to_owned()));
            }
            "audio.hrtf" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                if let Some(audio) = self.audio.as_ref() {
                    audio.audio.set_hrtf(on);
                    if on && self.map_sound.as_ref().is_some_and(|ms| !ms.sound_3d()) {
                        return Ok(Some(
                            "HRTF enabled, but audio.sound_3d is false — enable audio.sound_3d to hear binaural 3D audio"
                                .to_owned(),
                        ));
                    }
                    return Ok(None);
                }
                return Ok(Some("audio device unavailable".to_owned()));
            }
            "audio.reverb" => {
                let mode =
                    parse_reverb_cvar(value.as_str().ok_or_else(|| "expected string".to_owned())?)?;
                if let (Some(ms), Some(audio)) = (self.map_sound.as_mut(), self.audio.as_ref()) {
                    let sound_3d = ms.sound_3d();
                    ms.set_sound_config(sound_3d, mode, &audio.audio);
                    return Ok(None);
                }
                return Ok(Some("takes effect on next map load".to_owned()));
            }
            "camera.edge_scroll" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.controls.options.enable_mouse_movement = on;
                return Ok(None);
            }
            "camera.confine_cursor" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.controls.options.confine_cursor = on;
                return Ok(None);
            }
            "camera.mouse_wheel" => {
                let mode = parse_mouse_wheel_cvar(
                    value.as_str().ok_or_else(|| "expected string".to_owned())?,
                )?;
                self.controls.options.mouse_wheel = mode;
                return Ok(None);
            }
            "stream.enabled" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.async_streaming = on;
                if let Some(gpu) = self.gpu_state.as_mut() {
                    gpu.rig.streamer.set_enabled(on);
                    if !on {
                        let local_time = crate::media::local_time(self.sim.current_tick);
                        if let Some(detail) = gpu.rig.drain_streaming_sync(
                            &self.mesh_tag,
                            &self.connectors,
                            local_time,
                            self.render_camera.eye_position(),
                        ) {
                            self.landscape_detail = Some(detail);
                        }
                    }
                }
                return Ok(None);
            }
            "stream.budget_mb" => {
                let mb = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?
                    .clamp(
                        crate::args::MIN_STREAM_BUDGET_MB,
                        crate::args::MAX_STREAM_BUDGET_MB,
                    );
                self.stream_budget_mb = mb;
                if let Some(gpu) = self.gpu_state.as_mut() {
                    gpu.rig.streamer.set_budget_mb(mb);
                }
                return Ok(None);
            }
            _ => {}
        }
        Ok(None)
    }

    fn stats(&self) -> ConsoleStats {
        let resolution = self
            .gpu_state
            .as_ref()
            .map_or((self.width, self.height), |g| {
                (g.surface_config.width, g.surface_config.height)
            });
        let scene_resolution = self
            .gpu_state
            .as_ref()
            .map_or(resolution, |g| g.rig.scene_size(resolution));
        let fps = self
            .hud
            .as_ref()
            .map(|h| h.fps.rate())
            .filter(|&r| r > 0.0)
            .unwrap_or_else(|| self.frame_timing.fps());
        let frame_ms = self.frame_timing.frame_ms();
        let speed_ratio = f32::from(self.game_speed.speed()) / 256.0;
        let game_speed = if self.sim_paused {
            format!("{speed_ratio:.2}x (paused)")
        } else {
            format!("{speed_ratio:.2}x")
        };
        ConsoleStats {
            game: "Myth II",
            map_id: self.mesh_tag.mesh_id.as_str().to_owned(),
            map_name: self.mesh_name.clone(),
            tick: self.sim.current_tick,
            game_speed,
            fps,
            frame_ms,
            resolution,
            scene_resolution,
            frame_budget_enabled: self.frame_budget.is_some(),
            frame_budget_detail: None,
        }
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        self.active_plugins
            .iter()
            .map(|p| PluginInfo {
                name: p.name.clone(),
                checksum: p.checksum.unwrap_or(0),
            })
            .collect()
    }

    fn sync_status(&self) -> SyncHealth {
        if let Some(oos) = self.sim.out_of_sync.first() {
            SyncHealth::OutOfSync { tick: oos.tick }
        } else {
            SyncHealth::Ok {
                tick: self.sim.current_tick,
            }
        }
    }

    fn preset_dump_data(&self) -> PresetDumpData {
        PresetDumpData {
            game: Game::Myth2,
            mesh_id: self.mesh_tag.mesh_id.as_str().to_owned(),
            lighting: Some(self.lighting),
            fog: self.fog.current_settings(),
            fog_enabled: self.fog.is_enabled(),
            water_enhanced: self.water.is_some()
                && self.gpu_state.as_ref().is_none_or(|g| g.rig.water_enabled),
            water: self.water,
        }
    }

    fn save_path(&self) -> Option<PathBuf> {
        self.settings_path.clone().or_else(crate::conf::in_use)
    }

    fn stream_stats(&self) -> ConsoleStreamStats {
        match self.gpu_state.as_ref() {
            Some(gpu) => ConsoleStreamStats {
                enabled: gpu.rig.streamer.is_enabled(),
                budget_mb: gpu.rig.streamer.budget_mb(),
                stats: gpu.rig.streamer.stats(),
            },
            None => ConsoleStreamStats {
                enabled: self.async_streaming,
                budget_mb: self.stream_budget_mb,
                stats: mandrake_render::upload_budget::StreamingStats::default(),
            },
        }
    }

    fn reload_plugins(&mut self) -> Result<String, String> {
        Err(
            "plugins.reload is disabled while a map is active to preserve determinism; exit to the main menu first."
                .to_owned(),
        )
    }

    fn plugin_registry_command(&mut self, args: &[String]) -> Result<String, String> {
        plugin_registry_file_command(self.save_path().as_deref(), args)
    }

    fn plugin_peer_uploads_command(&mut self, args: &[String]) -> Result<String, String> {
        let save_path = self.save_path();
        #[cfg(not(target_arch = "wasm32"))]
        let mut cfg = save_path
            .as_deref()
            .map(mandrake_conf::plugin_settings::read_plugins_settings_file)
            .unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        let mut cfg = mandrake_conf::plugin_settings::PluginsSettings::default();
        let (changed, msg) = crate::plugin_fetch::apply_plugins_peer_uploads_args(
            &mut cfg,
            save_path.as_deref(),
            args,
        )?;
        #[cfg(not(target_arch = "wasm32"))]
        if changed
            && let Some(net) = self.net.as_ref()
            && net.is_host()
        {
            net.endpoint.set_peer_plugin_config(
                mandrake_net::plugin_transfer::PeerPluginServerConfig {
                    allow_peer_uploads: cfg.allow_peer_uploads,
                    ..mandrake_net::plugin_transfer::PeerPluginServerConfig::default()
                },
            );
        }
        #[cfg(target_arch = "wasm32")]
        let _ = changed;
        Ok(msg)
    }
}

pub(crate) fn plugin_registry_file_command(
    save_path: Option<&std::path::Path>,
    args: &[String],
) -> Result<String, String> {
    #[cfg(not(target_arch = "wasm32"))]
    let mut cfg = save_path
        .map(mandrake_conf::plugin_settings::read_plugins_settings_file)
        .unwrap_or_default();
    #[cfg(target_arch = "wasm32")]
    let mut cfg = mandrake_conf::plugin_settings::PluginsSettings::default();
    match crate::plugin_fetch::apply_plugins_registry_args(&mut cfg, save_path, args, false)? {
        crate::plugin_fetch::RegistryCommandOutcome::Status(msg)
        | crate::plugin_fetch::RegistryCommandOutcome::Updated(msg) => Ok(msg),
        crate::plugin_fetch::RegistryCommandOutcome::RefreshRequested => unreachable!(),
    }
}
