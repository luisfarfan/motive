//! One production to several destinations at once, on the one Production owner.
//! libobs owns the media and shares encoders; this file owns the policy: what is
//! selected, who may start it, and one independent runtime per destination.
pub mod health;
pub mod plan;
pub mod protocol;

use super::{
    Command, Production, RecordingEncoder, admit_shutdown_mutation, command_error,
    destinations::group::{GroupMember, GroupStartRequest, GroupTarget},
    formats::Route,
    output::{
        LocalEndpoint, OutputFailure, OutputKind, OutputPhase, OutputRuntime, OutputTarget,
        OutputVideo, Transport,
    },
    show_control,
    studio_extras::write_private,
};
use crate::engine::multistream::{Approval, NativeMultistream, NativeSlot};
use health::{Meter, Sample};
pub use protocol::{DestinationRef, MultistreamCommand, Selection};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, time::Instant};

pub const MAX_DESTINATIONS: usize = 4;
pub const UPLOAD_KBPS: std::ops::RangeInclusive<u32> = 500..=1_000_000;
const FILE: &str = "multistream.json";

/// The only persisted part. A selection of destinations never survives a
/// restart, exactly like the single destination.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Settings {
    upload_kbps: Option<u32>,
}
impl Settings {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.upload_kbps.is_none_or(|v| UPLOAD_KBPS.contains(&v)),
            "INVALID_UPLOAD_CAPACITY: la subida debe estar entre 500 y 1000000 kb/s"
        );
        Ok(())
    }
}
struct Member {
    selection: Selection,
    slot: usize,
    runtime: OutputRuntime,
    /// What this attempt actually started with; the name survives an edit.
    started: Option<GroupMember>,
    encoders: (Option<u32>, Option<u32>),
    meter: Meter,
}
impl Member {
    fn new(selection: Selection, slot: usize) -> Self {
        Self {
            selection,
            slot,
            runtime: OutputRuntime::new(OutputTarget::Streaming),
            started: None,
            encoders: (None, None),
            meter: Meter::default(),
        }
    }
    fn key(&self) -> String {
        self.selection.destination.key()
    }
    /// Returns whether anything an observer sees as state changed.
    fn observe(&mut self, native: NativeSlot, now_ms: u64) -> bool {
        let sending = self.runtime.native_busy;
        self.meter.push(Sample {
            at_ms: now_ms,
            bytes: native.output.stats.output_bytes,
            frames: native.output.stats.output_frames,
            dropped: native.output.stats.output_dropped_frames,
            congestion: native.congestion,
        });
        self.encoders = (native.video_encoder, native.audio_encoder);
        let mut changed = self.runtime.observe(native.output);
        // A clean native code without anyone asking is still a lost destination.
        if sending
            && !self.runtime.native_busy
            && !self.runtime.cancel_requested
            && self.runtime.failure.is_none()
        {
            self.runtime.failure = Some(OutputFailure {
                code: "OUTPUT_ENDED".into(),
                native_code: None,
                recovery: "explicit",
            });
            self.runtime.recovery_required = true;
            self.runtime.phase = OutputPhase::Error;
            changed = true;
        }
        changed
    }
}
pub struct State {
    settings: Settings,
    settings_error: Option<&'static str>,
    members: Vec<Member>,
    clock: Instant,
}
impl State {
    pub(super) fn load(directory: &Path) -> Self {
        let (settings, settings_error) = match std::fs::read(directory.join(FILE)) {
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes)
                .ok()
                .filter(|s| s.validate().is_ok())
            {
                Some(settings) => (settings, None),
                None => (Settings::default(), Some("MULTISTREAM_SETTINGS_INVALID")),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                (Settings::default(), None)
            }
            Err(_) => (Settings::default(), Some("MULTISTREAM_SETTINGS_UNREADABLE")),
        };
        Self {
            settings,
            settings_error,
            members: Vec::new(),
            clock: Instant::now(),
        }
    }
    fn busy(&self) -> bool {
        self.members.iter().any(|m| m.runtime.native_busy)
    }
    fn position(&self, key: &str) -> anyhow::Result<usize> {
        self.members
            .iter()
            .position(|m| m.key() == key)
            .ok_or_else(|| anyhow::anyhow!("MULTISTREAM_DESTINATION_UNAVAILABLE"))
    }
    /// Keeps every retained destination with its history and hands each new one
    /// a slot no other destination owns. Returns the slots that must be cleared.
    fn select(&mut self, next: Vec<Selection>) -> anyhow::Result<Vec<usize>> {
        validate_selection(&next)?;
        for member in self.members.iter().filter(|m| m.runtime.native_busy) {
            anyhow::ensure!(
                next.contains(&member.selection),
                "OUTPUT_BUSY: detén {} antes de quitarlo o cambiarlo",
                member.key()
            );
        }
        let mut previous = std::mem::take(&mut self.members);
        let mut kept: Vec<Option<Member>> = next
            .iter()
            .map(|selection| {
                let index = previous.iter().position(|m| m.selection == *selection)?;
                Some(previous.swap_remove(index))
            })
            .collect();
        let used: BTreeSet<usize> = kept.iter().flatten().map(|m| m.slot).collect();
        let mut free = (0..MAX_DESTINATIONS).filter(|slot| !used.contains(slot));
        let mut cleared = Vec::new();
        for (entry, selection) in kept.iter_mut().zip(next) {
            if entry.is_none() {
                let slot = free.next().expect("at most four selected destinations");
                cleared.push(slot);
                *entry = Some(Member::new(selection, slot));
            }
        }
        self.members = kept.into_iter().flatten().collect();
        Ok(cleared)
    }
}
fn validate_selection(selection: &[Selection]) -> anyhow::Result<()> {
    anyhow::ensure!(
        selection.len() <= MAX_DESTINATIONS,
        "MULTISTREAM_LIMIT: como máximo {MAX_DESTINATIONS} destinos a la vez"
    );
    let mut keys = BTreeSet::new();
    let mut ports = BTreeSet::new();
    for item in selection {
        anyhow::ensure!(
            keys.insert(item.destination.key()),
            "DUPLICATE_DESTINATION: {}",
            item.destination.key()
        );
        if let DestinationRef::Local { transport, port } = &item.destination {
            // A loopback RTMPS receiver needs its own port-bound key and trust;
            // that test path stays in the single stream.
            anyhow::ensure!(
                *transport != Transport::Rtmps,
                "LOCAL_TRANSPORT_UNSUPPORTED: usa RTMP, SRT o WHIP para un receptor local"
            );
            LocalEndpoint {
                transport: *transport,
                port: *port,
            }
            .validate()?;
            anyhow::ensure!(
                ports.insert(*port),
                "DUPLICATE_DESTINATION: el puerto {port} ya está elegido"
            );
        }
    }
    Ok(())
}
pub fn capabilities() -> Value {
    json!({"max_destinations":MAX_DESTINATIONS,"local_transports":[Transport::Rtmp,Transport::Srt,Transport::Whip],
        "upload_kbps":{"min":UPLOAD_KBPS.start(),"max":UPLOAD_KBPS.end()},"plan":plan::capabilities(),
        "automatic_reconnect":false,"outside_start":"local_confirmation_required","exclusive_with":["streaming"]})
}
fn loopback_only(mut outside: impl Iterator<Item = bool>) -> anyhow::Result<()> {
    anyhow::ensure!(
        !outside.any(|outside| outside),
        "LOCAL_STREAM_APPROVAL_REQUIRED: confirma el inicio en la app"
    );
    Ok(())
}
/// Only the code: a plugin message may carry something private.
fn code_of(error: &anyhow::Error) -> String {
    command_error(anyhow::anyhow!("{error}"))["error"]["code"]
        .as_str()
        .unwrap_or("OPERATION_FAILED")
        .to_owned()
}

impl Production {
    pub fn multistream_busy(&self) -> bool {
        self.multistream.busy()
    }
    /// At least one destination that nobody has asked to stop.
    pub(super) fn multistream_running(&self) -> bool {
        self.multistream
            .members
            .iter()
            .any(|m| m.runtime.native_busy && !m.runtime.cancel_requested)
    }
    pub(super) fn multistream_active(&self) -> bool {
        self.multistream
            .members
            .iter()
            .any(|m| m.runtime.phase == OutputPhase::Active)
    }
    /// Recording, single stream or any simultaneous destination.
    pub(super) fn production_busy(&self) -> bool {
        self.outputs.busy() || self.multistream_busy()
    }
    pub fn multistream_selection(&self) -> Vec<Selection> {
        let members = self.multistream.members.iter();
        members.map(|m| m.selection.clone()).collect()
    }
    fn resolve(&self, selection: &Selection) -> anyhow::Result<GroupMember> {
        let profile = match &selection.profile_id {
            Some(id) => self.profiles.get(id)?.clone(),
            None => self.profile(OutputTarget::Streaming).clone(),
        };
        let target = match &selection.destination {
            DestinationRef::Approved { id } => {
                GroupTarget::Approved(self.approved_destination(id)?)
            }
            DestinationRef::Local { transport, port } => GroupTarget::Local(LocalEndpoint {
                transport: *transport,
                port: *port,
            }),
        };
        Ok(GroupMember {
            key: selection.destination.key(),
            target,
            profile,
        })
    }
    /// A running destination keeps the settings it started with.
    fn effective(&self, member: &Member) -> anyhow::Result<GroupMember> {
        match &member.started {
            Some(started) if member.runtime.native_busy => Ok(started.clone()),
            _ => self.resolve(&member.selection),
        }
    }
    fn check_member(&mut self, member: &GroupMember) -> anyhow::Result<()> {
        member.profile.validate_for_output()?;
        let info = self.engine.encoding_info();
        let route = Route::Streaming(member.transport());
        route.validate(member.profile.video_codec)?;
        route.available(member.profile.video_codec, &info)?;
        anyhow::ensure!(
            member.profile.encoder != RecordingEncoder::Videotoolbox
                || info["videotoolbox_id"].is_string(),
            "ENCODER_UNAVAILABLE"
        );
        if let GroupTarget::Approved(spec) = &member.target {
            self.check_group_destination(&spec.id)?;
        }
        Ok(())
    }
    /// Conditions of the production itself, equal for every destination.
    fn multistream_ready(&self) -> anyhow::Result<()> {
        admit_shutdown_mutation(
            &Command::Multistream(MultistreamCommand::StartMultistream),
            self.shutdown_pending,
            self.shutdown_requested,
        )?;
        anyhow::ensure!(!self.overlays.busy(), "ASSET_IMPORT_BUSY");
        self.scene_quiescent()?;
        anyhow::ensure!(
            !self.output_snapshot().streaming.native_busy,
            "OUTPUT_BUSY: detén la transmisión única antes de usar varios destinos"
        );
        self.source_ready()
    }
    /// The selected destinations that would start now, fully checked.
    fn multistream_pending(&mut self) -> anyhow::Result<Vec<GroupMember>> {
        self.poll_multistream();
        self.multistream_ready()?;
        let mut pending = Vec::new();
        for member in &self.multistream.members {
            if member.runtime.native_busy {
                continue;
            }
            member
                .runtime
                .can_start()
                .map_err(|e| anyhow::anyhow!("{e}: {}", member.key()))?;
            pending.push(self.resolve(&member.selection)?);
        }
        anyhow::ensure!(
            !pending.is_empty(),
            "MULTISTREAM_NOTHING_TO_START: elige al menos un destino que no esté transmitiendo"
        );
        for member in &pending {
            self.check_member(member)
                .map_err(|e| anyhow::anyhow!("{e}: {}", member.name()))?;
        }
        Ok(pending)
    }
    /// Builds the one sheet the owner reads. Only the app can call this.
    pub fn prepare_multistream_start_local(&mut self) -> anyhow::Result<GroupStartRequest> {
        self.poll_health();
        let pending = self.multistream_pending()?;
        self.prepare_group_start(pending)
    }
    /// Consumes the owner's answer. Only the app can call this.
    pub fn start_multistream_local(&mut self, request: GroupStartRequest) -> anyhow::Result<()> {
        self.poll_health();
        let pending = self.multistream_pending()?;
        let members = self.authorize_group_start(request, &pending)?;
        self.launch_multistream(members)
    }
    /// The only start a command can reach. It never launches anything that
    /// leaves this Mac, whatever changed since the command arrived.
    fn start_multistream_loopback(&mut self) -> anyhow::Result<()> {
        // Poll first: a destination that just finished stopping counts as one
        // that would start. Decided before any check, so an agent learns
        // nothing about Keychain from here.
        self.poll_multistream();
        loopback_only(
            self.multistream
                .members
                .iter()
                .filter(|m| !m.runtime.native_busy)
                .map(|m| matches!(m.selection.destination, DestinationRef::Approved { .. })),
        )?;
        let pending = self.multistream_pending()?;
        loopback_only(pending.iter().map(GroupMember::outside))?;
        self.launch_multistream(pending)
    }
    /// Destinations are independent from the first moment: one that cannot start
    /// is recorded as failed and the rest continue. An error means none started.
    fn launch_multistream(&mut self, members: Vec<GroupMember>) -> anyhow::Result<()> {
        let (mut started, mut first_error) = (0, None);
        for member in members {
            let index = self.multistream.position(&member.key)?;
            let slot = self.multistream.members[index].slot;
            let policy = Route::Streaming(member.transport()).policy(&member.profile)?;
            let approval = match &member.target {
                GroupTarget::Approved(spec) => Some((
                    spec.credential_ref.clone().expect("checked credential"),
                    spec.credential_binding()?,
                )),
                GroupTarget::Local(_) => None,
            };
            let url = match &member.target {
                GroupTarget::Approved(spec) => spec.server_url(),
                GroupTarget::Local(endpoint) => endpoint.url(),
            };
            let video = OutputVideo {
                width: self.engine.width,
                height: self.engine.height,
                fps: self.engine.fps,
            };
            let entry = &mut self.multistream.members[index];
            entry
                .runtime
                .begin(OutputKind::Streaming, member.profile.clone(), video, None);
            entry.started = Some(member);
            entry.meter.clear();
            let result = self.engine.start_multistream(
                slot,
                &url,
                &policy,
                approval.as_ref().map(|(credential, binding)| Approval {
                    credential,
                    binding,
                }),
            );
            match result {
                Ok(()) => started += 1,
                Err(error) => {
                    // Before observing: an idle slot must not look like an end.
                    self.multistream.members[index].runtime.fail_start(&error);
                    first_error.get_or_insert(error);
                }
            }
        }
        self.bump_external_revision();
        self.poll_multistream();
        match first_error {
            Some(error) if started == 0 => Err(error),
            _ => Ok(()),
        }
    }
    fn stop_multistream_member(&mut self, index: usize) {
        let member = &mut self.multistream.members[index];
        member.runtime.request_cancel();
        // A connection in progress is never forced; the poll stops it after.
        if member.runtime.cancel_requested && member.runtime.native_state != 3 {
            let slot = member.slot;
            self.engine.stop_multistream(slot);
        }
    }
    pub(super) fn cancel_multistream(&mut self) {
        self.poll_multistream();
        for index in 0..self.multistream.members.len() {
            self.stop_multistream_member(index);
        }
    }
    pub(super) fn poll_multistream(&mut self) {
        if self.multistream.members.is_empty() {
            return;
        }
        let native = self.engine.multistream_observation();
        let now = self.multistream.clock.elapsed().as_millis() as u64;
        let mut changed = false;
        for member in &mut self.multistream.members {
            // Until the first attempt there is nothing native to observe.
            let Some(slot) = native
                .slots
                .get(member.slot)
                .filter(|_| member.started.is_some())
            else {
                continue;
            };
            let failed = member.runtime.recovery_required;
            changed |= member.observe(slot.clone(), now);
            if member.runtime.recovery_required && !failed {
                self.last_action = format!(
                    "MULTISTREAM_DESTINATION_FAILED: {}; los demás continúan",
                    member.key()
                );
            }
            if member.runtime.cancel_requested && matches!(member.runtime.native_state, 1 | 4) {
                self.engine.stop_multistream(member.slot);
            }
        }
        if changed {
            self.bump_external_revision();
        }
    }
    fn multistream_plan(&self) -> plan::Plan {
        let members: Vec<_> = self
            .multistream
            .members
            .iter()
            .filter_map(|m| self.effective(m).ok())
            .collect();
        plan::plan(
            &members,
            &self.engine.encoding_info(),
            self.multistream.settings.upload_kbps,
        )
    }
    pub fn multistream_status(&self) -> Value {
        let state = &self.multistream;
        let native = if state.members.is_empty() {
            NativeMultistream::default()
        } else {
            self.engine.multistream_observation()
        };
        let sharing = |encoder: Option<u32>, pick: fn(&Member) -> Option<u32>| {
            encoder.map(|id| {
                let users = state
                    .members
                    .iter()
                    .filter(|m| m.runtime.native_busy && pick(m) == Some(id));
                json!({"id":id,"destinations":users.map(Member::key).collect::<Vec<_>>()})
            })
        };
        let destinations: Vec<Value> = state
            .members
            .iter()
            .map(|member| {
                let runtime = &member.runtime;
                let current = self.effective(member);
                let shown = current.as_ref().ok().or(member.started.as_ref());
                json!({"key":member.key(),"destination":member.selection.destination,
                    "name":shown.map(GroupMember::name),"transport":shown.map(GroupMember::transport),
                    "outside":matches!(member.selection.destination, DestinationRef::Approved { .. }),
                    "profile_id":member.selection.profile_id,"profile":shown.map(|m| &m.profile),
                    "selection_error":current.as_ref().err().map(code_of),
                    "attempt_id":runtime.attempt_id,"phase":runtime.phase,"native_busy":runtime.native_busy,
                    "cancel_requested":runtime.cancel_requested && runtime.native_busy,
                    "cancel_deferred":runtime.cancel_deferred,"recovery_required":runtime.recovery_required,
                    "failure":runtime.failure,"stats":runtime.stats,"encoding":runtime.encoding,
                    "active_duration_ms":runtime.active_duration_ms,"diagnostics":runtime.diagnostics,
                    "video_encoder":sharing(member.encoders.0, |m| m.encoders.0),
                    "audio_encoder":sharing(member.encoders.1, |m| m.encoders.1),
                    "health":member.meter.read(runtime.phase == OutputPhase::Active)})
            })
            .collect();
        json!({"version":1,"max_destinations":MAX_DESTINATIONS,"destinations":destinations,
            "native_busy":self.multistream_busy() || native.state != 0,
            "video_encoders_running":native.video_encoders,"audio_encoders_running":native.audio_encoders,
            "plan":self.multistream_plan(),"upload_kbps":state.settings.upload_kbps,
            "settings_error":state.settings_error,"automatic_reconnect":false,"delivery_verified":false})
    }
    fn preflight_multistream(&mut self) -> Value {
        self.poll_multistream();
        let general = self.multistream_ready();
        let selections: Vec<_> = self
            .multistream
            .members
            .iter()
            .map(|m| {
                (
                    m.selection.clone(),
                    m.runtime.native_busy,
                    m.runtime.can_start(),
                )
            })
            .collect();
        let mut ready = general.is_ok();
        let (mut waiting, mut outside) = (0, false);
        let destinations: Vec<Value> = selections
            .into_iter()
            .map(|(selection, running, can_start)| {
                let key = selection.destination.key();
                if running {
                    return json!({"key":key,"running":true,"ready":true,"error":null});
                }
                waiting += 1;
                outside |= matches!(selection.destination, DestinationRef::Approved { .. });
                let result = can_start
                    .and_then(|()| self.resolve(&selection))
                    .and_then(|member| self.check_member(&member));
                ready &= result.is_ok();
                json!({"key":key,"running":false,"ready":result.is_ok(),
                    "error":result.err().map(|e| code_of(&e))})
            })
            .collect();
        json!({"ok":true,"pid":std::process::id(),"revision":self.revision,
            "ready":ready && waiting > 0,"error":general.err().map(|e| code_of(&e)),
            "destinations":destinations,"confirmation_required":outside,"network_tested":false,
            "plan":self.multistream_plan()})
    }
    pub(super) fn apply_multistream(&mut self, command: MultistreamCommand, origin: &str) -> Value {
        match command {
            MultistreamCommand::Multistream => {
                return json!({"ok":true,"pid":std::process::id(),"revision":self.revision,
                    "multistream":self.multistream_status()});
            }
            MultistreamCommand::PreflightMultistream => return self.preflight_multistream(),
            _ => debug_assert!(!command.query()),
        }
        let label = serde_json::to_value(&command).expect("typed command")["op"]
            .as_str()
            .expect("tagged command")
            .to_owned();
        let result = (|| -> anyhow::Result<()> {
            if !command.stops() {
                admit_shutdown_mutation(
                    &Command::Multistream(command.clone()),
                    self.shutdown_pending,
                    self.shutdown_requested,
                )?;
            }
            match command {
                MultistreamCommand::Multistream | MultistreamCommand::PreflightMultistream => {
                    unreachable!()
                }
                MultistreamCommand::SelectMultistream { destinations } => {
                    self.poll_multistream();
                    // Everything must resolve now; later edits show per destination.
                    for selection in &destinations {
                        self.resolve(selection)
                            .map_err(|e| anyhow::anyhow!("{e}: {}", selection.destination.key()))?;
                    }
                    for slot in self.multistream.select(destinations)? {
                        self.engine.reset_multistream(slot)?;
                    }
                    Ok(())
                }
                MultistreamCommand::ConfigureMultistreamUpload { upload_kbps } => {
                    let settings = Settings { upload_kbps };
                    settings.validate()?;
                    write_private(
                        &super::data_dir().join(FILE),
                        &serde_json::to_vec_pretty(&settings)?,
                    )?;
                    self.multistream.settings = settings;
                    self.multistream.settings_error = None;
                    Ok(())
                }
                MultistreamCommand::StartMultistream => self.start_multistream_loopback(),
                MultistreamCommand::StopMultistreamDestination { destination } => {
                    self.poll_multistream();
                    let index = self.multistream.position(&destination)?;
                    self.stop_multistream_member(index);
                    Ok(())
                }
                MultistreamCommand::StopMultistream => {
                    self.cancel_multistream();
                    Ok(())
                }
                MultistreamCommand::RecoverMultistreamDestination { destination } => {
                    self.poll_multistream();
                    let index = self.multistream.position(&destination)?;
                    let slot = self.multistream.members[index].slot;
                    anyhow::ensure!(
                        !self.multistream.members[index].runtime.native_busy,
                        "OUTPUT_BUSY"
                    );
                    self.engine.reset_multistream(slot)?;
                    let member = &mut self.multistream.members[index];
                    member.started = None;
                    member.meter.clear();
                    member.runtime.recover()
                }
            }
        })();
        self.poll_health();
        match result {
            Ok(()) => {
                self.bump_revision(show_control::ledger::Cause::Command);
                self.last_action = format!("{origin} · {label} · revisión {}", self.revision);
                json!({"ok":true,"state":self.status()})
            }
            Err(e) => {
                let mut response = command_error(e);
                response["revision"] = json!(self.revision);
                response["multistream"] = self.multistream_status();
                response
            }
        }
    }
}

#[cfg(test)]
mod tests;
