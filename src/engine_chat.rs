//! Native entry points of the chat overlay's live messages.
use super::Engine;
use std::ffi::{CString, c_char, c_void};

unsafe extern "C" {
    fn motive_chat_update(engine: *mut c_void, source: *const c_char, json: *const c_char) -> bool;
    fn motive_chat_stamp(engine: *mut c_void, source: *const c_char) -> u64;
    fn motive_chat_shown(
        engine: *mut c_void,
        source: *const c_char,
        ids: *mut u64,
        capacity: u32,
    ) -> u32;
}
impl Engine {
    /// Live content only: the definition, the graph and its revision stay put.
    pub fn update_chat(&mut self, source: &str, messages: &serde_json::Value) -> bool {
        let (Ok(source), Ok(json)) = (CString::new(source), CString::new(messages.to_string()))
        else {
            return false;
        };
        unsafe { motive_chat_update(self.raw, source.as_ptr(), json.as_ptr()) }
    }
    /// Stamp of the list the source shows; `None` when it is new or restyled.
    pub fn chat_stamp(&self, source: &str) -> Option<u64> {
        let source = CString::new(source).ok()?;
        Some(unsafe { motive_chat_stamp(self.raw, source.as_ptr()) }).filter(|stamp| *stamp > 0)
    }
    /// Message ids on screen, top to bottom.
    pub fn chat_shown(&self, source: &str) -> Vec<u64> {
        let Ok(source) = CString::new(source) else {
            return vec![];
        };
        let mut ids = [0; 20];
        let count = unsafe {
            motive_chat_shown(
                self.raw,
                source.as_ptr(),
                ids.as_mut_ptr(),
                ids.len() as u32,
            )
        };
        ids[..count as usize].to_vec()
    }
}
