//! The studio's periodic device inventory, without a blocking query on the
//! owner thread.
//!
//! Listing windows, cameras and applications and reading the macOS privacy
//! permissions asks other processes (WindowServer, LaunchServices, TCC). The
//! answers take about 0.1 s together, and seconds when the machine is busy
//! and macOS has lowered the app's priority; an owner that waits for them
//! misses the control socket's answer window. So the owner only prepares the
//! half that belongs to it, one worker asks the rest, and the owner picks the
//! answer up on a later heartbeat. One query at a time: a slow answer delays
//! the next request instead of queueing behind it. Measurements are in
//! `docs/h24-device-poll.md`.
use super::Studio;
use serde_json::{Value, json};
use std::{
    sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Job<Q> {
    generation: u64,
    query: Q,
    owner: Duration,
}

struct Answer {
    generation: u64,
    devices: Value,
    owner: Duration,
    worker: Duration,
}

pub(super) struct Polled {
    pub devices: Value,
    /// False when the owner refreshed the list itself after asking for this one.
    pub current: bool,
    /// Time the owner spent preparing its half, and the worker asking the rest.
    pub owner: Duration,
    pub worker: Duration,
}

pub(super) struct DevicePoll<Q> {
    jobs: SyncSender<Job<Q>>,
    answers: Receiver<Answer>,
    generation: u64,
    in_flight: bool,
}

impl<Q: Send + 'static> DevicePoll<Q> {
    /// `finish` runs on the worker and must not need the owner thread.
    pub(super) fn start(finish: impl Fn(Q) -> Value + Send + 'static) -> Self {
        let (jobs, queued) = sync_channel::<Job<Q>>(1);
        let (answered, answers) = sync_channel(1);
        // The worker ends when the studio drops its sender. It is never
        // joined: an answer that is seconds late must not hold the owner. If
        // the thread cannot start, requests fail and the list is refreshed
        // only on demand.
        let _ = std::thread::Builder::new()
            .name("motive-devices".into())
            .spawn(move || {
                while let Ok(job) = queued.recv() {
                    let started = Instant::now();
                    let devices = finish(job.query);
                    let answer = Answer {
                        generation: job.generation,
                        devices,
                        owner: job.owner,
                        worker: started.elapsed(),
                    };
                    if answered.send(answer).is_err() {
                        break;
                    }
                }
            });
        Self {
            jobs,
            answers,
            generation: 0,
            in_flight: false,
        }
    }

    /// Asks for a new list unless one is still on its way. `begin` is the
    /// owner's half and is not called when nothing is requested.
    pub(super) fn request(&mut self, begin: impl FnOnce() -> Q) -> bool {
        if self.in_flight {
            return false;
        }
        let started = Instant::now();
        let query = begin();
        let job = Job {
            generation: self.generation,
            query,
            owner: started.elapsed(),
        };
        self.in_flight = self.jobs.try_send(job).is_ok();
        self.in_flight
    }

    /// The owner read the list itself: an answer requested before that
    /// moment is older and must not replace it.
    pub(super) fn supersede(&mut self) {
        self.generation += 1;
    }

    /// Never waits. Returns each answer once.
    pub(super) fn take(&mut self) -> Option<Polled> {
        match self.answers.try_recv() {
            Ok(answer) => {
                self.in_flight = false;
                Some(Polled {
                    devices: answer.devices,
                    current: answer.generation == self.generation,
                    owner: answer.owner,
                    worker: answer.worker,
                })
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = false;
                None
            }
        }
    }
}

impl Studio {
    /// The list of this moment, read on the owner for the action that asks
    /// for it. The periodic poll never goes through here.
    pub(super) fn refresh_devices(&mut self) {
        self.devices = self.production.engine.devices();
        self.device_poll.supersede();
    }

    /// Once per second from the heartbeat. Only the owner's half runs here.
    pub(super) fn request_devices(&mut self) {
        let engine = &self.production.engine;
        self.device_poll.request(|| engine.device_query());
    }

    /// Every heartbeat. An open picker keeps the list it was opened with.
    pub(super) fn receive_devices(&mut self) {
        let Some(polled) = self.device_poll.take() else {
            return;
        };
        let applied = polled.current && self.picker.is_none();
        // Measurements only (docs/h24-device-poll.md): counts and timings,
        // never names. Release builds ignore the variable.
        if cfg!(debug_assertions) && std::env::var_os("MOTIVE_DEVICE_POLL_TRACE").is_some() {
            let count = |kind: &str| polled.devices[kind].as_array().map_or(0, Vec::len);
            let test_window = polled.devices["windows"]
                .as_array()
                .is_some_and(|windows| windows.iter().any(|window| window["test"] == true));
            eprintln!(
                "MOTIVE_DEVICE_POLL {}",
                json!({
                    "unix":SystemTime::now().duration_since(UNIX_EPOCH).map_or(0., |d| d.as_secs_f64()),
                    "applied":applied,
                    "owner_us":polled.owner.as_micros() as u64,
                    "worker_ms":polled.worker.as_secs_f64() * 1000.,
                    "windows":count("windows"),"displays":count("displays"),
                    "applications":count("applications"),"cameras":count("cameras"),
                    "audio":count("audio"),"test_window":test_window,
                    "screen_permission":polled.devices["screen_permission"],
                    "camera_authorization":polled.devices["camera_authorization"],
                    "microphone_authorization":polled.devices["microphone_authorization"]
                })
            );
        }
        if applied {
            self.devices = polled.devices;
        }
    }
}

#[cfg(test)]
mod tests {
    // By name: `super::*` would also bring GPUI's `test` attribute.
    use super::{DevicePoll, Polled};
    use serde_json::{Value, json};
    use std::{
        sync::mpsc::{Sender, channel},
        time::{Duration, Instant},
    };

    /// A worker whose answers wait for the test to release them.
    fn gated() -> (DevicePoll<u32>, Sender<()>) {
        let (release, gate) = channel::<()>();
        let poll = DevicePoll::start(move |query: u32| {
            gate.recv().unwrap();
            json!({"query":query})
        });
        (poll, release)
    }

    fn answer(poll: &mut DevicePoll<u32>) -> Polled {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(polled) = poll.take() {
                return polled;
            }
            assert!(Instant::now() < deadline, "the worker never answered");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_owner_gets_the_worker_answer_without_waiting_for_it() {
        let (mut poll, release) = gated();
        assert!(poll.request(|| 7));
        // The query is still pending: the owner is told so at once.
        let started = Instant::now();
        assert!(poll.take().is_none());
        assert!(started.elapsed() < Duration::from_millis(100));
        release.send(()).unwrap();
        let polled = answer(&mut poll);
        assert_eq!(polled.devices, json!({"query":7}));
        assert!(polled.current);
        assert!(poll.take().is_none(), "an answer is delivered once");
    }

    #[test]
    fn one_query_at_a_time() {
        let (mut poll, release) = gated();
        assert!(poll.request(|| 1));
        // A late answer does not queue more work, nor run the owner's half.
        assert!(!poll.request(|| panic!("the owner's half ran with a query in flight")));
        release.send(()).unwrap();
        assert_eq!(answer(&mut poll).devices, json!({"query":1}));
        assert!(poll.request(|| 2));
        release.send(()).unwrap();
        assert_eq!(answer(&mut poll).devices, json!({"query":2}));
    }

    #[test]
    fn an_answer_older_than_an_owner_refresh_is_marked_stale() {
        let (mut poll, release) = gated();
        assert!(poll.request(|| 1));
        poll.supersede();
        release.send(()).unwrap();
        assert!(!answer(&mut poll).current);
        // The next periodic request is current again.
        assert!(poll.request(|| 2));
        release.send(()).unwrap();
        let polled = answer(&mut poll);
        assert!(polled.current);
        assert_eq!(polled.devices, json!({"query":2}));
    }

    #[test]
    fn a_lost_worker_leaves_the_owner_idle_not_blocked() {
        let mut poll =
            DevicePoll::start(|_: u32| -> Value { panic!("worker lost (expected in this test)") });
        assert!(poll.request(|| 1));
        let deadline = Instant::now() + Duration::from_secs(10);
        while poll.in_flight {
            assert!(poll.take().is_none());
            assert!(
                Instant::now() < deadline,
                "the lost worker was never noticed"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!poll.request(|| 2), "nothing is left to ask");
        assert!(poll.take().is_none());
    }
}
