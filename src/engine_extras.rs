//! Native entry points of the studio extras, apart from the shared FFI table.
use super::{Engine, motive_free};
use std::ffi::{CStr, CString, c_char, c_void};

unsafe extern "C" {
    fn motive_studio_preview_set(engine: *mut c_void, scene: *const c_char) -> bool;
    fn motive_studio_preview_frame(
        engine: *mut c_void,
        dest: *mut u8,
        len: usize,
        width: *mut u32,
        height: *mut u32,
    ) -> u64;
    fn motive_studio_preview_info(engine: *mut c_void) -> *mut c_char;
}
pub struct PreviewFrame {
    pub sequence: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}
impl Engine {
    fn extras_json(&self, raw: *mut c_char) -> serde_json::Value {
        assert!(!raw.is_null(), "native studio contract");
        let value = serde_json::from_slice(unsafe { CStr::from_ptr(raw) }.to_bytes());
        unsafe { motive_free(raw) };
        value.expect("native studio contract")
    }
    /// `None` removes the second view and every resource it owns.
    pub fn show_studio_preview(&mut self, scene: Option<&str>) -> anyhow::Result<()> {
        let scene = CString::new(scene.unwrap_or_default())?;
        self.checked(unsafe { motive_studio_preview_set(self.raw, scene.as_ptr()) })
    }
    pub fn studio_preview_info(&self) -> serde_json::Value {
        self.extras_json(unsafe { motive_studio_preview_info(self.raw) })
    }
    pub fn studio_preview_if_new(&self, previous: u64) -> Option<PreviewFrame> {
        let (mut width, mut height) = (0, 0);
        let sequence = unsafe {
            motive_studio_preview_frame(self.raw, std::ptr::null_mut(), 0, &mut width, &mut height)
        };
        if sequence == 0 || sequence == previous {
            return None;
        }
        let mut pixels = vec![0; width as usize * height as usize * 4];
        let sequence = unsafe {
            motive_studio_preview_frame(
                self.raw,
                pixels.as_mut_ptr(),
                pixels.len(),
                &mut width,
                &mut height,
            )
        };
        Some(PreviewFrame {
            sequence,
            width,
            height,
            pixels,
        })
    }
}
