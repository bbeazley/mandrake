use std::path::PathBuf;

use mandrake_tag::tfl::Game;
use winit::event::KeyEvent;

use crate::dev_console::host_common::{
    CommonConsoleContext, CommonCvarTargets, apply_hrtf_cvar, compute_snapped_ui_zoom,
    gameplay_console_key_action, parse_reverb_cvar, plugin_peer_uploads_file_command,
    plugin_registry_file_command,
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
        let r = &mut self.render_host.dev_console.registry;
        CommonCvarTargets {
            ui_zoom_pct: self.render_host.ui.zoom.unwrap_or(100),
            initial_fps_cap,
            frame_budget_enabled: self.args.frame_budget.is_some(),
            ao_config: self.render_host.ao_config,
            resolution_scale: self.args.resolution_scale,
            audio_link: self.audio_link.as_ref(),
            sound_3d: self.audio.sound_3d(),
            hrtf_fallback: self.args.hrtf_enabled(),
            reverb: self.audio.reverb_mode(),
            control_options: &self.input.controls.options,
            async_streaming: self.args.async_streaming_enabled(),
            stream_budget_mb: self.args.stream_budget_mb_value(),
        }
        .sync_initial(r);
        r.sync_initial(
            "render.lighting",
            CvarValue::Bool(self.args.lighting != Some(crate::args::Lighting::Off)),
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
    }

    pub(super) fn handle_dev_console_key(&mut self, event: &KeyEvent) -> bool {
        let text_active = self.chat_input.is_some();
        let action = gameplay_console_key_action(
            &mut self.render_host.dev_console,
            event,
            self.input.winit_modifiers,
            self.input.keys.modifiers(),
            &self.input.controls,
            text_active,
        );
        match action {
            DevConsoleAction::Ignored => false,
            DevConsoleAction::Opened => {
                self.input.keys = crate::controls::HeldKeys::default();
                self.input.wheel.clear();
                self.input.wheel_notches.clear();
                self.camera_rig.observer.stop();
                self.volume_adjust.reset();
                self.cancel_active_mouse_input();
                self.set_os_cursor_visible(true);
                true
            }
            DevConsoleAction::Closed => {
                if self.input.mouse.is_some() {
                    self.set_os_cursor_visible(false);
                }
                true
            }
            DevConsoleAction::Consumed => true,
            DevConsoleAction::Submit(line) => {
                let mut console = std::mem::take(&mut self.render_host.dev_console);
                console.execute(&line, self);
                self.render_host.dev_console = console;
                true
            }
        }
    }
}

fn m3_plugin_name_matches(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    fn stem(s: &str) -> &str {
        let p = std::path::Path::new(s);
        if p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("tag"))
        {
            p.file_stem().and_then(|st| st.to_str()).unwrap_or(s)
        } else {
            s
        }
    }
    stem(a).eq_ignore_ascii_case(stem(b))
}

fn is_m3_stock_or_patch_name(name: &str) -> bool {
    if m3_plugin_name_matches(name, mandrake_tag::m3::M3_PATCH_ARCHIVE) {
        return true;
    }
    mandrake_tag::m3::M3_BASE_ARCHIVES
        .iter()
        .any(|base| m3_plugin_name_matches(name, base))
}

impl DevConsoleHost for M3WindowApp {
    fn apply_cvar(&mut self, name: &str, value: &CvarValue) -> Result<Option<String>, String> {
        {
            let mut common = CommonConsoleContext {
                fps_cap_override: &mut self.render_host.fps_cap_override,
                resolution_scale: &mut self.args.resolution_scale,
                ao_config: &mut self.render_host.ao_config,
                audio_link: self.audio_link.as_ref(),
                control_options: &mut self.input.controls.options,
            };
            if let Some(res) = common.try_apply(name, value) {
                let note = res?;
                if name == "camera.modern_mouse" {
                    self.input.selection_machine.modern_mouse_controls =
                        self.input.controls.options.modern_mouse_controls;
                } else if matches!(
                    name,
                    "render.ao" | "render.ao_radius" | "render.ao_strength"
                ) && let Some(scene) = self.render_host.scene.as_mut()
                {
                    scene.set_ao_config(self.render_host.ao_config);
                }
                return Ok(note);
            }
        }
        match name {
            "display.ui_zoom" => {
                let (level, note) = compute_snapped_ui_zoom(value, self.render_host.size)?;
                self.render_host.ui_zoom_override = Some(level);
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
                if let Some(scene) = self.render_host.scene.as_mut() {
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
                self.render_host.pending_enhanced_fire = Some(fire.is_enhanced());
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
                if let Some(scene) = self.render_host.scene.as_mut() {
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
                if let Some(scene) = self.render_host.scene.as_mut() {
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
            | "lighting.sun_softness"
            | "fog.density"
            | "fog.height" => {
                return Ok(Some("Myth II / TFL setting (no-op in Myth III)".to_owned()));
            }
            _ => {}
        }
        Ok(None)
    }

    fn stats(&self) -> ConsoleStats {
        let scene_resolution = self.render_host.scene_scale.as_ref().map_or(
            self.render_host.size,
            mandrake_render::SceneScaleTarget::size,
        );
        let speed_ratio = f32::from(GAME_SPEEDS[self.speed_index]) / 256.0;
        let game_speed = if self.hud_sync.hud_state.paused {
            format!("{speed_ratio:.2}x (paused)")
        } else {
            format!("{speed_ratio:.2}x")
        };
        let fps = if self.fps.rate() > 0.0 {
            self.fps.rate()
        } else {
            self.render_host.frame_timing.fps()
        };
        ConsoleStats {
            game: "Myth III",
            map_id: self.map.mesh.mesh.mesh_id.as_str().to_owned(),
            map_name: self.map.mesh_name.clone(),
            tick: self.sim_tick,
            game_speed,
            fps,
            frame_ms: self.render_host.frame_timing.frame_ms(),
            resolution: self.render_host.size,
            scene_resolution,
            frame_budget_enabled: self.args.frame_budget.is_some(),
            frame_budget_detail: None,
        }
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        let session_plugins = self
            .net
            .as_ref()
            .map(|n| n.play.header.active_plugins.as_slice())
            .or_else(|| {
                self.map
                    .film
                    .as_ref()
                    .map(|f| f.header.active_plugins.as_slice())
            })
            .or_else(|| {
                self.sim
                    .as_ref()
                    .map(|s| s.data.film.header.active_plugins.as_slice())
            })
            .unwrap_or(&[]);

        let mut mounted: Vec<(PluginInfo, Option<String>)> = Vec::new();
        for layer in self.map.archive.layers() {
            if layer.format() != mandrake_tag::ArchiveFormat::Myth2Monolith {
                continue;
            }
            let header = layer.header();
            if header.r#type != mandrake_tag::tag_files::TYPE_PLUGIN {
                continue;
            }
            let file_name = layer
                .path()
                .and_then(|p| std::path::Path::new(p).file_name())
                .and_then(|n| n.to_str());
            if file_name.is_some_and(is_m3_stock_or_patch_name) {
                continue;
            }
            let hdr_name = header.name_as_str();
            let hdr_trimmed = hdr_name.trim();
            if !hdr_trimmed.is_empty() && is_m3_stock_or_patch_name(hdr_trimmed) {
                continue;
            }
            let name = if !hdr_trimmed.is_empty() {
                hdr_trimmed.to_owned()
            } else if let Some(fname) = file_name {
                fname.to_owned()
            } else {
                continue;
            };
            let raw_cs = u32::from_be_bytes(header.checksum);
            let mut checksum = if raw_cs == u32::MAX { 0 } else { raw_cs };
            if checksum == 0
                && let Some(sp) = session_plugins.iter().find(|sp| {
                    sp.checksum != 0
                        && sp.checksum != u32::MAX
                        && (m3_plugin_name_matches(&sp.name, &name)
                            || file_name.is_some_and(|fn_| m3_plugin_name_matches(&sp.name, fn_)))
                })
            {
                checksum = sp.checksum;
            }
            let already = mounted.iter().any(|(existing, existing_file)| {
                (checksum != 0 && existing.checksum == checksum)
                    || m3_plugin_name_matches(&existing.name, &name)
                    || match (existing_file.as_deref(), file_name) {
                        (Some(a), Some(b)) => m3_plugin_name_matches(a, b),
                        _ => false,
                    }
            });
            if !already {
                mounted.push((PluginInfo { name, checksum }, file_name.map(str::to_owned)));
            }
        }

        let mut installed_cache: Option<Vec<mandrake_tag::m3::M3PluginInfo>> = None;
        for sp in session_plugins {
            let sp_cs = if sp.checksum == u32::MAX {
                0
            } else {
                sp.checksum
            };
            let already = mounted.iter().any(|(existing, existing_file)| {
                (sp_cs != 0 && existing.checksum == sp_cs)
                    || m3_plugin_name_matches(&existing.name, &sp.name)
                    || existing_file
                        .as_deref()
                        .is_some_and(|fn_| m3_plugin_name_matches(fn_, &sp.name))
            });
            if already {
                continue;
            }
            let checksum = if sp_cs != 0 {
                sp_cs
            } else {
                let list = installed_cache.get_or_insert_with(|| {
                    let mut v = mandrake_tag::m3::m3_installed_plugins(&self.map.game_dir);
                    if let Some(bal) = mandrake_tag::m3::m3_ballistic_plugin(&self.map.game_dir) {
                        v.push(bal);
                    }
                    v
                });
                list.iter()
                    .find(|p| {
                        p.matches_name(&sp.name)
                            || m3_plugin_name_matches(p.header.name_as_str().trim(), &sp.name)
                    })
                    .map(|p| {
                        let c = u32::from_be_bytes(p.header.checksum);
                        if c == u32::MAX { 0 } else { c }
                    })
                    .unwrap_or(0)
            };
            mounted.push((
                PluginInfo {
                    name: sp.name.clone(),
                    checksum,
                },
                None,
            ));
        }

        mounted.into_iter().map(|(info, _)| info).collect()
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
        match self.render_host.scene.as_ref() {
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

impl super::shell::M3ShellApp {
    pub(super) fn sync_menu_console_initial(&mut self) {
        let initial_fps_cap = crate::startup::fps_cap_wanted(&self.args).0;
        let zoom = match self.args.ui_scale {
            Some(crate::ui_scale::UiScaleMode::Zoom(z)) => z,
            _ => 100,
        };
        let ao_config = self
            .saved_ao_config
            .unwrap_or_else(|| mandrake_render::GtaoConfig::with_quality(self.args.ao_quality()));
        let (sound_3d, reverb) = self
            .saved_sound_config
            .unwrap_or_else(|| (self.args.sound_3d_enabled(), self.args.reverb_mode()));
        let r = &mut self.menu_console.registry;
        CommonCvarTargets {
            ui_zoom_pct: zoom,
            initial_fps_cap,
            frame_budget_enabled: self.args.frame_budget.is_some(),
            ao_config,
            resolution_scale: self.args.resolution_scale,
            audio_link: self.audio.as_ref(),
            sound_3d,
            hrtf_fallback: self.args.hrtf_enabled(),
            reverb,
            control_options: &self.controls.options,
            async_streaming: self.args.async_streaming_enabled(),
            stream_budget_mb: self.args.stream_budget_mb_value(),
        }
        .sync_initial(r);
        r.sync_initial(
            "render.lighting",
            CvarValue::Bool(self.args.lighting != Some(crate::args::Lighting::Off)),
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
    }

    pub(super) fn handle_menu_dev_console_key(&mut self, event: &KeyEvent) -> bool {
        let mods = crate::controls::Modifiers {
            ctrl: self.winit_modifiers.control_key(),
            shift: self.winit_modifiers.shift_key(),
            alt: self.winit_modifiers.alt_key() || self.winit_modifiers.super_key(),
        };
        let action = gameplay_console_key_action(
            &mut self.menu_console,
            event,
            self.winit_modifiers,
            mods,
            &self.controls,
            self.menus.has_active_text_input(),
        );
        match action {
            DevConsoleAction::Ignored => false,
            DevConsoleAction::Opened => {
                self.menus.cancel_pointer_tracking();
                self.menu_wheel_notches.clear();
                self.set_os_cursor_visible(true);
                true
            }
            DevConsoleAction::Closed => {
                self.set_os_cursor_visible(false);
                true
            }
            DevConsoleAction::Consumed => true,
            DevConsoleAction::Submit(line) => {
                let mut console = std::mem::take(&mut self.menu_console);
                console.execute(&line, self);
                self.menu_console = console;
                true
            }
        }
    }

    pub(super) fn poll_menu_invite_joins(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(pending) = self.pending_invite_join.as_ref()
                && let Some(res) = pending.poll()
            {
                self.pending_invite_join = None;
                match res {
                    Ok(addr) => self.pending_invite_address = Some(addr),
                    Err(err) => self
                        .menu_console
                        .log(crate::dev_console::ConsoleSeverity::Error, err),
                }
            }
            if let Some(addr) = self.pending_invite_address.take() {
                let password = self
                    .args
                    .net_password
                    .as_deref()
                    .map(|p| mandrake_session::Text(p.as_bytes().to_vec()))
                    .unwrap_or_default();
                let step = self.menus.act(mandrake_session::Action::JoinByAddress {
                    address: mandrake_session::Text(addr.into_bytes()),
                    password,
                });
                self.apply_menu_step(step);
            }
        }
    }

    pub(super) fn draw_menu_console(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) {
        let font = self.menus.console_font();
        let locale = self.menus.console_locale();
        let overlay = self
            .menu_console_overlay
            .get_or_insert_with(|| mandrake_render::OverlayRenderer::new(device, format));
        overlay.begin_frame();
        self.menu_console_renderer.update(
            overlay,
            device,
            queue,
            size.0 as i32,
            size.1 as i32,
            0,
            &self.menu_console,
            crate::dev_console::ConsoleStatus::new("Myth III", "menu"),
            font,
            Some(locale),
        );
        let elapsed_ms = self.clock.elapsed().as_millis() as u64;
        let draws = self.menu_console_renderer.draws(
            &self.menu_console,
            crate::dev_console::DevConsole::cursor_blink_visible(elapsed_ms),
        );
        overlay.encode(device, queue, encoder, target, size, &draws);
    }
}

impl DevConsoleHost for super::shell::M3ShellApp {
    fn apply_cvar(&mut self, name: &str, value: &CvarValue) -> Result<Option<String>, String> {
        let mut ao_config = self
            .saved_ao_config
            .unwrap_or_else(|| mandrake_render::GtaoConfig::with_quality(self.args.ao_quality()));
        {
            let mut common = CommonConsoleContext {
                fps_cap_override: &mut self.pending_fps_cap_override,
                resolution_scale: &mut self.args.resolution_scale,
                ao_config: &mut ao_config,
                audio_link: self.audio.as_ref(),
                control_options: &mut self.controls.options,
            };
            if let Some(res) = common.try_apply(name, value) {
                let note = res?;
                self.saved_ao_config = Some(ao_config);
                return Ok(note);
            }
        }
        match name {
            "display.ui_zoom" => {
                let (level, note) = compute_snapped_ui_zoom(value, self.size)?;
                self.args.ui_scale = Some(crate::ui_scale::UiScaleMode::from_zoom(level));
                self.pending_ui_zoom_override = Some(level);
                return Ok(note);
            }
            "display.frame_budget" => {
                let _ = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                return Ok(None);
            }
            "render.lighting" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.args.lighting = Some(if on {
                    crate::args::Lighting::On
                } else {
                    crate::args::Lighting::Off
                });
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
                return Ok(None);
            }
            "audio.sound_3d" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                let (_, reverb) = self
                    .saved_sound_config
                    .unwrap_or_else(|| (self.args.sound_3d_enabled(), self.args.reverb_mode()));
                self.args.sound_3d = Some(if on {
                    crate::args::Sound3d::On
                } else {
                    crate::args::Sound3d::Off
                });
                self.saved_sound_config = Some((on, reverb));
                return Ok(None);
            }
            "audio.hrtf" => {
                let (sound_3d, _) = self
                    .saved_sound_config
                    .unwrap_or_else(|| (self.args.sound_3d_enabled(), self.args.reverb_mode()));
                return apply_hrtf_cvar(
                    value,
                    self.audio.as_ref(),
                    sound_3d,
                    Some(&mut self.args.hrtf),
                );
            }
            "audio.reverb" => {
                let mode =
                    parse_reverb_cvar(value.as_str().ok_or_else(|| "expected string".to_owned())?)?;
                let (sound_3d, _) = self
                    .saved_sound_config
                    .unwrap_or_else(|| (self.args.sound_3d_enabled(), self.args.reverb_mode()));
                self.args.reverb = Some(mode);
                self.saved_sound_config = Some((sound_3d, mode));
                return Ok(None);
            }
            "stream.enabled" => {
                let on = value.as_bool().ok_or_else(|| "expected bool".to_owned())?;
                self.args.async_streaming = Some(if on {
                    crate::args::AsyncStreaming::On
                } else {
                    crate::args::AsyncStreaming::Off
                });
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
            | "lighting.sun_softness"
            | "fog.density"
            | "fog.height" => {
                return Ok(Some("Myth II / TFL setting (no-op in Myth III)".to_owned()));
            }
            _ => {}
        }
        Ok(None)
    }

    fn stats(&self) -> ConsoleStats {
        ConsoleStats {
            game: "Myth III",
            map_id: "menu".to_owned(),
            map_name: "Main Menu".to_owned(),
            resolution: self.size,
            scene_resolution: self.size,
            frame_budget_enabled: self.args.frame_budget.is_some(),
            ..ConsoleStats::default()
        }
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        mandrake_session::m3::m3_installed_net_plugins(&self.game_dir)
            .into_iter()
            .map(|p| PluginInfo {
                name: mandrake_common::mac_roman::decode(mandrake_net::player_data::until_nul(
                    &p.name,
                )),
                checksum: p.checksum,
            })
            .collect()
    }

    fn sync_status(&self) -> SyncHealth {
        SyncHealth::NotApplicable
    }

    fn preset_dump_data(&self) -> PresetDumpData {
        PresetDumpData {
            game: Game::Myth3,
            mesh_id: "none".to_owned(),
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

    fn reload_plugins(&mut self) -> Result<String, String> {
        let count = self.menus.refresh_plugins(&self.args)?;
        Ok(format!(
            "reloaded plugins from plugins/ ({count} installed plugins)"
        ))
    }

    fn plugin_registry_command(&mut self, args: &[String]) -> Result<String, String> {
        plugin_registry_file_command(self.save_path().as_deref(), args)
    }

    fn plugin_peer_uploads_command(&mut self, args: &[String]) -> Result<String, String> {
        let (_, _, msg) = plugin_peer_uploads_file_command(self.save_path().as_deref(), args)?;
        Ok(msg)
    }

    fn invite_join(&mut self, target: &mandrake_conf::InviteTarget) -> Result<String, String> {
        #[cfg(target_arch = "wasm32")]
        {
            Ok(format!(
                "validated invite target ({}); open /join/<room> in the browser or pass --open-url on desktop",
                target.display_summary()
            ))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            match target {
                mandrake_conf::InviteTarget::DirectTcp { host, port } => {
                    let addr = mandrake_conf::format_host_port(host, *port);
                    self.pending_invite_address = Some(addr.clone());
                    Ok(format!("joining {addr}..."))
                }
                mandrake_conf::InviteTarget::Room { .. } => {
                    let summary = target.display_summary();
                    self.pending_invite_join = Some(crate::invite::PendingInviteJoin::start(
                        target.clone(),
                        self.args.allow_insecure_invite_http,
                    ));
                    Ok(format!("resolving {summary}..."))
                }
                mandrake_conf::InviteTarget::Spectate { host, port } => {
                    let addr = mandrake_conf::format_host_port(host, *port);
                    Err(format!(
                        "spectate target {addr} is not yet wired for live connection from the console"
                    ))
                }
            }
        }
    }
}
