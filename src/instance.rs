//! One Motive per data directory, whatever happened to the previous one.
//!
//! The lock belongs to the kernel, so it vanishes with the process that held it,
//! even after SIGKILL. The control socket is a file and does not. Only the lock's
//! owner may judge that file, and it removes it only when nobody answers there.
use crate::core::data_dir;
use anyhow::Context;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const LOCK: &str = "motive.lock";
/// How long a launch waits for a Motive that is closing or does not answer yet.
const PATIENCE: Duration = Duration::from_secs(5);
const PAUSE: Duration = Duration::from_millis(100);

/// Held for as long as this process may serve the control socket. The lock file
/// is never deleted: a second launch could otherwise lock a different inode.
#[derive(Debug)]
pub struct Claim {
    _lock: File,
}

/// Another process owns this data directory.
#[derive(Debug)]
pub struct AlreadyRunning {
    pub pid: Option<i32>,
    answers: bool,
}
impl std::fmt::Display for AlreadyRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Motive ya está abierto")?;
        if let Some(pid) = self.pid {
            write!(f, " (proceso {pid})")?;
        }
        f.write_str(if self.answers {
            ". Se usa la ventana existente."
        } else {
            ", pero todavía no responde: puede estar arrancando o cerrándose. Espera unos segundos y vuelve a abrirlo."
        })
    }
}
impl std::error::Error for AlreadyRunning {}

/// Takes the data directory for this process and clears a dead one's socket.
pub fn claim() -> anyhow::Result<Claim> {
    claim_in(&data_dir().join("run"), PATIENCE)
}

fn claim_in(directory: &Path, patience: Duration) -> anyhow::Result<Claim> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .with_context(|| format!("CONTROL_UNAVAILABLE: {}", directory.display()))?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    let socket = directory.join("motive.sock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory.join(LOCK))
        .context("CONTROL_UNAVAILABLE: no se pudo abrir motive.lock")?;
    let deadline = Instant::now() + patience;
    loop {
        if try_lock(&lock)? {
            clear_stale(&socket)?;
            return Ok(Claim { _lock: lock });
        }
        // A Motive that is on its way out is worth waiting for; one that works is not.
        let peer = UnixStream::connect(&socket).ok();
        let pid = peer.as_ref().and_then(peer_pid);
        let answers = peer.is_some_and(works);
        if answers {
            // An older Motive rejects this and simply stays where it is.
            let _ = UnixStream::connect(&socket)
                .and_then(|peer| ask(&peer, &json!({"show_window":true})));
        }
        if answers || Instant::now() >= deadline {
            return Err(AlreadyRunning { pid, answers }.into());
        }
        thread::sleep(PAUSE);
    }
}

fn try_lock(lock: &File) -> io::Result<bool> {
    loop {
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        match error.kind() {
            io::ErrorKind::WouldBlock => return Ok(false),
            io::ErrorKind::Interrupted => (),
            _ => return Err(error),
        }
    }
}

/// Call only with the lock held. A live listener here is a Motive older than the
/// lock, and keeps its socket.
fn clear_stale(socket: &Path) -> anyhow::Result<()> {
    // Darwin also refuses a connection when the backlog is full, so one refusal
    // is not yet proof that nobody listens.
    for attempt in 0..3 {
        match fs::symlink_metadata(socket) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).context("CONTROL_UNAVAILABLE"),
            Ok(metadata) => anyhow::ensure!(
                metadata.file_type().is_socket(),
                "CONTROL_UNAVAILABLE: {} no es un socket; retíralo a mano",
                socket.display()
            ),
        }
        match UnixStream::connect(socket) {
            Ok(peer) => {
                let pid = peer_pid(&peer);
                return Err(AlreadyRunning { pid, answers: true }.into());
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => (),
            Err(e) => {
                return Err(e).with_context(|| {
                    format!(
                        "CONTROL_UNAVAILABLE: no se pudo comprobar {}",
                        socket.display()
                    )
                });
            }
        }
        if attempt < 2 {
            thread::sleep(Duration::from_millis(50));
        }
    }
    fs::remove_file(socket)
        .context("CONTROL_UNAVAILABLE: no se pudo retirar el socket huérfano")?;
    eprintln!(
        "{}",
        json!({"ok":true,"event":"STALE_SOCKET_REMOVED","path":socket})
    );
    Ok(())
}

/// The process at the other end, according to the kernel.
fn peer_pid(peer: &UnixStream) -> Option<i32> {
    let mut pid: libc::pid_t = 0;
    let mut size = size_of::<libc::pid_t>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            peer.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut size,
        )
    };
    (result == 0 && pid > 0).then_some(pid)
}

fn ask(peer: &UnixStream, message: &Value) -> io::Result<Option<Value>> {
    peer.set_read_timeout(Some(Duration::from_secs(1)))?;
    peer.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut peer = peer;
    peer.write_all(format!("{message}\n").as_bytes())?;
    crate::control::read_response(&mut BufReader::new(peer))
}
/// True when the core answers and is not closing.
fn works(peer: UnixStream) -> bool {
    let status = json!({"command":{"op":"status"},"origin":"cli"});
    ask(&peer, &status).ok().flatten().is_some_and(|answer| {
        answer["ok"] == true && answer["state"]["output_lifecycle"]["shutdown_pending"] != true
    })
}

/// Files that only a write interrupted by a hard kill leaves behind. Call with
/// the claim held: every name carries the process or session that is now gone.
pub fn remove_leftovers(_claim: &Claim) {
    let data = data_dir();
    let removed: usize = [
        data.clone(),
        data.join("assets"),
        data.join("imports"),
        data.join("show-control"),
        crate::paths::diagnostic_dir(),
        crate::paths::recordings_dir(),
    ]
    .iter()
    .map(|directory| sweep(directory))
    .sum();
    if removed > 0 {
        eprintln!(
            "{}",
            json!({"ok":true,"event":"LEFTOVERS_REMOVED","files":removed})
        );
    }
}
fn sweep(directory: &Path) -> usize {
    let ours = |path: &PathBuf| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_leftover)
            && path.symlink_metadata().is_ok_and(|m| m.is_file())
    };
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(ours)
        .filter(|path| fs::remove_file(path).is_ok())
        .count()
}
/// Exactly the temporary names Motive generates; never a finished file. An
/// unfinished recording is not here: it is evidence and usually plays.
fn is_leftover(name: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let serial = |text: &str| {
        text.split_once('-')
            .is_some_and(|(pid, serial)| digits(pid) && digits(serial))
    };
    let between = |start, end| {
        name.strip_prefix(start)
            .and_then(|rest: &str| rest.strip_suffix(end))
    };
    [".connectors-", ".destinations-", ".shutdown-"]
        .iter()
        .any(|start| between(*start, ".tmp").is_some_and(serial))
        || [".import-", "picked-"]
            .iter()
            .any(|start| between(*start, "").is_some_and(serial))
        || between(".configuration-", ".tmp")
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        || between("clip-preview.", ".tmp").is_some_and(digits)
        || between(".motive-", ".partial.mp4")
            .is_some_and(|stem| digits(stem.strip_suffix("-clip").unwrap_or(stem)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::BufRead,
        os::unix::net::UnixListener,
        sync::atomic::{AtomicU32, Ordering},
    };

    /// Short: a Darwin socket path holds 103 bytes.
    struct Run(PathBuf);
    impl Run {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "mi-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn socket(&self) -> PathBuf {
            self.0.join("motive.sock")
        }
        fn claim(&self) -> anyhow::Result<Claim> {
            claim_in(&self.0, Duration::from_millis(300))
        }
        fn refused(&self) -> AlreadyRunning {
            self.claim().unwrap_err().downcast().unwrap()
        }
        /// Answers `count` connections like a studio whose shutdown is `closing`.
        fn studio(&self, count: usize, closing: bool) -> thread::JoinHandle<()> {
            let listener = UnixListener::bind(self.socket()).unwrap();
            thread::spawn(move || {
                for stream in listener.incoming().take(count) {
                    let stream = stream.unwrap();
                    let mut line = String::new();
                    BufReader::new(&stream).read_line(&mut line).unwrap();
                    let answer = json!({"ok":true,"state":{"output_lifecycle":{"shutdown_pending":closing}}});
                    writeln!(&stream, "{answer}").unwrap();
                }
            })
        }
    }
    impl Drop for Run {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_dead_socket_is_removed_and_the_lock_is_released_with_its_owner() {
        let run = Run::new();
        for _ in 0..3 {
            // Dropping a listener leaves its file, as a killed process does.
            drop(UnixListener::bind(run.socket()).unwrap());
            assert!(run.socket().exists());
            let claim = run.claim().unwrap();
            assert!(!run.socket().exists());
            drop(claim);
        }
    }
    #[test]
    fn a_live_socket_without_a_lock_is_never_removed() {
        let run = Run::new();
        let listener = UnixListener::bind(run.socket()).unwrap();
        let refusal = run.refused();
        assert_eq!(refusal.pid, Some(std::process::id() as i32));
        assert!(refusal.answers);
        assert!(run.socket().exists());
        drop(listener);
        run.claim().unwrap();
    }
    #[test]
    fn a_working_studio_refuses_at_once_and_a_closing_one_only_after_the_wait() {
        for (closing, answers) in [(false, true), (true, false)] {
            let run = Run::new();
            let _owner = run.claim().unwrap();
            // More connections than any wait here can make.
            run.studio(100, closing);
            let start = Instant::now();
            let refusal = run.refused();
            assert_eq!(refusal.answers, answers);
            assert_eq!(start.elapsed() >= Duration::from_millis(300), closing);
            assert!(refusal.to_string().contains("ya está abierto"));
            assert!(run.socket().exists());
        }
    }
    #[test]
    fn a_launch_waits_for_the_previous_owner_to_finish() {
        let run = Run::new();
        let owner = run.claim().unwrap();
        let leaving = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            drop(owner);
        });
        run.claim().unwrap();
        leaving.join().unwrap();
    }
    #[test]
    fn only_one_of_many_simultaneous_launches_wins() {
        let run = Run::new();
        drop(UnixListener::bind(run.socket()).unwrap());
        let gate = std::sync::Barrier::new(8);
        let winners = thread::scope(|scope| {
            let launches: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        gate.wait();
                        run.claim()
                    })
                })
                .collect();
            let results: Vec<_> = launches.into_iter().map(|t| t.join().unwrap()).collect();
            results.iter().filter(|r| r.is_ok()).count()
        });
        assert_eq!(winners, 1);
    }
    #[test]
    fn something_that_is_not_a_socket_is_left_alone() {
        let run = Run::new();
        fs::write(run.socket(), "notes").unwrap();
        assert!(
            run.claim()
                .unwrap_err()
                .to_string()
                .contains("no es un socket")
        );
        assert_eq!(fs::read(run.socket()).unwrap(), b"notes");
    }
    #[test]
    fn the_sweep_takes_only_interrupted_writes() {
        let run = Run::new();
        let gone = [
            ".connectors-12-3.tmp",
            ".destinations-12-3.tmp",
            ".shutdown-12-1766900000000000000.tmp",
            ".import-12-1",
            "picked-12-1",
            ".configuration-0123456789abcdef0123456789abcdef.tmp",
            "clip-preview.12.tmp",
            ".motive-17.partial.mp4",
            ".motive-17-clip.partial.mp4",
        ];
        let kept = [
            "motive-17.mkv",
            "motive-17-clip.mp4",
            "project.json",
            "project.json.tmp",
            "index.json",
            ".lock",
            "picked-logo-1",
            "picked-12-1.png",
            ".import-12",
            ".motive-x.partial.mp4",
            ".configuration-short.tmp",
        ];
        for name in gone.iter().chain(&kept) {
            fs::write(run.0.join(name), "x").unwrap();
        }
        std::os::unix::fs::symlink("project.json", run.0.join(".import-9-9")).unwrap();
        assert_eq!(sweep(&run.0), gone.len());
        assert!(gone.iter().all(|name| !run.0.join(name).exists()));
        assert!(kept.iter().all(|name| run.0.join(name).exists()));
        assert!(run.0.join(".import-9-9").symlink_metadata().is_ok());
        assert_eq!(sweep(&run.0.join("missing")), 0);
    }
}
