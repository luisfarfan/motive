//! Codec and container of a profile draft, and the recording pause. The rules
//! come from the core's matrix; this only shows them.
use super::*;
use crate::core::{
    formats::{Container, VideoCodec},
    output::OutputTarget,
};

impl Studio {
    pub(super) fn format_settings(&self, status: &Value, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let formats = &status["encoding"]["formats"];
        let codec = self.forms.video_codec;
        let container = self.forms.container;
        col()
            .gap(px(10.))
            .child(label("Codec de video", p.secondary))
            .child(row().children(VideoCodec::ALL.map(|option| {
                let available = match option {
                    VideoCodec::H264 => true,
                    VideoCodec::Hevc => formats["hevc_id"] != Value::Null,
                    VideoCodec::Av1 => formats["av1_id"] != Value::Null,
                };
                quiet(option.name(), option.label())
                    .selected(codec == option)
                    .disabled(!available)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.forms.video_codec = option;
                        cx.notify();
                    }))
            })))
            .child(label("Contenedor de grabación", p.secondary))
            .child(row().flex_wrap().children(Container::ALL.map(|option| {
                quiet(
                    SharedString::from(format!("container-{}", option.name())),
                    option.label(),
                )
                .selected(container == option)
                .disabled(!option.accepts(codec))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.forms.container = option;
                    cx.notify();
                }))
            })))
            .child(if container.survives_crash() {
                label(
                    format!(
                        "{}: si Motive se detiene de golpe, el archivo se puede reproducir, salvo los últimos segundos.",
                        container.label()
                    ),
                    p.muted,
                )
            } else {
                label(
                    format!(
                        "{}: si la grabación se interrumpe, el archivo completo se pierde. MKV, MP4 híbrido y MOV híbrido lo evitan.",
                        container.label()
                    ),
                    p.warn,
                )
            })
            .when(codec == VideoCodec::Hevc, |body| {
                body.child(label(
                    "HEVC usa VideoToolbox. Transmite por RTMP, RTMPS y SRT; WHIP solo admite H.264.",
                    p.muted,
                ))
            })
            .when(codec == VideoCodec::Av1, |body| {
                body.child(label(
                    "AV1 se codifica por software y solo sirve para grabar. Comprueba que tu Mac sostenga la resolución elegida.",
                    p.warn,
                ))
            })
    }

    pub(super) fn pause_control(&self, status: &Value, cx: &mut Context<Self>) -> Button {
        let slot = &status["outputs"]["recording"];
        let target = OutputTarget::Recording;
        let paused = slot["paused"] == true;
        let (text, command, tooltip) = if paused {
            (
                "Continuar",
                Command::ResumeOutputTarget { target },
                "Sigue en el mismo archivo, sin hueco",
            )
        } else {
            (
                "Pausar",
                Command::PauseOutputTarget { target },
                "Pausa solo la grabación; la transmisión sigue",
            )
        };
        self.action("pause-recording", text, command, cx)
            .tooltip(tooltip)
            .disabled(slot["phase"] != "active" || slot["cancel_requested"] == true)
    }
}
