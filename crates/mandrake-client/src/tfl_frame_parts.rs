use crate::app::frame_budget::{
    BUDGET_MS, WarmupStep, WarmupWindow, count_over_budget, format_row_with_median,
};
use crate::clock::Instant;

#[derive(Clone, Copy)]
pub(crate) enum Part {
    GpuWait,
    Tick,
    Prepare,
    Encode,
    HudLayers,
    HudUpload,
    Live,
    Cursor,
    Submit,
    Present,
}
const PARTS: usize = Part::Present as usize + 1;
const PART_NAMES: [&str; PARTS] = [
    "gpu wait (last frame)",
    "cpu ticks: sim, observer, hud",
    "cpu world prepare",
    "cpu world encode",
    "cpu hud layers (software)",
    "cpu hud upload + encode",
    "cpu live overlay",
    "cpu cursor",
    "cpu submit (shell)",
    "cpu present (shell)",
];

pub(crate) struct FrameParts {
    seconds: f32,
    wait: bool,
    window: WarmupWindow,
    last_frame: Option<Instant>,
    mark: Instant,
    parts: [f32; PARTS],
    frames: Vec<[f32; PARTS]>,
    intervals: Vec<f32>,
    done: bool,
}

impl FrameParts {
    pub(crate) fn new(seconds: f32, wait: bool) -> Self {
        let now = Instant::now();
        let mut window = WarmupWindow::new(seconds);
        let _ = window.step(now);
        Self {
            seconds,
            wait,
            window,
            last_frame: None,
            mark: now,
            parts: [0.0; PARTS],
            frames: Vec::new(),
            intervals: Vec::new(),
            done: false,
        }
    }

    pub(crate) fn restart(&mut self) {
        let (seconds, wait) = (self.seconds, self.wait);
        *self = Self::new(seconds, wait);
    }

    pub(crate) fn waits(&self) -> bool {
        self.wait
    }

    pub(crate) fn begin(&mut self) {
        let now = Instant::now();
        let step = self.window.step(now);
        if let Some(last) = self.last_frame
            && !matches!(step, WarmupStep::WarmingUp)
        {
            self.intervals
                .push(now.duration_since(last).as_secs_f32() * 1e3);
            self.frames.push(self.parts);
            if matches!(step, WarmupStep::Done) {
                self.done = true;
            }
        }
        self.last_frame = Some(now);
        self.parts = [0.0; PARTS];
        self.mark = now;
    }

    pub(crate) fn lap(&mut self, part: Part) {
        let now = Instant::now();
        self.parts[part as usize] += now.duration_since(self.mark).as_secs_f32() * 1e3;
        self.mark = now;
    }

    pub(crate) fn add(&mut self, part: Part, ms: f32) {
        self.parts[part as usize] += ms;
    }

    pub(crate) fn done(&self) -> bool {
        self.done
    }

    pub(crate) fn print(&self, size: (u32, u32), what: &str) {
        let n = self.intervals.len();
        let secs: f32 = self.intervals.iter().sum::<f32>() / 1e3;
        println!(
            "frame-budget (TFL): {}x{} {what}: {n} frames in {secs:.1} s, {:.1} fps",
            size.0,
            size.1,
            n as f32 / secs.max(0.001)
        );
        println!(
            "{:<34} {:>8} {:>8} {:>8} {:>8}",
            "part, ms", "median", "avg", "p99", "max"
        );
        let row =
            |name: &str, samples: &[f32]| println!("{}", format_row_with_median(name, samples));
        row("whole frame (interval)", &self.intervals);
        println!(
            "frames over {} ms: {} of {n}",
            BUDGET_MS,
            count_over_budget(&self.intervals)
        );
        for (i, name) in PART_NAMES.iter().enumerate() {
            if i == Part::GpuWait as usize && !self.wait {
                continue;
            }
            let samples: Vec<f32> = self.frames.iter().map(|f| f[i]).collect();
            row(name, &samples);
        }
        let (first, last) = (Part::Tick as usize, Part::Cursor as usize);
        let cpu_total: Vec<f32> = self
            .frames
            .iter()
            .map(|f| f[first..=last].iter().sum())
            .collect();
        row("cpu scene total", &cpu_total);
        let rest: Vec<f32> = self
            .frames
            .iter()
            .zip(&self.intervals)
            .map(|(f, &ms)| ms - f.iter().sum::<f32>())
            .collect();
        row("rest: events, pacing", &rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_give_median_average_p99_and_max() {
        let samples: Vec<f32> = (1..=100).map(|v| v as f32).collect();
        let r = format_row_with_median("x", &samples);
        let cols: Vec<f32> = r
            .split_whitespace()
            .skip(1)
            .map(|v| v.parse().unwrap())
            .collect();
        assert_eq!(cols, vec![50.0, 50.5, 99.0, 100.0]);
    }
}
