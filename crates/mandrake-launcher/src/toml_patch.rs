use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mandrake_session::{
    CutsceneFilterPref, EnhancedWaterPref, FogPref, FpsCapPref, HdrPref, MenuArtPref,
    PreferencesState, SamplingPref, SpriteFilterPref, TflSelectionPref, TflSoundRulesPref,
    TflStatusBarPref, UiFilterPref, UiScalePref,
};

use crate::per_map::SHIPPED_DEFAULT_CONF_TOML;
use crate::user_dirs::{expand_game_folder, home_dir};

pub const RESOLUTION_SCALE_MIN: u16 = 25;
pub const RESOLUTION_SCALE_MAX: u16 = 200;
pub const RESOLUTION_SCALE_DEFAULT: u16 = 100;
pub const SOUND_3D_DEFAULT: bool = true;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ReverbPref {
    #[default]
    Auto,
    On,
    Off,
}

impl ReverbPref {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Map Presets Only)",
            Self::On => "On (Full EAX)",
            Self::Off => "Off",
        }
    }

    pub const fn as_toml_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "on" | "true" => Some(Self::On),
            "off" | "false" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundAudioPrefs {
    pub sound_3d: bool,
    pub reverb: ReverbPref,
}

impl Default for SoundAudioPrefs {
    fn default() -> Self {
        Self {
            sound_3d: SOUND_3D_DEFAULT,
            reverb: ReverbPref::Auto,
        }
    }
}

pub const NEW_FILE_HEADER: &str = "# Mandrake settings, merged over the shipped defaults.\n";

pub type TablePath<'a> = &'a [&'a str];

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Strs(Vec<String>),
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Str(v.to_owned())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::Str(v)
    }
}

impl Value {
    fn repr(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
            Self::Float(f) => format!("{f:.2}"),
            Self::Str(s) => toml_string(s),
            Self::Strs(v) => {
                let items: Vec<String> = v.iter().map(|s| toml_string(s)).collect();
                format!("[{}]", items.join(", "))
            }
        }
    }
}

pub fn toml_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn key_repr(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        key.to_owned()
    } else {
        toml_string(key)
    }
}

fn header_line(path: &[String], array: bool) -> String {
    let keys: Vec<String> = path.iter().map(|k| key_repr(k)).collect();
    if array {
        format!("[[{}]]", keys.join("."))
    } else {
        format!("[{}]", keys.join("."))
    }
}

fn written_inline(doc: &toml_edit::Table, table: TablePath) -> bool {
    let mut at = doc;
    for key in table {
        match at.get(key) {
            Some(toml_edit::Item::Table(t)) => {
                if t.is_dotted() {
                    return true;
                }
                at = t;
            }
            Some(toml_edit::Item::Value(_)) => return true,
            _ => return false,
        }
    }
    false
}

pub struct Header {
    pub start: usize,
    pub end: usize,
    pub path: Vec<String>,
    pub array: bool,
}

fn collect_headers(table: &toml_edit::Table, path: &mut Vec<String>, out: &mut Vec<Header>) {
    for (key, item) in table.iter() {
        path.push(key.to_owned());
        match item {
            toml_edit::Item::Table(t) => {
                if let Some(span) = t.span().filter(|_| !t.is_implicit() && !t.is_dotted()) {
                    out.push(Header {
                        start: span.start,
                        end: span.end,
                        path: path.clone(),
                        array: false,
                    });
                }
                collect_headers(t, path, out);
            }
            toml_edit::Item::ArrayOfTables(a) => {
                for t in a.iter() {
                    if let Some(span) = t.span() {
                        out.push(Header {
                            start: span.start,
                            end: span.end,
                            path: path.clone(),
                            array: true,
                        });
                    }
                    collect_headers(t, path, out);
                }
            }
            _ => {}
        }
        path.pop();
    }
}

pub fn sorted_headers(doc: &toml_edit::Table) -> Vec<Header> {
    let mut found = Vec::new();
    collect_headers(doc, &mut Vec::new(), &mut found);
    found.sort_by_key(|h| h.start);
    found
}

pub fn lines_by_header<'t, 'h>(
    text: &'t str,
    found: &'h [Header],
) -> impl Iterator<Item = (&'t str, Option<&'h Header>, bool)> {
    let mut next = 0;
    let mut offset = 0;
    let mut current: Option<&Header> = None;
    text.split_inclusive('\n').map(move |line| {
        let end = offset + line.len();
        let mut own = false;
        while next < found.len() && found[next].start < end {
            current = Some(&found[next]);
            own = true;
            next += 1;
        }
        offset = end;
        (line, current, own)
    })
}

pub fn line_number_at(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    text[..clamped].bytes().filter(|&b| b == b'\n').count() + 1
}

pub fn with_values(
    text: &str,
    table: TablePath,
    values: &[(&str, Value)],
) -> Result<String, String> {
    let message = |e: toml_edit::TomlError| e.message().to_owned();
    let doc = toml_edit::Document::parse(text.to_owned()).map_err(message)?;
    if written_inline(doc.as_table(), table) {
        return Err(format!(
            "`{}` is written inline or with dotted keys; left as it is",
            table.join(".")
        ));
    }
    let mut at = Some(doc.as_table());
    for key in table {
        at = at.and_then(|t| t.get(key)).and_then(|i| i.as_table());
    }
    let header = at.filter(|t| !t.is_implicit()).and_then(|t| t.span());
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut added = String::new();
    for (key, value) in values {
        match at.and_then(|t| t.get(key)) {
            Some(toml_edit::Item::Value(old)) if header.is_some() => {
                let span = old.span().ok_or("a value without a place")?;
                edits.push((span, value.repr()));
            }
            Some(toml_edit::Item::Value(_)) | None => {
                added.push_str(&format!("{} = {}\n", key_repr(key), value.repr()));
            }
            Some(_) => return Err(format!("`{key}` is a table")),
        }
    }
    let mut out = text.to_owned();
    if !added.is_empty() {
        match &header {
            Some(span) => {
                let line_end = text[span.end..]
                    .find('\n')
                    .map_or(text.len(), |i| span.end + i + 1);
                let lead = if line_end == text.len() && !text.ends_with('\n') {
                    "\n"
                } else {
                    ""
                };
                edits.push((line_end..line_end, format!("{lead}{added}")));
            }
            None => {
                let gap = if text.is_empty() || text.ends_with("\n\n") {
                    ""
                } else if text.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                let path: Vec<String> = table.iter().map(|k| (*k).to_owned()).collect();
                let at_end = text.len();
                edits.push((
                    at_end..at_end,
                    format!("{gap}{}\n{added}", header_line(&path, false)),
                ));
            }
        }
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, what) in edits {
        out.replace_range(range, &what);
    }
    toml_edit::Document::parse(out.clone()).map_err(message)?;
    Ok(out)
}

pub fn remove_keys(text: &str, table: TablePath, keys: &[&str]) -> Result<String, String> {
    let message = |e: toml_edit::TomlError| e.message().to_owned();
    let doc = toml_edit::Document::parse(text.to_owned()).map_err(message)?;
    if written_inline(doc.as_table(), table) {
        return Err(format!(
            "`{}` is written inline or with dotted keys; left as it is",
            table.join(".")
        ));
    }
    let mut at = Some(doc.as_table());
    for key in table {
        at = at.and_then(|t| t.get(key)).and_then(|i| i.as_table());
    }
    let Some(t) = at else {
        return Ok(text.to_owned());
    };
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for key in keys {
        if let Some(toml_edit::Item::Value(val)) = t.get(key)
            && let Some(span) = val.span()
        {
            let line_start = text[..span.start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = text[span.end..]
                .find('\n')
                .map_or(text.len(), |i| span.end + i + 1);
            ranges.push(line_start..line_end);
        }
    }
    if ranges.is_empty() {
        return Ok(text.to_owned());
    }
    ranges.sort_by_key(|r| std::cmp::Reverse(r.start));
    let mut out = text.to_owned();
    for r in ranges {
        out.replace_range(r, "");
    }
    toml_edit::Document::parse(out.clone()).map_err(message)?;
    Ok(out)
}

pub fn write_replacing(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut temp_name = path.as_os_str().to_owned();
    temp_name.push(".tmp");
    let temp = PathBuf::from(temp_name);
    std::fs::write(&temp, text).map_err(|e| format!("{}: {e}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("{}: {e}", path.display())
    })
}

pub fn set_file_values(
    path: &Path,
    table: TablePath,
    values: &[(&str, Value)],
) -> Result<(), String> {
    let (text, exists) = match std::fs::read_to_string(path) {
        Ok(text) => (text, true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (NEW_FILE_HEADER.to_owned(), false),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let next = with_values(&text, table, values)?;
    if exists && next == text {
        return Ok(());
    }
    write_replacing(path, &next)
}

pub fn remove_file_keys(path: &Path, table: TablePath, keys: &[&str]) -> Result<(), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let next = remove_keys(&text, table, keys)?;
    if next == text {
        return Ok(());
    }
    write_replacing(path, &next)
}

pub(crate) fn table_at<'a>(
    doc: &'a toml_edit::Document<String>,
    path: &[&str],
) -> Option<&'a toml_edit::Table> {
    let mut at = doc.as_table();
    for seg in path {
        at = at.get(seg)?.as_table()?;
    }
    Some(at)
}

fn parse_switch(item: Option<&toml_edit::Item>) -> Option<bool> {
    let item = item?;
    if let Some(b) = item.as_bool() {
        return Some(b);
    }
    match item.as_str()?.to_ascii_lowercase().as_str() {
        "on" | "true" => Some(true),
        "off" | "false" => Some(false),
        _ => None,
    }
}

fn snap_ui_scale_pct(pct: i64) -> UiScalePref {
    match pct {
        ..=112 => UiScalePref::Pct100,
        113..=137 => UiScalePref::Pct125,
        138..=162 => UiScalePref::Pct150,
        163..=187 => UiScalePref::Pct175,
        188..=225 => UiScalePref::Pct200,
        226..=275 => UiScalePref::Pct250,
        _ => UiScalePref::Pct300,
    }
}

fn parse_ui_scale(item: Option<&toml_edit::Item>) -> Option<UiScalePref> {
    let item = item?;
    if let Some(i) = item.as_integer() {
        return Some(snap_ui_scale_pct(i));
    }
    if let Some(f) = item.as_float() {
        let pct = if f <= 10.0 {
            (f * 100.0).round() as i64
        } else {
            f.round() as i64
        };
        return Some(snap_ui_scale_pct(pct));
    }
    let s = item.as_str()?.trim().to_ascii_lowercase();
    match s.as_str() {
        "native" => Some(UiScalePref::Native),
        "768p" => Some(UiScalePref::Fit768p),
        _ => {
            if let Ok(i) = s.trim_end_matches('%').parse::<i64>() {
                Some(snap_ui_scale_pct(i))
            } else if let Ok(f) = s.parse::<f64>() {
                let pct = if f <= 10.0 {
                    (f * 100.0).round() as i64
                } else {
                    f.round() as i64
                };
                Some(snap_ui_scale_pct(pct))
            } else {
                None
            }
        }
    }
}

fn parse_fps_cap(item: Option<&toml_edit::Item>) -> Option<FpsCapPref> {
    let item = item?;
    if let Some(i) = item.as_integer() {
        return Some(match i {
            ..=90 => FpsCapPref::Fps60,
            91..=132 => FpsCapPref::Fps120,
            133..=192 => FpsCapPref::Fps144,
            _ => FpsCapPref::Fps240,
        });
    }
    let s = item.as_str()?.trim().to_ascii_lowercase();
    match s.as_str() {
        "auto" => Some(FpsCapPref::Auto),
        "off" => Some(FpsCapPref::Off),
        _ => s.parse::<i64>().ok().map(|i| match i {
            ..=90 => FpsCapPref::Fps60,
            91..=132 => FpsCapPref::Fps120,
            133..=192 => FpsCapPref::Fps144,
            _ => FpsCapPref::Fps240,
        }),
    }
}

pub fn shipped_base_preferences() -> PreferencesState {
    PreferencesState {
        fullscreen: true,
        ui_scale: UiScalePref::Native,
        ui_filter: UiFilterPref::Lanczos2,
        sprite_filter: SpriteFilterPref::Sharp,
        sampling: SamplingPref::Software,
        lighting: true,
        fog: FogPref::On,
        enhanced_water: EnhancedWaterPref::Off,
        detail_textures: false,
        hd_sprites: false,
        detail_shadows: true,
        vsync: false,
        fps_cap: FpsCapPref::Auto,
        hdr: HdrPref::Auto,
        ten_bit: true,
        master_volume_pct: 100,
        tfl_sound_rules: TflSoundRulesPref::Myth2,
        control_bar: true,
        menu_art: MenuArtPref::Art800x600,
        cutscene_filter: CutsceneFilterPref::Fsr1,
        cutscene_hd: true,
        tfl_status_bar: TflStatusBarPref::Original,
        tfl_selection: TflSelectionPref::Myth2,
        tfl_smoothing: true,
        tfl_sprite_interpolation: true,
        tfl_hover_frames: true,
        m3_ragdolls: false,
        controls: Default::default(),
    }
}

pub fn read_preferences(text: &str) -> Result<PreferencesState, String> {
    let doc = toml_edit::Document::parse(text.to_owned()).map_err(|e| e.message().to_owned())?;
    let mut prefs = shipped_base_preferences();

    if let Some(display) = table_at(&doc, &["display"]) {
        if let Some(s) = display.get("sampling").and_then(|i| i.as_str()) {
            match s.to_ascii_lowercase().as_str() {
                "software" => prefs.sampling = SamplingPref::Software,
                "linear" => prefs.sampling = SamplingPref::Linear,
                "bicubic" => prefs.sampling = SamplingPref::Bicubic,
                "sharp" => prefs.sampling = SamplingPref::Sharp,
                _ => {}
            }
        }
        // When sampling is linear and sprite_filter / fog are omitted, the client defaults
        // sprites to linear filtering and fog to the engine's own fog.
        if prefs.sampling == SamplingPref::Linear {
            prefs.sprite_filter = SpriteFilterPref::Linear;
            prefs.fog = FogPref::Engine;
        }
        if let Some(scale) = parse_ui_scale(display.get("ui_scale")) {
            prefs.ui_scale = scale;
        }
        if let Some(s) = display.get("ui_filter").and_then(|i| i.as_str()) {
            match s.to_ascii_lowercase().as_str() {
                "lanczos2" => prefs.ui_filter = UiFilterPref::Lanczos2,
                "sharp" => prefs.ui_filter = UiFilterPref::Sharp,
                "linear" => prefs.ui_filter = UiFilterPref::Linear,
                "nearest" => prefs.ui_filter = UiFilterPref::Nearest,
                _ => {}
            }
        }
        if let Some(s) = display.get("sprite_filter").and_then(|i| i.as_str()) {
            match s.to_ascii_lowercase().as_str() {
                "sharp" => prefs.sprite_filter = SpriteFilterPref::Sharp,
                "linear" => prefs.sprite_filter = SpriteFilterPref::Linear,
                "lanczos2" => prefs.sprite_filter = SpriteFilterPref::Lanczos2,
                "nearest" => prefs.sprite_filter = SpriteFilterPref::Nearest,
                _ => {}
            }
        }
        if let Some(v) = parse_switch(display.get("lighting")) {
            prefs.lighting = v;
        }
        if let Some(item) = display.get("fog") {
            if let Some(b) = item.as_bool() {
                prefs.fog = if b { FogPref::On } else { FogPref::Off };
            } else if let Some(s) = item.as_str() {
                match s.to_ascii_lowercase().as_str() {
                    "on" => prefs.fog = FogPref::On,
                    "engine" => prefs.fog = FogPref::Engine,
                    "off" => prefs.fog = FogPref::Off,
                    _ => {}
                }
            }
        }
        let water_enabled = match display.get("water") {
            Some(item) => {
                item.as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("enhanced"))
                    || item.as_bool() == Some(true)
            }
            None => false,
        };
        if water_enabled {
            let has_maps = display
                .get("water_maps")
                .and_then(|i| i.as_array())
                .is_some_and(|a| !a.is_empty());
            prefs.enhanced_water = if has_maps {
                EnhancedWaterPref::DemoMaps
            } else {
                EnhancedWaterPref::AllMaps
            };
        } else if display.contains_key("water") {
            prefs.enhanced_water = EnhancedWaterPref::Off;
        }
        if let Some(v) = parse_switch(display.get("detail_textures")) {
            prefs.detail_textures = v;
        }
        if let Some(v) = parse_switch(display.get("hd_sprites")) {
            prefs.hd_sprites = v;
        }
        if let Some(v) = parse_switch(display.get("detail_shadows")) {
            prefs.detail_shadows = v;
        }
        if let Some(v) = parse_switch(display.get("vsync")) {
            prefs.vsync = v;
        }
        if let Some(cap) = parse_fps_cap(display.get("fps_cap")) {
            prefs.fps_cap = cap;
        }
        if let Some(item) = display.get("hdr") {
            if let Some(b) = item.as_bool() {
                prefs.hdr = if b { HdrPref::On } else { HdrPref::Off };
            } else if let Some(s) = item.as_str() {
                match s.to_ascii_lowercase().as_str() {
                    "auto" => prefs.hdr = HdrPref::Auto,
                    "on" => prefs.hdr = HdrPref::On,
                    "off" => prefs.hdr = HdrPref::Off,
                    _ => {}
                }
            }
        }
        if let Some(v) = parse_switch(display.get("ten_bit")) {
            prefs.ten_bit = v;
        }
    }

    if let Some(tfl) = table_at(&doc, &["display", "tfl"]) {
        if let Some(v) = parse_switch(tfl.get("smoothing")) {
            prefs.tfl_smoothing = v;
        }
        if let Some(v) = parse_switch(tfl.get("sprite_interpolation")) {
            prefs.tfl_sprite_interpolation = v;
        }
        if let Some(v) = parse_switch(tfl.get("hover_frames")) {
            prefs.tfl_hover_frames = v;
        }
        if let Some(s) = tfl.get("sound_rules").and_then(|i| i.as_str()) {
            match s.to_ascii_lowercase().as_str() {
                "myth2" => prefs.tfl_sound_rules = TflSoundRulesPref::Myth2,
                "tfl" => prefs.tfl_sound_rules = TflSoundRulesPref::Tfl,
                _ => {}
            }
        }
    }

    if let Some(m3) = table_at(&doc, &["display", "m3"])
        && let Some(v) = parse_switch(m3.get("ragdolls"))
    {
        prefs.m3_ragdolls = v;
    }

    if let Some(sound) = table_at(&doc, &["sound"])
        && let Some(item) = sound.get("volume")
        && let Some(v) = item
            .as_float()
            .or_else(|| item.as_integer().map(|i| i as f64))
    {
        prefs.master_volume_pct = (v.clamp(0.0, 1.5) * 100.0).round() as u16;
    }

    if let Some(iface) = table_at(&doc, &["interface"]) {
        if let Some(v) = iface.get("fullscreen").and_then(|i| i.as_bool()) {
            prefs.fullscreen = v;
        }
        if let Some(v) = iface.get("control_bar").and_then(|i| i.as_bool()) {
            prefs.control_bar = v;
        }
        if let Some(s) = iface.get("menu_art").and_then(|i| i.as_str())
            && let Some(art) = MenuArtPref::from_toml_str(s)
        {
            prefs.menu_art = art;
        }
        if let Some(s) = iface.get("cutscene_filter").and_then(|i| i.as_str()) {
            match s.to_ascii_lowercase().as_str() {
                "fsr1" => prefs.cutscene_filter = CutsceneFilterPref::Fsr1,
                "sharp" => prefs.cutscene_filter = CutsceneFilterPref::Sharp,
                "lanczos2" => prefs.cutscene_filter = CutsceneFilterPref::Lanczos2,
                "linear" => prefs.cutscene_filter = CutsceneFilterPref::Linear,
                "nearest" => prefs.cutscene_filter = CutsceneFilterPref::Nearest,
                _ => {}
            }
        }
        if let Some(v) = iface.get("cutscene_hd").and_then(|i| i.as_bool()) {
            prefs.cutscene_hd = v;
        }
        if let Some(s) = iface.get("status_bar").and_then(|i| i.as_str()) {
            match s.to_ascii_lowercase().as_str() {
                "original" => prefs.tfl_status_bar = TflStatusBarPref::Original,
                "fit_width" => prefs.tfl_status_bar = TflStatusBarPref::FitWidth,
                _ => {}
            }
        }
        if let Some(s) = iface.get("selection").and_then(|i| i.as_str()) {
            match s.to_ascii_lowercase().as_str() {
                "myth2" => prefs.tfl_selection = TflSelectionPref::Myth2,
                "tfl" => prefs.tfl_selection = TflSelectionPref::Tfl,
                _ => {}
            }
        }
    }

    Ok(prefs)
}

pub fn parse_resolution_scale_str(raw: &str) -> Option<u16> {
    let s = raw.trim().to_ascii_lowercase();
    if s == "native" {
        return Some(RESOLUTION_SCALE_DEFAULT);
    }
    if let Some(pct_str) = s.strip_suffix('%') {
        let f = pct_str.trim().parse::<f64>().ok()?;
        if f.is_finite()
            && (f64::from(RESOLUTION_SCALE_MIN)..=f64::from(RESOLUTION_SCALE_MAX)).contains(&f)
        {
            return Some((f.round() as u16).clamp(RESOLUTION_SCALE_MIN, RESOLUTION_SCALE_MAX));
        }
        return None;
    }
    if let Ok(i) = s.parse::<i64>() {
        return (i64::from(RESOLUTION_SCALE_MIN)..=i64::from(RESOLUTION_SCALE_MAX))
            .contains(&i)
            .then_some(i as u16);
    }
    let f = s.parse::<f64>().ok()?;
    parse_resolution_scale_float(f)
}

fn parse_resolution_scale_float(f: f64) -> Option<u16> {
    if !f.is_finite() {
        return None;
    }
    let min_factor = f64::from(RESOLUTION_SCALE_MIN) / 100.0;
    let max_factor = f64::from(RESOLUTION_SCALE_MAX) / 100.0;
    if (min_factor..=max_factor).contains(&f) {
        Some(((f * 100.0).round() as u16).clamp(RESOLUTION_SCALE_MIN, RESOLUTION_SCALE_MAX))
    } else if (f64::from(RESOLUTION_SCALE_MIN)..=f64::from(RESOLUTION_SCALE_MAX)).contains(&f) {
        Some((f.round() as u16).clamp(RESOLUTION_SCALE_MIN, RESOLUTION_SCALE_MAX))
    } else {
        None
    }
}

pub fn parse_resolution_scale_item(item: Option<&toml_edit::Item>) -> Option<u16> {
    let item = item?;
    if let Some(i) = item.as_integer() {
        return (i64::from(RESOLUTION_SCALE_MIN)..=i64::from(RESOLUTION_SCALE_MAX))
            .contains(&i)
            .then_some(i as u16);
    }
    if let Some(f) = item.as_float() {
        return parse_resolution_scale_float(f);
    }
    parse_resolution_scale_str(item.as_str()?)
}

pub fn read_resolution_scale(text: &str) -> u16 {
    let Ok(doc) = toml_edit::Document::parse(text.to_owned()) else {
        return RESOLUTION_SCALE_DEFAULT;
    };
    table_at(&doc, &["display"])
        .and_then(|display| parse_resolution_scale_item(display.get("resolution_scale")))
        .unwrap_or(RESOLUTION_SCALE_DEFAULT)
}

pub fn write_resolution_scale(text: &str, pct: u16) -> Result<String, String> {
    let clamped = pct.clamp(RESOLUTION_SCALE_MIN, RESOLUTION_SCALE_MAX);
    with_values(
        text,
        &["display"],
        &[("resolution_scale", Value::Int(i64::from(clamped)))],
    )
}

pub fn read_sound_audio_prefs(text: &str) -> SoundAudioPrefs {
    let mut out = SoundAudioPrefs::default();
    let Ok(doc) = toml_edit::Document::parse(text.to_owned()) else {
        return out;
    };
    let Some(sound) = table_at(&doc, &["sound"]) else {
        return out;
    };
    if let Some(v) = parse_switch(sound.get("sound_3d")) {
        out.sound_3d = v;
    }
    if let Some(item) = sound.get("reverb") {
        if let Some(b) = item.as_bool() {
            out.reverb = if b { ReverbPref::On } else { ReverbPref::Off };
        } else if let Some(s) = item.as_str()
            && let Some(parsed) = ReverbPref::parse(s)
        {
            out.reverb = parsed;
        }
    }
    out
}

pub fn write_sound_audio_prefs(text: &str, audio: SoundAudioPrefs) -> Result<String, String> {
    with_values(
        text,
        &["sound"],
        &[
            ("sound_3d", Value::Bool(audio.sound_3d)),
            ("reverb", Value::from(audio.reverb.as_toml_str())),
        ],
    )
}

pub fn extract_water_map_ids(toml_text: &str) -> Vec<String> {
    let Ok(doc) = toml_edit::Document::parse(toml_text.to_owned()) else {
        return Vec::new();
    };
    let Some(map_table) = table_at(&doc, &["water", "map"]) else {
        return Vec::new();
    };
    let ids: BTreeSet<String> = map_table
        .iter()
        .filter(|(_, item)| item.is_table())
        .map(|(k, _)| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .collect();
    ids.into_iter().collect()
}

pub fn shipped_water_map_ids() -> Vec<String> {
    extract_water_map_ids(SHIPPED_DEFAULT_CONF_TOML)
}

pub fn extract_display_water_maps(toml_text: &str) -> Vec<String> {
    let Ok(doc) = toml_edit::Document::parse(toml_text.to_owned()) else {
        return Vec::new();
    };
    let Some(arr) = table_at(&doc, &["display"])
        .and_then(|d| d.get("water_maps"))
        .and_then(|i| i.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn compute_configured_water_maps(
    preset_toml: &str,
    previous_preset_toml: Option<&str>,
) -> Vec<String> {
    let mut ids: BTreeSet<String> = shipped_water_map_ids().into_iter().collect();
    let new_blocks: BTreeSet<String> = extract_water_map_ids(preset_toml).into_iter().collect();
    ids.extend(new_blocks.iter().cloned());

    let old_blocks: BTreeSet<String> = previous_preset_toml
        .map(|t| extract_water_map_ids(t).into_iter().collect())
        .unwrap_or_default();
    let existing_list = extract_display_water_maps(previous_preset_toml.unwrap_or(preset_toml));
    for id in existing_list {
        if !old_blocks.contains(&id) || new_blocks.contains(&id) {
            ids.insert(id);
        }
    }
    ids.into_iter().collect()
}

pub fn sync_configured_water_maps_after_per_map(
    existing_toml: &str,
    merged_toml: &str,
) -> Result<String, String> {
    let prefs = read_preferences(merged_toml)?;
    if prefs.enhanced_water != EnhancedWaterPref::DemoMaps {
        return Ok(merged_toml.to_owned());
    }
    let maps = compute_configured_water_maps(merged_toml, Some(existing_toml));
    with_values(
        merged_toml,
        &["display"],
        &[("water_maps", Value::Strs(maps))],
    )
}

pub fn write_preferences(text: &str, prefs: &PreferencesState) -> Result<String, String> {
    let scale = read_resolution_scale(text);
    let audio = read_sound_audio_prefs(text);
    write_preferences_with_extras(text, prefs, scale, audio)
}

pub fn write_preferences_with_resolution_scale(
    text: &str,
    prefs: &PreferencesState,
    resolution_scale_pct: u16,
) -> Result<String, String> {
    let audio = read_sound_audio_prefs(text);
    write_preferences_with_extras(text, prefs, resolution_scale_pct, audio)
}

pub fn write_preferences_with_extras(
    text: &str,
    prefs: &PreferencesState,
    resolution_scale_pct: u16,
    audio: SoundAudioPrefs,
) -> Result<String, String> {
    let ui_scale_val = match prefs.ui_scale {
        UiScalePref::Native => Value::Str("native".to_owned()),
        UiScalePref::Pct100 => Value::Int(100),
        UiScalePref::Pct125 => Value::Int(125),
        UiScalePref::Pct150 => Value::Int(150),
        UiScalePref::Pct175 => Value::Int(175),
        UiScalePref::Pct200 => Value::Int(200),
        UiScalePref::Pct250 => Value::Int(250),
        UiScalePref::Pct300 => Value::Int(300),
        UiScalePref::Fit768p => Value::Str("768p".to_owned()),
    };
    let ui_filter_str = match prefs.ui_filter {
        UiFilterPref::Lanczos2 => "lanczos2",
        UiFilterPref::Sharp => "sharp",
        UiFilterPref::Linear => "linear",
        UiFilterPref::Nearest => "nearest",
    };
    let sprite_filter_str = match prefs.sprite_filter {
        SpriteFilterPref::Sharp => "sharp",
        SpriteFilterPref::Linear => "linear",
        SpriteFilterPref::Lanczos2 => "lanczos2",
        SpriteFilterPref::Nearest => "nearest",
    };
    let sampling_str = match prefs.sampling {
        SamplingPref::Software => "software",
        SamplingPref::Linear => "linear",
        SamplingPref::Bicubic => "bicubic",
        SamplingPref::Sharp => "sharp",
    };
    let fog_str = match prefs.fog {
        FogPref::On => "on",
        FogPref::Engine => "engine",
        FogPref::Off => "off",
    };
    let (water_str, water_maps_val) = match prefs.enhanced_water {
        EnhancedWaterPref::Off => ("off", Value::Strs(Vec::new())),
        EnhancedWaterPref::DemoMaps => (
            "enhanced",
            Value::Strs(compute_configured_water_maps(text, None)),
        ),
        EnhancedWaterPref::AllMaps => ("enhanced", Value::Strs(Vec::new())),
    };
    let resolution_scale_val = Value::Int(i64::from(
        resolution_scale_pct.clamp(RESOLUTION_SCALE_MIN, RESOLUTION_SCALE_MAX),
    ));
    let fps_cap_val = match prefs.fps_cap {
        FpsCapPref::Auto => Value::Str("auto".to_owned()),
        FpsCapPref::Fps60 => Value::Int(60),
        FpsCapPref::Fps120 => Value::Int(120),
        FpsCapPref::Fps144 => Value::Int(144),
        FpsCapPref::Fps240 => Value::Int(240),
        FpsCapPref::Off => Value::Str("off".to_owned()),
    };
    let hdr_str = match prefs.hdr {
        HdrPref::Auto => "auto",
        HdrPref::On => "on",
        HdrPref::Off => "off",
    };
    let display_values = [
        ("ui_scale", ui_scale_val),
        ("resolution_scale", resolution_scale_val),
        ("ui_filter", Value::from(ui_filter_str)),
        ("sprite_filter", Value::from(sprite_filter_str)),
        ("sampling", Value::from(sampling_str)),
        (
            "lighting",
            Value::from(if prefs.lighting { "on" } else { "off" }),
        ),
        ("fog", Value::from(fog_str)),
        ("water", Value::from(water_str)),
        ("water_maps", water_maps_val),
        ("detail_textures", Value::from(prefs.detail_textures)),
        ("hd_sprites", Value::from(prefs.hd_sprites)),
        ("detail_shadows", Value::from(prefs.detail_shadows)),
        ("vsync", Value::from(prefs.vsync)),
        ("fps_cap", fps_cap_val),
        ("hdr", Value::from(hdr_str)),
        ("ten_bit", Value::from(prefs.ten_bit)),
    ];

    let tfl_sound_str = match prefs.tfl_sound_rules {
        TflSoundRulesPref::Myth2 => "myth2",
        TflSoundRulesPref::Tfl => "tfl",
    };
    let display_tfl_values = [
        ("smoothing", Value::from(prefs.tfl_smoothing)),
        (
            "sprite_interpolation",
            Value::from(prefs.tfl_sprite_interpolation),
        ),
        ("hover_frames", Value::from(prefs.tfl_hover_frames)),
        ("sound_rules", Value::from(tfl_sound_str)),
    ];

    let display_m3_values = [("ragdolls", Value::from(prefs.m3_ragdolls))];

    let vol = f64::from(prefs.master_volume_pct.min(150)) / 100.0;
    let sound_values = [
        ("volume", Value::Float(vol)),
        ("sound_3d", Value::Bool(audio.sound_3d)),
        ("reverb", Value::from(audio.reverb.as_toml_str())),
    ];

    let menu_art_str = prefs.menu_art.toml_value();
    let cutscene_filter_str = match prefs.cutscene_filter {
        CutsceneFilterPref::Fsr1 => "fsr1",
        CutsceneFilterPref::Sharp => "sharp",
        CutsceneFilterPref::Lanczos2 => "lanczos2",
        CutsceneFilterPref::Linear => "linear",
        CutsceneFilterPref::Nearest => "nearest",
    };
    let status_bar_str = match prefs.tfl_status_bar {
        TflStatusBarPref::Original => "original",
        TflStatusBarPref::FitWidth => "fit_width",
    };
    let selection_str = match prefs.tfl_selection {
        TflSelectionPref::Myth2 => "myth2",
        TflSelectionPref::Tfl => "tfl",
    };
    let interface_values = [
        ("fullscreen", Value::from(prefs.fullscreen)),
        ("control_bar", Value::from(prefs.control_bar)),
        ("menu_art", Value::from(menu_art_str)),
        ("cutscene_filter", Value::from(cutscene_filter_str)),
        ("cutscene_hd", Value::from(prefs.cutscene_hd)),
        ("status_bar", Value::from(status_bar_str)),
        ("selection", Value::from(selection_str)),
    ];

    let out = with_values(text, &["display"], &display_values)?;
    let out = with_values(&out, &["display", "tfl"], &display_tfl_values)?;
    let out = with_values(&out, &["display", "m3"], &display_m3_values)?;
    let out = with_values(&out, &["sound"], &sound_values)?;
    with_values(&out, &["interface"], &interface_values)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfiguredGamePaths {
    pub myth2_data: Option<PathBuf>,
    pub tfl_data: Option<PathBuf>,
    pub myth3_data: Option<PathBuf>,
}

pub fn read_game_paths(text: &str, base_dir: Option<&Path>) -> ConfiguredGamePaths {
    let Ok(doc) = toml_edit::Document::parse(text.to_owned()) else {
        return ConfiguredGamePaths::default();
    };
    let Some(game) = table_at(&doc, &["game"]) else {
        return ConfiguredGamePaths::default();
    };
    let home = home_dir();
    let get_dir = |key: &str| {
        game.get(key)
            .and_then(|i| i.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| expand_game_folder(s, base_dir, home.as_deref()))
    };
    ConfiguredGamePaths {
        myth2_data: get_dir("myth2_data"),
        tfl_data: get_dir("tfl_data"),
        myth3_data: get_dir("myth3_data"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_3d_and_reverb_toml_round_trip() {
        assert_eq!(
            read_sound_audio_prefs(""),
            SoundAudioPrefs {
                sound_3d: true,
                reverb: ReverbPref::Auto,
            }
        );

        let initial = "\
# Player header
[display]
sampling = \"software\"

[sound]
# Keep volume comment
volume = 0.85 # inline volume note
sound_3d = true # inline 3d note
reverb = \"auto\" # inline reverb note
";

        for audio in [
            SoundAudioPrefs {
                sound_3d: true,
                reverb: ReverbPref::Auto,
            },
            SoundAudioPrefs {
                sound_3d: true,
                reverb: ReverbPref::On,
            },
            SoundAudioPrefs {
                sound_3d: true,
                reverb: ReverbPref::Off,
            },
            SoundAudioPrefs {
                sound_3d: false,
                reverb: ReverbPref::On,
            },
            SoundAudioPrefs {
                sound_3d: false,
                reverb: ReverbPref::Off,
            },
        ] {
            let patched = write_sound_audio_prefs(initial, audio).expect("patch sound prefs");
            assert!(patched.contains("# Player header"));
            assert!(patched.contains("# Keep volume comment"));
            assert!(patched.contains("volume = 0.85 # inline volume note"));
            assert!(patched.contains("# inline 3d note"));
            assert!(patched.contains("# inline reverb note"));
            assert_eq!(read_sound_audio_prefs(&patched), audio);
        }

        let prefs = shipped_base_preferences();
        let target = SoundAudioPrefs {
            sound_3d: false,
            reverb: ReverbPref::On,
        };
        let full = write_preferences_with_extras(initial, &prefs, 125, target)
            .expect("write full prefs with audio");
        assert_eq!(read_sound_audio_prefs(&full), target);
        assert_eq!(read_resolution_scale(&full), 125);
        assert_eq!(read_preferences(&full).expect("read back"), prefs);
        assert!(full.contains("sound_3d = false"));
        assert!(full.contains("reverb = \"on\""));
    }

    #[test]
    fn sound_audio_prefs_parses_aliases_and_falls_back_on_invalid() {
        assert_eq!(
            read_sound_audio_prefs("[sound]\nsound_3d = \"off\"\nreverb = \"ON\"\n"),
            SoundAudioPrefs {
                sound_3d: false,
                reverb: ReverbPref::On,
            }
        );
        assert_eq!(
            read_sound_audio_prefs("[sound]\nsound_3d = \"on\"\nreverb = false\n"),
            SoundAudioPrefs {
                sound_3d: true,
                reverb: ReverbPref::Off,
            }
        );
        assert_eq!(
            read_sound_audio_prefs("[sound]\nsound_3d = 123\nreverb = \"cave\"\n"),
            SoundAudioPrefs::default()
        );
    }

    #[test]
    fn menu_art_custom_plugin_round_trips_without_clobbering() {
        let initial = "\
[interface]
fullscreen = true
menu_art = \"Expansive Interface 1024x768\" # custom interface
";
        let prefs = read_preferences(initial).expect("read custom menu_art");
        assert_eq!(
            prefs.menu_art,
            MenuArtPref::Plugin("Expansive Interface 1024x768".to_owned())
        );

        let mut modified = prefs.clone();
        modified.fullscreen = false;
        let patched = write_preferences(initial, &modified).expect("write prefs");
        assert!(patched.contains("menu_art = \"Expansive Interface 1024x768\" # custom interface"));
        assert_eq!(read_preferences(&patched).expect("read back"), modified);

        for art in [
            MenuArtPref::Art800x600,
            MenuArtPref::Stock,
            MenuArtPref::Plugin("Missing Custom Pack".to_owned()),
        ] {
            let mut next = modified.clone();
            next.menu_art = art.clone();
            let written = write_preferences(&patched, &next).expect("write variant");
            assert_eq!(
                read_preferences(&written).expect("read variant").menu_art,
                art
            );
        }

        let blank = "[interface]\nmenu_art = \"   \"\n";
        assert_eq!(
            read_preferences(blank).expect("blank menu_art").menu_art,
            MenuArtPref::Art800x600
        );
    }

    #[test]
    fn m3_ragdolls_parses_switches_and_round_trips_preserving_comments() {
        assert!(!read_preferences("").expect("empty").m3_ragdolls);
        assert!(
            !read_preferences("[display.m3]\n")
                .expect("empty table")
                .m3_ragdolls
        );

        for (raw, expected) in [
            ("true", true),
            ("false", false),
            ("\"on\"", true),
            ("\"off\"", false),
            ("\"true\"", true),
            ("\"false\"", false),
            ("\"ON\"", true),
            ("\"OFF\"", false),
            ("123", false),
            ("\"maybe\"", false),
        ] {
            let text = format!("[display.m3]\nragdolls = {raw}\n");
            assert_eq!(
                read_preferences(&text).expect("parse switch").m3_ragdolls,
                expected,
                "{raw}"
            );
        }

        let initial = "\
# Player header
[display]
sampling = \"software\"

[display.m3]
# Keep Myth III comment
ragdolls = false # inline ragdoll note
";
        let mut prefs = read_preferences(initial).expect("read initial");
        assert!(!prefs.m3_ragdolls);

        prefs.m3_ragdolls = true;
        let enabled = write_preferences(initial, &prefs).expect("write true");
        assert!(enabled.contains("# Player header"));
        assert!(enabled.contains("# Keep Myth III comment"));
        assert!(enabled.contains("ragdolls = true # inline ragdoll note"));
        assert!(read_preferences(&enabled).expect("read true").m3_ragdolls);

        prefs.m3_ragdolls = false;
        let disabled = write_preferences(&enabled, &prefs).expect("write false");
        assert!(disabled.contains("# Keep Myth III comment"));
        assert!(disabled.contains("ragdolls = false # inline ragdoll note"));
        assert!(!read_preferences(&disabled).expect("read false").m3_ragdolls);
    }
}
