//! Vertical clips: one conversion at a time, a short queue behind it, and one
//! preview picture. The library owns this, so closing the studio waits for it
//! exactly as it waits for a remux.
pub mod framing;
mod job;
pub mod worker;

use crate::recordings::{LibraryError, error};
use framing::{Areas, Framing};
use job::Job;
pub use job::Order;
use serde::Serialize;
use std::{
    collections::VecDeque,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use worker::{Done, Source};

/// Enough for a few good moments in a row, bounded for a stuck disk.
pub const QUEUE: usize = 8;
type Result<T> = std::result::Result<T, LibraryError>;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipPhase {
    Running,
    Completed,
    Cancelled,
    Error,
}
#[derive(Clone, Debug, Serialize)]
pub struct ClipStatus {
    /// Grows with every clip of this session.
    pub sequence: u64,
    pub recording_id: String,
    pub output_id: String,
    pub framing: Framing,
    pub phase: ClipPhase,
    pub progress_percent: u32,
    pub source: Option<Source>,
    pub result: Option<Done>,
    pub error: Option<LibraryError>,
}
#[derive(Clone, Debug, Serialize)]
pub struct StillStatus {
    pub sequence: u64,
    pub recording_id: String,
    pub framing: Framing,
    pub phase: ClipPhase,
    pub at_ms: Option<u64>,
    pub path: String,
    pub source: Option<Source>,
    pub error: Option<LibraryError>,
}

#[derive(Default)]
pub struct Clips {
    job: Option<Job>,
    status: Option<ClipStatus>,
    queue: VecDeque<Order>,
    still: Option<Job>,
    still_status: Option<StillStatus>,
    sequence: u64,
    stopping: bool,
}
impl Clips {
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.still.is_some() || !self.queue.is_empty()
    }
    pub fn status(&self) -> Option<ClipStatus> {
        let mut status = self.status.clone();
        if let (Some(status), Some(job)) = (&mut status, &self.job) {
            status.progress_percent = job.progress();
            status.source = job.source();
        }
        status
    }
    pub fn still(&self) -> Option<StillStatus> {
        let mut status = self.still_status.clone();
        if let (Some(status), Some(job)) = (&mut status, &self.still) {
            status.source = job.source();
        }
        status
    }
    /// Recordings waiting for their turn, next first.
    pub fn queued(&self) -> Vec<&str> {
        self.queue.iter().map(|o| o.recording_id.as_str()).collect()
    }
    /// Starts now, or as soon as the clips asked for before are ready.
    pub fn create(&mut self, directory: &Path, order: Order) -> Result<()> {
        self.admit(&order)?;
        self.queue.push_back(order);
        if self.job.is_none() {
            self.start_next(directory)?;
        }
        Ok(())
    }
    pub fn admit(&self, order: &Order) -> Result<()> {
        if !order.recording_id.is_empty() && !crate::recordings::valid_id(&order.recording_id) {
            return Err(error("INVALID_RECORDING_ID"));
        }
        order.range.validate()?;
        self.room()
    }
    pub fn room(&self) -> Result<()> {
        if self.stopping || self.queue.len() >= QUEUE {
            return Err(error("CLIP_QUEUE_FULL"));
        }
        Ok(())
    }
    fn start_next(&mut self, directory: &Path) -> Result<()> {
        let Some(order) = self.queue.pop_front() else {
            return Ok(());
        };
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| error("CLIP_UNAVAILABLE"))?
            .as_micros();
        let output_id = format!("motive-{stamp}-clip.mp4");
        self.sequence += 1;
        self.status = Some(ClipStatus {
            sequence: self.sequence,
            recording_id: order.recording_id.clone(),
            output_id: output_id.clone(),
            framing: order.framing.clone(),
            phase: ClipPhase::Running,
            progress_percent: 0,
            source: None,
            result: None,
            error: None,
        });
        match Job::clip(directory.to_owned(), order, output_id) {
            Ok(job) => self.job = Some(job),
            Err(failure) => {
                self.finish(Err(failure.clone()));
                return Err(failure);
            }
        }
        Ok(())
    }
    fn finish(&mut self, result: Result<Done>) {
        let Some(status) = &mut self.status else {
            return;
        };
        match result {
            Ok(done) => {
                status.phase = ClipPhase::Completed;
                status.progress_percent = 100;
                status.result = Some(done);
            }
            Err(failure) => {
                status.phase = ended(&failure);
                status.error = Some(failure);
            }
        }
    }
    /// Stops the clip being written. The ones waiting continue.
    pub fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
    pub fn shut_down(&mut self) {
        self.stopping = true;
        self.queue.clear();
        self.cancel();
        if let Some(still) = &self.still {
            still.cancel();
        }
    }
    /// Replaces the picture being made, if any: only the last one matters.
    pub fn preview(&mut self, directory: &Path, order: Order, picture: &Path) -> Result<()> {
        if self.stopping {
            return Err(error("CLIP_UNAVAILABLE"));
        }
        if !crate::recordings::valid_id(&order.recording_id) {
            return Err(error("INVALID_RECORDING_ID"));
        }
        self.still = None;
        self.sequence += 1;
        self.still_status = Some(StillStatus {
            sequence: self.sequence,
            recording_id: order.recording_id.clone(),
            framing: order.framing.clone(),
            phase: ClipPhase::Running,
            at_ms: None,
            path: picture.to_string_lossy().into_owned(),
            source: None,
            error: None,
        });
        self.still = Some(Job::still(directory.to_owned(), order, picture.to_owned())?);
        Ok(())
    }
    /// True once, when a clip has just ended and the directory changed.
    pub fn poll(&mut self, directory: &Path) -> bool {
        if let Some(still) = &self.still
            && let Some(result) = still.poll()
        {
            let source = still.source();
            self.still = None;
            if let Some(status) = &mut self.still_status {
                status.source = source;
                match result {
                    Ok(done) => {
                        status.phase = ClipPhase::Completed;
                        status.at_ms = Some(done.start_ms);
                    }
                    Err(failure) => {
                        status.phase = ended(&failure);
                        status.error = Some(failure);
                    }
                }
            }
        }
        let Some(job) = &self.job else {
            return false;
        };
        let Some(result) = job.poll() else {
            return false;
        };
        if let Some(status) = &mut self.status {
            status.progress_percent = job.progress();
            status.source = job.source();
        }
        self.job = None;
        self.finish(result);
        // A clip that cannot start is already recorded as failed.
        let _ = self.start_next(directory);
        true
    }
}
fn ended(failure: &LibraryError) -> ClipPhase {
    if failure.code == "CLIP_CANCELLED" {
        ClipPhase::Cancelled
    } else {
        ClipPhase::Error
    }
}
/// Areas are resolved now and stay with the order.
pub fn order(
    recording_id: String,
    framing: Framing,
    areas: Areas,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
) -> Order {
    Order {
        recording_id,
        framing,
        areas,
        range: worker::Range { start_ms, end_ms },
    }
}
