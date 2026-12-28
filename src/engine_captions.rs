//! Native entry points of the caption overlay and the recording's own clock.
use super::{Engine, motive_free};
use crate::core::{captions::cues::Timeline, output::OutputTarget};
use std::ffi::{CStr, CString, c_char, c_void};

unsafe extern "C" {
    fn motive_caption_update(
        engine: *mut c_void,
        source: *const c_char,
        json: *const c_char,
    ) -> bool;
    fn motive_caption_stamp(engine: *mut c_void, source: *const c_char) -> u64;
    fn motive_caption_visible(engine: *mut c_void, source: *const c_char) -> bool;
    fn motive_output_timeline(engine: *mut c_void, target: u32) -> *mut c_char;
}
impl Engine {
    /// Live content only: the definition, the graph and its revision stay put.
    pub fn update_caption(&mut self, source: &str, content: &serde_json::Value) -> bool {
        let (Ok(source), Ok(json)) = (CString::new(source), CString::new(content.to_string()))
        else {
            return false;
        };
        unsafe { motive_caption_update(self.raw, source.as_ptr(), json.as_ptr()) }
    }
    /// Stamp of what the source shows; `None` when it is new or restyled.
    pub fn caption_stamp(&self, source: &str) -> Option<u64> {
        let source = CString::new(source).ok()?;
        Some(unsafe { motive_caption_stamp(self.raw, source.as_ptr()) }).filter(|stamp| *stamp > 0)
    }
    pub fn caption_visible(&self, source: &str) -> bool {
        CString::new(source)
            .is_ok_and(|source| unsafe { motive_caption_visible(self.raw, source.as_ptr()) })
    }
    /// Kept after the recording stops, until the next one starts.
    pub fn recording_timeline(&self) -> Timeline {
        let raw = unsafe { motive_output_timeline(self.raw, OutputTarget::Recording.index()) };
        assert!(!raw.is_null(), "native timeline contract");
        let value = serde_json::from_slice(unsafe { CStr::from_ptr(raw) }.to_bytes());
        unsafe { motive_free(raw) };
        value.expect("native timeline contract")
    }
}
