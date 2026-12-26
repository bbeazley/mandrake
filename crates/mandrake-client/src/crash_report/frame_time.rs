use std::sync::{Mutex, OnceLock};

use mandrake_common::report::truncate_utf8_tail;

pub(super) const FRAME_TIME_RING_CAP: usize = 600;
const PAUSE_THRESHOLD_MS: f32 = 2000.0;

pub(super) struct FrameTimeTracker {
    samples: [f32; FRAME_TIME_RING_CAP],
    len: usize,
    next: usize,
    last_present: Option<crate::clock::Instant>,
    total_frames: u64,
    total_ms: f64,
    session_spikes_33: u64,
    session_spikes_50: u64,
    session_spikes_100: u64,
    session_spikes_250: u64,
    session_max_ms: f32,
    pauses: u64,
}

impl FrameTimeTracker {
    pub(super) const fn new() -> Self {
        Self {
            samples: [0.0; FRAME_TIME_RING_CAP],
            len: 0,
            next: 0,
            last_present: None,
            total_frames: 0,
            total_ms: 0.0,
            session_spikes_33: 0,
            session_spikes_50: 0,
            session_spikes_100: 0,
            session_spikes_250: 0,
            session_max_ms: 0.0,
            pauses: 0,
        }
    }

    pub(super) fn reset(&mut self) {
        self.len = 0;
        self.next = 0;
        self.last_present = None;
        self.total_frames = 0;
        self.total_ms = 0.0;
        self.session_spikes_33 = 0;
        self.session_spikes_50 = 0;
        self.session_spikes_100 = 0;
        self.session_spikes_250 = 0;
        self.session_max_ms = 0.0;
        self.pauses = 0;
    }

    pub(super) fn record_present(&mut self, now: crate::clock::Instant) {
        if let Some(prev) = self.last_present {
            let dt_ms = now.saturating_duration_since(prev).as_secs_f32() * 1000.0;
            self.record_interval_ms(dt_ms);
        }
        self.last_present = Some(now);
    }

    pub(super) fn record_interval_ms(&mut self, dt_ms: f32) {
        if !dt_ms.is_finite() || dt_ms < 0.0 {
            return;
        }
        if dt_ms > PAUSE_THRESHOLD_MS {
            self.pauses += 1;
            return;
        }
        self.samples[self.next] = dt_ms;
        self.next = (self.next + 1) % FRAME_TIME_RING_CAP;
        if self.len < FRAME_TIME_RING_CAP {
            self.len += 1;
        }
        self.total_frames += 1;
        self.total_ms += f64::from(dt_ms);
        if dt_ms > self.session_max_ms {
            self.session_max_ms = dt_ms;
        }
        if dt_ms > 33.0 {
            self.session_spikes_33 += 1;
        }
        if dt_ms > 50.0 {
            self.session_spikes_50 += 1;
        }
        if dt_ms > 100.0 {
            self.session_spikes_100 += 1;
        }
        if dt_ms > 250.0 {
            self.session_spikes_250 += 1;
        }
    }

    pub(super) fn format_summary(&self) -> Option<String> {
        if self.len == 0 {
            return None;
        }
        let mut recent = Vec::with_capacity(self.len);
        let mut r33 = 0u64;
        let mut r50 = 0u64;
        let mut r100 = 0u64;
        let mut r250 = 0u64;
        for &ms in &self.samples[..self.len] {
            recent.push(ms);
            if ms > 33.0 {
                r33 += 1;
            }
            if ms > 50.0 {
                r50 += 1;
            }
            if ms > 100.0 {
                r100 += 1;
            }
            if ms > 250.0 {
                r250 += 1;
            }
        }
        recent.sort_by(f32::total_cmp);
        let p50 = nearest_rank_percentile(&recent, 50);
        let p95 = nearest_rank_percentile(&recent, 95);
        let p99 = nearest_rank_percentile(&recent, 99);
        let recent_max = *recent.last().unwrap_or(&0.0);
        let avg_fps = if self.total_ms > 0.0 {
            (self.total_frames as f64) * 1000.0 / self.total_ms
        } else {
            0.0
        };
        Some(format!(
            "[perf] frames={} avg_fps={:.1} recent(n={}): p50={:.1}ms p95={:.1}ms p99={:.1}ms max={:.1}ms session_max={:.1}ms | spikes(recent/session): >33ms={}/{} >50ms={}/{} >100ms={}/{} >250ms={}/{} pauses(>2s)={}",
            self.total_frames,
            avg_fps,
            self.len,
            p50,
            p95,
            p99,
            recent_max,
            self.session_max_ms,
            r33,
            self.session_spikes_33,
            r50,
            self.session_spikes_50,
            r100,
            self.session_spikes_100,
            r250,
            self.session_spikes_250,
            self.pauses,
        ))
    }
}

fn nearest_rank_percentile(sorted: &[f32], pct: usize) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (sorted.len() * pct).div_ceil(100).saturating_sub(1);
    sorted[idx.min(sorted.len() - 1)]
}

static FRAME_TIMES: OnceLock<Mutex<FrameTimeTracker>> = OnceLock::new();

fn frame_time_tracker() -> &'static Mutex<FrameTimeTracker> {
    FRAME_TIMES.get_or_init(|| Mutex::new(FrameTimeTracker::new()))
}

pub fn record_frame_present(now: crate::clock::Instant) {
    if let Ok(mut tracker) = frame_time_tracker().try_lock() {
        tracker.record_present(now);
    }
}

pub fn record_frame_interval_ms(dt_ms: f32) {
    if let Ok(mut tracker) = frame_time_tracker().try_lock() {
        tracker.record_interval_ms(dt_ms);
    }
}

pub fn reset_frame_timings() {
    match frame_time_tracker().try_lock() {
        Ok(mut tracker) => tracker.reset(),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner().reset(),
        Err(std::sync::TryLockError::WouldBlock) => {}
    }
}

pub fn frame_time_summary() -> Option<String> {
    match frame_time_tracker().try_lock() {
        Ok(tracker) => tracker.format_summary(),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner().format_summary(),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

pub(super) fn append_perf_line(mut base: String, perf: Option<String>, max_bytes: usize) -> String {
    let Some(perf) = perf else {
        return base;
    };
    if base.is_empty() {
        return truncate_utf8_tail(&perf, max_bytes);
    }
    if !base.ends_with('\n') {
        base.push('\n');
    }
    base.push_str(&perf);
    truncate_utf8_tail(&base, max_bytes)
}
