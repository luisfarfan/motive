//! Containers, codecs and stream protocols, with the one validity matrix.
//! It lists what the pinned OBS 33.0.1 accepts *and* Motive has decoded; what
//! libobs registered at runtime is a separate, later check. No media here.
use super::{
    RecordingEncoder,
    output::{OutputProfile, OutputTarget},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
}
impl VideoCodec {
    pub const ALL: [Self; 3] = [Self::H264, Self::Hevc, Self::Av1];
    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
    /// HEVC only has Apple's hardware encoder and AV1 only a software one, so
    /// neither can honour the other preferences.
    pub fn accepts(self, encoder: RecordingEncoder) -> bool {
        match self {
            Self::H264 => true,
            Self::Hevc => encoder != RecordingEncoder::X264,
            Self::Av1 => encoder == RecordingEncoder::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    Aac,
    Opus,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    #[default]
    Mkv,
    HybridMp4,
    HybridMov,
    Mp4,
    Mov,
}
impl Container {
    pub const ALL: [Self; 5] = [
        Self::Mkv,
        Self::HybridMp4,
        Self::HybridMov,
        Self::Mp4,
        Self::Mov,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::HybridMp4 => "hybrid_mp4",
            Self::HybridMov => "hybrid_mov",
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mkv => "MKV",
            Self::HybridMp4 => "MP4 híbrido",
            Self::HybridMov => "MOV híbrido",
            Self::Mp4 => "MP4",
            Self::Mov => "MOV",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mkv => "mkv",
            Self::HybridMp4 | Self::Mp4 => "mp4",
            Self::HybridMov | Self::Mov => "mov",
        }
    }
    /// Whether an unfinished file still plays. The plain MP4/MOV index is only
    /// written at the end; the hybrid ones write fragments until then.
    pub fn survives_crash(self) -> bool {
        !matches!(self, Self::Mp4 | Self::Mov)
    }
    /// OBS's MOV muxer does not take AV1.
    pub fn accepts(self, codec: VideoCodec) -> bool {
        codec != VideoCodec::Av1 || !matches!(self, Self::HybridMov | Self::Mov)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Rtmp,
    Rtmps,
    Srt,
    Whip,
}
impl Transport {
    pub const ALL: [Self; 4] = [Self::Rtmp, Self::Rtmps, Self::Srt, Self::Whip];
    pub fn name(self) -> &'static str {
        match self {
            Self::Rtmp => "rtmp",
            Self::Rtmps => "rtmps",
            Self::Srt => "srt",
            Self::Whip => "whip",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Rtmp => "RTMP",
            Self::Rtmps => "RTMPS",
            Self::Srt => "SRT",
            Self::Whip => "WHIP",
        }
    }
    /// WebRTC has no AAC; every other route here keeps it.
    pub fn audio(self) -> AudioCodec {
        if self == Self::Whip {
            AudioCodec::Opus
        } else {
            AudioCodec::Aac
        }
    }
    pub fn accepts(self, codec: VideoCodec) -> bool {
        match codec {
            VideoCodec::H264 => true,
            VideoCodec::Hevc => self != Self::Whip,
            VideoCodec::Av1 => false,
        }
    }
}

/// Where one attempt goes. Audio is a consequence of the route, not a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Recording(Container),
    Streaming(Transport),
}
impl Route {
    pub fn target(self) -> OutputTarget {
        match self {
            Self::Recording(_) => OutputTarget::Recording,
            Self::Streaming(_) => OutputTarget::Streaming,
        }
    }
    pub fn audio(self) -> AudioCodec {
        match self {
            Self::Recording(_) => AudioCodec::Aac,
            Self::Streaming(transport) => transport.audio(),
        }
    }
    pub fn validate(self, codec: VideoCodec) -> anyhow::Result<()> {
        match self {
            Self::Recording(container) => anyhow::ensure!(
                container.accepts(codec),
                "CODEC_CONTAINER_UNSUPPORTED: {} no admite {}",
                container.label(),
                codec.label()
            ),
            Self::Streaming(transport) => anyhow::ensure!(
                transport.accepts(codec),
                "CODEC_PROTOCOL_UNSUPPORTED: {} no admite {}; elige otro perfil de streaming",
                transport.label(),
                codec.label()
            ),
        }
        Ok(())
    }
    /// What libobs registered in this process, as reported by `encoding_info`.
    pub fn available(self, codec: VideoCodec, info: &Value) -> anyhow::Result<()> {
        let formats = &info["formats"];
        match codec {
            VideoCodec::H264 => {}
            VideoCodec::Hevc => anyhow::ensure!(
                formats["hevc_id"].is_string(),
                "ENCODER_UNAVAILABLE: HEVC requiere VideoToolbox"
            ),
            VideoCodec::Av1 => anyhow::ensure!(
                formats["av1_id"].is_string(),
                "ENCODER_UNAVAILABLE: no hay encoder AV1"
            ),
        }
        let registered = match self {
            Self::Recording(Container::HybridMp4) => &formats["hybrid_mp4"],
            Self::Recording(Container::HybridMov) => &formats["hybrid_mov"],
            Self::Recording(_) => return Ok(()),
            Self::Streaming(Transport::Rtmp | Transport::Rtmps) => &info["rtmp_available"],
            Self::Streaming(Transport::Srt) => &formats["srt"],
            Self::Streaming(Transport::Whip) => &formats["whip"],
        };
        anyhow::ensure!(
            registered == true,
            if self.target() == OutputTarget::Recording {
                "OUTPUT_UNAVAILABLE"
            } else {
                "SERVICE_UNAVAILABLE"
            }
        );
        Ok(())
    }
    /// The native policy: the profile plus what the route decides.
    pub fn policy(self, profile: &OutputProfile) -> anyhow::Result<String> {
        self.validate(profile.video_codec)?;
        let mut value = serde_json::to_value(profile)?;
        value["audio_codec"] = json!(self.audio());
        if let Self::Streaming(transport) = self {
            value["protocol"] = json!(transport);
        }
        Ok(value.to_string())
    }
}

/// The matrix as data, so CLI and MCP clients never have to guess it.
pub fn capabilities(info: &Value) -> Value {
    let codecs = |accepts: &dyn Fn(VideoCodec) -> bool| {
        VideoCodec::ALL
            .into_iter()
            .filter(|c| accepts(*c))
            .collect::<Vec<_>>()
    };
    let encoders = |codec: VideoCodec| {
        [
            RecordingEncoder::Auto,
            RecordingEncoder::Videotoolbox,
            RecordingEncoder::X264,
        ]
        .into_iter()
        .filter(|e| codec.accepts(*e))
        .collect::<Vec<_>>()
    };
    let available = |route: Route| route.available(VideoCodec::H264, info).is_ok();
    json!({
        "video_codecs":VideoCodec::ALL.map(|codec| json!({"id":codec,
            "available":Route::Recording(Container::Mkv).available(codec, info).is_ok(),
            "encoders":encoders(codec)})),
        "containers":Container::ALL.map(|c| json!({"id":c,"extension":c.extension(),
            "survives_crash":c.survives_crash(),"video_codecs":codecs(&|codec| c.accepts(codec)),
            "audio_codec":AudioCodec::Aac,"available":available(Route::Recording(c))})),
        "protocols":Transport::ALL.map(|t| json!({"id":t,"video_codecs":codecs(&|codec| t.accepts(codec)),
            "audio_codec":t.audio(),"available":available(Route::Streaming(t))})),
        "recording_pause":true,"streaming_pause":false,"remux":["mp4"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn info(value: bool) -> Value {
        let id = if value { json!("id") } else { Value::Null };
        json!({"rtmp_available":value,"formats":{"hevc_id":id,"av1_id":id,
            "hybrid_mp4":value,"hybrid_mov":value,"srt":value,"whip":value}})
    }
    #[test]
    fn matrix_rejects_every_unverified_combination() {
        use {Container::*, VideoCodec::*};
        for (container, codec, ok) in [
            (Mkv, H264, true),
            (Mkv, Hevc, true),
            (Mkv, Av1, true),
            (HybridMp4, Av1, true),
            (Mp4, Av1, true),
            (Mov, Hevc, true),
            (HybridMov, Av1, false),
            (Mov, Av1, false),
        ] {
            let result = Route::Recording(container).validate(codec);
            assert_eq!(result.is_ok(), ok, "{container:?} {codec:?}");
            if let Err(e) = result {
                assert!(e.to_string().starts_with("CODEC_CONTAINER_UNSUPPORTED:"));
            }
        }
        for transport in Transport::ALL {
            let route = Route::Streaming(transport);
            assert!(route.validate(H264).is_ok());
            assert_eq!(route.validate(Hevc).is_ok(), transport != Transport::Whip);
            assert!(
                route
                    .validate(Av1)
                    .unwrap_err()
                    .to_string()
                    .starts_with("CODEC_PROTOCOL_UNSUPPORTED:")
            );
        }
    }
    #[test]
    fn opus_is_used_only_where_the_protocol_requires_it() {
        for transport in Transport::ALL {
            let expected = if transport == Transport::Whip {
                AudioCodec::Opus
            } else {
                AudioCodec::Aac
            };
            assert_eq!(Route::Streaming(transport).audio(), expected);
        }
        for container in Container::ALL {
            assert_eq!(Route::Recording(container).audio(), AudioCodec::Aac);
        }
    }
    #[test]
    fn only_registered_modules_and_encoders_are_admitted() {
        for transport in Transport::ALL {
            let route = Route::Streaming(transport);
            assert!(route.available(VideoCodec::H264, &info(true)).is_ok());
            assert_eq!(
                route
                    .available(VideoCodec::H264, &info(false))
                    .unwrap_err()
                    .to_string(),
                "SERVICE_UNAVAILABLE"
            );
        }
        let mkv = Route::Recording(Container::Mkv);
        assert!(mkv.available(VideoCodec::H264, &info(false)).is_ok());
        for codec in [VideoCodec::Hevc, VideoCodec::Av1] {
            assert!(mkv.available(codec, &info(true)).is_ok());
            assert!(
                mkv.available(codec, &info(false))
                    .unwrap_err()
                    .to_string()
                    .starts_with("ENCODER_UNAVAILABLE")
            );
        }
        let value = capabilities(&info(false));
        assert_eq!(value["video_codecs"][1]["available"], false);
        assert_eq!(value["containers"][0]["survives_crash"], true);
        assert_eq!(value["containers"][3]["survives_crash"], false);
    }
    #[test]
    fn native_policy_carries_the_route_and_never_an_invalid_pair() {
        let mut profile = OutputProfile::default();
        let whip = Route::Streaming(Transport::Whip);
        let policy: Value = serde_json::from_str(&whip.policy(&profile).unwrap()).unwrap();
        assert_eq!(policy["audio_codec"], "opus");
        assert_eq!(policy["protocol"], "whip");
        profile.video_codec = VideoCodec::Hevc;
        assert!(whip.policy(&profile).is_err());
        let policy: Value = serde_json::from_str(
            &Route::Recording(profile.container)
                .policy(&profile)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(policy["audio_codec"], "aac");
        assert_eq!(policy["video_codec"], "hevc");
        assert!(policy.get("protocol").is_none());
    }
}
