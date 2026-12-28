//! H23 — typed per-input audio processing. Rust owns the model and its limits;
//! the native bridge only maps a closed set of kinds onto the official OBS
//! audio filters. No OBS plugin id or raw settings object crosses CLI or MCP.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MAX_FILTERS: usize = 8;
/// Positive values delay the input. Negative offsets are not offered: the
/// mixer runs with fixed 128 ms buffering and cannot pull audio from the past.
pub const MIN_SYNC_OFFSET_MS: i32 = 0;
pub const MAX_SYNC_OFFSET_MS: i32 = 20_000;
pub const TRACK_COUNT: u8 = 6;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NoiseMethod {
    Rnnoise,
    Speex,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Detector {
    Rms,
    Peak,
}
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Monitoring {
    #[default]
    Off,
    MonitorOnly,
    MonitorAndOutput,
}

/// One entry of the closed filter catalogue. Field names are Motive's own;
/// `native_settings` is the only place that knows the OBS setting keys.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AudioFilterKind {
    NoiseSuppression {
        method: NoiseMethod,
        /// Speex only; RNNoise has no level control.
        suppress_level_db: i32,
    },
    NoiseGate {
        open_threshold_db: f32,
        close_threshold_db: f32,
        attack_ms: u32,
        hold_ms: u32,
        release_ms: u32,
    },
    Compressor {
        ratio: f32,
        threshold_db: f32,
        attack_ms: u32,
        release_ms: u32,
        output_gain_db: f32,
        /// Ducking: another mixer input drives the detector instead of this one.
        sidechain_input_id: Option<String>,
    },
    Limiter {
        threshold_db: f32,
        release_ms: u32,
    },
    Expander {
        ratio: f32,
        threshold_db: f32,
        attack_ms: u32,
        release_ms: u32,
        output_gain_db: f32,
        detector: Detector,
    },
    Gain {
        gain_db: f32,
    },
    ThreeBandEq {
        low_db: f32,
        mid_db: f32,
        high_db: f32,
    },
    InvertPolarity {},
}

/// A numeric control of one filter, for a data-driven UI and for bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Param {
    pub key: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub value: f32,
}
fn param(
    key: &'static str,
    label: &'static str,
    unit: &'static str,
    range: (f32, f32),
    step: f32,
    value: f32,
) -> Param {
    Param {
        key,
        label,
        unit,
        min: range.0,
        max: range.1,
        step,
        value,
    }
}
const THRESHOLD: (f32, f32) = (-60., 0.);
const OUTPUT_GAIN: (f32, f32) = (-32., 32.);
const GATE_LEVEL: (f32, f32) = (-96., 0.);
const GATE_TIME: (f32, f32) = (0., 10_000.);
const RELEASE: (f32, f32) = (1., 1000.);

impl AudioFilterKind {
    pub const KINDS: [&'static str; 8] = [
        "noise_suppression",
        "noise_gate",
        "compressor",
        "limiter",
        "expander",
        "gain",
        "three_band_eq",
        "invert_polarity",
    ];
    /// OBS defaults, except noise suppression, which names its method explicitly.
    pub fn default_for(kind: &str) -> Option<Self> {
        Some(match kind {
            "noise_suppression" => Self::NoiseSuppression {
                method: NoiseMethod::Rnnoise,
                suppress_level_db: -30,
            },
            "noise_gate" => Self::NoiseGate {
                open_threshold_db: -26.,
                close_threshold_db: -32.,
                attack_ms: 25,
                hold_ms: 200,
                release_ms: 150,
            },
            "compressor" => Self::Compressor {
                ratio: 10.,
                threshold_db: -18.,
                attack_ms: 6,
                release_ms: 60,
                output_gain_db: 0.,
                sidechain_input_id: None,
            },
            "limiter" => Self::Limiter {
                threshold_db: -6.,
                release_ms: 60,
            },
            "expander" => Self::Expander {
                ratio: 2.,
                threshold_db: -40.,
                attack_ms: 10,
                release_ms: 50,
                output_gain_db: 0.,
                detector: Detector::Rms,
            },
            "gain" => Self::Gain { gain_db: 0. },
            "three_band_eq" => Self::ThreeBandEq {
                low_db: 0.,
                mid_db: 0.,
                high_db: 0.,
            },
            "invert_polarity" => Self::InvertPolarity {},
            _ => return None,
        })
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NoiseSuppression { .. } => "noise_suppression",
            Self::NoiseGate { .. } => "noise_gate",
            Self::Compressor { .. } => "compressor",
            Self::Limiter { .. } => "limiter",
            Self::Expander { .. } => "expander",
            Self::Gain { .. } => "gain",
            Self::ThreeBandEq { .. } => "three_band_eq",
            Self::InvertPolarity {} => "invert_polarity",
        }
    }
    pub fn sidechain(&self) -> Option<&str> {
        match self {
            Self::Compressor {
                sidechain_input_id, ..
            } => sidechain_input_id.as_deref(),
            _ => None,
        }
    }
    pub fn params(&self) -> Vec<Param> {
        match *self {
            Self::NoiseSuppression {
                method,
                suppress_level_db,
            } => {
                if method == NoiseMethod::Speex {
                    vec![param(
                        "suppress_level_db",
                        "Supresión",
                        "dB",
                        (-60., 0.),
                        1.,
                        suppress_level_db as f32,
                    )]
                } else {
                    vec![]
                }
            }
            Self::NoiseGate {
                open_threshold_db,
                close_threshold_db,
                attack_ms,
                hold_ms,
                release_ms,
            } => vec![
                param(
                    "open_threshold_db",
                    "Umbral de apertura",
                    "dB",
                    GATE_LEVEL,
                    1.,
                    open_threshold_db,
                ),
                param(
                    "close_threshold_db",
                    "Umbral de cierre",
                    "dB",
                    GATE_LEVEL,
                    1.,
                    close_threshold_db,
                ),
                param(
                    "attack_ms",
                    "Ataque",
                    "ms",
                    GATE_TIME,
                    5.,
                    attack_ms as f32,
                ),
                param(
                    "hold_ms",
                    "Retención",
                    "ms",
                    GATE_TIME,
                    10.,
                    hold_ms as f32,
                ),
                param(
                    "release_ms",
                    "Relajación",
                    "ms",
                    GATE_TIME,
                    10.,
                    release_ms as f32,
                ),
            ],
            Self::Compressor {
                ratio,
                threshold_db,
                attack_ms,
                release_ms,
                output_gain_db,
                ..
            } => vec![
                param("ratio", "Ratio", ":1", (1., 32.), 0.5, ratio),
                param("threshold_db", "Umbral", "dB", THRESHOLD, 1., threshold_db),
                param(
                    "attack_ms",
                    "Ataque",
                    "ms",
                    (1., 500.),
                    1.,
                    attack_ms as f32,
                ),
                param(
                    "release_ms",
                    "Relajación",
                    "ms",
                    RELEASE,
                    10.,
                    release_ms as f32,
                ),
                param(
                    "output_gain_db",
                    "Ganancia de salida",
                    "dB",
                    OUTPUT_GAIN,
                    1.,
                    output_gain_db,
                ),
            ],
            Self::Limiter {
                threshold_db,
                release_ms,
            } => vec![
                param("threshold_db", "Techo", "dB", THRESHOLD, 1., threshold_db),
                param(
                    "release_ms",
                    "Relajación",
                    "ms",
                    RELEASE,
                    10.,
                    release_ms as f32,
                ),
            ],
            Self::Expander {
                ratio,
                threshold_db,
                attack_ms,
                release_ms,
                output_gain_db,
                ..
            } => vec![
                param("ratio", "Ratio", ":1", (1., 20.), 0.5, ratio),
                param("threshold_db", "Umbral", "dB", THRESHOLD, 1., threshold_db),
                param(
                    "attack_ms",
                    "Ataque",
                    "ms",
                    (1., 100.),
                    1.,
                    attack_ms as f32,
                ),
                param(
                    "release_ms",
                    "Relajación",
                    "ms",
                    RELEASE,
                    10.,
                    release_ms as f32,
                ),
                param(
                    "output_gain_db",
                    "Ganancia de salida",
                    "dB",
                    OUTPUT_GAIN,
                    1.,
                    output_gain_db,
                ),
            ],
            Self::Gain { gain_db } => {
                vec![param("gain_db", "Ganancia", "dB", (-30., 30.), 1., gain_db)]
            }
            Self::ThreeBandEq {
                low_db,
                mid_db,
                high_db,
            } => vec![
                param("low_db", "Graves", "dB", (-20., 20.), 1., low_db),
                param("mid_db", "Medios", "dB", (-20., 20.), 1., mid_db),
                param("high_db", "Agudos", "dB", (-20., 20.), 1., high_db),
            ],
            Self::InvertPolarity {} => vec![],
        }
    }
    /// Returns a copy with one numeric control changed, clamped to its range.
    pub fn with_param(&self, key: &str, value: f32) -> Option<Self> {
        let limits = self.params().into_iter().find(|p| p.key == key)?;
        if !value.is_finite() {
            return None;
        }
        let value = value.clamp(limits.min, limits.max);
        let whole = value.round() as u32;
        let mut next = self.clone();
        match (&mut next, key) {
            (
                Self::NoiseSuppression {
                    suppress_level_db, ..
                },
                "suppress_level_db",
            ) => *suppress_level_db = value.round() as i32,
            (
                Self::NoiseGate {
                    open_threshold_db, ..
                },
                "open_threshold_db",
            ) => *open_threshold_db = value,
            (
                Self::NoiseGate {
                    close_threshold_db, ..
                },
                "close_threshold_db",
            ) => *close_threshold_db = value,
            (Self::NoiseGate { hold_ms, .. }, "hold_ms") => *hold_ms = whole,
            (
                Self::NoiseGate { attack_ms, .. }
                | Self::Compressor { attack_ms, .. }
                | Self::Expander { attack_ms, .. },
                "attack_ms",
            ) => *attack_ms = whole,
            (
                Self::NoiseGate { release_ms, .. }
                | Self::Compressor { release_ms, .. }
                | Self::Limiter { release_ms, .. }
                | Self::Expander { release_ms, .. },
                "release_ms",
            ) => *release_ms = whole,
            (Self::Compressor { ratio, .. } | Self::Expander { ratio, .. }, "ratio") => {
                *ratio = value
            }
            (
                Self::Compressor { threshold_db, .. }
                | Self::Limiter { threshold_db, .. }
                | Self::Expander { threshold_db, .. },
                "threshold_db",
            ) => *threshold_db = value,
            (
                Self::Compressor { output_gain_db, .. } | Self::Expander { output_gain_db, .. },
                "output_gain_db",
            ) => *output_gain_db = value,
            (Self::Gain { gain_db }, "gain_db") => *gain_db = value,
            (Self::ThreeBandEq { low_db, .. }, "low_db") => *low_db = value,
            (Self::ThreeBandEq { mid_db, .. }, "mid_db") => *mid_db = value,
            (Self::ThreeBandEq { high_db, .. }, "high_db") => *high_db = value,
            _ => return None,
        }
        Some(next)
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        for p in self.params() {
            anyhow::ensure!(
                p.value.is_finite() && (p.min..=p.max).contains(&p.value),
                "INVALID_AUDIO_FILTER: {} expects {}..{} {}",
                p.key,
                p.min,
                p.max,
                p.unit
            );
        }
        match self {
            Self::NoiseSuppression {
                suppress_level_db, ..
            } => anyhow::ensure!(
                (-60..=0).contains(suppress_level_db),
                "INVALID_AUDIO_FILTER: suppress_level_db expects -60..0 dB"
            ),
            Self::NoiseGate {
                open_threshold_db,
                close_threshold_db,
                ..
            } => anyhow::ensure!(
                close_threshold_db <= open_threshold_db,
                "INVALID_AUDIO_FILTER: close_threshold_db must not exceed open_threshold_db"
            ),
            Self::Compressor {
                sidechain_input_id: Some(id),
                ..
            } => anyhow::ensure!(
                valid_input_id(id),
                "INVALID_AUDIO_FILTER: sidechain_input_id must be a mixer input id"
            ),
            _ => (),
        }
        Ok(())
    }
    /// The OBS settings object, built only here from validated typed values.
    fn native_settings(&self) -> Value {
        match self {
            Self::NoiseSuppression {
                method,
                suppress_level_db,
            } => json!({
                "method": match method { NoiseMethod::Rnnoise => "rnnoise", NoiseMethod::Speex => "speex" },
                "suppress_level": suppress_level_db
            }),
            Self::NoiseGate {
                open_threshold_db,
                close_threshold_db,
                attack_ms,
                hold_ms,
                release_ms,
            } => json!({"open_threshold":open_threshold_db,"close_threshold":close_threshold_db,
                "attack_time":attack_ms,"hold_time":hold_ms,"release_time":release_ms}),
            Self::Compressor {
                ratio,
                threshold_db,
                attack_ms,
                release_ms,
                output_gain_db,
                sidechain_input_id,
            } => json!({"ratio":ratio,"threshold":threshold_db,"attack_time":attack_ms,
                "release_time":release_ms,"output_gain":output_gain_db,
                "sidechain_input":sidechain_input_id}),
            Self::Limiter {
                threshold_db,
                release_ms,
            } => json!({"threshold":threshold_db,"release_time":release_ms}),
            Self::Expander {
                ratio,
                threshold_db,
                attack_ms,
                release_ms,
                output_gain_db,
                detector,
            } => json!({"ratio":ratio,"threshold":threshold_db,"attack_time":attack_ms,
                "release_time":release_ms,"output_gain":output_gain_db,
                "detector": match detector { Detector::Rms => "RMS", Detector::Peak => "peak" }}),
            Self::Gain { gain_db } => json!({"db":gain_db}),
            Self::ThreeBandEq {
                low_db,
                mid_db,
                high_db,
            } => json!({"low":low_db,"mid":mid_db,"high":high_db}),
            Self::InvertPolarity {} => json!({}),
        }
    }
    /// Make-up gain the native meter removes before reporting gain reduction.
    fn output_gain_db(&self) -> f32 {
        match self {
            Self::Compressor { output_gain_db, .. } | Self::Expander { output_gain_db, .. } => {
                *output_gain_db
            }
            _ => 0.,
        }
    }
    fn reduces_gain(&self) -> bool {
        matches!(
            self,
            Self::Compressor { .. }
                | Self::Limiter { .. }
                | Self::Expander { .. }
                | Self::NoiseGate { .. }
        )
    }
}

pub fn valid_input_id(id: &str) -> bool {
    id.strip_prefix("audio-")
        .and_then(|n| n.parse::<u64>().ok())
        .is_some_and(|n| n > 0 && id == format!("audio-{n}"))
}
fn valid_filter_id(id: &str, next: u64) -> bool {
    id.strip_prefix("filter-")
        .and_then(|n| n.parse::<u64>().ok())
        .is_some_and(|n| n > 0 && n < next && id == format!("filter-{n}"))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AudioFilter {
    pub id: String,
    pub enabled: bool,
    pub filter: AudioFilterKind,
}

/// Everything H23 adds to one mixer input. The default equals mixer v1/v2
/// behaviour exactly and is not written to the store.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AudioProcessing {
    pub filters: Vec<AudioFilter>,
    pub next_filter_id: u64,
    pub sync_offset_ms: i32,
    pub mono: bool,
    /// 0 = left, 0.5 = centre (untouched), 1 = right.
    pub balance: f32,
    pub monitoring: Monitoring,
    /// Output tracks 1..=6 this input feeds. Outputs encode track 1 today.
    pub tracks: Vec<u8>,
}
impl Default for AudioProcessing {
    fn default() -> Self {
        Self {
            filters: vec![],
            next_filter_id: 1,
            sync_offset_ms: 0,
            mono: false,
            balance: 0.5,
            monitoring: Monitoring::Off,
            tracks: vec![1],
        }
    }
}
impl AudioProcessing {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self, own_id: &str, input_ids: &BTreeSet<&str>) -> anyhow::Result<()> {
        anyhow::ensure!(self.filters.len() <= MAX_FILTERS, "AUDIO_FILTER_LIMIT");
        anyhow::ensure!(
            self.next_filter_id > 0 && self.next_filter_id < u64::MAX,
            "INVALID_AUDIO_STORE: next_filter_id"
        );
        let mut ids = BTreeSet::new();
        for filter in &self.filters {
            anyhow::ensure!(
                valid_filter_id(&filter.id, self.next_filter_id) && ids.insert(&filter.id),
                "INVALID_AUDIO_STORE: filter id"
            );
            filter.filter.validate()?;
            if let Some(target) = filter.filter.sidechain() {
                anyhow::ensure!(
                    target != own_id,
                    "AUDIO_SIDECHAIN_SELF: an input cannot duck from itself"
                );
                anyhow::ensure!(
                    input_ids.contains(target),
                    "AUDIO_SIDECHAIN_NOT_FOUND: sidechain input is not in the mixer"
                );
            }
        }
        validate_sync_offset(self.sync_offset_ms)?;
        validate_balance(self.balance)?;
        validate_tracks(&self.tracks)?;
        Ok(())
    }
    fn position(&self, id: &str) -> anyhow::Result<usize> {
        self.filters
            .iter()
            .position(|f| f.id == id)
            .ok_or_else(|| anyhow::anyhow!("AUDIO_FILTER_NOT_FOUND"))
    }
    pub fn add(&mut self, filter: AudioFilterKind) -> anyhow::Result<String> {
        filter.validate()?;
        anyhow::ensure!(self.filters.len() < MAX_FILTERS, "AUDIO_FILTER_LIMIT");
        anyhow::ensure!(self.next_filter_id < u64::MAX - 1, "AUDIO_FILTER_LIMIT");
        let id = format!("filter-{}", self.next_filter_id);
        self.next_filter_id += 1;
        self.filters.push(AudioFilter {
            id: id.clone(),
            enabled: true,
            filter,
        });
        Ok(id)
    }
    pub fn update(&mut self, id: &str, filter: AudioFilterKind) -> anyhow::Result<()> {
        filter.validate()?;
        let index = self.position(id)?;
        anyhow::ensure!(
            self.filters[index].filter.kind() == filter.kind(),
            "AUDIO_FILTER_KIND_MISMATCH: remove the filter and add the new kind"
        );
        self.filters[index].filter = filter;
        Ok(())
    }
    pub fn remove(&mut self, id: &str) -> anyhow::Result<()> {
        let index = self.position(id)?;
        self.filters.remove(index);
        Ok(())
    }
    pub fn move_to(&mut self, id: &str, position: u32) -> anyhow::Result<()> {
        let index = self.position(id)?;
        anyhow::ensure!(
            (position as usize) < self.filters.len(),
            "INVALID_AUDIO_FILTER_POSITION"
        );
        let filter = self.filters.remove(index);
        self.filters.insert(position as usize, filter);
        Ok(())
    }
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> anyhow::Result<()> {
        let index = self.position(id)?;
        self.filters[index].enabled = enabled;
        Ok(())
    }
    /// Removing an input must not leave another compressor keyed to nothing.
    pub fn clear_sidechain(&mut self, target: &str) -> bool {
        let mut changed = false;
        for filter in &mut self.filters {
            if let AudioFilterKind::Compressor {
                sidechain_input_id, ..
            } = &mut filter.filter
                && sidechain_input_id.as_deref() == Some(target)
            {
                *sidechain_input_id = None;
                changed = true;
            }
        }
        changed
    }
    pub fn track_mask(&self) -> u32 {
        self.tracks.iter().fold(0, |mask, t| mask | 1 << (t - 1))
    }
    /// The complete native request. `monitor` is false when the chosen
    /// monitoring device is absent: Motive never falls back to another device.
    pub fn native(&self, monitor_device_ready: bool) -> Value {
        let monitoring = self.monitoring != Monitoring::Off && monitor_device_ready;
        json!({
            "sync_offset_ns": i64::from(self.sync_offset_ms) * 1_000_000,
            "mono": self.mono,
            "balance": self.balance,
            "monitoring": monitoring,
            // Monitor only = heard locally and absent from every output track.
            "mixers": if self.monitoring == Monitoring::MonitorOnly { 0 } else { self.track_mask() },
            "filters": self.filters.iter().map(|f| json!({
                "id": f.id, "kind": f.filter.kind(), "enabled": f.enabled,
                "settings": f.filter.native_settings(),
                "output_gain_db": f.filter.output_gain_db(),
                "reduces_gain": f.filter.reduces_gain(),
            })).collect::<Vec<_>>(),
        })
    }
}
pub fn validate_sync_offset(ms: i32) -> anyhow::Result<()> {
    anyhow::ensure!(
        (MIN_SYNC_OFFSET_MS..=MAX_SYNC_OFFSET_MS).contains(&ms),
        "INVALID_AUDIO_SYNC_OFFSET: expected 0..20000 ms"
    );
    Ok(())
}
pub fn validate_balance(balance: f32) -> anyhow::Result<()> {
    anyhow::ensure!(
        balance.is_finite() && (0.0..=1.0).contains(&balance),
        "INVALID_AUDIO_BALANCE: expected 0..1, 0.5 is centre"
    );
    Ok(())
}
pub fn validate_tracks(tracks: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(
        tracks.len() <= TRACK_COUNT as usize
            && tracks.iter().all(|t| (1..=TRACK_COUNT).contains(t))
            && tracks.windows(2).all(|pair| pair[0] < pair[1]),
        "INVALID_AUDIO_TRACKS: expected ascending unique tracks 1..6"
    );
    Ok(())
}

/// The output device for monitored inputs; `None` in the store is the system
/// default. The name is a display copy taken from the inventory when chosen.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MonitoringDevice {
    pub id: String,
    pub name: String,
}
impl MonitoringDevice {
    pub fn validate(&self) -> anyhow::Result<()> {
        for text in [&self.id, &self.name] {
            anyhow::ensure!(
                !text.is_empty() && text.len() < 512 && !text.chars().any(char::is_control),
                "INVALID_AUDIO_MONITORING_DEVICE"
            );
        }
        anyhow::ensure!(
            self.id != "default",
            "INVALID_AUDIO_MONITORING_DEVICE: null selects the system default"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct FilterRuntime {
    pub id: String,
    pub kind: String,
    /// Sample peak of the last block entering / leaving this filter.
    pub input_peak_dbfs: [Option<f32>; 2],
    pub output_peak_dbfs: [Option<f32>; 2],
    pub input_rms_dbfs: [Option<f32>; 2],
    pub output_rms_dbfs: [Option<f32>; 2],
    /// Measured across the filter, make-up gain removed; `None` for kinds that
    /// do not reduce gain and while the block entering the filter is silent.
    pub gain_reduction_db: Option<f32>,
    pub stale: bool,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct ProcessingRuntime {
    /// False when the native chain could not be built for the stored request.
    pub applied: bool,
    pub monitoring: bool,
    pub mixers: u32,
    /// Offset libobs is using now; it follows the stored one within two audio packets.
    #[serde(default)]
    pub sync_offset_ns: i64,
    pub filters: Vec<FilterRuntime>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProcessingCommand {
    AudioMonitoringDevices,
    AddAudioFilter {
        input_id: String,
        filter: AudioFilterKind,
    },
    UpdateAudioFilter {
        input_id: String,
        filter_id: String,
        filter: AudioFilterKind,
    },
    RemoveAudioFilter {
        input_id: String,
        filter_id: String,
    },
    MoveAudioFilter {
        input_id: String,
        filter_id: String,
        position: u32,
    },
    SetAudioFilterEnabled {
        input_id: String,
        filter_id: String,
        enabled: bool,
    },
    SetAudioSyncOffset {
        input_id: String,
        offset_ms: i32,
    },
    SetAudioMono {
        input_id: String,
        mono: bool,
    },
    SetAudioBalance {
        input_id: String,
        balance: f32,
    },
    SetAudioMonitoring {
        input_id: String,
        monitoring: Monitoring,
    },
    SetAudioTracks {
        input_id: String,
        tracks: Vec<u8>,
    },
    SetAudioMonitoringDevice {
        device_id: Option<String>,
    },
}
impl ProcessingCommand {
    pub fn query(&self) -> bool {
        matches!(self, Self::AudioMonitoringDevices)
    }
}

impl super::AudioStore {
    /// Applies one processing command to the desired model only. Returns the
    /// inputs whose native request changed.
    pub fn apply_processing(&mut self, command: ProcessingCommand) -> anyhow::Result<Vec<String>> {
        let input_id = match &command {
            ProcessingCommand::AddAudioFilter { input_id, .. }
            | ProcessingCommand::UpdateAudioFilter { input_id, .. }
            | ProcessingCommand::RemoveAudioFilter { input_id, .. }
            | ProcessingCommand::MoveAudioFilter { input_id, .. }
            | ProcessingCommand::SetAudioFilterEnabled { input_id, .. }
            | ProcessingCommand::SetAudioSyncOffset { input_id, .. }
            | ProcessingCommand::SetAudioMono { input_id, .. }
            | ProcessingCommand::SetAudioBalance { input_id, .. }
            | ProcessingCommand::SetAudioMonitoring { input_id, .. }
            | ProcessingCommand::SetAudioTracks { input_id, .. } => input_id.clone(),
            ProcessingCommand::AudioMonitoringDevices
            | ProcessingCommand::SetAudioMonitoringDevice { .. } => {
                anyhow::bail!("INVALID_ARGUMENT: not a per-input processing command")
            }
        };
        let processing = &mut self
            .inputs
            .iter_mut()
            .find(|i| i.id == input_id)
            .ok_or_else(|| anyhow::anyhow!("AUDIO_INPUT_NOT_FOUND"))?
            .processing;
        match command {
            ProcessingCommand::AddAudioFilter { filter, .. } => {
                processing.add(filter)?;
            }
            ProcessingCommand::UpdateAudioFilter {
                filter_id, filter, ..
            } => processing.update(&filter_id, filter)?,
            ProcessingCommand::RemoveAudioFilter { filter_id, .. } => {
                processing.remove(&filter_id)?
            }
            ProcessingCommand::MoveAudioFilter {
                filter_id,
                position,
                ..
            } => processing.move_to(&filter_id, position)?,
            ProcessingCommand::SetAudioFilterEnabled {
                filter_id, enabled, ..
            } => processing.set_enabled(&filter_id, enabled)?,
            ProcessingCommand::SetAudioSyncOffset { offset_ms, .. } => {
                validate_sync_offset(offset_ms)?;
                processing.sync_offset_ms = offset_ms;
            }
            ProcessingCommand::SetAudioMono { mono, .. } => processing.mono = mono,
            ProcessingCommand::SetAudioBalance { balance, .. } => {
                validate_balance(balance)?;
                processing.balance = balance;
            }
            ProcessingCommand::SetAudioMonitoring { monitoring, .. } => {
                processing.monitoring = monitoring
            }
            ProcessingCommand::SetAudioTracks { tracks, .. } => {
                validate_tracks(&tracks)?;
                processing.tracks = tracks;
            }
            ProcessingCommand::AudioMonitoringDevices
            | ProcessingCommand::SetAudioMonitoringDevice { .. } => unreachable!(),
        }
        self.version = 3;
        self.validate()?;
        Ok(vec![input_id])
    }
    /// Clears ducking keyed to a removed input; returns the inputs that changed.
    pub fn clear_sidechain(&mut self, target: &str) -> Vec<String> {
        self.inputs
            .iter_mut()
            .filter_map(|i| i.processing.clear_sidechain(target).then(|| i.id.clone()))
            .collect()
    }
}

impl crate::core::Production {
    fn monitoring_device_ready(&self) -> bool {
        match &self.audio_mixer.monitoring_device {
            None => true,
            Some(device) => self.engine.audio_monitoring_devices()["devices"]
                .as_array()
                .is_some_and(|all| all.iter().any(|d| d["id"] == device.id.as_str())),
        }
    }
    /// Pushes the stored request of these inputs to the native mixer.
    fn push_audio_processing(&mut self, ids: &[String]) -> anyhow::Result<()> {
        let ready = self.monitoring_device_ready();
        for id in ids {
            let request = self.audio_mixer.input(id)?.processing.native(ready);
            self.engine.audio_processing(id, &request)?;
        }
        Ok(())
    }
    /// After restore, rename or a monitoring-device change every input is
    /// re-sent: sidechain keys are input ids and must follow the new mapping.
    pub(in crate::core) fn sync_audio_processing(&mut self) -> anyhow::Result<()> {
        let device = self.audio_mixer.monitoring_device.clone();
        self.engine.audio_set_monitoring_device(device.as_ref())?;
        let ids: Vec<String> = self.audio_mixer.inputs.iter().map(|i| i.id.clone()).collect();
        self.push_audio_processing(&ids)
    }
    /// Called before an input leaves the mixer.
    pub(in crate::core) fn release_audio_sidechain(&mut self, target: &str) -> anyhow::Result<()> {
        let changed = self.audio_mixer.clear_sidechain(target);
        self.push_audio_processing(&changed)
    }
    pub(in crate::core) fn audio_processing_query(&self, command: &ProcessingCommand) -> Value {
        match command {
            ProcessingCommand::AudioMonitoringDevices => {
                let inventory = self.engine.audio_monitoring_devices();
                let mut monitoring = self.audio_monitoring_status();
                monitoring["devices"] = inventory["devices"].clone();
                monitoring["native_current"] = inventory["current"].clone();
                monitoring["selected_present"] = json!(self.monitoring_device_ready());
                json!({"ok":true,"pid":std::process::id(),"revision":self.revision,
                    "audio_monitoring":monitoring})
            }
            _ => crate::core::error("INVALID_ARGUMENT", "not a query"),
        }
    }
    /// Cheap enough for every status poll: the device inventory is only
    /// enumerated by the explicit `audio_monitoring_devices` query.
    pub fn audio_monitoring_status(&self) -> Value {
        let selected = &self.audio_mixer.monitoring_device;
        json!({
            "selected": selected,
            "selected_is_system_default": selected.is_none(),
            "fallback": "none: a missing device disables monitoring instead of using another",
            "modes": ["off","monitor_only","monitor_and_output"],
            "monitor_only": "monitoring on and routed to no output track",
            "inputs": self.audio_mixer.inputs.iter()
                .filter(|i| i.processing.monitoring != Monitoring::Off)
                .map(|i| i.id.clone()).collect::<Vec<_>>(),
        })
    }
    /// Extra keys merged into `audio_mixer`: where every meter sits now.
    pub(in crate::core) fn audio_processing_status(&self) -> Value {
        let monitoring = self.audio_monitoring_status();
        let active = monitoring["inputs"].as_array().is_some_and(|a| !a.is_empty());
        json!({
            "monitoring": if active { "active" } else { "off" },
            "monitoring_state": monitoring,
            "signal_path": ["resample","balance","mono_downmix","filters","sync_offset","fader","mute","tracks"],
            "meter_points": {
                "input_peak_dbfs": "post_filter_pre_fader",
                "peak_dbfs": "post_filter_post_fader_pre_mute",
                "rms_dbfs": "post_filter_post_fader_pre_mute",
                "processing.filters[].input": "block entering that filter, post_balance_post_mono",
                "processing.filters[].output": "block leaving that filter",
                "gain_reduction_db": "input_rms + output_gain - output_rms across one filter, loudest channel",
                "mix": "track_1_post_fader_post_mute_pre_clamp",
            },
            "filters": {
                "kinds": AudioFilterKind::KINDS,
                "max_per_input": MAX_FILTERS,
                "noise_suppression_methods": ["rnnoise","speex"],
                "sidechain_key": "post_filter_pre_fader of the key input; a muted key does not duck",
            },
            "sync_offset_ms": {"min": MIN_SYNC_OFFSET_MS, "max": MAX_SYNC_OFFSET_MS},
            "tracks": {"count": TRACK_COUNT, "encoded_by_outputs": [1], "metered": [1]},
            "master_limiter": "unavailable: libobs applies audio filters per source, not on an output mix",
        })
    }
    pub(in crate::core) fn apply_audio_processing(
        &mut self,
        command: ProcessingCommand,
    ) -> anyhow::Result<()> {
        if let ProcessingCommand::SetAudioMonitoringDevice { device_id } = command {
            let device = match device_id {
                None => None,
                Some(id) => {
                    let inventory = self.engine.audio_monitoring_devices();
                    let name = inventory["devices"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|d| d["id"] == id.as_str())
                        .and_then(|d| d["name"].as_str())
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "AUDIO_MONITORING_DEVICE_UNAVAILABLE: use an id from audio_monitoring_devices"
                            )
                        })?
                        .to_owned();
                    let device = MonitoringDevice { id, name };
                    device.validate()?;
                    Some(device)
                }
            };
            let mut candidate = self.audio_mixer.clone();
            candidate.monitoring_device = device;
            candidate.version = 3;
            candidate.validate()?;
            let previous = std::mem::replace(&mut self.audio_mixer, candidate);
            if let Err(error) = self.sync_audio_processing() {
                self.audio_mixer = previous;
                let _ = self.sync_audio_processing();
                return Err(error);
            }
            return Ok(());
        }
        let mut candidate = self.audio_mixer.clone();
        let changed = candidate.apply_processing(command)?;
        let previous = std::mem::replace(&mut self.audio_mixer, candidate);
        if let Err(error) = self.push_audio_processing(&changed) {
            // The native mixer keeps the last request it was sent: put the
            // previous one back so store and engine agree again.
            self.audio_mixer = previous;
            let _ = self.push_audio_processing(&changed);
            return Err(error);
        }
        Ok(())
    }
}

/// MCP tool definitions; the CLI uses the same names as `op`.
pub fn tools() -> Vec<Value> {
    let input = json!({"type":"string","minLength":1,"maxLength":63});
    let filter_id = json!({"type":"string","pattern":"^filter-[1-9][0-9]*$"});
    let db = |min: f64, max: f64| json!({"type":"number","minimum":min,"maximum":max});
    let ms = |min: u32, max: u32| json!({"type":"integer","minimum":min,"maximum":max});
    let kind = |name: &str, mut properties: Value| {
        let required: Vec<String> = std::iter::once("kind".to_owned())
            .chain(properties.as_object().unwrap().keys().cloned())
            .collect();
        properties["kind"] = json!({"const":name});
        json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
    };
    let filter = json!({"oneOf":[
        kind("noise_suppression", json!({"method":{"enum":["rnnoise","speex"]},"suppress_level_db":{"type":"integer","minimum":-60,"maximum":0}})),
        kind("noise_gate", json!({"open_threshold_db":db(-96.,0.),"close_threshold_db":db(-96.,0.),"attack_ms":ms(0,10000),"hold_ms":ms(0,10000),"release_ms":ms(0,10000)})),
        kind("compressor", json!({"ratio":db(1.,32.),"threshold_db":db(-60.,0.),"attack_ms":ms(1,500),"release_ms":ms(1,1000),"output_gain_db":db(-32.,32.),"sidechain_input_id":{"type":["string","null"],"maxLength":63}})),
        kind("limiter", json!({"threshold_db":db(-60.,0.),"release_ms":ms(1,1000)})),
        kind("expander", json!({"ratio":db(1.,20.),"threshold_db":db(-60.,0.),"attack_ms":ms(1,100),"release_ms":ms(1,1000),"output_gain_db":db(-32.,32.),"detector":{"enum":["rms","peak"]}})),
        kind("gain", json!({"gain_db":db(-30.,30.)})),
        kind("three_band_eq", json!({"low_db":db(-20.,20.),"mid_db":db(-20.,20.),"high_db":db(-20.,20.)})),
        kind("invert_polarity", json!({})),
    ]});
    let tool = crate::control::tool;
    vec![
        tool(
            "audio_monitoring_devices",
            "Dispositivos de salida disponibles para monitorizar, el elegido y si sigue presente. No reproduce audio ni cambia nada.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "add_audio_filter",
            "Añade al final de la cadena de un canal un filtro del catálogo cerrado: supresión de ruido (RNNoise/Speex), puerta, compresor (con ducking por sidechain desde otro canal), limitador, expansor, ganancia, EQ de 3 bandas o inversión de polaridad. Máximo 8 por canal; valores validados. También en vivo.",
            json!({"input_id":input.clone(),"filter":filter.clone()}),
            &["input_id", "filter"],
            false,
        ),
        tool(
            "update_audio_filter",
            "Reemplaza los ajustes de un filtro existente por otros del mismo tipo, sin reconstruir la cadena.",
            json!({"input_id":input.clone(),"filter_id":filter_id.clone(),"filter":filter}),
            &["input_id", "filter_id", "filter"],
            false,
        ),
        tool(
            "remove_audio_filter",
            "Quita un filtro de la cadena del canal.",
            json!({"input_id":input.clone(),"filter_id":filter_id.clone()}),
            &["input_id", "filter_id"],
            false,
        ),
        tool(
            "move_audio_filter",
            "Mueve un filtro a la posición indicada (0 es el primero que procesa la señal).",
            json!({"input_id":input.clone(),"filter_id":filter_id.clone(),"position":{"type":"integer","minimum":0,"maximum":7}}),
            &["input_id", "filter_id", "position"],
            false,
        ),
        tool(
            "set_audio_filter_enabled",
            "Activa o deja en bypass un filtro sin perder sus ajustes.",
            json!({"input_id":input.clone(),"filter_id":filter_id,"enabled":{"type":"boolean"}}),
            &["input_id", "filter_id", "enabled"],
            false,
        ),
        tool(
            "set_audio_sync_offset",
            "Retrasa el audio del canal 0..20000 ms para alinearlo con el video. Se aplica después de los filtros.",
            json!({"input_id":input.clone(),"offset_ms":{"type":"integer","minimum":0,"maximum":20000}}),
            &["input_id", "offset_ms"],
            false,
        ),
        tool(
            "set_audio_mono",
            "Mezcla a mono el canal (misma señal en L y R) antes de los filtros.",
            json!({"input_id":input.clone(),"mono":{"type":"boolean"}}),
            &["input_id", "mono"],
            false,
        ),
        tool(
            "set_audio_balance",
            "Balance estéreo del canal: 0 izquierda, 0.5 centro (sin cambio), 1 derecha. Ley de seno de libobs.",
            json!({"input_id":input.clone(),"balance":{"type":"number","minimum":0,"maximum":1}}),
            &["input_id", "balance"],
            false,
        ),
        tool(
            "set_audio_monitoring",
            "Monitorización del canal: off, monitor_only (se oye y no entra en ninguna salida) o monitor_and_output. Suena en el dispositivo de audio_monitoring_devices.",
            json!({"input_id":input.clone(),"monitoring":{"enum":["off","monitor_only","monitor_and_output"]}}),
            &["input_id", "monitoring"],
            false,
        ),
        tool(
            "set_audio_tracks",
            "Pistas de salida 1..6 que alimenta el canal. Las salidas actuales codifican solo la pista 1; una lista sin 1 lo deja fuera de la grabación y la emisión.",
            json!({"input_id":input,"tracks":{"type":"array","maxItems":6,"uniqueItems":true,"items":{"type":"integer","minimum":1,"maximum":6}}}),
            &["input_id", "tracks"],
            false,
        ),
        tool(
            "set_audio_monitoring_device",
            "Elige por id el dispositivo de monitorización; null vuelve al predeterminado del sistema. Si el dispositivo guardado desaparece, la monitorización se apaga: no se sustituye por otro.",
            json!({"device_id":{"type":["string","null"],"maxLength":511}}),
            &["device_id"],
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::{AudioSource, AudioStore};
    use super::*;

    fn store_with_tone() -> AudioStore {
        let mut store = AudioStore::default();
        store.add("Tone".into(), AudioSource::Tone).unwrap();
        store
    }
    fn add(store: &mut AudioStore, kind: &str) -> anyhow::Result<Vec<String>> {
        store.apply_processing(ProcessingCommand::AddAudioFilter {
            input_id: "audio-1".into(),
            filter: AudioFilterKind::default_for(kind).unwrap(),
        })
    }

    #[test]
    fn every_catalogue_default_is_valid_and_round_trips() {
        for kind in AudioFilterKind::KINDS {
            let filter = AudioFilterKind::default_for(kind).unwrap();
            assert_eq!(filter.kind(), kind);
            filter.validate().unwrap();
            let value = serde_json::to_value(&filter).unwrap();
            assert_eq!(value["kind"], kind);
            assert_eq!(
                serde_json::from_value::<AudioFilterKind>(value).unwrap(),
                filter
            );
        }
        assert!(AudioFilterKind::default_for("vst").is_none());
    }

    #[test]
    fn rejects_values_outside_each_filter_range() {
        let cases = [
            ("gain", "gain_db", 30.1),
            ("gain", "gain_db", -30.1),
            ("gain", "gain_db", f32::NAN),
            ("limiter", "threshold_db", 0.1),
            ("limiter", "threshold_db", -60.1),
            ("limiter", "release_ms", 0.),
            ("limiter", "release_ms", 1001.),
            ("compressor", "ratio", 0.9),
            ("compressor", "ratio", 32.1),
            ("compressor", "attack_ms", 501.),
            ("compressor", "output_gain_db", 32.5),
            ("expander", "ratio", 20.5),
            ("expander", "attack_ms", 101.),
            ("noise_gate", "open_threshold_db", 1.),
            ("noise_gate", "hold_ms", 10001.),
            ("three_band_eq", "mid_db", 20.5),
        ];
        for (kind, key, value) in cases {
            let mut json =
                serde_json::to_value(AudioFilterKind::default_for(kind).unwrap()).unwrap();
            json[key] = if value.is_finite() {
                json!(value)
            } else {
                json!(1e40)
            };
            // An out-of-range number either fails to deserialize or to validate.
            let rejected = serde_json::from_value::<AudioFilterKind>(json)
                .map_err(anyhow::Error::from)
                .and_then(|f| f.validate())
                .is_err();
            assert!(rejected, "{kind}.{key}={value}");
        }
        assert!(
            AudioFilterKind::Gain { gain_db: f32::NAN }
                .validate()
                .is_err()
        );
        assert!(
            AudioFilterKind::NoiseSuppression {
                method: NoiseMethod::Speex,
                suppress_level_db: -61
            }
            .validate()
            .is_err()
        );
        // A gate that closes above its opening level never settles.
        assert!(
            AudioFilterKind::NoiseGate {
                open_threshold_db: -40.,
                close_threshold_db: -30.,
                attack_ms: 25,
                hold_ms: 200,
                release_ms: 150
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn rejects_plugin_names_raw_settings_and_unknown_fields() {
        for input in [
            r#"{"kind":"vst_filter","plugin_path":"/tmp/x.vst"}"#,
            r#"{"kind":"gain_filter","db":3}"#,
            r#"{"kind":"gain","gain_db":3,"settings":{"db":40}}"#,
            r#"{"kind":"gain"}"#,
            r#"{"kind":"limiter","threshold_db":-6}"#,
            r#"{"kind":"compressor","ratio":4,"threshold_db":-18,"attack_ms":6,"release_ms":60,"output_gain_db":0,"sidechain_source":"audio-2"}"#,
            r#"{"kind":"noise_suppression","method":"nvafx","suppress_level_db":-30}"#,
            r#"{"kind":"invert_polarity","enabled":true}"#,
        ] {
            assert!(
                serde_json::from_str::<AudioFilterKind>(input).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn chain_operations_keep_stable_ids_and_order() {
        let mut store = store_with_tone();
        for kind in ["gain", "compressor", "limiter"] {
            add(&mut store, kind).unwrap();
        }
        assert_eq!(store.version, 3);
        let ids = |store: &AudioStore| {
            store.inputs[0]
                .processing
                .filters
                .iter()
                .map(|f| f.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&store), ["filter-1", "filter-2", "filter-3"]);
        store
            .apply_processing(ProcessingCommand::MoveAudioFilter {
                input_id: "audio-1".into(),
                filter_id: "filter-3".into(),
                position: 0,
            })
            .unwrap();
        assert_eq!(ids(&store), ["filter-3", "filter-1", "filter-2"]);
        store
            .apply_processing(ProcessingCommand::RemoveAudioFilter {
                input_id: "audio-1".into(),
                filter_id: "filter-1".into(),
            })
            .unwrap();
        // A removed id is never handed to a later filter.
        add(&mut store, "gain").unwrap();
        assert_eq!(ids(&store), ["filter-3", "filter-2", "filter-4"]);
        store
            .apply_processing(ProcessingCommand::SetAudioFilterEnabled {
                input_id: "audio-1".into(),
                filter_id: "filter-2".into(),
                enabled: false,
            })
            .unwrap();
        assert!(!store.inputs[0].processing.filters[1].enabled);
        let original = store.clone();
        for command in [
            ProcessingCommand::MoveAudioFilter {
                input_id: "audio-1".into(),
                filter_id: "filter-2".into(),
                position: 3,
            },
            ProcessingCommand::RemoveAudioFilter {
                input_id: "audio-1".into(),
                filter_id: "filter-9".into(),
            },
            ProcessingCommand::UpdateAudioFilter {
                input_id: "audio-1".into(),
                filter_id: "filter-2".into(),
                filter: AudioFilterKind::Gain { gain_db: 3. },
            },
            ProcessingCommand::AddAudioFilter {
                input_id: "audio-7".into(),
                filter: AudioFilterKind::InvertPolarity {},
            },
        ] {
            let mut candidate = store.clone();
            assert!(candidate.apply_processing(command).is_err());
        }
        assert_eq!(store, original);
    }

    #[test]
    fn chain_is_bounded_to_eight_filters() {
        let mut store = store_with_tone();
        for _ in 0..MAX_FILTERS {
            add(&mut store, "gain").unwrap();
        }
        assert!(
            add(&mut store, "gain")
                .unwrap_err()
                .to_string()
                .contains("AUDIO_FILTER_LIMIT")
        );
    }

    #[test]
    fn sidechain_must_name_another_existing_input_and_is_released_with_it() {
        let mut store = store_with_tone();
        let ducking = |target: &str| ProcessingCommand::AddAudioFilter {
            input_id: "audio-1".into(),
            filter: AudioFilterKind::Compressor {
                ratio: 8.,
                threshold_db: -30.,
                attack_ms: 10,
                release_ms: 200,
                output_gain_db: 0.,
                sidechain_input_id: Some(target.into()),
            },
        };
        for (target, code) in [
            ("audio-1", "AUDIO_SIDECHAIN_SELF"),
            ("audio-2", "AUDIO_SIDECHAIN_NOT_FOUND"),
            ("Mic/Aux", "INVALID_AUDIO_FILTER"),
        ] {
            let mut candidate = store.clone();
            let error = candidate.apply_processing(ducking(target)).unwrap_err();
            assert!(error.to_string().contains(code), "{target}: {error}");
        }
        store.add("Pulse".into(), AudioSource::Pulse).unwrap();
        store.apply_processing(ducking("audio-2")).unwrap();
        assert_eq!(
            store.inputs[0].processing.filters[0].filter.sidechain(),
            Some("audio-2")
        );
        assert_eq!(
            store.inputs[0].processing.native(true)["filters"][0]["settings"]["sidechain_input"],
            "audio-2"
        );
        assert_eq!(store.clear_sidechain("audio-2"), ["audio-1"]);
        assert_eq!(
            store.inputs[0].processing.filters[0].filter.sidechain(),
            None
        );
        assert!(store.clear_sidechain("audio-2").is_empty());
    }

    #[test]
    fn routing_controls_are_validated_and_reach_the_native_request() {
        let mut store = store_with_tone();
        let input = || "audio-1".to_owned();
        for command in [
            ProcessingCommand::SetAudioSyncOffset {
                input_id: input(),
                offset_ms: -1,
            },
            ProcessingCommand::SetAudioSyncOffset {
                input_id: input(),
                offset_ms: 20_001,
            },
            ProcessingCommand::SetAudioBalance {
                input_id: input(),
                balance: 1.01,
            },
            ProcessingCommand::SetAudioBalance {
                input_id: input(),
                balance: f32::NAN,
            },
            ProcessingCommand::SetAudioTracks {
                input_id: input(),
                tracks: vec![0],
            },
            ProcessingCommand::SetAudioTracks {
                input_id: input(),
                tracks: vec![7],
            },
            ProcessingCommand::SetAudioTracks {
                input_id: input(),
                tracks: vec![2, 1],
            },
            ProcessingCommand::SetAudioTracks {
                input_id: input(),
                tracks: vec![1, 1],
            },
        ] {
            let mut candidate = store.clone();
            assert!(candidate.apply_processing(command).is_err());
        }
        for command in [
            ProcessingCommand::SetAudioSyncOffset {
                input_id: input(),
                offset_ms: 250,
            },
            ProcessingCommand::SetAudioMono {
                input_id: input(),
                mono: true,
            },
            ProcessingCommand::SetAudioBalance {
                input_id: input(),
                balance: 0.25,
            },
            ProcessingCommand::SetAudioTracks {
                input_id: input(),
                tracks: vec![1, 3, 6],
            },
            ProcessingCommand::SetAudioMonitoring {
                input_id: input(),
                monitoring: Monitoring::MonitorAndOutput,
            },
        ] {
            store.apply_processing(command).unwrap();
        }
        let native = store.inputs[0].processing.native(true);
        assert_eq!(native["sync_offset_ns"], 250_000_000_i64);
        assert_eq!(native["mono"], true);
        assert_eq!(native["balance"], 0.25);
        assert_eq!(native["mixers"], 0b100101);
        assert_eq!(native["monitoring"], true);
        // A missing device disables monitoring; it never moves to another one.
        assert_eq!(
            store.inputs[0].processing.native(false)["monitoring"],
            false
        );
        store
            .apply_processing(ProcessingCommand::SetAudioMonitoring {
                input_id: input(),
                monitoring: Monitoring::MonitorOnly,
            })
            .unwrap();
        let native = store.inputs[0].processing.native(true);
        assert_eq!(native["mixers"], 0);
        assert_eq!(native["monitoring"], true);
        // Monitor only stays out of the outputs even when its device is gone.
        assert_eq!(store.inputs[0].processing.native(false)["mixers"], 0);
    }

    #[test]
    fn native_request_carries_only_the_closed_obs_keys() {
        let mut processing = AudioProcessing::default();
        for kind in AudioFilterKind::KINDS {
            processing
                .add(AudioFilterKind::default_for(kind).unwrap())
                .unwrap();
        }
        let native = processing.native(true);
        let expected: [(&str, &[&str]); 8] = [
            ("noise_suppression", &["method", "suppress_level"]),
            (
                "noise_gate",
                &[
                    "attack_time",
                    "close_threshold",
                    "hold_time",
                    "open_threshold",
                    "release_time",
                ],
            ),
            (
                "compressor",
                &[
                    "attack_time",
                    "output_gain",
                    "ratio",
                    "release_time",
                    "sidechain_input",
                    "threshold",
                ],
            ),
            ("limiter", &["release_time", "threshold"]),
            (
                "expander",
                &[
                    "attack_time",
                    "detector",
                    "output_gain",
                    "ratio",
                    "release_time",
                    "threshold",
                ],
            ),
            ("gain", &["db"]),
            ("three_band_eq", &["high", "low", "mid"]),
            ("invert_polarity", &[]),
        ];
        for (filter, (kind, keys)) in native["filters"].as_array().unwrap().iter().zip(expected) {
            assert_eq!(filter["kind"], kind);
            let mut actual: Vec<&str> = filter["settings"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            actual.sort_unstable();
            assert_eq!(actual, keys, "{kind}");
        }
        assert_eq!(native["filters"][2]["reduces_gain"], true);
        assert_eq!(native["filters"][5]["reduces_gain"], false);
    }

    #[test]
    fn stepping_a_control_clamps_to_its_range_and_keeps_the_kind() {
        let limiter = AudioFilterKind::default_for("limiter").unwrap();
        assert_eq!(
            limiter.with_param("threshold_db", 5.).unwrap(),
            AudioFilterKind::Limiter {
                threshold_db: 0.,
                release_ms: 60
            }
        );
        assert_eq!(
            limiter.with_param("release_ms", 0.).unwrap(),
            AudioFilterKind::Limiter {
                threshold_db: -6.,
                release_ms: 1
            }
        );
        assert!(limiter.with_param("ratio", 2.).is_none());
        assert!(limiter.with_param("threshold_db", f32::NAN).is_none());
        for kind in AudioFilterKind::KINDS {
            let filter = AudioFilterKind::default_for(kind).unwrap();
            for p in filter.params() {
                let stepped = filter.with_param(p.key, p.value + p.step).unwrap();
                stepped.validate().unwrap();
                assert_eq!(stepped.kind(), kind);
            }
        }
    }

    #[test]
    fn processing_commands_parse_strictly_through_the_core_protocol() {
        use crate::core::parse_command;
        for input in [
            r#"{"op":"audio_monitoring_devices"}"#,
            r#"{"op":"add_audio_filter","input_id":"audio-1","filter":{"kind":"limiter","threshold_db":-6,"release_ms":60}}"#,
            r#"{"op":"add_audio_filter","input_id":"audio-1","filter":{"kind":"compressor","ratio":4,"threshold_db":-18,"attack_ms":6,"release_ms":60,"output_gain_db":0,"sidechain_input_id":null}}"#,
            r#"{"op":"move_audio_filter","input_id":"audio-1","filter_id":"filter-1","position":0}"#,
            r#"{"op":"set_audio_monitoring","input_id":"audio-1","monitoring":"monitor_only"}"#,
            r#"{"op":"set_audio_tracks","input_id":"audio-1","tracks":[1,2]}"#,
            r#"{"op":"set_audio_monitoring_device","device_id":null}"#,
        ] {
            parse_command(serde_json::from_str(input).unwrap()).expect(input);
        }
        for input in [
            r#"{"op":"audio_monitoring_devices","device_id":"x"}"#,
            r#"{"op":"add_audio_filter","input_id":"audio-1","filter":{"kind":"limiter","threshold_db":-6,"release_ms":60,"plugin":"x"}}"#,
            r#"{"op":"add_audio_filter","input_id":"audio-1","filter":{"kind":"compressor","ratio":4,"threshold_db":-18,"attack_ms":6,"release_ms":60,"output_gain_db":0}}"#,
            r#"{"op":"add_audio_filter","input_id":"audio-1","plugin_id":"compressor_filter","settings":{}}"#,
            r#"{"op":"move_audio_filter","input_id":"audio-1","filter_id":"filter-1","position":-1}"#,
            r#"{"op":"set_audio_monitoring","input_id":"audio-1","monitoring":"both"}"#,
            r#"{"op":"set_audio_tracks","input_id":"audio-1","tracks":"all"}"#,
            r#"{"op":"set_audio_mono","input_id":"audio-1","mono":1}"#,
            r#"{"op":"set_audio_monitoring_device"}"#,
        ] {
            assert!(
                parse_command(serde_json::from_str(input).unwrap()).is_err(),
                "{input}"
            );
        }
    }

    #[test]
    fn every_tool_names_a_command_and_declares_closed_arguments() {
        let tools = tools();
        assert_eq!(tools.len(), 12);
        for tool in &tools {
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
        let kinds: Vec<&str> = tools[1]["inputSchema"]["properties"]["filter"]["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k["properties"]["kind"]["const"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, AudioFilterKind::KINDS);
    }
}
