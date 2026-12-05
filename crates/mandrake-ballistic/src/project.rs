use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use mandrake_common::FourCC;
use mandrake_tag::TagArchive;
use mandrake_tag::archive_writer::MonolithTag;
use mandrake_tag::header::{SBEntryTag, SBTagHeader};
use mandrake_tag::m3::{
    M3MeshHeader, build_m3_entry_tags_from_tags, build_m3_plugin, collect_m3_dependencies,
    m3_entry_tag_display_name, m3_local_archive, make_m3_entry_tag,
};

use crate::catalog::{TagCatalog, TagKey, TagOrigin};
use crate::defaults::{default_payload_for_group, default_tag_version};

const DEFAULT_PROJECT_NAME: &str = "Untitled Plugin";

fn encode_mac_roman_32(s: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    let encoded = mandrake_common::mac_roman::encode(s);
    let len = encoded.len().min(31);
    out[..len].copy_from_slice(&encoded[..len]);
    out
}

fn new_tag_header(group: FourCC, id: FourCC, name: &str, data_len: usize) -> SBTagHeader {
    SBTagHeader {
        identifier: 0,
        flags: 0,
        tag_type_idx: 0,
        name: encode_mac_roman_32(name),
        tag_type: group,
        tag_id: id,
        tag_data_offset: 0,
        tag_data_size: data_len as i32,
        user_data: 0,
        version: default_tag_version(group),
        destination: 0,
        owner_index: 0,
        signature: SBTagHeader::SIGNATURE,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DependencyCollectSummary {
    pub roots: usize,
    pub total_referenced: usize,
    pub added: Vec<TagKey>,
    pub already_present: usize,
}

#[derive(Clone, Debug)]
pub struct PluginProject {
    pub name: String,
    pub url: String,
    pub path: Option<PathBuf>,
    pub entry_tags: Vec<SBEntryTag>,
    pub tags: Vec<MonolithTag>,
    pub dirty: bool,
}

impl Default for PluginProject {
    fn default() -> Self {
        Self::new_empty()
    }
}

impl PluginProject {
    pub fn new_empty() -> Self {
        Self {
            name: DEFAULT_PROJECT_NAME.to_owned(),
            url: String::new(),
            path: None,
            entry_tags: Vec::new(),
            tags: Vec::new(),
            dirty: false,
        }
    }

    pub fn open_file(path: &Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("Failed to read {}", path.display()))?;
        let archive = TagArchive::from_bytes(bytes)
            .with_context(|| format!("Failed to parse plugin {}", path.display()))?;
        let header = archive.header();
        let name = {
            let decoded = header.name_as_str().trim().to_owned();
            if decoded.is_empty() {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(DEFAULT_PROJECT_NAME)
                    .to_owned()
            } else {
                decoded
            }
        };
        let url = header.description_as_str().trim().to_owned();
        let entry_tags = archive.entry_tags().to_vec();
        let mut tags = Vec::with_capacity(archive.tag_count());
        for entry in archive.list_tags() {
            let data = archive.get_tag_data(entry).with_context(|| {
                format!("Failed to read tag {}:{}", entry.tag_type, entry.tag_id)
            })?;
            tags.push(MonolithTag {
                header: entry.header.clone(),
                data,
            });
        }

        Ok(Self {
            name,
            url,
            path: Some(path.to_path_buf()),
            entry_tags,
            tags,
            dirty: false,
        })
    }

    pub fn serialize_bytes(&self) -> Result<Vec<u8>> {
        let bytes = build_m3_plugin(&self.name, &self.url, &self.tags, &self.entry_tags)?;
        Ok(bytes)
    }

    pub fn save(&mut self) -> Result<PathBuf> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| anyhow!("Project has no file path; use Save As"))?;
        self.save_as(&path)?;
        Ok(path)
    }

    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create directory {}", parent.display()))?;
        }
        if self.name == DEFAULT_PROJECT_NAME
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && !stem.is_empty()
        {
            self.name = stem.to_owned();
        }
        let bytes = self.serialize_bytes()?;
        mandrake_common::desktop::write_replacing(path, &bytes)
            .with_context(|| format!("Failed to write {}", path.display()))?;
        self.path = Some(path.to_path_buf());
        self.dirty = false;
        Ok(())
    }

    pub fn revert(&mut self) -> Result<()> {
        if let Some(path) = self.path.clone() {
            *self = Self::open_file(&path)?;
        } else {
            *self = Self::new_empty();
        }
        Ok(())
    }

    pub fn build_from_local(game_dir: &Path) -> Result<Self> {
        let local = m3_local_archive(game_dir)
            .with_context(|| format!("Failed to read local/ tags in {}", game_dir.display()))?;
        if local.tag_count() == 0 {
            bail!("No loose tags found under {}/local", game_dir.display());
        }
        let mut tags = Vec::with_capacity(local.tag_count());
        for entry in local.list_tags() {
            let data = local.get_tag_data(entry)?;
            tags.push(MonolithTag {
                header: entry.header.clone(),
                data,
            });
        }
        let entry_tags = build_m3_entry_tags_from_tags(&tags);
        Ok(Self {
            name: "Local Plugin".to_owned(),
            url: String::new(),
            path: None,
            entry_tags,
            tags,
            dirty: true,
        })
    }

    pub fn contains(&self, key: TagKey) -> bool {
        self.find_index(key).is_some()
    }

    pub fn find_index(&self, key: TagKey) -> Option<usize> {
        self.tags
            .iter()
            .position(|t| t.header.tag_type == key.group && t.header.tag_id == key.id)
    }

    pub fn get_tag(&self, key: TagKey) -> Option<&MonolithTag> {
        self.find_index(key).and_then(|idx| self.tags.get(idx))
    }

    pub fn replace_tag_data(&mut self, key: TagKey, data: Vec<u8>) -> bool {
        let Some(idx) = self.find_index(key) else {
            return false;
        };
        let tag = &mut self.tags[idx];
        tag.header.tag_data_size = data.len() as i32;
        tag.data = data;
        self.dirty = true;
        true
    }

    pub fn copy_from_catalog(&mut self, catalog: &TagCatalog, key: TagKey) -> Result<bool> {
        if self.contains(key) {
            return Ok(false);
        }
        let tag = catalog.read_monolith_tag(key)?;
        self.tags.push(tag);
        if key.group == FourCC(*b"mesh") {
            self.ensure_entry_tag_for_mesh(key.id);
        }
        self.dirty = true;
        Ok(true)
    }

    pub fn create_tag(&mut self, group: FourCC, id: FourCC, name: &str) -> Result<TagKey> {
        let key = TagKey::new(group, id);
        if self.contains(key) {
            bail!("Plugin already contains tag {key}");
        }
        let trimmed = name.trim();
        let effective_name = if trimmed.is_empty() {
            id.as_str()
        } else {
            trimmed
        };
        let data = default_payload_for_group(group, effective_name)?;
        let header = new_tag_header(group, id, effective_name, data.len());
        self.tags.push(MonolithTag { header, data });
        if group == FourCC(*b"mesh") {
            self.ensure_entry_tag_for_mesh(id);
        }
        self.dirty = true;
        Ok(key)
    }

    pub fn duplicate_tag(
        &mut self,
        catalog: Option<&TagCatalog>,
        source: TagKey,
        new_id: FourCC,
        new_name: &str,
    ) -> Result<TagKey> {
        let target_key = TagKey::new(source.group, new_id);
        if self.contains(target_key) {
            bail!("Plugin already contains tag {target_key}");
        }
        let mut cloned = if let Some(existing) = self.get_tag(source) {
            existing.clone()
        } else if let Some(catalog) = catalog {
            catalog.read_monolith_tag(source)?
        } else {
            bail!("Source tag {source} not found");
        };
        let trimmed = new_name.trim();
        let effective_name = if trimmed.is_empty() {
            new_id.as_str()
        } else {
            trimmed
        };
        cloned.header.tag_id = new_id;
        cloned.header.name = encode_mac_roman_32(effective_name);
        self.tags.push(cloned);
        if source.group == FourCC(*b"mesh") {
            self.ensure_entry_tag_for_mesh(new_id);
        }
        self.dirty = true;
        Ok(target_key)
    }

    pub fn rename_or_reid_tag(
        &mut self,
        key: TagKey,
        new_id: FourCC,
        new_name: &str,
    ) -> Result<TagKey> {
        let idx = self
            .find_index(key)
            .ok_or_else(|| anyhow!("Tag {key} is not in the active plugin"))?;
        let new_key = TagKey::new(key.group, new_id);
        if new_id != key.id && self.contains(new_key) {
            bail!("Plugin already contains tag {new_key}");
        }
        let trimmed = new_name.trim();
        let effective_name = if trimmed.is_empty() {
            new_id.as_str()
        } else {
            trimmed
        };
        let tag = &mut self.tags[idx];
        tag.header.tag_id = new_id;
        tag.header.name = encode_mac_roman_32(effective_name);

        if key.group == FourCC(*b"mesh") {
            for entry in &mut self.entry_tags {
                if entry.tag_id == key.id {
                    entry.tag_id = new_id;
                    entry.internal_name = encode_mac_roman_32(effective_name);
                }
            }
        }
        self.dirty = true;
        Ok(new_key)
    }

    pub fn delete_tag(&mut self, key: TagKey) -> bool {
        let Some(idx) = self.find_index(key) else {
            return false;
        };
        self.tags.remove(idx);
        if key.group == FourCC(*b"mesh") {
            self.entry_tags.retain(|entry| entry.tag_id != key.id);
        }
        self.dirty = true;
        true
    }

    pub fn collect_dependencies(
        &mut self,
        catalog: &TagCatalog,
        roots: Option<&[TagKey]>,
    ) -> Result<DependencyCollectSummary> {
        let root_pairs: Vec<(FourCC, FourCC)> = match roots {
            Some(list) => list.iter().map(|k| (k.group, k.id)).collect(),
            None => self
                .tags
                .iter()
                .map(|t| (t.header.tag_type, t.header.tag_id))
                .collect(),
        };
        if root_pairs.is_empty() {
            return Ok(DependencyCollectSummary::default());
        }

        let effective = self.effective_archive(Some(catalog))?;
        let referenced = collect_m3_dependencies(&effective, &root_pairs);

        let existing: HashSet<TagKey> = self
            .tags
            .iter()
            .map(|t| TagKey::new(t.header.tag_type, t.header.tag_id))
            .collect();

        let mut added = Vec::new();
        let mut already_present = 0usize;

        for (group, id) in &referenced {
            let key = TagKey::new(*group, *id);
            if existing.contains(&key) || self.contains(key) {
                already_present += 1;
                continue;
            }
            if let Ok(tag) = catalog.read_monolith_tag(key) {
                self.tags.push(tag);
                if key.group == FourCC(*b"mesh") {
                    self.ensure_entry_tag_for_mesh(key.id);
                }
                added.push(key);
            }
        }

        if !added.is_empty() {
            self.dirty = true;
        }

        Ok(DependencyCollectSummary {
            roots: root_pairs.len(),
            total_referenced: referenced.len(),
            added,
            already_present,
        })
    }

    pub fn sync_entry_tags_from_meshes(&mut self) {
        let existing_display: HashMap<FourCC, String> = self
            .entry_tags
            .iter()
            .map(|e| (e.tag_id, m3_entry_tag_display_name(e)))
            .collect();

        let mut rebuilt = build_m3_entry_tags_from_tags(&self.tags);
        for entry in &mut rebuilt {
            if let Some(prev_display) = existing_display.get(&entry.tag_id)
                && !prev_display.is_empty()
            {
                let team_count = i32::from_be_bytes([
                    entry.reserved1[0],
                    entry.reserved1[1],
                    entry.reserved1[2],
                    entry.reserved1[3],
                ]);
                let internal = entry.internal_name_as_str().into_owned();
                *entry = make_m3_entry_tag(entry.tag_id, team_count, &internal, prev_display);
            }
        }
        if self.entry_tags != rebuilt {
            self.entry_tags = rebuilt;
            self.dirty = true;
        }
    }

    pub fn upsert_entry_tag(&mut self, entry: SBEntryTag) {
        if let Some(existing) = self
            .entry_tags
            .iter_mut()
            .find(|e| e.tag_id == entry.tag_id)
        {
            *existing = entry;
        } else {
            self.entry_tags.push(entry);
        }
        self.dirty = true;
    }

    pub fn remove_entry_tag(&mut self, index: usize) -> bool {
        if index < self.entry_tags.len() {
            self.entry_tags.remove(index);
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn set_metadata(&mut self, name: String, url: String) {
        if self.name != name || self.url != url {
            self.name = name;
            self.url = url;
            self.dirty = true;
        }
    }

    pub fn effective_archive(&self, catalog: Option<&TagCatalog>) -> Result<TagArchive> {
        match catalog {
            Some(catalog) if self.tags.is_empty() => catalog.build_merged_archive(),
            Some(catalog) => {
                let project_bytes = self.serialize_bytes()?;
                let project_archive = TagArchive::from_bytes(project_bytes)?;
                let base = catalog.build_merged_archive()?;
                Ok(base.with_overrides(vec![project_archive]))
            }
            None => {
                let project_bytes = self.serialize_bytes()?;
                Ok(TagArchive::from_bytes(project_bytes)?)
            }
        }
    }

    pub fn resolve_tag(
        &self,
        catalog: Option<&TagCatalog>,
        key: TagKey,
    ) -> Result<(TagOrigin, SBTagHeader, Vec<u8>)> {
        if let Some(tag) = self.get_tag(key) {
            return Ok((TagOrigin::Project, tag.header.clone(), tag.data.clone()));
        }
        if let Some(catalog) = catalog {
            let entry = catalog
                .get(key)
                .ok_or_else(|| anyhow!("Tag {key} not found"))?;
            let data = catalog.read_tag_bytes(key)?;
            return Ok((entry.origin.clone(), entry.header.clone(), data));
        }
        bail!("Tag {key} not found")
    }

    fn ensure_entry_tag_for_mesh(&mut self, mesh_id: FourCC) {
        if self.entry_tags.iter().any(|e| e.tag_id == mesh_id) {
            return;
        }
        let Some(mesh_tag) = self.get_tag(TagKey::new(FourCC(*b"mesh"), mesh_id)) else {
            return;
        };
        let internal_name = mesh_tag.header.name_as_str().into_owned();
        let team_count = M3MeshHeader::from_bytes(&mesh_tag.data)
            .map(|h| h.starting_locations)
            .unwrap_or(2);
        self.entry_tags.push(make_m3_entry_tag(
            mesh_id,
            team_count,
            &internal_name,
            &internal_name,
        ));
    }
}
