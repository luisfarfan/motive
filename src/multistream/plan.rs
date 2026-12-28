//! What a selection will cost before anything starts. Pure: no engine, no IO.
use crate::core::{
    RecordingEncoder,
    destinations::group::GroupMember,
    formats::{AudioCodec, VideoCodec},
    output::OutputProfile,
};
use serde::Serialize;
use serde_json::{Value, json};

pub const AUDIO_KBPS: u32 = 160;
/// Container, packet headers and encryption on top of the encoded media.
const OVERHEAD_PERCENT: u64 = 10;
/// Above this share of the upload line there is no room for a bad moment.
const TIGHT_PERCENT: u64 = 75;

/// The encoder libobs will really use. Two destinations share it only when this
/// and every setting below are equal; the native owner compares the same tuple.
pub fn effective_encoder(profile: &OutputProfile, info: &Value) -> (String, bool) {
    let id = |value: &Value| value.as_str().map(str::to_owned);
    match profile.video_codec {
        VideoCodec::Hevc => (id(&info["formats"]["hevc_id"]).unwrap_or_default(), true),
        VideoCodec::Av1 => (id(&info["formats"]["av1_id"]).unwrap_or_default(), false),
        VideoCodec::H264 => match id(&info["videotoolbox_id"]) {
            Some(encoder) if profile.encoder != RecordingEncoder::X264 => (encoder, true),
            _ => ("obs_x264".into(), false),
        },
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct VideoGroup {
    pub encoder: String,
    pub hardware: bool,
    pub codec: VideoCodec,
    pub bitrate_kbps: u32,
    pub keyframe_seconds: u32,
    pub frame_reordering: bool,
    pub destinations: Vec<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct AudioGroup {
    pub codec: AudioCodec,
    pub bitrate_kbps: u32,
    pub destinations: Vec<String>,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UploadLevel {
    /// Nothing selected leaves this Mac.
    NotNeeded,
    /// The owner has not said how fast the line is.
    Unknown,
    Enough,
    Tight,
    Exceeded,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PlanWarning {
    pub code: &'static str,
    pub message: String,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Plan {
    pub video_encoders: Vec<VideoGroup>,
    pub audio_encoders: Vec<AudioGroup>,
    /// Encoders beyond the first: what this selection costs over one stream.
    pub extra_video_encoders: usize,
    pub media_kbps: u64,
    pub required_upload_kbps: u64,
    pub upload_capacity_kbps: Option<u32>,
    pub upload_used_percent: Option<u64>,
    pub upload: UploadLevel,
    pub warnings: Vec<PlanWarning>,
}

pub fn plan(members: &[GroupMember], info: &Value, capacity: Option<u32>) -> Plan {
    let mut video: Vec<VideoGroup> = Vec::new();
    let mut audio: Vec<AudioGroup> = Vec::new();
    let (mut media, mut outside) = (0u64, 0u64);
    for member in members {
        let p = &member.profile;
        let (encoder, hardware) = effective_encoder(p, info);
        let group = VideoGroup {
            encoder,
            hardware,
            codec: p.video_codec,
            bitrate_kbps: p.bitrate_kbps,
            keyframe_seconds: p.keyframe_seconds,
            frame_reordering: p.frame_reordering,
            destinations: Vec::new(),
        };
        let index = video
            .iter()
            .position(|v| {
                VideoGroup {
                    destinations: Vec::new(),
                    ..v.clone()
                } == group
            })
            .unwrap_or_else(|| {
                video.push(group);
                video.len() - 1
            });
        video[index].destinations.push(member.key.clone());
        let codec = member.transport().audio();
        let index = audio
            .iter()
            .position(|a| a.codec == codec)
            .unwrap_or_else(|| {
                audio.push(AudioGroup {
                    codec,
                    bitrate_kbps: AUDIO_KBPS,
                    destinations: Vec::new(),
                });
                audio.len() - 1
            });
        audio[index].destinations.push(member.key.clone());
        let rate = u64::from(p.bitrate_kbps + AUDIO_KBPS);
        media += rate;
        if member.outside() {
            outside += rate;
        }
    }
    let required = (outside * (100 + OVERHEAD_PERCENT)).div_ceil(100);
    let used = capacity
        .filter(|_| outside > 0)
        .map(|capacity| (required * 100).div_ceil(u64::from(capacity.max(1))));
    let upload = match used {
        _ if outside == 0 => UploadLevel::NotNeeded,
        None => UploadLevel::Unknown,
        Some(used) if used > 100 => UploadLevel::Exceeded,
        Some(used) if used > TIGHT_PERCENT => UploadLevel::Tight,
        Some(_) => UploadLevel::Enough,
    };
    let mbps = |kbps: u64| format!("{:.1} Mb/s", kbps as f64 / 1000.);
    let mut warnings = Vec::new();
    let mut warn = |code, message| warnings.push(PlanWarning { code, message });
    match upload {
        UploadLevel::Unknown => warn(
            "UPLOAD_CAPACITY_UNKNOWN",
            format!(
                "Se necesitan {} de subida sostenida. Indica tu velocidad de subida para comprobar si alcanza.",
                mbps(required)
            ),
        ),
        UploadLevel::Tight => warn(
            "UPLOAD_HEADROOM_LOW",
            format!(
                "Se usará el {} % de tu subida. Deja margen: baja el bitrate o quita un destino.",
                used.unwrap_or_default()
            ),
        ),
        UploadLevel::Exceeded => warn(
            "UPLOAD_INSUFFICIENT",
            format!(
                "Se necesitan {} de subida y declaraste {}. Habrá cortes: baja el bitrate o quita un destino.",
                mbps(required),
                mbps(capacity.unwrap_or_default().into())
            ),
        ),
        UploadLevel::Enough | UploadLevel::NotNeeded => {}
    }
    let extra = video.len().saturating_sub(1);
    if extra > 0 {
        let hardware = video.iter().filter(|v| v.hardware).count();
        warn(
            "EXTRA_VIDEO_ENCODERS",
            format!(
                "Los ajustes no coinciden: se codificará el video {} veces en lugar de una{}. Usa el mismo perfil en todos para compartir el encoder.",
                video.len(),
                if hardware == video.len() {
                    " (por hardware)"
                } else {
                    " y parte irá por CPU"
                }
            ),
        );
    }
    Plan {
        extra_video_encoders: extra,
        video_encoders: video,
        audio_encoders: audio,
        media_kbps: media,
        required_upload_kbps: required,
        upload_capacity_kbps: capacity,
        upload_used_percent: used,
        upload,
        warnings,
    }
}

pub fn capabilities() -> Value {
    json!({"overhead_percent":OVERHEAD_PERCENT,"tight_percent":TIGHT_PERCENT,"audio_kbps":AUDIO_KBPS,
        "encoder_sharing":"equal codec, encoder, bitrate, keyframe interval and reordering",
        "resolution":"canvas; not configurable per destination"})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        destinations::group::GroupTarget,
        output::{LocalEndpoint, Transport},
    };
    fn info() -> Value {
        json!({"videotoolbox_id":"vt_h264","formats":{"hevc_id":"vt_hevc","av1_id":"svt"}})
    }
    fn local(port: u16, transport: Transport, bitrate_kbps: u32) -> GroupMember {
        GroupMember {
            key: format!("local:{}:{port}", transport.name()),
            target: GroupTarget::Local(LocalEndpoint { transport, port }),
            profile: OutputProfile {
                id: format!("p{port}"),
                bitrate_kbps,
                ..OutputProfile::default()
            },
        }
    }
    fn outside(id: &str, bitrate_kbps: u32) -> GroupMember {
        let spec = serde_json::from_value(json!({"id":id,"name":id,"protocol":"rtmps",
            "host":"stream.example.com","port":443,"application":"/live","credential_ref":null}))
        .unwrap();
        GroupMember {
            key: id.into(),
            target: GroupTarget::Approved(spec),
            profile: OutputProfile {
                bitrate_kbps,
                ..OutputProfile::default()
            },
        }
    }

    #[test]
    fn equal_settings_share_video_even_across_protocols_and_profile_names() {
        let plan = plan(
            &[
                local(2001, Transport::Rtmp, 4000),
                local(2002, Transport::Srt, 4000),
                local(2003, Transport::Whip, 4000),
            ],
            &info(),
            None,
        );
        assert_eq!(plan.video_encoders.len(), 1);
        assert_eq!(plan.video_encoders[0].destinations.len(), 3);
        assert_eq!(plan.extra_video_encoders, 0);
        // WebRTC takes Opus, so only the small audio encoder is added.
        assert_eq!(plan.audio_encoders.len(), 2);
        assert_eq!(plan.media_kbps, 3 * 4160);
        // Loopback does not use the owner's line.
        assert_eq!(plan.upload, UploadLevel::NotNeeded);
        assert!(plan.warnings.is_empty());
    }
    #[test]
    fn a_different_setting_needs_its_own_encoder_and_says_so() {
        let mut software = local(2002, Transport::Rtmp, 4000);
        software.profile.encoder = RecordingEncoder::X264;
        let mut explicit = local(2003, Transport::Rtmp, 4000);
        explicit.profile.encoder = RecordingEncoder::Videotoolbox;
        let plan = plan(
            &[
                local(2001, Transport::Rtmp, 4000),
                software,
                explicit,
                local(2004, Transport::Rtmp, 1500),
            ],
            &info(),
            None,
        );
        // Auto resolves to VideoToolbox, so it shares with the explicit one.
        assert_eq!(plan.video_encoders.len(), 3);
        assert_eq!(plan.extra_video_encoders, 2);
        assert_eq!(plan.audio_encoders.len(), 1);
        assert_eq!(plan.warnings[0].code, "EXTRA_VIDEO_ENCODERS");
        assert!(plan.warnings[0].message.contains("CPU"));
    }
    #[test]
    fn upload_is_summed_for_outside_destinations_and_compared_with_the_line() {
        let members = [
            outside("a", 5840),
            outside("b", 3840),
            local(2001, Transport::Rtmp, 3840),
        ];
        for (capacity, level, code) in [
            (
                None,
                UploadLevel::Unknown,
                Some("UPLOAD_CAPACITY_UNKNOWN"),
            ),
            (Some(20000), UploadLevel::Enough, None),
            (Some(12000), UploadLevel::Tight, Some("UPLOAD_HEADROOM_LOW")),
            (
                Some(10999),
                UploadLevel::Exceeded,
                Some("UPLOAD_INSUFFICIENT"),
            ),
        ] {
            let plan = plan(&members, &info(), capacity);
            assert_eq!(plan.required_upload_kbps, 11000);
            assert_eq!(plan.upload, level, "{capacity:?}");
            assert_eq!(
                plan.warnings
                    .iter()
                    .map(|w| w.code)
                    .find(|c| c.starts_with("UPLOAD")),
                code
            );
        }
    }
}
