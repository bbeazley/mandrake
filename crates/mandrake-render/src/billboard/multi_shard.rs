use super::BillboardInstance;

pub const MULTI_ATLAS_SLOTS: usize = 8;
pub const UNUSED_ATLAS_SLOT_KEY: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct AtlasShardSlotsUniform {
    pub keys: [u32; MULTI_ATLAS_SLOTS],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct MultiShardCacheKey {
    pub atlas_id: u64,
    pub team_id: Option<u64>,
    pub keys: [u32; MULTI_ATLAS_SLOTS],
}

pub(super) const MULTI_SHARD_BG_CACHE_CAP: usize = 128;

pub(super) struct OwnedBufferGuard(pub(super) wgpu::Buffer);

impl Drop for OwnedBufferGuard {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

#[derive(Clone)]
pub(super) struct CachedMultiShardBindGroup {
    pub bind_group: wgpu::BindGroup,
    pub _uniform_guard: std::sync::Arc<OwnedBufferGuard>,
}

pub(super) struct MultiShardLruCache<K, V> {
    cap: usize,
    entries: Vec<(K, V)>,
}

impl<K: PartialEq, V: Clone> MultiShardLruCache<K, V> {
    pub(super) fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            entries: Vec::new(),
        }
    }

    pub(super) fn get_promote(&mut self, key: &K) -> Option<V> {
        let pos = self.entries.iter().rposition(|(k, _)| k == key)?;
        if pos + 1 < self.entries.len() {
            self.entries[pos..].rotate_left(1);
        }
        self.entries.last().map(|(_, v)| v.clone())
    }

    pub(super) fn insert(&mut self, key: K, value: V) {
        if let Some(pos) = self.entries.iter().rposition(|(k, _)| k == &key) {
            self.entries[pos].1 = value;
            if pos + 1 < self.entries.len() {
                self.entries[pos..].rotate_left(1);
            }
            return;
        }
        if self.entries.len() >= self.cap {
            self.entries.remove(0);
        }
        self.entries.push((key, value));
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

pub fn for_each_multi_shard_chunk(
    instances: &[BillboardInstance],
    range: core::ops::Range<u32>,
    has_team: bool,
    team_flag: u32,
    include: impl Fn(&BillboardInstance) -> bool,
    mut f: impl FnMut([u32; MULTI_ATLAS_SLOTS], core::ops::Range<u32>),
) {
    let end = range.end.min(instances.len() as u32);
    let start = range.start.min(end);
    let mut slots = [UNUSED_ATLAS_SLOT_KEY; MULTI_ATLAS_SLOTS];
    let mut count = 0usize;
    let mut chunk_start = 0u32;
    let mut chunk_end = 0u32;

    let emit = |slots: &mut [u32; MULTI_ATLAS_SLOTS],
                count: usize,
                chunk: core::ops::Range<u32>,
                f: &mut dyn FnMut([u32; MULTI_ATLAS_SLOTS], core::ops::Range<u32>)| {
        slots[..count].sort_unstable();
        slots[count..].fill(UNUSED_ATLAS_SLOT_KEY);
        f(*slots, chunk);
    };

    for i in start..end {
        let inst = &instances[i as usize];
        if !include(inst) {
            continue;
        }
        let key = if has_team && (inst.flags & team_flag) != 0 {
            (1u32 << 9) | inst.atlas_shard()
        } else {
            inst.atlas_shard()
        };
        if slots[..count].contains(&key) {
            chunk_end = i + 1;
            continue;
        }
        if count == MULTI_ATLAS_SLOTS {
            emit(&mut slots, count, chunk_start..chunk_end, &mut f);
            count = 0;
        }
        if count == 0 {
            chunk_start = i;
        }
        slots[count] = key;
        count += 1;
        chunk_end = i + 1;
    }

    if count > 0 {
        emit(&mut slots, count, chunk_start..chunk_end, &mut f);
    }
}
