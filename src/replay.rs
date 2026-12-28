//! Replay buffer: a third independent output that keeps encoded packets in
//! memory and writes a file only when asked. Policy only; libobs owns media.
use super::output::{
    self, NativeOutput, OutputEncoding, OutputFailure, OutputPhase, OutputProfile, OutputStats,
    OutputTarget, OutputVideo, native_failure,
};
use crate::core::{Production, RecordingEncoder, data_dir};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub const SECONDS: std::ops::RangeInclusive<u32> = 5..=300;
pub const MEGABYTES: std::ops::RangeInclusive<u32> = 16..=1024;
const AUDIO_KBPS: u64 = 160;
const FILE: &str = "replay-buffer.json";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReplayConfig {
    pub duration_seconds: u32,
    pub memory_limit_mb: u32,
}
impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            duration_seconds: 30,
            memory_limit_mb: 256,
        }
    }
}
impl ReplayConfig {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            SECONDS.contains(&self.duration_seconds),
            "INVALID_REPLAY_CONFIGURATION: la duración debe estar entre 5 y 300 segundos"
        );
        anyhow::ensure!(
            MEGABYTES.contains(&self.memory_limit_mb),
            "INVALID_REPLAY_CONFIGURATION: el límite de memoria debe estar entre 16 y 1024 MiB"
        );
        Ok(())
    }
    /// Nominal encoded size of the full duration, rounded up.
    pub fn estimated_mb(&self, bitrate_kbps: u32) -> u64 {
        let bytes = (u64::from(bitrate_kbps) + AUDIO_KBPS) * 125 * u64::from(self.duration_seconds);
        bytes.div_ceil(1_048_576)
    }
    /// What fits: the memory limit wins over the requested duration.
    pub fn expected_seconds(&self, bitrate_kbps: u32) -> u64 {
        let fits = u64::from(self.memory_limit_mb) * 1_048_576
            / ((u64::from(bitrate_kbps) + AUDIO_KBPS) * 125);
        fits.min(u64::from(self.duration_seconds))
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SavePhase {
    #[default]
    Idle,
    Saving,
    Completed,
    Failed,
}
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ReplaySave {
    pub id: u64,
    pub phase: SavePhase,
    pub path: Option<String>,
    pub bytes: Option<u64>,
    pub failure: Option<String>,
    /// A written file is not a decode receipt.
    pub media_verified: bool,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReplay {
    pub output: NativeOutput,
    pub save_phase: SavePhase,
    pub save_failure: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ReplayBuffer {
    config: ReplayConfig,
    config_error: Option<&'static str>,
    attempt_id: Option<u64>,
    phase: OutputPhase,
    native_busy: bool,
    stop_requested: bool,
    failure: Option<OutputFailure>,
    profile: Option<OutputProfile>,
    video: Option<OutputVideo>,
    encoding: OutputEncoding,
    stats: OutputStats,
    active_duration_ms: u64,
    active_config: Option<ReplayConfig>,
    save: ReplaySave,
}
impl ReplayBuffer {
    pub fn load(directory: &Path) -> Self {
        let mut buffer = Self::default();
        match fs::read(directory.join(FILE)) {
            Ok(bytes) => match serde_json::from_slice::<ReplayConfig>(&bytes)
                .ok()
                .filter(|config| config.validate().is_ok())
            {
                Some(config) => buffer.config = config,
                None => buffer.config_error = Some("REPLAY_CONFIGURATION_INVALID"),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => buffer.config_error = Some("REPLAY_CONFIGURATION_UNREADABLE"),
        }
        buffer
    }
    pub fn config(&self) -> ReplayConfig {
        self.config
    }
    pub fn busy(&self) -> bool {
        self.native_busy
    }
    pub fn last_save(&self) -> &ReplaySave {
        &self.save
    }
    fn recovery_required(&self) -> bool {
        self.failure.is_some()
    }
    /// Returns whether anything an observer sees as state changed.
    fn observe(&mut self, native: NativeReplay) -> bool {
        let before = (
            self.phase,
            self.native_busy,
            self.failure.clone(),
            self.save.clone(),
        );
        self.native_busy = native.output.state != 0;
        self.active_duration_ms = native.output.active_duration_ms;
        self.stats = native.output.stats;
        self.encoding = native.output.encoding;
        self.encoding.preference = self.profile.as_ref().map(|p| p.encoder);
        if let Some(failure) = native_failure(native.output.code) {
            self.failure = Some(failure);
        }
        self.phase = match (self.native_busy, self.recovery_required()) {
            (false, true) => OutputPhase::Error,
            (false, false) => OutputPhase::Idle,
            (true, true) => OutputPhase::Stopping,
            (true, false) if self.stop_requested => OutputPhase::Stopping,
            (true, false) => match native.output.state {
                1 => OutputPhase::Active,
                2 => OutputPhase::Stopping,
                _ => OutputPhase::Starting,
            },
        };
        if self.save.phase == SavePhase::Saving && native.save_phase != SavePhase::Saving {
            self.finish_save(native.save_phase, native.save_failure);
        }
        before
            != (
                self.phase,
                self.native_busy,
                self.failure.clone(),
                self.save.clone(),
            )
    }
    fn finish_save(&mut self, phase: SavePhase, failure: Option<String>) {
        let path = self.save.path.clone().unwrap_or_default();
        let bytes = fs::metadata(&path).map(|metadata| metadata.len()).ok();
        let failure = match (phase, bytes) {
            (SavePhase::Completed, Some(1..)) => None,
            (SavePhase::Completed, _) => Some("REPLAY_SAVE_EMPTY".into()),
            _ => Some(failure.unwrap_or_else(|| "REPLAY_SAVE_FAILED".into())),
        };
        // Only the empty reservation is disposable; a partial file is evidence.
        if failure.is_some() && bytes == Some(0) {
            let _ = fs::remove_file(&path);
        }
        self.save.bytes = bytes;
        self.save.phase = if failure.is_some() {
            SavePhase::Failed
        } else {
            SavePhase::Completed
        };
        self.save.failure = failure;
    }
}

impl Production {
    pub fn replay(&self) -> &ReplayBuffer {
        &self.extras.replay
    }
    fn replay_profile(&self) -> &OutputProfile {
        self.profile(OutputTarget::Recording)
    }
    pub(super) fn replay_status(&self) -> Value {
        let mut replay = self.extras.replay.clone();
        replay.observe(self.engine.replay_observation());
        let bitrate = replay
            .profile
            .as_ref()
            .filter(|_| replay.native_busy)
            .unwrap_or(self.replay_profile())
            .bitrate_kbps;
        let config = replay
            .active_config
            .filter(|_| replay.native_busy)
            .unwrap_or(replay.config);
        json!({"target":"replay_buffer","attempt_id":replay.attempt_id,"phase":replay.phase,
            "native_busy":replay.native_busy,"stop_requested":replay.stop_requested && replay.native_busy,
            "recovery_required":replay.recovery_required(),"failure":replay.failure,"profile":replay.profile,
            "video":replay.video,"encoding":replay.encoding,"stats":replay.stats,
            "active_duration_ms":replay.active_duration_ms,"configuration":replay.config,
            "configuration_error":replay.config_error,
            "limits":{"duration_seconds":{"min":SECONDS.start(),"max":SECONDS.end()},
                "memory_limit_mb":{"min":MEGABYTES.start(),"max":MEGABYTES.end()}},
            "estimated_memory_mb":config.estimated_mb(bitrate),"expected_seconds":config.expected_seconds(bitrate),
            "container":"mkv","last_save":replay.save})
    }
    /// The per-target registry plus this slot, for every status consumer.
    pub(in crate::core) fn outputs_status(&self, outputs: &output::OutputRegistry) -> Value {
        let mut value = json!(outputs);
        value["replay_buffer"] = self.replay_status();
        value["multistream"] = self.multistream_status();
        value
    }
    pub(super) fn configure_replay(&mut self, config: ReplayConfig) -> anyhow::Result<()> {
        config.validate()?;
        anyhow::ensure!(
            self.engine.replay_observation().output.state == 0,
            "OUTPUT_BUSY"
        );
        super::write_private(&data_dir().join(FILE), &serde_json::to_vec_pretty(&config)?)?;
        self.extras.replay.config = config;
        self.extras.replay.config_error = None;
        Ok(())
    }
    pub(super) fn start_replay(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.overlays.busy(), "ASSET_IMPORT_BUSY");
        self.scene_quiescent()?;
        let native = self.engine.replay_observation();
        self.extras.replay.observe(native);
        anyhow::ensure!(!self.extras.replay.native_busy, "OUTPUT_BUSY");
        anyhow::ensure!(!self.extras.replay.recovery_required(), "RECOVERY_REQUIRED");
        let streaming = &self.output_snapshot().streaming;
        anyhow::ensure!(
            !(streaming.native_busy && streaming.kind == Some(output::OutputKind::LocalStream)),
            "OUTPUT_BUSY"
        );
        self.source_ready()?;
        let profile = self.replay_profile().clone();
        profile.validate_for_output()?;
        anyhow::ensure!(
            profile.encoder != RecordingEncoder::Videotoolbox
                || self.engine.encoding_info()["videotoolbox_id"].is_string(),
            "ENCODER_UNAVAILABLE"
        );
        let config = self.extras.replay.config;
        let started = self.engine.start_replay(
            &crate::paths::recordings_dir(),
            &serde_json::to_string(&profile)?,
            config,
        );
        let previous = std::mem::take(&mut self.extras.replay);
        self.extras.replay = ReplayBuffer {
            config,
            config_error: previous.config_error,
            attempt_id: Some(previous.attempt_id.unwrap_or(0) + 1),
            profile: Some(profile),
            video: Some(OutputVideo {
                width: self.engine.width,
                height: self.engine.height,
                fps: self.engine.fps,
            }),
            active_config: Some(config),
            save: previous.save,
            ..ReplayBuffer::default()
        };
        if let Err(error) = &started {
            let message = error.to_string();
            self.extras.replay.failure = Some(OutputFailure {
                code: message.split(':').next().unwrap_or_default().into(),
                native_code: None,
                recovery: "explicit",
            });
        }
        let native = self.engine.replay_observation();
        self.extras.replay.observe(native);
        started
    }
    pub(in crate::core) fn save_replay(&mut self) -> anyhow::Result<()> {
        let native = self.engine.replay_observation();
        self.extras.replay.observe(native);
        let replay = &self.extras.replay;
        anyhow::ensure!(
            replay.phase == OutputPhase::Active,
            "REPLAY_NOT_ACTIVE: activa el búfer de repetición antes de guardar"
        );
        anyhow::ensure!(
            replay.save.phase != SavePhase::Saving,
            "REPLAY_SAVE_BUSY: espera a que termine el guardado anterior"
        );
        anyhow::ensure!(
            replay.active_duration_ms >= 1000,
            "REPLAY_BUFFER_EMPTY: el búfer aún no tiene contenido"
        );
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros();
        let name = format!("motive-{stamp}");
        let path = crate::paths::recordings_dir().join(format!("{name}.mkv"));
        // Reserve the name so nothing else can own it; the mux truncates it.
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| anyhow::anyhow!("OUTPUT_BAD_PATH: {}", error.kind()))?;
        if let Err(error) = self.engine.save_replay(&name) {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        self.extras.replay.save = ReplaySave {
            id: self.extras.replay.save.id + 1,
            phase: SavePhase::Saving,
            path: Some(path.to_string_lossy().into_owned()),
            ..ReplaySave::default()
        };
        Ok(())
    }
    /// A save already accepted finishes first; the poll then stops the output.
    pub(in crate::core) fn stop_replay(&mut self) {
        let native = self.engine.replay_observation();
        self.extras.replay.observe(native);
        if self.extras.replay.native_busy {
            self.extras.replay.stop_requested = true;
            self.drain_replay();
        }
    }
    fn drain_replay(&mut self) {
        let replay = &mut self.extras.replay;
        if replay.stop_requested && replay.native_busy {
            replay.phase = OutputPhase::Stopping;
            if replay.save.phase != SavePhase::Saving {
                self.engine.stop_replay();
            }
        }
    }
    pub(super) fn recover_replay(&mut self) -> anyhow::Result<()> {
        self.engine.reset_replay()?;
        let replay = &mut self.extras.replay;
        replay.failure = None;
        replay.phase = OutputPhase::Idle;
        replay.native_busy = false;
        Ok(())
    }
    pub(super) fn poll_replay(&mut self) {
        let native = self.engine.replay_observation();
        let failed = self.extras.replay.recovery_required();
        if self.extras.replay.observe(native) {
            let replay = &self.extras.replay;
            if replay.recovery_required() && !failed {
                self.last_action = "REPLAY_BUFFER_FAILED: recupera el búfer de repetición".into();
            } else if let (SavePhase::Failed, Some(code)) =
                (replay.save.phase, &replay.save.failure)
            {
                self.last_action = format!("{code}: la repetición no se guardó");
            }
            self.bump_external_revision();
        }
        self.drain_replay();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn native(state: u8, code: i32, save_phase: SavePhase) -> NativeReplay {
        NativeReplay {
            output: serde_json::from_value(json!({"state":state,"code":code,"active_duration_ms":4000,
                "encoding":{"selected_id":null,"selected_hardware":false,"fallback_reason":null},
                "stats":{"output_bytes":0,"output_frames":0,"output_dropped_frames":0,"encoded_frames":0}}))
            .unwrap(),
            save_phase,
            save_failure: None,
        }
    }
    #[test]
    fn configuration_is_bounded_and_strict() {
        for (seconds, megabytes, ok) in [
            (5, 16, true),
            (300, 1024, true),
            (4, 256, false),
            (301, 256, false),
            (30, 15, false),
            (30, 1025, false),
        ] {
            let config = ReplayConfig {
                duration_seconds: seconds,
                memory_limit_mb: megabytes,
            };
            assert_eq!(config.validate().is_ok(), ok, "{config:?}");
        }
        assert!(
            serde_json::from_value::<ReplayConfig>(
                json!({"duration_seconds":30,"memory_limit_mb":256,"path":"/tmp"})
            )
            .is_err()
        );
    }
    #[test]
    fn memory_limit_shortens_the_expected_duration() {
        let config = ReplayConfig {
            duration_seconds: 300,
            memory_limit_mb: 16,
        };
        // 2500 + 160 kb/s is 332500 bytes per second.
        assert_eq!(config.expected_seconds(2500), 50);
        assert_eq!(config.estimated_mb(2500), 96);
        assert_eq!(ReplayConfig::default().expected_seconds(2500), 30);
        // The widest accepted settings fit the widest accepted limit.
        let widest = ReplayConfig {
            duration_seconds: *SECONDS.end(),
            memory_limit_mb: *MEGABYTES.end(),
        };
        assert_eq!(widest.expected_seconds(20000), 300);
    }
    #[test]
    fn a_save_completes_only_with_a_written_file() {
        let directory = std::env::temp_dir().join(format!("motive-replay-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("motive-1.mkv");
        let saving = || ReplayBuffer {
            save: ReplaySave {
                id: 1,
                phase: SavePhase::Saving,
                path: Some(path.to_string_lossy().into_owned()),
                ..ReplaySave::default()
            },
            ..ReplayBuffer::default()
        };
        fs::write(&path, b"packets").unwrap();
        let mut buffer = saving();
        assert!(buffer.observe(native(1, 0, SavePhase::Saving)));
        assert_eq!(buffer.save.phase, SavePhase::Saving);
        assert!(buffer.observe(native(1, 0, SavePhase::Completed)));
        assert_eq!(buffer.save.phase, SavePhase::Completed);
        assert_eq!(buffer.save.bytes, Some(7));
        assert_eq!(buffer.phase, OutputPhase::Active);

        fs::write(&path, b"").unwrap();
        let mut buffer = saving();
        buffer.observe(native(1, 0, SavePhase::Completed));
        assert_eq!(buffer.save.failure.as_deref(), Some("REPLAY_SAVE_EMPTY"));
        assert!(!path.exists(), "an empty reservation is not a recording");

        fs::write(&path, b"partial").unwrap();
        let mut buffer = saving();
        buffer.observe(native(1, 0, SavePhase::Failed));
        assert_eq!(buffer.save.phase, SavePhase::Failed);
        assert!(path.exists(), "a partial file is evidence");
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn a_native_failure_requires_explicit_recovery() {
        let mut buffer = ReplayBuffer::default();
        buffer.observe(native(1, 0, SavePhase::Idle));
        assert_eq!(buffer.phase, OutputPhase::Active);
        buffer.observe(native(2, -8, SavePhase::Idle));
        assert_eq!(buffer.phase, OutputPhase::Stopping);
        buffer.observe(native(0, -8, SavePhase::Idle));
        assert_eq!(buffer.phase, OutputPhase::Error);
        assert_eq!(buffer.failure.unwrap().code, "OUTPUT_ENCODE_ERROR");
    }
    #[test]
    fn invalid_saved_configuration_is_reported_and_not_used() {
        let directory =
            std::env::temp_dir().join(format!("motive-replay-config-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        assert_eq!(ReplayBuffer::load(&directory).config_error, None);
        fs::write(
            directory.join(FILE),
            br#"{"duration_seconds":9999,"memory_limit_mb":256}"#,
        )
        .unwrap();
        let buffer = ReplayBuffer::load(&directory);
        assert_eq!(buffer.config, ReplayConfig::default());
        assert_eq!(buffer.config_error, Some("REPLAY_CONFIGURATION_INVALID"));
        fs::remove_dir_all(directory).unwrap();
    }
}
