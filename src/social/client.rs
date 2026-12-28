//! One consumer connection to a running MOTIVE Connect daemon.
//!
//! The worker owns the socket and the token; the owner thread only receives
//! parsed events and metadata. It never registers itself, approves a route or
//! starts the daemon: those stay steps a person does in MOTIVE Connect.
use super::event::{self, SocialEvent};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{ErrorKind, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const PROTOCOL: u64 = 1;
const MAX_LINE: usize = 1024 * 1024;
const QUEUE: usize = 512;
/// How often a waiting worker looks at `stop` and at what the owner took.
const TICK: Duration = Duration::from_millis(200);
const REPLY: Duration = Duration::from_secs(5);
/// Connect sends a heartbeat every 15 s when it has nothing to deliver.
const SILENCE: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Off,
    /// No token file: a person has not registered MOTIVE as a consumer yet.
    Unregistered,
    /// Nothing listens on the socket. Normal when Connect is not running.
    Absent,
    Connecting,
    Connected,
    /// Connect answered and said no, or something is unsafe about the files.
    Refused,
}
impl Phase {
    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Unregistered => "unregistered",
            Self::Absent => "daemon_absent",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Refused => "refused",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Report {
    pub phase: Phase,
    /// A fixed code, never text sent by the other side.
    pub code: Option<&'static str>,
    pub server: Option<String>,
    pub connections: u64,
    pub received: u64,
    pub malformed: u64,
    pub lost_to_retention: u64,
    pub last_seq: u64,
}
impl Report {
    fn new(phase: Phase) -> Self {
        Self {
            phase,
            code: None,
            server: None,
            connections: 0,
            received: 0,
            malformed: 0,
            lost_to_retention: 0,
            last_seq: 0,
        }
    }
}
struct Shared {
    stop: AtomicBool,
    /// Highest sequence the owner has taken; only this is acknowledged.
    taken: AtomicU64,
    report: Mutex<Report>,
}
pub struct Client {
    shared: Arc<Shared>,
    events: mpsc::Receiver<SocialEvent>,
}
impl Client {
    pub fn start(socket: PathBuf, token: PathBuf) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            taken: AtomicU64::new(0),
            report: Mutex::new(Report::new(Phase::Connecting)),
        });
        let (tx, events) = mpsc::sync_channel(QUEUE);
        let worker = shared.clone();
        thread::spawn(move || run(&worker, &socket, &token, &tx));
        Self { shared, events }
    }
    pub fn report(&self) -> Report {
        self.shared.report.lock().unwrap().clone()
    }
    /// Takes at most `limit` events; taking one allows its acknowledgement.
    pub fn take(&self, limit: usize) -> Vec<SocialEvent> {
        let events: Vec<_> = self.events.try_iter().take(limit).collect();
        if let Some(last) = events.last() {
            self.shared.taken.store(last.seq, Ordering::Release);
        }
        events
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        // Not joined: the owner is the UI thread and the worker may be waiting
        // for its peer. It holds nothing that needs a clean end.
        self.shared.stop.store(true, Ordering::Release);
    }
}

struct Failure(Phase, &'static str);
fn absent(_: std::io::Error) -> Failure {
    Failure(Phase::Absent, "CONNECT_CLOSED")
}

/// The token file must be a private regular file of this user.
fn read_token(path: &Path) -> Result<String, Failure> {
    let unsafe_file = || Failure(Phase::Refused, "CONNECT_TOKEN_UNSAFE");
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(Failure(Phase::Unregistered, "CONNECT_TOKEN_MISSING"));
        }
        Err(_) => return Err(unsafe_file()),
    };
    let metadata = file.metadata().map_err(|_| unsafe_file())?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.len() > 512
    {
        return Err(unsafe_file());
    }
    let mut token = String::new();
    file.take(512)
        .read_to_string(&mut token)
        .map_err(|_| unsafe_file())?;
    let token = token.trim();
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(unsafe_file());
    }
    Ok(token.into())
}
/// The token is written only to a socket this user owns and nobody else can
/// open, answered by a process of the same user.
fn open(path: &Path) -> Result<UnixStream, Failure> {
    let metadata =
        std::fs::symlink_metadata(path).map_err(|_| Failure(Phase::Absent, "CONNECT_ABSENT"))?;
    let me = unsafe { libc::geteuid() };
    let unsafe_socket = Failure(Phase::Refused, "CONNECT_SOCKET_UNSAFE");
    if !metadata.file_type().is_socket() || metadata.uid() != me || metadata.mode() & 0o077 != 0 {
        return Err(unsafe_socket);
    }
    let stream = UnixStream::connect(path).map_err(|_| Failure(Phase::Absent, "CONNECT_ABSENT"))?;
    let (mut uid, mut gid) = (0, 0);
    use std::os::fd::AsRawFd;
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } != 0 || uid != me {
        return Err(unsafe_socket);
    }
    stream.set_read_timeout(Some(TICK)).map_err(absent)?;
    stream.set_write_timeout(Some(REPLY)).map_err(absent)?;
    Ok(stream)
}

/// Newline JSON with a bounded buffer that survives read timeouts.
struct Lines {
    stream: UnixStream,
    buffer: Vec<u8>,
    /// Events that arrived before the reply to `subscribe`.
    early: VecDeque<Value>,
}
impl Lines {
    fn send(&mut self, value: &Value) -> Result<(), Failure> {
        let mut line = value.to_string();
        line.push('\n');
        self.stream.write_all(line.as_bytes()).map_err(absent)
    }
    /// One line, or `None` after a quiet tick.
    fn next(&mut self) -> Result<Option<Value>, Failure> {
        loop {
            if let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                return serde_json::from_slice(&line)
                    .map(Some)
                    .map_err(|_| Failure(Phase::Refused, "CONNECT_PROTOCOL"));
            }
            if self.buffer.len() > MAX_LINE {
                return Err(Failure(Phase::Refused, "CONNECT_PROTOCOL"));
            }
            let mut chunk = [0; 16 * 1024];
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(Failure(Phase::Absent, "CONNECT_CLOSED")),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Ok(None);
                }
                Err(e) => return Err(absent(e)),
            }
        }
    }
    fn reply(&mut self, shared: &Shared) -> Result<Value, Failure> {
        let deadline = Instant::now() + REPLY;
        loop {
            if let Some(line) = self.next()? {
                if line["ok"].is_null() {
                    // Connect starts the stream before it answers.
                    self.early.push_back(line);
                    continue;
                }
                if line["ok"] == true {
                    return Ok(line["result"].clone());
                }
                // The peer's code is matched, never copied into our status.
                return Err(Failure(
                    Phase::Refused,
                    match line["error"]["code"].as_str() {
                        Some("UNAUTHORIZED") => "CONNECT_UNAUTHORIZED",
                        Some("FORBIDDEN") => "CONNECT_ROLE",
                        Some("UNSUPPORTED_PROTOCOL") => "CONNECT_VERSION",
                        _ => "CONNECT_REFUSED",
                    },
                ));
            }
            if shared.stop.load(Ordering::Acquire) || Instant::now() > deadline {
                return Err(Failure(Phase::Absent, "CONNECT_TIMEOUT"));
            }
        }
    }
}

fn session(
    shared: &Shared,
    socket: &Path,
    token: &Path,
    tx: &mpsc::SyncSender<SocialEvent>,
) -> Result<(), Failure> {
    let token = read_token(token)?;
    let mut lines = Lines {
        stream: open(socket)?,
        buffer: vec![],
        early: VecDeque::new(),
    };
    lines.send(&json!({"hello":{"token":token,
        "client":concat!("motive-studio/", env!("CARGO_PKG_VERSION")),"protocol":PROTOCOL}}))?;
    drop(token);
    let hello = lines.reply(shared)?;
    if hello["protocol"] != PROTOCOL {
        return Err(Failure(Phase::Refused, "CONNECT_VERSION"));
    }
    // An admin or agent token here would be far more power than MOTIVE needs.
    if hello["role"] != "consumer" {
        return Err(Failure(Phase::Refused, "CONNECT_ROLE"));
    }
    lines.send(&json!({"id":1,"op":"subscribe","params":{}}))?;
    let started = lines.reply(shared)?;
    let mut acked = started["after_seq"].as_u64().unwrap_or(0);
    // A journal that ends before what was already taken is a new journal.
    if started["latest_seq"].as_u64().unwrap_or(0) < shared.taken.load(Ordering::Acquire) {
        shared.taken.store(0, Ordering::Release);
    }
    // What was taken before a reconnection is already on screen: acknowledge
    // it now instead of showing it twice.
    let mut last = shared.taken.load(Ordering::Acquire).max(acked);
    {
        let mut report = shared.report.lock().unwrap();
        report.phase = Phase::Connected;
        report.code = None;
        report.connections += 1;
        report.lost_to_retention = started["lost_to_retention"].as_u64().unwrap_or(0);
        report.server = hello["server"]
            .as_str()
            .map(|name| event::clean(name, 48))
            .filter(|name| name.is_ascii());
    }
    let mut request = 1;
    let mut heard = Instant::now();
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        let taken = shared.taken.load(Ordering::Acquire);
        if taken > acked {
            request += 1;
            lines.send(&json!({"id":request,"op":"ack","params":{"seq":taken}}))?;
            acked = taken;
        }
        let next = match lines.early.pop_front() {
            Some(line) => Some(line),
            None => lines.next()?,
        };
        let Some(mut line) = next else {
            if heard.elapsed() > SILENCE {
                return Err(Failure(Phase::Absent, "CONNECT_TIMEOUT"));
            }
            continue;
        };
        heard = Instant::now();
        if !line["event"].is_null() {
            let seq = line["event"]["seq"]
                .as_u64()
                .ok_or(Failure(Phase::Refused, "CONNECT_PROTOCOL"))?;
            if seq <= last {
                continue; // At-least-once delivery: already taken.
            }
            last = seq;
            let parsed = event::parse(line["event"].take());
            let mut report = shared.report.lock().unwrap();
            report.last_seq = seq;
            report.received += 1;
            report.malformed += u64::from(parsed.is_err());
            drop(report);
            let Ok(mut event) = parsed else {
                continue; // Confirmed with the next good event.
            };
            // A full queue pauses reading; Connect's journal is the buffer.
            while let Err(error) = tx.try_send(event) {
                match error {
                    mpsc::TrySendError::Full(back) => event = back,
                    mpsc::TrySendError::Disconnected(_) => return Ok(()),
                }
                if shared.stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(20));
            }
        } else if !line["closed"].is_null() {
            return Err(match line["closed"]["error"]["code"].as_str() {
                Some("REVOKED") => Failure(Phase::Refused, "CONNECT_REVOKED"),
                _ => Failure(Phase::Absent, "CONNECT_CLOSED"),
            });
        }
        // Heartbeats and acknowledgement replies only prove the link is alive.
    }
}

fn run(shared: &Shared, socket: &Path, token: &Path, tx: &mpsc::SyncSender<SocialEvent>) {
    let mut wait = Duration::from_secs(1);
    while !shared.stop.load(Ordering::Acquire) {
        let connections = shared.report.lock().unwrap().connections;
        let result = session(shared, socket, token, tx);
        let mut report = shared.report.lock().unwrap();
        if report.connections > connections {
            wait = Duration::from_secs(1); // It worked: start over quickly.
        }
        let Err(Failure(phase, code)) = result else {
            report.phase = Phase::Off;
            return;
        };
        report.phase = phase;
        report.code = Some(code);
        drop(report);
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            thread::sleep(TICK.min(until.saturating_duration_since(Instant::now())));
        }
        // Looking for a file or a local socket is cheap, but a refusal needs a
        // person: do not insist.
        wait = (wait * 2).min(Duration::from_secs(if phase == Phase::Refused {
            30
        } else {
            5
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        os::unix::{fs::PermissionsExt, net::UnixListener},
    };

    /// Short: a Unix socket path is limited to 103 bytes.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let path = PathBuf::from(format!("/tmp/ms-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
        fn token(&self, mode: u32) -> PathBuf {
            let path = self.0.join("token");
            std::fs::write(&path, "consumer-test-token\n").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        }
        fn listen(&self) -> UnixListener {
            let path = self.0.join("s");
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            listener
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn until(client: &Client, phase: Phase, code: Option<&str>) -> Report {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let report = client.report();
            if report.phase == phase && report.code == code {
                return report;
            }
            assert!(Instant::now() < deadline, "{report:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }
    struct Peer(BufReader<UnixStream>);
    impl Peer {
        fn read(&mut self) -> Value {
            let mut line = String::new();
            self.0.read_line(&mut line).unwrap();
            serde_json::from_str(&line).unwrap()
        }
        fn write(&mut self, value: Value) {
            writeln!(self.0.get_mut(), "{value}").unwrap();
        }
        fn accept(listener: &UnixListener, role: &str) -> Self {
            let mut peer = Self(BufReader::new(listener.accept().unwrap().0));
            let hello = peer.read();
            assert_eq!(hello["hello"]["token"], "consumer-test-token");
            assert_eq!(hello["hello"]["protocol"], 1);
            peer.write(json!({"id":null,"ok":true,"result":{"protocol":1,"role":role,"server":"motive-connect/0.1.0"}}));
            peer
        }
        fn subscribed(listener: &UnixListener, after: u64) -> Self {
            let mut peer = Self::accept(listener, "consumer");
            assert_eq!(peer.read()["op"], "subscribe");
            if after == 0 {
                peer.chat(1); // The stream may start before the reply.
            }
            peer.write(json!({"id":1,"ok":true,"result":{"subscribed":"motive","after_seq":after,"latest_seq":9,"lost_to_retention":2}}));
            peer
        }
        fn chat(&mut self, seq: u64) {
            self.write(json!({"event":{"seq":seq,"event_id":format!("e{seq}"),"provider":"twitch",
                "viewer":{"display_name":"Ana"},"received_at_ms":1,"payload":{"kind":"chat.message","text":"hola"},
                "provenance":{"simulated":true}}}));
        }
    }

    #[test]
    fn events_are_acknowledged_after_the_owner_takes_them_and_survive_a_restart() {
        let dir = Dir::new("flow");
        let listener = dir.listen();
        let client = Client::start(dir.0.join("s"), dir.token(0o600));
        let mut peer = Peer::subscribed(&listener, 0);
        peer.chat(3);
        peer.write(json!({"event":{"seq":4,"event_id":"broken"}}));
        peer.chat(5);
        peer.chat(5);
        let deadline = Instant::now() + Duration::from_secs(5);
        while client.report().received < 4 {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let report = until(&client, Phase::Connected, None);
        assert_eq!((report.malformed, report.lost_to_retention), (1, 2));
        thread::sleep(Duration::from_millis(50));
        let taken: Vec<_> = client.take(10).iter().map(|e| e.seq).collect();
        assert_eq!(taken, [1, 3, 5]);
        let ack = peer.read();
        assert_eq!(
            (&ack["op"], &ack["params"]["seq"]),
            (&json!("ack"), &json!(5))
        );
        // The daemon stops and comes back without having stored that ack.
        drop(peer);
        until(&client, Phase::Absent, Some("CONNECT_CLOSED"));
        let mut peer = Peer::subscribed(&listener, 3);
        assert_eq!(peer.read()["params"]["seq"], 5);
        peer.chat(5);
        peer.chat(6);
        let deadline = Instant::now() + Duration::from_secs(5);
        let again = loop {
            let events = client.take(10);
            if !events.is_empty() {
                break events;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(again.iter().map(|e| e.seq).collect::<Vec<_>>(), [6]);
        assert_eq!(client.report().connections, 2);
    }
    #[test]
    fn missing_daemon_missing_token_and_unsafe_files_are_different_states() {
        let dir = Dir::new("files");
        let missing = Client::start(dir.0.join("s"), dir.0.join("none"));
        until(&missing, Phase::Unregistered, Some("CONNECT_TOKEN_MISSING"));
        let open_token = Client::start(dir.0.join("s"), dir.token(0o644));
        until(&open_token, Phase::Refused, Some("CONNECT_TOKEN_UNSAFE"));
        drop(open_token);
        let absent = Client::start(dir.0.join("s"), dir.token(0o600));
        until(&absent, Phase::Absent, Some("CONNECT_ABSENT"));
        drop(absent);
        let _listener = dir.listen();
        std::fs::set_permissions(dir.0.join("s"), std::fs::Permissions::from_mode(0o666)).unwrap();
        let shared_socket = Client::start(dir.0.join("s"), dir.token(0o600));
        until(
            &shared_socket,
            Phase::Refused,
            Some("CONNECT_SOCKET_UNSAFE"),
        );
    }
    #[test]
    fn refusals_wait_for_a_person_and_a_stronger_token_is_not_used() {
        let dir = Dir::new("refuse");
        let listener = dir.listen();
        let client = Client::start(dir.0.join("s"), dir.token(0o600));
        let mut peer = Peer::accept(&listener, "admin");
        until(&client, Phase::Refused, Some("CONNECT_ROLE"));
        let mut rest = String::new();
        assert_eq!(
            peer.0.read_line(&mut rest).unwrap(),
            0,
            "no request may follow"
        );
        let mut peer = Peer(BufReader::new(listener.accept().unwrap().0));
        peer.read();
        peer.write(
            json!({"id":null,"ok":false,"error":{"code":"UNAUTHORIZED","message":"\u{1b}[31mx"}}),
        );
        until(&client, Phase::Refused, Some("CONNECT_UNAUTHORIZED"));
        assert!(!format!("{:?}", client.report()).contains("consumer-test-token"));
    }
}
