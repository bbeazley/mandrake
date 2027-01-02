use crate::ui_scale;
use std::path::PathBuf;

use super::types::*;

pub(crate) fn default_archive() -> PathBuf {
    mandrake_common::data_dirs::myth2_dir().join("tags/small install")
}

pub(crate) fn fog_mode(fog: Option<Fog>, sampling: ui_scale::Sampling) -> Fog {
    fog.unwrap_or(if sampling == ui_scale::Sampling::Linear {
        Fog::Engine
    } else {
        Fog::On
    })
}

#[cfg(test)]
pub(crate) fn water_enhanced_on(a: &Args, mesh: &str) -> bool {
    water_on(a.water, &a.water_maps, mesh)
}

#[cfg(test)]
pub(crate) fn water_on(water: Option<Water>, maps: &[String], mesh: &str) -> bool {
    water_on_with_preset(water, maps, mesh, false)
}

pub(crate) fn water_on_with_preset(
    water: Option<Water>,
    maps: &[String],
    mesh: &str,
    preset_has_map: bool,
) -> bool {
    matches!(water, Some(Water::Enhanced | Water::Low))
        && (maps.is_empty() || preset_has_map || maps.iter().any(|m| m == mesh))
}

pub(crate) fn reflection_soft_edge_enabled(
    edge: Option<ReflectionSoftEdge>,
    sampling: ui_scale::Sampling,
) -> bool {
    match edge {
        Some(edge) => edge == ReflectionSoftEdge::On,
        None => sampling != ui_scale::Sampling::Linear,
    }
}

pub(crate) fn detail_textures_enabled(flag: Option<DetailTextures>, saved: Option<bool>) -> bool {
    match flag {
        Some(flag) => flag == DetailTextures::On,
        None => saved.unwrap_or(false),
    }
}

pub(crate) fn hd_sprites_enabled(flag: Option<HdSprites>, saved: Option<bool>) -> bool {
    match flag {
        Some(flag) => flag == HdSprites::On,
        None => saved.unwrap_or(false),
    }
}

pub(crate) fn vsync_wanted(flag: Option<Vsync>, saved: Option<bool>) -> (bool, &'static str) {
    match (flag, saved) {
        (Some(flag), _) => (flag == Vsync::On, "--vsync"),
        (None, Some(on)) => (on, "the settings file"),
        (None, None) => (false, "the default"),
    }
}

pub(crate) fn ten_bit_wanted(flag: Option<TenBit>, saved: Option<bool>) -> (bool, &'static str) {
    match (flag, saved) {
        (Some(flag), _) => (flag == TenBit::On, "--ten-bit"),
        (None, Some(on)) => (on, "the settings file"),
        (None, None) => (true, "the default"),
    }
}

pub(crate) fn hdr_wanted(flag: Option<HdrMode>, saved: Option<HdrMode>) -> (HdrMode, &'static str) {
    match (flag, saved) {
        (Some(flag), _) => (flag, "--hdr"),
        (None, Some(mode)) => (mode, "the settings file"),
        (None, None) => (HdrMode::Auto, "the default"),
    }
}

pub(crate) fn session_error(a: &Args) -> Option<&'static str> {
    (a.session && a.film_report.is_some() && a.replay.is_none())
        .then_some("--session: --film-report needs --replay, a film")
}

pub(crate) fn records_direct_game(a: &Args) -> bool {
    (a.mesh.is_some()
        || a.m3_map.is_some()
        || a.play.is_some()
        || a.net_join.is_some()
        || a.net_host.is_some())
        && a.replay.is_none()
        && !a.headless
        && a.screenshot.is_none()
        && a.capture_video.is_none()
        && a.export_menu_music.is_none()
        && a.film_report.is_none()
        && a.frame_budget.is_none()
        && a.fps_report.is_none()
}

impl Args {
    pub(crate) fn include_local(&self) -> bool {
        !self.no_local
    }

    pub(crate) fn tfl_sprite_cache_cli_requested(&self) -> bool {
        self.tfl_sprite_cache_status
            || self.build_tfl_sprite_cache
            || self.rebuild_tfl_sprite_cache
            || self.clear_tfl_sprite_cache
    }

    pub(crate) fn check_preset_requested(&self) -> bool {
        self.check_preset.is_some()
    }

    pub(crate) fn check_preset_paths(&self) -> Vec<PathBuf> {
        let mut paths = self.check_preset.clone().unwrap_or_default();
        paths.extend(self.check_preset_files.iter().cloned());
        paths
    }

    pub(crate) fn is_headless(&self) -> bool {
        self.headless
            || self.screenshot.is_some()
            || self.capture_video.is_some()
            || self.export_menu_music.is_some()
            || self.import_m3_mp_assets.is_some()
            || self.tfl_sprite_cache_cli_requested()
            || self.check_preset_requested()
            || self.write_default_conf.is_some()
    }

    pub(crate) fn experimental_m3_maps_enabled(&self) -> bool {
        self.experimental_m3_maps || self.m3_map.is_some() || self.m3_balance.is_some()
    }

    pub(crate) fn capture_spec(&self) -> Option<crate::video_capture::CaptureSpec> {
        Some(crate::video_capture::CaptureSpec {
            range: self.capture_range?,
            fps: self.capture_fps,
            output: self.capture_video.clone()?,
            audio_output: self.capture_audio.clone(),
        })
    }

    pub(crate) fn sound_3d_enabled(&self) -> bool {
        self.sound_3d.unwrap_or_default() != Sound3d::Off
    }

    pub(crate) fn hrtf_enabled(&self) -> bool {
        match self.hrtf {
            Some(HrtfMode::On) => true,
            Some(HrtfMode::Off) => false,
            None => self.sound_3d == Some(Sound3d::Hrtf),
        }
    }

    pub(crate) fn reverb_mode(&self) -> ReverbMode {
        self.reverb.unwrap_or_default()
    }

    pub fn m3_ragdolls_enabled(&self) -> bool {
        self.m3_ragdolls.unwrap_or_default() == M3Ragdolls::On
    }

    pub fn metaserver_host(&self) -> Option<&str> {
        self.metaserver_host.as_deref()
    }

    pub fn metaserver_startup_requested(&self) -> bool {
        self.metaserver_room.is_some()
            || self.metaserver_join_host.is_some()
            || self.metaserver_join_game.is_some()
            || self.metaserver_host_game
            || self.metaserver_guest
    }

    pub fn metaserver_room(&self) -> Option<i16> {
        self.metaserver_room
    }

    pub fn metaserver_join_host(&self) -> Option<u32> {
        self.metaserver_join_host
    }

    pub fn metaserver_join_game(&self) -> Option<&str> {
        self.metaserver_join_game.as_deref()
    }

    pub fn metaserver_host_game(&self) -> bool {
        self.metaserver_host_game
    }

    pub fn metaserver_guest(&self) -> bool {
        self.metaserver_guest
    }

    pub fn bot_params(&self) -> Option<&std::path::Path> {
        self.bot_params.as_deref()
    }

    pub fn bot_policy(&self) -> Option<&std::path::Path> {
        self.bot_policy.as_deref()
    }

    pub(crate) fn interactive_join_address(&self) -> Option<&str> {
        self.join_lobby
            .as_deref()
            .or(self.resolved_invite_address.as_deref())
    }

    pub(crate) fn fire_enhanced_enabled(&self) -> bool {
        self.fire.unwrap_or_default().is_enhanced()
    }

    pub(crate) fn async_streaming_enabled(&self) -> bool {
        self.async_streaming.unwrap_or_default() != AsyncStreaming::Off
    }

    pub(crate) fn stream_budget_mb_value(&self) -> f32 {
        self.stream_budget_mb
            .filter(|v| v.is_finite())
            .map_or(DEFAULT_STREAM_BUDGET_MB, |v| {
                v.clamp(MIN_STREAM_BUDGET_MB, MAX_STREAM_BUDGET_MB)
            })
    }

    pub(crate) fn ao_quality(&self) -> mandrake_render::AoQuality {
        match self.ao {
            Some(ao) => ao.into_quality(),
            None => mandrake_render::AoQuality::Off,
        }
    }

    pub(crate) fn enhancement_pack_selection(&self) -> EnhancementPackSelection {
        let mut saw_any = false;
        let mut packs: Vec<String> = Vec::new();
        for raw in self
            .enhancement_packs
            .iter()
            .chain(self.enhancement_pack.iter())
        {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            saw_any = true;
            if trimmed.eq_ignore_ascii_case("none") {
                packs.clear();
            } else if !packs
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
            {
                packs.push(trimmed.to_owned());
            }
        }
        if !saw_any {
            EnhancementPackSelection::Auto
        } else if packs.is_empty() {
            EnhancementPackSelection::None
        } else {
            EnhancementPackSelection::Explicit(packs)
        }
    }

    pub(crate) fn explicit_enhancement_pack_names(&self) -> Vec<String> {
        match self.enhancement_pack_selection() {
            EnhancementPackSelection::Explicit(names) => names,
            EnhancementPackSelection::Auto | EnhancementPackSelection::None => Vec::new(),
        }
    }
}

pub(crate) fn wants_menu(a: &Args) -> bool {
    a.session
        || (a.mesh.is_none()
            && a.m3_map.is_none()
            && a.play.is_none()
            && a.net_join.is_none()
            && a.net_host.is_none()
            && a.spectate.is_none()
            && a.replay.is_none()
            && !a.is_headless()
            && a.film_report.is_none()
            && a.frame_budget.is_none())
}
