//! The `motive clip-worker` process: one conversion or one preview picture,
//! requested as JSON on stdin and reported as JSON lines on stdout. It holds
//! no studio state, so a crash or a kill here cannot reach a live output.
use super::framing::{self, Areas, Framing};
use crate::recordings::{LibraryError, error};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CString, c_char, c_void},
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

pub const DEFAULT_MS: u64 = 30_000;
pub const MIN_MS: u64 = 1_000;
/// The longest a YouTube Short may be, the strictest of the three platforms.
pub const MAX_MS: u64 = 180_000;
type Result<T> = std::result::Result<T, LibraryError>;

#[repr(C)]
#[derive(Default)]
struct NativeSource {
    duration_us: i64,
    width: i32,
    height: i32,
    fps: f64,
    audio: bool,
}
type Progress = unsafe extern "C" fn(*mut c_void, i32) -> bool;
unsafe extern "C" {
    fn motive_clip_probe(path: *const c_char, source: *mut NativeSource) -> i32;
    fn motive_clip_render(
        input: *const c_char,
        output: *const c_char,
        graph: *const c_char,
        encoder: *const c_char,
        start_us: i64,
        end_us: i64,
        fps: i32,
        bitrate: i64,
        progress: Progress,
        data: *mut c_void,
    ) -> i32;
    fn motive_clip_still(
        input: *const c_char,
        graph: *const c_char,
        at_us: i64,
        rgba: *mut u8,
        width: i32,
        height: i32,
    ) -> i32;
}

/// Every error the worker can report; the studio accepts no other text.
pub const CODES: [&str; 12] = [
    "CLIP_SOURCE_UNREADABLE",
    "CLIP_SOURCE_WITHOUT_VIDEO",
    "CLIP_SOURCE_UNSUPPORTED",
    "CLIP_FILTER_FAILED",
    "CLIP_ENCODER_FAILED",
    "CLIP_WRITE_FAILED",
    "CLIP_NO_SPACE",
    "CLIP_CANCELLED",
    "CLIP_LAYER_MISSING",
    "CLIP_RANGE_INVALID",
    "CLIP_RANGE_TOO_SHORT",
    "CLIP_RANGE_TOO_LONG",
];
fn stage(code: i32) -> Result<()> {
    Err(error(match code {
        0 => return Ok(()),
        1 => "CLIP_SOURCE_UNREADABLE",
        2 => "CLIP_SOURCE_WITHOUT_VIDEO",
        3 => "CLIP_SOURCE_UNSUPPORTED",
        4 => "CLIP_FILTER_FAILED",
        5 => "CLIP_ENCODER_FAILED",
        7 => "CLIP_NO_SPACE",
        8 => "CLIP_CANCELLED",
        _ => "CLIP_WRITE_FAILED",
    }))
}

/// Part of the source, in milliseconds from its beginning.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Range {
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
}
impl Range {
    /// What can be rejected before the source is opened.
    pub fn validate(self) -> Result<()> {
        match (self.start_ms, self.end_ms) {
            (Some(start), Some(end)) => length(start, end),
            _ => Ok(()),
        }
    }
    /// The most it can last, known before the source is opened.
    pub fn longest(self) -> u64 {
        match (self.start_ms, self.end_ms) {
            (Some(start), Some(end)) => end.saturating_sub(start).min(MAX_MS),
            (Some(_), None) => MAX_MS,
            (None, _) => DEFAULT_MS,
        }
    }
    /// Without an end, the end of the source; without a start, the last 30 s.
    fn resolve(self, duration_ms: u64) -> Result<(u64, u64)> {
        // An end taken from a rounded duration may pass it by a little.
        let end = match self.end_ms {
            Some(end) if end > duration_ms + 100 => return Err(error("CLIP_RANGE_INVALID")),
            end => end.unwrap_or(duration_ms).min(duration_ms),
        };
        let start = match (self.start_ms, self.end_ms) {
            (Some(start), None) => {
                return length(start, end.min(start + MAX_MS))
                    .map(|()| (start, end.min(start + MAX_MS)));
            }
            (start, _) => start.unwrap_or(end.saturating_sub(DEFAULT_MS)),
        };
        length(start, end).map(|()| (start, end))
    }
}
fn length(start: u64, end: u64) -> Result<()> {
    let length = end.checked_sub(start).ok_or(error("CLIP_RANGE_INVALID"))?;
    if length < MIN_MS {
        Err(error("CLIP_RANGE_TOO_SHORT"))
    } else if length > MAX_MS {
        Err(error("CLIP_RANGE_TOO_LONG"))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    Clip,
    /// One picture at the start of the range.
    Still,
}
#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub task: Task,
    pub input: PathBuf,
    pub output: PathBuf,
    pub framing: Framing,
    pub areas: Areas,
    pub range: Range,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Source {
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub audio: bool,
    /// Portrait material is trimmed without any framing.
    pub vertical: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Done {
    pub start_ms: u64,
    pub end_ms: u64,
    pub encoder: Option<String>,
    pub elapsed_ms: u64,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Source(Source),
    Progress(u32),
    Done(Done),
    Error(String),
}
/// False when the studio is gone: a closed pipe ends the work.
fn report(event: &Event) -> bool {
    let mut line = serde_json::to_vec(event).expect("plain event");
    line.push(b'\n');
    let mut out = std::io::stdout().lock();
    out.write_all(&line).and_then(|()| out.flush()).is_ok()
}
unsafe extern "C" fn progress(_: *mut c_void, percent: i32) -> bool {
    report(&Event::Progress(percent.clamp(0, 99) as u32))
}

fn text(value: &str) -> Result<CString> {
    CString::new(value).map_err(|_| error("CLIP_FILTER_FAILED"))
}
fn native(path: &Path) -> Result<CString> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(path.as_os_str().as_bytes()).map_err(|_| error("CLIP_SOURCE_UNREADABLE"))
}
fn probe(path: &Path) -> Result<Source> {
    let mut found = NativeSource::default();
    stage(unsafe { motive_clip_probe(native(path)?.as_ptr(), &mut found) })?;
    let (width, height) = (found.width.max(0) as u32, found.height.max(0) as u32);
    Ok(Source {
        duration_ms: found.duration_us.max(0) as u64 / 1000,
        width,
        height,
        // Motive produces 30 or 60; anything else goes to the nearer one.
        fps: if found.fps > 45. { 60 } else { 30 },
        audio: found.audio,
        vertical: framing::is_vertical((width, height)),
    })
}
fn perform(request: &Request) -> Result<Done> {
    let started = Instant::now();
    let source = probe(&request.input)?;
    report(&Event::Source(source.clone()));
    let size = (source.width, source.height);
    let input = native(&request.input)?;
    if request.task == Task::Still {
        let last = source.duration_ms.saturating_sub(100);
        let default = source.duration_ms.saturating_sub(DEFAULT_MS);
        let at = request.range.start_ms.unwrap_or(default).min(last);
        let graph = framing::graph(size, source.fps, &request.framing, &request.areas, true)?;
        let (width, height) = framing::STILL;
        let mut pixels = vec![0; (width * height * 4) as usize];
        stage(unsafe {
            motive_clip_still(
                input.as_ptr(),
                text(&graph)?.as_ptr(),
                at as i64 * 1000,
                pixels.as_mut_ptr(),
                width as i32,
                height as i32,
            )
        })?;
        // Whoever reads the picture sees the old one or the new one.
        let partial = request
            .output
            .with_extension(format!("{}.tmp", std::process::id()));
        image::save_buffer_with_format(
            &partial,
            &pixels,
            width,
            height,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .ok()
        .and_then(|()| std::fs::rename(&partial, &request.output).ok())
        .ok_or_else(|| {
            let _ = std::fs::remove_file(&partial);
            error("CLIP_WRITE_FAILED")
        })?;
        return Ok(Done {
            start_ms: at,
            end_ms: at,
            encoder: None,
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
    }
    let (start, end) = request.range.resolve(source.duration_ms)?;
    let graph = framing::graph(size, source.fps, &request.framing, &request.areas, false)?;
    let (graph, output) = (text(&graph)?, native(&request.output)?);
    let render = |encoder: &str| {
        stage(unsafe {
            motive_clip_render(
                input.as_ptr(),
                output.as_ptr(),
                graph.as_ptr(),
                text(encoder)?.as_ptr(),
                start as i64 * 1000,
                end as i64 * 1000,
                source.fps as i32,
                bitrate(source.fps),
                progress,
                std::ptr::null_mut(),
            )
        })
        .map(|()| encoder.to_owned())
    };
    // The hardware may be refused or busy; the software encoder always exists.
    let encoder = render("h264_videotoolbox").or_else(|failure| {
        if failure.code == "CLIP_ENCODER_FAILED" {
            render("libx264")
        } else {
            Err(failure)
        }
    })?;
    Ok(Done {
        start_ms: start,
        end_ms: end,
        encoder: Some(encoder),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}
pub fn bitrate(fps: u32) -> i64 {
    if fps == 60 { 12_000_000 } else { 8_000_000 }
}
pub fn main() -> anyhow::Result<()> {
    let request: Request = serde_json::from_reader(std::io::stdin().lock())?;
    let result = perform(&request);
    let failed = result.is_err();
    report(&match result {
        Ok(done) => Event::Done(done),
        Err(failure) => Event::Error(failure.code.into()),
    });
    if failed {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn range(start_ms: impl Into<Option<u64>>, end_ms: impl Into<Option<u64>>) -> Range {
        Range {
            start_ms: start_ms.into(),
            end_ms: end_ms.into(),
        }
    }
    #[test]
    fn ranges_default_to_the_last_thirty_seconds() {
        for (range, duration, expected) in [
            (range(None, None), 95_000, (65_000, 95_000)),
            (range(None, None), 12_000, (0, 12_000)),
            (range(None, 50_000), 95_000, (20_000, 50_000)),
            (range(80_000, None), 95_000, (80_000, 95_000)),
            (range(10_000, None), 900_000, (10_000, 190_000)),
            (range(1_000, 6_000), 95_000, (1_000, 6_000)),
            // A caller that rounded the duration up still gets the end.
            (range(1_000, 6_050), 6_000, (1_000, 6_000)),
        ] {
            assert_eq!(range.resolve(duration).unwrap(), expected, "{range:?}");
        }
    }
    #[test]
    fn impossible_ranges_are_rejected() {
        for (range, code) in [
            (range(5_000, 4_000), "CLIP_RANGE_INVALID"),
            (range(0, 99_000), "CLIP_RANGE_INVALID"),
            (range(94_500, None), "CLIP_RANGE_TOO_SHORT"),
            (range(96_000, None), "CLIP_RANGE_INVALID"),
            (range(0, 500), "CLIP_RANGE_TOO_SHORT"),
        ] {
            assert_eq!(range.resolve(95_000).unwrap_err().code, code, "{range:?}");
        }
        assert_eq!(
            range(0, MAX_MS + 1).validate().unwrap_err().code,
            "CLIP_RANGE_TOO_LONG"
        );
        range(0, MAX_MS).validate().unwrap();
        assert!(range(None, None).resolve(300).is_err());
    }
    #[test]
    fn every_stage_reports_a_known_code() {
        for code in 1..=9 {
            assert!(CODES.contains(&stage(code).unwrap_err().code));
        }
        assert!(stage(0).is_ok());
    }
}
