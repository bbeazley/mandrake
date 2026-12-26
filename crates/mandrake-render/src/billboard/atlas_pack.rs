use super::mipmap::blit_atlas_cell_into_page;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
#[cfg(any(not(target_arch = "wasm32"), test))]
use std::sync::atomic::Ordering;

#[cfg(any(not(target_arch = "wasm32"), test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RowBandChunk {
    pub y_start: u32,
    pub y_end: u32,
    pub indices: Vec<usize>,
}

#[cfg(any(not(target_arch = "wasm32"), test))]
pub(super) fn partition_row_bands(
    indices: &[usize],
    page_h: u32,
    max_chunks: usize,
    rect_of: impl Fn(usize) -> (u32, u32, u32),
) -> Vec<RowBandChunk> {
    if indices.is_empty() {
        return Vec::new();
    }
    let mut sorted: Vec<(u32, u32, u64, usize)> = indices
        .iter()
        .map(|&idx| {
            let (y, w, h) = rect_of(idx);
            let y_start = y.min(page_h);
            let y_end = y.saturating_add(h).min(page_h).max(y_start);
            let work = u64::from(w.max(1)) * u64::from(h.max(1));
            (y_start, y_end, work, idx)
        })
        .collect();
    sorted.sort_unstable_by_key(|&(y_start, y_end, _, idx)| (y_start, y_end, idx));

    struct Band {
        y_start: u32,
        y_end: u32,
        work: u64,
        start: usize,
        end: usize,
    }

    let mut bands: Vec<Band> = Vec::new();
    for (i, &(y_start, y_end, work, _)) in sorted.iter().enumerate() {
        if let Some(last) = bands.last_mut()
            && y_start < last.y_end
        {
            last.y_end = last.y_end.max(y_end);
            last.work = last.work.saturating_add(work);
            last.end = i + 1;
        } else {
            bands.push(Band {
                y_start,
                y_end,
                work,
                start: i,
                end: i + 1,
            });
        }
    }

    let target_chunks = max_chunks.max(1).min(bands.len());
    if target_chunks <= 1 {
        let y_start = bands.first().map_or(0, |b| b.y_start);
        let y_end = bands.last().map_or(0, |b| b.y_end);
        return vec![RowBandChunk {
            y_start,
            y_end,
            indices: sorted.into_iter().map(|(_, _, _, idx)| idx).collect(),
        }];
    }

    let mut remaining_work: u64 = bands.iter().map(|b| b.work).sum();
    let mut remaining_chunks = target_chunks;
    let mut band_cursor = 0usize;
    let mut chunks = Vec::with_capacity(target_chunks);

    while band_cursor < bands.len() {
        let chunk_start = band_cursor;
        let mut chunk_end = band_cursor + 1;
        let mut chunk_work = bands[band_cursor].work;

        if remaining_chunks <= 1 {
            chunk_end = bands.len();
            chunk_work = remaining_work;
        } else {
            let target = remaining_work.div_ceil(remaining_chunks as u64);
            while chunk_end < bands.len() && chunk_work < target {
                let next_work = bands[chunk_end].work;
                if chunk_work + next_work > target
                    && (chunk_work + next_work - target) > (target - chunk_work)
                {
                    break;
                }
                chunk_work = chunk_work.saturating_add(next_work);
                chunk_end += 1;
            }
        }

        let y_start = bands[chunk_start].y_start;
        let y_end = bands[chunk_end - 1].y_end;
        let sorted_start = bands[chunk_start].start;
        let sorted_end = bands[chunk_end - 1].end;
        let chunk_indices = sorted[sorted_start..sorted_end]
            .iter()
            .map(|&(_, _, _, idx)| idx)
            .collect();
        chunks.push(RowBandChunk {
            y_start,
            y_end,
            indices: chunk_indices,
        });

        remaining_work = remaining_work.saturating_sub(chunk_work);
        remaining_chunks = remaining_chunks.saturating_sub(1);
        band_cursor = chunk_end;
    }

    chunks
}

#[cfg(test)]
pub(super) fn pack_chunks_parallel(
    page: &mut [u8],
    page_w: u32,
    page_h: u32,
    needs_zero: bool,
    images: &[image::RgbaImage],
    chunks: &[RowBandChunk],
    placement_of: &(impl Fn(usize) -> (u32, u32, u32, u32) + Sync),
) {
    let row_bytes = page_w as usize * 4;
    let chunk_count = chunks.len();
    std::thread::scope(|scope| {
        let mut rest = page;
        let mut cursor_y = 0u32;
        for (i, chunk) in chunks.iter().enumerate() {
            let slice_y0 = cursor_y;
            let slice_y1 = if i + 1 == chunk_count {
                page_h
            } else {
                chunk.y_end.max(slice_y0).min(page_h)
            };
            let split_bytes = (slice_y1 - slice_y0) as usize * row_bytes;
            let (band, tail) = rest.split_at_mut(split_bytes);
            rest = tail;
            cursor_y = slice_y1;
            let indices = chunk.indices.as_slice();
            let mut work = move || {
                if needs_zero {
                    band.fill(0);
                }
                let mut col_scratch = Vec::new();
                for &idx in indices {
                    let (px, py, _, _) = placement_of(idx);
                    blit_atlas_cell_into_page(
                        band,
                        page_w,
                        slice_y0,
                        px,
                        py,
                        &images[idx],
                        &mut col_scratch,
                    );
                }
            };
            if i + 1 == chunk_count {
                work();
            } else {
                scope.spawn(work);
            }
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
const PARALLEL_PACK_MIN_SPRITES: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const PARALLEL_PACK_MIN_PIXELS: u64 = 1_048_576;

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn should_parallel_pack(
    indices: &[usize],
    placement_of: &(impl Fn(usize) -> (u32, u32, u32, u32) + Sync),
) -> bool {
    indices.len() >= PARALLEL_PACK_MIN_SPRITES
        || (indices.len() >= 8
            && indices
                .iter()
                .map(|&idx| {
                    let (_, _, w, h) = placement_of(idx);
                    u64::from(w) * u64::from(h)
                })
                .sum::<u64>()
                >= PARALLEL_PACK_MIN_PIXELS)
}

#[cfg(any(not(target_arch = "wasm32"), test))]
pub(super) struct LayerBandTask {
    pub layer: u32,
    pub y0: u32,
    pub y1: u32,
    pub indices: Vec<usize>,
}

#[cfg(any(not(target_arch = "wasm32"), test))]
pub(super) fn build_shard_band_tasks(
    by_layer: &[Vec<usize>],
    page_h: u32,
    max_chunks_per_layer: usize,
    placement_of: &(impl Fn(usize) -> (u32, u32, u32, u32) + Sync),
) -> Vec<LayerBandTask> {
    let mut tasks = Vec::new();
    for (layer, layer_indices) in by_layer.iter().enumerate() {
        if layer_indices.is_empty() {
            if page_h > 0 {
                tasks.push(LayerBandTask {
                    layer: layer as u32,
                    y0: 0,
                    y1: page_h,
                    indices: Vec::new(),
                });
            }
            continue;
        }
        let chunks = partition_row_bands(layer_indices, page_h, max_chunks_per_layer, |idx| {
            let (_, y, w, h) = placement_of(idx);
            (y, w, h)
        });
        let chunk_count = chunks.len();
        let mut cursor_y = 0u32;
        for (i, chunk) in chunks.into_iter().enumerate() {
            let y0 = cursor_y;
            let y1 = if i + 1 == chunk_count {
                page_h
            } else {
                chunk.y_end.max(y0).min(page_h)
            };
            cursor_y = y1;
            if y1 > y0 {
                tasks.push(LayerBandTask {
                    layer: layer as u32,
                    y0,
                    y1,
                    indices: chunk.indices,
                });
            }
        }
    }
    tasks
}

#[cfg(any(not(target_arch = "wasm32"), test))]
pub(super) fn run_shard_band_tasks_parallel(
    tasks: &[LayerBandTask],
    page_w: u32,
    images: &[image::RgbaImage],
    threads: usize,
    placement_of: &(impl Fn(usize) -> (u32, u32, u32, u32) + Sync),
    on_band: &(impl Fn(u32, u32, u32, &[u8]) + Sync),
) {
    if tasks.is_empty() {
        return;
    }
    let row_bytes = page_w as usize * 4;
    let workers = threads.max(1).min(tasks.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let run_worker = || {
        let mut band_buf = Vec::new();
        let mut col_scratch = Vec::new();
        loop {
            let task_idx = next.fetch_add(1, Ordering::Relaxed);
            let Some(task) = tasks.get(task_idx) else {
                break;
            };
            let height = task.y1 - task.y0;
            let byte_len = height as usize * row_bytes;
            if band_buf.len() < byte_len {
                band_buf.resize(byte_len, 0);
            }
            let band = &mut band_buf[..byte_len];
            band.fill(0);
            for &idx in &task.indices {
                let (px, py, _, _) = placement_of(idx);
                blit_atlas_cell_into_page(
                    band,
                    page_w,
                    task.y0,
                    px,
                    py,
                    &images[idx],
                    &mut col_scratch,
                );
            }
            on_band(task.layer, task.y0, height, band);
        }
    };
    if workers <= 1 {
        run_worker();
        return;
    }
    std::thread::scope(|scope| {
        for _ in 1..workers {
            scope.spawn(run_worker);
        }
        run_worker();
    });
}

pub(super) fn pack_pages_into_buffers(
    pages: &mut [image::RgbaImage],
    page_w: u32,
    page_h: u32,
    images: &[image::RgbaImage],
    by_layer: &[Vec<usize>],
    placement_of: impl Fn(usize) -> (u32, u32, u32, u32) + Sync,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let total_sprites: usize = by_layer.iter().map(Vec::len).sum();
        let should_parallel = threads > 1
            && (total_sprites >= PARALLEL_PACK_MIN_SPRITES
                || (total_sprites >= 8
                    && by_layer
                        .iter()
                        .flatten()
                        .map(|&idx| {
                            let (_, _, w, h) = placement_of(idx);
                            u64::from(w) * u64::from(h)
                        })
                        .sum::<u64>()
                        >= PARALLEL_PACK_MIN_PIXELS));
        if should_parallel {
            let row_bytes = page_w as usize * 4;
            let mut work_items: Vec<(u32, &mut [u8], Vec<usize>)> = Vec::new();
            for (page, layer_indices) in pages.iter_mut().zip(by_layer) {
                if layer_indices.is_empty() {
                    continue;
                }
                let chunks = partition_row_bands(layer_indices, page_h, threads, |idx| {
                    let (_, y, w, h) = placement_of(idx);
                    (y, w, h)
                });
                let chunk_count = chunks.len();
                let mut rest = page.as_mut();
                let mut cursor_y = 0u32;
                for (i, chunk) in chunks.into_iter().enumerate() {
                    let y0 = cursor_y;
                    let y1 = if i + 1 == chunk_count {
                        page_h
                    } else {
                        chunk.y_end.max(y0).min(page_h)
                    };
                    let split_bytes = (y1 - y0) as usize * row_bytes;
                    let (band, tail) = rest.split_at_mut(split_bytes);
                    rest = tail;
                    cursor_y = y1;
                    work_items.push((y0, band, chunk.indices));
                }
            }
            if work_items.len() > 1 {
                let workers = threads.min(work_items.len());
                let queue = Mutex::new(work_items.into_iter());
                let run_worker = || {
                    let mut col_scratch = Vec::new();
                    loop {
                        let next_item = queue.lock().unwrap_or_else(|e| e.into_inner()).next();
                        let Some((y0, band, indices)) = next_item else {
                            break;
                        };
                        for idx in indices {
                            let (px, py, _, _) = placement_of(idx);
                            blit_atlas_cell_into_page(
                                band,
                                page_w,
                                y0,
                                px,
                                py,
                                &images[idx],
                                &mut col_scratch,
                            );
                        }
                    }
                };
                std::thread::scope(|scope| {
                    for _ in 1..workers {
                        scope.spawn(run_worker);
                    }
                    run_worker();
                });
                return;
            }
        }
    }

    let _ = page_h;
    let mut col_scratch = Vec::new();
    for (page, layer_indices) in pages.iter_mut().zip(by_layer) {
        for &idx in layer_indices {
            let (px, py, _, _) = placement_of(idx);
            blit_atlas_cell_into_page(
                page.as_mut(),
                page_w,
                0,
                px,
                py,
                &images[idx],
                &mut col_scratch,
            );
        }
    }
}
