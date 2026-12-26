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

pub(crate) struct BarPreReserve {
    pub(crate) size: u64,
    pub(crate) heap_size: u64,
    pub(crate) chunks: usize,
    release: Option<ReleaseFn>,
}

impl Drop for BarPreReserve {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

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
// Lets the call site infer both `DeviceCreateInfo` and `DeviceQueueCreateInfo` without naming `ash`.
fn create_vulkan_device<'a, Q: Default, D: Default, R>(
    queues: &'a mut [Q; 1],
    create: impl FnOnce(&D) -> R,
    build_device: impl FnOnce(D, &'a [Q]) -> D,
    build_queue: impl FnOnce(Q) -> Q,
) -> R {
    queues[0] = build_queue(Q::default());
    let queues: &'a [Q] = &*queues;
    let info = build_device(D::default(), queues);
    create(&info)
}

impl BarPreReserve {
    #[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
    pub(crate) fn take(adapter: &wgpu::Adapter) -> Option<Self> {
        // SAFETY: `adapter` stays alive for the duration of this call; the temporary logical device
        // is only used for raw unmapped memory reservations and destroyed on `Drop`.
        let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
        let raw_instance = hal.shared_instance().raw_instance();
        let phys = hal.raw_physical_device();
        let props = unsafe { raw_instance.get_physical_device_memory_properties(phys) };
        let type_count = (props.memory_type_count as usize).min(props.memory_types.len());
        let (type_index, memory_type) = props
            .memory_types
            .get(..type_count)?
            .iter()
            .enumerate()
            .find(|(_, t)| t.property_flags.as_raw() & BAR_FLAGS == BAR_FLAGS)?;
        let heap_count = (props.memory_heap_count as usize).min(props.memory_heaps.len());
        let heap_size = props
            .memory_heaps
            .get(..heap_count)?
            .get(memory_type.heap_index as usize)?
            .size;
        if !is_small_bar(heap_size) {
            return None;
        }
        let queue_families =
            unsafe { raw_instance.get_physical_device_queue_family_properties(phys) };
        let queue_family_index =
            u32::try_from(queue_families.iter().position(|f| f.queue_count > 0)?).ok()?;
        let priorities = [1.0f32];
        let mut queues = [Default::default()];
        let raw_device = create_vulkan_device(
            &mut queues,
            |info| unsafe { raw_instance.create_device(phys, info, None) },
            |info, qs| info.queue_create_infos(qs),
            |q| {
                q.queue_family_index(queue_family_index)
                    .queue_priorities(&priorities)
            },
        )
        .ok()?;
        let type_index = type_index as u32;
        let (size, memories) = reserve_chunks(
            heap_size,
            0,
            |size| {
                // SAFETY: valid temporary device and memory type index queried from this physical device.
                call_with(
                    |info| unsafe { raw_device.allocate_memory(info, None) },
                    |info| info.allocation_size(size).memory_type_index(type_index),
                )
                .ok()
            },
            |memory| {
                // SAFETY: cushion allocation returned by `allocate_memory` above, never bound or mapped.
                unsafe { raw_device.free_memory(memory, None) };
            },
        );
        let chunks = memories.len();
        if chunks == 0 {
            // SAFETY: no allocations remain and no queue work was ever submitted on `raw_device`.
            unsafe { raw_device.destroy_device(None) };
            return None;
        }
        let release: ReleaseFn = Box::new(move || {
            // SAFETY: every chunk was allocated on `raw_device`, never bound or mapped, and freed
            // before destroying the temporary logical device.
            for memory in memories {
                unsafe { raw_device.free_memory(memory, None) };
            }
            unsafe { raw_device.destroy_device(None) };
        });
        Some(Self {
            size,
            heap_size,
            chunks,
            release: Some(release),
        })
    }

    #[cfg(any(target_arch = "wasm32", target_vendor = "apple"))]
    pub(crate) fn take(_adapter: &wgpu::Adapter) -> Option<Self> {
        None
    }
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
        let type_count = (props.memory_type_count as usize).min(props.memory_types.len());
        let (type_index, memory_type) = props
            .memory_types
            .get(..type_count)?
            .iter()
            .enumerate()
            .find(|(_, t)| t.property_flags.as_raw() & BAR_FLAGS == BAR_FLAGS)?;
        let heap_count = (props.memory_heap_count as usize).min(props.memory_heaps.len());
        let heap_size = props
            .memory_heaps
            .get(..heap_count)?
            .get(memory_type.heap_index as usize)?
            .size;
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

    #[test]
    fn pre_reserve_drop_runs_release_once() {
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = count.clone();
        let pre = BarPreReserve {
            size: 64 * MIB,
            heap_size: 246 * MIB,
            chunks: 1,
            release: Some(Box::new(move || {
                c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })),
        };
        assert_eq!(pre.size, 64 * MIB);
        assert_eq!(pre.heap_size, 246 * MIB);
        assert_eq!(pre.chunks, 1);
        drop(pre);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[cfg(not(any(target_arch = "wasm32", target_vendor = "apple")))]
    #[test]
    fn pre_reserve_keeps_staging_off_small_bar_under_pressure() {
        use std::sync::OnceLock;
        use std::time::{Duration, Instant};

        static VULKAN_ADAPTER: OnceLock<Option<wgpu::Adapter>> = OnceLock::new();
        let Some(adapter) = VULKAN_ADAPTER
            .get_or_init(|| {
                // Ensure the shared NVIDIA Vulkan driver init runs once under `test_gpu`.
                let _ = crate::tests::test_gpu();
                let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                    backends: wgpu::Backends::VULKAN,
                    ..wgpu::InstanceDescriptor::new_without_display_handle()
                });
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                }))
                .ok()
            })
            .as_ref()
        else {
            return;
        };

        let Some((type_index, heap_size)) = (|| {
            let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
            let raw_instance = hal.shared_instance().raw_instance();
            let phys = hal.raw_physical_device();
            let props = unsafe { raw_instance.get_physical_device_memory_properties(phys) };
            let (idx, ty) = props.memory_types[..props.memory_type_count as usize]
                .iter()
                .enumerate()
                .find(|(_, t)| t.property_flags.as_raw() & BAR_FLAGS == BAR_FLAGS)?;
            let heap = props.memory_heaps[ty.heap_index as usize].size;
            is_small_bar(heap).then_some((idx as u32, heap))
        })() else {
            return;
        };

        // Simulate pre-existing desktop/launcher BAR1 occupancy leaving ~76 MiB free (> 64 MiB
        // staging block size, where unguarded `request_device` grabs BAR1 and stalls uploads).
        let _pressure = (|| -> Option<BarPreReserve> {
            const TARGET_FREE: u64 = 76 * MIB;
            let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
            let raw_instance = hal.shared_instance().raw_instance();
            let phys = hal.raw_physical_device();
            let qf = unsafe { raw_instance.get_physical_device_queue_family_properties(phys) }
                .iter()
                .position(|f| f.queue_count > 0)
                .unwrap_or(0) as u32;
            let priorities = [1.0f32];
            let mut queues = [Default::default()];
            let raw_device = create_vulkan_device(
                &mut queues,
                |info| unsafe { raw_instance.create_device(phys, info, None) },
                |info, qs| info.queue_create_infos(qs),
                |q| q.queue_family_index(qf).queue_priorities(&priorities),
            )
            .ok()?;
            let cushion = call_with(
                |info| unsafe { raw_device.allocate_memory(info, None) },
                |info| {
                    info.allocation_size(TARGET_FREE)
                        .memory_type_index(type_index)
                },
            )
            .ok();
            let Some(cushion) = cushion else {
                unsafe { raw_device.destroy_device(None) };
                return None;
            };
            let mut held = Vec::new();
            let mut held_bytes = 0u64;
            let mut chunk = MAX_CHUNK;
            while chunk >= MIN_CHUNK {
                if let Ok(mem) = call_with(
                    |info| unsafe { raw_device.allocate_memory(info, None) },
                    |info| info.allocation_size(chunk).memory_type_index(type_index),
                ) {
                    held.push(mem);
                    held_bytes += chunk;
                } else {
                    chunk /= 2;
                }
            }
            unsafe { raw_device.free_memory(cushion, None) };
            let chunks = held.len();
            if chunks == 0 {
                unsafe { raw_device.destroy_device(None) };
                return None;
            }
            Some(BarPreReserve {
                size: held_bytes,
                heap_size,
                chunks,
                release: Some(Box::new(move || {
                    for m in held {
                        unsafe { raw_device.free_memory(m, None) };
                    }
                    unsafe { raw_device.destroy_device(None) };
                })),
            })
        })();

        let pre = BarPreReserve::take(adapter);
        let pre_held = pre.as_ref().map_or(0, |p| p.size);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("request_device with BarPreReserve");
        drop(pre);
        let bar = BarReservation::take(&device).expect("small-BAR Vulkan device");
        assert!(
            bar.size > 0 || pre_held == 0,
            "dropping BarPreReserve must release BAR1 so BarReservation can reclaim it"
        );

        let payload = vec![0x5au8; 5 * MIB as usize];
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bar_pre_reserve_staging_probe"),
            size: payload.len() as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });

        let mut samples = Vec::with_capacity(5);
        for _ in 0..5 {
            let t0 = Instant::now();
            queue.write_buffer(&buf, 0, &payload);
            queue.submit([]);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            samples.push(t0.elapsed());
        }
        samples.sort();
        let median = samples[samples.len() / 2];
        eprintln!(
            "BarPreReserve probe: pre={} MiB, post={} MiB ({} chunks), 5 MiB write_buffer median={:.2} ms (all={:?})",
            pre_held >> 20,
            bar.size >> 20,
            bar.chunks,
            median.as_secs_f64() * 1000.0,
            samples,
        );
        assert!(
            median < Duration::from_millis(50),
            "5 MiB queue.write_buffer stalled on PCIe BAR1: median={median:?} (all={samples:?})"
        );
        drop(bar);
    }
}
