use std::path::PathBuf;

use mandrake_tag::tfl::Game;
use winit::event::KeyEvent;

use crate::dev_console::host_common::{
    CommonConsoleContext, apply_hrtf_cvar, compute_snapped_ui_zoom, fps_cap_to_cvar,
    gameplay_console_key_action, parse_reverb_cvar, plugin_peer_uploads_file_command,
    plugin_registry_file_command, sync_ao_cvars, sync_audio_cvars, sync_camera_cvars,
    sync_stream_cvars,
};
use crate::dev_console::{
    ConsoleStats, ConsoleStreamStats, CvarValue, DevConsoleAction, DevConsoleHost, PluginInfo,
    PresetDumpData, SyncHealth,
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
        r.sync_initial("display.fps_cap", fps_cap_to_cvar(initial_fps_cap));
        r.sync_initial(
            "display.frame_budget",
            CvarValue::Bool(self.args.frame_budget.is_some()),
        );
        r.sync_initial(
            "render.lighting",
            CvarValue::Bool(self.args.lighting != Some(crate::args::Lighting::Off)),
        );
        r.sync_initial(
            "render.resolution_scale",
            CvarValue::Float(self.args.resolution_scale),
        );
        r.sync_initial(
            "render.fire",
            CvarValue::enum_val(
                if self.args.fire_enhanced_enabled() {
                    "enhanced"
                } else {
                    "off"
                },
                crate::dev_console::cvar::FIRE_CHOICES,
            ),
        );
        sync_ao_cvars(r, self.ao_config);
        sync_audio_cvars(
            r,
            self.audio_link.as_ref(),
            self.audio.sound_3d(),
            self.args.hrtf_enabled(),
            self.audio.reverb_mode(),
        );
        sync_camera_cvars(r, &self.controls.options);
        sync_stream_cvars(
            r,
            self.args.async_streaming_enabled(),
            self.args.stream_budget_mb_value(),
        );
    }

    pub(super) fn handle_dev_console_key(&mut self, event: &KeyEvent) -> bool {
        let text_active = self.chat_input.is_some();
        let action = gameplay_console_key_action(
            &mut self.dev_console,
            event,
            self.winit_modifiers,
            self.keys.modifiers(),
            &self.controls,
            text_active,
        );
        match action {
            DevConsoleAction::Ignored => false,
            DevConsoleAction::Opened => {
                self.keys = crate::controls::HeldKeys::default();
                self.wheel.clear();
                self.wheel_notches.clear();
                self.observer.stop();
                self.volume_adjust.reset();
                self.cancel_active_mouse_input();
                self.set_os_cursor_visible(true);
                true
            }
            DevConsoleAction::Closed => {
                if self.mouse.is_some() {
                    self.set_os_cursor_visible(false);
                }
                true
            }
            DevConsoleAction::Consumed => true,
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
        {
            let mut common = CommonConsoleContext {
                fps_cap_override: &mut self.fps_cap_override,
                resolution_scale: &mut self.args.resolution_scale,
                ao_config: &mut self.ao_config,
                audio_link: self.audio_link.as_ref(),
                control_options: &mut self.controls.options,
            };
            if let Some(res) = common.try_apply(name, value) {
                let note = res?;
                if matches!(
                    name,
                    "render.ao" | "render.ao_radius" | "render.ao_strength"
                ) && let Some(scene) = self.scene.as_mut()
                {
                    scene.set_ao_config(self.ao_config);
                }
                return Ok(note);
            }
        }
        match name {
            "display.ui_zoom" => {
                let (level, note) = compute_snapped_ui_zoom(value, self.size)?;
                self.ui_zoom_override = Some(level);
                return Ok(note);
            }
            "display.frame_budget" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.fps.set_shown(on);
                return Ok(None);
            }
            "render.lighting" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.args.lighting = Some(if on {
                    crate::args::Lighting::On
                } else {
                    crate::args::Lighting::Off
                });
                if let Some(scene) = self.scene.as_mut() {
                    scene.set_point_light_shadows_enabled(on);
                }
                return Ok(None);
            }
            "render.fire" => {
                let mode = value.as_str().ok_or_else(|| "expected string".to_owned())?;
                let fire = match mode {
                    "enhanced" => crate::args::Fire::Enhanced,
                    "off" => crate::args::Fire::Off,
                    _ => return Err(format!("invalid fire mode '{mode}'")),
                };
                self.args.fire = Some(fire);
                self.pending_enhanced_fire = Some(fire.is_enhanced());
                return Ok(None);
            }
            "audio.sound_3d" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                let reverb = self.audio.reverb_mode();
                self.audio.apply_sound_config(on, reverb);
                return Ok(None);
            }
            "audio.hrtf" => {
                let sound_3d = self.audio.sound_3d();
                return apply_hrtf_cvar(
                    value,
                    self.audio_link.as_ref(),
                    sound_3d,
                    Some(&mut self.args.hrtf),
                );
            }
            "audio.reverb" => {
                let mode =
                    parse_reverb_cvar(value.as_str().ok_or_else(|| "expected string".to_owned())?)?;
                let sound_3d = self.audio.sound_3d();
                self.audio.apply_sound_config(sound_3d, mode);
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
        plugin_registry_file_command(self.save_path().as_deref(), args)
    }

    fn plugin_peer_uploads_command(&mut self, args: &[String]) -> Result<String, String> {
        let (_, _, msg) = plugin_peer_uploads_file_command(self.save_path().as_deref(), args)?;
        Ok(msg)
    }
}
