//! Native entry points of the multistream, apart from the shared FFI table.
use super::{Engine, motive_free};
use crate::core::output::NativeOutput;
use serde::Deserialize;
use std::ffi::{CStr, CString, c_char, c_void};

unsafe extern "C" {
    fn motive_multistream_start(
        engine: *mut c_void,
        index: u32,
        url: *const c_char,
        profile: *const c_char,
        credential: *const c_char,
        binding: *const c_char,
    ) -> bool;
    fn motive_multistream_stop(engine: *mut c_void, index: u32);
    fn motive_multistream_reset(engine: *mut c_void, index: u32) -> bool;
    fn motive_multistream_info(engine: *mut c_void) -> *mut c_char;
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSlot {
    pub output: NativeOutput,
    pub congestion: Option<f32>,
    /// Serial of the encoder this attempt uses; equal serials are one encoder.
    pub video_encoder: Option<u32>,
    pub audio_encoder: Option<u32>,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeMultistream {
    pub state: u8,
    /// Empty until the first start in this process.
    pub slots: Vec<NativeSlot>,
    pub video_encoders: u32,
    pub audio_encoders: u32,
}
/// What the owner confirmed for one outside destination.
pub struct Approval<'a> {
    pub credential: &'a str,
    pub binding: &'a str,
}
impl Engine {
    pub(crate) fn start_multistream(
        &mut self,
        slot: usize,
        url: &str,
        profile: &str,
        approval: Option<Approval>,
    ) -> anyhow::Result<()> {
        let (url, profile) = (CString::new(url)?, CString::new(profile)?);
        let approval = approval
            .map(|a| anyhow::Ok((CString::new(a.credential)?, CString::new(a.binding)?)))
            .transpose()?;
        let (credential, binding) = approval
            .as_ref()
            .map_or((std::ptr::null(), std::ptr::null()), |(c, b)| {
                (c.as_ptr(), b.as_ptr())
            });
        let ok = unsafe {
            motive_multistream_start(
                self.raw,
                slot as u32,
                url.as_ptr(),
                profile.as_ptr(),
                credential,
                binding,
            )
        };
        self.checked(ok)
    }
    pub(crate) fn stop_multistream(&mut self, slot: usize) {
        unsafe { motive_multistream_stop(self.raw, slot as u32) };
    }
    pub(crate) fn reset_multistream(&mut self, slot: usize) -> anyhow::Result<()> {
        let ok = unsafe { motive_multistream_reset(self.raw, slot as u32) };
        self.checked(ok)
    }
    pub(crate) fn multistream_observation(&self) -> NativeMultistream {
        let raw = unsafe { motive_multistream_info(self.raw) };
        assert!(!raw.is_null(), "native multistream contract");
        let value = serde_json::from_slice(unsafe { CStr::from_ptr(raw) }.to_bytes());
        unsafe { motive_free(raw) };
        value.expect("native multistream contract")
    }
}
