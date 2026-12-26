use super::*;

#[derive(Debug, Clone)]
pub struct DatumIds {
    pub next_monster_id: i16,
    pub next_object_id: i16,
    pub next_cell_order: u32,
    pub next_skelmodel_id: u64,
    pub pending_impassable_updates: Vec<(i32, i32, i32, bool)>,
    pub(crate) occupied_object_ids: Box<[u64; 1024]>,
    pub(crate) object_id_to_index: HashMap<i16, usize>,
    pub(crate) lowest_free_object_slot: usize,
    pub(crate) scenery_dirty: bool,
    pub(crate) object_grid: ObjectCellGrid,
    pub(crate) animating_scenery_indices: Vec<usize>,
    pub(crate) dormant_proj_indices: Vec<usize>,
    pub(crate) area_damage_cell_scratch: Vec<usize>,
    pub(crate) area_damage_fallback_scratch: Vec<(u32, usize)>,
    pub(crate) carried_attack_proj_overrides: HashMap<(FourCC, usize), FourCC>,
}

impl Default for DatumIds {
    fn default() -> Self {
        Self {
            next_monster_id: i16::MIN,
            next_object_id: i16::MIN,
            next_cell_order: 1,
            next_skelmodel_id: 1,
            pending_impassable_updates: Vec::new(),
            occupied_object_ids: Box::new([0u64; 1024]),
            object_id_to_index: HashMap::new(),
            lowest_free_object_slot: 0,
            scenery_dirty: true,
            object_grid: ObjectCellGrid::default(),
            animating_scenery_indices: Vec::new(),
            dormant_proj_indices: Vec::new(),
            area_damage_cell_scratch: Vec::new(),
            area_damage_fallback_scratch: Vec::new(),
            carried_attack_proj_overrides: HashMap::new(),
        }
    }
}

impl DatumIds {
    #[inline]
    pub(crate) fn is_object_id_used(&self, id: i16) -> bool {
        let u = id as u16 as usize;
        (self.occupied_object_ids[u >> 6] & (1u64 << (u & 63))) != 0
    }

    #[inline]
    pub(crate) fn mark_object_id(&mut self, id: i16) {
        if id == 0 {
            return;
        }
        let u = id as u16 as usize;
        self.occupied_object_ids[u >> 6] |= 1u64 << (u & 63);
    }

    #[inline]
    pub(crate) fn unmark_object_id(&mut self, id: i16) {
        if id == 0 {
            return;
        }
        let u = id as u16 as usize;
        self.occupied_object_ids[u >> 6] &= !(1u64 << (u & 63));
    }

    #[inline]
    pub(crate) fn alloc_cell_order(&mut self) -> u32 {
        let order = self.next_cell_order;
        self.next_cell_order = self.next_cell_order.wrapping_add(1);
        order
    }

    #[inline]
    pub(crate) fn alloc_skelmodel_id(&mut self) -> u64 {
        let id = self.next_skelmodel_id;
        self.next_skelmodel_id = self.next_skelmodel_id.wrapping_add(1).max(1);
        id
    }

    #[inline]
    pub(crate) fn current_max_cell_order(&self) -> u32 {
        self.next_cell_order.saturating_sub(1)
    }

    pub(crate) fn set_carried_attack_projectile(
        &mut self,
        monster_tag: FourCC,
        atk_idx: usize,
        proj_tag: FourCC,
    ) {
        self.carried_attack_proj_overrides
            .insert((monster_tag, atk_idx), proj_tag);
    }

    pub(crate) fn effective_attack_projectile(
        &self,
        monster_tag: FourCC,
        atk_idx: usize,
        atk: &crate::data::MonsterAttackDef,
    ) -> Option<FourCC> {
        if (atk.flags & 0x20) != 0
            && let Some(&tag) = self
                .carried_attack_proj_overrides
                .get(&(monster_tag, atk_idx))
        {
            return Some(tag);
        }
        atk.projectile
    }

    pub(crate) fn alloc_object_id_fast(&mut self) -> i16 {
        let mut last = self.next_object_id;
        for _ in 0..MAX_ID_SEARCH_ITERS {
            let id = self.next_object_id;
            self.next_object_id = ((id.wrapping_add(1) as u16) | 0x8000) as i16;
            last = id;
            if !self.is_object_id_used(id) {
                return id;
            }
        }
        last
    }

    pub(crate) fn register_dormant_proj(&mut self, oi: usize) {
        if let Err(pos) = self.dormant_proj_indices.binary_search(&oi) {
            self.dormant_proj_indices.insert(pos, oi);
        }
    }

    pub(crate) fn unregister_dormant_proj(&mut self, oi: usize) {
        if let Ok(pos) = self.dormant_proj_indices.binary_search(&oi) {
            self.dormant_proj_indices.remove(pos);
        }
    }

    pub(crate) fn rebuild_indexes(&mut self, width: i32, height: i32, objects: &[M3Object]) {
        self.object_grid = ObjectCellGrid::from_objects(width, height, objects);
        self.object_id_to_index.clear();
        self.object_id_to_index.reserve(objects.len());
        self.dormant_proj_indices.clear();
        for (oi, obj) in objects.iter().enumerate() {
            if obj.identifier != 0 {
                self.object_id_to_index.insert(obj.identifier, oi);
                if obj.owner_type == 4 {
                    self.dormant_proj_indices.push(oi);
                }
            }
        }
    }

    pub fn verify_invariants(&self, objects: &[M3Object]) -> Result<(), String> {
        self.object_grid.verify_invariants(objects)?;
        if !self.object_grid.is_initialized() {
            return Ok(());
        }
        let mut live_count = 0usize;
        let mut expected_dormant = Vec::new();
        for (oi, obj) in objects.iter().enumerate() {
            if obj.identifier != 0 {
                live_count += 1;
                if self.object_id_to_index.get(&obj.identifier) != Some(&oi) {
                    return Err(format!(
                        "object_id_to_index mismatch for object {oi} id={}: got {:?}",
                        obj.identifier,
                        self.object_id_to_index.get(&obj.identifier)
                    ));
                }
                if obj.owner_type == 4 {
                    expected_dormant.push(oi);
                }
            }
        }
        if self.object_id_to_index.len() != live_count {
            return Err(format!(
                "object_id_to_index len={} != live_count={live_count}",
                self.object_id_to_index.len()
            ));
        }
        if self.dormant_proj_indices != expected_dormant {
            return Err(format!(
                "dormant_proj_indices mismatch: got {:?}, expected {:?}",
                self.dormant_proj_indices, expected_dormant
            ));
        }
        Ok(())
    }

    pub(crate) fn alloc_object_slot_fast(
        &mut self,
        objects: &mut Vec<M3Object>,
        mut obj: M3Object,
    ) -> usize {
        let id = self.alloc_object_id_fast();
        obj.identifier = id;
        if obj.skmd_tag.is_some() && obj.skelmodel_id == 0 {
            obj.skelmodel_id = self.alloc_skelmodel_id();
        }
        self.mark_object_id(id);
        let is_scenery = obj.scenery_tag.is_some();
        let is_anim_scenery =
            obj.owner_type == 1 && obj.animating_scenery && obj.skmd_tag.is_some();
        let is_dormant = obj.owner_type == 4;
        if is_scenery {
            self.scenery_dirty = true;
        }
        let start = self.lowest_free_object_slot.min(objects.len());
        let idx = if let Some(rel) = objects[start..].iter().position(|o| o.identifier == 0) {
            let idx = start + rel;
            obj.generation = objects[idx].generation.wrapping_add(1);
            objects[idx] = obj;
            self.lowest_free_object_slot = idx + 1;
            idx
        } else {
            let idx = objects.len();
            objects.push(obj);
            self.lowest_free_object_slot = objects.len();
            idx
        };
        if is_anim_scenery && let Err(pos) = self.animating_scenery_indices.binary_search(&idx) {
            self.animating_scenery_indices.insert(pos, idx);
        }
        if is_dormant && self.object_grid.is_initialized() {
            self.register_dormant_proj(idx);
        }
        if self.object_grid.is_initialized() {
            self.object_id_to_index.insert(id, idx);
        }
        self.object_grid.insert(objects, idx);
        idx
    }

    pub(crate) fn set_object_identifier_fast(
        &mut self,
        objects: &mut [M3Object],
        idx: usize,
        desired_id: i16,
    ) {
        if desired_id == 0 || idx >= objects.len() {
            return;
        }
        let old_id = objects[idx].identifier;
        if old_id == desired_id {
            if desired_id == self.next_object_id {
                let _ = self.alloc_object_id_fast();
            }
            return;
        }
        let indexed = self.object_grid.is_initialized();
        let conflict = self.is_object_id_used(desired_id);
        if conflict {
            let id = self.alloc_object_id_fast();
            if old_id != 0 {
                self.unmark_object_id(old_id);
                if indexed {
                    self.object_id_to_index.remove(&old_id);
                }
            }
            objects[idx].identifier = id;
            self.mark_object_id(id);
            if indexed {
                self.object_id_to_index.insert(id, idx);
                if old_id == 0 {
                    if objects[idx].owner_type == 4 {
                        self.register_dormant_proj(idx);
                    }
                    self.object_grid.insert(objects, idx);
                }
            }
            if id == self.next_object_id {
                let _ = self.alloc_object_id_fast();
            }
            return;
        }
        if old_id != 0 {
            self.unmark_object_id(old_id);
            if indexed {
                self.object_id_to_index.remove(&old_id);
            }
        }
        objects[idx].identifier = desired_id;
        self.mark_object_id(desired_id);
        if indexed {
            self.object_id_to_index.insert(desired_id, idx);
            if old_id == 0 {
                if objects[idx].owner_type == 4 {
                    self.register_dormant_proj(idx);
                }
                self.object_grid.insert(objects, idx);
            }
        }
        if desired_id == self.next_object_id {
            let _ = self.alloc_object_id_fast();
        }
    }

    pub(crate) fn delete_object_slot_fast(&mut self, objects: &mut [M3Object], idx: usize) {
        let indexed = self.object_grid.is_initialized();
        if let Some(obj) = objects.get_mut(idx) {
            let old_id = obj.identifier;
            let was_anim = obj.animating_scenery;
            let was_dormant = obj.owner_type == 4;
            if old_id != 0 {
                self.unmark_object_id(old_id);
                if indexed {
                    self.object_id_to_index.remove(&old_id);
                }
            }
            if obj.scenery_tag.is_some() {
                self.scenery_dirty = true;
            }
            obj.identifier = 0;
            obj.owner_type = 0;
            obj.owner_index = None;
            obj.scenery_tag = None;
            obj.dormant_proj_tag = None;
            obj.active_proj_tag = None;
            obj.animating_scenery = false;
            obj.flags |= crate::physics::OBJ_FLAG_INACTIVE;
            obj.generation = obj.generation.wrapping_add(1);
            if idx < self.lowest_free_object_slot {
                self.lowest_free_object_slot = idx;
            }
            if was_anim && let Ok(pos) = self.animating_scenery_indices.binary_search(&idx) {
                self.animating_scenery_indices.remove(pos);
            }
            if was_dormant && indexed {
                self.unregister_dormant_proj(idx);
            }
        }
        self.object_grid.unlink(idx);
    }
}

pub(crate) const MAX_OBJECTS: usize = 32_768;
pub(super) const MAX_ID_SEARCH_ITERS: usize = 32_768;

pub(crate) fn alloc_object_id(next_id: &mut i16, objects: &[M3Object]) -> i16 {
    let mut last = *next_id;
    for _ in 0..MAX_ID_SEARCH_ITERS {
        let id = *next_id;
        *next_id = ((id.wrapping_add(1) as u16) | 0x8000) as i16;
        last = id;
        if !objects.iter().any(|o| o.identifier == id) {
            return id;
        }
    }
    last
}

pub(crate) fn alloc_object_slot(
    objects: &mut Vec<M3Object>,
    next_object_id: Option<&mut i16>,
    mut obj: M3Object,
) -> usize {
    let id = if let Some(next_id) = next_object_id {
        alloc_object_id(next_id, objects)
    } else {
        let mut fallback = i16::MIN;
        alloc_object_id(&mut fallback, objects)
    };
    obj.identifier = id;
    if obj.skmd_tag.is_some() && obj.skelmodel_id == 0 {
        let next = objects
            .iter()
            .map(|o| o.skelmodel_id)
            .max()
            .unwrap_or(0)
            .wrapping_add(1)
            .max(1);
        obj.skelmodel_id = next;
    }
    if let Some(idx) = objects.iter().position(|o| o.identifier == 0) {
        obj.generation = objects[idx].generation.wrapping_add(1);
        objects[idx] = obj;
        idx
    } else {
        let idx = objects.len();
        objects.push(obj);
        idx
    }
}

pub(crate) fn set_object_identifier(
    next_object_id: Option<&mut i16>,
    objects: &mut [M3Object],
    idx: usize,
    desired_id: i16,
) {
    if desired_id == 0 || idx >= objects.len() {
        return;
    }
    let conflict = objects
        .iter()
        .enumerate()
        .any(|(i, o)| i != idx && o.identifier != 0 && o.identifier == desired_id);
    if conflict {
        if let Some(next_id) = next_object_id {
            let id = alloc_object_id(next_id, objects);
            objects[idx].identifier = id;
            if id == *next_id {
                let _ = alloc_object_id(next_id, objects);
            }
        } else {
            let mut fallback = i16::MIN;
            objects[idx].identifier = alloc_object_id(&mut fallback, objects);
        }
        return;
    }
    objects[idx].identifier = desired_id;
    if let Some(next_id) = next_object_id
        && desired_id == *next_id
    {
        let _ = alloc_object_id(next_id, objects);
    }
}

pub(crate) fn alloc_object_slot_opt(
    objects: &mut Vec<M3Object>,
    datum_ids: Option<&mut DatumIds>,
    obj: M3Object,
) -> usize {
    if let Some(d) = datum_ids {
        d.alloc_object_slot_fast(objects, obj)
    } else {
        alloc_object_slot(objects, None, obj)
    }
}

pub(crate) fn set_object_identifier_opt(
    datum_ids: Option<&mut DatumIds>,
    objects: &mut [M3Object],
    idx: usize,
    desired_id: i16,
) {
    if let Some(d) = datum_ids {
        d.set_object_identifier_fast(objects, idx, desired_id);
    } else {
        set_object_identifier(None, objects, idx, desired_id);
    }
}

pub(crate) fn delete_object_slot_opt(
    datum_ids: Option<&mut DatumIds>,
    objects: &mut [M3Object],
    idx: usize,
) {
    if let Some(d) = datum_ids {
        d.delete_object_slot_fast(objects, idx);
    } else {
        delete_object_slot(objects, idx);
    }
}

pub(crate) fn alloc_cell_order_opt(datum_ids: Option<&mut DatumIds>, objects: &[M3Object]) -> u32 {
    if let Some(d) = datum_ids {
        d.alloc_cell_order()
    } else {
        objects.iter().map(|o| o.cell_order).max().unwrap_or(0) + 1
    }
}

pub(crate) fn current_max_cell_order_opt(
    datum_ids: Option<&DatumIds>,
    objects: &[M3Object],
) -> u32 {
    if let Some(d) = datum_ids {
        d.current_max_cell_order()
    } else {
        objects.iter().map(|o| o.cell_order).max().unwrap_or(0)
    }
}

pub(crate) fn effective_attack_projectile_opt(
    datum_ids: Option<&DatumIds>,
    monster_tag: FourCC,
    atk_idx: usize,
    atk: &crate::data::MonsterAttackDef,
) -> Option<FourCC> {
    if let Some(d) = datum_ids {
        d.effective_attack_projectile(monster_tag, atk_idx, atk)
    } else {
        atk.projectile
    }
}

pub(crate) fn delete_object_slot(objects: &mut [M3Object], idx: usize) {
    if let Some(obj) = objects.get_mut(idx) {
        obj.identifier = 0;
        obj.owner_type = 0;
        obj.owner_index = None;
        obj.scenery_tag = None;
        obj.dormant_proj_tag = None;
        obj.active_proj_tag = None;
        obj.flags |= crate::physics::OBJ_FLAG_INACTIVE;
        obj.generation = obj.generation.wrapping_add(1);
    }
}

pub(crate) fn assign_monster_identifier(
    next_id: &mut i16,
    monsters: &[M3Monster],
    marker_id: i16,
) -> i16 {
    let alloc = |next_id: &mut i16, extra_used: Option<i16>| -> i16 {
        let mut last = *next_id;
        for _ in 0..MAX_ID_SEARCH_ITERS {
            let id = *next_id;
            *next_id = ((id.wrapping_add(1) as u16) | 0x8000) as i16;
            last = id;
            let used =
                extra_used == Some(id) || monsters.iter().any(|m| m.alive && m.identifier == id);
            if !used {
                return id;
            }
        }
        last
    };
    let initial_id = alloc(next_id, None);
    if marker_id == 0 {
        return initial_id;
    }
    let desired = if monsters
        .iter()
        .any(|m| m.alive && m.identifier == marker_id)
    {
        alloc(next_id, Some(initial_id))
    } else {
        marker_id
    };
    if desired == *next_id {
        let _ = alloc(next_id, Some(desired));
    }
    desired
}

pub(crate) fn reassign_monster_identifier(
    next_id: &mut i16,
    monsters: &mut [M3Monster],
    mi: usize,
) {
    let alloc = |next_id: &mut i16, monsters: &[M3Monster]| -> i16 {
        let mut last = *next_id;
        for _ in 0..MAX_ID_SEARCH_ITERS {
            let id = *next_id;
            *next_id = ((id.wrapping_add(1) as u16) | 0x8000) as i16;
            last = id;
            if !monsters.iter().any(|m| m.alive && m.identifier == id) {
                return id;
            }
        }
        last
    };
    let new_id = alloc(next_id, monsters);
    monsters[mi].identifier = new_id;
    if new_id == *next_id {
        let _ = alloc(next_id, monsters);
    }
}

pub(crate) fn mark_cells_for_scenery(
    mesh: &mut mandrake_tag::mesh::MeshTag,
    x: i32,
    y: i32,
    radius: i32,
) {
    let w = i32::from(mesh.cell_width);
    let h = i32::from(mesh.cell_height);
    if w <= 0 || h <= 0 || radius < 0 {
        return;
    }
    let x0 = (x.saturating_sub(radius) >> 9).clamp(0, w - 1);
    let x1 = (x.saturating_add(radius) >> 9).clamp(0, w - 1);
    let y0 = (y.saturating_sub(radius) >> 9).clamp(0, h - 1);
    let y1 = (y.saturating_add(radius) >> 9).clamp(0, h - 1);
    let stride = w as usize;
    for cy in y0..=y1 {
        let py0 = cy << 9;
        let py1 = (cy + 1) << 9;
        for cx in x0..=x1 {
            let px0 = cx << 9;
            let px1 = (cx + 1) << 9;
            let hit = radius < 0x100
                || crate::monsters::distance_2d(x, y, px0, py0) < radius
                || crate::monsters::distance_2d(x, y, px1, py0) < radius
                || crate::monsters::distance_2d(x, y, px1, py1) < radius
                || crate::monsters::distance_2d(x, y, px0, py1) < radius;
            if !hit {
                continue;
            }
            let idx = (cy as usize) * stride + (cx as usize);
            if let Some(cell) = mesh.cells.get_mut(idx)
                && (cell.flags & 0x4000) == 0
            {
                cell.flags = (cell.flags & 0xff00) | 0x00ee;
            }
        }
    }
}

pub(crate) fn clear_scenery_impassable(
    data: &mut M3Data,
    objects: &[M3Object],
    x: i32,
    y: i32,
    radius: i32,
) {
    let w = i32::from(data.mesh.mesh.cell_width);
    let h = i32::from(data.mesh.mesh.cell_height);
    if w <= 0 || h <= 0 || data.mesh.mesh.cells.is_empty() {
        return;
    }
    let x0 = (x.saturating_sub(radius) >> 9).clamp(0, w - 1);
    let x1 = (x.saturating_add(radius) >> 9).clamp(0, w - 1);
    let y0 = (y.saturating_sub(radius) >> 9).clamp(0, h - 1);
    let y1 = (y.saturating_add(radius) >> 9).clamp(0, h - 1);
    let stride = w as usize;
    let cells = data.mesh_cells_mut();
    for cy in y0..=y1 {
        for cx in x0..=x1 {
            let idx = (cy as usize) * stride + (cx as usize);
            if let Some(cell) = cells.get_mut(idx)
                && (cell.flags & 0x4000) == 0
            {
                cell.flags = (cell.flags & 0xff00) | 0x0066;
            }
        }
    }
    let rx0 = (x0 - 16).clamp(0, w - 1);
    let rx1 = (x1 + 16).clamp(0, w - 1);
    let ry0 = (y0 - 16).clamp(0, h - 1);
    let ry1 = (y1 + 16).clamp(0, h - 1);
    let mut remark: Vec<(i32, i32, i32)> = Vec::new();
    for obj in objects {
        if obj.owner_type != 1
            || !obj.scenery_impassable
            || (obj.flags & crate::physics::OBJ_FLAG_INACTIVE) != 0
        {
            continue;
        }
        let ocx = obj.x >> 9;
        let ocy = obj.y >> 9;
        if ocx < rx0 || ocx > rx1 || ocy < ry0 || ocy > ry1 {
            continue;
        }
        let r = if obj.is_skeletal {
            i32::from(obj.col_radius)
        } else {
            i32::from(obj.radius)
        };
        remark.push((obj.x, obj.y, r));
    }
    for (ox, oy, r) in remark {
        mark_cells_for_scenery(&mut data.mesh.mesh, ox, oy, r);
    }
}

pub(crate) fn flush_impassable_updates(
    data: &mut M3Data,
    objects: &[M3Object],
    datum_ids: &mut DatumIds,
) {
    if datum_ids.pending_impassable_updates.is_empty() {
        return;
    }
    let updates = std::mem::take(&mut datum_ids.pending_impassable_updates);
    for (x, y, radius, set_impassable) in updates {
        if set_impassable {
            mark_cells_for_scenery(&mut data.mesh.mesh, x, y, radius);
        } else {
            clear_scenery_impassable(data, objects, x, y, radius);
        }
    }
}
