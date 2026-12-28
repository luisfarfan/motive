//! What macOS is told about how busy Motive is.
//!
//! macOS throttles an app nobody can see (hidden, covered, behind a locked
//! screen): every thread drops to the lowest priority band and its timers are
//! delayed. That suits an idle studio and breaks one that is producing. Once
//! per health poll the owner works out which of the two it is, and
//! `native/process-activity.m` holds the matching process activity. Evidence
//! and limits are in `docs/h24-process-activity.md`.
use super::Production;
use serde::Serialize;
use serde_json::Value;
use std::ffi::c_int;

unsafe extern "C" {
    fn motive_process_activity(level: c_int);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessActivity {
    /// Nothing is captured on stage or written: macOS may throttle the app.
    #[default]
    Idle,
    /// A capture is live on stage. Not throttled; the Mac may still sleep
    /// when idle.
    Capture,
    /// A recording, a stream to one or several destinations, or the replay
    /// buffer is running. Not throttled, and the Mac does not sleep when idle.
    Output,
}

impl ProcessActivity {
    /// `sources` is the health report of the visual sources: a capture
    /// counts while it is active, that is, on stage, whether or not frames
    /// are arriving. A pattern, an overlay or a capture left off stage does
    /// not keep the app awake.
    pub fn of(output_busy: bool, sources: &Value) -> Self {
        if output_busy {
            return Self::Output;
        }
        let capturing = sources.as_array().into_iter().flatten().any(|source| {
            source["active"] == true
                && matches!(
                    source["kind"].as_str(),
                    Some("window" | "display" | "application" | "camera")
                )
        });
        if capturing { Self::Capture } else { Self::Idle }
    }

    fn level(self) -> c_int {
        match self {
            Self::Idle => 0,
            Self::Capture => 1,
            Self::Output => 2,
        }
    }
}

impl Production {
    /// Once per health poll, on the owner thread, after outputs and sources
    /// have been observed. The native side is only told about a change.
    pub(super) fn note_process_activity(&mut self) {
        let activity = ProcessActivity::of(
            self.outputs.busy() || self.replay().busy() || self.multistream_busy(),
            &self.source_health,
        );
        if activity != self.process_activity {
            self.process_activity = activity;
            unsafe { motive_process_activity(activity.level()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ProcessActivity;
    use serde_json::json;

    #[test]
    fn an_idle_studio_may_be_throttled() {
        assert_eq!(ProcessActivity::of(false, &json!([])), ProcessActivity::Idle);
        let stage = json!([{"kind":"pattern","active":true},{"kind":"overlay","active":true}]);
        assert_eq!(ProcessActivity::of(false, &stage), ProcessActivity::Idle);
        // Before the first health poll the report is not a list yet.
        assert_eq!(ProcessActivity::of(false, &json!(null)), ProcessActivity::Idle);
    }

    #[test]
    fn a_capture_on_stage_keeps_the_app_awake() {
        for kind in ["window", "display", "application", "camera"] {
            let stage = json!([{"kind":"pattern","active":true},{"kind":kind,"active":true}]);
            assert_eq!(ProcessActivity::of(false, &stage), ProcessActivity::Capture, "{kind}");
        }
        // Still on stage when its frames stop: the health issue is not a reason to sleep.
        let stalled = json!([{"kind":"window","active":true,"issue":"CAPTURE_NOT_READY"}]);
        assert_eq!(ProcessActivity::of(false, &stalled), ProcessActivity::Capture);
    }

    #[test]
    fn a_capture_off_stage_does_not() {
        let stage = json!([{"kind":"camera","active":false},{"kind":"window","active":false}]);
        assert_eq!(ProcessActivity::of(false, &stage), ProcessActivity::Idle);
    }

    #[test]
    fn an_output_outranks_everything() {
        assert_eq!(ProcessActivity::of(true, &json!([])), ProcessActivity::Output);
        let stage = json!([{"kind":"camera","active":true}]);
        assert_eq!(ProcessActivity::of(true, &stage), ProcessActivity::Output);
    }

    #[test]
    fn status_names_the_three_levels() {
        let names = [ProcessActivity::Idle, ProcessActivity::Capture, ProcessActivity::Output]
            .map(|activity| serde_json::to_value(activity).unwrap());
        assert_eq!(names, [json!("idle"), json!("capture"), json!("output")]);
    }
}
