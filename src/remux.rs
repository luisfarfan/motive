//! Copies a finished MKV recording into an MP4 beside it, without re-encoding,
//! using libobs's own media_remux job on a worker thread. The MKV is only read:
//! it is never replaced or deleted. The MP4 appears under its final name only
//! once it is complete.
use super::recordings::{LibraryError, error, prepare_reveal_in};
use serde::Serialize;
use std::{
    ffi::{CString, c_char, c_void},
    fs::{self, OpenOptions},
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

type Result<T> = std::result::Result<T, LibraryError>;
type ProgressCallback = unsafe extern "C" fn(*mut c_void, f32) -> bool;
unsafe extern "C" {
    fn media_remux_job_create(
        job: *mut *mut c_void,
        input: *const c_char,
        output: *const c_char,
    ) -> bool;
    fn media_remux_job_process(
        job: *mut c_void,
        callback: ProgressCallback,
        data: *mut c_void,
    ) -> bool;
    fn media_remux_job_destroy(job: *mut c_void);
}

/// Room for the MP4 index and whatever else is being written meanwhile.
const FREE_SPACE_MARGIN: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RemuxPhase {
    Running,
    Completed,
    Cancelled,
    Error,
}
#[derive(Clone, Debug, Serialize)]
pub struct RemuxStatus {
    pub id: String,
    pub output_id: String,
    pub phase: RemuxPhase,
    pub progress_percent: u32,
    pub error: Option<LibraryError>,
}

#[derive(Default)]
struct Control {
    cancel: AtomicBool,
    progress: AtomicU32,
}
struct Job {
    control: Arc<Control>,
    result: Receiver<Result<()>>,
}
#[derive(Default)]
pub struct Remux {
    job: Option<Job>,
    status: Option<RemuxStatus>,
}
impl Remux {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub fn status(&self) -> Option<RemuxStatus> {
        let mut status = self.status.clone();
        if let (Some(status), Some(job)) = (&mut status, &self.job) {
            status.progress_percent = job.control.progress.load(Ordering::Relaxed);
        }
        status
    }
    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.control.cancel.store(true, Ordering::Relaxed);
        }
    }
    pub fn start(&mut self, directory: &Path, id: &str) -> Result<()> {
        if self.busy() {
            return Err(error("REMUX_BUSY"));
        }
        let output_id = output_id(id)?;
        let control = Arc::new(Control::default());
        let (send, result) = mpsc::channel();
        let (directory, source, worker) = (directory.to_owned(), id.to_owned(), control.clone());
        std::thread::Builder::new()
            .name("motive-remux".into())
            .spawn(move || {
                // Never compete with an output for the disk or a core.
                unsafe {
                    libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0)
                };
                let _ = send.send(convert(&directory, &source, &worker, mux));
            })
            .map_err(|_| error("REMUX_UNAVAILABLE"))?;
        self.job = Some(Job { control, result });
        self.status = Some(RemuxStatus {
            id: id.into(),
            output_id,
            phase: RemuxPhase::Running,
            progress_percent: 0,
            error: None,
        });
        Ok(())
    }
    /// True once, when a job has just ended and the directory changed.
    pub fn poll(&mut self) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(error("REMUX_FAILED")),
        };
        let progress = job.control.progress.load(Ordering::Relaxed);
        self.job = None;
        if let Some(status) = &mut self.status {
            status.progress_percent = progress;
            match result {
                Ok(()) => {
                    status.phase = RemuxPhase::Completed;
                    status.progress_percent = 100;
                }
                Err(failure) => {
                    status.phase = if failure.code == "REMUX_CANCELLED" {
                        RemuxPhase::Cancelled
                    } else {
                        RemuxPhase::Error
                    };
                    status.error = Some(failure);
                }
            }
        }
        true
    }
}

fn output_id(id: &str) -> Result<String> {
    if !super::recordings::valid_id(id) {
        return Err(error("INVALID_RECORDING_ID"));
    }
    id.strip_suffix(".mkv")
        .map(|stem| format!("{stem}.mp4"))
        .ok_or(error("REMUX_REQUIRES_MKV"))
}

fn native_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| error("RECORDINGS_DIRECTORY_INVALID"))
}
pub(crate) fn free_space(directory: &Path) -> Result<u64> {
    let path = native_path(directory)?;
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
        return Err(error("RECORDINGS_DIRECTORY_UNAVAILABLE"));
    }
    Ok(stat.f_bavail.saturating_mul(u64::from(stat.f_bsize)))
}

fn convert(
    directory: &Path,
    id: &str,
    control: &Control,
    mux: impl FnOnce(&Path, &Path, &Control) -> bool,
) -> Result<()> {
    let output = directory.join(output_id(id)?);
    let source = prepare_reveal_in(directory, id)?;
    let size = fs::symlink_metadata(source.path())
        .map_err(|_| error("RECORDING_UNAVAILABLE"))?
        .len();
    if output.symlink_metadata().is_ok() {
        return Err(error("REMUX_OUTPUT_EXISTS"));
    }
    if free_space(directory)? < size.saturating_add(FREE_SPACE_MARGIN) {
        return Err(error("REMUX_NO_SPACE"));
    }
    // Hidden, so the library never lists it. One left by a crash is ours to drop.
    let partial = directory.join(format!(".{}.partial.mp4", id.trim_end_matches(".mkv")));
    if partial.symlink_metadata().is_ok_and(|m| m.is_file()) {
        let _ = fs::remove_file(&partial);
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(|_| error("REMUX_OUTPUT_UNAVAILABLE"))?;
    let muxed = mux(source.path(), &partial, control);
    let result = if control.cancel.load(Ordering::Relaxed) {
        Err(error("REMUX_CANCELLED"))
    } else if !muxed || file.metadata().map_or(0, |m| m.len()) == 0 || file.sync_all().is_err() {
        Err(error("REMUX_FAILED"))
    } else {
        publish(&partial, &output)
    };
    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Atomic and exclusive: an MP4 that appeared meanwhile is never overwritten.
pub(crate) fn publish(partial: &Path, output: &Path) -> Result<()> {
    let (from, to) = (native_path(partial)?, native_path(output)?);
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
        Err(error("REMUX_OUTPUT_EXISTS"))
    } else {
        Err(error("REMUX_FAILED"))
    }
}

unsafe extern "C" fn progress(data: *mut c_void, percent: f32) -> bool {
    let control = unsafe { &*data.cast::<Control>() };
    control
        .progress
        .store(percent.clamp(0., 99.) as u32, Ordering::Relaxed);
    !control.cancel.load(Ordering::Relaxed)
}
fn mux(source: &Path, partial: &Path, control: &Control) -> bool {
    let (Ok(input), Ok(output)) = (native_path(source), native_path(partial)) else {
        return false;
    };
    let mut job = std::ptr::null_mut();
    unsafe {
        if !media_remux_job_create(&mut job, input.as_ptr(), output.as_ptr()) {
            return false;
        }
        let done =
            media_remux_job_process(job, progress, std::ptr::from_ref(control).cast_mut().cast());
        media_remux_job_destroy(job);
        done
    }
}

#[cfg(test)]
mod tests {
    //! File policy only, with a stand-in for the muxer. Real remuxes of real
    //! recordings are decoded in docs/h23-formats.md.
    use super::*;
    use std::path::PathBuf;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("motive-remux-{}-{name}", std::process::id()));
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
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn copy(from: &Path, to: &Path, _: &Control) -> bool {
        fs::copy(from, to).is_ok()
    }

    #[test]
    fn success_publishes_one_mp4_and_keeps_the_mkv() {
        let f = Fixture::new("ok");
        fs::write(f.0.join(".motive-1.partial.mp4"), b"left by a crash").unwrap();
        convert(&f.0, "motive-1.mkv", &Control::default(), copy).unwrap();
        assert_eq!(f.names(), ["motive-1.mkv", "motive-1.mp4"]);
        assert_eq!(fs::read(f.0.join("motive-1.mp4")).unwrap(), b"source");
        assert_eq!(fs::read(f.0.join("motive-1.mkv")).unwrap(), b"source");
    }
    #[test]
    fn failure_and_cancellation_leave_only_the_original() {
        let f = Fixture::new("fail");
        let control = Control::default();
        let half = |_: &Path, to: &Path, _: &Control| {
            fs::write(to, b"half").unwrap();
            false
        };
        assert_eq!(
            convert(&f.0, "motive-1.mkv", &control, half)
                .unwrap_err()
                .code,
            "REMUX_FAILED"
        );
        control.cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            convert(&f.0, "motive-1.mkv", &control, copy)
                .unwrap_err()
                .code,
            "REMUX_CANCELLED"
        );
        assert_eq!(f.names(), ["motive-1.mkv"]);
    }
    #[test]
    fn an_existing_mp4_is_never_replaced_even_if_it_appears_while_converting() {
        let f = Fixture::new("exists");
        let target = f.0.join("motive-1.mp4");
        let race = |from: &Path, to: &Path, c: &Control| {
            fs::write(f.0.join("motive-1.mp4"), b"other").unwrap();
            copy(from, to, c)
        };
        for _ in 0..2 {
            assert_eq!(
                convert(&f.0, "motive-1.mkv", &Control::default(), race)
                    .unwrap_err()
                    .code,
                "REMUX_OUTPUT_EXISTS"
            );
        }
        assert_eq!(fs::read(target).unwrap(), b"other");
        assert_eq!(f.names(), ["motive-1.mkv", "motive-1.mp4"]);
    }
    #[test]
    fn only_generated_regular_mkv_files_are_read() {
        let f = Fixture::new("ids");
        std::os::unix::fs::symlink(f.0.join("motive-1.mkv"), f.0.join("motive-2.mkv")).unwrap();
        for (id, code) in [
            ("motive-1.mp4", "REMUX_REQUIRES_MKV"),
            ("motive-1.mov", "REMUX_REQUIRES_MKV"),
            ("../motive-1.mkv", "INVALID_RECORDING_ID"),
            ("other.mkv", "INVALID_RECORDING_ID"),
            ("motive-2.mkv", "RECORDING_UNSAFE_ENTRY"),
            ("motive-3.mkv", "RECORDING_UNSAFE_ENTRY"),
        ] {
            let result = convert(&f.0, id, &Control::default(), copy);
            assert_eq!(result.unwrap_err().code, code, "{id}");
        }
        assert_eq!(f.names(), ["motive-1.mkv", "motive-2.mkv"]);
    }
}
