use std::path::{Path, PathBuf};

use mandrake_session::PreferencesState;

use crate::controls::{
    ControlsConfig, ControlsSet, read_controls_set, write_controls_profile, write_controls_set,
};
use crate::per_map::{PerMapError, extract_per_map_toml, merge_per_map_toml};
use crate::toml_patch::{
    SoundAudioPrefs, Value, read_preferences, read_resolution_scale, read_sound_audio_prefs,
    sync_configured_water_maps_after_per_map, with_values, write_preferences_with_extras,
    write_replacing, write_resolution_scale, write_sound_audio_prefs,
};

pub const ORIGINAL_TEMPLATE_TOML: &str =
    include_str!("../../mandrake-client/mandrake.original.toml");
pub const MODERNRETRO_TEMPLATE_TOML: &str =
    include_str!("../../mandrake-client/mandrake.modernretro.toml");

const CUSTOM_PREFIX: &str = "mandrake.";
const CUSTOM_SUFFIX: &str = ".toml";
const SHIPPED_SUBDIR: &str = "shipped";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShippedPreset {
    Original,
    ModernRetro,
    TwiceBornHd,
}

impl ShippedPreset {
    pub const ALL: [Self; 3] = [Self::Original, Self::ModernRetro, Self::TwiceBornHd];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::ModernRetro => "Modern-Retro",
            Self::TwiceBornHd => "Twice Born HD",
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::ModernRetro => "modernretro",
            Self::TwiceBornHd => "twicebornhd",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "original" => Some(Self::Original),
            "modernretro" | "modern-retro" => Some(Self::ModernRetro),
            "twicebornhd" | "twice-born-hd" | "twice born hd" => Some(Self::TwiceBornHd),
            _ => None,
        }
    }

    pub fn template_toml(self) -> String {
        match self {
            Self::Original => ORIGINAL_TEMPLATE_TOML.to_owned(),
            Self::ModernRetro => MODERNRETRO_TEMPLATE_TOML.to_owned(),
            Self::TwiceBornHd => {
                let header = "# Mandrake: Twice Born HD preset (Modern-Retro with plugin detail textures and HD sprites).\n";
                let base = format!("{header}{MODERNRETRO_TEMPLATE_TOML}");
                with_values(
                    &base,
                    &["display"],
                    &[
                        ("detail_textures", Value::Bool(true)),
                        ("hd_sprites", Value::Bool(true)),
                    ],
                )
                .unwrap_or(base)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PresetId {
    Shipped(ShippedPreset),
    Custom(String),
}

impl Default for PresetId {
    fn default() -> Self {
        Self::Shipped(ShippedPreset::ModernRetro)
    }
}

impl PresetId {
    pub fn display_name(&self) -> String {
        match self {
            Self::Shipped(s) => s.label().to_owned(),
            Self::Custom(name) => name.clone(),
        }
    }

    pub fn is_shipped(&self) -> bool {
        matches!(self, Self::Shipped(_))
    }

    pub fn custom_name(&self) -> Option<&str> {
        match self {
            Self::Custom(name) => Some(name.as_str()),
            Self::Shipped(_) => None,
        }
    }

    pub fn serialize_key(&self) -> String {
        match self {
            Self::Shipped(s) => format!("shipped:{}", s.slug()),
            Self::Custom(name) => format!("custom:{name}"),
        }
    }

    pub fn parse_key(key: &str) -> Option<Self> {
        if let Some(slug) = key.strip_prefix("shipped:") {
            ShippedPreset::from_slug(slug).map(Self::Shipped)
        } else if let Some(name) = key.strip_prefix("custom:") {
            validate_custom_name(name).ok().map(Self::Custom)
        } else if let Some(shipped) = ShippedPreset::from_slug(key) {
            Some(Self::Shipped(shipped))
        } else {
            validate_custom_name(key).ok().map(Self::Custom)
        }
    }
}

pub fn validate_custom_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Preset name cannot be empty".to_owned());
    }
    if trimmed.len() > 64 {
        return Err("Preset name must be 64 characters or fewer".to_owned());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' '))
    {
        return Err(
            "Preset name may only contain letters, numbers, spaces, hyphens, and underscores"
                .to_owned(),
        );
    }
    if !trimmed.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err("Preset name must include at least one letter or number".to_owned());
    }
    Ok(trimmed.to_owned())
}

pub fn custom_preset_filename(name: &str) -> String {
    format!("{CUSTOM_PREFIX}{name}{CUSTOM_SUFFIX}")
}

pub fn parse_custom_preset_filename(file_name: &str) -> Option<String> {
    let inner = file_name
        .strip_prefix(CUSTOM_PREFIX)?
        .strip_suffix(CUSTOM_SUFFIX)?;
    if inner.is_empty() || inner.contains('.') {
        return None;
    }
    validate_custom_name(inner).ok()
}

#[derive(Clone, Debug)]
pub struct LoadedPreset {
    pub id: PresetId,
    pub raw_toml: String,
    pub preferences: PreferencesState,
    pub resolution_scale_pct: u16,
    pub audio: SoundAudioPrefs,
    pub controls: ControlsSet,
    pub per_map_toml: String,
}

#[derive(Clone, Debug)]
pub struct PresetStore {
    config_dir: PathBuf,
    custom_names: Vec<String>,
}

impl PresetStore {
    pub fn discover(config_dir: PathBuf) -> Self {
        let mut store = Self {
            config_dir,
            custom_names: Vec::new(),
        };
        store.refresh();
        store
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn custom_names(&self) -> &[String] {
        &self.custom_names
    }

    pub fn refresh(&mut self) {
        let mut found = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.config_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                if let Some(file_name) = path.file_name().and_then(|n| n.to_str())
                    && let Some(name) = parse_custom_preset_filename(file_name)
                {
                    found.push(name);
                }
            }
        }
        found.sort_by_key(|a| a.to_ascii_lowercase());
        self.custom_names = found;
    }

    pub fn custom_path(&self, name: &str) -> PathBuf {
        self.config_dir.join(custom_preset_filename(name))
    }

    pub fn shipped_materialized_path(&self, shipped: ShippedPreset) -> PathBuf {
        self.config_dir
            .join(SHIPPED_SUBDIR)
            .join(format!("{CUSTOM_PREFIX}{}{CUSTOM_SUFFIX}", shipped.slug()))
    }

    pub fn preview_conf_path(&self, id: &PresetId) -> PathBuf {
        match id {
            PresetId::Shipped(s) => self.shipped_materialized_path(*s),
            PresetId::Custom(name) => self.custom_path(name),
        }
    }

    pub fn exists(&self, id: &PresetId) -> bool {
        match id {
            PresetId::Shipped(_) => true,
            PresetId::Custom(name) => self.custom_path(name).is_file(),
        }
    }

    pub fn read_raw_toml(&self, id: &PresetId) -> Result<String, String> {
        match id {
            PresetId::Shipped(s) => Ok(s.template_toml()),
            PresetId::Custom(name) => {
                let path = self.custom_path(name);
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
            }
        }
    }

    pub fn load(&self, id: &PresetId) -> Result<LoadedPreset, String> {
        let raw_toml = self.read_raw_toml(id)?;
        let preferences = read_preferences(&raw_toml)?;
        let resolution_scale_pct = read_resolution_scale(&raw_toml);
        let audio = read_sound_audio_prefs(&raw_toml);
        let controls = read_controls_set(&raw_toml)?;
        let per_map_toml = extract_per_map_toml(&raw_toml);
        Ok(LoadedPreset {
            id: id.clone(),
            raw_toml,
            preferences,
            resolution_scale_pct,
            audio,
            controls,
            per_map_toml,
        })
    }

    pub fn save_custom_preferences(
        &self,
        name: &str,
        prefs: &PreferencesState,
        resolution_scale_pct: u16,
    ) -> Result<String, String> {
        let path = self.custom_path(name);
        let existing =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let audio = read_sound_audio_prefs(&existing);
        self.save_custom_preferences_with_audio(name, prefs, resolution_scale_pct, audio)
    }

    pub fn save_custom_preferences_with_audio(
        &self,
        name: &str,
        prefs: &PreferencesState,
        resolution_scale_pct: u16,
        audio: SoundAudioPrefs,
    ) -> Result<String, String> {
        let path = self.custom_path(name);
        let existing =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let patched = write_preferences_with_extras(&existing, prefs, resolution_scale_pct, audio)?;
        if patched != existing {
            write_replacing(&path, &patched)?;
        }
        Ok(patched)
    }

    pub fn save_custom_controls(
        &self,
        name: &str,
        controls: &ControlsConfig,
    ) -> Result<String, String> {
        let path = self.custom_path(name);
        let existing =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let patched = write_controls_profile(&existing, controls)?;
        if patched != existing {
            write_replacing(&path, &patched)?;
        }
        Ok(patched)
    }

    pub fn save_custom_per_map(&self, name: &str, per_map: &str) -> Result<String, PerMapError> {
        let path = self.custom_path(name);
        let existing = std::fs::read_to_string(&path).map_err(|e| PerMapError {
            line: None,
            message: format!("{}: {e}", path.display()),
        })?;
        let merged = merge_per_map_toml(&existing, per_map)?;
        let synced =
            sync_configured_water_maps_after_per_map(&existing, &merged).map_err(|message| {
                PerMapError {
                    line: None,
                    message,
                }
            })?;
        if synced != existing {
            write_replacing(&path, &synced).map_err(|message| PerMapError {
                line: None,
                message,
            })?;
        }
        Ok(synced)
    }

    pub fn clone_preset(
        &mut self,
        source: &PresetId,
        raw_new_name: &str,
        override_prefs: Option<&PreferencesState>,
        override_controls: Option<&ControlsSet>,
        override_per_map: Option<&str>,
    ) -> Result<PresetId, String> {
        self.clone_preset_with_scale(
            source,
            raw_new_name,
            override_prefs,
            None,
            override_controls,
            override_per_map,
        )
    }

    pub fn clone_preset_with_scale(
        &mut self,
        source: &PresetId,
        raw_new_name: &str,
        override_prefs: Option<&PreferencesState>,
        override_resolution_scale: Option<u16>,
        override_controls: Option<&ControlsSet>,
        override_per_map: Option<&str>,
    ) -> Result<PresetId, String> {
        self.clone_preset_with_extras(
            source,
            raw_new_name,
            override_prefs,
            override_resolution_scale,
            None,
            override_controls,
            override_per_map,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn clone_preset_with_extras(
        &mut self,
        source: &PresetId,
        raw_new_name: &str,
        override_prefs: Option<&PreferencesState>,
        override_resolution_scale: Option<u16>,
        override_audio: Option<SoundAudioPrefs>,
        override_controls: Option<&ControlsSet>,
        override_per_map: Option<&str>,
    ) -> Result<PresetId, String> {
        let name = validate_custom_name(raw_new_name)?;
        let target = self.custom_path(&name);
        if target.exists() {
            return Err(format!("A custom preset named `{name}` already exists"));
        }
        let mut content = self.read_raw_toml(source)?;
        if let Some(per_map) = override_per_map {
            let previous = content.clone();
            let merged = merge_per_map_toml(&previous, per_map).map_err(|e| e.to_string())?;
            content = sync_configured_water_maps_after_per_map(&previous, &merged)?;
        }
        if let Some(prefs) = override_prefs {
            let scale =
                override_resolution_scale.unwrap_or_else(|| read_resolution_scale(&content));
            let audio = override_audio.unwrap_or_else(|| read_sound_audio_prefs(&content));
            content = write_preferences_with_extras(&content, prefs, scale, audio)?;
        } else {
            if let Some(scale) = override_resolution_scale {
                content = write_resolution_scale(&content, scale)?;
            }
            if let Some(audio) = override_audio {
                content = write_sound_audio_prefs(&content, audio)?;
            }
        }
        if let Some(controls) = override_controls {
            content = write_controls_set(&content, controls)?;
        }
        write_replacing(&target, &content)?;
        self.refresh();
        Ok(PresetId::Custom(name))
    }

    pub fn rename_preset(
        &mut self,
        old_name: &str,
        raw_new_name: &str,
    ) -> Result<PresetId, String> {
        let new_name = validate_custom_name(raw_new_name)?;
        if old_name == new_name {
            return Ok(PresetId::Custom(new_name));
        }
        let from = self.custom_path(old_name);
        if !from.is_file() {
            return Err(format!("Preset `{old_name}` does not exist"));
        }
        let to = self.custom_path(&new_name);
        if to.exists() {
            return Err(format!("A custom preset named `{new_name}` already exists"));
        }
        std::fs::rename(&from, &to)
            .map_err(|e| format!("Cannot rename {} to {}: {e}", from.display(), to.display()))?;
        self.refresh();
        Ok(PresetId::Custom(new_name))
    }

    pub fn delete_preset(&mut self, name: &str) -> Result<(), String> {
        let path = self.custom_path(name);
        if !path.is_file() {
            return Err(format!("Preset `{name}` does not exist"));
        }
        std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.refresh();
        Ok(())
    }

    pub fn materialize_for_launch(&self, id: &PresetId) -> Result<PathBuf, String> {
        match id {
            PresetId::Shipped(s) => {
                let path = self.shipped_materialized_path(*s);
                let content = s.template_toml();
                write_replacing(&path, &content)?;
                Ok(path)
            }
            PresetId::Custom(name) => {
                let path = self.custom_path(name);
                if !path.is_file() {
                    return Err(format!("Preset file not found: {}", path.display()));
                }
                Ok(path)
            }
        }
    }

    pub fn suggest_clone_name(&self, source: &PresetId) -> String {
        let base = match source {
            PresetId::Shipped(s) => format!("{}-custom", s.slug()),
            PresetId::Custom(name) => format!("{name}-copy"),
        };
        if !self.custom_path(&base).exists() {
            return base;
        }
        for n in 2..1000 {
            let candidate = format!("{base}-{n}");
            if !self.custom_path(&candidate).exists() {
                return candidate;
            }
        }
        format!("{base}-new")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::toml_patch::ReverbPref;

    #[test]
    fn preset_store_round_trips_sound_3d_and_reverb() {
        let dir = std::env::temp_dir().join(format!(
            "mandrake-launcher-preset-audio-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut store = PresetStore::discover(dir.clone());
        let mr = store
            .load(&PresetId::Shipped(ShippedPreset::ModernRetro))
            .expect("load ModernRetro");
        assert_eq!(mr.audio, SoundAudioPrefs::default());

        let custom_audio = SoundAudioPrefs {
            sound_3d: false,
            reverb: ReverbPref::Off,
        };
        let cloned = store
            .clone_preset_with_extras(
                &PresetId::Shipped(ShippedPreset::ModernRetro),
                "dry-2d",
                Some(&mr.preferences),
                Some(mr.resolution_scale_pct),
                Some(custom_audio),
                None,
                None,
            )
            .expect("clone with audio overrides");
        let loaded = store.load(&cloned).expect("reload cloned preset");
        assert_eq!(loaded.audio, custom_audio);

        let full_eax = SoundAudioPrefs {
            sound_3d: true,
            reverb: ReverbPref::On,
        };
        store
            .save_custom_preferences_with_audio(
                "dry-2d",
                &loaded.preferences,
                loaded.resolution_scale_pct,
                full_eax,
            )
            .expect("save updated audio");
        let reloaded = store.load(&cloned).expect("reload saved preset");
        assert_eq!(reloaded.audio, full_eax);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
