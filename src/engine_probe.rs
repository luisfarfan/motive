//! Native frame probe for key colour detection, apart from the shared FFI table.
use super::Engine;
use std::ffi::{CString, c_char, c_void};

unsafe extern "C" {
    fn motive_source_probe(
        engine: *mut c_void,
        source: *const c_char,
        dest: *mut u8,
        width: u32,
        height: u32,
    ) -> bool;
}
impl Engine {
    /// One frame of a source without its filter chain, scaled to
    /// `width` x `height`, as premultiplied BGRA with the top row first.
    pub fn source_probe(&self, source: &str, width: u32, height: u32) -> anyhow::Result<Vec<u8>> {
        let source = CString::new(source)?;
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        self.checked(unsafe {
            motive_source_probe(self.raw, source.as_ptr(), pixels.as_mut_ptr(), width, height)
        })?;
        Ok(pixels)
    }
}
