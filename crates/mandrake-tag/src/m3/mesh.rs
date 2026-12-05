use mandrake_common::{FourCC, M2Error};

use crate::m3::defs::{M3MeshHeader, M3MeshTag};
use crate::map_action::MeshMapActions;
use crate::mesh::{LandscapeShading, MarkerEntry, MarkerPaletteEntry, MeshTag, Myth2Cell};
use crate::parse::{be_i16, be_u32, optional_fourcc};

pub const M3_MAX_SUBMESH_DIM: u16 = 16;
const M3_DEFAULT_CELL_FLAGS: u16 = 0x0066;
const M3_DEFAULT_CEILING_HEIGHT: i16 = 32 * 512;
const M3_EXTENDED_HEADER_MAGIC: u16 = 0xfedc;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct M3MarkerExtra {
    pub velocity: [i16; 3],
    pub height: i16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct M3EditableMesh {
    pub raw_header: [u8; M3MeshHeader::HEADER_SIZE],
    pub header: M3MeshHeader,
    pub mesh: MeshTag,
    pub map_actions: MeshMapActions,
    pub marker_extras: Vec<M3MarkerExtra>,
    pub media_coverage_region: Vec<u8>,
    pub mesh_lod_data: Vec<u8>,
    pub connector_count: u32,
    pub connectors_data: Vec<u8>,
}

fn patch_optional_fourcc(buf: &mut [u8], offset: usize, value: Option<FourCC>, is_cutscene: bool) {
    match value {
        Some(fcc) => buf[offset..offset + 4].copy_from_slice(&fcc.0),
        None => {
            let already_none = optional_fourcc(buf, offset)
                .filter(|id| !is_cutscene || id.0 != *b"____")
                .is_none();
            if !already_none {
                buf[offset..offset + 4].copy_from_slice(&0xffff_ffffu32.to_be_bytes());
            }
        }
    }
}

fn read_body_slice(data: &[u8], offset: u32, size: u32) -> Vec<u8> {
    if size == 0 {
        return Vec::new();
    }
    let Some(start) = MeshTag::HEADER_SIZE.checked_add(offset as usize) else {
        return Vec::new();
    };
    let Some(end) = start.checked_add(size as usize) else {
        return Vec::new();
    };
    data.get(start..end).map_or_else(Vec::new, |s| s.to_vec())
}

fn read_marker_extras(data: &[u8], marker_count: u32, marker_offset: u32) -> Vec<M3MarkerExtra> {
    let count = marker_count as usize;
    let Some(range) = crate::parse::checked_table_range(
        MeshTag::HEADER_SIZE,
        marker_offset as usize,
        count,
        MarkerEntry::SIZE,
        data.len(),
    ) else {
        return Vec::new();
    };
    let mut extras = Vec::with_capacity(count);
    for i in 0..count {
        let base = range.start + i * MarkerEntry::SIZE;
        let velocity = [
            be_i16(data, base + 0x18).unwrap_or(0),
            be_i16(data, base + 0x1a).unwrap_or(0),
            be_i16(data, base + 0x1c).unwrap_or(0),
        ];
        let height = be_i16(data, base + 0x1e).unwrap_or(0);
        extras.push(M3MarkerExtra { velocity, height });
    }
    extras
}

fn init_empty_m3_header() -> [u8; M3MeshHeader::HEADER_SIZE] {
    let mut raw = [0u8; M3MeshHeader::HEADER_SIZE];
    let unset = 0xffff_ffffu32.to_be_bytes();
    for offset in [
        0x00, 0x04, 0x44, 0x48, 0x50, 0x7c, 0x8c, 0x90, 0x94, 0x98, 0x9c, 0xa0, 0xa4, 0xa8, 0xac,
        0xb0, 0xb4, 0xb8, 0xbc, 0xe4, 0xe8, 0xec, 0xf0, 0xfc, 0x100, 0x104, 0x108, 0x1ec, 0x1fc,
        0x204, 0x208, 0x20c, 0x210, 0x214, 0x228, 0x22c, 0x230, 0x234, 0x238, 0x23c, 0x244, 0x248,
        0x24c, 0x250,
    ] {
        raw[offset..offset + 4].copy_from_slice(&unset);
    }
    raw[0x18..0x1c].copy_from_slice(&(M3MeshHeader::HEADER_SIZE as u32).to_be_bytes());
    raw[0x54..0x58].copy_from_slice(&2i32.to_be_bytes());
    raw[0x70..0x72].copy_from_slice(&M3_DEFAULT_CEILING_HEIGHT.to_be_bytes());
    for i in 0..4 {
        raw[0x74 + i * 2..0x76 + i * 2].copy_from_slice(&32i16.to_be_bytes());
    }
    raw[0x200..0x202].copy_from_slice(&M3_EXTENDED_HEADER_MAGIC.to_be_bytes());
    raw[0x240..0x242].copy_from_slice(&1i16.to_be_bytes());
    raw[0x242..0x244].copy_from_slice(&1i16.to_be_bytes());
    raw
}

fn write_cell(out: &mut Vec<u8>, cell: &Myth2Cell) {
    out.extend_from_slice(&cell.physical_height.to_be_bytes());
    out.extend_from_slice(&cell.normal.to_be_bytes());
    out.extend_from_slice(&cell.flags.to_be_bytes());
    out.extend_from_slice(&cell.first_object_index.to_be_bytes());
    out.extend_from_slice(&cell.media_height.to_be_bytes());
    out.extend_from_slice(&cell.model_index.to_be_bytes());
}

fn write_palette(out: &mut Vec<u8>, palette: &MarkerPaletteEntry) {
    out.extend_from_slice(&palette.marker_type.to_be_bytes());
    out.extend_from_slice(&palette.flags.to_be_bytes());
    out.extend_from_slice(&palette.tag_id.0);
    out.extend_from_slice(&palette.user_data);
}

fn write_marker(out: &mut Vec<u8>, marker: &MarkerEntry, extra: M3MarkerExtra) {
    out.extend_from_slice(&marker.flags.to_be_bytes());
    out.extend_from_slice(&marker.marker_type.to_be_bytes());
    out.extend_from_slice(&marker.palette_index.to_be_bytes());
    out.extend_from_slice(&marker.marker_id.to_be_bytes());
    out.extend_from_slice(&marker.difficulty_flags.to_be_bytes());
    out.extend_from_slice(&marker.x.to_be_bytes());
    out.extend_from_slice(&marker.y.to_be_bytes());
    out.extend_from_slice(&marker.z.to_be_bytes());
    out.extend_from_slice(&extra.velocity[0].to_be_bytes());
    out.extend_from_slice(&extra.velocity[1].to_be_bytes());
    out.extend_from_slice(&extra.velocity[2].to_be_bytes());
    out.extend_from_slice(&extra.height.to_be_bytes());

    let mut type_data = marker.type_data;
    type_data[0..2].copy_from_slice(&marker.yaw.to_be_bytes());
    type_data[2..4].copy_from_slice(&marker.pitch.to_be_bytes());
    if marker.roll != extra.velocity[2] {
        type_data[20..22].copy_from_slice(&marker.roll.to_be_bytes());
    }
    out.extend_from_slice(&type_data);
}

impl M3EditableMesh {
    pub fn from_bytes(data: &[u8]) -> Result<Self, M2Error> {
        let parsed = M3MeshTag::from_bytes(data)?;
        let mut raw_header = [0u8; M3MeshHeader::HEADER_SIZE];
        raw_header.copy_from_slice(&data[..M3MeshHeader::HEADER_SIZE]);

        let map_actions = MeshMapActions::from_mesh_bytes(data).map_err(M2Error::TagParse)?;
        let marker_extras =
            read_marker_extras(data, parsed.mesh.marker_count, parsed.mesh.marker_offset);
        let media_coverage_region = read_body_slice(
            data,
            be_u32(&raw_header, 0xc0).unwrap_or(0),
            be_u32(&raw_header, 0xc4).unwrap_or(0),
        );
        let mesh_lod_data = read_body_slice(
            data,
            be_u32(&raw_header, 0xcc).unwrap_or(0),
            be_u32(&raw_header, 0xd0).unwrap_or(0),
        );
        let connector_count = be_u32(&raw_header, 0x11c).unwrap_or(0);
        let connectors_data = read_body_slice(
            data,
            be_u32(&raw_header, 0x120).unwrap_or(0),
            be_u32(&raw_header, 0x124).unwrap_or(0),
        );

        Ok(Self {
            raw_header,
            header: parsed.header,
            mesh: parsed.mesh,
            map_actions,
            marker_extras,
            media_coverage_region,
            mesh_lod_data,
            connector_count,
            connectors_data,
        })
    }

    pub fn new_flat(submesh_w: u16, submesh_h: u16) -> Result<Self, M2Error> {
        if !(1..=M3_MAX_SUBMESH_DIM).contains(&submesh_w)
            || !(1..=M3_MAX_SUBMESH_DIM).contains(&submesh_h)
        {
            return Err(M2Error::TagParse(format!(
                "M3 mesh submesh dimensions {}x{} out of range 1..={}",
                submesh_w, submesh_h, M3_MAX_SUBMESH_DIM
            )));
        }
        let cell_width = submesh_w * 32;
        let cell_height = submesh_h * 32;
        let total_cells = u32::from(cell_width) * u32::from(cell_height);
        let mesh_size = total_cells * (MeshTag::CELL_SIZE as u32);

        let mut raw_header = init_empty_m3_header();
        raw_header[0x08..0x0a].copy_from_slice(&submesh_w.to_be_bytes());
        raw_header[0x0a..0x0c].copy_from_slice(&submesh_h.to_be_bytes());
        raw_header[0x0c..0x10].copy_from_slice(&0u32.to_be_bytes());
        raw_header[0x10..0x14].copy_from_slice(&mesh_size.to_be_bytes());
        raw_header[0x1c..0x20].copy_from_slice(&mesh_size.to_be_bytes());

        let header = M3MeshHeader::from_bytes(&raw_header)?;
        let flat_cell = Myth2Cell {
            physical_height: 0,
            normal: 0,
            flags: M3_DEFAULT_CELL_FLAGS,
            first_object_index: -1,
            media_height: 0,
            model_index: -1,
        };
        let mesh = MeshTag {
            mesh_id: FourCC([0xff; 4]),
            landscape_tag: FourCC([0xff; 4]),
            media_tag: FourCC([0xff; 4]),
            submesh_w,
            submesh_h,
            cell_width,
            cell_height,
            total_cells,
            mesh_offset: 0,
            mesh_size,
            cells: vec![flat_cell; total_cells as usize],
            palette_count: 0,
            palette_offset: mesh_size,
            marker_count: 0,
            marker_offset: mesh_size,
            palettes: Vec::new(),
            markers: Vec::new(),
            string_list_tag: None,
            overhead_tag: None,
            pregame_story_tag: None,
            postgame_tag: None,
            next_mesh_id: None,
            landscape_shading: LandscapeShading::default(),
            reverb: Some(0),
        };

        Ok(Self {
            raw_header,
            header,
            mesh,
            map_actions: MeshMapActions::default(),
            marker_extras: Vec::new(),
            media_coverage_region: Vec::new(),
            mesh_lod_data: Vec::new(),
            connector_count: 0,
            connectors_data: Vec::new(),
        })
    }

    pub fn marker_roll(&self, index: usize) -> Option<i16> {
        let m = self.mesh.markers.get(index)?;
        Some(i16::from_be_bytes([m.type_data[20], m.type_data[21]]))
    }

    pub fn set_marker_roll(&mut self, index: usize, roll: i16) {
        if let Some(m) = self.mesh.markers.get_mut(index) {
            m.type_data[20..22].copy_from_slice(&roll.to_be_bytes());
        }
    }

    pub fn set_marker_orientation(&mut self, index: usize, yaw: i16, pitch: i16, roll: i16) {
        if let Some(m) = self.mesh.markers.get_mut(index) {
            m.yaw = yaw;
            m.pitch = pitch;
            m.type_data[0..2].copy_from_slice(&yaw.to_be_bytes());
            m.type_data[2..4].copy_from_slice(&pitch.to_be_bytes());
            m.type_data[20..22].copy_from_slice(&roll.to_be_bytes());
        }
    }

    pub fn marker_height(&self, index: usize) -> i16 {
        self.marker_extras
            .get(index)
            .map_or(0, |extra| extra.height)
    }

    pub fn set_marker_height(&mut self, index: usize, height: i16) {
        if index < self.mesh.markers.len() {
            if self.marker_extras.len() <= index {
                self.marker_extras
                    .resize(self.mesh.markers.len(), M3MarkerExtra::default());
            }
            self.marker_extras[index].height = height;
        }
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, M2Error> {
        let expected_cells = usize::from(self.mesh.submesh_w)
            .checked_mul(32)
            .and_then(|w| {
                usize::from(self.mesh.submesh_h)
                    .checked_mul(32)
                    .and_then(|h| w.checked_mul(h))
            })
            .ok_or_else(|| M2Error::TagParse("M3 mesh cell count overflow".to_string()))?;
        if self.mesh.cells.len() != expected_cells {
            return Err(M2Error::TagParse(format!(
                "M3 mesh cells length {} does not match {}x{} submeshes ({expected_cells} cells)",
                self.mesh.cells.len(),
                self.mesh.submesh_w,
                self.mesh.submesh_h
            )));
        }

        let map_action_bytes = self.map_actions.to_bytes()?;

        let mesh_offset = 0u32;
        let mesh_size = u32::try_from(
            self.mesh
                .cells
                .len()
                .checked_mul(MeshTag::CELL_SIZE)
                .ok_or_else(|| M2Error::TagParse("M3 mesh cells byte size overflow".to_string()))?,
        )
        .map_err(|_| M2Error::TagParse("M3 mesh cells size exceeds u32".to_string()))?;

        let palette_count = u32::try_from(self.mesh.palettes.len())
            .map_err(|_| M2Error::TagParse("M3 palette count exceeds u32".to_string()))?;
        let palette_offset = mesh_offset
            .checked_add(mesh_size)
            .ok_or_else(|| M2Error::TagParse("M3 palette offset overflow".to_string()))?;
        let palette_size = palette_count
            .checked_mul(MarkerPaletteEntry::SIZE as u32)
            .ok_or_else(|| M2Error::TagParse("M3 palette size overflow".to_string()))?;

        let marker_count = u32::try_from(self.mesh.markers.len())
            .map_err(|_| M2Error::TagParse("M3 marker count exceeds u32".to_string()))?;
        let markers_offset = palette_offset
            .checked_add(palette_size)
            .ok_or_else(|| M2Error::TagParse("M3 markers offset overflow".to_string()))?;
        let markers_size = marker_count
            .checked_mul(MarkerEntry::SIZE as u32)
            .ok_or_else(|| M2Error::TagParse("M3 markers size overflow".to_string()))?;

        let map_action_count = u32::try_from(self.map_actions.actions.len())
            .map_err(|_| M2Error::TagParse("M3 map action count exceeds u32".to_string()))?;
        let map_actions_offset = markers_offset
            .checked_add(markers_size)
            .ok_or_else(|| M2Error::TagParse("M3 map actions offset overflow".to_string()))?;
        let map_action_buffer_size = u32::try_from(map_action_bytes.len())
            .map_err(|_| M2Error::TagParse("M3 map actions size exceeds u32".to_string()))?;

        let media_cov_offset = map_actions_offset
            .checked_add(map_action_buffer_size)
            .ok_or_else(|| M2Error::TagParse("M3 media coverage offset overflow".to_string()))?;
        let media_cov_size = u32::try_from(self.media_coverage_region.len())
            .map_err(|_| M2Error::TagParse("M3 media coverage size exceeds u32".to_string()))?;

        let lod_offset = media_cov_offset
            .checked_add(media_cov_size)
            .ok_or_else(|| M2Error::TagParse("M3 LOD offset overflow".to_string()))?;
        let lod_size = u32::try_from(self.mesh_lod_data.len())
            .map_err(|_| M2Error::TagParse("M3 LOD size exceeds u32".to_string()))?;

        let connectors_offset = lod_offset
            .checked_add(lod_size)
            .ok_or_else(|| M2Error::TagParse("M3 connectors offset overflow".to_string()))?;
        let connectors_size = u32::try_from(self.connectors_data.len())
            .map_err(|_| M2Error::TagParse("M3 connectors size exceeds u32".to_string()))?;

        let data_size = connectors_offset
            .checked_add(connectors_size)
            .ok_or_else(|| M2Error::TagParse("M3 total body size overflow".to_string()))?;

        let mut hdr = self.raw_header;
        patch_optional_fourcc(&mut hdr, 0x00, self.header.terrain_txst, false);
        patch_optional_fourcc(&mut hdr, 0x04, self.header.media_tag, false);
        hdr[0x08..0x0a].copy_from_slice(&self.mesh.submesh_w.to_be_bytes());
        hdr[0x0a..0x0c].copy_from_slice(&self.mesh.submesh_h.to_be_bytes());
        hdr[0x0c..0x10].copy_from_slice(&mesh_offset.to_be_bytes());
        hdr[0x10..0x14].copy_from_slice(&mesh_size.to_be_bytes());
        hdr[0x18..0x1c].copy_from_slice(&(M3MeshHeader::HEADER_SIZE as u32).to_be_bytes());
        hdr[0x1c..0x20].copy_from_slice(&data_size.to_be_bytes());

        hdr[0x24..0x28].copy_from_slice(&palette_count.to_be_bytes());
        hdr[0x28..0x2c].copy_from_slice(&palette_offset.to_be_bytes());
        hdr[0x2c..0x30].copy_from_slice(&palette_size.to_be_bytes());

        hdr[0x34..0x38].copy_from_slice(&marker_count.to_be_bytes());
        hdr[0x38..0x3c].copy_from_slice(&markers_offset.to_be_bytes());
        hdr[0x3c..0x40].copy_from_slice(&markers_size.to_be_bytes());

        patch_optional_fourcc(&mut hdr, 0x44, self.header.global_lighting_tag, false);
        hdr[0x4c..0x50].copy_from_slice(&self.header.flags.to_be_bytes());
        patch_optional_fourcc(&mut hdr, 0x50, self.header.weather_tag, false);
        hdr[0x54..0x58].copy_from_slice(&self.header.starting_locations.to_be_bytes());

        let ls = &self.mesh.landscape_shading;
        hdr[0x58..0x5a].copy_from_slice(&ls.dark_weight.to_be_bytes());
        hdr[0x5a..0x5c].copy_from_slice(&ls.light_weight.to_be_bytes());
        hdr[0x5c..0x5e].copy_from_slice(&ls.dark_color[0].to_be_bytes());
        hdr[0x5e..0x60].copy_from_slice(&ls.dark_color[1].to_be_bytes());
        hdr[0x60..0x62].copy_from_slice(&ls.dark_color[2].to_be_bytes());
        hdr[0x64..0x66].copy_from_slice(&ls.light_color[0].to_be_bytes());
        hdr[0x66..0x68].copy_from_slice(&ls.light_color[1].to_be_bytes());
        hdr[0x68..0x6a].copy_from_slice(&ls.light_color[2].to_be_bytes());
        hdr[0x6c..0x70].copy_from_slice(&ls.transition.to_be_bytes());

        for (i, margin) in self.header.edge_margins.iter().enumerate() {
            hdr[0x74 + i * 2..0x76 + i * 2].copy_from_slice(&margin.to_be_bytes());
        }
        patch_optional_fourcc(&mut hdr, 0x7c, self.header.ambient_sound_tag, false);

        hdr[0x80..0x84].copy_from_slice(&map_action_count.to_be_bytes());
        hdr[0x84..0x88].copy_from_slice(&map_actions_offset.to_be_bytes());
        hdr[0x88..0x8c].copy_from_slice(&map_action_buffer_size.to_be_bytes());

        patch_optional_fourcc(&mut hdr, 0x8c, self.header.string_list_tag, false);
        patch_optional_fourcc(&mut hdr, 0x90, self.mesh.postgame_tag, false);
        patch_optional_fourcc(&mut hdr, 0x94, self.header.overhead_map_tag, false);
        patch_optional_fourcc(&mut hdr, 0x98, self.header.map_art_tag, false);
        patch_optional_fourcc(&mut hdr, 0x9c, self.header.next_mesh, false);
        patch_optional_fourcc(&mut hdr, 0xa0, self.header.narration_audio, false);
        patch_optional_fourcc(&mut hdr, 0xb0, self.header.journal_text_tag, false);

        hdr[0xc0..0xc4].copy_from_slice(&media_cov_offset.to_be_bytes());
        hdr[0xc4..0xc8].copy_from_slice(&media_cov_size.to_be_bytes());
        hdr[0xcc..0xd0].copy_from_slice(&lod_offset.to_be_bytes());
        hdr[0xd0..0xd4].copy_from_slice(&lod_size.to_be_bytes());

        patch_optional_fourcc(&mut hdr, 0xe4, self.header.wind_tag, false);
        if let Some(reverb) = self.mesh.reverb {
            hdr[0x10c..0x110].copy_from_slice(&reverb.to_be_bytes());
        }

        hdr[0x11c..0x120].copy_from_slice(&self.connector_count.to_be_bytes());
        hdr[0x120..0x124].copy_from_slice(&connectors_offset.to_be_bytes());
        hdr[0x124..0x128].copy_from_slice(&connectors_size.to_be_bytes());

        patch_optional_fourcc(&mut hdr, 0x1ec, self.header.hints_stli, false);
        hdr[0x1f0..0x1f2].copy_from_slice(&ls.fog.color[0].to_be_bytes());
        hdr[0x1f2..0x1f4].copy_from_slice(&ls.fog.color[1].to_be_bytes());
        hdr[0x1f4..0x1f6].copy_from_slice(&ls.fog.color[2].to_be_bytes());
        hdr[0x1f8..0x1fc].copy_from_slice(&ls.fog.density_bits.to_be_bytes());

        patch_optional_fourcc(&mut hdr, 0x204, self.header.detail_txst, false);
        patch_optional_fourcc(&mut hdr, 0x20c, self.header.ground_sprites_tag, false);
        patch_optional_fourcc(&mut hdr, 0x210, self.header.level_picture_256, false);

        hdr[0x218..0x21c].copy_from_slice(&self.header.briefing_map_x.to_be_bytes());
        hdr[0x21c..0x220].copy_from_slice(&self.header.briefing_map_y.to_be_bytes());
        hdr[0x220..0x224].copy_from_slice(&self.header.briefing_zoom_duration_fp.to_be_bytes());
        hdr[0x224..0x228].copy_from_slice(&self.header.campaign_flags.to_be_bytes());

        patch_optional_fourcc(&mut hdr, 0x228, self.header.victory_jpeg, false);
        patch_optional_fourcc(&mut hdr, 0x22c, self.header.defeat_jpeg, false);
        patch_optional_fourcc(&mut hdr, 0x230, self.header.victory_text, false);
        patch_optional_fourcc(&mut hdr, 0x234, self.header.defeat_text, false);
        patch_optional_fourcc(&mut hdr, 0x238, self.header.victory_audio, false);
        patch_optional_fourcc(&mut hdr, 0x23c, self.header.defeat_audio, false);
        patch_optional_fourcc(&mut hdr, 0x244, self.header.pre_briefing_cutscenes[0], true);
        patch_optional_fourcc(&mut hdr, 0x248, self.header.pre_briefing_cutscenes[1], true);
        patch_optional_fourcc(&mut hdr, 0x24c, self.header.post_briefing_cutscene, true);

        let total_len = M3MeshHeader::HEADER_SIZE
            .checked_add(data_size as usize)
            .ok_or_else(|| M2Error::TagParse("M3 mesh output length overflow".to_string()))?;
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&hdr);

        for cell in &self.mesh.cells {
            write_cell(&mut out, cell);
        }
        for palette in &self.mesh.palettes {
            write_palette(&mut out, palette);
        }
        for (i, marker) in self.mesh.markers.iter().enumerate() {
            let extra = self.marker_extras.get(i).copied().unwrap_or_default();
            write_marker(&mut out, marker, extra);
        }
        out.extend_from_slice(&map_action_bytes);
        out.extend_from_slice(&self.media_coverage_region);
        out.extend_from_slice(&self.mesh_lod_data);
        out.extend_from_slice(&self.connectors_data);

        debug_assert_eq!(out.len(), total_len);
        Ok(out)
    }
}

impl M3MeshTag {
    pub fn to_bytes(&self) -> Result<Vec<u8>, M2Error> {
        let editable = M3EditableMesh {
            raw_header: init_empty_m3_header(),
            header: self.header.clone(),
            mesh: self.mesh.clone(),
            map_actions: MeshMapActions::default(),
            marker_extras: Vec::new(),
            media_coverage_region: Vec::new(),
            mesh_lod_data: Vec::new(),
            connector_count: 0,
            connectors_data: Vec::new(),
        };
        editable.to_bytes()
    }
}
