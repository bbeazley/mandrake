use std::path::{Path, PathBuf};

use mandrake_common::FourCC;

use super::scan::resolve_ci_dir;
use crate::header::SBEntryTag;
use crate::tag_files::{TYPE_ADDON, TYPE_INTERFACE, TYPE_PATCH, TYPE_PLUGIN};
use crate::tagset::TYPE_COMPONENT;

use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::header::{SBMonoHeader, SBTagHeader, encode_c_string};
use crate::tfl::gor::GorHeader;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "mandrake-plugin-catalog-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TestMonolith<'a> {
    file_type: i16,
    version: u16,
    header_name: &'a str,
    description: &'a str,
    checksum: u32,
    entries: &'a [(&'a [u8; 4], &'a str, &'a str)],
    tags: &'a [(&'a [u8; 4], &'a [u8; 4], &'a [u8])],
}

impl Default for TestMonolith<'_> {
    fn default() -> Self {
        Self {
            file_type: TYPE_PLUGIN,
            version: 0,
            header_name: "",
            description: "",
            checksum: 1,
            entries: &[],
            tags: &[],
        }
    }
}

fn write_monolith(path: &Path, spec: &TestMonolith<'_>) {
    let mut out = Vec::new();
    let data_offset = SBMonoHeader::SIZE
        + spec.entries.len() * SBEntryTag::SIZE
        + spec.tags.len() * SBTagHeader::SIZE;
    let total_size: usize = data_offset + spec.tags.iter().map(|(_, _, d)| d.len()).sum::<usize>();
    SBMonoHeader {
        r#type: spec.file_type,
        version: spec.version,
        name: encode_c_string(spec.header_name),
        description: encode_c_string(spec.description),
        entry_tag_count: spec.entries.len() as u16,
        tag_list_count: spec.tags.len() as u16,
        checksum: spec.checksum.to_be_bytes(),
        flags: 0,
        size: total_size as u32,
        header_checksum: [0; 4],
        padding: [0; 4],
        signature: SBMonoHeader::SIG_DNG2,
    }
    .write(&mut out)
    .unwrap();

    for (id, internal, display) in spec.entries {
        let shown = display.as_bytes();
        let mut display_name = [0u8; 32];
        let mut desc = [0u8; 32];
        for (i, &b) in shown.iter().enumerate() {
            if i < 32 {
                display_name[i] = b;
            } else if i < 63 {
                desc[i - 32] = b;
            }
        }
        SBEntryTag {
            tag_id: FourCC(**id),
            reserved1: [0; 12],
            internal_name: encode_c_string(internal),
            display_name,
            description: desc,
        }
        .write(&mut out)
        .unwrap();
    }

    let mut offset = data_offset;
    for (group, id, data) in spec.tags {
        SBTagHeader {
            identifier: 0,
            flags: 0,
            tag_type_idx: 0,
            name: encode_c_string("tag"),
            tag_type: FourCC(**group),
            tag_id: FourCC(**id),
            tag_data_offset: offset as i32,
            tag_data_size: data.len() as i32,
            user_data: 0,
            version: 1,
            destination: 0,
            owner_index: -1,
            signature: SBTagHeader::SIGNATURE,
        }
        .write(&mut out)
        .unwrap();
        offset += data.len();
    }
    for (_, _, data) in spec.tags {
        out.extend_from_slice(data);
    }
    fs::write(path, out).unwrap();
}

fn write_gor(path: &Path, archive_name: &str, tags: &[(&[u8; 4], &[u8; 4], &[u8])]) {
    let mut out = vec![0u8; GorHeader::DATA_START as usize];
    let mut dir = Vec::new();
    for (group, id, data) in tags {
        let mut e = [0u8; 64];
        e[..4].copy_from_slice(&id[..]);
        e[0x20..0x24].copy_from_slice(&group[..]);
        e[0x24..0x28].copy_from_slice(&id[..]);
        e[0x2a..0x2c].copy_from_slice(&7u16.to_be_bytes());
        e[0x30..0x34].copy_from_slice(&(out.len() as u32).to_be_bytes());
        e[0x34..0x38].copy_from_slice(&(data.len() as u32).to_be_bytes());
        e[0x3c..0x40].copy_from_slice(b"myth");
        out.extend_from_slice(data);
        dir.extend_from_slice(&e);
    }
    let dir_off = out.len() as u32;
    out[0..2].copy_from_slice(&1u16.to_be_bytes());
    out[2..4].copy_from_slice(&1u16.to_be_bytes());
    let name_bytes = archive_name.as_bytes();
    let copy_len = name_bytes.len().min(31);
    out[4..4 + copy_len].copy_from_slice(&name_bytes[..copy_len]);
    out[0x28..0x2c].copy_from_slice(&dir_off.to_be_bytes());
    out[0x2c..0x2e].copy_from_slice(&(tags.len() as u16).to_be_bytes());
    out[0x2e..0x30].copy_from_slice(&64u16.to_be_bytes());
    out.extend_from_slice(&dir);
    fs::write(path, out).unwrap();
}

#[test]
fn myth2_catalog_classifies_all_kinds_and_dependencies() {
    let tmp = TempDir::new("myth2");
    let plugins_dir = tmp.0.join("plugins");
    let dl_dir = tmp.0.join("downloads");
    fs::create_dir_all(&plugins_dir).unwrap();
    fs::create_dir_all(&dl_dir).unwrap();

    write_monolith(
        &plugins_dir.join("Patch 1.5"),
        &TestMonolith {
            file_type: TYPE_PATCH,
            version: 5,
            header_name: "Patch 1.5",
            checksum: 0xa45c_5dba,
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Patch 1.5 Unity"),
        &TestMonolith {
            file_type: TYPE_PLUGIN,
            version: 1,
            header_name: "Patch 1.5 Unity",
            checksum: 0x1aad_b10d,
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Myth II Interface (800x600)"),
        &TestMonolith {
            file_type: TYPE_INTERFACE,
            header_name: "Interface",
            checksum: 0x1111,
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("bagrada metaserver"),
        &TestMonolith {
            file_type: TYPE_COMPONENT,
            header_name: "bagrada",
            checksum: 0,
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Magma - Detail Textures"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 10,
            header_name: "Detail",
            checksum: 0x2222,
            tags: &[(b"dmap", b"01dm", b"dm"), (b"dtex", b"01dt", b"dt")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Magma - HD Megapack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 101,
            header_name: "HD",
            checksum: 0x3333,
            tags: &[(b"d256", b"wam2", b"hd")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Asmo's Competitive Formations"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 100,
            header_name: "Formations",
            checksum: 0x4444,
            tags: &[(b"form", b"info", b"fm")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Modern Camera Addon"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 100,
            header_name: "Camera",
            checksum: 0x5555,
            tags: &[(b"obpc", b"obpc", b"cm")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Misc Addon"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 50,
            header_name: "Misc",
            checksum: 0x6666,
            tags: &[(b"stli", b"misc", b"hi")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Base Tagset"),
        &TestMonolith {
            header_name: "Base Tagset",
            checksum: 0x7777,
            tags: &[(b"unit", b"wari", b"u")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Campaign Satisfied"),
        &TestMonolith {
            version: 4,
            header_name: "Campaign",
            description: "base tagset",
            checksum: 0x8888,
            entries: &[(b"m001", "01 map", "First Battle")],
            tags: &[(b"mesh", b"m001", b"m")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Campaign Missing Dep"),
        &TestMonolith {
            version: 4,
            header_name: "Broken Campaign",
            description: "Missing Tagset",
            checksum: 0x9999,
            entries: &[(b"m002", "02 map", "Second Battle")],
            tags: &[(b"mesh", b"m002", b"m")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Campaign With URL"),
        &TestMonolith {
            version: 4,
            header_name: "URL Campaign",
            description: "http://example.com/mod",
            checksum: 0xaaaa,
            entries: &[(b"m003", "03 map", "Third Battle")],
            tags: &[(b"mesh", b"m003", b"m")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("TSG Level-Pack v1.4"),
        &TestMonolith {
            version: 0xff05,
            header_name: "TSG",
            description: "http://www.flyingflip.com",
            checksum: 0xbbbb,
            entries: &[(b"sg00", "00 sg", "SG Map")],
            tags: &[(b"mesh", b"sg00", b"m")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins_dir.join("Corrupt Plugin"),
        &TestMonolith {
            header_name: "Corrupt",
            checksum: u32::MAX,
            ..Default::default()
        },
    );
    fs::write(plugins_dir.join("README.txt"), b"not a monolith").unwrap();

    write_monolith(
        &dl_dir.join("Downloaded Map"),
        &TestMonolith {
            version: 4,
            header_name: "DL Map",
            description: "Downloaded Tagset",
            checksum: 0xcccc,
            entries: &[(b"dl01", "01 dl", "Downloaded Arena")],
            tags: &[(b"mesh", b"dl01", b"m")],
            ..Default::default()
        },
    );
    write_monolith(
        &dl_dir.join("Downloaded Tagset"),
        &TestMonolith {
            header_name: "DL Tagset",
            checksum: 0xdddd,
            ..Default::default()
        },
    );
    write_monolith(
        &dl_dir.join("Base Tagset"),
        &TestMonolith {
            header_name: "Shadowed",
            checksum: 0xeeee,
            ..Default::default()
        },
    );
    write_monolith(
        &dl_dir.join("Partial.part"),
        &TestMonolith {
            header_name: "Partial",
            checksum: 0x1234,
            ..Default::default()
        },
    );
    write_monolith(
        &dl_dir.join("NonPluginAddon"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 10,
            header_name: "Ignored",
            checksum: 0x1235,
            tags: &[(b"dmap", b"01dm", b"dm")],
            ..Default::default()
        },
    );

    let catalog = scan_myth2_plugins(&tmp.0, Some(&dl_dir));
    let by_name = |name: &str| {
        catalog
            .iter()
            .find(|p| p.plugin_name == name)
            .unwrap_or_else(|| panic!("missing {name}"))
    };

    assert_eq!(by_name("Patch 1.5").kind, Myth2PluginKind::RequiredPatch);
    assert!(by_name("Patch 1.5").kind.is_required_patch());
    assert_eq!(
        by_name("Patch 1.5 Unity").kind,
        Myth2PluginKind::TflUnityPatch
    );
    assert_eq!(
        by_name("Myth II Interface (800x600)").kind,
        Myth2PluginKind::Interface
    );
    assert_eq!(
        by_name("bagrada metaserver").kind,
        Myth2PluginKind::Metaserver
    );
    assert_eq!(
        by_name("Magma - Detail Textures").kind,
        Myth2PluginKind::EnhancementDetail
    );
    assert_eq!(
        by_name("Magma - HD Megapack").kind,
        Myth2PluginKind::EnhancementHdSprites
    );
    assert_eq!(
        by_name("Asmo's Competitive Formations").kind,
        Myth2PluginKind::AddonFormations
    );
    assert_eq!(
        by_name("Modern Camera Addon").kind,
        Myth2PluginKind::AddonCamera
    );
    assert_eq!(by_name("Misc Addon").kind, Myth2PluginKind::AddonOther);
    assert_eq!(by_name("Base Tagset").kind, Myth2PluginKind::Tagset);
    assert_eq!(by_name("Base Tagset").source, PluginSource::Installed);

    let sat = by_name("Campaign Satisfied");
    assert_eq!(sat.kind, Myth2PluginKind::MapsetOrCampaign);
    assert_eq!(sat.map_count, 1);
    assert_eq!(sat.entry_names, vec!["First Battle"]);
    assert_eq!(sat.required_plugins, vec!["base tagset"]);
    assert!(sat.missing_dependencies.is_empty());

    let missing = by_name("Campaign Missing Dep");
    assert_eq!(missing.required_plugins, vec!["Missing Tagset"]);
    assert_eq!(missing.missing_dependencies, vec!["Missing Tagset"]);

    let url = by_name("Campaign With URL");
    assert!(url.required_plugins.is_empty());
    assert!(url.missing_dependencies.is_empty());

    let tsg = by_name("TSG Level-Pack v1.4");
    assert_eq!(tsg.required_plugins, vec!["TSG Tagset v1.4"]);
    assert_eq!(tsg.missing_dependencies, vec!["TSG Tagset v1.4"]);

    let dl = by_name("Downloaded Map");
    assert_eq!(dl.source, PluginSource::Downloaded);
    assert_eq!(dl.kind, Myth2PluginKind::MapsetOrCampaign);
    assert_eq!(dl.required_plugins, vec!["Downloaded Tagset"]);
    assert!(dl.missing_dependencies.is_empty());

    assert!(catalog.iter().all(|p| p.plugin_name != "Corrupt Plugin"));
    assert!(catalog.iter().all(|p| p.plugin_name != "Partial.part"));
    assert!(catalog.iter().all(|p| p.plugin_name != "NonPluginAddon"));
    assert_eq!(
        catalog
            .iter()
            .filter(|p| p.plugin_name == "Base Tagset")
            .count(),
        1
    );
}

#[test]
fn tfl_catalog_classifies_gors_local_and_enhancements() {
    let tmp = TempDir::new("tfl");
    let tfl_dir = tmp.0.join("tfl");
    let myth2_dir = tmp.0.join("myth2");
    fs::create_dir_all(tfl_dir.join("tags/Local/mesh")).unwrap();
    fs::create_dir_all(tfl_dir.join("plugins")).unwrap();
    fs::create_dir_all(myth2_dir.join("plugins")).unwrap();

    write_gor(
        &tfl_dir.join("tags/TAGS.GOR"),
        "public.gor",
        &[(b"mesh", b"01tl", b"data")],
    );
    write_gor(
        &tfl_dir.join("tags/custom_mod.gor"),
        "custom.gor",
        &[(b"mesh", b"c001", b"a"), (b"soun", b"s001", b"b")],
    );
    fs::write(tfl_dir.join("tags/Local/mesh/override1"), b"x").unwrap();
    fs::write(tfl_dir.join("tags/Local/mesh/.DS_Store"), b"ignore").unwrap();

    write_monolith(
        &tfl_dir.join("plugins/Shared Detail Pack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 10,
            header_name: "TFL Detail",
            checksum: 0x1111,
            tags: &[(b"dmap", b"01tl", b"dm")],
            ..Default::default()
        },
    );
    write_monolith(
        &myth2_dir.join("plugins/Shared Detail Pack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 10,
            header_name: "Myth2 Detail Shadowed",
            checksum: 0x2222,
            tags: &[(b"dmap", b"01tl", b"dm")],
            ..Default::default()
        },
    );
    write_monolith(
        &myth2_dir.join("plugins/Myth2 HD Pack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 101,
            header_name: "HD",
            checksum: 0x3333,
            tags: &[(b"d256", b"wam2", b"hd")],
            ..Default::default()
        },
    );
    write_monolith(
        &myth2_dir.join("plugins/Myth2 Formations Only"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 100,
            header_name: "Formations",
            checksum: 0x4444,
            tags: &[(b"form", b"info", b"fm")],
            ..Default::default()
        },
    );

    let catalog = scan_tfl_plugins(&tfl_dir, Some(&myth2_dir));
    assert_eq!(catalog.gor_files.len(), 2);
    let custom = catalog
        .gor_files
        .iter()
        .find(|g| g.file_name == "custom_mod.gor")
        .unwrap();
    assert!(!custom.is_stock);
    assert_eq!(custom.tag_count, 2);
    assert!(custom.file_size > 0);
    let stock = catalog
        .gor_files
        .iter()
        .find(|g| g.file_name == "TAGS.GOR")
        .unwrap();
    assert!(stock.is_stock);
    assert_eq!(catalog.local_loose_file_count, 1);

    assert_eq!(catalog.enhancement_packs.len(), 2);
    let shared = catalog
        .enhancement_packs
        .iter()
        .find(|e| e.plugin_name == "Shared Detail Pack")
        .unwrap();
    assert_eq!(shared.source, TflEnhancementSource::TflDir);
    assert_eq!(shared.kind, Myth2PluginKind::EnhancementDetail);
    let fallback = catalog
        .enhancement_packs
        .iter()
        .find(|e| e.plugin_name == "Myth2 HD Pack")
        .unwrap();
    assert_eq!(fallback.source, TflEnhancementSource::Myth2Fallback);
    assert_eq!(fallback.kind, Myth2PluginKind::EnhancementHdSprites);
}

#[test]
fn tfl_catalog_scans_tags_plugins_for_gor_and_extensionless_archives() {
    let tmp = TempDir::new("tfl-plugins-subdir");
    let tfl_dir = tmp.0.join("tfl");
    let tags_dir = tfl_dir.join("Tags");
    let plugins_dir = tags_dir.join("Plugins");
    fs::create_dir_all(&plugins_dir).unwrap();

    write_gor(
        &tags_dir.join("TAGS.GOR"),
        "public.gor",
        &[(b"mesh", b"01tl", b"data")],
    );
    write_gor(
        &plugins_dir.join("Chimera.gor"),
        "Chimera",
        &[(b"mesh", b"ch01", b"a"), (b"mesh", b"ch02", b"b")],
    );
    write_gor(
        &plugins_dir.join("Green Berets"),
        "Green Berets",
        &[(b"mesh", b"gb01", b"g")],
    );
    write_gor(
        &plugins_dir.join("Download.part"),
        "Partial",
        &[(b"mesh", b"pt01", b"p")],
    );
    fs::write(plugins_dir.join(".DS_Store"), b"junk").unwrap();
    fs::write(plugins_dir.join("README.txt"), b"not a gor").unwrap();

    let catalog = scan_tfl_plugins(&tfl_dir, None);
    let names: Vec<&str> = catalog
        .gor_files
        .iter()
        .map(|g| g.file_name.as_str())
        .collect();
    assert_eq!(names, vec!["Chimera.gor", "Green Berets", "TAGS.GOR"]);

    let chimera = &catalog.gor_files[0];
    assert!(!chimera.is_stock);
    assert_eq!(chimera.archive_name, "Chimera");
    assert_eq!(chimera.tag_count, 2);
    assert_eq!(chimera.path, plugins_dir.join("Chimera.gor"));

    let gb = &catalog.gor_files[1];
    assert!(!gb.is_stock);
    assert_eq!(gb.archive_name, "Green Berets");
    assert_eq!(gb.tag_count, 1);
    assert_eq!(gb.path, plugins_dir.join("Green Berets"));

    let stock = &catalog.gor_files[2];
    assert!(stock.is_stock);
    assert_eq!(stock.path, tags_dir.join("TAGS.GOR"));
}

#[test]
fn m3_catalog_reports_patch_ballistic_plugins_and_local() {
    let tmp = TempDir::new("m3");
    fs::create_dir_all(tmp.0.join("plugins")).unwrap();
    fs::create_dir_all(tmp.0.join("local/mesh")).unwrap();

    write_monolith(
        &tmp.0.join("plugins/ffPatch.tag"),
        &TestMonolith {
            file_type: TYPE_PATCH,
            version: 1,
            header_name: "ffPatch",
            checksum: 0x1111,
            ..Default::default()
        },
    );
    write_monolith(
        &tmp.0.join("plugins/ballistic.tag"),
        &TestMonolith {
            version: 1,
            header_name: "Ballistic",
            checksum: 0x2222,
            entries: &[(b"bal1", "01 bal", "Ballistic Arena")],
            ..Default::default()
        },
    );
    write_monolith(
        &tmp.0.join("plugins/WolfPack.tag"),
        &TestMonolith {
            version: 3,
            header_name: "Wolf Pack Header",
            checksum: 0x3333,
            entries: &[
                (b"wp01", "01 wolf", "Wolf Valley"),
                (b"wp02", "02 wolf", "Wolf Ridge"),
            ],
            ..Default::default()
        },
    );
    fs::write(tmp.0.join("local/mesh/m1"), b"loose").unwrap();
    fs::write(tmp.0.join("local/mesh/m2"), b"loose").unwrap();
    fs::write(tmp.0.join("local/mesh/Thumbs.db"), b"junk").unwrap();

    let catalog = scan_m3_plugins(&tmp.0);
    assert!(catalog.has_ff_patch);
    assert!(catalog.ff_patch_path.is_some());
    assert!(catalog.has_ballistic_plugin);
    let bal = catalog.ballistic_plugin.as_ref().unwrap();
    assert_eq!(bal.file_name, "ballistic.tag");
    assert_eq!(bal.map_names, vec!["Ballistic Arena"]);
    assert_eq!(catalog.plugins.len(), 1);
    let wp = &catalog.plugins[0];
    assert_eq!(wp.file_name, "WolfPack.tag");
    assert_eq!(wp.stem, "WolfPack");
    assert_eq!(wp.header_name, "Wolf Pack Header");
    assert_eq!(wp.version, 3);
    assert_eq!(wp.checksum, 0x3333);
    assert!(wp.file_size > 0);
    assert_eq!(wp.map_count, 2);
    assert_eq!(wp.map_names, vec!["Wolf Valley", "Wolf Ridge"]);
    assert_eq!(catalog.local_loose_tag_count, 2);
}

#[test]
fn m3_catalog_reports_exact_file_sizes_and_case_insensitive_patch() {
    let tmp = TempDir::new("m3-single-open");
    let plugins = tmp.0.join("plugins");
    fs::create_dir_all(&plugins).unwrap();

    let patch_path = plugins.join("FFPATCH.TAG");
    write_monolith(
        &patch_path,
        &TestMonolith {
            file_type: TYPE_PATCH,
            version: 1,
            header_name: "ffPatch",
            checksum: 0x1111,
            ..Default::default()
        },
    );
    let mod_path = plugins.join("Arena.tag");
    write_monolith(
        &mod_path,
        &TestMonolith {
            version: 2,
            header_name: "Arena",
            checksum: 0x2222,
            entries: &[(b"ar01", "01 ar", "Arena Map")],
            tags: &[(b"mesh", b"ar01", b"payload-bytes")],
            ..Default::default()
        },
    );
    write_monolith(
        &plugins.join("NotAPlugin.tag"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 1,
            header_name: "Addon",
            checksum: 0x3333,
            ..Default::default()
        },
    );

    let expected_size = fs::metadata(&mod_path).unwrap().len();
    let catalog = scan_m3_plugins(&tmp.0);
    assert!(catalog.has_ff_patch);
    assert_eq!(catalog.ff_patch_path, Some(patch_path));
    assert_eq!(catalog.plugins.len(), 1);
    assert_eq!(catalog.plugins[0].file_size, expected_size);
    assert_eq!(catalog.plugins[0].map_names, vec!["Arena Map"]);
}

#[test]
fn required_plugins_override_replaces_header_description() {
    let tmp = TempDir::new("myth2-required-override");
    let plugins_dir = tmp.0.join("plugins");
    fs::create_dir_all(&plugins_dir).unwrap();

    write_monolith(
        &plugins_dir.join("JINN Mappack v.1"),
        &TestMonolith {
            version: 4,
            header_name: "JINN Mappack v.1",
            description: "JINN Tagset",
            checksum: 0x1111,
            entries: &[(b"jn01", "01 jinn", "JINN Arena")],
            tags: &[(b"mesh", b"jn01", b"m")],
            ..Default::default()
        },
    );

    let catalog_missing = scan_myth2_plugins(&tmp.0, None);
    let jinn_missing = catalog_missing
        .iter()
        .find(|p| p.plugin_name == "JINN Mappack v.1")
        .unwrap();
    assert_eq!(jinn_missing.required_plugins, vec!["JINN Tagset v.1"]);
    assert_eq!(jinn_missing.missing_dependencies, vec!["JINN Tagset v.1"]);

    write_monolith(
        &plugins_dir.join("JINN Tagset v.1"),
        &TestMonolith {
            header_name: "JINN Tagset v.1",
            checksum: 0x2222,
            tags: &[(b"unit", b"jn01", b"u")],
            ..Default::default()
        },
    );

    let catalog_satisfied = scan_myth2_plugins(&tmp.0, None);
    let jinn_satisfied = catalog_satisfied
        .iter()
        .find(|p| p.plugin_name == "JINN Tagset v.1")
        .unwrap();
    assert!(jinn_satisfied.missing_dependencies.is_empty());
    let jinn_mappack = catalog_satisfied
        .iter()
        .find(|p| p.plugin_name == "JINN Mappack v.1")
        .unwrap();
    assert_eq!(jinn_mappack.required_plugins, vec!["JINN Tagset v.1"]);
    assert!(jinn_mappack.missing_dependencies.is_empty());
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for &(name, data) in entries {
        let local_offset = out.len() as u32;
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        crc = !crc;
        let name_bytes = name.as_bytes();
        let size = data.len() as u32;

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn staged_install_preserves_zip_member_name_handles_ci_collisions_and_shared_verify() {
    let tmp = TempDir::new("staged-install-hardening");
    let plugins_dir = tmp.0.join("plugins");
    fs::create_dir_all(&plugins_dir).unwrap();

    let mono_path = tmp.0.join("src_chimera");
    write_monolith(
        &mono_path,
        &TestMonolith {
            header_name: "Chimera",
            checksum: 0xABCD_0001,
            tags: &[(b"unit", b"u001", b"payload")],
            ..Default::default()
        },
    );
    let mono_bytes = fs::read(&mono_path).unwrap();

    let shared = std::sync::Arc::new(mono_bytes.clone());
    let v_shared = verify_myth2_plugin_shared(shared, "Chimera", Some(0xABCD_0001), 1024 * 1024)
        .expect("shared verify");
    let v_slice = verify_myth2_plugin_slice(&mono_bytes, "Chimera", Some(0xABCD_0001), 1024 * 1024)
        .expect("slice verify");
    assert_eq!(v_shared, v_slice);

    let zip_bytes = build_stored_zip(&[("nested/Chimera", &mono_bytes)]);
    let staged_zip = tmp.0.join("bundle.part");
    fs::write(&staged_zip, &zip_bytes).unwrap();
    let (_, zip_sha) = sha256_file_hex_bounded(&staged_zip, 1024 * 1024).unwrap();

    let (installed, _) = install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path: &staged_zip,
        plugins_dir: &plugins_dir,
        archive_kind: mandrake_common::plugin_registry::ArchiveKind::Zip,
        expected_sha256: &zip_sha,
        expected_checksum: Some(0xABCD_0001),
        target_filename: "",
        max_bytes: 1024 * 1024,
        allow_overwrite: false,
        require_plugin_type: false,
        only_expected_checksum_entry: false,
    })
    .expect("zip install without override filename");
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].installed_path, plugins_dir.join("Chimera"));
    assert!(plugins_dir.join("Chimera").is_file());

    let mismatch_src = tmp.0.join("src_chimera_v2");
    write_monolith(
        &mismatch_src,
        &TestMonolith {
            header_name: "Chimera",
            checksum: 0xABCD_0002,
            tags: &[(b"unit", b"u001", b"payload2")],
            ..Default::default()
        },
    );
    let (_, mismatch_sha) = sha256_file_hex_bounded(&mismatch_src, 1024 * 1024).unwrap();
    let err = install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path: &mismatch_src,
        plugins_dir: &plugins_dir,
        archive_kind: mandrake_common::plugin_registry::ArchiveKind::Raw,
        expected_sha256: &mismatch_sha,
        expected_checksum: Some(0xABCD_0002),
        target_filename: "chimera",
        max_bytes: 1024 * 1024,
        allow_overwrite: false,
        require_plugin_type: false,
        only_expected_checksum_entry: false,
    })
    .expect_err("case-colliding different checksum must not overwrite when allow_overwrite=false");
    assert!(err.contains("refused to overwrite existing plugin"));

    let (overwritten, _) = install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path: &mismatch_src,
        plugins_dir: &plugins_dir,
        archive_kind: mandrake_common::plugin_registry::ArchiveKind::Raw,
        expected_sha256: &mismatch_sha,
        expected_checksum: Some(0xABCD_0002),
        target_filename: "chimera",
        max_bytes: 1024 * 1024,
        allow_overwrite: true,
        require_plugin_type: false,
        only_expected_checksum_entry: false,
    })
    .expect("explicit overwrite reuses existing casing");
    assert_eq!(overwritten[0].installed_path, plugins_dir.join("Chimera"));
    let files: Vec<_> = fs::read_dir(&plugins_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(
        files.len(),
        1,
        "must not leave duplicate Chimera and chimera"
    );
}

struct CaseInsensitiveVfs {
    dirs: Vec<String>,
    files: Vec<String>,
    list_enabled: bool,
}

impl CaseInsensitiveVfs {
    fn norm(path: &str) -> String {
        path.replace('\\', "/").trim_end_matches('/').to_owned()
    }

    fn has_dir(&self, path: &str) -> bool {
        let key = Self::norm(path);
        self.dirs
            .iter()
            .any(|d| Self::norm(d).eq_ignore_ascii_case(&key))
    }

    fn has_file(&self, path: &str) -> bool {
        let key = Self::norm(path);
        self.files
            .iter()
            .any(|f| Self::norm(f).eq_ignore_ascii_case(&key))
    }
}

impl mandrake_common::VirtualFileSystem for CaseInsensitiveVfs {
    fn read_file(&self, path: &str) -> Result<Vec<u8>, mandrake_common::M2Error> {
        Err(mandrake_common::M2Error::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            path,
        )))
    }

    fn open_reader(
        &self,
        path: &str,
    ) -> Result<Box<dyn mandrake_common::SeekableRead + Send>, mandrake_common::M2Error> {
        Err(mandrake_common::M2Error::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            path,
        )))
    }

    fn exists(&self, path: &str) -> bool {
        self.has_dir(path) || self.has_file(path)
    }

    fn is_file(&self, path: &str) -> bool {
        self.has_file(path)
    }

    fn list_dir(&self, dir: &str) -> Vec<String> {
        if !self.list_enabled {
            return Vec::new();
        }
        let prefix = format!("{}/", Self::norm(dir));
        self.dirs
            .iter()
            .chain(self.files.iter())
            .filter_map(|entry| {
                let entry_norm = Self::norm(entry);
                if entry_norm.len() <= prefix.len()
                    || !entry_norm[..prefix.len()].eq_ignore_ascii_case(&prefix)
                {
                    return None;
                }
                let rest = &entry_norm[prefix.len()..];
                if rest.contains('/') {
                    return None;
                }
                Some(Path::new(dir).join(rest).to_string_lossy().into_owned())
            })
            .collect()
    }
}

#[test]
fn resolve_ci_dir_preserves_on_disk_casing_on_case_insensitive_vfs() {
    let vfs = CaseInsensitiveVfs {
        dirs: vec![
            "tfl/Tags".into(),
            "tfl/Tags/Plugins".into(),
            "both/Tags".into(),
            "both/tags".into(),
            "multi/Tags".into(),
            "multi/TAGS".into(),
        ],
        files: vec!["onlyfile/tags".into()],
        list_enabled: true,
    };

    assert!(mandrake_common::VirtualFileSystem::exists(&vfs, "tfl/tags"));
    let tags_dir = resolve_ci_dir(&vfs, Path::new("tfl"), "tags").unwrap();
    assert_eq!(tags_dir, Path::new("tfl").join("Tags"));
    let plugins_dir = resolve_ci_dir(&vfs, &tags_dir, "plugins").unwrap();
    assert_eq!(plugins_dir, Path::new("tfl").join("Tags").join("Plugins"));

    assert_eq!(
        resolve_ci_dir(&vfs, Path::new("both"), "tags"),
        Some(Path::new("both").join("tags"))
    );
    assert_eq!(
        resolve_ci_dir(&vfs, Path::new("multi"), "tags"),
        Some(Path::new("multi").join("TAGS"))
    );
    assert_eq!(resolve_ci_dir(&vfs, Path::new("onlyfile"), "tags"), None);
    assert_eq!(resolve_ci_dir(&vfs, Path::new("missing"), "tags"), None);

    let no_list_vfs = CaseInsensitiveVfs {
        dirs: vec!["tfl/tags".into()],
        files: Vec::new(),
        list_enabled: false,
    };
    assert_eq!(
        resolve_ci_dir(&no_list_vfs, Path::new("tfl"), "tags"),
        Some(Path::new("tfl").join("tags"))
    );
}

#[test]
fn mixed_case_plugins_and_enhancements_dir_precedence_for_myth2_and_tfl() {
    let tmp = TempDir::new("enhancements-ci");
    let m2_dir = tmp.0.join("myth2");
    let tfl_dir = tmp.0.join("tfl");
    let enh_dir = tmp.0.join("config_enhancements");
    fs::create_dir_all(m2_dir.join("Plugins")).unwrap();
    fs::create_dir_all(tfl_dir.join("Tags")).unwrap();
    fs::create_dir_all(tfl_dir.join("Plugins")).unwrap();
    fs::create_dir_all(&enh_dir).unwrap();

    write_gor(
        &tfl_dir.join("Tags/TAGS.GOR"),
        "public.gor",
        &[(b"mesh", b"01tl", b"data")],
    );

    write_monolith(
        &enh_dir.join("Shared Detail Pack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 20,
            header_name: "Config Detail",
            checksum: 0xaaaa_1111,
            tags: &[(b"dmap", b"01tl", b"dm")],
            ..Default::default()
        },
    );
    write_monolith(
        &enh_dir.join("Extra HD Pack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 12,
            header_name: "Config HD",
            checksum: 0xaaaa_2222,
            tags: &[(b"d256", b"wam2", b"hd")],
            ..Default::default()
        },
    );
    write_monolith(
        &enh_dir.join("Ignored Type1 In Enhancements"),
        &TestMonolith {
            file_type: TYPE_PLUGIN,
            version: 1,
            header_name: "Should Ignore",
            checksum: 0xaaaa_3333,
            ..Default::default()
        },
    );

    write_monolith(
        &m2_dir.join("Plugins/Shared Detail Pack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 10,
            header_name: "Shadowed M2 Detail",
            checksum: 0xbbbb_1111,
            tags: &[(b"dmap", b"01tl", b"dm")],
            ..Default::default()
        },
    );
    write_monolith(
        &m2_dir.join("Plugins/Mixed Case Tagset"),
        &TestMonolith {
            file_type: TYPE_PLUGIN,
            version: 1,
            header_name: "Tagset",
            checksum: 0xbbbb_2222,
            ..Default::default()
        },
    );
    write_monolith(
        &tfl_dir.join("Plugins/Shared Detail Pack"),
        &TestMonolith {
            file_type: TYPE_ADDON,
            version: 10,
            header_name: "Shadowed TFL Detail",
            checksum: 0xcccc_1111,
            tags: &[(b"dmap", b"01tl", b"dm")],
            ..Default::default()
        },
    );

    let m2_without = scan_myth2_plugins(&m2_dir, None);
    assert_eq!(m2_without.len(), 2);
    assert_eq!(
        m2_without
            .iter()
            .find(|p| p.plugin_name == "Shared Detail Pack")
            .unwrap()
            .checksum,
        0xbbbb_1111
    );

    let m2_with = scan_myth2_plugins_with_enhancements(&m2_dir, None, Some(&enh_dir));
    assert_eq!(m2_with.len(), 3);
    assert_eq!(
        m2_with
            .iter()
            .find(|p| p.plugin_name == "Shared Detail Pack")
            .unwrap()
            .checksum,
        0xaaaa_1111
    );
    assert!(m2_with.iter().any(|p| p.plugin_name == "Extra HD Pack"));
    assert!(
        !m2_with
            .iter()
            .any(|p| p.plugin_name == "Ignored Type1 In Enhancements")
    );

    let tfl_with = scan_tfl_plugins_with_enhancements(&tfl_dir, Some(&m2_dir), Some(&enh_dir));
    assert_eq!(tfl_with.gor_files.len(), 1);
    assert_eq!(tfl_with.enhancement_packs.len(), 2);
    assert_eq!(
        tfl_with
            .enhancement_packs
            .iter()
            .find(|p| p.plugin_name == "Shared Detail Pack")
            .unwrap()
            .checksum,
        0xaaaa_1111
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn multi_plugin_zip_install_rolls_back_earlier_targets_on_failure() {
    let tmp = TempDir::new("zip-rollback");
    let plugins_dir = tmp.0.join("plugins");
    fs::create_dir_all(&plugins_dir).unwrap();

    let existing_path = plugins_dir.join("AlphaPack");
    write_monolith(
        &existing_path,
        &TestMonolith {
            header_name: "AlphaPack",
            checksum: 0x1111_0001,
            tags: &[(b"unit", b"u001", b"original-alpha")],
            ..Default::default()
        },
    );
    let original_alpha_bytes = fs::read(&existing_path).unwrap();

    let alpha_new = tmp.0.join("alpha_new");
    write_monolith(
        &alpha_new,
        &TestMonolith {
            header_name: "AlphaPack",
            checksum: 0x1111_0002,
            tags: &[(b"unit", b"u001", b"updated-alpha")],
            ..Default::default()
        },
    );
    let beta_new = tmp.0.join("beta_new");
    write_monolith(
        &beta_new,
        &TestMonolith {
            header_name: "BetaPack",
            checksum: 0x2222_0001,
            tags: &[(b"unit", b"u002", b"brand-new-beta")],
            ..Default::default()
        },
    );
    let gamma_new = tmp.0.join("gamma_new");
    write_monolith(
        &gamma_new,
        &TestMonolith {
            header_name: "GammaPack",
            checksum: 0x3333_0001,
            tags: &[(b"unit", b"u003", b"blocked-by-dir")],
            ..Default::default()
        },
    );

    let blocking_dir = plugins_dir.join("GammaPack");
    fs::create_dir_all(&blocking_dir).unwrap();
    fs::write(blocking_dir.join("keep.txt"), b"must stay").unwrap();

    let zip_bytes = build_stored_zip(&[
        ("AlphaPack", &fs::read(&alpha_new).unwrap()),
        ("BetaPack", &fs::read(&beta_new).unwrap()),
        ("GammaPack", &fs::read(&gamma_new).unwrap()),
    ]);
    let staged_zip = tmp.0.join("multi.zip.part");
    fs::write(&staged_zip, &zip_bytes).unwrap();
    let (_, zip_sha) = sha256_file_hex_bounded(&staged_zip, 1024 * 1024).unwrap();

    let err = install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path: &staged_zip,
        plugins_dir: &plugins_dir,
        archive_kind: mandrake_common::plugin_registry::ArchiveKind::Zip,
        expected_sha256: &zip_sha,
        expected_checksum: None,
        target_filename: "",
        max_bytes: 1024 * 1024,
        allow_overwrite: true,
        require_plugin_type: false,
        only_expected_checksum_entry: false,
    })
    .expect_err("directory at third target must fail multi-plugin zip install");
    assert!(err.contains("failed to install"), "{err}");

    assert_eq!(
        fs::read(&existing_path).unwrap(),
        original_alpha_bytes,
        "overwritten first target must be restored on rollback"
    );
    assert!(
        !plugins_dir.join("BetaPack").exists(),
        "newly created second target must be removed on rollback"
    );
    assert!(blocking_dir.is_dir());

    let leftover_temps: Vec<_> = fs::read_dir(&plugins_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        leftover_temps.is_empty(),
        "rollback must leave no temp files: {leftover_temps:?}"
    );
}

#[test]
fn install_options_enforce_type_plugin_and_single_checksum_entry_when_requested() {
    let tmp = TempDir::new("install-options-hardening");
    let plugins_dir = tmp.0.join("plugins");
    fs::create_dir_all(&plugins_dir).unwrap();

    let non_plugin = tmp.0.join("interface_pack");
    write_monolith(
        &non_plugin,
        &TestMonolith {
            file_type: 5,
            header_name: "Interface Pack",
            checksum: 0xAAAA_1111,
            tags: &[(b"unit", b"u001", b"iface")],
            ..Default::default()
        },
    );
    let (_, non_plugin_sha) = sha256_file_hex_bounded(&non_plugin, 1024 * 1024).unwrap();
    let err = install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path: &non_plugin,
        plugins_dir: &plugins_dir,
        archive_kind: mandrake_common::plugin_registry::ArchiveKind::Raw,
        expected_sha256: &non_plugin_sha,
        expected_checksum: Some(0xAAAA_1111),
        target_filename: "Interface Pack",
        max_bytes: 1024 * 1024,
        allow_overwrite: false,
        require_plugin_type: true,
        only_expected_checksum_entry: false,
    })
    .unwrap_err();
    assert!(err.contains("non-plugin"), "{err}");
    assert!(!plugins_dir.join("Interface Pack").exists());

    // Launcher-style installs with require_plugin_type = false still accept non-TYPE_PLUGIN.
    let (installed_iface, _) = install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path: &non_plugin,
        plugins_dir: &plugins_dir,
        archive_kind: mandrake_common::plugin_registry::ArchiveKind::Raw,
        expected_sha256: &non_plugin_sha,
        expected_checksum: Some(0xAAAA_1111),
        target_filename: "Interface Pack",
        max_bytes: 1024 * 1024,
        allow_overwrite: false,
        require_plugin_type: false,
        only_expected_checksum_entry: false,
    })
    .expect("require_plugin_type=false should allow non-TYPE_PLUGIN");
    assert_eq!(installed_iface.len(), 1);

    let wanted = tmp.0.join("wanted_mod");
    let extra = tmp.0.join("extra_mod");
    write_monolith(
        &wanted,
        &TestMonolith {
            header_name: "Wanted Mod",
            checksum: 0xBBBB_2222,
            tags: &[(b"unit", b"u001", b"wanted")],
            ..Default::default()
        },
    );
    write_monolith(
        &extra,
        &TestMonolith {
            header_name: "Extra Mod",
            checksum: 0xCCCC_3333,
            tags: &[(b"unit", b"u001", b"extra")],
            ..Default::default()
        },
    );
    let zip_bytes = build_stored_zip(&[
        ("Wanted Mod", &fs::read(&wanted).unwrap()),
        ("Extra Mod", &fs::read(&extra).unwrap()),
        ("Interface Pack", &fs::read(&non_plugin).unwrap()),
    ]);
    let staged_zip = tmp.0.join("bundle.zip.part");
    fs::write(&staged_zip, &zip_bytes).unwrap();
    let (_, zip_sha) = sha256_file_hex_bounded(&staged_zip, 1024 * 1024).unwrap();

    let (installed, _) = install_staged_myth2_download_with_options(&PluginInstallOptions {
        staged_path: &staged_zip,
        plugins_dir: &plugins_dir,
        archive_kind: mandrake_common::plugin_registry::ArchiveKind::Zip,
        expected_sha256: &zip_sha,
        expected_checksum: Some(0xBBBB_2222),
        target_filename: "",
        max_bytes: 1024 * 1024,
        allow_overwrite: false,
        require_plugin_type: true,
        only_expected_checksum_entry: true,
    })
    .expect("single-checksum ZIP install should succeed");
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].verified.checksum, 0xBBBB_2222);
    assert!(plugins_dir.join("Wanted Mod").is_file());
    assert!(
        !plugins_dir.join("Extra Mod").exists(),
        "extra unverified monolith must not be installed when only_expected_checksum_entry=true"
    );
}
