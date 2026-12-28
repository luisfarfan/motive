//! One recognition session: a thread moves the tapped input to Apple's
//! on-device analyzer and results come back on a channel. The studio's own
//! threads never wait for it.
use super::cues::Word;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char, c_void},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

type NativeEvent = extern "C" fn(*mut c_void, i32, *const c_char);
unsafe extern "C" {
    fn clock_gettime_nsec_np(clock: libc::clockid_t) -> u64;
    fn motive_speech_open(
        locale: *const c_char,
        event: NativeEvent,
        context: *mut c_void,
    ) -> *mut c_void;
    fn motive_speech_feed(handle: *mut c_void, samples: *const f32, count: isize) -> bool;
    fn motive_speech_flush(handle: *mut c_void);
    fn motive_speech_close(handle: *mut c_void);
    fn motive_speech_languages(locales: *const c_char, event: NativeEvent, context: *mut c_void);
    fn motive_speech_install(locale: *const c_char, event: NativeEvent, context: *mut c_void);
    fn motive_caption_select(input: *const c_char);
    fn motive_caption_read(out: *mut f32, capacity: u32, timestamp: *mut u64) -> u32;
    fn motive_caption_dropped() -> u64;
}
const RATE: u64 = 48_000;
/// Closer than this, a block continues the previous one.
const SLACK_NS: u64 = 20_000_000;
/// Silence put where audio is missing, so words around it are not joined.
const MAX_FILL: u64 = RATE / 2;
const BEAT: Duration = Duration::from_millis(40);

/// The clock libobs stamps audio with (`mach_absolute_time`).
pub fn now_ns() -> u64 {
    unsafe { clock_gettime_nsec_np(libc::CLOCK_UPTIME_RAW) }
}
/// Which input the mixer copies; `None` stops the copy.
pub fn select_input(id: Option<&str>) {
    let id = CString::new(id.unwrap_or_default()).unwrap_or_default();
    unsafe { motive_caption_select(id.as_ptr()) }
}

#[derive(Debug)]
pub enum Event {
    Ready(String),
    Result(Heard),
    Failed(String),
    Flushed,
    Closed,
    Languages(BTreeMap<String, String>),
    /// Empty when the model was installed; otherwise the error code.
    Installed(String),
}
impl Event {
    fn from_native(kind: i32, text: &str) -> Option<Self> {
        Some(match kind {
            1 => Self::Ready(text.into()),
            2 => Self::Result(serde_json::from_str(text).ok()?),
            3 => Self::Failed(text.into()),
            4 => Self::Flushed,
            5 => Self::Closed,
            6 => Self::Languages(serde_json::from_str(text).ok()?),
            7 => Self::Installed(text.into()),
            _ => return None,
        })
    }
}
/// Times are seconds of audio given to the session.
#[derive(Clone, Debug, Deserialize)]
pub struct Heard {
    #[serde(rename = "final")]
    pub is_final: bool,
    pub end: f64,
    words: Vec<(String, f64, f64)>,
}
impl Heard {
    pub fn text(&self) -> String {
        self.words.iter().map(|w| w.0.as_str()).collect()
    }
}
/// Native code sends `closed` exactly once and nothing after it.
extern "C" fn receive(context: *mut c_void, kind: i32, text: *const c_char) {
    let sender = context.cast::<Sender<Event>>();
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    if let Some(event) = Event::from_native(kind, &text) {
        let closed = matches!(event, Event::Closed);
        let _ = unsafe { &*sender }.send(event);
        if closed {
            drop(unsafe { Box::from_raw(sender) });
        }
    }
}
fn listen() -> (*mut c_void, Receiver<Event>) {
    let (send, receive) = mpsc::channel();
    (Box::into_raw(Box::new(send)).cast(), receive)
}
/// Reads which models are on this Mac. Downloads nothing.
pub fn languages(ids: &[&str]) -> Receiver<Event> {
    let (context, events) = listen();
    let ids = CString::new(ids.join(",")).expect("own identifiers");
    unsafe { motive_speech_languages(ids.as_ptr(), receive, context) };
    events
}
/// Downloads one model from Apple through macOS.
pub fn install(id: &str) -> Receiver<Event> {
    let (context, events) = listen();
    let id = CString::new(id).expect("own identifier");
    unsafe { motive_speech_install(id.as_ptr(), receive, context) };
    events
}

/// Sample position in the session → system time.
#[derive(Default)]
pub struct Clock {
    anchors: Vec<(u64, u64)>,
    fed: u64,
}
impl Clock {
    /// Accepts a block and returns how much silence goes before it.
    fn push(&mut self, timestamp_ns: u64, frames: u64) -> u64 {
        let expected = self.anchors.last().map(|_| self.at(self.fed));
        let mut fill = 0;
        if expected.is_none_or(|expected| expected.abs_diff(timestamp_ns) > SLACK_NS) {
            if let Some(expected) = expected {
                let gap = timestamp_ns.saturating_sub(expected);
                fill = (u128::from(gap) * u128::from(RATE) / 1_000_000_000) as u64;
                fill = fill.min(MAX_FILL);
            }
            self.fed += fill;
            self.anchors.push((self.fed, timestamp_ns));
            // Recognition is at most a minute behind; keep far more than that.
            if self.anchors.len() > 4096 {
                self.anchors.drain(..2048);
            }
        }
        self.fed += frames;
        fill
    }
    fn at(&self, position: u64) -> u64 {
        let index = self.anchors.partition_point(|a| a.0 <= position);
        let Some((from, ns)) = self.anchors.get(index.saturating_sub(1)).copied() else {
            return 0;
        };
        let offset = i128::from(position) - i128::from(from);
        (i128::from(ns) + offset * 1_000_000_000 / i128::from(RATE)).max(0) as u64
    }
    pub fn seconds(&self, seconds: f64) -> u64 {
        self.at((seconds.max(0.) * RATE as f64) as u64)
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Settle everything up to this system time; 0 when nothing is asked.
    flush_until: AtomicU64,
    last_audio_ns: AtomicU64,
    behind: AtomicBool,
    clock: Mutex<Clock>,
}
pub struct Recognizer {
    shared: Arc<Shared>,
    pub events: Receiver<Event>,
}
impl Recognizer {
    pub fn start(locale: &str) -> anyhow::Result<Self> {
        let locale = CString::new(locale)?;
        let (context, events) = listen();
        // A pointer is not Send; the thread below is this session's only user.
        let context = context as usize;
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("motive-captions".into())
            .spawn(move || {
                let handle =
                    unsafe { motive_speech_open(locale.as_ptr(), receive, context as *mut c_void) };
                pump(handle, &worker);
                unsafe { motive_speech_close(handle) };
            })
            .map_err(|_| anyhow::anyhow!("CAPTIONS_UNAVAILABLE"))?;
        Ok(Self { shared, events })
    }
    pub fn flush(&self, until_ns: u64) {
        self.shared
            .flush_until
            .store(until_ns.max(1), Ordering::Relaxed);
    }
    pub fn last_audio_ns(&self) -> u64 {
        self.shared.last_audio_ns.load(Ordering::Relaxed)
    }
    /// Recognition fell more than a minute behind real time.
    pub fn behind(&self) -> bool {
        self.shared.behind.load(Ordering::Relaxed)
    }
    pub fn dropped_blocks() -> u64 {
        unsafe { motive_caption_dropped() }
    }
    fn clock(&self) -> std::sync::MutexGuard<'_, Clock> {
        self.shared.clock.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn time_of(&self, seconds: f64) -> u64 {
        self.clock().seconds(seconds)
    }
    pub fn words(&self, heard: &Heard) -> Vec<Word> {
        let clock = self.clock();
        heard
            .words
            .iter()
            .map(|(text, start, end)| Word {
                start_ns: clock.seconds(*start),
                end_ns: clock.seconds(*end),
                text: text.clone(),
            })
            .collect()
    }
}
impl Drop for Recognizer {
    /// Never joins: closing the native session belongs to its thread.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn pump(handle: *mut c_void, shared: &Shared) {
    let mut block = vec![0f32; 1 << 16];
    let mut audio: Vec<f32> = Vec::with_capacity(RATE as usize);
    let mut next = || {
        let mut timestamp = 0;
        let frames =
            unsafe { motive_caption_read(block.as_mut_ptr(), block.len() as u32, &mut timestamp) };
        (frames > 0).then(|| (timestamp, block[..frames as usize].to_vec()))
    };
    // Left over from an earlier session.
    while next().is_some() {}
    while !shared.stop.load(Ordering::Relaxed) {
        audio.clear();
        while let Some((timestamp, samples)) = next() {
            let mut clock = shared.clock.lock().unwrap_or_else(|e| e.into_inner());
            let fill = clock.push(timestamp, samples.len() as u64);
            drop(clock);
            audio.resize(audio.len() + fill as usize, 0.);
            audio.extend_from_slice(&samples);
            let end = timestamp + samples.len() as u64 * 1_000_000_000 / RATE;
            shared.last_audio_ns.store(end, Ordering::Relaxed);
        }
        if !audio.is_empty()
            && !unsafe { motive_speech_feed(handle, audio.as_ptr(), audio.len() as isize) }
        {
            shared.behind.store(true, Ordering::Relaxed);
            return;
        }
        let until = shared.flush_until.load(Ordering::Relaxed);
        if until > 0
            && (shared.last_audio_ns.load(Ordering::Relaxed) >= until
                || now_ns() > until + 1_000_000_000)
        {
            shared.flush_until.store(0, Ordering::Relaxed);
            unsafe { motive_speech_flush(handle) };
        }
        std::thread::sleep(BEAT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const BLOCK: u64 = 480;
    const BLOCK_NS: u64 = 10_000_000;

    #[test]
    fn contiguous_audio_keeps_one_anchor() {
        let mut clock = Clock::default();
        for i in 0..500 {
            // Device timestamps jitter by less than the slack.
            let jitter = if i % 2 == 0 { 0 } else { 3_000_000 };
            assert_eq!(clock.push(5_000_000_000 + i * BLOCK_NS + jitter, BLOCK), 0);
        }
        assert_eq!(clock.anchors.len(), 1);
        assert_eq!(clock.seconds(2.5), 7_500_000_000);
    }
    #[test]
    fn a_gap_adds_bounded_silence_and_keeps_later_words_in_place() {
        let mut clock = Clock::default();
        clock.push(1_000_000_000, RATE);
        assert_eq!(clock.push(2_100_000_000, RATE), RATE / 10);
        assert_eq!(clock.push(60_000_000_000, RATE), MAX_FILL);
        // Last block starts at 1 + 0.1 + 1 + 0.5 seconds of session audio.
        assert_eq!(clock.seconds(2.6), 60_000_000_000);
        assert_eq!(clock.seconds(3.1), 60_500_000_000);
        assert_eq!(clock.seconds(0.5), 1_500_000_000);
    }
    #[test]
    fn a_slow_device_clock_is_followed_not_accumulated() {
        let mut clock = Clock::default();
        // 0.1 % slow for ten minutes: 600 ms of error without new anchors.
        let step = BLOCK_NS + BLOCK_NS / 1000;
        for i in 0..60_000 {
            clock.push(i * step, BLOCK);
        }
        let last = 59_999 * step;
        assert!(clock.at(clock.fed - BLOCK).abs_diff(last) <= SLACK_NS);
    }
    #[test]
    fn native_events_are_closed_and_typed() {
        let heard = r#"{"final":true,"start":0,"end":1.5,"words":[["Hola",0,0.4],[", ",0.5,0.5]]}"#;
        let Some(Event::Result(heard)) = Event::from_native(2, heard) else {
            panic!("result expected");
        };
        assert!(heard.is_final && heard.text() == "Hola, ");
        assert!(Event::from_native(2, "{}").is_none() && Event::from_native(9, "").is_none());
    }
}
