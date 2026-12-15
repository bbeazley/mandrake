use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use mandrake_common::{FourCC, mac_roman};
use mandrake_session::tfl::TflLevelHeader;
use mandrake_tag::archive::TagArchive;
use mandrake_tag::header::SBEntryTag;
use mandrake_tag::mesh_links::{MESH_HEADER_SIZE, MeshLinks, string_list_lines};
use mandrake_tag::tag_files::{engine_tag_files, open_tfl_tags, tfl_tag_files};
use mandrake_tag::tfl::Game;
use mandrake_tag::tfl::loose::loose_archive;
use mandrake_tag::tfl::menus::TflStringList;

use crate::toml_patch::{key_repr, line_number_at, lines_by_header, sorted_headers, table_at};

pub const ALLOWED_PER_MAP_TABLES: [&str; 3] = ["fog", "lighting", "water"];

pub const SHIPPED_DEFAULT_CONF_TOML: &str =
    include_str!("../../mandrake-client/mandrake.default.toml");

const MESH_TAG: FourCC = FourCC(*b"mesh");
const STLI_TAG: FourCC = FourCC(*b"stli");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PerMapGame {
    Myth2,
    Tfl,
}

impl PerMapGame {
    pub const ALL: [Self; 2] = [Self::Myth2, Self::Tfl];

    pub const fn for_game(game: Game) -> Self {
        match game {
            Game::Tfl => Self::Tfl,
            Game::Myth2 | Game::Myth3 => Self::Myth2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Myth2 => "Myth II",
            Self::Tfl => "TFL",
        }
    }

    pub const fn game(self) -> Game {
        match self {
            Self::Myth2 => Game::Myth2,
            Self::Tfl => Game::Tfl,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PerMapBlockKind {
    Fog,
    Lighting,
    Water,
}

impl PerMapBlockKind {
    pub const ALL: [Self; 3] = [Self::Fog, Self::Lighting, Self::Water];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fog => "Fog",
            Self::Lighting => "Lighting",
            Self::Water => "Water",
        }
    }

    pub fn table_path(self, game: PerMapGame, mesh_id: &str) -> Vec<&str> {
        match (self, game) {
            (Self::Fog, PerMapGame::Myth2) => vec!["fog", "map", mesh_id],
            (Self::Fog, PerMapGame::Tfl) => vec!["fog", "tfl", "map", mesh_id],
            (Self::Lighting, PerMapGame::Myth2) => vec!["lighting", "map", mesh_id],
            (Self::Lighting, PerMapGame::Tfl) => vec!["lighting", "tfl", "map", mesh_id],
            (Self::Water, PerMapGame::Myth2) => vec!["water", "map", mesh_id],
            (Self::Water, PerMapGame::Tfl) => vec!["water", "tfl", "map", mesh_id],
        }
    }

    pub fn table_header(self, game: PerMapGame, mesh_id: &str) -> String {
        let parts: Vec<String> = self
            .table_path(game, mesh_id)
            .into_iter()
            .map(key_repr)
            .collect();
        format!("[{}]", parts.join("."))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapEntry {
    pub mesh_id: String,
    pub name: String,
}

impl MapEntry {
    pub fn display_label(&self) -> String {
        if self.name.is_empty() {
            self.mesh_id.clone()
        } else {
            format!("{} ({})", self.name, self.mesh_id)
        }
    }

    pub fn comment_header(&self, game: PerMapGame) -> String {
        let name = if self.name.is_empty() {
            self.mesh_id.as_str()
        } else {
            self.name.as_str()
        };
        format!("# {}: {name}", game.label())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppendBlockResult {
    Appended(String),
    Duplicate { header: String },
}

struct PendingMapScan {
    generation: u64,
    game_dir: Option<PathBuf>,
    rx: Receiver<Vec<MapEntry>>,
}

struct MapCatalogSlot {
    game: PerMapGame,
    generation: u64,
    cached: Option<(Option<PathBuf>, Vec<MapEntry>)>,
    pending: Option<PendingMapScan>,
    fallback: Vec<MapEntry>,
}

impl MapCatalogSlot {
    fn new(game: PerMapGame) -> Self {
        Self {
            game,
            generation: 0,
            cached: None,
            pending: None,
            fallback: fallback_maps(game),
        }
    }

    fn poll(&mut self, ctx: Option<&egui::Context>) -> bool {
        let Some(pending) = &self.pending else {
            return false;
        };
        match pending.rx.try_recv() {
            Ok(entries) => {
                let pending = self.pending.take().expect("pending map scan present");
                if pending.generation == self.generation {
                    self.cached = Some((pending.game_dir, entries));
                }
                false
            }
            Err(TryRecvError::Empty) => {
                if let Some(c) = ctx {
                    c.request_repaint();
                }
                true
            }
            Err(TryRecvError::Disconnected) => {
                self.pending = None;
                false
            }
        }
    }

    fn ensure(
        &mut self,
        game_dir: Option<&Path>,
        ctx: Option<&egui::Context>,
    ) -> (&[MapEntry], bool) {
        let requested = game_dir.map(Path::to_path_buf);
        if requested.is_none() {
            if self
                .cached
                .as_ref()
                .is_none_or(|(cached_dir, _)| cached_dir.is_some())
            {
                self.generation = self.generation.wrapping_add(1);
                self.pending = None;
                self.cached = Some((None, fallback_maps(self.game)));
            }
            return (&self.cached.as_ref().expect("fallback cached").1, false);
        }

        if let Some((cached_dir, entries)) = &self.cached
            && cached_dir == &requested
        {
            return (entries, false);
        }

        let already_scanning = self
            .pending
            .as_ref()
            .is_some_and(|p| p.game_dir == requested && p.generation == self.generation);
        if !already_scanning {
            self.generation = self.generation.wrapping_add(1);
            let generation = self.generation;
            let game = self.game;
            let scan_dir = requested.clone();
            let repaint_ctx = ctx.cloned();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let entries = enumerate_maps(game, scan_dir.as_deref());
                let _ = tx.send(entries);
                if let Some(c) = repaint_ctx {
                    c.request_repaint();
                }
            });
            self.pending = Some(PendingMapScan {
                generation,
                game_dir: requested,
                rx,
            });
        }
        (&self.fallback, true)
    }

    fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.cached = None;
        self.pending = None;
    }
}

pub struct MapCatalogCache {
    myth2: MapCatalogSlot,
    tfl: MapCatalogSlot,
}

impl Default for MapCatalogCache {
    fn default() -> Self {
        Self {
            myth2: MapCatalogSlot::new(PerMapGame::Myth2),
            tfl: MapCatalogSlot::new(PerMapGame::Tfl),
        }
    }
}

impl MapCatalogCache {
    pub fn ensure_maps(
        &mut self,
        game: PerMapGame,
        game_dir: Option<&Path>,
        ctx: Option<&egui::Context>,
    ) -> (&[MapEntry], bool) {
        match game {
            PerMapGame::Myth2 => self.myth2.ensure(game_dir, ctx),
            PerMapGame::Tfl => self.tfl.ensure(game_dir, ctx),
        }
    }

    pub fn poll(&mut self, ctx: Option<&egui::Context>) -> bool {
        let m2_busy = self.myth2.poll(ctx);
        let tfl_busy = self.tfl.poll(ctx);
        m2_busy || tfl_busy
    }

    pub fn is_scanning(&self, game: PerMapGame) -> bool {
        match game {
            PerMapGame::Myth2 => self.myth2.pending.is_some(),
            PerMapGame::Tfl => self.tfl.pending.is_some(),
        }
    }

    pub fn clear(&mut self) {
        self.myth2.clear();
        self.tfl.clear();
    }
}

pub fn fallback_maps(game: PerMapGame) -> Vec<MapEntry> {
    let pairs: &[(&str, &str)] = match game {
        PerMapGame::Myth2 => &[
            ("11an", "Through the Ermine"),
            ("12mp", "The Stair of Grief"),
            ("13td", "The Deceiver"),
            ("19it", "The Summoner"),
            ("20sc", "A Murder of Crows"),
            ("84fd", "Fen (Dark)"),
            ("85tl", "Last Stand at Tarn"),
            ("85tn", "Tarn"),
            ("89sn", "Dead of Winter"),
            ("cr01", "Salvation"),
            ("sg10", "Culture Shock"),
        ],
        PerMapGame::Tfl => &[
            ("03di", "The Siege of Madrigal"),
            ("2mll", "Across the Gjol"),
            ("3mll", "The Road North"),
            ("balo", "07 Bagrada"),
        ],
    };
    let mut entries: Vec<MapEntry> = pairs
        .iter()
        .map(|&(id, name)| MapEntry {
            mesh_id: id.to_owned(),
            name: name.to_owned(),
        })
        .collect();
    sort_map_entries(&mut entries);
    entries
}

pub fn enumerate_maps(game: PerMapGame, game_dir: Option<&Path>) -> Vec<MapEntry> {
    let Some(dir) = game_dir.filter(|p| p.is_dir()) else {
        return fallback_maps(game);
    };
    let entries = match game {
        PerMapGame::Myth2 => enumerate_myth2_maps(dir),
        PerMapGame::Tfl => enumerate_tfl_maps(dir),
    };
    if entries.is_empty() {
        fallback_maps(game)
    } else {
        entries
    }
}

fn sort_map_entries(entries: &mut [MapEntry]) {
    entries.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| {
                a.mesh_id
                    .to_ascii_lowercase()
                    .cmp(&b.mesh_id.to_ascii_lowercase())
            })
    });
}

fn valid_mesh_id(id: FourCC) -> Option<String> {
    let bytes = id.0;
    if !bytes.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
        return None;
    }
    let s = std::str::from_utf8(&bytes).ok()?;
    if s.trim().is_empty() {
        return None;
    }
    Some(s.to_owned())
}

fn clean_map_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else if !ch.is_control() {
            let is_space = ch == ' ';
            if !(is_space && prev_space) {
                out.push(ch);
            }
            prev_space = is_space;
        }
    }
    out.trim().to_owned()
}

fn record_map_candidate(
    found: &mut BTreeMap<String, (String, u8)>,
    mesh_id: String,
    raw_name: &str,
    quality: u8,
) {
    let cleaned = clean_map_name(raw_name);
    let effective_quality = if cleaned.is_empty() { 0 } else { quality };
    match found.get_mut(&mesh_id) {
        Some((existing_name, existing_quality)) => {
            if effective_quality > *existing_quality
                || (effective_quality == *existing_quality
                    && existing_name.is_empty()
                    && !cleaned.is_empty())
            {
                *existing_name = cleaned;
                *existing_quality = effective_quality;
            }
        }
        None => {
            found.insert(mesh_id, (cleaned, effective_quality));
        }
    }
}

fn entry_tag_display_name(entry: &SBEntryTag) -> String {
    let mut buf = Vec::with_capacity(64);
    buf.extend_from_slice(&entry.display_name);
    buf.extend_from_slice(&entry.description);
    buf.truncate(63);
    mac_roman::decode_c(&buf)
}

fn myth2_mesh_stli_name(
    archive: &TagArchive,
    entry: &mandrake_tag::archive::TagEntry,
) -> Option<String> {
    let header = archive.read_tag_prefix(entry, MESH_HEADER_SIZE).ok()?;
    let links = MeshLinks::from_header(&header)?;
    let stli_id = links.strings?;
    let stli_entry = archive.find_tag_by_id(STLI_TAG, stli_id)?;
    let data = archive.get_tag_data(stli_entry).ok()?;
    let first = string_list_lines(&data).into_iter().next()?;
    let decoded = clean_map_name(&mac_roman::decode(&first));
    (!decoded.is_empty()).then_some(decoded)
}

fn collect_dir_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = read_dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    paths.sort();
    paths
}

fn enumerate_myth2_maps(game_dir: &Path) -> Vec<MapEntry> {
    let vfs = mandrake_common::game_vfs();
    let mut archive_paths = Vec::new();
    let mut seen_paths = HashSet::new();

    for path in engine_tag_files(game_dir, &[]).paths {
        if seen_paths.insert(path.clone()) {
            archive_paths.push(path);
        }
    }
    for sub in ["tags", "plugins"] {
        for path in collect_dir_files(&game_dir.join(sub)) {
            if seen_paths.insert(path.clone()) {
                archive_paths.push(path);
            }
        }
    }

    let mut found: BTreeMap<String, (String, u8)> = BTreeMap::new();
    for path in archive_paths {
        let Ok(archive) = TagArchive::open_lazy(vfs, &path.to_string_lossy()) else {
            continue;
        };
        for entry in archive.entry_tags() {
            if archive.find_tag_by_id(MESH_TAG, entry.tag_id).is_none() {
                continue;
            }
            let Some(mesh_id) = valid_mesh_id(entry.tag_id) else {
                continue;
            };
            let display = entry_tag_display_name(entry);
            record_map_candidate(&mut found, mesh_id, &display, 3);
        }
        for tag in archive.list_tags() {
            if tag.tag_type != MESH_TAG {
                continue;
            }
            let Some(mesh_id) = valid_mesh_id(tag.tag_id) else {
                continue;
            };
            let current_quality = found.get(&mesh_id).map_or(0, |(_, q)| *q);
            if current_quality < 2
                && let Some(stli_name) = myth2_mesh_stli_name(&archive, tag)
            {
                record_map_candidate(&mut found, mesh_id.clone(), &stli_name, 2);
            }
            record_map_candidate(&mut found, mesh_id, &tag.name, 1);
        }
    }

    finalize_map_entries(found)
}

fn tfl_mesh_stli_name(
    archive: &TagArchive,
    entry: &mandrake_tag::archive::TagEntry,
) -> Option<String> {
    let prefix = archive.read_tag_prefix(entry, 0x110).ok()?;
    let header = TflLevelHeader::from_mesh(&prefix)?;
    let stli_id = header.names?;
    let stli_entry = archive.find_tag_by_id(STLI_TAG, stli_id)?;
    let data = archive.get_tag_data(stli_entry).ok()?;
    let version = stli_entry.header.version as u16;
    let first_bytes = if let Ok(list) = TflStringList::from_tag(stli_id, version, &data) {
        (!list.is_empty()).then(|| list.get(0).to_vec())
    } else {
        string_list_lines(&data).into_iter().next()
    }?;
    let decoded = clean_map_name(&mac_roman::decode(&first_bytes));
    (!decoded.is_empty()).then_some(decoded)
}

fn collect_tfl_archive_maps(archive: &TagArchive, found: &mut BTreeMap<String, (String, u8)>) {
    for tag in archive.list_tags() {
        if tag.tag_type != MESH_TAG {
            continue;
        }
        let Some(mesh_id) = valid_mesh_id(tag.tag_id) else {
            continue;
        };
        let current_quality = found.get(&mesh_id).map_or(0, |(_, q)| *q);
        if current_quality < 2
            && let Some(stli_name) = tfl_mesh_stli_name(archive, tag)
        {
            record_map_candidate(found, mesh_id.clone(), &stli_name, 2);
        }
        record_map_candidate(found, mesh_id, &tag.name, 1);
    }
}

fn enumerate_tfl_maps(game_dir: &Path) -> Vec<MapEntry> {
    let mut found: BTreeMap<String, (String, u8)> = BTreeMap::new();
    if let Ok(archive) = open_tfl_tags(game_dir) {
        collect_tfl_archive_maps(&archive, &mut found);
    } else {
        let vfs = mandrake_common::game_vfs();
        for gor_path in tfl_tag_files(game_dir) {
            if let Ok(archive) = TagArchive::open_lazy(vfs, &gor_path.to_string_lossy()) {
                collect_tfl_archive_maps(&archive, &mut found);
            }
        }
        if let Ok(local) = loose_archive(&game_dir.join("tags").join("Local")) {
            collect_tfl_archive_maps(&local, &mut found);
        }
    }
    finalize_map_entries(found)
}

fn finalize_map_entries(found: BTreeMap<String, (String, u8)>) -> Vec<MapEntry> {
    let mut entries: Vec<MapEntry> = found
        .into_iter()
        .map(|(mesh_id, (name, _))| {
            let final_name = if name.is_empty() {
                mesh_id.clone()
            } else {
                name
            };
            MapEntry {
                mesh_id,
                name: final_name,
            }
        })
        .collect();
    sort_map_entries(&mut entries);
    entries
}

pub fn has_map_block(
    per_map_toml: &str,
    game: PerMapGame,
    kind: PerMapBlockKind,
    mesh_id: &str,
) -> bool {
    let path = kind.table_path(game, mesh_id);
    if let Ok(doc) = toml_edit::Document::parse(per_map_toml.to_owned()) {
        return table_at(&doc, &path).is_some();
    }
    let target_header = kind.table_header(game, mesh_id);
    per_map_toml
        .lines()
        .any(|line| line.trim() == target_header)
}

fn extract_table_kv_lines(
    src: &str,
    doc: &toml_edit::Document<String>,
    path: &[&str],
) -> Option<String> {
    let table = table_at(doc, path)?;
    let mut lines = Vec::new();
    for (k, item) in table.iter() {
        if let Some(val) = item.as_value()
            && let Some(span) = val.span()
            && let Some(raw_val) = src.get(span)
        {
            lines.push(format!("{} = {}", key_repr(k), raw_val.trim()));
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn default_block_body(
    src: &str,
    doc: Option<&toml_edit::Document<String>>,
    kind: PerMapBlockKind,
) -> String {
    match kind {
        PerMapBlockKind::Fog => doc
            .and_then(|d| extract_table_kv_lines(src, d, &["fog", "default"]))
            .unwrap_or_else(|| {
                "opacity = 0.5\n\
falloff = 0.25\n\
base = 0.0\n\
patchiness = 0.7\n\
patch_size = 6.0\n\
speed = 0.35\n\
coverage = 0.5\n\
softness = 0.5"
                    .to_owned()
            }),
        PerMapBlockKind::Lighting => "\
darkness = 0.8
ambient_color = [0.55, 0.65, 0.80]
light_intensity = 0.65
# Optional directional sun & shadows:
# sun_elevation = 35.0
# sun_azimuth = -135.0
# sun_color = [1.0, 0.92, 0.78]
# sun_intensity = 0.65
# sun_shadow_strength = 0.50
# sun_softness = 1.0"
            .to_owned(),
        PerMapBlockKind::Water => "\
color_mode = \"map\"
color_scale = 1.0
turbidity = 1.0
dissolved_absorption = [0.0, 0.0, 0.0]
backscatter_ratio = 0.019"
            .to_owned(),
    }
}

pub fn generate_map_block(game: PerMapGame, kind: PerMapBlockKind, map: &MapEntry) -> String {
    let comment = map.comment_header(game);
    let header = kind.table_header(game, &map.mesh_id);
    let path = kind.table_path(game, &map.mesh_id);
    let doc = toml_edit::Document::parse(SHIPPED_DEFAULT_CONF_TOML.to_owned()).ok();
    let body = doc
        .as_ref()
        .and_then(|d| extract_table_kv_lines(SHIPPED_DEFAULT_CONF_TOML, d, &path))
        .unwrap_or_else(|| default_block_body(SHIPPED_DEFAULT_CONF_TOML, doc.as_ref(), kind));
    format!("{comment}\n{header}\n{body}")
}

pub fn append_map_block(
    existing: &str,
    game: PerMapGame,
    kind: PerMapBlockKind,
    map: &MapEntry,
) -> AppendBlockResult {
    if has_map_block(existing, game, kind, &map.mesh_id) {
        return AppendBlockResult::Duplicate {
            header: kind.table_header(game, &map.mesh_id),
        };
    }
    let block = generate_map_block(game, kind, map);
    let trimmed = existing.trim_end_matches(['\r', '\n']);
    let next = if trimmed.is_empty() {
        block
    } else {
        format!("{trimmed}\n\n{block}")
    };
    AppendBlockResult::Appended(next)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PerMapError {
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for PerMapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(f, "Line {line}: {}", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

fn is_allowed_root(name: &str) -> bool {
    ALLOWED_PER_MAP_TABLES.contains(&name)
}

fn classify_per_map_lines<'a>(
    full_toml: &'a str,
    doc: &toml_edit::Document<String>,
) -> Vec<(&'a str, bool)> {
    let found = sorted_headers(doc.as_table());
    let raw: Vec<(&str, bool, bool)> = lines_by_header(full_toml, &found)
        .map(|(line, header, own)| {
            let is_pm = header
                .and_then(|h| h.path.first())
                .is_some_and(|root| is_allowed_root(root));
            (line, is_pm, own)
        })
        .collect();
    let mut flags: Vec<bool> = raw.iter().map(|&(_, is_pm, _)| is_pm).collect();
    for i in 0..raw.len() {
        if raw[i].2 {
            let target = flags[i];
            let mut j = i;
            while j > 0 {
                j -= 1;
                if raw[j].2 || !raw[j].0.trim_start().starts_with('#') {
                    break;
                }
                flags[j] = target;
            }
        }
    }
    raw.into_iter()
        .zip(flags)
        .map(|((line, _, _), is_pm)| (line, is_pm))
        .collect()
}

pub fn extract_per_map_toml(full_toml: &str) -> String {
    let Ok(doc) = toml_edit::Document::parse(full_toml.to_owned()) else {
        return String::new();
    };
    let mut out = String::new();
    for (line, is_pm) in classify_per_map_lines(full_toml, &doc) {
        if is_pm {
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out.trim_matches(['\r', '\n']).to_owned()
}

pub fn validate_per_map_toml(snippet: &str) -> Result<(), PerMapError> {
    if snippet.trim().is_empty() {
        return Ok(());
    }
    let doc = toml_edit::Document::parse(snippet.to_owned()).map_err(|e| PerMapError {
        line: e.span().map(|r| line_number_at(snippet, r.start)),
        message: format!("TOML syntax error: {}", e.message().trim()),
    })?;
    for (key, item) in doc.as_table().iter() {
        let span = doc
            .as_table()
            .get_key_value(key)
            .and_then(|(k, _)| k.span())
            .or_else(|| item.span());
        let line = span.map(|r| line_number_at(snippet, r.start));
        if !is_allowed_root(key) {
            return Err(PerMapError {
                line,
                message: format!(
                    "Only [fog], [lighting], and [water] tables are allowed here (found `{key}`)"
                ),
            });
        }
        if !item.is_table() {
            return Err(PerMapError {
                line,
                message: format!("`{key}` must be a table (e.g. [{key}] or [{key}.map.<tag>])"),
            });
        }
    }
    Ok(())
}

pub fn merge_per_map_toml(full_toml: &str, per_map_snippet: &str) -> Result<String, PerMapError> {
    validate_per_map_toml(per_map_snippet)?;
    let doc = toml_edit::Document::parse(full_toml.to_owned()).map_err(|e| PerMapError {
        line: e.span().map(|r| line_number_at(full_toml, r.start)),
        message: format!("Preset file has invalid TOML: {}", e.message().trim()),
    })?;
    let mut rest = String::new();
    for (line, is_pm) in classify_per_map_lines(full_toml, &doc) {
        if !is_pm {
            rest.push_str(line);
        }
    }

    let trimmed_rest = rest.trim_end_matches(['\r', '\n']);
    let trimmed_snippet = per_map_snippet.trim();
    let merged = match (trimmed_rest.is_empty(), trimmed_snippet.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("{trimmed_rest}\n"),
        (true, false) => format!("{trimmed_snippet}\n"),
        (false, false) => format!("{trimmed_rest}\n\n{trimmed_snippet}\n"),
    };

    toml_edit::Document::parse(merged.clone()).map_err(|e| PerMapError {
        line: e.span().map(|r| line_number_at(&merged, r.start)),
        message: format!("Merged TOML is invalid: {}", e.message().trim()),
    })?;
    Ok(merged)
}

pub fn shipped_per_map_defaults() -> String {
    extract_per_map_toml(SHIPPED_DEFAULT_CONF_TOML)
}
