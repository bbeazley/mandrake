use std::path::{Path, PathBuf};

pub(crate) const SIM_TICKS_PER_SECOND: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CaptureRange {
    pub(crate) start: u32,
    pub(crate) end: u32,
}

impl CaptureRange {
    pub(crate) fn tick_count(self) -> u32 {
        self.end - self.start + 1
    }
}

pub(crate) fn parse_capture_range(text: &str) -> Result<CaptureRange, String> {
    let (start_s, end_s) = text
        .split_once(':')
        .ok_or_else(|| format!("invalid --capture-range '{text}': expected START:END"))?;
    let start: u32 = start_s
        .parse()
        .map_err(|e| format!("invalid --capture-range start '{start_s}': {e}"))?;
    let end: u32 = end_s
        .parse()
        .map_err(|e| format!("invalid --capture-range end '{end_s}': {e}"))?;
    if start > end {
        return Err(format!(
            "invalid --capture-range '{text}': START ({start}) must be <= END ({end})"
        ));
    }
    Ok(CaptureRange { start, end })
}

pub(crate) fn parse_capture_fps(text: &str) -> Result<u32, String> {
    let fps: u32 = text
        .parse()
        .map_err(|e| format!("invalid --capture-fps '{text}': {e}"))?;
    if fps == 0 || !fps.is_multiple_of(SIM_TICKS_PER_SECOND) {
        return Err(format!(
            "invalid --capture-fps '{text}': must be a positive multiple of {SIM_TICKS_PER_SECOND}"
        ));
    }
    Ok(fps)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CaptureSpec {
    pub(crate) range: CaptureRange,
    pub(crate) fps: u32,
    pub(crate) output: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SubTickFrame {
    pub(crate) sim_tick: u32,
    pub(crate) sub_index: u32,
    pub(crate) frame_index: u64,
    pub(crate) render_fraction: f32,
    pub(crate) wall_seconds: f64,
    pub(crate) dt_seconds: f32,
}

impl SubTickFrame {
    pub(crate) fn fog_seconds(self, fog_time_override: Option<f32>, fps: u32) -> f32 {
        match fog_time_override {
            Some(base) => base + (self.frame_index as f64 / f64::from(fps)) as f32,
            None => self.wall_seconds as f32,
        }
    }
}

impl CaptureSpec {
    pub(crate) fn sub_steps(&self) -> u32 {
        self.fps / SIM_TICKS_PER_SECOND
    }

    pub(crate) fn total_frames(&self) -> u64 {
        u64::from(self.range.tick_count()) * u64::from(self.sub_steps())
    }

    pub(crate) fn frames_for_tick(&self, sim_tick: u32) -> impl Iterator<Item = SubTickFrame> {
        let sub_steps = self.sub_steps();
        let fps = self.fps;
        let tick_offset = u64::from(sim_tick.saturating_sub(self.range.start));
        let dt_seconds = 1.0 / fps as f32;
        (0..sub_steps).map(move |sub_index| {
            let frame_index = tick_offset * u64::from(sub_steps) + u64::from(sub_index);
            let render_fraction = sub_index as f32 / sub_steps as f32;
            let wall_seconds = f64::from(sim_tick) / f64::from(SIM_TICKS_PER_SECOND)
                + f64::from(sub_index) / f64::from(fps);
            SubTickFrame {
                sim_tick,
                sub_index,
                frame_index,
                render_fraction,
                wall_seconds,
                dt_seconds,
            }
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct FfmpegPipe {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    expected_bytes: usize,
    frames_written: u64,
    output: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FfmpegPipe {
    pub(crate) fn spawn(width: u32, height: u32, fps: u32, output: &Path) -> anyhow::Result<Self> {
        use std::process::{Command, Stdio};

        if let Some(parent) = output.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }

        let size = format!("{width}x{height}");
        let rate = fps.to_string();
        let mut child = Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &size,
                "-r",
                &rate,
                "-i",
                "-",
                "-c:v",
                "libx264",
                "-crf",
                "12",
                "-preset",
                "fast",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(output)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow::anyhow!("failed to spawn ffmpeg: {e}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("ffmpeg stdin was not piped"))?;

        Ok(Self {
            child,
            stdin: Some(stdin),
            expected_bytes: (width as usize) * (height as usize) * 4,
            frames_written: 0,
            output: output.to_path_buf(),
        })
    }

    pub(crate) fn write_frame(&mut self, rgba: &[u8]) -> anyhow::Result<()> {
        use std::io::Write;

        anyhow::ensure!(
            rgba.len() == self.expected_bytes,
            "video frame size mismatch: got {} bytes, expected {}",
            rgba.len(),
            self.expected_bytes
        );
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("ffmpeg stdin already closed"))?;
        stdin.write_all(rgba).map_err(|e| {
            anyhow::anyhow!(
                "failed writing frame {} to ffmpeg: {e}",
                self.frames_written
            )
        })?;
        self.frames_written += 1;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> anyhow::Result<u64> {
        use std::io::Write;

        if let Some(mut stdin) = self.stdin.take() {
            let _ = stdin.flush();
        }
        let out = self
            .child
            .wait_with_output()
            .map_err(|e| anyhow::anyhow!("failed waiting for ffmpeg: {e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            anyhow::bail!(
                "ffmpeg exited with {} while writing {}: {}",
                out.status,
                self.output.display(),
                stderr.trim()
            );
        }
        Ok(self.frames_written)
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct FfmpegPipe;

#[cfg(target_arch = "wasm32")]
impl FfmpegPipe {
    pub(crate) fn spawn(
        _width: u32,
        _height: u32,
        _fps: u32,
        _output: &Path,
    ) -> anyhow::Result<Self> {
        anyhow::bail!("headless video capture is not supported on wasm32")
    }

    pub(crate) fn write_frame(&mut self, _rgba: &[u8]) -> anyhow::Result<()> {
        unreachable!()
    }

    pub(crate) fn finish(self) -> anyhow::Result<u64> {
        unreachable!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Args;
    use clap::Parser;

    #[test]
    fn parse_capture_range_accepts_valid_and_rejects_invalid() {
        assert_eq!(
            parse_capture_range("0:0").unwrap(),
            CaptureRange { start: 0, end: 0 }
        );
        assert_eq!(
            parse_capture_range("100:250").unwrap(),
            CaptureRange {
                start: 100,
                end: 250
            }
        );
        assert_eq!(
            CaptureRange {
                start: 100,
                end: 129
            }
            .tick_count(),
            30
        );
        assert!(parse_capture_range("250:100").is_err());
        assert!(parse_capture_range("100").is_err());
        assert!(parse_capture_range("100:").is_err());
        assert!(parse_capture_range(":100").is_err());
        assert!(parse_capture_range("-1:10").is_err());
        assert!(parse_capture_range("a:b").is_err());
    }

    #[test]
    fn parse_capture_fps_accepts_multiples_of_30() {
        assert_eq!(parse_capture_fps("30").unwrap(), 30);
        assert_eq!(parse_capture_fps("60").unwrap(), 60);
        assert_eq!(parse_capture_fps("120").unwrap(), 120);
        assert_eq!(parse_capture_fps("240").unwrap(), 240);
        assert!(parse_capture_fps("0").is_err());
        assert!(parse_capture_fps("24").is_err());
        assert!(parse_capture_fps("45").is_err());
        assert!(parse_capture_fps("61").is_err());
        assert!(parse_capture_fps("-30").is_err());
    }

    #[test]
    fn sub_tick_stepping_60fps_is_monotonic_and_smooth() {
        let spec = CaptureSpec {
            range: CaptureRange {
                start: 100,
                end: 102,
            },
            fps: 60,
            output: PathBuf::from("out.mp4"),
        };
        assert_eq!(spec.sub_steps(), 2);
        assert_eq!(spec.total_frames(), 6);

        let frames: Vec<SubTickFrame> = (spec.range.start..=spec.range.end)
            .flat_map(|tick| spec.frames_for_tick(tick))
            .collect();
        assert_eq!(frames.len(), 6);

        let expected_fracs = [0.0, 0.5, 0.0, 0.5, 0.0, 0.5];
        for (i, (frame, &frac)) in frames.iter().zip(&expected_fracs).enumerate() {
            assert_eq!(frame.frame_index, i as u64);
            assert!((frame.render_fraction - frac).abs() < 1e-6);
            assert!((frame.dt_seconds - (1.0 / 60.0)).abs() < 1e-6);
            let expected_wall = 100.0 / 30.0 + (i as f64) / 60.0;
            assert!(
                (frame.wall_seconds - expected_wall).abs() < 1e-9,
                "frame {i}: got {}, expected {expected_wall}",
                frame.wall_seconds
            );
            let fog_override = frame.fog_seconds(Some(5.0), spec.fps);
            assert!((fog_override - (5.0 + i as f32 / 60.0)).abs() < 1e-5);
        }
    }

    #[test]
    fn sub_tick_stepping_30fps_and_120fps() {
        let spec30 = CaptureSpec {
            range: CaptureRange { start: 10, end: 11 },
            fps: 30,
            output: PathBuf::from("out.mp4"),
        };
        let f30: Vec<_> = (10..=11).flat_map(|t| spec30.frames_for_tick(t)).collect();
        assert_eq!(f30.len(), 2);
        assert_eq!(f30[0].render_fraction, 0.0);
        assert_eq!(f30[1].render_fraction, 0.0);
        assert!((f30[1].wall_seconds - f30[0].wall_seconds - (1.0 / 30.0)).abs() < 1e-9);

        let spec120 = CaptureSpec {
            range: CaptureRange { start: 0, end: 0 },
            fps: 120,
            output: PathBuf::from("out.mp4"),
        };
        let f120: Vec<_> = spec120.frames_for_tick(0).collect();
        assert_eq!(f120.len(), 4);
        assert_eq!(
            f120.iter().map(|f| f.render_fraction).collect::<Vec<_>>(),
            vec![0.0, 0.25, 0.5, 0.75]
        );
    }

    #[test]
    fn cli_args_parse_capture_flags_and_require_pair() {
        let ok = Args::try_parse_from([
            "mandrake",
            "--capture-range",
            "100:129",
            "--capture-video",
            "clip.mp4",
        ])
        .unwrap();
        assert_eq!(
            ok.capture_range,
            Some(CaptureRange {
                start: 100,
                end: 129
            })
        );
        assert_eq!(ok.capture_fps, 60);
        assert_eq!(ok.capture_video, Some(PathBuf::from("clip.mp4")));
        assert!(ok.is_headless());
        assert!(!crate::args::wants_menu(&ok));

        let custom_fps = Args::try_parse_from([
            "mandrake",
            "--capture-range",
            "10:20",
            "--capture-fps",
            "120",
            "--capture-video",
            "clip.mp4",
        ])
        .unwrap();
        assert_eq!(custom_fps.capture_fps, 120);

        assert!(Args::try_parse_from(["mandrake", "--capture-range", "10:20"]).is_err());
        assert!(Args::try_parse_from(["mandrake", "--capture-video", "clip.mp4"]).is_err());
        assert!(
            Args::try_parse_from([
                "mandrake",
                "--capture-range",
                "20:10",
                "--capture-video",
                "clip.mp4"
            ])
            .is_err()
        );
        assert!(
            Args::try_parse_from([
                "mandrake",
                "--capture-range",
                "10:20",
                "--capture-fps",
                "45",
                "--capture-video",
                "clip.mp4"
            ])
            .is_err()
        );
    }
}
