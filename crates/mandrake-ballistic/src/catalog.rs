use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use mandrake_common::{FourCC, SeekableRead, VirtualFileSystem};
use mandrake_tag::TagArchive;
use mandrake_tag::archive_writer::{MonolithTag, write_monolith};
use mandrake_tag::header::{SBEntryTag, SBMonoHeader, SBTagHeader, encode_c_string};
use mandrake_tag::m3::{
    M3_PATCH_ARCHIVE, M3PluginInfo, m3_ballistic_plugin, m3_installed_plugins, m3_local_archive,
    m3_tag_files,
};

use crate::defaults::group_display_name;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TagKey {
    pub group: FourCC,
    pub id: FourCC,
}

impl TagKey {
    pub const fn new(group: FourCC, id: FourCC) -> Self {
        Self { group, id }
    }
}

impl fmt::Display for TagKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.group, self.id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TagOrigin {
    Base(String),
    Patch(String),
    Plugin(String),
    Local,
    Project,
}

impl TagOrigin {
    pub fn short_label(&self) -> &str {
        match self {
            Self::Base(_) => "Base",
            Self::Patch(_) => "Patch",
            Self::Plugin(_) => "Plugin",
            Self::Local => "Local",
            Self::Project => "Project",
        }
    }

    pub fn display_label(&self) -> String {
        match self {
            Self::Base(name) => format!("Base ({name})"),
            Self::Patch(name) => format!("Patch ({name})"),
            Self::Plugin(name) => format!("Plugin ({name})"),
            Self::Local => "Local (local/)".to_owned(),
            Self::Project => "Active Plugin".to_owned(),
        }
    }

    pub fn is_read_only(&self) -> bool {
        !matches!(self, Self::Project)
    }
}

#[derive(Clone, Debug)]
pub struct CatalogTagEntry {
    pub key: TagKey,
    pub name: String,
    pub size: u32,
    pub origin: TagOrigin,
    pub header: SBTagHeader,
    layer_index: usize,
    entry_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateOccurrence {
    pub origin: TagOrigin,
    pub name: String,
    pub size: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateRecord {
    pub key: TagKey,
    pub occurrences: Vec<DuplicateOccurrence>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupSummary {
    pub group: FourCC,
    pub label: &'static str,
    pub count: usize,
}

struct CachedLayerReader {
    vfs: &'static dyn VirtualFileSystem,
    path: String,
    dir_prefix: Arc<[u8]>,
    file_len: u64,
    pos: u64,
    keep_open: bool,
    reader: Option<Box<dyn SeekableRead + Send>>,
}

impl CachedLayerReader {
    fn new(
        vfs: &'static dyn VirtualFileSystem,
        path: String,
        dir_prefix: Arc<[u8]>,
        file_len: u64,
        keep_open: bool,
    ) -> Self {
        Self {
            vfs,
            path,
            dir_prefix,
            file_len,
            pos: 0,
            keep_open,
            reader: None,
        }
    }
}

impl Read for CachedLayerReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.file_len {
            return Ok(0);
        }
        let prefix_len = self.dir_prefix.len() as u64;
        if self.pos < prefix_len {
            let start = self.pos as usize;
            let avail = (self.dir_prefix.len() - start).min(buf.len());
            buf[..avail].copy_from_slice(&self.dir_prefix[start..start + avail]);
            self.pos += avail as u64;
            return Ok(avail);
        }
        if self.keep_open {
            if self.reader.is_none() {
                let opened = self
                    .vfs
                    .open_reader(&self.path)
                    .map_err(|e| io::Error::other(e.to_string()))?;
                self.reader = Some(opened);
            }
            let reader = self.reader.as_mut().expect("reader initialized");
            reader.seek(SeekFrom::Start(self.pos))?;
            let n = reader.read(buf)?;
            self.pos += n as u64;
            Ok(n)
        } else {
            let mut reader = self
                .vfs
                .open_reader(&self.path)
                .map_err(|e| io::Error::other(e.to_string()))?;
            reader.seek(SeekFrom::Start(self.pos))?;
            let n = reader.read(buf)?;
            self.pos += n as u64;
            Ok(n)
        }
    }
}

impl Seek for CachedLayerReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(off) => self.file_len.checked_add_signed(off),
            SeekFrom::Current(off) => self.pos.checked_add_signed(off),
        }
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start of file"))?;
        self.pos = next;
        Ok(self.pos)
    }
}

enum CachedLayerSource {
    Disk {
        vfs: &'static dyn VirtualFileSystem,
        path: String,
        dir_prefix: Arc<[u8]>,
        file_len: u64,
    },
    Memory(Arc<[u8]>),
    FallbackPath {
        vfs: &'static dyn VirtualFileSystem,
        path: String,
    },
}

impl CachedLayerSource {
    fn load_disk(vfs: &'static dyn VirtualFileSystem, path: &Path) -> Result<(Self, TagArchive)> {
        let path_str = path.to_string_lossy().into_owned();
        let mut reader = vfs
            .open_reader(&path_str)
            .with_context(|| format!("Failed to open {}", path.display()))?;
        let file_len = reader
            .seek(SeekFrom::End(0))
            .with_context(|| format!("Failed to stat {}", path.display()))?;
        reader.seek(SeekFrom::Start(0))?;

        if let Ok(header) = SBMonoHeader::read(&mut reader)
            && (header.signature == SBMonoHeader::SIG_DNG2
                || header.signature == SBMonoHeader::SIG_MTH2)
            && let Some(dir_len) = usize::from(header.entry_tag_count)
                .checked_mul(SBEntryTag::SIZE)
                .and_then(|n| n.checked_add(SBMonoHeader::SIZE))
                .and_then(|n| {
                    usize::from(header.tag_list_count)
                        .checked_mul(SBTagHeader::SIZE)
                        .and_then(|m| n.checked_add(m))
                })
            && (dir_len as u64) <= file_len
        {
            reader.seek(SeekFrom::Start(0))?;
            let mut prefix = vec![0u8; dir_len];
            reader
                .read_exact(&mut prefix)
                .with_context(|| format!("Failed to read directory of {}", path.display()))?;
            drop(reader);
            let source = Self::Disk {
                vfs,
                path: path_str,
                dir_prefix: Arc::from(prefix),
                file_len,
            };
            let archive = source
                .open_archive(false)
                .with_context(|| format!("Failed to parse {}", path.display()))?;
            return Ok((source, archive));
        }

        drop(reader);
        let archive = TagArchive::open_lazy(vfs, &path_str)
            .with_context(|| format!("Failed to open {}", path.display()))?;
        Ok((
            Self::FallbackPath {
                vfs,
                path: path_str,
            },
            archive,
        ))
    }

    fn from_in_memory_archive(archive: &TagArchive) -> Result<Self> {
        let mut tags = Vec::with_capacity(archive.tag_count());
        for entry in archive.list_tags() {
            let data = archive.get_tag_data(entry)?;
            tags.push(MonolithTag {
                header: entry.header.clone(),
                data,
            });
        }
        let mono_header = SBMonoHeader {
            r#type: 0,
            version: 0,
            name: encode_c_string("local"),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 0,
            checksum: [0; 4],
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_DNG2,
        };
        let bytes = write_monolith(&mono_header, &[], &tags)?;
        Ok(Self::Memory(Arc::from(bytes)))
    }

    fn open_archive(&self, keep_open: bool) -> Result<TagArchive> {
        match self {
            Self::Disk {
                vfs,
                path,
                dir_prefix,
                file_len,
            } => {
                let reader = CachedLayerReader::new(
                    *vfs,
                    path.clone(),
                    Arc::clone(dir_prefix),
                    *file_len,
                    keep_open,
                );
                Ok(TagArchive::from_reader(Box::new(reader))?)
            }
            Self::Memory(bytes) => Ok(TagArchive::from_reader(Box::new(Cursor::new(Arc::clone(
                bytes,
            ))))?),
            Self::FallbackPath { vfs, path } => Ok(TagArchive::open_lazy(*vfs, path)?),
        }
    }
}

struct CatalogLayer {
    origin: TagOrigin,
    source: CachedLayerSource,
    archive: TagArchive,
}

pub struct TagCatalog {
    game_dir: PathBuf,
    layers: Vec<CatalogLayer>,
    entries: BTreeMap<TagKey, CatalogTagEntry>,
    duplicates: Vec<DuplicateRecord>,
    ballistic_plugin: Option<M3PluginInfo>,
    installed_plugins: Vec<M3PluginInfo>,
    warnings: Vec<String>,
}

impl TagCatalog {
    pub fn load(game_dir: &Path) -> Result<Self> {
        let vfs = mandrake_common::game_vfs();
        let mut layers = Vec::new();
        let mut warnings = Vec::new();

        let base_and_patch = m3_tag_files(game_dir);
        if base_and_patch.is_empty() {
            return Err(anyhow!(
                "No Myth III monolith archives found in {}",
                game_dir.display()
            ));
        }

        for path in base_and_patch {
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("archive.tag")
                .to_owned();
            let origin = if file_name.eq_ignore_ascii_case(M3_PATCH_ARCHIVE) {
                TagOrigin::Patch(file_name)
            } else {
                TagOrigin::Base(file_name)
            };
            let (source, archive) = CachedLayerSource::load_disk(vfs, &path)?;
            layers.push(CatalogLayer {
                origin,
                source,
                archive,
            });
        }

        let installed_plugins = m3_installed_plugins(game_dir);
        for plugin in &installed_plugins {
            match CachedLayerSource::load_disk(vfs, &plugin.path) {
                Ok((source, archive)) => layers.push(CatalogLayer {
                    origin: TagOrigin::Plugin(plugin.file_name.clone()),
                    source,
                    archive,
                }),
                Err(e) => warnings.push(format!("Skipped plugin {}: {e}", plugin.file_name)),
            }
        }

        match m3_local_archive(game_dir) {
            Ok(local) if local.tag_count() > 0 => {
                match CachedLayerSource::from_in_memory_archive(&local) {
                    Ok(source) => layers.push(CatalogLayer {
                        origin: TagOrigin::Local,
                        source,
                        archive: local,
                    }),
                    Err(e) => warnings.push(format!("Failed to cache local/ loose tags: {e}")),
                }
            }
            Ok(_) => {}
            Err(e) => warnings.push(format!("Failed to load local/ loose tags: {e}")),
        }

        let ballistic_plugin = m3_ballistic_plugin(game_dir);

        let mut entries: BTreeMap<TagKey, CatalogTagEntry> = BTreeMap::new();
        let mut all_occurrences: BTreeMap<TagKey, Vec<DuplicateOccurrence>> = BTreeMap::new();

        for (layer_index, layer) in layers.iter().enumerate() {
            for (entry_index, tag) in layer.archive.list_tags().iter().enumerate() {
                let key = TagKey::new(tag.tag_type, tag.tag_id);
                all_occurrences
                    .entry(key)
                    .or_default()
                    .push(DuplicateOccurrence {
                        origin: layer.origin.clone(),
                        name: tag.name.clone(),
                        size: tag.size,
                    });
                entries.insert(
                    key,
                    CatalogTagEntry {
                        key,
                        name: tag.name.clone(),
                        size: tag.size,
                        origin: layer.origin.clone(),
                        header: tag.header.clone(),
                        layer_index,
                        entry_index,
                    },
                );
            }
        }

        let duplicates = all_occurrences
            .into_iter()
            .filter_map(|(key, occurrences)| {
                (occurrences.len() > 1).then_some(DuplicateRecord { key, occurrences })
            })
            .collect();

        Ok(Self {
            game_dir: game_dir.to_path_buf(),
            layers,
            entries,
            duplicates,
            ballistic_plugin,
            installed_plugins,
            warnings,
        })
    }

    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    pub fn total_tags(&self) -> usize {
        self.entries.len()
    }

    pub fn ballistic_plugin(&self) -> Option<&M3PluginInfo> {
        self.ballistic_plugin.as_ref()
    }

    pub fn installed_plugins(&self) -> &[M3PluginInfo] {
        &self.installed_plugins
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn find_duplicates(&self) -> &[DuplicateRecord] {
        &self.duplicates
    }

    pub fn get(&self, key: TagKey) -> Option<&CatalogTagEntry> {
        self.entries.get(&key)
    }

    pub fn groups(&self) -> Vec<GroupSummary> {
        let mut counts: HashMap<FourCC, usize> = HashMap::new();
        for key in self.entries.keys() {
            *counts.entry(key.group).or_insert(0) += 1;
        }
        let mut groups: Vec<GroupSummary> = counts
            .into_iter()
            .map(|(group, count)| GroupSummary {
                group,
                label: group_display_name(group),
                count,
            })
            .collect();
        groups.sort_by(|a, b| a.group.as_bytes().cmp(b.group.as_bytes()));
        groups
    }

    pub fn tags_in_group(&self, group: FourCC) -> Vec<&CatalogTagEntry> {
        let mut tags: Vec<&CatalogTagEntry> = self
            .entries
            .values()
            .filter(|e| e.key.group == group)
            .collect();
        sort_catalog_entries(&mut tags);
        tags
    }

    pub fn filter_tags(
        &self,
        query: &str,
        group_filter: Option<FourCC>,
        origin_filter: Option<OriginFilter>,
    ) -> Vec<&CatalogTagEntry> {
        let needle = query.trim().to_ascii_lowercase();
        let mut tags: Vec<&CatalogTagEntry> = self
            .entries
            .values()
            .filter(|entry| {
                if let Some(group) = group_filter
                    && entry.key.group != group
                {
                    return false;
                }
                if let Some(filter) = origin_filter
                    && !filter.matches(&entry.origin)
                {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                entry.name.to_ascii_lowercase().contains(&needle)
                    || entry.key.id.as_str().to_ascii_lowercase().contains(&needle)
                    || entry
                        .key
                        .group
                        .as_str()
                        .to_ascii_lowercase()
                        .contains(&needle)
            })
            .collect();
        sort_catalog_entries(&mut tags);
        tags
    }

    pub fn read_tag_bytes(&self, key: TagKey) -> Result<Vec<u8>> {
        let entry = self
            .entries
            .get(&key)
            .ok_or_else(|| anyhow!("Tag {key} not found in catalog"))?;
        let layer = self
            .layers
            .get(entry.layer_index)
            .ok_or_else(|| anyhow!("Invalid catalog layer index for {key}"))?;
        let tag_entry = layer
            .archive
            .list_tags()
            .get(entry.entry_index)
            .ok_or_else(|| anyhow!("Invalid catalog entry index for {key}"))?;
        layer
            .archive
            .get_tag_data(tag_entry)
            .with_context(|| format!("Failed to read payload for {key}"))
    }

    pub fn read_monolith_tag(&self, key: TagKey) -> Result<MonolithTag> {
        let entry = self
            .entries
            .get(&key)
            .ok_or_else(|| anyhow!("Tag {key} not found in catalog"))?;
        let data = self.read_tag_bytes(key)?;
        Ok(MonolithTag {
            header: entry.header.clone(),
            data,
        })
    }

    pub fn build_merged_archive(&self) -> Result<TagArchive> {
        let mut opened = Vec::with_capacity(self.layers.len());
        for layer in &self.layers {
            opened.push(layer.source.open_archive(true)?);
        }
        let mut iter = opened.into_iter();
        let first = iter
            .next()
            .ok_or_else(|| anyhow!("Catalog has no archive layers"))?;
        let overrides: Vec<TagArchive> = iter.collect();
        Ok(first.with_overrides(overrides))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginFilter {
    All,
    Base,
    Patch,
    Plugin,
    Local,
}

impl OriginFilter {
    pub fn matches(self, origin: &TagOrigin) -> bool {
        match self {
            Self::All => true,
            Self::Base => matches!(origin, TagOrigin::Base(_)),
            Self::Patch => matches!(origin, TagOrigin::Patch(_)),
            Self::Plugin => matches!(origin, TagOrigin::Plugin(_)),
            Self::Local => matches!(origin, TagOrigin::Local),
        }
    }
}

fn sort_catalog_entries(tags: &mut Vec<&CatalogTagEntry>) {
    tags.sort_by(|a, b| {
        a.key
            .group
            .as_bytes()
            .cmp(b.key.group.as_bytes())
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.key.id.as_bytes().cmp(b.key.id.as_bytes()))
    });
}

#[cfg(test)]
mod tests {
    use std::sync::LazyLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use mandrake_common::{M2Error, MemoryVfs};
    use mandrake_tag::m3::save_loose_m3_tag;

    use super::*;

    struct CountingVfs {
        inner: MemoryVfs,
        opens: AtomicUsize,
    }

    impl CountingVfs {
        fn new() -> Self {
            Self {
                inner: MemoryVfs::new(),
                opens: AtomicUsize::new(0),
            }
        }
    }

    impl VirtualFileSystem for CountingVfs {
        fn read_file(&self, path: &str) -> std::result::Result<Vec<u8>, M2Error> {
            self.inner.read_file(path)
        }

        fn open_reader(
            &self,
            path: &str,
        ) -> std::result::Result<Box<dyn SeekableRead + Send>, M2Error> {
            self.opens.fetch_add(1, Ordering::Relaxed);
            self.inner.open_reader(path)
        }

        fn exists(&self, path: &str) -> bool {
            self.inner.exists(path)
        }

        fn list_dir(&self, dir: &str) -> Vec<String> {
            self.inner.list_dir(dir)
        }
    }

    fn make_monolith(tags: &[(&[u8; 4], &[u8; 4], &[u8])]) -> Vec<u8> {
        let mut mono_tags = Vec::with_capacity(tags.len());
        for (group, id, data) in tags {
            mono_tags.push(MonolithTag {
                header: SBTagHeader {
                    identifier: 0,
                    flags: 0,
                    tag_type_idx: 0,
                    name: encode_c_string("test"),
                    tag_type: FourCC(**group),
                    tag_id: FourCC(**id),
                    tag_data_offset: 0,
                    tag_data_size: data.len() as i32,
                    user_data: 0,
                    version: 1,
                    destination: 0,
                    owner_index: 0,
                    signature: SBTagHeader::SIGNATURE,
                },
                data: data.to_vec(),
            });
        }
        let header = SBMonoHeader {
            r#type: 0,
            version: 0,
            name: encode_c_string("base"),
            description: [0; 64],
            entry_tag_count: 0,
            tag_list_count: 0,
            checksum: [0; 4],
            flags: 0,
            size: 0,
            header_checksum: [0; 4],
            padding: [0; 4],
            signature: SBMonoHeader::SIG_DNG2,
        };
        write_monolith(&header, &[], &mono_tags).expect("write monolith")
    }

    #[test]
    fn cached_layer_source_avoids_disk_opens_when_building_archive() {
        static VFS: LazyLock<CountingVfs> = LazyLock::new(CountingVfs::new);
        let bytes = make_monolith(&[
            (b"stli", b"aaa1", b"first payload"),
            (b"stli", b"bbb2", b"second payload"),
        ]);
        VFS.inner.insert("virtual/base.tag", bytes);
        VFS.opens.store(0, Ordering::Relaxed);

        let (source, initial) =
            CachedLayerSource::load_disk(&*VFS, Path::new("virtual/base.tag")).expect("load_disk");
        assert_eq!(VFS.opens.load(Ordering::Relaxed), 1);
        assert_eq!(initial.tag_count(), 2);

        let merged = source.open_archive(true).expect("open cached archive");
        assert_eq!(VFS.opens.load(Ordering::Relaxed), 1);
        assert_eq!(merged.tag_count(), 2);

        let e1 = merged
            .find_tag_by_id(FourCC(*b"stli"), FourCC(*b"aaa1"))
            .expect("find aaa1");
        let e2 = merged
            .find_tag_by_id(FourCC(*b"stli"), FourCC(*b"bbb2"))
            .expect("find bbb2");
        assert_eq!(merged.get_tag_data(e1).expect("read e1"), b"first payload");
        assert_eq!(merged.get_tag_data(e2).expect("read e2"), b"second payload");
        assert_eq!(VFS.opens.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn tag_catalog_caches_local_and_base_layers_across_build_merged_archive() {
        let dir = std::env::temp_dir().join(format!(
            "mandrake-ballistic-catalog-cache-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let tags_dir = dir.join("tags");
        std::fs::create_dir_all(&tags_dir).expect("mkdir tags");
        let base_bytes = make_monolith(&[(b"stli", b"base", b"from base")]);
        std::fs::write(tags_dir.join("small.tag"), base_bytes).expect("write small.tag");

        let loose_header = SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 0,
            name: encode_c_string("local_override"),
            tag_type: FourCC(*b"stli"),
            tag_id: FourCC(*b"base"),
            tag_data_offset: 0,
            tag_data_size: 10,
            user_data: 0,
            version: 1,
            destination: 0,
            owner_index: 0,
            signature: SBTagHeader::SIGNATURE,
        };
        save_loose_m3_tag(&dir, &loose_header, b"from local").expect("save loose tag");

        let catalog = TagCatalog::load(&dir).expect("load catalog");
        let _ = std::fs::remove_dir_all(dir.join("local"));

        let merged = catalog
            .build_merged_archive()
            .expect("build merged archive from cached layers");
        let entry = merged
            .find_tag_by_id(FourCC(*b"stli"), FourCC(*b"base"))
            .expect("find overridden tag");
        assert_eq!(
            merged.get_tag_data(entry).expect("read cached local tag"),
            b"from local"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
