//! Health of one destination from counters libobs already keeps. It describes
//! what left this Mac, never what the platform received. Pure: no engine, no IO.
use serde::Serialize;
use std::collections::VecDeque;

const SAMPLE_MS: u64 = 900;
const WINDOW_MS: u64 = 6_000;
/// Shorter than this there is nothing to divide by yet.
const MEASURE_MS: u64 = 2_500;

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Not sending.
    #[default]
    Idle,
    /// Sending, still too soon to judge.
    Measuring,
    Good,
    Warning,
    Critical,
    /// Connected, but nothing has left for the whole window.
    Stalled,
}
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Health {
    pub level: Level,
    pub sent_kbps: Option<u64>,
    /// Null where OBS has no such counter: only RTMP(S) drops and queues frames.
    pub dropped_percent: Option<f64>,
    pub congestion_percent: Option<u32>,
}
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub at_ms: u64,
    pub bytes: u64,
    pub frames: u32,
    pub dropped: i32,
    pub congestion: Option<f32>,
}
#[derive(Clone, Debug, Default)]
pub struct Meter {
    samples: VecDeque<Sample>,
}
impl Meter {
    pub fn clear(&mut self) {
        self.samples.clear();
    }
    pub fn push(&mut self, sample: Sample) {
        if let Some(last) = self.samples.back()
            && sample.at_ms < last.at_ms + SAMPLE_MS
        {
            return;
        }
        self.samples.push_back(sample);
        // Keep one sample at or beyond the window so it is always covered.
        while self.samples.len() > 2 && sample.at_ms - self.samples[1].at_ms >= WINDOW_MS {
            self.samples.pop_front();
        }
    }
    pub fn read(&self, sending: bool) -> Health {
        if !sending {
            return Health::default();
        }
        let measuring = Health {
            level: Level::Measuring,
            ..Health::default()
        };
        let (Some(first), Some(last)) = (self.samples.front(), self.samples.back()) else {
            return measuring;
        };
        let elapsed = last.at_ms - first.at_ms;
        if elapsed < MEASURE_MS {
            return measuring;
        }
        let bytes = last.bytes.saturating_sub(first.bytes);
        let sent_kbps = bytes * 8 / elapsed;
        let reported = last.congestion.is_some();
        let dropped = f64::from(last.dropped.saturating_sub(first.dropped).max(0));
        let frames = f64::from(last.frames.saturating_sub(first.frames));
        // libobs counts every frame handed over, including those later dropped.
        let dropped = if frames > 0. {
            (dropped * 100. / frames).min(100.)
        } else {
            0.
        };
        let congestion = last
            .congestion
            .map(|value| (value.clamp(0., 1.) * 100.).round() as u32);
        let level = if bytes == 0 {
            Level::Stalled
        } else if reported && dropped >= 5. || congestion.is_some_and(|c| c >= 90) {
            Level::Critical
        } else if reported && dropped >= 1. || congestion.is_some_and(|c| c >= 50) {
            Level::Warning
        } else {
            Level::Good
        };
        Health {
            level,
            sent_kbps: Some(sent_kbps),
            dropped_percent: reported.then_some((dropped * 100.).round() / 100.),
            congestion_percent: congestion,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feed(seconds: u64, step: impl Fn(u64) -> Sample) -> Meter {
        let mut meter = Meter::default();
        for second in 0..=seconds {
            meter.push(step(second));
        }
        meter
    }
    fn steady(second: u64) -> Sample {
        Sample {
            at_ms: second * 1000,
            bytes: second * 332_500,
            frames: second as u32 * 30,
            dropped: 0,
            congestion: Some(0.02),
        }
    }
    #[test]
    fn a_steady_destination_is_good_only_once_it_can_be_measured() {
        assert_eq!(Meter::default().read(false).level, Level::Idle);
        assert_eq!(feed(1, steady).read(true).level, Level::Measuring);
        let health = feed(30, steady).read(true);
        assert_eq!(health.level, Level::Good);
        assert_eq!(health.sent_kbps, Some(2660));
        assert_eq!(health.dropped_percent, Some(0.));
        assert_eq!(feed(30, steady).read(false), Health::default());
    }
    #[test]
    fn drops_and_queueing_are_graded_and_forgotten_after_the_window() {
        let dropping = |rate: i32| {
            feed(20, move |s| Sample {
                dropped: s as i32 * rate,
                ..steady(s)
            })
        };
        assert_eq!(dropping(1).read(true).level, Level::Warning);
        assert_eq!(dropping(3).read(true).level, Level::Critical);
        let queue = |congestion| {
            feed(20, move |s| Sample {
                congestion: Some(congestion),
                ..steady(s)
            })
        };
        assert_eq!(queue(0.6).read(true).level, Level::Warning);
        assert_eq!(queue(0.95).read(true).level, Level::Critical);
        let recovered = feed(30, |s| Sample {
            dropped: s.min(10) as i32 * 10,
            ..steady(s)
        });
        assert_eq!(recovered.read(true).level, Level::Good);
    }
    #[test]
    fn silence_is_a_stall_and_missing_counters_stay_missing() {
        let stalled = feed(20, |s| Sample {
            bytes: 1000,
            congestion: None,
            ..steady(s)
        });
        let health = stalled.read(true);
        assert_eq!(health.level, Level::Stalled);
        assert_eq!(health.sent_kbps, Some(0));
        assert_eq!(health.dropped_percent, None);
        assert_eq!(health.congestion_percent, None);
    }
    #[test]
    fn frequent_reads_never_shrink_the_window() {
        let mut meter = Meter::default();
        for tick in 0..200u64 {
            meter.push(Sample {
                at_ms: tick * 100,
                bytes: tick * 33_250,
                ..steady(0)
            });
        }
        assert!(meter.samples.len() < 10);
        assert_eq!(meter.read(true).sent_kbps, Some(2660));
    }
}
