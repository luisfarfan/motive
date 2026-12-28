//! Preview/Program presentation. Which scene is where belongs to Production.
use super::*;
use crate::core::studio_extras::StudioExtrasCommand as Extras;

#[derive(Default)]
pub(super) struct StudioView {
    frame: Option<Arc<RenderImage>>,
    sequence: u64,
}
fn command(command: Extras) -> Command {
    Command::StudioExtras(command)
}
impl Studio {
    /// Clicking a scene prepares it in studio mode and airs it otherwise.
    pub(in crate::ui::studio) fn choose_scene(&self, id: &str) -> Command {
        let scene_id = id.to_owned();
        if self.production.studio_mode_enabled() {
            command(Extras::SetPreviewScene { scene_id })
        } else {
            Command::SelectScene { scene_id }
        }
    }
    /// The image under the editor: always the scene being edited.
    pub(in crate::ui::studio) fn canvas_frame(&self) -> Option<Arc<RenderImage>> {
        self.scene_frame(!self.production.studio_mode_enabled())
    }
    pub(super) fn scene_frame(&self, program: bool) -> Option<Arc<RenderImage>> {
        if program {
            self.frame.clone()
        } else {
            self.studio_view.frame.clone()
        }
    }
    pub(super) fn refresh_studio_view(&mut self, cx: &mut Context<Self>) {
        if !self.production.studio_mode_enabled() {
            if let Some(old) = self.studio_view.frame.take() {
                cx.drop_image(old, None);
            }
            self.studio_view.sequence = 0;
            return;
        }
        let Some(frame) = self
            .production
            .engine
            .studio_preview_if_new(self.studio_view.sequence)
        else {
            return;
        };
        self.studio_view.sequence = frame.sequence;
        let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels)
            .expect("preview frame size");
        let next = Arc::new(RenderImage::new([image::Frame::new(buffer)]));
        if let Some(old) = self.studio_view.frame.replace(next) {
            cx.drop_image(old, None);
        }
    }
    pub(super) fn studio_mode_controls(&self, status: &Value, cx: &mut Context<Self>) -> Div {
        let enabled = self.production.studio_mode_enabled();
        let busy = matches!(
            status["transition"]["phase"].as_str(),
            Some("preparing" | "running")
        );
        let same = status["studio_mode"]["preview_scene"] == status["studio_mode"]["program_scene"];
        row()
            .ml(px(6.))
            .child(
                self.action(
                    "studio-mode",
                    "Modo estudio",
                    command(Extras::SetStudioMode { enabled: !enabled }),
                    cx,
                )
                .selected(enabled)
                .tooltip(if enabled {
                    "Volver a una sola vista; Programa no cambia"
                } else {
                    "Preparar escenas en Vista previa antes de llevarlas a Programa"
                }),
            )
            .when(enabled, |d| {
                d.child(
                    control("transition-preview", "Transición")
                        .icon(IconName::ArrowRight)
                        .disabled(busy || same)
                        .tooltip(if same {
                            "Elige otra escena en Vista previa"
                        } else {
                            "Llevar Vista previa a Programa con la transición configurada"
                        })
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.command(command(Extras::TransitionPreview), "UI", cx);
                        })),
                )
            })
    }
    /// One canvas, or the editable Preview beside a read-only Program.
    pub(super) fn stage_view(
        &self,
        canvas: (f32, f32),
        available: (f32, f32),
        live: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        if !self.production.studio_mode_enabled() {
            return div().child(self.canvas_view(canvas.0, canvas.1, cx));
        }
        let (muted, ink) = (rgb(0xa2a7b0), rgb(0xf1f2f4));
        let graph = self.production.graph();
        let name = |id: &str| graph.scene(id).map_or("—".into(), |s| s.name.clone());
        let caption = |title: &'static str, scene: String, color: Hsla| {
            row()
                .h(px(24.))
                .child(label(title, color).font_weight(FontWeight::SEMIBOLD))
                .child(label(scene, muted).truncate())
        };
        let gap = 20.;
        let aspect = canvas.0 / canvas.1;
        let w = ((available.0 - gap) / 2.).min((available.1 - 24.) * aspect);
        let h = w / aspect;
        row()
            .items_start()
            .gap(px(gap))
            .child(
                col()
                    .w(px(w))
                    .child(caption(
                        "Vista previa",
                        name(self.production.editing_scene()),
                        ink.into(),
                    ))
                    .child(self.canvas_view(w, h, cx)),
            )
            .child(
                col()
                    .w(px(w))
                    .child(caption(
                        "Programa",
                        name(&graph.active_scene),
                        if live { rgb(0xff5247) } else { ink }.into(),
                    ))
                    .child(
                        div()
                            .id("program-monitor")
                            .w(px(w))
                            .h(px(h))
                            .bg(rgb(0x0e0f12))
                            .children(
                                self.frame
                                    .clone()
                                    .map(|f| img(f).size_full().object_fit(ObjectFit::Contain)),
                            ),
                    ),
            )
    }
}
