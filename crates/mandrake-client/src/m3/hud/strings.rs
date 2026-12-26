use std::collections::HashMap;

use mandrake_common::FourCC;
use mandrake_tag::font::{self, Bitmap32, FontFamily, TextLocale};
use mandrake_tag::m3::M3MeshTag;
use mandrake_tag::{CollectionTag, Rect, StringListTag, TagArchive};
use mandrake_view::interface_bitmap::{self, InterfaceArt};

use super::*;

pub fn load_m3_mission_title_lines(archive: &TagArchive, mesh: &M3MeshTag) -> Vec<String> {
    let Some(stli_id) = mesh.string_list_tag else {
        return Vec::new();
    };
    let Some(entry) = archive.find_tag_by_id(FourCC(*b"stli"), stli_id) else {
        return Vec::new();
    };
    let Ok(raw) = archive.get_tag_data(entry) else {
        return Vec::new();
    };
    let Ok(list) = StringListTag::from_bytes(&raw) else {
        return Vec::new();
    };
    let raw_lines: Vec<String> = list
        .strings
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    if raw_lines.len() >= 4 {
        vec![
            raw_lines[0].clone(),
            format!("{}, {}", raw_lines[1], raw_lines[2]),
            raw_lines[3].clone(),
        ]
    } else {
        raw_lines
    }
}

pub(super) struct M3HudStrings {
    pub(super) pause: String,
    pub(super) hints: String,
    pub(super) set: String,
}

impl Default for M3HudStrings {
    fn default() -> Self {
        Self {
            pause: "Pause".to_owned(),
            hints: "Hints".to_owned(),
            set: "Set".to_owned(),
        }
    }
}

impl M3HudStrings {
    pub(super) fn from_archive(archive: &TagArchive) -> Self {
        let mut out = Self::default();
        let Some(entry) = archive.find_tag_by_id(FourCC(*b"stli"), INGA_STLI_ID) else {
            return out;
        };
        let Ok(raw) = archive.get_tag_data(entry) else {
            return out;
        };
        let Ok(list) = StringListTag::from_bytes(&raw) else {
            return out;
        };
        if let Some(s) = list.get(0) {
            out.pause = s.to_owned();
        }
        if let Some(s) = list.get(1) {
            out.hints = s.to_owned();
        }
        if let Some(s) = list.get(2) {
            out.set = s.to_owned();
        }
        out
    }
}

pub(super) fn load_font_family(archive: &TagArchive, candidates: &[FourCC]) -> Option<FontFamily> {
    for &id in candidates {
        if let Ok(family) = FontFamily::load(id, |fid| {
            let entry = archive.find_tag_by_id(FourCC(*b"font"), fid)?;
            archive.get_tag_data(entry).ok()
        }) {
            return Some(family);
        }
    }
    None
}

pub(super) fn load_locale(archive: &TagArchive) -> TextLocale {
    archive
        .find_tag_by_id(FourCC(*b"stli"), font::TEXT_LOCALE_ID)
        .and_then(|e| archive.get_tag_data(e).ok())
        .map(|d| TextLocale::from_stli_bytes(&d))
        .unwrap_or_else(|| TextLocale::from_stli_bytes(&[]))
}

pub(crate) fn load_m3_console_font_and_locale(
    archive: &TagArchive,
) -> (Option<FontFamily>, TextLocale) {
    let font = load_font_family(
        archive,
        &[
            FourCC(*b"m3s1"),
            FourCC(*b"m3sb"),
            FourCC(*b"co#1"),
            FourCC(*b"ti1p"),
            FourCC(*b"m3s2"),
            FourCC(*b"co1b"),
        ],
    );
    let locale = load_locale(archive);
    (font, locale)
}

pub(super) fn load_m3_visibility_stencils(archive: &TagArchive) -> HashMap<FourCC, i16> {
    let mut out = HashMap::new();
    for entry in archive.find_tags_by_type(FourCC(*b"mons")) {
        let Ok(raw) = archive.get_tag_data(entry) else {
            continue;
        };
        if let Some(b) = raw.get(0x1f0..0x1f2) {
            out.insert(entry.tag_id, i16::from_be_bytes([b[0], b[1]]));
        }
    }
    out
}

pub(super) fn load_overhead_map_rgba(
    archive: &TagArchive,
    mesh: &M3MeshTag,
    fallback_landscape: Option<(u32, u32, &[u8])>,
) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(id) = mesh.map_art_tag
        && let Some(entry) = archive.find_tag_by_id(FourCC(*b".256"), id)
        && let Ok(raw) = archive.get_tag_data(entry)
        && let Ok(coll) = CollectionTag::from_bytes(&raw)
        && let Some(frame) = coll.frame(0)
        && frame.width > 0
        && frame.height > 0
    {
        let palette = coll.palette();
        let w = u32::from(frame.width);
        let h = u32::from(frame.height);
        let expected_pixels = usize::try_from(w)
            .ok()
            .and_then(|ww| ww.checked_mul(usize::try_from(h).ok()?));
        let expected_bytes = expected_pixels.and_then(|n| n.checked_mul(4));
        if let (Some(expected_pixels), Some(expected_bytes)) = (expected_pixels, expected_bytes)
            && frame.pixels.len() >= expected_pixels
        {
            let mut rgba = Vec::with_capacity(expected_bytes);
            for &idx in &frame.pixels[..expected_pixels] {
                if idx == 0 {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    let c = palette.get(idx as usize).copied().unwrap_or([0, 0, 0, 255]);
                    rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
            return Some((w, h, rgba));
        }
    }

    let (lw, lh, src) = fallback_landscape?;
    resample_fallback_overhead_rgba(lw, lh, src)
}

pub(super) fn resample_fallback_overhead_rgba(
    lw: u32,
    lh: u32,
    src: &[u8],
) -> Option<(u32, u32, Vec<u8>)> {
    if lw == 0 || lh == 0 {
        return None;
    }
    let src_bytes = usize::try_from(lw)
        .ok()?
        .checked_mul(usize::try_from(lh).ok()?)?
        .checked_mul(4)?;
    if src.len() < src_bytes {
        return None;
    }
    let out_w = 256u32;
    let out_h = 256u32;
    let out_bytes = (out_w as usize)
        .checked_mul(out_h as usize)?
        .checked_mul(4)?;
    let mut out = vec![0u8; out_bytes];
    for y in 0..out_h {
        let sy =
            ((u64::from(y) * u64::from(lh)) / u64::from(out_h)).min(u64::from(lh - 1)) as usize;
        for x in 0..out_w {
            let sx =
                ((u64::from(x) * u64::from(lw)) / u64::from(out_w)).min(u64::from(lw - 1)) as usize;
            let si = (sy * (lw as usize) + sx) * 4;
            let di = ((y as usize) * (out_w as usize) + (x as usize)) * 4;
            out[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    Some((out_w, out_h, out))
}

pub(super) fn encode_mac_roman(s: &str) -> Vec<u8> {
    mandrake_common::mac_roman::encode(s)
}

pub fn compute_team_vitality_pct(units: &[(i16, bool, i16, i16)], team: i16) -> u8 {
    let mut total_max: i64 = 0;
    let mut total_cur: i64 = 0;
    for &(unit_team, alive, vitality, max_vitality) in units {
        if unit_team != team || max_vitality <= 0 {
            continue;
        }
        total_max += i64::from(max_vitality);
        if alive {
            total_cur += i64::from(vitality.clamp(0, max_vitality));
        }
    }
    if total_max <= 0 {
        return 100;
    }
    ((total_cur * 100 + total_max / 2) / total_max).clamp(0, 100) as u8
}

#[derive(Debug, Clone)]
pub struct M3SelectedUnitInfo<'a> {
    pub singular_name: &'a str,
    pub plural_name: &'a str,
    pub individual_name: Option<&'a str>,
    pub owner_name: Option<&'a str>,
    pub flavor: Option<&'a str>,
    pub portrait_tag: Option<FourCC>,
    pub ammo_icon_tag: Option<FourCC>,
    pub ammo_remaining: i8,
    pub is_local_team: bool,
    pub vitality: i16,
    pub max_vitality: i16,
    pub kills: u32,
    pub experience: i16,
    pub levels_survived: u8,
}

pub fn format_selected_unit_summary(
    units: &[M3SelectedUnitInfo<'_>],
) -> Option<M3SelectedUnitSummary> {
    if units.is_empty() {
        return None;
    }
    if units.len() == 1 {
        let u = &units[0];
        let mut heading = match u.individual_name.filter(|n| !n.is_empty()) {
            Some(name) if !name.eq_ignore_ascii_case(u.singular_name) => {
                format!("{name} ({})", u.singular_name)
            }
            Some(name) => name.to_owned(),
            None => u.singular_name.to_owned(),
        };
        if let Some(owner) = u.owner_name.map(str::trim).filter(|s| !s.is_empty()) {
            heading.push(' ');
            heading.push_str(owner);
        }
        let vit_pct = if u.max_vitality > 0 {
            ((i32::from(u.vitality.clamp(0, u.max_vitality)) * 100 + i32::from(u.max_vitality) / 2)
                / i32::from(u.max_vitality))
            .clamp(0, 100)
        } else {
            100
        };
        let details = format!("Vitality: {vit_pct}%   Kills: {}", u.kills);
        let description = u
            .flavor
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let ammo_icon = if u.is_local_team && u.ammo_remaining > 0 {
            u.ammo_icon_tag.map(|tag| (tag, u.ammo_remaining as u16))
        } else {
            None
        };
        let experience = u.experience.max(0) as u32;
        return Some(M3SelectedUnitSummary {
            heading,
            details,
            description,
            portrait_tag: u.portrait_tag,
            total_kills: u.kills,
            experience,
            levels_survived: u.levels_survived,
            is_veteran: u.levels_survived > 0,
            single_selection: true,
            ammo_icon,
        });
    }

    let mut groups: Vec<(&str, &str, usize, Option<FourCC>)> = Vec::new();
    let mut total_cur: i64 = 0;
    let mut total_max: i64 = 0;
    let mut total_kills: u32 = 0;
    let mut total_experience: u32 = 0;
    let mut max_levels_survived: u8 = 0;
    let mut any_veteran = false;
    for u in units {
        if let Some(g) = groups.iter_mut().find(|g| g.0 == u.singular_name) {
            g.2 += 1;
            if g.3.is_none() {
                g.3 = u.portrait_tag;
            }
        } else {
            groups.push((u.singular_name, u.plural_name, 1, u.portrait_tag));
        }
        if u.max_vitality > 0 {
            total_max += i64::from(u.max_vitality);
            total_cur += i64::from(u.vitality.clamp(0, u.max_vitality));
        }
        total_kills = total_kills.saturating_add(u.kills);
        total_experience = total_experience.saturating_add(u.experience.max(0) as u32);
        max_levels_survived = max_levels_survived.max(u.levels_survived);
        if u.levels_survived > 0 {
            any_veteran = true;
        }
    }
    let heading = if groups.len() == 1 {
        format!("{} {}", units.len(), groups[0].1)
    } else {
        let breakdown: Vec<String> = groups
            .iter()
            .take(3)
            .map(|&(s, p, count, _)| format!("{count} {}", if count == 1 { s } else { p }))
            .collect();
        let suffix = if groups.len() > 3 { ", ..." } else { "" };
        format!("{}{suffix}", breakdown.join(", "))
    };
    let portrait_tag = groups.iter().max_by_key(|g| g.2).and_then(|g| g.3);
    let avg_pct = if total_max > 0 {
        ((total_cur * 100 + total_max / 2) / total_max).clamp(0, 100)
    } else {
        100
    };
    let details = format!("Avg Vitality: {avg_pct}%   Kills: {total_kills}");
    let mut names = String::new();
    for u in units {
        let Some(name) = u.individual_name.map(str::trim).filter(|n| !n.is_empty()) else {
            continue;
        };
        if !names.is_empty() {
            names.push_str(", ");
        }
        names.push_str(name);
    }
    let description = if names.is_empty() {
        None
    } else {
        names.push('.');
        Some(names)
    };
    Some(M3SelectedUnitSummary {
        heading,
        details,
        description,
        portrait_tag,
        total_kills,
        experience: total_experience,
        levels_survived: max_levels_survived,
        is_veteran: any_veteran,
        single_selection: false,
        ammo_icon: None,
    })
}

pub(super) fn hud_button_frame(enabled: bool, active: bool, hovered: bool, pressed: bool) -> i32 {
    if pressed {
        1
    } else if active || hovered {
        2
    } else if enabled {
        0
    } else {
        1
    }
}

pub(super) fn top_bar_experience_icon_sequences(experience: u32, levels_survived: u8) -> Vec<i32> {
    let mut seqs = Vec::with_capacity(MAX_TOP_BAR_ICONS);
    if levels_survived > 0 && seqs.len() < MAX_TOP_BAR_ICONS {
        seqs.push(SEQ_ICON_VETERAN);
    }
    let mut rem = experience;
    for (value, seq) in [
        (100, SEQ_ICON_COMET),
        (25, SEQ_ICON_CROWN),
        (5, SEQ_ICON_SHIELD1),
        (1, SEQ_ICON_SWORD1),
    ] {
        while rem >= value && seqs.len() < MAX_TOP_BAR_ICONS {
            seqs.push(seq);
            rem -= value;
        }
    }
    seqs
}

pub(super) fn draw_top_bar_icons(
    bmp: &mut Bitmap32,
    art: Option<&InterfaceArt>,
    ammo_icon_art: Option<&InterfaceArt>,
    min_x: i32,
    main_right: i32,
    summary: &M3SelectedUnitSummary,
) -> (i32, Option<u16>) {
    if !summary.single_selection {
        return (main_right, None);
    }
    let mut icons: Vec<(&InterfaceArt, i32)> = Vec::with_capacity(MAX_TOP_BAR_ICONS);
    if let Some(igam) = art {
        let levels = if summary.levels_survived > 0 {
            summary.levels_survived
        } else {
            u8::from(summary.is_veteran)
        };
        for seq in top_bar_experience_icon_sequences(summary.experience, levels) {
            icons.push((igam, seq));
        }
    }
    let mut drawn_ammo_count = None;
    if let Some((_, count)) = summary.ammo_icon
        && count > 0
        && let Some(icon_art) = ammo_icon_art
        && icons.len() < MAX_TOP_BAR_ICONS
    {
        icons.push((icon_art, 0));
        drawn_ammo_count = Some(count);
    }

    let mut right_edge = main_right;
    for &(icon_art, seq) in icons.iter().rev() {
        let Some((b, _)) = icon_art.bitmap(seq, 0, 0) else {
            continue;
        };
        let x = right_edge - b.width - TOP_BAR_ICON_GAP;
        if x < min_x {
            break;
        }
        interface_bitmap::draw_bitmap_from_sequence(
            bmp,
            icon_art,
            seq,
            0,
            0,
            Rect::new(TOP_BAR_ICON_Y, x, TOP_BAR_ICON_Y + b.height, x + b.width),
            placement::LEFT | placement::TOP,
            0,
            0,
        );
        right_edge = x;
    }
    (right_edge, drawn_ammo_count)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusBodyFontTier {
    Small,
    Medium,
    Large,
}

pub(super) fn status_body_font_tier(bar_width: i32) -> StatusBodyFontTier {
    if bar_width > 1280 {
        StatusBodyFontTier::Large
    } else if bar_width > 1024 {
        StatusBodyFontTier::Medium
    } else {
        StatusBodyFontTier::Small
    }
}

pub(super) fn select_status_body_font<'a>(
    bar_width: i32,
    font_small: Option<&'a FontFamily>,
    font_medium: Option<&'a FontFamily>,
    font_large: Option<&'a FontFamily>,
) -> Option<&'a FontFamily> {
    match status_body_font_tier(bar_width) {
        StatusBodyFontTier::Large => font_large.or(font_medium).or(font_small),
        StatusBodyFontTier::Medium => font_medium.or(font_small),
        StatusBodyFontTier::Small => font_small.or(font_medium),
    }
}

pub(super) fn load_mons_icon_arts(
    archive: &TagArchive,
    offset: usize,
    extra: &[FourCC],
) -> HashMap<FourCC, InterfaceArt> {
    let mut arts = HashMap::new();
    let mut ids: Vec<FourCC> = Vec::new();
    for entry in archive.find_tags_by_type(FourCC(*b"mons")) {
        let Ok(raw) = archive.get_tag_data(entry) else {
            continue;
        };
        if let Some(b) = raw.get(offset..offset + 4) {
            let id = FourCC([b[0], b[1], b[2], b[3]]);
            if id.0 != [0, 0, 0, 0] && id.0 != [0xff, 0xff, 0xff, 0xff] {
                ids.push(id);
            }
        }
    }
    ids.extend_from_slice(extra);
    ids.sort_by_key(|id| id.0);
    ids.dedup();
    for id in ids {
        if let Some(entry) = archive.find_tag_by_id(FourCC(*b".256"), id)
            && let Ok(raw) = archive.get_tag_data(entry)
            && let Some(art) = InterfaceArt::from_bytes(raw)
        {
            arts.insert(id, art);
        }
    }
    arts
}

pub(super) fn load_portrait_arts(archive: &TagArchive) -> HashMap<FourCC, InterfaceArt> {
    load_mons_icon_arts(archive, 0x21c, &[UPIC_ID])
}

pub(super) fn load_ammo_icon_arts(archive: &TagArchive) -> HashMap<FourCC, InterfaceArt> {
    load_mons_icon_arts(archive, 0x228, &[])
}
