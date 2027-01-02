#[cfg(not(target_arch = "wasm32"))]
mod install;
mod scan;
#[cfg(test)]
mod tests;
mod verify;

use std::path::PathBuf;

#[cfg(not(target_arch = "wasm32"))]
pub use install::{
    PluginInstallOptions, VerifiedPluginInstall, install_staged_myth2_download,
    install_staged_myth2_download_with_options, sha256_file_hex_bounded,
};
pub use scan::{
    scan_m3_plugins, scan_myth2_plugins, scan_myth2_plugins_with_enhancements, scan_tfl_plugins,
    scan_tfl_plugins_with_enhancements,
};
pub use verify::{
    classify_myth2_archive, verify_myth2_plugin_archive, verify_myth2_plugin_reader,
    verify_myth2_plugin_shared, verify_myth2_plugin_slice,
};

pub const TFL_STOCK_GOR_FILES: [&str; 4] =
    ["TAGS.GOR", "ARTSOUND.GOR", "CUTSCENE.GOR", "PRIVATE.GOR"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluginSource {
    Installed,
    Downloaded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Myth2PluginKind {
    MapsetOrCampaign,
    Tagset,
    RequiredPatch,
    TflUnityPatch,
    Interface,
    EnhancementDetail,
    EnhancementHdSprites,
    AddonFormations,
    AddonCamera,
    AddonOther,
    Metaserver,
}

impl Myth2PluginKind {
    pub const fn is_required_patch(self) -> bool {
        matches!(self, Self::RequiredPatch)
    }

    pub const fn is_enhancement(self) -> bool {
        matches!(self, Self::EnhancementDetail | Self::EnhancementHdSprites)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::MapsetOrCampaign => "Mapset / Campaign",
            Self::Tagset => "Tagset",
            Self::RequiredPatch => "Required Patch",
            Self::TflUnityPatch => "TFL Unity Patch",
            Self::Interface => "Interface",
            Self::EnhancementDetail => "Detail Textures",
            Self::EnhancementHdSprites => "HD Sprites",
            Self::AddonFormations => "Formations Add-on",
            Self::AddonCamera => "Camera Add-on",
            Self::AddonOther => "Other Add-on",
            Self::Metaserver => "Metaserver",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Myth2PluginInfo {
    pub file_name: String,
    pub plugin_name: String,
    pub path: PathBuf,
    pub source: PluginSource,
    pub kind: Myth2PluginKind,
    pub header_type: i16,
    pub version: u16,
    pub checksum: u32,
    pub file_size: u64,
    pub map_count: usize,
    pub entry_names: Vec<String>,
    pub required_plugins: Vec<String>,
    pub missing_dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TflGorEntry {
    pub file_name: String,
    pub path: PathBuf,
    pub archive_name: String,
    pub tag_count: usize,
    pub file_size: u64,
    pub is_stock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TflEnhancementSource {
    TflDir,
    Myth2Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TflEnhancementEntry {
    pub file_name: String,
    pub plugin_name: String,
    pub path: PathBuf,
    pub source: TflEnhancementSource,
    pub kind: Myth2PluginKind,
    pub version: u16,
    pub checksum: u32,
    pub file_size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TflPluginCatalog {
    pub gor_files: Vec<TflGorEntry>,
    pub local_loose_file_count: usize,
    pub enhancement_packs: Vec<TflEnhancementEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3PluginCatalogEntry {
    pub file_name: String,
    pub stem: String,
    pub path: PathBuf,
    pub header_name: String,
    pub version: u16,
    pub checksum: u32,
    pub file_size: u64,
    pub map_count: usize,
    pub map_names: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3PluginCatalog {
    pub has_ff_patch: bool,
    pub ff_patch_path: Option<PathBuf>,
    pub has_ballistic_plugin: bool,
    pub ballistic_plugin: Option<M3PluginCatalogEntry>,
    pub plugins: Vec<M3PluginCatalogEntry>,
    pub local_loose_tag_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedMyth2Plugin {
    pub plugin_name: String,
    pub checksum: u32,
    pub header_type: i16,
    pub kind: Myth2PluginKind,
    pub file_size: u64,
}
