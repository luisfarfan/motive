//! Runs `motive clip-worker` for the studio and decides which files exist
//! afterwards. The source is only read; a clip appears under its final name
//! once it is complete, and never replaces another file.
use super::{
    framing::{Areas, Framing},
    worker::{self, Done, Event, Range, Request, Source, Task},
};
use crate::{
    recordings::{LibraryError, error, prepare_reveal_in},
    remux,
};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

type Result<T> = std::result::Result<T, LibraryError>;
const FREE_SPACE_MARGIN: u64 = 64 * 1024 * 1024;
const PARTIAL: &str = ".partial.mp4";

/// What the caller asked for, with its layers already located.
#[derive(Clone, Debug)]
pub struct Order {
    pub recording_id: String,
    pub framing: Framing,
    pub areas: Areas,
    pub range: Range,
}
#[derive(Default)]
pub struct Control {
    cancel: AtomicBool,
    progress: AtomicU32,
    source: Mutex<Option<Source>>,
    /// Present only while the process exists, so a kill never hits a reused id.
    pid: Mutex<Option<i32>>,
}
impl Control {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(pid) = *self.pid.lock().unwrap() {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}
pub struct Job {
    control: Arc<Control>,
    result: Receiver<Result<Done>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.control.cancel();
    }
}
impl Job {
    pub fn clip(directory: PathBuf, order: Order, output_id: String) -> Result<Self> {
        Self::spawn(move |control| convert(&directory, &order, &output_id, control, run))
    }
    pub fn still(directory: PathBuf, order: Order, picture: PathBuf) -> Result<Self> {
        Self::spawn(move |control| {
            let source = prepare_reveal_in(&directory, &order.recording_id)?;
            run(
                &request(Task::Still, source.path(), &picture, &order),
                control,
            )
        })
    }
    fn spawn(work: impl FnOnce(&Control) -> Result<Done> + Send + 'static) -> Result<Self> {
        let control = Arc::new(Control::default());
        let (send, result) = mpsc::channel();
        let worker = control.clone();
        std::thread::Builder::new()
            .name("motive-clip".into())
            .spawn(move || {
                let _ = send.send(work(&worker));
            })
            .map_err(|_| error("CLIP_UNAVAILABLE"))?;
        Ok(Self { control, result })
    }
    pub fn cancel(&self) {
        self.control.cancel();
    }
    pub fn progress(&self) -> u32 {
        self.control.progress.load(Ordering::Relaxed)
    }
    pub fn source(&self) -> Option<Source> {
        self.control.source.lock().unwrap().clone()
    }
    /// The result, once.
    pub fn poll(&self) -> Option<Result<Done>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(error("CLIP_UNAVAILABLE"))),
        }
    }
}
fn request(task: Task, input: &Path, output: &Path, order: &Order) -> Request {
    Request {
        task,
        input: input.to_owned(),
        output: output.to_owned(),
        framing: order.framing.clone(),
        areas: order.areas.clone(),
        range: order.range,
    }
}

/// A hidden name the library never lists.
fn partial_name(output_id: &str) -> String {
    format!(".{}{PARTIAL}", output_id.trim_end_matches(".mp4"))
}
/// One clip is written at a time, so any other partial one is from a crash.
fn remove_leftovers(directory: &Path) {
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix('.')?.strip_suffix(PARTIAL))
            .is_some_and(|stem| crate::recordings::is_clip(&format!("{stem}.mp4")));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}
fn convert(
    directory: &Path,
    order: &Order,
    output_id: &str,
    control: &Control,
    run: impl FnOnce(&Request, &Control) -> Result<Done>,
) -> Result<Done> {
    let source = prepare_reveal_in(directory, &order.recording_id)?;
    let output = directory.join(output_id);
    if output.symlink_metadata().is_ok() {
        return Err(error("CLIP_OUTPUT_EXISTS"));
    }
    let bytes = worker::bitrate(60) as u64 / 8000 * order.range.longest();
    if remux::free_space(directory)? < bytes * 3 / 2 + FREE_SPACE_MARGIN {
        return Err(error("CLIP_NO_SPACE"));
    }
    remove_leftovers(directory);
    let partial = directory.join(partial_name(output_id));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(|_| error("CLIP_WRITE_FAILED"))?;
    let result = run(
        &request(Task::Clip, source.path(), &partial, order),
        control,
    )
    .and_then(|done| {
        if control.cancelled() {
            Err(error("CLIP_CANCELLED"))
        } else if file.metadata().map_or(0, |m| m.len()) == 0 || file.sync_all().is_err() {
            Err(error("CLIP_WRITE_FAILED"))
        } else {
            remux::publish(&partial, &output).map_err(|failure| {
                error(match failure.code {
                    "REMUX_OUTPUT_EXISTS" => "CLIP_OUTPUT_EXISTS",
                    _ => "CLIP_WRITE_FAILED",
                })
            })?;
            Ok(done)
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

fn run(request: &Request, control: &Control) -> Result<Done> {
    let executable = std::env::current_exe().map_err(|_| error("CLIP_UNAVAILABLE"))?;
    // macOS's own launcher keeps every thread of the worker, FFmpeg's included,
    // below the threads that produce the program. It replaces itself, so the
    // process id stays the worker's.
    let mut child = Command::new("/usr/sbin/taskpolicy")
        .args(["-c", "utility"])
        .arg(executable)
        .arg("clip-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| error("CLIP_UNAVAILABLE"))?;
    *control.pid.lock().unwrap() = Some(child.id() as i32);
    if control.cancelled() {
        control.cancel(); // requested before there was a process to stop
    }
    let mut input = child.stdin.take().expect("piped stdin");
    let _ = serde_json::to_writer(&mut input, request).map(|()| input.flush());
    drop(input);
    let mut result = Err(error("CLIP_WORKER_FAILED"));
    let output = BufReader::new(child.stdout.take().expect("piped stdout"));
    for line in output.lines().map_while(std::io::Result::ok) {
        match serde_json::from_str(&line) {
            Ok(Event::Progress(percent)) => {
                control.progress.store(percent.min(99), Ordering::Relaxed)
            }
            Ok(Event::Source(source)) => *control.source.lock().unwrap() = Some(source),
            Ok(Event::Done(done)) => result = Ok(done),
            Ok(Event::Error(code)) => {
                let code = worker::CODES.iter().find(|known| **known == code);
                result = Err(error(code.copied().unwrap_or("CLIP_WORKER_FAILED")));
            }
            Err(_) => {}
        }
    }
    // The pipe closed, so the process is ending; it stays a zombie until wait.
    *control.pid.lock().unwrap() = None;
    let finished = child.wait().is_ok_and(|status| status.success());
    if control.cancelled() {
        Err(error("CLIP_CANCELLED"))
    } else if result.is_ok() && !finished {
        Err(error("CLIP_WORKER_FAILED"))
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    //! File policy only, with a stand-in for the worker. Real clips are decoded
    //! by scripts/verify_h23_clips.py; see docs/h23-vertical-clips.md.
    use super::*;

    const OUTPUT: &str = "motive-2-clip.mp4";
    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("motive-clip-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir(&base).unwrap();
            fs::write(base.join("motive-1.mkv"), b"source").unwrap();
            Self(base)
        }
        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
        fn convert(
            &self,
            id: &str,
            control: &Control,
            run: impl FnOnce(&Request, &Control) -> Result<Done>,
        ) -> Result<Done> {
            let order = Order {
                recording_id: id.into(),
                framing: Framing::CenterCrop,
                areas: Areas::new(),
                range: Range::default(),
            };
            convert(&self.0, &order, OUTPUT, control, run)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn done() -> Done {
        Done {
            start_ms: 0,
            end_ms: 1000,
            encoder: None,
            elapsed_ms: 1,
        }
    }
    fn write(request: &Request, _: &Control) -> Result<Done> {
        fs::write(&request.output, b"clip").unwrap();
        Ok(done())
    }

    #[test]
    fn a_clip_is_published_whole_and_the_source_is_kept() {
        let f = Fixture::new("ok");
        fs::write(f.0.join(".motive-9-clip.partial.mp4"), b"crash").unwrap();
        fs::write(f.0.join(".motive-9.partial.mp4"), b"a remux").unwrap();
        f.convert("motive-1.mkv", &Control::default(), write)
            .unwrap();
        // Only leftovers of clips are ours to remove.
        assert_eq!(f.names(), [".motive-9.partial.mp4", "motive-1.mkv", OUTPUT]);
        assert_eq!(fs::read(f.0.join("motive-1.mkv")).unwrap(), b"source");
    }
    #[test]
    fn failure_and_cancellation_leave_only_the_source() {
        let f = Fixture::new("fail");
        let control = Control::default();
        let half = |request: &Request, _: &Control| {
            fs::write(&request.output, b"half").unwrap();
            Err(error("CLIP_WORKER_FAILED"))
        };
        let result = f.convert("motive-1.mkv", &control, half);
        assert_eq!(result.unwrap_err().code, "CLIP_WORKER_FAILED");
        let empty = |_: &Request, _: &Control| Ok(done());
        let result = f.convert("motive-1.mkv", &control, empty);
        assert_eq!(result.unwrap_err().code, "CLIP_WRITE_FAILED");
        control.cancel();
        let result = f.convert("motive-1.mkv", &control, write);
        assert_eq!(result.unwrap_err().code, "CLIP_CANCELLED");
        assert_eq!(f.names(), ["motive-1.mkv"]);
    }
    #[test]
    fn a_file_that_appears_meanwhile_is_never_replaced() {
        let f = Fixture::new("exists");
        let race = |request: &Request, control: &Control| {
            fs::write(f.0.join(OUTPUT), b"other").unwrap();
            write(request, control)
        };
        for _ in 0..2 {
            let result = f.convert("motive-1.mkv", &Control::default(), race);
            assert_eq!(result.unwrap_err().code, "CLIP_OUTPUT_EXISTS");
        }
        assert_eq!(fs::read(f.0.join(OUTPUT)).unwrap(), b"other");
        assert_eq!(f.names(), ["motive-1.mkv", OUTPUT]);
    }
    #[test]
    fn only_generated_regular_files_are_read() {
        let f = Fixture::new("ids");
        std::os::unix::fs::symlink(f.0.join("motive-1.mkv"), f.0.join("motive-3.mkv")).unwrap();
        for (id, code) in [
            ("../motive-1.mkv", "INVALID_RECORDING_ID"),
            ("other.mkv", "INVALID_RECORDING_ID"),
            ("motive-3.mkv", "RECORDING_UNSAFE_ENTRY"),
            ("motive-4.mkv", "RECORDING_UNSAFE_ENTRY"),
        ] {
            let result = f.convert(id, &Control::default(), write);
            assert_eq!(result.unwrap_err().code, code, "{id}");
        }
    }
}
