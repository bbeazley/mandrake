use mandrake_tag::mesh::{
    LOD_CELL_DRAWN_SHIFT, LOD_EDGE_SUBDIVIDED_MASK, LOD_MEDIA_SHIFT, MeshLod,
};

pub fn is_media_triangle(flags: u16, triangle: usize) -> bool {
    flags & if triangle == 0 { 0x0800 } else { 0x1000 } != 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LodTriangle {
    pub corners: [(u32, u32); 3],
    pub media: bool,
}

pub(super) const LOD_FAN_SIDES: [[(u32, u32); 4]; 4] = [
    [(1, 1), (2, 0), (1, 0), (0, 0)],
    [(1, 1), (2, 2), (2, 1), (2, 0)],
    [(1, 1), (0, 2), (1, 2), (2, 2)],
    [(1, 1), (0, 0), (0, 1), (0, 2)],
];

pub fn lod_block_triangles(word: u16, col: u32, row: u32) -> Vec<LodTriangle> {
    let bit = |b: u32| u32::from(word) >> b & 1 != 0;
    let tri = |corners: [(u32, u32); 3], media_bit: u32| LodTriangle {
        corners,
        media: bit(media_bit),
    };
    if word & LOD_EDGE_SUBDIVIDED_MASK == 0 {
        let v = if block_diagonal(col, row) == 0 {
            [(2, 2), (2, 0), (0, 0), (0, 2)]
        } else {
            [(2, 0), (0, 0), (0, 2), (2, 2)]
        };
        return vec![
            tri([v[0], v[1], v[2]], LOD_MEDIA_SHIFT),
            tri([v[2], v[3], v[0]], LOD_MEDIA_SHIFT),
        ];
    }
    let mut out = Vec::with_capacity(8);
    for (s, [c, a, mid, b]) in LOD_FAN_SIDES.iter().copied().enumerate() {
        let s = s as u32;
        if bit(s) {
            if bit(LOD_CELL_DRAWN_SHIFT + ((s + 1) & 3)) {
                out.push(tri([c, a, mid], LOD_MEDIA_SHIFT + 1 + 2 * s));
            }
            if bit(LOD_CELL_DRAWN_SHIFT + s) {
                out.push(tri([c, mid, b], LOD_MEDIA_SHIFT + 2 * s));
            }
        } else {
            out.push(tri([c, a, b], LOD_MEDIA_SHIFT + 2 * s));
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetailHalf {
    pub corners: [(u32, u32); 3],
    pub media: bool,
    pub cell: (u32, u32),
    pub slot: usize,
    pub side: u32,
}

const DETAIL_HALF_CELLS: [[(u32, u32); 2]; 4] = [
    [(1, 0), (0, 0)],
    [(1, 1), (1, 0)],
    [(0, 1), (1, 1)],
    [(0, 0), (0, 1)],
];

pub fn detail_block_halves(word: u16) -> Vec<DetailHalf> {
    let bit = |b: u32| u32::from(word) >> b & 1 != 0;
    let mut out = Vec::with_capacity(8);
    for (s, [c, a, mid, b]) in LOD_FAN_SIDES.iter().copied().enumerate() {
        let s = s as u32;
        let [cell_a, cell_b] = DETAIL_HALF_CELLS[s as usize];
        if bit(LOD_CELL_DRAWN_SHIFT + ((s + 1) & 3)) {
            out.push(DetailHalf {
                corners: [c, a, mid],
                media: bit(LOD_MEDIA_SHIFT + 1 + 2 * s),
                cell: cell_a,
                slot: 0,
                side: s,
            });
        }
        if bit(LOD_CELL_DRAWN_SHIFT + s) {
            out.push(DetailHalf {
                corners: [c, mid, b],
                media: bit(LOD_MEDIA_SHIFT + 2 * s),
                cell: cell_b,
                slot: 1,
                side: s,
            });
        }
    }
    out
}

pub type AveragedVertex = ((u32, u32), [(u32, u32); 2]);

pub(super) fn block_diagonal(col: u32, row: u32) -> u32 {
    ((row ^ col) >> 1) & 1
}

pub fn detail_block_averaged(word: u16, col: u32, row: u32) -> Vec<AveragedVertex> {
    let side = |s: usize| {
        let [_, a, mid, b] = LOD_FAN_SIDES[s];
        (mid, [a, b])
    };
    if word & LOD_EDGE_SUBDIVIDED_MASK == 0 {
        let centre = if block_diagonal(col, row) == 0 {
            [(2, 2), (0, 0)]
        } else {
            [(2, 0), (0, 2)]
        };
        let mut out: Vec<_> = (0..4).map(side).collect();
        out.push(((1, 1), centre));
        return out;
    }
    (0..4)
        .filter(|&s| u32::from(word) >> s & 1 == 0)
        .map(side)
        .collect()
}

pub fn detail_depth_group(word: u16, col: u32, row: u32, side: u32, slot: usize) -> u32 {
    if word & LOD_EDGE_SUBDIVIDED_MASK == 0 {
        let first = if block_diagonal(col, row) == 0 {
            side <= 1
        } else {
            side == 3 || side == 0
        };
        return u32::from(!first);
    }
    if u32::from(word) >> side & 1 == 0 {
        side
    } else {
        4 + 2 * side + slot as u32
    }
}

pub fn detail_block_word(
    mesh: &mandrake_tag::MeshTag,
    lod: Option<&MeshLod>,
    col: u32,
    row: u32,
) -> u16 {
    block_word(mesh, lod, col, row)
}

pub fn detail_block_word_filtered(
    col: u32,
    row: u32,
    cell_filter: impl Fn(u32, u32) -> (bool, bool),
) -> u16 {
    let mut word = LOD_EDGE_SUBDIVIDED_MASK;
    for (dc, dr, drawn_bit, media_bits) in [
        (0, 0, 0x0010, 0x8100),
        (1, 0, 0x0020, 0x0600),
        (1, 1, 0x0040, 0x1800),
        (0, 1, 0x0080, 0x6000),
    ] {
        let (drawn, media) = cell_filter(col + dc, row + dr);
        if drawn {
            word |= drawn_bit;
            if media {
                word |= media_bits;
            }
        }
    }
    word
}

fn block_word(mesh: &mandrake_tag::MeshTag, lod: Option<&MeshLod>, col: u32, row: u32) -> u16 {
    lod.and_then(|l| l.word((col / 2) as usize, (row / 2) as usize))
        .unwrap_or_else(|| {
            let f = |dc: u32, dr: u32| {
                mesh.cell_at((col + dc) as usize, (row + dr) as usize)
                    .map_or(0, |c| c.flags)
            };
            0x00ff
                | mandrake_tag::mesh::lod_media_bits_from_cells(f(0, 0), f(1, 0), f(1, 1), f(0, 1))
        })
}

pub fn block_triangles(
    mesh: &mandrake_tag::MeshTag,
    lod: Option<&MeshLod>,
    col: u32,
    row: u32,
) -> impl Iterator<Item = ([(u32, u32); 3], bool)> {
    lod_block_triangles(block_word(mesh, lod, col, row), col, row)
        .into_iter()
        .map(move |t| (t.corners.map(|(dc, dr)| (col + dc, row + dr)), t.media))
}

pub fn landscape_triangles(
    mesh: &mandrake_tag::MeshTag,
    lod: Option<&MeshLod>,
) -> Vec<([u32; 3], bool)> {
    let (cols, rows) = (u32::from(mesh.cell_width), u32::from(mesh.cell_height));
    let vw = cols + 1;
    let mut out = Vec::with_capacity((cols * rows * 2) as usize);
    for by in 0..rows / 2 {
        for bx in 0..cols / 2 {
            let word = block_word(mesh, lod, 2 * bx, 2 * by);
            out.extend(wound_block_triangles(word, 2 * bx, 2 * by, vw));
        }
    }
    out
}

pub(super) fn wound_block_triangles(
    word: u16,
    col: u32,
    row: u32,
    vw: u32,
) -> impl Iterator<Item = ([u32; 3], bool)> {
    lod_block_triangles(word, col, row)
        .into_iter()
        .map(move |t| {
            let p = t.corners.map(|(dc, dr)| (col + dc, row + dr));
            let turn = |a: (u32, u32), b: (u32, u32), c: (u32, u32)| {
                let (ax, ay) = (a.0 as i64, a.1 as i64);
                (b.0 as i64 - ax) * (c.1 as i64 - ay) - (b.1 as i64 - ay) * (c.0 as i64 - ax)
            };
            let p = if turn(p[0], p[1], p[2]) < 0 {
                [p[0], p[2], p[1]]
            } else {
                p
            };
            (p.map(|(c, r)| r * vw + c), t.media)
        })
}
