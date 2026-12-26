use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use mandrake_common::FourCC;
use mandrake_rec::m3::{M3Recording, M3RecordingHeader};
use mandrake_rec::saved_game::Snapshot;
use mandrake_session::Text;
use mandrake_session::films::FilmGame;
use mandrake_session::m3::{M3_LAST_RECORDING_FILE, look_up_film};
use mandrake_session::saves::{LocalZone, SaveFile, date_string};
use mandrake_tag::TagArchive;

const MAX_FILM_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn current_m3_timestamp() -> String {
    let now = crate::clock::SystemTime::now()
        .duration_since(crate::clock::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    date_string(now, &LocalZone::system())
}

fn validate_single_file_name(file_name: &[u8]) -> std::io::Result<String> {
    let name = String::from_utf8_lossy(file_name).into_owned();
    if name.is_empty() || name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid file name: {name:?}"),
        ));
    }
    Ok(name)
}

fn atomic_write(dir: &Path, file_name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let target = dir.join(file_name);
    let tmp = dir.join(format!("{file_name}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &target)?;
    Ok(target)
}

fn retag_m3_header(file: &mut [u8], tag_name: &[u8], tag_id: Option<FourCC>) {
    let name_slot = &mut file[4..36];
    name_slot.fill(0);
    let len = tag_name.len().min(31);
    name_slot[..len].copy_from_slice(&tag_name[..len]);
    if let Some(id) = tag_id {
        file[40..44].copy_from_slice(&id.0);
    }
}

pub(super) fn read_bounded_film(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("film exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

fn read_m3_film_subgroup_prefix(path: &Path) -> Option<(Vec<u8>, FourCC)> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut tag = [0u8; M3RecordingHeader::TAG_HEADER_SIZE];
    file.read_exact(&mut tag).ok()?;
    let is_tag = (tag[36..40] == M3RecordingHeader::TAG_TYPE.0
        || tag[36..40] == M3RecordingHeader::SAVE_TAG_TYPE.0)
        && tag[60..64] == M3RecordingHeader::SIGNATURE.0;
    if !is_tag {
        return None;
    }
    let data_offset = u64::from(u32::from_be_bytes([tag[44], tag[45], tag[46], tag[47]]))
        .max(M3RecordingHeader::TAG_HEADER_SIZE as u64);
    file.seek(SeekFrom::Start(data_offset)).ok()?;
    let mut body = [0u8; 0x1c];
    file.read_exact(&mut body).ok()?;
    let version = u16::from_be_bytes([body[0], body[1]]);
    let thumb_off = u32::from_be_bytes([body[0x0c], body[0x0d], body[0x0e], body[0x0f]]) as usize;
    let thumb_sz = u32::from_be_bytes([body[0x10], body[0x11], body[0x12], body[0x13]]) as usize;
    if version != 3 || thumb_off != M3RecordingHeader::FIXED_HEADER_SIZE || thumb_sz < 320 * 240 * 4
    {
        return None;
    }
    let name_end = tag[4..36].iter().position(|&b| b == 0).unwrap_or(32);
    let id = FourCC([tag[40], tag[41], tag[42], tag[43]]);
    Some((tag[4..4 + name_end].to_vec(), id))
}

pub(super) fn scan_taken_subgroups(dir: &Path) -> Vec<(Vec<u8>, FourCC)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Some(found) = read_m3_film_subgroup_prefix(&path) {
            out.push(found);
        }
    }
    out
}

pub(crate) fn write_m3_last_recording(dir: &Path, rec: &M3Recording) -> std::io::Result<PathBuf> {
    let bytes = rec
        .to_bytes()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    let name = String::from_utf8_lossy(M3_LAST_RECORDING_FILE);
    atomic_write(dir, &name, &bytes)
}

pub(crate) fn save_m3_last_film(
    ours: &Path,
    install_films: &Path,
    name: &[u8],
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind};
    let (tag_name, file_name, _) = mandrake_rec::writer::save_names(name)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty film name"))?;
    if file_name.eq_ignore_ascii_case(M3_LAST_RECORDING_FILE) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "cannot overwrite Last Recording",
        ));
    }
    let last_name = String::from_utf8_lossy(M3_LAST_RECORDING_FILE);
    let src = if ours.join(last_name.as_ref()).is_file() {
        ours.join(last_name.as_ref())
    } else {
        install_films.join(last_name.as_ref())
    };
    let mut bytes = read_bounded_film(&src, MAX_FILM_BYTES)?;
    if !M3RecordingHeader::is_m3_film(&bytes) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "Last Recording is not a valid Myth III film",
        ));
    }
    let existing = scan_taken_subgroups(ours);
    let taken: Vec<FourCC> = existing.iter().map(|(_, id)| *id).collect();
    let id = existing
        .iter()
        .find(|(n, _)| n == &tag_name)
        .map(|(_, id)| *id)
        .unwrap_or_else(|| mandrake_rec::writer::subgroup_for_name(&tag_name, &taken));
    retag_m3_header(&mut bytes, &tag_name, Some(id));
    let file_str = validate_single_file_name(&file_name)?;
    atomic_write(ours, &file_str, &bytes)?;
    Ok(file_name)
}

pub(crate) fn delete_m3_file(dir: &Path, file_name: &[u8]) -> std::io::Result<()> {
    let name = validate_single_file_name(file_name)?;
    std::fs::remove_file(dir.join(name))
}

pub(crate) fn rename_m3_film(
    ours: &Path,
    file_name: &[u8],
    new_name: &[u8],
    existing: &[Vec<u8>],
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind};
    let old_name = validate_single_file_name(file_name)?;
    let (tag_name, new_file, _) = mandrake_rec::writer::save_names(new_name)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty film name"))?;
    let same = new_file == file_name;
    if !same
        && (new_file.eq_ignore_ascii_case(M3_LAST_RECORDING_FILE)
            || existing.iter().any(|f| f.eq_ignore_ascii_case(&new_file)))
    {
        return Ok(file_name.to_vec());
    }
    let old_path = ours.join(&old_name);
    let mut bytes = read_bounded_film(&old_path, MAX_FILM_BYTES)?;
    if !M3RecordingHeader::is_m3_film(&bytes) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "not a valid Myth III film",
        ));
    }
    retag_m3_header(&mut bytes, &tag_name, None);
    let new_str = validate_single_file_name(&new_file)?;
    atomic_write(ours, &new_str, &bytes)?;
    if !same {
        let _ = std::fs::remove_file(&old_path);
    }
    Ok(new_file)
}

pub(crate) fn write_m3_save_file(
    ours: &Path,
    archive: &TagArchive,
    name: &[u8],
    rec: &mut M3Recording,
) -> std::io::Result<SaveFile> {
    use std::io::{Error, ErrorKind};
    let (tag_name, file_name, _) = mandrake_rec::writer::save_names(name)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty save name"))?;
    let existing = scan_taken_subgroups(ours);
    let taken: Vec<FourCC> = existing.iter().map(|(_, id)| *id).collect();
    let id = existing
        .iter()
        .find(|(n, _)| n == &tag_name)
        .map(|(_, id)| *id)
        .unwrap_or_else(|| mandrake_rec::writer::subgroup_for_name(&tag_name, &taken));

    rec.header.name = String::from_utf8_lossy(&tag_name).into_owned();
    rec.header.tag_type = M3RecordingHeader::SAVE_TAG_TYPE;
    rec.header.tag_id = id;
    rec.header.version = 3;
    rec.header.sub_version = 1;
    if rec.header.timestamp.is_empty() {
        rec.header.timestamp = current_m3_timestamp();
    }

    let bytes = rec
        .to_bytes()
        .map_err(|e| Error::new(ErrorKind::InvalidData, e.to_string()))?;
    let file_str = validate_single_file_name(&file_name)?;
    let path = atomic_write(ours, &file_str, &bytes)?;

    let modified = crate::clock::SystemTime::now()
        .duration_since(crate::clock::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let snapshot = rec.header.thumbnail.as_ref().map(|t| Snapshot {
        width: u32::from(t.width),
        height: u32::from(t.height),
        rgba: t.to_rgba(),
    });
    let mut game = FilmGame {
        mode: rec.header.mode,
        game_type: rec.header.game_type,
        options: rec.header.game_options_flags,
        time_limit: rec.header.time_limit as i32,
        mesh: rec.header.mesh_tag_id,
        difficulty: rec.header.difficulty,
        planning_time: rec.header.planning_time as i32,
        ..FilmGame::default()
    };
    look_up_film(archive, &mut game);

    Ok(SaveFile {
        path,
        name: Text(tag_name),
        modified,
        date: Text(rec.header.timestamp.as_bytes().to_vec()),
        game,
        end_tick: rec.header.end_tick,
        veterans: rec
            .header
            .monster_initializers
            .iter()
            .cloned()
            .map(Into::into)
            .collect(),
        snapshot,
        subgroup: id,
    })
}
