#![cfg_attr(any(target_arch = "wasm32", target_vendor = "apple"), allow(dead_code))]

const MIB: u64 = 1 << 20;
// Keep a small contiguous reserve for the driver so chunking never drives free BAR to zero.
const LEFT_FREE: u64 = 8 * MIB;
const MAX_CHUNK: u64 = 128 * MIB;
const MIN_CHUNK: u64 = 4 * MIB;
// Heaps above 1 GiB are resizable BAR (full VRAM) and must not be reserved.
const SMALL_BAR_MAX: u64 = 1024 * MIB;

// VkMemoryPropertyFlags gpu-allocator prefers for CpuToGpu staging allocations.
const DEVICE_LOCAL: u32 = 0x1;
const HOST_VISIBLE: u32 = 0x2;
const HOST_COHERENT: u32 = 0x4;
const BAR_FLAGS: u32 = DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT;

type ReleaseFn = Box<dyn FnOnce() + Send>;

pub(crate) struct BarReservation {
    pub(crate) size: u64,
    pub(crate) heap_size: u64,
    pub(crate) chunks: usize,
    #[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
    type_index: u32,
    releases: Vec<ReleaseFn>,
}

impl Drop for BarReservation {
    fn drop(&mut self) {
        for release in self.releases.drain(..) {
            release();
        }
    }
}

fn is_small_bar(heap_size: u64) -> bool {
    heap_size > 0 && heap_size <= SMALL_BAR_MAX
}

// Allocate an unmapped cushion of `LEFT_FREE` first, drain remaining free BAR space in descending
// power-of-two chunks, then free the cushion so at least `LEFT_FREE` stays contiguous for the driver.
fn reserve_chunks<M>(
    heap_size: u64,
    already_held: u64,
    mut allocate: impl FnMut(u64) -> Option<M>,
    mut free: impl FnMut(M),
) -> (u64, Vec<M>) {
    let max_total = heap_size.saturating_sub(LEFT_FREE);
    if already_held >= max_total {
        return (0, Vec::new());
    }
    let Some(cushion) = allocate(LEFT_FREE) else {
        return (0, Vec::new());
    };
    let mut added = 0u64;
    let mut chunks = Vec::new();
    let mut chunk_size = MAX_CHUNK;
    while chunk_size >= MIN_CHUNK {
        let remaining_cap = max_total.saturating_sub(already_held + added);
        if chunk_size > remaining_cap {
            chunk_size /= 2;
            continue;
        }
        if let Some(memory) = allocate(chunk_size) {
            chunks.push(memory);
            added += chunk_size;
        } else {
            chunk_size /= 2;
        }
    }
    free(cushion);
    (added, chunks)
}

#[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
// Avoids a direct `ash` dependency by letting the call site infer the Vulkan create-info type.
fn call_with<T: Default, R>(call: impl FnOnce(&T) -> R, build: impl FnOnce(T) -> T) -> R {
    call(&build(T::default()))
}

#[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
fn reserve_on_vulkan(
    device: &wgpu::Device,
    type_index: u32,
    heap_size: u64,
    already_held: u64,
) -> (u64, usize, Option<ReleaseFn>) {
    // SAFETY: the hal device is used only while `device` is alive; raw allocations are never
    // bound, mapped, or touched by wgpu.
    let Some(hal) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
        return (0, 0, None);
    };
    let raw = hal.raw_device();
    let (added, memories) = reserve_chunks(
        heap_size,
        already_held,
        |size| {
            // SAFETY: valid device and memory type index queried from this physical device.
            call_with(
                |info| unsafe { raw.allocate_memory(info, None) },
                |info| info.allocation_size(size).memory_type_index(type_index),
            )
            .ok()
        },
        |memory| {
            // SAFETY: cushion allocation returned by `allocate_memory` above, never bound or mapped.
            unsafe { raw.free_memory(memory, None) };
        },
    );
    let count = memories.len();
    if count == 0 {
        return (0, 0, None);
    }
    let device = device.clone();
    let release: ReleaseFn = Box::new(move || {
        // SAFETY: each chunk was allocated on this device, never bound or mapped, and is freed once.
        if let Some(hal) = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() } {
            let raw = hal.raw_device();
            for memory in memories {
                unsafe { raw.free_memory(memory, None) };
            }
        }
    });
    (added, count, Some(release))
}

impl BarReservation {
    #[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
    pub(crate) fn take(device: &wgpu::Device) -> Option<Self> {
        // SAFETY: the hal device and physical device belong to `device` and stay alive during this call.
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }?;
        let props = unsafe {
            hal.shared_instance()
                .raw_instance()
                .get_physical_device_memory_properties(hal.raw_physical_device())
        };
        let (type_index, memory_type) = props.memory_types[..props.memory_type_count as usize]
            .iter()
            .enumerate()
            .find(|(_, t)| t.property_flags.as_raw() & BAR_FLAGS == BAR_FLAGS)?;
        let heap_size = props.memory_heaps[memory_type.heap_index as usize].size;
        if !is_small_bar(heap_size) {
            return None;
        }
        let type_index = type_index as u32;
        let (size, chunks, release) = reserve_on_vulkan(device, type_index, heap_size, 0);
        let mut releases = Vec::new();
        if let Some(release) = release {
            releases.push(release);
        }
        Some(Self {
            size,
            heap_size,
            chunks,
            type_index,
            releases,
        })
    }

    #[cfg(any(target_arch = "wasm32", target_vendor = "apple"))]
    pub(crate) fn take(_device: &wgpu::Device) -> Option<Self> {
        None
    }

    #[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
    pub(crate) fn top_up(&mut self, device: &wgpu::Device) -> u64 {
        let (added, count, release) =
            reserve_on_vulkan(device, self.type_index, self.heap_size, self.size);
        if added > 0 {
            self.size += added;
            self.chunks += count;
            if let Some(release) = release {
                self.releases.push(release);
            }
        }
        added
    }

    #[cfg(any(target_arch = "wasm32", target_vendor = "apple"))]
    pub(crate) fn top_up(&mut self, _device: &wgpu::Device) -> u64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeHeapState {
        free_regions: Vec<u64>,
        next_id: usize,
        live: Vec<(usize, u64)>,
    }

    struct FakeHeap {
        heap_size: u64,
        state: RefCell<FakeHeapState>,
    }

    impl FakeHeap {
        fn new(heap_size: u64, free_regions: &[u64]) -> Self {
            Self {
                heap_size,
                state: RefCell::new(FakeHeapState {
                    free_regions: free_regions.to_vec(),
                    next_id: 1,
                    live: Vec::new(),
                }),
            }
        }

        fn allocate(&self, size: u64) -> Option<(usize, u64)> {
            let mut s = self.state.borrow_mut();
            let idx = s.free_regions.iter().position(|&r| r >= size)?;
            s.free_regions[idx] -= size;
            if s.free_regions[idx] == 0 {
                s.free_regions.remove(idx);
            }
            let id = s.next_id;
            s.next_id += 1;
            s.live.push((id, size));
            Some((id, size))
        }

        fn free(&self, chunk: (usize, u64)) {
            let mut s = self.state.borrow_mut();
            let pos = s
                .live
                .iter()
                .position(|&entry| entry == chunk)
                .expect("double free or unknown chunk");
            s.live.remove(pos);
            s.free_regions.push(chunk.1);
        }

        fn reserve(&self, already_held: u64) -> (u64, Vec<(usize, u64)>) {
            reserve_chunks(
                self.heap_size,
                already_held,
                |s| self.allocate(s),
                |c| self.free(c),
            )
        }

        fn total_free(&self) -> u64 {
            self.state.borrow().free_regions.iter().sum()
        }

        fn max_contiguous_free(&self) -> u64 {
            self.state
                .borrow()
                .free_regions
                .iter()
                .copied()
                .max()
                .unwrap_or(0)
        }

        fn live_is_empty(&self) -> bool {
            self.state.borrow().live.is_empty()
        }

        fn external_free(&self, size: u64) {
            self.state.borrow_mut().free_regions.push(size);
        }
    }

    #[test]
    fn high_free_bar_reserves_down_to_left_free() {
        let heap = FakeHeap::new(246 * MIB, &[200 * MIB]);
        let (added, chunks) = heap.reserve(0);
        assert_eq!(added, 192 * MIB);
        assert_eq!(chunks.len(), 2);
        assert_eq!(heap.total_free(), 8 * MIB);
        assert!(heap.max_contiguous_free() >= LEFT_FREE);
        for c in chunks {
            heap.free(c);
        }
        assert!(heap.live_is_empty());
        assert_eq!(heap.total_free(), 200 * MIB);
    }

    #[test]
    fn sub_64_mib_free_bar_is_still_reserved() {
        let heap = FakeHeap::new(246 * MIB, &[56 * MIB]);
        let (added, chunks) = heap.reserve(0);
        assert_eq!(added, 48 * MIB);
        assert_eq!(chunks.len(), 2);
        assert_eq!(heap.total_free(), 8 * MIB);
        assert!(heap.max_contiguous_free() >= LEFT_FREE);
    }

    #[test]
    fn fragmented_bar_is_drained_in_multiple_chunks_with_cushion() {
        let heap = FakeHeap::new(246 * MIB, &[20 * MIB, 18 * MIB, 14 * MIB, 10 * MIB]);
        let (added, chunks) = heap.reserve(0);
        assert_eq!(added, 48 * MIB);
        assert!(chunks.len() >= 4);
        assert!(heap.max_contiguous_free() >= LEFT_FREE);
        assert!(heap.total_free() <= 14 * MIB);
    }

    #[test]
    fn top_up_claims_memory_freed_by_external_apps() {
        let heap = FakeHeap::new(246 * MIB, &[6 * MIB]);
        let (initial, mut held) = heap.reserve(0);
        assert_eq!(initial, 0);
        assert!(held.is_empty());
        assert_eq!(heap.total_free(), 6 * MIB);

        heap.external_free(44 * MIB);
        let (added, more) = heap.reserve(initial);
        assert_eq!(added, 40 * MIB);
        assert!(!more.is_empty());
        held.extend(more);
        let total_held = initial + added;
        assert_eq!(heap.total_free(), 10 * MIB);
        assert!(heap.max_contiguous_free() >= LEFT_FREE);

        let (second, more2) = heap.reserve(total_held);
        assert_eq!(second, 0);
        assert!(more2.is_empty());

        heap.external_free(40 * MIB);
        let (third, more3) = heap.reserve(total_held);
        assert_eq!(third, 40 * MIB);
        held.extend(more3);
        assert_eq!(heap.total_free(), 10 * MIB);
        assert!(heap.max_contiguous_free() >= LEFT_FREE);

        for c in held {
            heap.free(c);
        }
        assert!(heap.live_is_empty());
        assert_eq!(heap.total_free(), 90 * MIB);
    }

    #[test]
    fn already_below_left_free_leaves_driver_headroom_untouched() {
        let heap = FakeHeap::new(246 * MIB, &[6 * MIB]);
        let (added, chunks) = heap.reserve(0);
        assert_eq!(added, 0);
        assert!(chunks.is_empty());
        assert_eq!(heap.total_free(), 6 * MIB);
    }

    #[test]
    fn resizable_bar_is_skipped() {
        assert!(!is_small_bar(0));
        assert!(is_small_bar(246 * MIB));
        assert!(is_small_bar(256 * MIB));
        assert!(is_small_bar(SMALL_BAR_MAX));
        assert!(!is_small_bar(SMALL_BAR_MAX + 1));
        assert!(!is_small_bar(16 * 1024 * MIB));
    }

    #[test]
    fn drop_releases_every_reserved_batch() {
        let freed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let r1 = {
            let f = freed.clone();
            Box::new(move || f.lock().unwrap().push(1u32)) as ReleaseFn
        };
        let r2 = {
            let f = freed.clone();
            Box::new(move || f.lock().unwrap().push(2u32)) as ReleaseFn
        };
        let reservation = BarReservation {
            size: 48 * MIB,
            heap_size: 246 * MIB,
            chunks: 3,
            #[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
            type_index: 0,
            releases: vec![r1, r2],
        };
        drop(reservation);
        assert_eq!(*freed.lock().unwrap(), vec![1, 2]);
    }
}
