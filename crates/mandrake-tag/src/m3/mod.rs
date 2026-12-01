pub mod defs;
pub mod grsp;
pub mod jpeg;
pub mod lighting;
pub mod skan;
pub mod skmd;
pub mod spri;
pub mod txst;

pub use defs::{
    M3_MARKER_TYPE_LOCAL_PROJ_GROUP, M3_MARKER_TYPE_PROJECTILE, M3LpgrTag, M3MeshHeader, M3MeshTag,
    M3MonsterVisuals, M3ProjectileTag, M3SceneryTag, M3UnitTag,
};
pub use grsp::{GrspSlot, GrspTag};
pub use jpeg::{
    DecodedJpeg, M3JpegTag, MAX_JPEG_DIMENSION, decode_jfif_luma, decode_jfif_rgb, decode_jfif_rgba,
};
pub use lighting::{GlliTag, LoliTag, MeefTag};
pub use skan::{
    SkanAnimation, SkanBone, SkanBonePose, SkanFrame, SkanState, SkanStateAnim, SkanTag,
};
pub use skmd::{SkmdBone, SkmdGroupDesc, SkmdPart, SkmdTag};
pub use spri::{SpriAnimation, SpriLayer, SpriTag};
pub use txst::{TxstFormat, TxstStack, TxstTag, TxstTexture};

use std::path::{Path, PathBuf};

use mandrake_common::M2Error;

use crate::TagArchive;
use crate::header::SBMonoHeader;

pub const M3_BASE_ARCHIVES: [&str; 4] = [
    "small_localized.tag",
    "large_localized.tag",
    "large.tag",
    "small.tag",
];

pub const M3_PATCH_ARCHIVE: &str = "ffPatch.tag";

fn is_dng2_archive(path: &Path) -> bool {
    let vfs = mandrake_common::game_vfs();
    let s = path.to_string_lossy();
    if !vfs.is_file(&s) {
        return false;
    }
    vfs.open_reader(&s)
        .ok()
        .and_then(|mut f| SBMonoHeader::read(&mut f).ok())
        .is_some_and(|h| {
            h.signature == SBMonoHeader::SIG_DNG2 || h.signature == SBMonoHeader::SIG_MTH2
        })
}

pub fn is_m3_data_dir(game_dir: &Path) -> bool {
    is_dng2_archive(&game_dir.join("tags").join("small.tag"))
}

pub fn m3_tag_files(game_dir: &Path) -> Vec<PathBuf> {
    let tags = game_dir.join("tags");
    let mut paths: Vec<PathBuf> = M3_BASE_ARCHIVES
        .iter()
        .map(|name| tags.join(name))
        .filter(|p| is_dng2_archive(p))
        .collect();

    let patch = game_dir.join("plugins").join(M3_PATCH_ARCHIVE);
    if is_dng2_archive(&patch) {
        paths.push(patch);
    }
    paths
}

pub fn open_m3_tags(game_dir: &Path) -> Result<TagArchive, M2Error> {
    let mut files = m3_tag_files(game_dir).into_iter();
    let first = files.next().ok_or_else(|| {
        M2Error::TagParse(format!(
            "no Myth III .tag archives found in {}",
            game_dir.display()
        ))
    })?;
    let vfs = mandrake_common::game_vfs();
    let open = |p: &Path| TagArchive::open(vfs, &p.to_string_lossy());
    let overrides = files.map(|p| open(&p)).collect::<Result<Vec<_>, _>>()?;
    Ok(open(&first)?.with_overrides(overrides))
}

pub(crate) fn be_f32(data: &[u8], offset: usize) -> Option<f32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = data.get(offset..end)?.try_into().ok()?;
    Some(f32::from_be_bytes(bytes))
}

pub(crate) fn le_u32(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = data.get(offset..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}
