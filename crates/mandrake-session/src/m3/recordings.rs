use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use mandrake_common::FourCC;
use mandrake_rec::m3::M3RecordingHeader;
use mandrake_rec::saved_game::Snapshot;
use mandrake_tag::TagArchive;

use crate::films::{FilmFile, FilmFolder, FilmGame, FilmPlugin, csstrcmp};
use crate::saves::{SaveFile, SaveFolder};
use crate::text::Text;

use super::{M3_LAST_RECORDING_FILE, level_header, level_name, level_subtitle, m3_string};

pub fn films_dir(game_dir: &Path) -> PathBuf {
    game_dir.join("recordings")
}

pub fn saves_dir(game_dir: &Path) -> PathBuf {
    game_dir.join("saved games")
}

pub fn look_up_film(archive: &TagArchive, game: &mut FilmGame) {
    game.plugins_missing = false;
    game.plugins_present = true;
    game.map_name = None;
    game.map_subtitle = None;
    game.version_of_id = i16::MAX;
    let Some(header) = level_header(archive, game.mesh) else {
        return;
    };
    game.map_name = Some(Text(level_name(archive, game.mesh, &header)));
    let subtitle = level_subtitle(archive, &header);
    game.map_subtitle = (!subtitle.is_empty()).then_some(Text(subtitle));
    game.art = header.level_picture_256;
    game.starting_locations = header.starting_locations;
}

fn game_from_m3_header(archive: &TagArchive, header: &M3RecordingHeader) -> FilmGame {
    let mut game = FilmGame {
        mode: header.mode,
        game_type: header.game_type,
        options: header.game_options_flags,
        time_limit: header.time_limit as i32,
        mesh: header.mesh_tag_id,
        difficulty: header.difficulty,
        planning_time: header.planning_time as i32,
        plugins: header
            .active_plugins
            .iter()
            .map(|p| FilmPlugin {
                name: p.name.clone(),
                url: p.url.clone(),
                checksum: p.checksum as i32,
            })
            .collect(),
        players: header
            .players
            .iter()
            .filter(|p| !p.name.is_empty())
            .map(|p| Text(p.name.as_bytes().to_vec()))
            .collect(),
        date: Text(header.timestamp.as_bytes().to_vec()),
        ..FilmGame::default()
    };
    look_up_film(archive, &mut game);
    game
}

fn validate_m3_header_prefix(data_offset: u64, prefix: &[u8; 0x1c], file_len: u64) -> Option<()> {
    let version = u16::from_be_bytes([prefix[0], prefix[1]]);
    if version != 3 {
        return None;
    }
    let commands_offset =
        u32::from_be_bytes([prefix[0x04], prefix[0x05], prefix[0x06], prefix[0x07]]);
    if (commands_offset as usize) < M3RecordingHeader::FIXED_HEADER_SIZE {
        return None;
    }
    if data_offset
        .checked_add(u64::from(commands_offset))
        .is_none_or(|end| end > file_len)
    {
        return None;
    }
    let thumb_offset = u32::from_be_bytes([prefix[0x0c], prefix[0x0d], prefix[0x0e], prefix[0x0f]]);
    let thumb_size = u32::from_be_bytes([prefix[0x10], prefix[0x11], prefix[0x12], prefix[0x13]]);
    if thumb_size > 0
        && (thumb_size < 4
            || data_offset
                .checked_add(u64::from(thumb_offset))
                .and_then(|s| s.checked_add(u64::from(thumb_size)))
                .is_none_or(|end| end > file_len))
    {
        return None;
    }
    let init_offset = u32::from_be_bytes([prefix[0x14], prefix[0x15], prefix[0x16], prefix[0x17]]);
    let init_size = u32::from_be_bytes([prefix[0x18], prefix[0x19], prefix[0x1a], prefix[0x1b]]);
    if init_size > 0
        && data_offset
            .checked_add(u64::from(init_offset))
            .and_then(|s| s.checked_add(u64::from(init_size)))
            .is_none_or(|end| end > file_len)
    {
        return None;
    }
    Some(())
}

fn has_m3_header_of_type(path: &Path, expected_type: FourCC) -> bool {
    let Ok(raw) = mandrake_common::game_vfs().open_reader(&path.to_string_lossy()) else {
        return false;
    };
    let mut reader = BufReader::new(raw);
    let mut tag = [0u8; M3RecordingHeader::TAG_HEADER_SIZE];
    if reader.read_exact(&mut tag).is_err() {
        return false;
    }
    if tag[36..40] != expected_type.0 || tag[60..64] != M3RecordingHeader::SIGNATURE.0 {
        return false;
    }
    let data_offset = u64::from(u32::from_be_bytes([tag[44], tag[45], tag[46], tag[47]]))
        .max(M3RecordingHeader::TAG_HEADER_SIZE as u64);
    let Ok(file_len) = reader.seek(SeekFrom::End(0)) else {
        return false;
    };
    if data_offset
        .checked_add(M3RecordingHeader::FIXED_HEADER_SIZE as u64)
        .is_none_or(|end| end > file_len)
    {
        return false;
    }
    if reader.seek(SeekFrom::Start(data_offset)).is_err() {
        return false;
    }
    let mut prefix = [0u8; 0x1c];
    if reader.read_exact(&mut prefix).is_err() {
        return false;
    }
    validate_m3_header_prefix(data_offset, &prefix, file_len).is_some()
}

fn read_m3_header_from_path(path: &Path, include_thumbnail: bool) -> Option<M3RecordingHeader> {
    let raw = mandrake_common::game_vfs()
        .open_reader(&path.to_string_lossy())
        .ok()?;
    let mut reader = BufReader::new(raw);
    if include_thumbnail {
        let (header, _) = M3RecordingHeader::read(&mut reader).ok()?;
        return Some(header);
    }

    let mut tag = [0u8; M3RecordingHeader::TAG_HEADER_SIZE];
    reader.read_exact(&mut tag).ok()?;
    if (tag[36..40] != M3RecordingHeader::TAG_TYPE.0
        && tag[36..40] != M3RecordingHeader::SAVE_TAG_TYPE.0)
        || tag[60..64] != M3RecordingHeader::SIGNATURE.0
    {
        return None;
    }
    let data_offset = u64::from(u32::from_be_bytes([tag[44], tag[45], tag[46], tag[47]]))
        .max(M3RecordingHeader::TAG_HEADER_SIZE as u64);
    let file_len = reader.seek(SeekFrom::End(0)).ok()?;
    if data_offset
        .checked_add(M3RecordingHeader::FIXED_HEADER_SIZE as u64)
        .is_none_or(|end| end > file_len)
    {
        return None;
    }
    reader.seek(SeekFrom::Start(data_offset)).ok()?;

    let mut buf =
        vec![0u8; M3RecordingHeader::TAG_HEADER_SIZE + M3RecordingHeader::FIXED_HEADER_SIZE];
    buf[..M3RecordingHeader::TAG_HEADER_SIZE].copy_from_slice(&tag);
    buf[44..48].copy_from_slice(&(M3RecordingHeader::TAG_HEADER_SIZE as u32).to_be_bytes());
    let hdr = &mut buf[M3RecordingHeader::TAG_HEADER_SIZE..];
    reader.read_exact(hdr).ok()?;
    let prefix: [u8; 0x1c] = hdr[..0x1c].try_into().ok()?;
    validate_m3_header_prefix(data_offset, &prefix, file_len)?;

    hdr[0x04..0x08].copy_from_slice(&(M3RecordingHeader::FIXED_HEADER_SIZE as u32).to_be_bytes());
    hdr[0x10..0x14].fill(0);
    hdr[0x18..0x1c].fill(0);
    let (header, _) = M3RecordingHeader::read(&mut Cursor::new(buf.as_slice())).ok()?;
    Some(header)
}

fn iter_dir_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let vfs = mandrake_common::game_vfs();
    let mut files = Vec::new();
    for entry in vfs.list_dir(&dir.to_string_lossy()) {
        if !vfs.is_file(&entry) {
            continue;
        }
        let path = PathBuf::from(&entry);
        let Some(name) = path.file_name() else {
            continue;
        };
        let bytes = name.to_string_lossy().as_bytes().to_vec();
        if bytes.starts_with(b".")
            || bytes
                .windows(4)
                .last()
                .is_some_and(|w| w.eq_ignore_ascii_case(b".tmp"))
        {
            continue;
        }
        files.push((path, bytes));
    }
    files
}

pub(super) fn has_m3_recording_of_type(
    ours: Option<&Path>,
    install: &Path,
    expected_type: FourCC,
) -> bool {
    let has_in = |dir: &Path| {
        iter_dir_files(dir)
            .into_iter()
            .any(|(path, _)| has_m3_header_of_type(&path, expected_type))
    };
    ours.is_some_and(has_in) || has_in(install)
}

pub fn scan_m3_films(
    our_films: Option<&Path>,
    install_films: &Path,
    archive: &TagArchive,
) -> FilmFolder {
    let mut seen_names: Vec<Vec<u8>> = Vec::new();
    let mut films: Vec<FilmFile> = Vec::new();
    let mut last: Option<FilmFile> = None;
    let mut last_exists = false;
    let mut local_zone: Option<crate::saves::LocalZone> = None;

    let mut add_dir = |dir: &Path| {
        for (path, file_name) in iter_dir_files(dir) {
            if seen_names
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&file_name))
            {
                continue;
            }
            let Some(header) = read_m3_header_from_path(&path, false) else {
                continue;
            };
            if header.tag_type != M3RecordingHeader::TAG_TYPE {
                continue;
            }
            seen_names.push(file_name.clone());
            let display = if header.name.is_empty() {
                file_name.clone()
            } else {
                header.name.as_bytes().to_vec()
            };
            let mut game = game_from_m3_header(archive, &header);
            if game.date.0.is_empty() {
                let modified = file_mtime_secs(&path);
                if modified > 0 {
                    let zone = local_zone.get_or_insert_with(crate::saves::LocalZone::system);
                    game.date = Text(crate::saves::date_string(modified, zone).into_bytes());
                }
            }
            let film = FilmFile {
                path,
                file_name: file_name.clone(),
                name: Text(display),
                game,
            };
            if file_name.eq_ignore_ascii_case(M3_LAST_RECORDING_FILE) {
                last_exists = true;
                if film.game.map_name.is_some() && last.is_none() {
                    last = Some(film.clone());
                }
            }
            films.push(film);
        }
    };

    if let Some(ours) = our_films {
        add_dir(ours);
    }
    add_dir(install_films);

    films.sort_by(|a, b| csstrcmp(&a.file_name, &b.file_name));

    let names = films.iter().map(|f| f.name.clone()).collect();
    let file_names = films.iter().map(|f| f.file_name.clone()).collect();
    let any = !films.is_empty();
    let untitled = m3_string(archive, FourCC(*b"inrf"), 2)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| b"Untitled Replay".to_vec());

    FilmFolder {
        films,
        last,
        any,
        last_exists,
        names,
        file_names,
        last_name: Text(M3_LAST_RECORDING_FILE.to_vec()),
        untitled: Text(untitled),
    }
}

fn file_mtime_secs(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn scan_m3_saves(
    our_saves: Option<&Path>,
    install_saves: &Path,
    archive: &TagArchive,
) -> SaveFolder {
    let mut seen_names: Vec<Vec<u8>> = Vec::new();
    let mut saves: Vec<SaveFile> = Vec::new();

    let mut add_dir = |dir: &Path| {
        for (path, file_name) in iter_dir_files(dir) {
            if seen_names
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&file_name))
            {
                continue;
            }
            let Some(header) = read_m3_header_from_path(&path, true) else {
                continue;
            };
            if header.tag_type != M3RecordingHeader::SAVE_TAG_TYPE {
                continue;
            }
            seen_names.push(file_name.clone());
            let display = if header.name.is_empty() {
                file_name.clone()
            } else {
                header.name.as_bytes().to_vec()
            };
            let modified = file_mtime_secs(&path);
            let date = if !header.timestamp.is_empty() {
                Text(header.timestamp.as_bytes().to_vec())
            } else {
                Text::default()
            };
            let snapshot = header.thumbnail.as_ref().map(|t| Snapshot {
                width: u32::from(t.width),
                height: u32::from(t.height),
                rgba: t.to_rgba(),
            });
            let game = game_from_m3_header(archive, &header);
            saves.push(SaveFile {
                path,
                name: Text(display),
                modified,
                date,
                game,
                end_tick: header.end_tick,
                veterans: header
                    .monster_initializers
                    .iter()
                    .cloned()
                    .map(Into::into)
                    .collect(),
                snapshot,
                subgroup: header.tag_id,
            });
        }
    };

    if let Some(ours) = our_saves {
        add_dir(ours);
    }
    add_dir(install_saves);

    saves.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| csstrcmp(&a.name.0, &b.name.0))
    });

    let any = !saves.is_empty();
    let new_name = m3_string(archive, FourCC(*b"inrf"), 1)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| b"New Saved Game".to_vec());

    SaveFolder {
        saves,
        any,
        new_name: Text(new_name),
    }
}

pub fn film(
    header: &M3RecordingHeader,
    name: &str,
    end_tick: u32,
    commands: &[mandrake_rec::CommandPacket],
) -> Result<Vec<u8>, mandrake_common::M2Error> {
    let mut out_header = header.clone();
    out_header.name = name.to_owned();
    out_header.version = 3;
    out_header.mode = 1;
    out_header.end_tick = end_tick;
    let rec = mandrake_rec::m3::M3Recording {
        header: out_header,
        tick_commands: mandrake_rec::TickCommands::group(commands),
    };
    rec.to_bytes()
}
