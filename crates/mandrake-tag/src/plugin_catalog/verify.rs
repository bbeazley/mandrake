use std::io::SeekFrom;

use mandrake_common::FourCC;

use super::{Myth2PluginKind, VerifiedMyth2Plugin};
use crate::archive::{ArchiveFormat, TagArchive};
use crate::header::{SBEntryTag, SBMonoHeader};
use crate::tag_files::{TYPE_ADDON, TYPE_INTERFACE, TYPE_PATCH, TYPE_PLUGIN};
use crate::tagset::{TFL_PLUGINS, TYPE_COMPONENT};

const GROUP_DMAP: FourCC = FourCC(*b"dmap");
const GROUP_DTEX: FourCC = FourCC(*b"dtex");
const GROUP_D256: FourCC = FourCC(*b"d256");
const GROUP_FORM: FourCC = FourCC(*b"form");
const ID_INFO: FourCC = FourCC(*b"info");
const GROUP_OBPC: FourCC = FourCC(*b"obpc");

pub(super) fn has_monolith_signature(header: &SBMonoHeader) -> bool {
    header.signature == SBMonoHeader::SIG_DNG2 || header.signature == SBMonoHeader::SIG_MTH2
}

fn classify_type6_tags(archive: &TagArchive) -> Myth2PluginKind {
    let mut has_detail = false;
    let mut has_hd_sprites = false;
    let mut has_formations = false;
    let mut has_camera = false;

    for tag in archive.list_tags() {
        if tag.tag_type == GROUP_D256 {
            has_hd_sprites = true;
        } else if tag.tag_type == GROUP_DMAP || tag.tag_type == GROUP_DTEX {
            has_detail = true;
        } else if tag.tag_type == GROUP_FORM && tag.tag_id == ID_INFO {
            has_formations = true;
        } else if tag.tag_type == GROUP_OBPC {
            has_camera = true;
        }
    }

    if has_hd_sprites {
        Myth2PluginKind::EnhancementHdSprites
    } else if has_detail {
        Myth2PluginKind::EnhancementDetail
    } else if has_formations {
        Myth2PluginKind::AddonFormations
    } else if has_camera {
        Myth2PluginKind::AddonCamera
    } else {
        Myth2PluginKind::AddonOther
    }
}

pub fn classify_myth2_archive(archive: &TagArchive, name: &str) -> Option<Myth2PluginKind> {
    if archive.format() != ArchiveFormat::Myth2Monolith {
        return None;
    }
    let header = archive.header();
    if u32::from_be_bytes(header.checksum) == u32::MAX {
        return None;
    }
    match header.r#type {
        TYPE_PATCH => Some(Myth2PluginKind::RequiredPatch),
        TYPE_INTERFACE => Some(Myth2PluginKind::Interface),
        TYPE_COMPONENT => Some(Myth2PluginKind::Metaserver),
        TYPE_PLUGIN => {
            if TFL_PLUGINS.iter().any(|t| t.eq_ignore_ascii_case(name)) {
                Some(Myth2PluginKind::TflUnityPatch)
            } else if !archive.entry_tags().is_empty() {
                Some(Myth2PluginKind::MapsetOrCampaign)
            } else {
                Some(Myth2PluginKind::Tagset)
            }
        }
        TYPE_ADDON => Some(classify_type6_tags(archive)),
        _ => None,
    }
}

#[derive(Clone)]
struct SharedArchiveBytes(std::sync::Arc<Vec<u8>>);

impl AsRef<[u8]> for SharedArchiveBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

struct PrefixSizeReader {
    prefix: Vec<u8>,
    file_size: u64,
    pos: u64,
}

impl std::io::Read for PrefixSizeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.file_size || buf.is_empty() {
            return Ok(0);
        }
        let prefix_len = self.prefix.len() as u64;
        if self.pos >= prefix_len {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "archive directory read exceeded header bounds",
            ));
        }
        let avail = (prefix_len - self.pos).min(buf.len() as u64) as usize;
        let start = self.pos as usize;
        buf[..avail].copy_from_slice(&self.prefix[start..start + avail]);
        self.pos += avail as u64;
        Ok(avail)
    }
}

impl std::io::Seek for PrefixSizeReader {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(off) => i128::from(self.file_size) + i128::from(off),
            SeekFrom::Current(off) => i128::from(self.pos) + i128::from(off),
        };
        if next < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid seek to negative position",
            ));
        }
        self.pos = u64::try_from(next).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek position overflow")
        })?;
        Ok(self.pos)
    }
}

pub fn verify_myth2_plugin_shared(
    bytes: std::sync::Arc<Vec<u8>>,
    target_filename: &str,
    expected_checksum: Option<u32>,
    max_bytes: u64,
) -> Result<VerifiedMyth2Plugin, String> {
    let cursor = std::io::Cursor::new(SharedArchiveBytes(bytes));
    verify_myth2_plugin_reader(
        Box::new(cursor),
        target_filename,
        expected_checksum,
        max_bytes,
    )
}

pub fn verify_myth2_plugin_slice(
    bytes: &[u8],
    target_filename: &str,
    expected_checksum: Option<u32>,
    max_bytes: u64,
) -> Result<VerifiedMyth2Plugin, String> {
    if mandrake_common::plugin_registry::is_protected_stock_archive_name(target_filename) {
        return Err(format!(
            "refused protected stock or patch name `{target_filename}`"
        ));
    }
    let file_size = bytes.len() as u64;
    if file_size > max_bytes {
        return Err(format!("{file_size} bytes exceeds limit of {max_bytes}"));
    }
    let mut header_cursor = std::io::Cursor::new(bytes);
    let header = SBMonoHeader::read(&mut header_cursor)
        .map_err(|e| format!("invalid Myth II plugin archive: {e}"))?;
    if !has_monolith_signature(&header) {
        return Err(format!(
            "invalid Myth II archive signature '{}'",
            header.signature
        ));
    }
    if u64::from(header.size) != file_size {
        return Err(format!(
            "archive size mismatch: file is {file_size} bytes but header claims {}",
            header.size
        ));
    }
    let dir_end = SBMonoHeader::SIZE
        .saturating_add(usize::from(header.entry_tag_count).saturating_mul(SBEntryTag::SIZE))
        .saturating_add(
            usize::from(header.tag_list_count).saturating_mul(crate::header::SBTagHeader::SIZE),
        );
    if dir_end > bytes.len() {
        return Err("invalid Myth II plugin archive: truncated directory".to_owned());
    }
    let reader = PrefixSizeReader {
        prefix: bytes[..dir_end].to_vec(),
        file_size,
        pos: 0,
    };
    verify_myth2_plugin_reader(
        Box::new(reader),
        target_filename,
        expected_checksum,
        max_bytes,
    )
}

pub fn verify_myth2_plugin_reader(
    reader: Box<dyn mandrake_common::SeekableRead + Send>,
    target_filename: &str,
    expected_checksum: Option<u32>,
    max_bytes: u64,
) -> Result<VerifiedMyth2Plugin, String> {
    if mandrake_common::plugin_registry::is_protected_stock_archive_name(target_filename) {
        return Err(format!(
            "refused protected stock or patch name `{target_filename}`"
        ));
    }
    let archive = TagArchive::from_reader(reader)
        .map_err(|e| format!("invalid Myth II plugin archive: {e}"))?;
    verify_myth2_plugin_archive(&archive, target_filename, expected_checksum, max_bytes)
}

pub fn verify_myth2_plugin_archive(
    archive: &TagArchive,
    target_filename: &str,
    expected_checksum: Option<u32>,
    max_bytes: u64,
) -> Result<VerifiedMyth2Plugin, String> {
    if mandrake_common::plugin_registry::is_protected_stock_archive_name(target_filename) {
        return Err(format!(
            "refused protected stock or patch name `{target_filename}`"
        ));
    }
    if archive.format() != ArchiveFormat::Myth2Monolith {
        return Err("archive is not a Myth II monolith".to_owned());
    }
    let file_size = archive.source_len();
    if file_size > max_bytes {
        return Err(format!("{file_size} bytes exceeds limit of {max_bytes}"));
    }
    let header = archive.header();
    if !has_monolith_signature(header) {
        return Err(format!(
            "invalid Myth II archive signature '{}'",
            header.signature
        ));
    }
    if u64::from(header.size) != file_size {
        return Err(format!(
            "archive size mismatch: file is {file_size} bytes but header claims {}",
            header.size
        ));
    }
    let header_name = header.name_as_str().trim().to_owned();
    let check_name = if header_name.is_empty() {
        target_filename
    } else {
        &header_name
    };
    if mandrake_common::plugin_registry::is_protected_stock_archive_name(check_name) {
        return Err(format!(
            "refused protected stock or patch header name `{check_name}`"
        ));
    }
    let kind = classify_myth2_archive(archive, check_name)
        .ok_or_else(|| format!("unsupported Myth II archive type {}", header.r#type))?;
    if matches!(
        kind,
        Myth2PluginKind::RequiredPatch | Myth2PluginKind::TflUnityPatch
    ) {
        return Err("refused protected patch archive".to_owned());
    }
    let checksum = u32::from_be_bytes(header.checksum);
    if checksum == 0 || checksum == u32::MAX {
        return Err(format!(
            "refused invalid Myth II plugin checksum 0x{checksum:08x}"
        ));
    }
    if let Some(expected) = expected_checksum.filter(|&c| c != 0)
        && checksum != expected
    {
        return Err(format!(
            "Myth II plugin checksum mismatch: archive has 0x{checksum:08x}, expected 0x{expected:08x}"
        ));
    }
    for tag in archive.list_tags() {
        let Some(end) = u64::from(tag.offset).checked_add(u64::from(tag.size)) else {
            return Err(format!("tag '{}' offset overflow", tag.name));
        };
        if end > file_size {
            return Err(format!(
                "tag '{}' extends past end of archive ({end} > {file_size})",
                tag.name
            ));
        }
    }
    Ok(VerifiedMyth2Plugin {
        plugin_name: check_name.to_owned(),
        checksum,
        header_type: header.r#type,
        kind,
        file_size,
    })
}
