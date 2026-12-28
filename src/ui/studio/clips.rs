//! "Crear clip vertical": framing, trim and one real picture of the result.
//! Production owns the conversion; this only holds the choices being made.
use super::*;
use crate::{
    clips::{
        ClipPhase, ClipStatus,
        framing::{Framing, Region},
        worker::{MAX_MS, MIN_MS},
    },
    core::clip_runtime::ClipCommand,
};
use gpui_kit::component::{
    button::ButtonVariants,
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};

#[derive(Default)]
pub(super) struct ClipsUi {
    draft: Option<Draft>,
    picture: Option<Arc<RenderImage>>,
    /// Last preview and last finished clip already shown.
    shown: u64,
    announced: u64,
    inspected: bool,
}
struct Draft {
    recording_id: String,
    framing: Framing,
    /// Known once the source has been opened for the first picture.
    span: Option<Span>,
}
struct Span {
    vertical: bool,
    trim: Trim,
    slider: Entity<SliderState>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Trim {
    duration: u64,
    start: u64,
    end: u64,
    /// Edges as the control last reported them, before any correction.
    asked: (u64, u64),
    /// The edge moved last, which the picture shows.
    at_start: bool,
}
impl Trim {
    fn new(duration: u64, start: u64, end: u64) -> Self {
        Self {
            duration,
            start,
            end,
            asked: (start, end),
            at_start: true,
        }
    }
    /// Moves one edge; the other follows only to keep an acceptable length.
    fn ask(&mut self, start: u64, end: u64) {
        let moved = (start.abs_diff(self.asked.0), end.abs_diff(self.asked.1));
        self.asked = (start, end);
        if moved == (0, 0) {
            return;
        }
        self.at_start = moved.0 >= moved.1;
        let shortest = MIN_MS.min(self.duration);
        if self.at_start {
            self.start = start.min(self.duration - shortest);
            self.end = self
                .end
                .clamp(self.start + shortest, self.start + MAX_MS)
                .min(self.duration);
        } else {
            self.end = end.clamp(shortest, self.duration);
            self.start = self
                .start
                .clamp(self.end.saturating_sub(MAX_MS), self.end - shortest);
        }
    }
    fn picture_at(&self) -> u64 {
        if self.at_start {
            self.start
        } else {
            self.end.saturating_sub(100)
        }
    }
}
fn clock(ms: u64) -> String {
    let (minutes, tenths) = (ms / 60_000, ms % 60_000 / 100);
    format!("{minutes}:{:02}.{}", tenths / 10, tenths % 10)
}
fn failure_text(code: &str) -> &'static str {
    match code {
        "CLIP_LAYER_MISSING" => {
            "La capa del encuadre ya no existe o quedó fuera de la imagen. Elige otra."
        }
        "CLIP_NO_SPACE" => "No hay espacio suficiente en el disco.",
        "CLIP_RANGE_TOO_SHORT" => "El clip debe durar al menos 1 segundo.",
        "CLIP_RANGE_TOO_LONG" => "El clip puede durar 3 minutos como máximo.",
        "CLIP_RANGE_INVALID" => "El inicio y el final no caben en la grabación.",
        "CLIP_SOURCE_UNREADABLE" | "CLIP_SOURCE_WITHOUT_VIDEO" | "CLIP_SOURCE_UNSUPPORTED" => {
            "No se puede leer el video de esta grabación."
        }
        _ => "No se pudo crear el clip. La grabación original no cambió.",
    }
}

impl Studio {
    /// Layers of the scene on screen, with the name of their source.
    fn clip_layers(&self) -> Vec<(String, String)> {
        let graph = self.production.graph();
        let Ok(scene) = graph.scene(self.production.editing_scene()) else {
            return vec![];
        };
        scene
            .layers
            .iter()
            .filter_map(|layer| {
                let source = graph.sources.iter().find(|s| s.id == layer.source_id)?;
                Some((layer.id.clone(), source.name.clone()))
            })
            .collect()
    }
    fn framing_available(&self, framing: &Framing) -> bool {
        let graph = self.production.graph();
        let exists = |id: &str| {
            graph
                .scenes
                .iter()
                .any(|s| s.layers.iter().any(|l| l.id == id))
        };
        framing.layers().into_iter().all(exists)
    }
    fn framing_caption(&self, framing: &Framing) -> &'static str {
        match framing {
            Framing::CenterCrop => "recorte central",
            Framing::FollowLayer { .. } => "recorte sobre una capa",
            Framing::Stacked { .. } => "dos regiones apiladas",
        }
    }
    pub(super) fn open_clip(&mut self, recording_id: String, cx: &mut Context<Self>) {
        let saved = self.production.clip_framing().clone();
        let framing = if self.framing_available(&saved) {
            saved
        } else {
            Framing::default()
        };
        self.drop_clip_picture(cx);
        self.clips_ui.draft = Some(Draft {
            recording_id,
            framing,
            span: None,
        });
        self.request_clip_picture(None, cx);
    }
    fn drop_clip_picture(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.clips_ui.picture.take() {
            cx.drop_image(old, None);
        }
    }
    fn request_clip_picture(&mut self, at_ms: Option<u64>, cx: &mut Context<Self>) {
        let Some(draft) = &self.clips_ui.draft else {
            return;
        };
        let command = ClipCommand::PreviewClip {
            recording_id: draft.recording_id.clone(),
            framing: draft.framing.clone(),
            at_ms,
        };
        self.command(Command::Clip(command), "UI", cx);
    }
    fn set_draft_framing(&mut self, framing: Framing, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.clips_ui.draft {
            draft.framing = framing;
            let at = draft.span.as_ref().map(|span| span.trim.picture_at());
            self.request_clip_picture(at, cx);
        }
    }
    fn trim_slider(
        duration: u64,
        start: u64,
        end: u64,
        cx: &mut Context<Self>,
    ) -> Entity<SliderState> {
        let slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(duration as f32 / 1000.)
                .step(0.1)
                .default_value(SliderValue::Range(start as f32 / 1000., end as f32 / 1000.))
        });
        cx.subscribe(&slider, |view, _, event, cx| {
            let (value, finished) = match event {
                SliderEvent::Change(value) => (*value, false),
                SliderEvent::Release(value) => (*value, true),
            };
            let ms = |seconds: f32| (f64::from(seconds.max(0.)) * 1000.).round() as u64;
            view.trim_clip(ms(value.start()), ms(value.end()), finished, cx);
        })
        .detach();
        slider
    }
    fn trim_clip(&mut self, start: u64, end: u64, finished: bool, cx: &mut Context<Self>) {
        let Some(span) = self.clips_ui.draft.as_mut().and_then(|d| d.span.as_mut()) else {
            return;
        };
        span.trim.ask(start, end);
        if finished {
            // A new control shows both edges after the other one had to move.
            let trim = Trim {
                asked: (span.trim.start, span.trim.end),
                ..span.trim
            };
            span.trim = trim;
            let slider = Self::trim_slider(trim.duration, trim.start, trim.end, cx);
            if let Some(span) = self.clips_ui.draft.as_mut().and_then(|d| d.span.as_mut()) {
                span.slider = slider;
            }
            self.request_clip_picture(Some(trim.picture_at()), cx);
        }
        cx.notify();
    }
    /// Runs on the owner heartbeat: shows a finished picture or clip at once.
    pub(super) fn poll_clips_ui(&mut self, cx: &mut Context<Self>) {
        self.inspect_clip_on_launch(cx);
        if self.production.clips().busy() {
            self.production.poll_clip_jobs();
        }
        if let Some(job) = self.production.clips().status()
            && job.phase != ClipPhase::Running
            && job.sequence > self.clips_ui.announced
        {
            self.clips_ui.announced = job.sequence;
            self.message = match (&job.phase, &job.error) {
                (ClipPhase::Completed, _) => format!("Clip vertical listo: {}", job.output_id),
                (ClipPhase::Cancelled, _) => "Clip cancelado.".into(),
                (_, Some(error)) => format!("{} · {}", error.code, failure_text(error.code)),
                _ => failure_text("").into(),
            };
        }
        let Some(still) = self.production.clips().still() else {
            return;
        };
        let current = self
            .clips_ui
            .draft
            .as_ref()
            .is_some_and(|draft| draft.recording_id == still.recording_id);
        if !current || still.sequence <= self.clips_ui.shown || still.phase != ClipPhase::Completed
        {
            return;
        }
        self.clips_ui.shown = still.sequence;
        if let Ok(picture) = image::open(&still.path) {
            let mut pixels = picture.into_rgba8();
            for pixel in pixels.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            self.drop_clip_picture(cx);
            self.clips_ui.picture = Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])));
        }
        let missing = self
            .clips_ui
            .draft
            .as_ref()
            .is_some_and(|d| d.span.is_none());
        if let Some(source) = still.source.filter(|s| missing && s.duration_ms > 0) {
            let start = still.at_ms.unwrap_or(0);
            let end = source.duration_ms;
            let slider = Self::trim_slider(end, start, end, cx);
            if let Some(draft) = &mut self.clips_ui.draft {
                draft.span = Some(Span {
                    trim: Trim::new(end, start, end),
                    vertical: source.vertical,
                    slider,
                });
            }
        }
        cx.notify();
    }
    /// Visual checks without synthetic input: a debug build started with
    /// `MOTIVE_UI_CLIP=<recording>` opens this editor. Release builds ignore it.
    fn inspect_clip_on_launch(&mut self, cx: &mut Context<Self>) {
        if !cfg!(debug_assertions) || self.clips_ui.inspected {
            return;
        }
        self.clips_ui.inspected = true;
        if let Ok(id) = std::env::var("MOTIVE_UI_CLIP") {
            self.panel = Some(Panel::Recordings);
            self.refresh_recordings(cx);
            if id != "library" {
                self.open_clip(id, cx);
            }
        }
    }

    /// Header shortcut, only while there is a replay to save.
    pub(super) fn replay_clip_control(
        &self,
        status: &Value,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let job = self.production.clips().status();
        let running = job.filter(|job| job.phase == ClipPhase::Running);
        (status["outputs"]["replay_buffer"]["phase"] == "active").then(|| {
            control(
                "replay-clip-header",
                match &running {
                    Some(job) => format!("Clip {} %", job.progress_percent),
                    None => "Crear clip".into(),
                },
            )
            .icon(IconName::Smartphone)
            .tooltip(SharedString::from(format!(
                "Guardar la repetición y crear un clip vertical de sus últimos 30 s: {}",
                self.framing_caption(self.production.clip_framing())
            )))
            .on_click(cx.listener(|v, _, _, cx| {
                v.command(Command::Clip(ClipCommand::SaveReplayClip), "UI", cx);
            }))
        })
    }
    /// The current or last clip, for the recordings library.
    pub(super) fn clip_line(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = Palette::new(self.dark);
        let job: ClipStatus = self.production.clips().status()?;
        let waiting = self.production.clips().queued().len();
        Some(match job.phase {
            ClipPhase::Running => row()
                .child(
                    label(
                        format!(
                            "Creando clip vertical · {} %{}",
                            job.progress_percent,
                            if waiting > 0 {
                                format!(" · {waiting} en espera")
                            } else {
                                String::new()
                            }
                        ),
                        p.warn,
                    )
                    .flex_1(),
                )
                .child(self.action(
                    "cancel-clip",
                    "Cancelar",
                    Command::Clip(ClipCommand::CancelClip),
                    cx,
                )),
            ClipPhase::Completed => row().child(label(
                format!(
                    "{} listo. La grabación original se conserva.",
                    job.output_id
                ),
                p.ready,
            )),
            ClipPhase::Cancelled => row().child(label(
                "Clip cancelado. La grabación original no cambió.",
                p.secondary,
            )),
            ClipPhase::Error => row().child(label(
                job.error.map_or("", |error| failure_text(error.code)),
                p.warn,
            )),
        })
    }

    fn choice(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        framing: Framing,
        cx: &mut Context<Self>,
    ) -> Button {
        let selected = self
            .clips_ui
            .draft
            .as_ref()
            .is_some_and(|d| d.framing == framing);
        quiet(id, text)
            .selected(selected)
            .on_click(cx.listener(move |v, _, _, cx| v.set_draft_framing(framing.clone(), cx)))
    }
    fn framing_choices(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let layers = self.clip_layers();
        // The layer on top is usually the camera, so it is the first offer.
        let first = layers.last().map(|(id, _)| id.clone());
        let follow = match &draft.framing {
            Framing::FollowLayer { .. } => draft.framing.clone(),
            _ => Framing::FollowLayer {
                layer_id: first.clone().unwrap_or_default(),
            },
        };
        let stacked = match &draft.framing {
            Framing::Stacked { .. } => draft.framing.clone(),
            _ => Framing::Stacked {
                top: first
                    .clone()
                    .map_or(Region::Full, |layer_id| Region::Layer { layer_id }),
                bottom: Region::Center,
            },
        };
        let mut body = col().flex_1().min_w_0().gap(px(6.)).child(
            col()
                .items_start()
                .child(self.choice("clip-center", "Centro", Framing::CenterCrop, cx))
                .child(
                    self.choice("clip-follow", "Seguir una capa", follow, cx)
                        .disabled(first.is_none()),
                )
                .child(self.choice("clip-stacked", "Dos regiones", stacked, cx)),
        );
        match &draft.framing {
            Framing::CenterCrop => {}
            Framing::FollowLayer { .. } => {
                body = body.child(label("Capa", p.secondary)).child(
                    row()
                        .flex_wrap()
                        .gap(px(2.))
                        .children(layers.into_iter().enumerate().map(|(i, (layer_id, name))| {
                            let framing = Framing::FollowLayer { layer_id };
                            self.choice(("clip-layer", i), name, framing, cx)
                        })),
                );
            }
            Framing::Stacked { top, bottom } => {
                let mut regions = vec![
                    ("Todo".to_owned(), Region::Full),
                    ("Centro".to_owned(), Region::Center),
                ];
                regions.extend(
                    layers
                        .into_iter()
                        .map(|(layer_id, name)| (name, Region::Layer { layer_id })),
                );
                for (title, id, upper) in [
                    ("Arriba", "clip-top", true),
                    ("Abajo", "clip-bottom", false),
                ] {
                    let options = regions.iter().enumerate().map(|(i, (name, region))| {
                        let framing = Framing::Stacked {
                            top: if upper { region } else { top }.clone(),
                            bottom: if upper { bottom } else { region }.clone(),
                        };
                        self.choice((id, i), name.clone(), framing, cx)
                    });
                    let options: Vec<_> = options.collect();
                    body = body
                        .child(label(title, p.secondary))
                        .child(row().flex_wrap().gap(px(2.)).children(options));
                }
            }
        }
        body
    }
    fn trim_controls(&self, span: &Span, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let trim = span.trim;
        let edge = |title: &'static str, id: &'static str, value: u64, start: bool| {
            let steps = [
                ("−10 s", -10_000_i64),
                ("−1 s", -1000),
                ("+1 s", 1000),
                ("+10 s", 10_000),
            ];
            row()
                .gap(px(2.))
                .child(label(title, p.secondary).w(px(44.)))
                .child(label(clock(value), p.ink).w(px(64.)))
                .children(steps.into_iter().enumerate().map(|(i, (text, step))| {
                    quiet((id, i), text).on_click(cx.listener(move |v, _, _, cx| {
                        let Some(trim) = v
                            .clips_ui
                            .draft
                            .as_ref()
                            .and_then(|d| Some(d.span.as_ref()?.trim))
                        else {
                            return;
                        };
                        let moved = |at: u64| at.saturating_add_signed(step).min(trim.duration);
                        let (from, to) = if start {
                            (moved(trim.start), trim.end)
                        } else {
                            (trim.start, moved(trim.end))
                        };
                        v.trim_clip(from, to, true, cx);
                    }))
                }))
        };
        col()
            .gap(px(6.))
            // Room for half a thumb at each end of the track.
            .child(
                div().px(px(8.)).child(
                    Slider::new(&span.slider).accessibility_label("Inicio y final del clip"),
                ),
            )
            .child(edge("Inicio", "clip-start", trim.start, true))
            .child(edge("Final", "clip-end", trim.end, false))
            .child(label(
                format!(
                    "Dura {} de {} · máximo {}",
                    clock(trim.end - trim.start),
                    clock(trim.duration),
                    clock(MAX_MS)
                ),
                p.muted,
            ))
    }
    /// Takes the place of the list while a clip is being prepared.
    pub(super) fn clip_editor(&self, cx: &mut Context<Self>) -> Option<Div> {
        let p = Palette::new(self.dark);
        let draft = self.clips_ui.draft.as_ref()?;
        let closing = self.recordings_closing();
        let still = self.production.clips().still();
        let failure = still
            .as_ref()
            .and_then(|s| s.error.as_ref())
            .map(|error| label(failure_text(error.code), p.warn));
        let waiting = still.is_some_and(|s| s.phase == ClipPhase::Running);
        let vertical = draft.span.as_ref().is_some_and(|span| span.vertical);
        let options = if vertical {
            col().flex_1().min_w_0().child(label(
                "Esta grabación ya es 9:16: el clip solo se recorta en el tiempo.",
                p.secondary,
            ))
        } else {
            self.framing_choices(draft, cx)
        };
        let id = draft.recording_id.clone();
        let (framing, quick) = (draft.framing.clone(), draft.framing.clone());
        let range = draft
            .span
            .as_ref()
            .map(|span| (span.trim.start, span.trim.end));
        Some(
            col()
                .gap(px(10.))
                .child(
                    row()
                        .child(
                            quiet("clip-back", "")
                                .icon(IconName::ArrowLeft)
                                .tooltip("Volver a las grabaciones")
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.clips_ui.draft = None;
                                    v.drop_clip_picture(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            label("Crear clip vertical", p.ink)
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        // In the first row, because the panel scrolls.
                        .child(
                            control("clip-create", "Crear clip")
                                .primary()
                                .disabled(closing || range.is_none())
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    let Some((start, end)) = range else {
                                        return;
                                    };
                                    let command = ClipCommand::CreateClip {
                                        recording_id: id.clone(),
                                        framing: framing.clone(),
                                        start_ms: Some(start),
                                        end_ms: Some(end),
                                    };
                                    let result = v.command(Command::Clip(command), "UI", cx);
                                    if result["ok"] == true {
                                        v.clips_ui.draft = None;
                                        v.drop_clip_picture(cx);
                                        v.message =
                                            "Creando el clip. Puedes seguir produciendo.".into();
                                    }
                                })),
                        ),
                )
                .child(label(draft.recording_id.clone(), p.muted).truncate())
                .children(failure)
                .child(
                    row()
                        .items_start()
                        .gap(px(14.))
                        .child(
                            div()
                                .flex_none()
                                .w(px(144.))
                                .h(px(256.))
                                .rounded(px(6.))
                                .overflow_hidden()
                                .bg(p.stage)
                                .children(self.clips_ui.picture.clone().map(|picture| {
                                    img(picture).size_full().object_fit(ObjectFit::Contain)
                                })),
                        )
                        .child(options),
                )
                .children(draft.span.as_ref().map(|span| self.trim_controls(span, cx)))
                .when(waiting, |d| {
                    d.child(label("Preparando la vista previa…", p.muted))
                })
                .child(row().when(!vertical, |d| {
                    d.child(
                        self.action(
                            "clip-quick",
                            "Usar en Crear clip rápido",
                            Command::Clip(ClipCommand::SetClipFraming { framing: quick }),
                            cx,
                        )
                        .tooltip("Guarda este encuadre para el botón de la barra y su atajo")
                        .disabled(closing || draft.framing == *self.production.clip_framing()),
                    )
                }))
                .child(label(
                    "MP4 de 1080 × 1920 junto a la grabación. Motive no lo publica.",
                    p.muted,
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui exports its own `test` attribute.
    use super::{MAX_MS, Trim, clock};
    #[test]
    fn moving_one_edge_keeps_an_acceptable_clip_and_is_remembered() {
        let mut trim = Trim::new(600_000, 570_000, 600_000);
        trim.ask(300_000, 600_000);
        assert_eq!((trim.start, trim.end), (300_000, 480_000));
        // The control still reports the end it drew; that edge did not move.
        trim.ask(310_000, 600_000);
        assert_eq!((trim.start, trim.end), (310_000, 480_000));
        assert!(trim.at_start);
        trim.ask(310_000, 200_000);
        assert_eq!((trim.start, trim.end), (199_000, 200_000));
        // Releasing the button reports the same values again.
        trim.ask(310_000, 200_000);
        assert_eq!(trim.picture_at(), 199_900);
        let mut short = Trim::new(700, 0, 700);
        short.ask(500, 700);
        assert_eq!((short.start, short.end), (0, 700));
    }
    #[test]
    fn times_are_readable() {
        assert_eq!(clock(0), "0:00.0");
        assert_eq!(clock(65_340), "1:05.3");
        assert_eq!(clock(MAX_MS), "3:00.0");
    }
}
