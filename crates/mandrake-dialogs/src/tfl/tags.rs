use mandrake_common::FourCC;
use mandrake_tag::TagArchive;

use super::{SERD, net};

pub(crate) fn tag_data(archive: &TagArchive, group: &[u8; 4], id: FourCC) -> Option<Vec<u8>> {
    if group == b"stli"
        && id == DELETE_QUESTIONS
        && archive.find_tag_by_id(FourCC::new(*group), id).is_none()
    {
        return delete_questions(archive);
    }
    let e = archive.find_tag_by_id(FourCC::new(*group), id)?;
    let data = archive.get_tag_data(e).ok()?;
    if group == b"stli"
        && (id == RESTORING_STRINGS
            || id == TRADE_STRINGS
            || id == METASERVER_STRINGS
            || id == NET_STRINGS)
    {
        return Some(mandrake_session::tfl::style_codes(&data));
    }
    if group == b"stli" && id == GAME_OPTION_STRINGS {
        return Some(game_option_strings(&data));
    }
    if group == b"bina" && id == SERD {
        return Some(with_rename_film(&data));
    }
    if group == b"bina" && id == net::NESP {
        return Some(convert_dialog_style_codes(&data));
    }
    Some(data)
}

pub(super) fn convert_dialog_style_codes(data: &[u8]) -> Vec<u8> {
    use mandrake_tag::dialog::{DIALOG_HEADER_SIZE as HEADER, DIALOG_ITEM_SIZE as ITEM};
    let Some(count) = data
        .get(2..4)
        .map(|b| i16::from_be_bytes([b[0], b[1]]))
        .and_then(|c| usize::try_from(c).ok())
    else {
        return data.to_vec();
    };
    let tail = HEADER + ITEM * count;
    if data.len() <= tail {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(&data[..tail]);
    out.extend_from_slice(&mandrake_session::tfl::style_codes(&data[tail..]));
    out
}

pub(super) fn with_rename_film(data: &[u8]) -> Vec<u8> {
    use crate::screens::films::{RENAME, REPLAY_LAST, VIEW};
    use mandrake_tag::dialog::{DIALOG_HEADER_SIZE as HEADER, DIALOG_ITEM_SIZE as ITEM};
    let be16 = |o: usize| data.get(o..o + 2).map(|b| i16::from_be_bytes([b[0], b[1]]));
    let Some(count) = be16(2).and_then(|c| usize::try_from(c).ok()) else {
        return data.to_vec();
    };
    let tail = HEADER + ITEM * count;
    if data.len() < tail {
        return data.to_vec();
    }
    let at = |id: i16| {
        (0..count)
            .map(|i| HEADER + ITEM * i)
            .find(|&o| be16(o + 6) == Some(id))
    };
    let (Some(view), Some(replay), None) = (at(VIEW), at(REPLAY_LAST), at(RENAME)) else {
        return data.to_vec();
    };
    let step = be16(replay + 0x12).unwrap_or(0) - be16(view + 0x12).unwrap_or(0);
    let mut item = data[replay..replay + ITEM].to_vec();
    item[6..8].copy_from_slice(&RENAME.to_be_bytes());
    for o in [0x12, 0x16] {
        let x = i16::from_be_bytes([item[o], item[o + 1]]) + step;
        item[o..o + 2].copy_from_slice(&x.to_be_bytes());
    }
    let mut names_end = tail;
    for _ in 0..count {
        match data[names_end..].iter().position(|&b| b == 0) {
            Some(n) => names_end += n + 1,
            None => return data.to_vec(),
        }
    }
    let mut out = Vec::with_capacity(data.len() + ITEM + RENAME_FILM.len() + 1);
    out.extend_from_slice(&data[..2]);
    out.extend_from_slice(&((count + 1) as i16).to_be_bytes());
    out.extend_from_slice(&data[4..tail]);
    out.extend_from_slice(&item);
    out.extend_from_slice(&data[tail..names_end]);
    out.extend_from_slice(RENAME_FILM);
    out.push(0);
    out.extend_from_slice(&data[names_end..]);
    out
}

pub(super) const RENAME_FILM: &[u8] = b"Rename Film";

pub(super) const DELETE_QUESTIONS: FourCC = FourCC(*b"irp!");

pub(super) fn delete_questions(archive: &TagArchive) -> Option<Vec<u8>> {
    let e = archive.find_tag_by_id(FourCC(*b"bina"), crate::screens::film_manage::SU01)?;
    let def =
        mandrake_tag::dialog::DialogDefinition::from_bytes(&archive.get_tag_data(e).ok()?).ok()?;
    let text = &def.item(crate::screens::film_manage::QUESTION as u32)?.name;
    let at = text.windows(2).position(|w| w == b"^0")?;
    let line = [&text[..at], b"%s", &text[at + 2..]].concat();
    let mut out = [line.as_slice(); 4].join(&b'\r');
    out.push(0);
    Some(out)
}

pub(super) const GAME_OPTION_STRINGS: FourCC = FourCC(*b"ingo");

pub(super) fn game_option_strings(data: &[u8]) -> Vec<u8> {
    const TFL_LINES: usize = 29;
    let lines = mandrake_tag::mesh_links::string_list_lines(data);
    if lines.len() != TFL_LINES {
        return data.to_vec();
    }
    let mut out: Vec<&[u8]> = lines.iter().map(Vec::as_slice).collect();
    out.insert(11, b"Deathmatch");
    for (at, line) in [
        (23, &b"No Alliances"[..]),
        (24, b"Server is Neutral Observer"),
        (25, b"No Overhead Map"),
        (26, b"Deathmatch"),
    ] {
        out.insert(at, line);
    }
    let mut joined = out.join(&b'\r');
    joined.push(0);
    mandrake_session::tfl::style_codes(&joined)
}

pub(super) const TRADE_STRINGS: FourCC = FourCC(*b"inut");
pub(super) const RESTORING_STRINGS: FourCC = FourCC(*b"in05");
pub(super) const METASERVER_STRINGS: FourCC = FourCC(*b"inms");
pub(super) const NET_STRINGS: FourCC = FourCC(*b"inmn");
pub(super) const METASERVER_ROOM_ART: FourCC = FourCC(*b"inrg");
