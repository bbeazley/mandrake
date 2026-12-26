use super::*;

const CELL_NONE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy)]
struct ObjectCellNode {
    cell: u32,
    prev: u32,
    next: u32,
}

impl Default for ObjectCellNode {
    fn default() -> Self {
        Self {
            cell: CELL_NONE,
            prev: CELL_NONE,
            next: CELL_NONE,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ObjectCellGrid {
    width: i32,
    height: i32,
    heads: Vec<u32>,
    nodes: Vec<ObjectCellNode>,
    oob: Vec<usize>,
    initialized: bool,
}

pub struct CellObjectIter<'a> {
    grid: &'a ObjectCellGrid,
    cur: u32,
}

impl Iterator for CellObjectIter<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<usize> {
        if self.cur == CELL_NONE {
            return None;
        }
        let oi = self.cur as usize;
        self.cur = self.grid.nodes[oi].next;
        Some(oi)
    }
}

impl ObjectCellGrid {
    pub fn new(width: i32, height: i32) -> Self {
        let w = width.max(0);
        let h = height.max(0);
        let len = (w as usize).saturating_mul(h as usize);
        Self {
            width: w,
            height: h,
            heads: vec![CELL_NONE; len],
            nodes: Vec::new(),
            oob: Vec::new(),
            initialized: w > 0 && h > 0,
        }
    }

    pub fn from_objects(width: i32, height: i32, objects: &[M3Object]) -> Self {
        let mut grid = Self::new(width, height);
        grid.nodes.resize(objects.len(), ObjectCellNode::default());
        for oi in 0..objects.len() {
            grid.insert(objects, oi);
        }
        grid
    }

    #[inline]
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    #[inline]
    fn cell_index(&self, cx: i32, cy: i32) -> Option<usize> {
        if cx >= 0 && cx < self.width && cy >= 0 && cy < self.height {
            Some((cy as usize) * (self.width as usize) + (cx as usize))
        } else {
            None
        }
    }

    #[inline]
    pub fn iter_cell(&self, cx: i32, cy: i32) -> CellObjectIter<'_> {
        let head = self
            .cell_index(cx, cy)
            .map_or(CELL_NONE, |idx| self.heads[idx]);
        CellObjectIter {
            grid: self,
            cur: head,
        }
    }

    #[inline]
    pub fn oob_objects(&self) -> &[usize] {
        &self.oob
    }

    pub fn unlink(&mut self, oi: usize) {
        if !self.initialized || oi >= self.nodes.len() {
            return;
        }
        let node = self.nodes[oi];
        if node.cell == CELL_NONE {
            if !self.oob.is_empty()
                && let Some(pos) = self.oob.iter().position(|&x| x == oi)
            {
                self.oob.remove(pos);
            }
            return;
        }
        let cidx = node.cell as usize;
        if node.prev == CELL_NONE {
            self.heads[cidx] = node.next;
        } else {
            self.nodes[node.prev as usize].next = node.next;
        }
        if node.next != CELL_NONE {
            self.nodes[node.next as usize].prev = node.prev;
        }
        self.nodes[oi] = ObjectCellNode::default();
    }

    pub fn insert(&mut self, objects: &[M3Object], oi: usize) {
        if !self.initialized || oi >= objects.len() {
            return;
        }
        if objects[oi].identifier == 0 {
            return;
        }
        if oi >= self.nodes.len() {
            self.nodes.resize(oi + 1, ObjectCellNode::default());
        }
        let cx = objects[oi].x >> 9;
        let cy = objects[oi].y >> 9;
        let Some(cidx) = self.cell_index(cx, cy) else {
            let key = (objects[oi].cell_order, oi);
            let pos = self
                .oob
                .iter()
                .position(|&other| (objects[other].cell_order, other) < key)
                .unwrap_or(self.oob.len());
            self.oob.insert(pos, oi);
            return;
        };
        let key = (objects[oi].cell_order, oi);
        let head = self.heads[cidx];
        if head == CELL_NONE || key > (objects[head as usize].cell_order, head as usize) {
            self.nodes[oi] = ObjectCellNode {
                cell: cidx as u32,
                prev: CELL_NONE,
                next: head,
            };
            if head != CELL_NONE {
                self.nodes[head as usize].prev = oi as u32;
            }
            self.heads[cidx] = oi as u32;
            return;
        }
        let mut prev = head;
        let mut cur = self.nodes[head as usize].next;
        while cur != CELL_NONE && (objects[cur as usize].cell_order, cur as usize) > key {
            prev = cur;
            cur = self.nodes[cur as usize].next;
        }
        self.nodes[oi] = ObjectCellNode {
            cell: cidx as u32,
            prev,
            next: cur,
        };
        self.nodes[prev as usize].next = oi as u32;
        if cur != CELL_NONE {
            self.nodes[cur as usize].prev = oi as u32;
        }
    }

    pub fn update_object(&mut self, objects: &[M3Object], oi: usize) {
        if !self.initialized || oi >= objects.len() {
            return;
        }
        if objects[oi].identifier == 0 {
            self.unlink(oi);
            return;
        }
        let cx = objects[oi].x >> 9;
        let cy = objects[oi].y >> 9;
        if oi < self.nodes.len() {
            let node = self.nodes[oi];
            if let Some(cidx) = self.cell_index(cx, cy)
                && node.cell == cidx as u32
            {
                let key = (objects[oi].cell_order, oi);
                let prev_ok = node.prev == CELL_NONE
                    || (objects[node.prev as usize].cell_order, node.prev as usize) > key;
                let next_ok = node.next == CELL_NONE
                    || key > (objects[node.next as usize].cell_order, node.next as usize);
                if prev_ok && next_ok {
                    return;
                }
            }
        }
        self.unlink(oi);
        self.insert(objects, oi);
    }

    pub fn verify_invariants(&self, objects: &[M3Object]) -> Result<(), String> {
        if !self.initialized {
            return Ok(());
        }
        let mut seen = vec![false; objects.len()];
        for (cidx, &head) in self.heads.iter().enumerate() {
            let mut prev = CELL_NONE;
            let mut cur = head;
            let mut prev_key: Option<(u32, usize)> = None;
            while cur != CELL_NONE {
                let oi = cur as usize;
                if oi >= objects.len() || oi >= self.nodes.len() {
                    return Err(format!("cell {cidx}: node index {oi} out of bounds"));
                }
                if seen[oi] {
                    return Err(format!("cell {cidx}: duplicate or cycle at object {oi}"));
                }
                seen[oi] = true;
                let node = self.nodes[oi];
                if node.cell != cidx as u32 {
                    return Err(format!(
                        "object {oi}: node.cell={} expected {cidx}",
                        node.cell
                    ));
                }
                if node.prev != prev {
                    return Err(format!(
                        "object {oi}: node.prev={} expected {prev}",
                        node.prev
                    ));
                }
                let obj = &objects[oi];
                if obj.identifier == 0 {
                    return Err(format!(
                        "object {oi}: deleted object still linked in cell {cidx}"
                    ));
                }
                let expected = self.cell_index(obj.x >> 9, obj.y >> 9);
                if expected != Some(cidx) {
                    return Err(format!(
                        "object {oi}: linked in cell {cidx} but cell ({},{}) -> {expected:?}",
                        obj.x >> 9,
                        obj.y >> 9
                    ));
                }
                let key = (obj.cell_order, oi);
                if let Some(pk) = prev_key
                    && pk <= key
                {
                    return Err(format!("cell {cidx}: order violated {pk:?} <= {key:?}"));
                }
                prev_key = Some(key);
                prev = cur;
                cur = node.next;
            }
        }
        let mut prev_oob_key: Option<(u32, usize)> = None;
        for &oi in &self.oob {
            if oi >= objects.len() {
                return Err(format!("oob: object {oi} out of bounds"));
            }
            if seen[oi] {
                return Err(format!("oob: duplicate object {oi}"));
            }
            seen[oi] = true;
            if oi < self.nodes.len() && self.nodes[oi].cell != CELL_NONE {
                return Err(format!(
                    "oob: object {oi} also has cell={}",
                    self.nodes[oi].cell
                ));
            }
            let obj = &objects[oi];
            if obj.identifier == 0 {
                return Err(format!("oob: deleted object {oi}"));
            }
            if self.cell_index(obj.x >> 9, obj.y >> 9).is_some() {
                return Err(format!("oob: in-bounds object {oi}"));
            }
            let key = (obj.cell_order, oi);
            if let Some(pk) = prev_oob_key
                && pk <= key
            {
                return Err(format!("oob: order violated {pk:?} <= {key:?}"));
            }
            prev_oob_key = Some(key);
        }
        for (oi, obj) in objects.iter().enumerate() {
            if obj.identifier == 0 {
                if seen[oi] {
                    return Err(format!("deleted object {oi} present in grid"));
                }
                if oi < self.nodes.len() && self.nodes[oi].cell != CELL_NONE {
                    return Err(format!("deleted object {oi} has stale node.cell"));
                }
            } else if !seen[oi] {
                return Err(format!(
                    "live object {oi} (id={}, cell=({},{})) missing from grid",
                    obj.identifier,
                    obj.x >> 9,
                    obj.y >> 9
                ));
            }
        }
        Ok(())
    }
}
