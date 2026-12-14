use std::path::PathBuf;

use mandrake_tag::tfl::Game;
use winit::event::KeyEvent;

use crate::app::dev_console_host::{
    apply_ao_cvar, fps_cap_to_int, int_to_fps_cap, parse_mouse_wheel_cvar, parse_reverb_cvar,
    reverb_to_cvar, sync_ao_cvars, sync_stream_cvars,
};
use crate::controls::Modifiers;
use crate::dev_console::{
    ConsoleStats, ConsoleStreamStats, CvarValue, DevConsoleAction, DevConsoleHost,
    DevConsoleKeyEvent, PluginInfo, PresetDumpData, SyncHealth,
};

use crate::game_speed::GAME_SPEEDS;

use super::game_scene::M3WindowApp;

impl M3WindowApp {
    pub(super) fn sync_dev_console_initial(&mut self) {
        let initial_fps_cap = crate::startup::fps_cap_wanted(&self.args).0;
        let r = &mut self.dev_console.registry;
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
            CvarValue::Bool(self.args.frame_budget.is_some()),
        );
        r.sync_initial(
            "render.resolution_scale",
            CvarValue::Float(self.args.resolution_scale),
        );
        r.sync_initial(
            "render.fire",
            CvarValue::enum_val(
                if self.args.fire == Some(crate::args::Fire::Enhanced) {
                    "enhanced"
                } else {
                    "off"
                },
                crate::dev_console::cvar::FIRE_CHOICES,
            ),
        );
        sync_ao_cvars(r, self.ao_config);
        let volume = self
            .audio_link
            .as_ref()
            .map_or(1.0, crate::audio_out::AudioLink::master_volume)
            .clamp(0.0, 1.0);
        r.sync_initial("audio.volume", CvarValue::Float(volume));
        r.sync_initial("audio.sound_3d", CvarValue::Bool(self.audio.sound_3d()));
        let hrtf = self
            .audio_link
            .as_ref()
            .map_or_else(|| self.args.hrtf_enabled(), |a| a.audio.hrtf());
        r.sync_initial("audio.hrtf", CvarValue::Bool(hrtf));
        r.sync_initial(
            "audio.reverb",
            CvarValue::enum_val(
                reverb_to_cvar(self.audio.reverb_mode()),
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
        sync_stream_cvars(
            r,
            self.args.async_streaming_enabled(),
            self.args.stream_budget_mb_value(),
        );
    }

    pub(super) fn handle_dev_console_key(&mut self, event: &KeyEvent) -> bool {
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
                self.observer.stop();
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
}

impl DevConsoleHost for M3WindowApp {
    fn apply_cvar(&mut self, name: &str, value: &CvarValue) -> Result<Option<String>, String> {
        match name {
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
                self.fps.set_shown(on);
                return Ok(None);
            }
            "render.resolution_scale" => {
                let scale = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?
                    .clamp(0.25, 2.0);
                self.args.resolution_scale = scale;
                return Ok(None);
            }
            "render.fire" => {
                let mode = value.as_str().ok_or_else(|| "expected string".to_owned())?;
                self.args.fire = Some(match mode {
                    "enhanced" => crate::args::Fire::Enhanced,
                    "off" => crate::args::Fire::Off,
                    _ => return Err(format!("invalid fire mode '{mode}'")),
                });
                return Ok(Some("takes effect on next map load".to_owned()));
            }
            "render.ao" | "render.ao_radius" | "render.ao_strength" => {
                if let Some(res) = apply_ao_cvar(&mut self.ao_config, name, value) {
                    res?;
                    if let Some(scene) = self.scene.as_mut() {
                        scene.set_ao_config(self.ao_config);
                    }
                    return Ok(None);
                }
            }
            "audio.volume" => {
                let vol = value
                    .as_float()
                    .ok_or_else(|| "expected number".to_owned())?;
                if let Some(audio) = self.audio_link.as_ref() {
                    audio.set_master_volume(vol);
                    return Ok(None);
                }
                return Ok(Some("audio device unavailable".to_owned()));
            }
            "audio.sound_3d" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                let reverb = self.audio.reverb_mode();
                self.audio.apply_sound_config(on, reverb);
                return Ok(None);
            }
            "audio.hrtf" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.args.hrtf = Some(if on {
                    crate::args::HrtfMode::On
                } else {
                    crate::args::HrtfMode::Off
                });
                if let Some(audio) = self.audio_link.as_ref() {
                    audio.audio.set_hrtf(on);
                    if on && !self.audio.sound_3d() {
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
                let sound_3d = self.audio.sound_3d();
                self.audio.apply_sound_config(sound_3d, mode);
                return Ok(None);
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
                self.args.async_streaming = Some(if on {
                    crate::args::AsyncStreaming::On
                } else {
                    crate::args::AsyncStreaming::Off
                });
                if let Some(scene) = self.scene.as_mut() {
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
                self.args.stream_budget_mb = Some(mb);
                if let Some(scene) = self.scene.as_mut() {
                    scene.streamer.set_budget_mb(mb);
                }
                return Ok(None);
            }
            "display.night_brightness"
            | "render.sampling"
            | "render.sprites"
            | "render.lighting"
            | "render.sun_shadows"
            | "render.fog"
            | "render.water"
            | "lighting.sun_azimuth"
            | "lighting.sun_elevation"
            | "lighting.sun_intensity"
            | "lighting.sun_shadow_strength"
            | "fog.density"
            | "fog.height" => {
                return Ok(Some("Myth II / TFL setting (no-op in Myth III)".to_owned()));
            }
            _ => {}
        }
        Ok(None)
    }

    fn stats(&self) -> ConsoleStats {
        let scene_resolution = self
            .scene_scale
            .as_ref()
            .map_or(self.size, mandrake_render::SceneScaleTarget::size);
        let speed_ratio = f32::from(GAME_SPEEDS[self.speed_index]) / 256.0;
        let game_speed = if self.hud_state.paused {
            format!("{speed_ratio:.2}x (paused)")
        } else {
            format!("{speed_ratio:.2}x")
        };
        let fps = if self.fps.rate() > 0.0 {
            self.fps.rate()
        } else {
            self.frame_timing.fps()
        };
        ConsoleStats {
            game: "Myth III",
            map_id: self.map.mesh.mesh.mesh_id.as_str().to_owned(),
            map_name: self.map.mesh_name.clone(),
            tick: self.sim_tick,
            game_speed,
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
        if let Some(oos) = self
            .net
            .as_ref()
            .and_then(|n| n.play.net.out_of_sync.first())
        {
            SyncHealth::OutOfSync { tick: oos.tick }
        } else if self.sim.is_some() {
            SyncHealth::Ok {
                tick: self.sim_tick,
            }
        } else {
            SyncHealth::NotApplicable
        }
    }

    fn preset_dump_data(&self) -> PresetDumpData {
        PresetDumpData {
            game: Game::Myth3,
            mesh_id: self.map.mesh.mesh.mesh_id.as_str().to_owned(),
            lighting: None,
            fog: None,
            fog_enabled: false,
            water_enhanced: false,
            water: None,
        }
    }

    fn save_path(&self) -> Option<PathBuf> {
        self.args.conf.clone().or_else(crate::conf::in_use)
    }

    fn stream_stats(&self) -> ConsoleStreamStats {
        match self.scene.as_ref() {
            Some(scene) => ConsoleStreamStats {
                enabled: scene.streamer.is_enabled(),
                budget_mb: scene.streamer.budget_mb(),
                stats: scene.streamer.stats(),
            },
            None => ConsoleStreamStats {
                enabled: self.args.async_streaming_enabled(),
                budget_mb: self.args.stream_budget_mb_value(),
                stats: mandrake_render::upload_budget::StreamingStats::default(),
            },
        }
    }

    fn reload_plugins(&mut self) -> Result<String, String> {
        Err(
            "plugins.reload cannot remount plugins while a map is active; exit to the main menu first."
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
