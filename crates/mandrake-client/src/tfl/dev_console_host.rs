use std::path::PathBuf;

use mandrake_tag::tfl::Game;
use winit::event::KeyEvent;

use crate::app::dev_console_host::{
    apply_ao_cvar, fps_cap_to_int, int_to_fps_cap, parse_mouse_wheel_cvar, parse_sampling_cvar,
    parse_sprite_filter_cvar, sampling_to_cvar, sprite_filter_to_cvar, sync_ao_cvars,
    sync_stream_cvars,
};
use crate::args::Water;
use crate::controls::Modifiers;
use crate::dev_console::{
    ConsoleStats, ConsoleStreamStats, CvarValue, DevConsoleAction, DevConsoleHost,
    DevConsoleKeyEvent, PluginInfo, PresetDumpData, SyncHealth,
};
use crate::lighting::{
    DEFAULT_SUN_AZIMUTH, DEFAULT_SUN_COLOR, DEFAULT_SUN_ELEVATION, DirectionalSun,
};

use super::game_scene::GameView;
use super::shell::TflApp;

impl TflApp {
    pub(super) fn sync_dev_console_initial(&mut self) {
        let initial_fps_cap = crate::startup::fps_cap_wanted(&self.args).0;
        let ao_config = self
            .tfl_look()
            .map_or(self.view.ao_config, |l| l.view.ao_config);
        let r = &mut self.dev_console.registry;
        let night = self
            .game
            .as_ref()
            .and_then(GameView::current_night_brightness)
            .or(self.args.night_brightness)
            .unwrap_or(crate::lighting::NIGHT_BRIGHTNESS_DEFAULT);
        r.sync_initial("display.night_brightness", CvarValue::Int(i32::from(night)));
        let zoom = self.ui.and_then(|u| u.zoom).unwrap_or(100);
        r.sync_initial("display.ui_zoom", CvarValue::Int(i32::from(zoom)));
        r.sync_initial(
            "display.fps_cap",
            CvarValue::Int(fps_cap_to_int(initial_fps_cap)),
        );
        r.sync_initial(
            "display.frame_budget",
            CvarValue::Bool(self.args.frame_budget.is_some()),
        );
        r.sync_initial(
            "render.sampling",
            CvarValue::enum_val(
                sampling_to_cvar(self.view.sampling),
                crate::dev_console::cvar::SAMPLING_CHOICES,
            ),
        );
        r.sync_initial(
            "render.sprites",
            CvarValue::enum_val(
                sprite_filter_to_cvar(self.view.sprite_filter),
                crate::dev_console::cvar::SPRITE_FILTER_CHOICES,
            ),
        );
        r.sync_initial(
            "render.lighting",
            CvarValue::Bool(self.view.extras.lighting),
        );
        r.sync_initial("render.fog", CvarValue::Bool(self.view.extras.fog));
        let water_mode = match self.view.water {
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
            CvarValue::enum_val("off", crate::dev_console::cvar::FIRE_CHOICES),
        );
        sync_ao_cvars(r, ao_config);
        r.sync_initial(
            "render.resolution_scale",
            CvarValue::Float(self.view.resolution_scale),
        );
        let volume = self
            .audio
            .as_ref()
            .map_or(1.0, crate::audio_out::AudioLink::master_volume)
            .clamp(0.0, 1.0);
        r.sync_initial("audio.volume", CvarValue::Float(volume));
        r.sync_initial(
            "audio.sound_3d",
            CvarValue::Bool(self.args.sound_3d_enabled()),
        );
        let hrtf = self
            .audio
            .as_ref()
            .map_or_else(|| self.args.hrtf_enabled(), |a| a.audio.hrtf());
        r.sync_initial("audio.hrtf", CvarValue::Bool(hrtf));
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
        sync_stream_cvars(r, self.view.async_streaming, self.view.stream_budget_mb);
    }

    pub(super) fn handle_dev_console_key(&mut self, event: &KeyEvent) -> bool {
        if self.game.as_ref().is_some_and(GameView::modal) {
            return false;
        }
        let mods = Modifiers {
            ctrl: self.winit_modifiers.control_key() || self.keys.modifiers().ctrl,
            shift: self.winit_modifiers.shift_key() || self.keys.modifiers().shift,
            alt: self.winit_modifiers.alt_key()
                || self.winit_modifiers.super_key()
                || self.keys.modifiers().alt,
        };
        let ev = DevConsoleKeyEvent::from_winit(event, mods);
        let action = self.dev_console.handle_key(ev);
        match action {
            DevConsoleAction::Ignored => false,
            DevConsoleAction::Opened => {
                self.keys = crate::controls::HeldKeys::default();
                self.wheel.clear();
                self.wheel_notches.clear();
                if let Some(game) = self.game.as_mut() {
                    game.observer.stop();
                }
                true
            }
            DevConsoleAction::Closed | DevConsoleAction::Consumed => true,
            DevConsoleAction::Submit(line) => {
                let mut console = std::mem::take(&mut self.dev_console);
                console.execute(&line, self);
                self.dev_console = console;
                true
            }
        }
    }

    fn tfl_look_mut(&mut self) -> Option<&mut super::scene::TflLook> {
        let game = self.game.as_mut()?;
        if let Some(scene) = game.scene.as_mut() {
            Some(scene.look_mut())
        } else {
            game.look.as_mut()
        }
    }

    fn tfl_look(&self) -> Option<&super::scene::TflLook> {
        let game = self.game.as_ref()?;
        if let Some(scene) = game.scene.as_ref() {
            Some(scene.look())
        } else {
            game.look.as_ref()
        }
    }

    fn ensure_tfl_sun_mut(&mut self) -> Option<&mut DirectionalSun> {
        let saved = self.saved_sun;
        let look = self.tfl_look_mut()?;
        let lighting = look.lighting.get_or_insert_with(Default::default);
        if lighting.sun.is_none() {
            lighting.sun = Some(saved.unwrap_or(DirectionalSun {
                elevation: DEFAULT_SUN_ELEVATION,
                azimuth: DEFAULT_SUN_AZIMUTH,
                color: DEFAULT_SUN_COLOR,
                intensity: 0.6,
                shadow_strength: 0.5,
            }));
        }
        lighting.sun.as_mut()
    }
}

impl DevConsoleHost for TflApp {
    fn apply_cvar(&mut self, name: &str, value: &CvarValue) -> Result<Option<String>, String> {
        match name {
            "display.night_brightness" => {
                let pct = value
                    .as_int()
                    .ok_or_else(|| "expected integer".to_owned())? as i16;
                let clamped = mandrake_conf::clamp_night_brightness(pct);
                self.args.night_brightness = Some(clamped);
                if let Some(game) = self.game.as_mut() {
                    game.apply_night_brightness(clamped);
                }
                return Ok(None);
            }
            "display.ui_zoom" => {
                let wanted = value
                    .as_int()
                    .ok_or_else(|| "expected integer".to_owned())?
                    as u16;
                let level = crate::ui_scale::effective_zoom(
                    wanted,
                    self.size,
                    crate::ui_scale::ZOOM_REFERENCE,
                );
                self.ui_zoom_override = Some(level);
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
                if let Some(hud) = self.game.as_mut().and_then(|g| g.hud.as_mut()) {
                    hud.fps.set_shown(on);
                }
                return Ok(None);
            }
            "render.sampling" => {
                let s = parse_sampling_cvar(
                    value.as_str().ok_or_else(|| "expected string".to_owned())?,
                )?;
                self.view.sampling = s;
                if let Some(look) = self.tfl_look_mut() {
                    look.view.sampling = s;
                }
                return Ok(None);
            }
            "render.sprites" => {
                let f = parse_sprite_filter_cvar(
                    value.as_str().ok_or_else(|| "expected string".to_owned())?,
                )?;
                self.view.sprite_filter = Some(f);
                if let Some(look) = self.tfl_look_mut() {
                    look.view.sprite_filter = Some(f);
                }
                return Ok(None);
            }
            "render.lighting" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.view.extras.lighting = on;
                if let Some(look) = self.tfl_look_mut() {
                    look.view.extras.lighting = on;
                    look.point_shadows = on;
                    if let Some(lighting) = look.lighting.as_mut() {
                        lighting.point_shadows = on;
                        if on {
                            if lighting.base_ambient_tint != [1.0, 1.0, 1.0] {
                                lighting.enabled = true;
                                lighting.set_night_brightness(lighting.night_brightness);
                            }
                        } else {
                            lighting.enabled = false;
                            lighting.ambient_tint = [1.0, 1.0, 1.0];
                        }
                    }
                }
                return Ok(None);
            }
            "render.sun_shadows" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                if on {
                    if let Some(sun) = self.ensure_tfl_sun_mut()
                        && sun.intensity <= 0.0
                        && sun.shadow_strength <= 0.0
                    {
                        sun.intensity = 0.6;
                        sun.shadow_strength = 0.5;
                    }
                } else if let Some(sun) = self
                    .tfl_look_mut()
                    .and_then(|l| l.lighting.as_mut())
                    .and_then(|l| l.sun.take())
                {
                    self.saved_sun = Some(sun);
                }
                return Ok(None);
            }
            "render.fog" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.view.extras.fog = on;
                if let Some(look) = self.tfl_look_mut() {
                    look.view.extras.fog = on;
                    if let Some(fog) = look.fog.as_mut() {
                        fog.set_enabled(on);
                    }
                }
                return Ok(None);
            }
            "render.water" => {
                let mode = value.as_str().ok_or_else(|| "expected string".to_owned())?;
                self.view.water = match mode {
                    "enhanced" => Some(Water::Enhanced),
                    "off" => Some(Water::Off),
                    "auto" => None,
                    _ => return Err(format!("invalid water mode '{mode}'")),
                };
                return Ok(Some("takes effect on next map load".to_owned()));
            }
            "render.fire" => {
                return Ok(Some("enhanced fire is not supported in TFL".to_owned()));
            }
            "render.ao" | "render.ao_radius" | "render.ao_strength" => {
                if let Some(res) = apply_ao_cvar(&mut self.view.ao_config, name, value) {
                    res?;
                    let ao_config = self.view.ao_config;
                    if let Some(look) = self.tfl_look_mut() {
                        look.view.ao_config = ao_config;
                    }
                    return Ok(None);
                }
            }
            "render.resolution_scale" => {
                let scale = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?
                    .clamp(0.25, 2.0);
                self.view.resolution_scale = scale;
                if let Some(look) = self.tfl_look_mut() {
                    look.view.resolution_scale = scale;
                }
                return Ok(None);
            }
            "lighting.sun_azimuth" => {
                let az = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(sun) = self.ensure_tfl_sun_mut() {
                    sun.azimuth = az;
                }
                return Ok(None);
            }
            "lighting.sun_elevation" => {
                let el = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(sun) = self.ensure_tfl_sun_mut() {
                    sun.elevation = el;
                }
                return Ok(None);
            }
            "lighting.sun_intensity" => {
                let v = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(sun) = self.ensure_tfl_sun_mut() {
                    sun.intensity = v;
                }
                return Ok(None);
            }
            "lighting.sun_shadow_strength" => {
                let v = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(sun) = self.ensure_tfl_sun_mut() {
                    sun.shadow_strength = v;
                }
                return Ok(None);
            }
            "fog.density" => {
                let density = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(fog) = self.tfl_look_mut().and_then(|l| l.fog.as_mut()) {
                    fog.set_density(density);
                }
                return Ok(None);
            }
            "fog.height" => {
                let height = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(fog) = self.tfl_look_mut().and_then(|l| l.fog.as_mut()) {
                    fog.set_height_base(height);
                }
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
            "audio.sound_3d" | "audio.reverb" => {
                return Ok(Some("takes effect on next map load".to_owned()));
            }
            "audio.hrtf" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.args.hrtf = Some(if on {
                    crate::args::HrtfMode::On
                } else {
                    crate::args::HrtfMode::Off
                });
                if let Some(audio) = self.audio.as_ref() {
                    audio.audio.set_hrtf(on);
                    if on && !self.args.sound_3d_enabled() {
                        return Ok(Some(
                            "HRTF enabled, but audio.sound_3d is false — enable audio.sound_3d to hear binaural 3D audio"
                                .to_owned(),
                        ));
                    }
                    return Ok(None);
                }
                return Ok(Some("audio device unavailable".to_owned()));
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
                self.view.async_streaming = on;
                if let Some(scene) = self.game.as_mut().and_then(|g| g.scene.as_mut()) {
                    scene.streamer.set_enabled(on);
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
                self.view.stream_budget_mb = mb;
                if let Some(scene) = self.game.as_mut().and_then(|g| g.scene.as_mut()) {
                    scene.streamer.set_budget_mb(mb);
                }
                return Ok(None);
            }
            _ => {}
        }
        Ok(None)
    }

    fn stats(&self) -> ConsoleStats {
        let (map_id, map_name, tick, speed_str, hud_fps) = match self.game.as_ref() {
            Some(g) => {
                let t = match g.live.as_ref() {
                    Some(live) => live.game.tick(),
                    None => g
                        .replay
                        .as_ref()
                        .map_or(0, crate::tfl_game::TflReplay::tick),
                };
                let ratio = f32::from(g.speed.speed()) / 256.0;
                let s = if g.paused {
                    format!("{ratio:.2}x (paused)")
                } else {
                    format!("{ratio:.2}x")
                };
                let fps = g.hud.as_ref().map_or(0.0, |h| h.fps.rate());
                (
                    g.map.mesh.mesh_id.as_str().to_owned(),
                    g.map.mesh_name.clone(),
                    t,
                    s,
                    fps,
                )
            }
            None => (
                "menu".to_owned(),
                "Menus".to_owned(),
                0,
                "1.00x".to_owned(),
                0.0,
            ),
        };
        let scene_resolution = self
            .scene_scale
            .as_ref()
            .map_or(self.size, mandrake_render::SceneScaleTarget::size);
        let fps = if hud_fps > 0.0 {
            hud_fps
        } else {
            self.frame_timing.fps()
        };
        ConsoleStats {
            game: "TFL",
            map_id,
            map_name,
            tick,
            game_speed: speed_str,
            fps,
            frame_ms: self.frame_timing.frame_ms(),
            resolution: self.size,
            scene_resolution,
            frame_budget_enabled: self.args.frame_budget.is_some(),
            frame_budget_detail: None,
        }
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        self.args
            .plugin
            .iter()
            .map(|name| PluginInfo {
                name: name.clone(),
                checksum: 0,
            })
            .collect()
    }

    fn sync_status(&self) -> SyncHealth {
        let Some(sim) = self
            .game
            .as_ref()
            .and_then(|g| g.replay.as_ref())
            .and_then(crate::tfl_game::TflReplay::sim)
        else {
            return SyncHealth::NotApplicable;
        };
        SyncHealth::Ok { tick: sim.tick }
    }

    fn preset_dump_data(&self) -> PresetDumpData {
        let mesh_id = self.game.as_ref().map_or_else(
            || "none".to_owned(),
            |g| g.map.mesh.mesh_id.as_str().to_owned(),
        );
        let look = self.tfl_look();
        PresetDumpData {
            game: Game::Tfl,
            mesh_id,
            lighting: look.and_then(|l| l.lighting),
            fog: look
                .and_then(|l| l.fog.as_ref())
                .and_then(crate::fog::MapFog::current_settings),
            fog_enabled: look
                .and_then(|l| l.fog.as_ref())
                .is_some_and(|f| f.is_enabled()),
            water_enhanced: look.is_some_and(|l| l.water.is_some()),
            water: look.and_then(|l| l.water),
        }
    }

    fn save_path(&self) -> Option<PathBuf> {
        self.game
            .as_ref()
            .and_then(|g| g.settings_path.clone())
            .or_else(crate::conf::in_use)
    }

    fn stream_stats(&self) -> ConsoleStreamStats {
        if let Some(scene) = self.game.as_ref().and_then(|g| g.scene.as_ref()) {
            ConsoleStreamStats {
                enabled: scene.streamer.is_enabled(),
                budget_mb: scene.streamer.budget_mb(),
                stats: scene.streamer.stats(),
            }
        } else {
            ConsoleStreamStats {
                enabled: self.view.async_streaming,
                budget_mb: self.view.stream_budget_mb,
                stats: mandrake_render::upload_budget::StreamingStats::default(),
            }
        }
    }

    fn reload_plugins(&mut self) -> Result<String, String> {
        Err(
            "plugins.reload is disabled while a map is active to preserve determinism; exit to the main menu first."
                .to_owned(),
        )
    }

    fn plugin_registry_command(&mut self, args: &[String]) -> Result<String, String> {
        crate::app::dev_console_host::plugin_registry_file_command(
            self.save_path().as_deref(),
            args,
        )
    }
}
