//! Decides when the video thread has to look for the next frame.
//!
//! Asking the decoder on every vblank would wake the CPU 144 or 240 times per second for a video
//! with 24 frames. Instead the frame interval is learned from the timestamps and the thread
//! sleeps until shortly before the next frame is due.

use std::time::Duration;

/// Slack before the expected frame, covers timer jitter.
const MARGIN: Duration = Duration::from_millis(3);
/// Poll interval while the interval is unknown or the frame is late.
const POLL: Duration = Duration::from_millis(4);
const MAX_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub struct FramePacer {
    last_pts: Option<i64>,
    interval: Option<Duration>,
}

impl FramePacer {
    /// A new frame with presentation time `pts` (100 ns units) was shown. Returns the time to
    /// sleep. `speed` is the playback rate.
    pub fn frame_shown(&mut self, pts: i64, speed: f64) -> Duration {
        if let Some(last) = self.last_pts.replace(pts) {
            let delta = pts - last;
            // Negative or huge deltas are loops and seeks, they say nothing about the interval.
            if delta > 0 {
                let delta = Duration::from_nanos(delta as u64 * 100);
                if delta <= MAX_INTERVAL {
                    // Always keep the shortest recent interval: with variable frame rates it is
                    // better to look too early than to drop frames.
                    self.interval = Some(match self.interval {
                        Some(old) if delta > old => old + (delta - old) / 8,
                        _ => delta,
                    });
                }
            }
        }
        match self.interval {
            Some(interval) => {
                let real = interval.div_f64(speed.clamp(0.05, 16.0));
                real.saturating_sub(MARGIN).max(Duration::from_millis(1))
            }
            None => POLL,
        }
    }

    /// The decoder had nothing new.
    pub fn no_frame(&self) -> Duration {
        match self.interval {
            Some(i) => (i / 8).clamp(Duration::from_millis(1), POLL),
            None => POLL,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays `seconds` of video against a simulated clock and returns (wakeups, worst delay).
    fn simulate(fps: f64, seconds: f64) -> (u32, f64) {
        let mut pacer = FramePacer::default();
        let interval = 1.0 / fps;
        let (mut now, mut next, mut wakeups, mut worst) = (0.0, 0u64, 0, 0f64);
        while now < seconds {
            wakeups += 1;
            let due = next as f64 * interval;
            let sleep = if now >= due {
                if next > 10 {
                    worst = worst.max(now - due);
                }
                next += 1;
                pacer.frame_shown((due * 1e7) as i64, 1.0)
            } else {
                pacer.no_frame()
            };
            now += sleep.as_secs_f64();
        }
        (wakeups, worst)
    }

    #[test]
    fn few_wakeups_and_no_late_frames() {
        for fps in [23.976, 25.0, 30.0, 59.94, 60.0] {
            let (wakeups, worst) = simulate(fps, 10.0);
            let per_frame = f64::from(wakeups) / (fps * 10.0);
            assert!(
                per_frame < 4.0,
                "{fps} fps: {per_frame:.1} wakeups per frame"
            );
            assert!(worst < 0.0045, "{fps} fps: {worst:.4} s late");
        }
    }

    #[test]
    fn survives_loops() {
        let mut p = FramePacer::default();
        p.frame_shown(0, 1.0);
        let before = p.frame_shown(333_333, 1.0);
        assert_eq!(p.frame_shown(0, 1.0), before);
    }

    #[test]
    fn speed_shortens_the_sleep() {
        let mut p = FramePacer::default();
        p.frame_shown(0, 1.0);
        let normal = p.frame_shown(400_000, 1.0);
        let fast = p.frame_shown(800_000, 2.0);
        assert!(fast < normal);
    }
}
