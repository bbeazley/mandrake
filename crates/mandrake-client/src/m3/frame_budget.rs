use super::ragdoll::RagdollStepStats;
use crate::clock::Instant;

pub(super) struct M3FrameBudget {
    window: crate::app::frame_budget::WarmupWindow,
    last_frame: Option<Instant>,
    intervals_ms: Vec<f32>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) frame_ms: Vec<f32>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) submit_ms: Vec<f32>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) present_ms: Vec<f32>,
    ragdoll_active_ms: Vec<f32>,
    ragdoll_asleep_ms: Vec<f32>,
    max_active: usize,
    max_sleeping: usize,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) reported: bool,
}

impl M3FrameBudget {
    pub(super) fn new(duration_secs: f32) -> Self {
        Self {
            window: crate::app::frame_budget::WarmupWindow::new(duration_secs),
            last_frame: None,
            intervals_ms: Vec::new(),
            frame_ms: Vec::new(),
            submit_ms: Vec::new(),
            present_ms: Vec::new(),
            ragdoll_active_ms: Vec::new(),
            ragdoll_asleep_ms: Vec::new(),
            max_active: 0,
            max_sleeping: 0,
            reported: false,
        }
    }

    pub(super) fn record(
        &mut self,
        now: Instant,
        frame_ms: f32,
        ragdoll_stats: Option<RagdollStepStats>,
    ) -> bool {
        let interval_ms = self
            .last_frame
            .map(|last| now.saturating_duration_since(last).as_secs_f32() * 1e3);
        self.last_frame = Some(now);
        let step = self.window.step(now);
        if matches!(step, crate::app::frame_budget::WarmupStep::WarmingUp) {
            return false;
        }
        if let Some(interval) = interval_ms {
            self.intervals_ms.push(interval);
        }
        self.frame_ms.push(frame_ms);
        if let Some(stats) = ragdoll_stats {
            self.max_active = self.max_active.max(stats.active_count);
            self.max_sleeping = self.max_sleeping.max(stats.sleeping_count);
            if stats.active_count > 0 {
                self.ragdoll_active_ms.push(stats.step_ms as f32);
            } else if stats.sleeping_count > 0 {
                self.ragdoll_asleep_ms.push(stats.step_ms as f32);
            }
        }
        if matches!(step, crate::app::frame_budget::WarmupStep::Done) {
            if !self.reported {
                self.reported = true;
                self.print_report();
            }
            return true;
        }
        false
    }

    pub(super) fn record_submit(&mut self, submit_ms: f32, present_ms: f32) {
        if self.window.is_measuring() && !self.reported {
            self.submit_ms.push(submit_ms);
            self.present_ms.push(present_ms);
        }
    }

    pub(super) fn print_report(&self) {
        use crate::app::frame_budget::{
            BUDGET_MS, count_over_budget, format_row_with_median, summarize,
        };
        let n = self.intervals_ms.len();
        let secs: f32 = self.intervals_ms.iter().sum::<f32>() / 1e3;
        println!(
            "frame-budget (M3): {} frames in {secs:.1} s, {:.1} fps",
            self.frame_ms.len(),
            self.frame_ms.len() as f32 / secs.max(0.001),
        );
        println!(
            "{:<34} {:>8} {:>8} {:>8} {:>8}",
            "part, ms", "median", "avg", "p99", "max"
        );
        println!(
            "{}",
            format_row_with_median("whole frame (interval)", &self.intervals_ms)
        );
        println!(
            "frames over {BUDGET_MS} ms: {} of {n}",
            count_over_budget(&self.intervals_ms),
        );
        println!("{}", format_row_with_median("cpu frame", &self.frame_ms));
        if !self.submit_ms.is_empty() {
            println!(
                "{}",
                format_row_with_median("cpu submit (shell)", &self.submit_ms)
            );
            println!(
                "{}",
                format_row_with_median("cpu present (shell)", &self.present_ms)
            );
        }
        if !self.ragdoll_active_ms.is_empty() || !self.ragdoll_asleep_ms.is_empty() {
            let a = summarize(&self.ragdoll_active_ms);
            let s = summarize(&self.ragdoll_asleep_ms);
            println!(
                "m3 ragdolls (max active {}, max asleep {}): active ({} samples) median {:.4} ms, avg {:.4} ms, p99 {:.4} ms, max {:.4} ms; asleep ({} samples) median {:.4} ms, avg {:.4} ms, max {:.4} ms",
                self.max_active,
                self.max_sleeping,
                self.ragdoll_active_ms.len(),
                a.median,
                a.avg,
                a.p99,
                a.max,
                self.ragdoll_asleep_ms.len(),
                s.median,
                s.avg,
                s.max,
            );
        }
    }
}
