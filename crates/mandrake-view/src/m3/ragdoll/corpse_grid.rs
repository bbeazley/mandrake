use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb2d {
    pub min_x: f32,
    pub max_x: f32,
    pub min_z: f32,
    pub max_z: f32,
}

impl Aabb2d {
    pub fn overlaps(&self, other: &Self) -> bool {
        self.min_x <= other.max_x
            && self.max_x >= other.min_x
            && self.min_z <= other.max_z
            && self.max_z >= other.min_z
    }

    pub fn expanded(&self, pad: f32) -> Self {
        Self {
            min_x: self.min_x - pad,
            max_x: self.max_x + pad,
            min_z: self.min_z - pad,
            max_z: self.max_z + pad,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CorpseSphere {
    pub center: [f32; 3],
    pub radius: f32,
}

#[derive(Clone, Debug)]
pub(super) struct CorpseGridEntry {
    aabb: Aabb2d,
    spheres: Vec<CorpseSphere>,
    cells: Vec<(i32, i32)>,
}

#[derive(Clone, Debug)]
pub struct SleepingCorpseGrid {
    cell_size: f32,
    entries: HashMap<CorpseId, CorpseGridEntry>,
    pub(super) cells: HashMap<(i32, i32), Vec<CorpseId>>,
}

impl Default for SleepingCorpseGrid {
    fn default() -> Self {
        Self::new(DEFAULT_GRID_CELL_SIZE)
    }
}

impl SleepingCorpseGrid {
    pub fn new(cell_size: f32) -> Self {
        let cell_size = if cell_size.is_finite() && cell_size > 0.1 {
            cell_size
        } else {
            DEFAULT_GRID_CELL_SIZE
        };
        Self {
            cell_size,
            entries: HashMap::new(),
            cells: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.cells.clear();
    }

    pub fn contains(&self, id: CorpseId) -> bool {
        self.entries.contains_key(&id)
    }

    pub(super) const MAX_CELL_SPAN: i32 = 64;

    pub(super) fn cell_coord(&self, v: f32) -> Option<i32> {
        if !v.is_finite() {
            return None;
        }
        let scaled = (v / self.cell_size).floor();
        if !scaled.is_finite() {
            return None;
        }
        let min_coord = (i32::MIN / 2) as f32;
        let max_coord = (i32::MAX / 2) as f32;
        Some(scaled.clamp(min_coord, max_coord) as i32)
    }

    pub(super) fn clamp_axis_span(c0: i32, c1: i32) -> (i32, i32) {
        let span = i64::from(c1) - i64::from(c0) + 1;
        if span <= i64::from(Self::MAX_CELL_SPAN) {
            return (c0, c1);
        }
        let mid = (i64::from(c0) + i64::from(c1)) / 2;
        let half = i64::from(Self::MAX_CELL_SPAN) / 2;
        let lo = (mid - half).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let hi = lo.saturating_add(Self::MAX_CELL_SPAN - 1);
        (lo, hi)
    }

    pub(super) fn cell_bounds(&self, aabb: Aabb2d) -> Option<(i32, i32, i32, i32)> {
        if !aabb.min_x.is_finite()
            || !aabb.max_x.is_finite()
            || !aabb.min_z.is_finite()
            || !aabb.max_z.is_finite()
            || aabb.min_x > aabb.max_x
            || aabb.min_z > aabb.max_z
        {
            return None;
        }
        let (cx0, cx1) =
            Self::clamp_axis_span(self.cell_coord(aabb.min_x)?, self.cell_coord(aabb.max_x)?);
        let (cz0, cz1) =
            Self::clamp_axis_span(self.cell_coord(aabb.min_z)?, self.cell_coord(aabb.max_z)?);
        Some((cx0, cx1, cz0, cz1))
    }

    pub fn insert(&mut self, id: CorpseId, aabb: Aabb2d, spheres: Vec<CorpseSphere>) {
        if self.entries.contains_key(&id) {
            self.remove_internal(id);
        }
        let Some((cx0, cx1, cz0, cz1)) = self.cell_bounds(aabb) else {
            return;
        };
        let mut cells = Vec::new();
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                cells.push((cx, cz));
                self.cells.entry((cx, cz)).or_default().push(id);
            }
        }
        self.entries.insert(
            id,
            CorpseGridEntry {
                aabb,
                spheres,
                cells,
            },
        );
    }

    pub(super) fn remove_internal(&mut self, id: CorpseId) -> Option<CorpseGridEntry> {
        let entry = self.entries.remove(&id)?;
        for cell in &entry.cells {
            if let Some(bucket) = self.cells.get_mut(cell) {
                bucket.retain(|&cid| cid != id);
                if bucket.is_empty() {
                    self.cells.remove(cell);
                }
            }
        }
        Some(entry)
    }

    pub fn remove(&mut self, id: CorpseId) -> Vec<CorpseId> {
        let Some(removed) = self.remove_internal(id) else {
            return Vec::new();
        };
        let mut overlapping = Vec::new();
        for cell in &removed.cells {
            if let Some(bucket) = self.cells.get(cell) {
                for &other_id in bucket {
                    if other_id != id
                        && !overlapping.contains(&other_id)
                        && let Some(other) = self.entries.get(&other_id)
                        && removed.aabb.overlaps(&other.aabb)
                    {
                        overlapping.push(other_id);
                    }
                }
            }
        }
        overlapping
    }

    pub fn query_in_radius(&self, origin: [f32; 3], radius: f32) -> Vec<CorpseId> {
        if self.entries.is_empty()
            || radius <= 0.0
            || !radius.is_finite()
            || !origin.iter().all(|v| v.is_finite())
        {
            return Vec::new();
        }
        let query_aabb = Aabb2d {
            min_x: origin[0] - radius,
            max_x: origin[0] + radius,
            min_z: origin[2] - radius,
            max_z: origin[2] + radius,
        };
        let Some((cx0, cx1, cz0, cz1)) = self.cell_bounds(query_aabb) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                let Some(bucket) = self.cells.get(&(cx, cz)) else {
                    continue;
                };
                for &cid in bucket {
                    if hits.contains(&cid) {
                        continue;
                    }
                    let Some(entry) = self.entries.get(&cid) else {
                        continue;
                    };
                    if !query_aabb.overlaps(&entry.aabb) {
                        continue;
                    }
                    let in_sphere = entry.spheres.iter().any(|s| {
                        let limit = radius + s.radius;
                        vec3_len_sq(vec3_sub(s.center, origin)) <= limit * limit
                    });
                    if in_sphere {
                        hits.push(cid);
                    }
                }
            }
        }
        hits
    }

    pub fn query_spheres<F: FnMut(CorpseSphere)>(
        &self,
        x: f32,
        z: f32,
        radius: f32,
        exclude_id: Option<CorpseId>,
        mut f: F,
    ) {
        if self.entries.is_empty()
            || !x.is_finite()
            || !z.is_finite()
            || !radius.is_finite()
            || radius < 0.0
        {
            return;
        }
        let query_aabb = Aabb2d {
            min_x: x - radius,
            max_x: x + radius,
            min_z: z - radius,
            max_z: z + radius,
        };
        let Some((cx0, cx1, cz0, cz1)) = self.cell_bounds(query_aabb) else {
            return;
        };

        if cx0 == cx1 && cz0 == cz1 {
            if let Some(bucket) = self.cells.get(&(cx0, cz0)) {
                for &cid in bucket {
                    if exclude_id == Some(cid) {
                        continue;
                    }
                    if let Some(entry) = self.entries.get(&cid)
                        && query_aabb.overlaps(&entry.aabb)
                    {
                        for &sphere in &entry.spheres {
                            f(sphere);
                        }
                    }
                }
            }
            return;
        }

        let mut seen = [0u64; 32];
        let mut seen_len = 0usize;
        for cz in cz0..=cz1 {
            for cx in cx0..=cx1 {
                let Some(bucket) = self.cells.get(&(cx, cz)) else {
                    continue;
                };
                for &cid in bucket {
                    if exclude_id == Some(cid) {
                        continue;
                    }
                    if seen[..seen_len].contains(&cid) {
                        continue;
                    }
                    if seen_len < seen.len() {
                        seen[seen_len] = cid;
                        seen_len += 1;
                    }
                    if let Some(entry) = self.entries.get(&cid)
                        && query_aabb.overlaps(&entry.aabb)
                    {
                        for &sphere in &entry.spheres {
                            f(sphere);
                        }
                    }
                }
            }
        }
    }
}
