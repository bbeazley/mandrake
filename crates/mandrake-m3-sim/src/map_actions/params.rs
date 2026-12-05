use super::*;

pub(super) fn serialize_params_le(params: &[mandrake_tag::MapActionParameter]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in params {
        out.extend_from_slice(&p.kind.to_le_bytes());
        out.extend_from_slice(&p.count.to_le_bytes());
        out.extend_from_slice(&u32::from_be_bytes(p.name.0).to_le_bytes());
        let width = usize::try_from(p.kind)
            .ok()
            .and_then(|k| {
                mandrake_tag::map_action::PARAMETER_TYPE_WIDTHS
                    .get(k)
                    .copied()
            })
            .unwrap_or(0);
        let data_start = out.len();
        match width {
            1 => {
                for &v in &p.values {
                    out.push(v as u8);
                }
            }
            2 => {
                for &v in &p.values {
                    out.extend_from_slice(&(v as i16).to_le_bytes());
                }
            }
            w if w >= 4 => {
                for &v in &p.values {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            _ => {}
        }
        while !(out.len() - data_start).is_multiple_of(4) {
            out.push(0);
        }
    }
    out
}

impl MapActionRuntime {
    pub(super) fn sync_param_buf(&mut self, idx: usize) {
        let old_off = self.actions[idx].param_offset as usize;
        let old_sz = self.actions[idx].param_size as usize;
        let new_bytes = serialize_params_le(&self.actions[idx].record.parameters);
        let Ok(new_sz) = u16::try_from(new_bytes.len()) else {
            return;
        };
        if old_sz > 0 && old_off + old_sz <= self.param_buf.len() {
            self.param_buf.drain(old_off..old_off + old_sz);
            for (i, act) in self.actions.iter_mut().enumerate() {
                if i != idx && (act.param_offset as usize) > old_off {
                    act.param_offset = act.param_offset.saturating_sub(old_sz as u32);
                }
            }
        }
        let Ok(new_off) = u32::try_from(self.param_buf.len()) else {
            return;
        };
        self.param_buf.extend_from_slice(&new_bytes);
        self.actions[idx].param_offset = new_off;
        self.actions[idx].param_size = new_sz;
    }

    pub(super) fn set_glo_param(&mut self, idx: usize, byte_len: usize) {
        let at_buf_end = (self.actions[idx].param_offset as usize)
            + (self.actions[idx].param_size as usize)
            == self.param_buf.len();
        let params = &mut self.actions[idx].record.parameters;
        let mut glo_count = 0usize;
        let mut matching_last = false;
        for (i, p) in params.iter().enumerate() {
            if &p.name.0 == b"#glo" && p.kind == TYPE_STRING {
                glo_count += 1;
                if i + 1 == params.len()
                    && p.count == byte_len as i16
                    && p.values.len() == byte_len
                    && p.values.iter().all(|&b| b == 0)
                {
                    matching_last = true;
                }
            }
        }
        if glo_count == 1 && matching_last && at_buf_end {
            return;
        }
        params.retain(|p| !(&p.name.0 == b"#glo" && p.kind == TYPE_STRING));
        params.push(mandrake_tag::MapActionParameter {
            kind: TYPE_STRING,
            count: byte_len as i16,
            name: FourCC(*b"#glo"),
            values: vec![0; byte_len],
        });
        self.sync_param_buf(idx);
    }

    pub(super) fn find_first_param_data_offset(
        &self,
        idx: usize,
        name: &[u8; 4],
        depth: usize,
    ) -> Option<usize> {
        if depth > 8 {
            return None;
        }
        let act = self.actions.get(idx)?;
        let target_name = u32::from_be_bytes(*name);
        let mut o = act.param_offset as usize;
        let limit = o
            .saturating_add(act.param_size as usize)
            .min(self.param_buf.len());
        while o + 8 <= limit {
            let kind = i16::from_le_bytes([self.param_buf[o], self.param_buf[o + 1]]);
            let count = i16::from_le_bytes([self.param_buf[o + 2], self.param_buf[o + 3]]);
            let pname = u32::from_le_bytes([
                self.param_buf[o + 4],
                self.param_buf[o + 5],
                self.param_buf[o + 6],
                self.param_buf[o + 7],
            ]);
            let data_off = o + 8;
            if pname == target_name && count > 0 {
                return Some(data_off);
            }
            let width = usize::try_from(kind)
                .ok()
                .and_then(|k| {
                    mandrake_tag::map_action::PARAMETER_TYPE_WIDTHS
                        .get(k)
                        .copied()
                })
                .unwrap_or(0);
            let bytes = width.saturating_mul(count.max(0) as usize);
            let padded = bytes.div_ceil(4) * 4;
            o = data_off.saturating_add(padded);
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if let Some(linked) = self.find_by_id(v as u16)
                        && let Some(off) =
                            self.find_first_param_data_offset(linked, name, depth + 1)
                    {
                        return Some(off);
                    }
                }
            }
        }
        None
    }

    pub(super) fn collect_param_values(
        &self,
        idx: usize,
        name: &[u8; 4],
        depth: usize,
        out: &mut Vec<i32>,
    ) {
        let mut visits = 0usize;
        self.collect_param_values_inner(idx, name, depth, &mut visits, out);
    }

    pub(super) fn collect_param_values_inner(
        &self,
        idx: usize,
        name: &[u8; 4],
        depth: usize,
        visits: &mut usize,
        out: &mut Vec<i32>,
    ) {
        const MAX_COLLECT_VALUES: usize = 16_384;
        const MAX_COLLECT_VISITS: usize = 1_024;
        if depth > 8 || *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
            return;
        }
        *visits += 1;
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        for p in &act.record.parameters {
            if &p.name.0 == name {
                let rem = MAX_COLLECT_VALUES.saturating_sub(out.len());
                if rem == 0 {
                    return;
                }
                out.extend_from_slice(&p.values[..p.values.len().min(rem)]);
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
                        return;
                    }
                    if let Some(linked) = self.find_by_id(v as u16) {
                        self.collect_param_values_inner(linked, name, depth + 1, visits, out);
                    }
                }
            }
        }
    }

    pub(super) fn collect_param_values_typed(
        &self,
        idx: usize,
        name: &[u8; 4],
        kind: i16,
        depth: usize,
        out: &mut Vec<i32>,
    ) {
        let mut visits = 0usize;
        self.collect_param_values_typed_inner(idx, name, kind, depth, &mut visits, out);
    }

    pub(super) fn collect_param_values_typed_inner(
        &self,
        idx: usize,
        name: &[u8; 4],
        kind: i16,
        depth: usize,
        visits: &mut usize,
        out: &mut Vec<i32>,
    ) {
        const MAX_COLLECT_VALUES: usize = 16_384;
        const MAX_COLLECT_VISITS: usize = 1_024;
        if depth > 8 || *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
            return;
        }
        *visits += 1;
        let Some(act) = self.actions.get(idx) else {
            return;
        };
        for p in &act.record.parameters {
            if &p.name.0 == name && p.kind == kind {
                let rem = MAX_COLLECT_VALUES.saturating_sub(out.len());
                if rem == 0 {
                    return;
                }
                out.extend_from_slice(&p.values[..p.values.len().min(rem)]);
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if *visits >= MAX_COLLECT_VISITS || out.len() >= MAX_COLLECT_VALUES {
                        return;
                    }
                    if let Some(linked) = self.find_by_id(v as u16) {
                        self.collect_param_values_typed_inner(
                            linked,
                            name,
                            kind,
                            depth + 1,
                            visits,
                            out,
                        );
                    }
                }
            }
        }
    }

    pub(super) fn find_first_param_values(
        &self,
        idx: usize,
        name: &[u8; 4],
        kind: Option<i16>,
        depth: usize,
    ) -> Option<Vec<i32>> {
        if depth > 8 {
            return None;
        }
        let act = self.actions.get(idx)?;
        for p in &act.record.parameters {
            if &p.name.0 == name && kind.is_none_or(|k| p.kind == k) && !p.values.is_empty() {
                return Some(p.values.clone());
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if let Some(linked) = self.find_by_id(v as u16)
                        && let Some(vals) =
                            self.find_first_param_values(linked, name, kind, depth + 1)
                    {
                        return Some(vals);
                    }
                }
            }
        }
        None
    }

    pub(super) fn param_byte_flag(&self, idx: usize, name: &[u8; 4]) -> Option<bool> {
        let vals = self.find_first_param_values(idx, name, None, 0)?;
        Some((vals.first().copied().unwrap_or(0) & 0xff) != 0)
    }

    pub(super) fn param_ids(&self, idx: usize, name: &[u8; 4]) -> Vec<u16> {
        let mut out = Vec::new();
        if let Some(act) = self.actions.get(idx) {
            for p in &act.record.parameters {
                if &p.name.0 == name {
                    for &v in &p.values {
                        out.push(v as u16);
                    }
                }
            }
        }
        out
    }

    pub(super) fn test_actions_succeeded(&self, ids: &[u16], any: bool) -> bool {
        if any {
            ids.iter().any(|&id| {
                self.find_by_id(id)
                    .is_some_and(|i| (self.actions[i].record.flags & FLAG_SUCCEEDED) != 0)
            })
        } else {
            ids.iter().all(|&id| {
                self.find_by_id(id)
                    .is_none_or(|i| (self.actions[i].record.flags & FLAG_SUCCEEDED) != 0)
            })
        }
    }

    pub(super) fn has_param(&self, idx: usize, name: &[u8; 4]) -> bool {
        self.actions
            .get(idx)
            .is_some_and(|a| a.record.parameters.iter().any(|p| &p.name.0 == name))
    }

    pub(super) fn param_flag(&self, idx: usize, name: &[u8; 4]) -> bool {
        self.param_flag_rec(idx, name, 0)
    }

    pub(super) fn param_flag_rec(&self, idx: usize, name: &[u8; 4], depth: usize) -> bool {
        if depth > 8 {
            return false;
        }
        let Some(act) = self.actions.get(idx) else {
            return false;
        };
        if act.record.parameters.iter().any(|p| &p.name.0 == name) {
            return true;
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if let Some(linked) = self.find_by_id(v as u16)
                        && self.param_flag_rec(linked, name, depth + 1)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn collect_first_param_value_inner(
        &self,
        idx: usize,
        name: &[u8; 4],
        depth: usize,
        visits: &mut usize,
    ) -> Option<i32> {
        const MAX_COLLECT_VISITS: usize = 1_024;
        if depth > 8 || *visits >= MAX_COLLECT_VISITS {
            return None;
        }
        *visits += 1;
        let act = self.actions.get(idx)?;
        for p in &act.record.parameters {
            if &p.name.0 == name
                && let Some(&first) = p.values.first()
            {
                return Some(first);
            }
        }
        for p in &act.record.parameters {
            if &p.name.0 == b"link" {
                for &v in &p.values {
                    if *visits >= MAX_COLLECT_VISITS {
                        return None;
                    }
                    if let Some(linked) = self.find_by_id(v as u16)
                        && let Some(found) =
                            self.collect_first_param_value_inner(linked, name, depth + 1, visits)
                    {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    pub(super) fn param_first(&self, idx: usize, name: &[u8; 4]) -> Option<i32> {
        let mut visits = 0usize;
        self.collect_first_param_value_inner(idx, name, 0, &mut visits)
    }

    pub(super) fn resolve_active_monsters(
        &self,
        marker_ids: &[i32],
        monsters: &[M3Monster],
    ) -> Vec<usize> {
        let mut out = Vec::with_capacity(marker_ids.len());
        for &marker_id in marker_ids {
            let found = i16::try_from(marker_id)
                .ok()
                .and_then(|id16| self.monster_id_cache.get(&id16).copied())
                .filter(|&mi| {
                    monsters.get(mi).is_some_and(|m| {
                        i32::from(m.identifier) == marker_id
                            && m.alive
                            && (m.flags & MONS_FLAG_INACTIVE) == 0
                    })
                })
                .or_else(|| {
                    monsters.iter().position(|m| {
                        i32::from(m.identifier) == marker_id
                            && m.alive
                            && (m.flags & MONS_FLAG_INACTIVE) == 0
                    })
                });
            if let Some(mi) = found
                && !out.contains(&mi)
            {
                out.push(mi);
            }
        }
        out
    }

    pub(super) fn resolve_alive_monsters(
        &self,
        marker_ids: &[i32],
        monsters: &[M3Monster],
    ) -> Vec<usize> {
        let mut out = Vec::with_capacity(marker_ids.len());
        for &marker_id in marker_ids {
            let found = i16::try_from(marker_id)
                .ok()
                .and_then(|id16| self.monster_id_cache.get(&id16).copied())
                .filter(|&mi| {
                    monsters
                        .get(mi)
                        .is_some_and(|m| i32::from(m.identifier) == marker_id && m.alive)
                })
                .or_else(|| {
                    monsters
                        .iter()
                        .position(|m| i32::from(m.identifier) == marker_id && m.alive)
                });
            if let Some(mi) = found
                && !out.contains(&mi)
            {
                out.push(mi);
            }
        }
        out
    }
}
