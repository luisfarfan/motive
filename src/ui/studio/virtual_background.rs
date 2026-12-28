//! «Fondo virtual» of the layer inspector: one switch, two modes, a background
//! picker and the few sliders that matter. It owns no state of the feature:
//! what it shows is derived from the filter chain and every click is the same
//! typed command CLI and MCP send, so «Filtros» below always agrees with it.
use super::*;
use crate::core::filters::virtual_background::{
    self as feature, Background, Mode, VirtualBackgroundCommand, backgrounds,
};
use std::path::PathBuf;

/// Sliders of the keyer shown here; the rest stay in «Filtros».
const GREEN_SCREEN: [&str; 3] = ["/similarity", "/smoothness", "/spill"];
const SEGMENTATION: [&str; 2] = ["/edge_softness", "/edge_shift"];
const BLUR: &str = "/background_blur";
const COLORS: [(&str, u32); 5] = [
    ("Blanco", 0xffffff),
    ("Gris", 0x2b2f36),
    ("Negro", 0x000000),
    ("Azul", 0x1f4e79),
    ("Mint", 0x33e8b5),
];
const TILE: (f32, f32) = (88., 50.);

#[derive(Default)]
pub(in crate::ui::studio) struct Ui {
    sliders: Option<Sliders>,
    /// Generated backgrounds, written to the private data directory on first use.
    bundled: Vec<(BundledBackground, PathBuf)>,
    /// Verified paths of the imported images, for their thumbnails.
    images: Vec<(String, PathBuf)>,
    listed: Option<(String, usize)>,
    /// Debug builds only, see `inspect_virtual_background`.
    inspected: bool,
}
struct Sliders {
    signature: String,
    numbers: Vec<Number>,
}

/// Pointers into the keyer's settings that get a slider for this state.
fn slider_pointers(mode: &Mode, background: &Background) -> Vec<&'static str> {
    match mode {
        Mode::GreenScreen { .. } => GREEN_SCREEN.to_vec(),
        Mode::Segmentation { .. } => {
            let mut all = SEGMENTATION.to_vec();
            if matches!(background, Background::Blur { .. }) {
                all.push(BLUR);
            }
            all
        }
    }
}
fn set(source_id: &str, mode: Mode, background: Background) -> FilterCommand {
    FilterCommand::VirtualBackground(VirtualBackgroundCommand::SetVirtualBackground {
        source_id: source_id.to_owned(),
        mode,
        background,
    })
}

impl Studio {
    fn virtual_background_source(&self, source_id: &str) -> bool {
        self.production
            .graph()
            .sources
            .iter()
            .any(|s| s.id == source_id && feature::supports(s))
    }
    /// Called with the source of the open inspector on every frame: keeps the
    /// thumbnails and one slider entity per shown value.
    pub(in crate::ui::studio) fn sync_virtual_background(
        &mut self,
        source: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inspect_virtual_background(w, cx);
        let Some(source_id) = source.filter(|id| self.virtual_background_source(id)) else {
            self.filters_ui.virtual_background.sliders = None;
            return;
        };
        if self.filters_ui.virtual_background.bundled.is_empty() {
            self.filters_ui.virtual_background.bundled = BundledBackground::ALL
                .into_iter()
                .filter_map(|name| Some((name, backgrounds::ensure(name).ok()?)))
                .collect();
        }
        let listed = &self.filters_ui.virtual_background.listed;
        if listed.as_ref().is_none_or(|(id, _)| id != source_id) {
            self.refresh_filter_assets();
            self.filters_ui.assets_loaded = true;
        }
        let count = self.filters_ui.assets.len();
        if self.filters_ui.virtual_background.listed != Some((source_id.to_owned(), count)) {
            // Resolving verifies the object, so it happens once per inventory.
            let catalog = AssetCatalog::new(data_dir()).ok();
            self.filters_ui.virtual_background.images = self
                .filters_ui
                .assets
                .iter()
                .filter(|asset| asset.kind == AssetKind::Image)
                .filter_map(|asset| {
                    Some((asset.id.clone(), catalog.as_ref()?.resolve(&asset.id).ok()?))
                })
                .collect();
            self.filters_ui.virtual_background.listed = Some((source_id.to_owned(), count));
        }
        let chain = self.chain(source_id);
        let Some(state) = feature::state(chain).filter(|state| state.enabled) else {
            self.filters_ui.virtual_background.sliders = None;
            return;
        };
        let Some(keyer) = chain.iter().find(|f| f.id == state.keyer_filter_id).cloned() else {
            return;
        };
        let json = serde_json::to_value(&keyer.settings).unwrap_or_default();
        let wanted = slider_pointers(&state.mode, &state.background);
        let shown: Vec<Field> = fields(&keyer.settings, 1920.)
            .into_iter()
            .filter(|field| wanted.contains(&field.pointer))
            .collect();
        let signature = format!("{source_id}|{}|{}", keyer.id, wanted.join(","));
        let ui = &self.filters_ui.virtual_background;
        if ui.sliders.as_ref().is_none_or(|s| s.signature != signature) {
            let target: Target = (source_id.to_owned(), keyer.id.clone());
            let numbers = shown
                .into_iter()
                .map(|field| {
                    let value = json
                        .pointer(field.pointer)
                        .and_then(Value::as_f64)
                        .unwrap_or(0.) as f32;
                    let slider = cx.new(|_| {
                        SliderState::new()
                            .min(field.range.0.min(value))
                            .max(field.range.1.max(value))
                            .step(field.step)
                            .default_value(value)
                    });
                    let target = target.clone();
                    cx.subscribe_in(&slider, w, move |v, _, event, _, cx| {
                        let (value, finished) = match event {
                            SliderEvent::Change(value) => (value.start(), false),
                            SliderEvent::Release(value) => (value.start(), true),
                        };
                        let sliders = v.filters_ui.virtual_background.sliders.as_mut();
                        if let Some(number) = sliders.and_then(|s| {
                            s.numbers
                                .iter_mut()
                                .find(|n| n.field.pointer == field.pointer)
                        }) {
                            number.dragging = !finished;
                        }
                        // The same throttled, typed edit as the sliders of «Filtros».
                        v.queue_filter_edit(
                            Edit {
                                source_id: target.0.clone(),
                                filter_id: target.1.clone(),
                                pointer: field.pointer,
                                value: field.json(value),
                            },
                            finished,
                            cx,
                        );
                    })
                    .detach();
                    Number {
                        field,
                        slider,
                        dragging: false,
                    }
                })
                .collect();
            self.filters_ui.virtual_background.sliders = Some(Sliders { signature, numbers });
        }
        let queued = self.filters_ui.queued.as_ref().map(|edit| edit.pointer);
        for number in &self
            .filters_ui
            .virtual_background
            .sliders
            .as_ref()
            .unwrap()
            .numbers
        {
            let Some(stored) = json.pointer(number.field.pointer).and_then(Value::as_f64) else {
                continue;
            };
            let shown = number.slider.read(cx).value().start();
            if !number.dragging
                && queued != Some(number.field.pointer)
                && (f64::from(shown) - stored).abs() > f64::from(number.field.step) / 2.
            {
                number
                    .slider
                    .update(cx, |s, cx| s.set_value(stored as f32, w, cx));
            }
        }
    }

    /// Visual checks without synthetic input events, like `MOTIVE_UI_FILTERS`:
    /// a debug build started with `MOTIVE_UI_VIRTUAL_BACKGROUND` opens, once,
    /// the inspector of the first layer of the active scene that can have a
    /// virtual background. Release builds ignore the variable.
    fn inspect_virtual_background(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !cfg!(debug_assertions)
            || self.filters_ui.virtual_background.inspected
            || std::env::var_os("MOTIVE_UI_VIRTUAL_BACKGROUND").is_none()
        {
            self.filters_ui.virtual_background.inspected = true;
            return;
        }
        let graph = self.production.graph();
        let layer = graph.scene(&graph.active_scene).ok().and_then(|scene| {
            scene
                .layers
                .iter()
                .find(|layer| self.virtual_background_source(&layer.source_id))
                .map(|layer| layer.id.clone())
        });
        if let Some(layer) = layer {
            self.filters_ui.virtual_background.inspected = true;
            self.selected_layer = Some(layer);
            self.panel = Some(Panel::Layer);
            // No overlay draft: the capture shows the layer's own properties,
            // as for a camera, instead of the creative inspector above them.
            self.prepare_forms(w, cx);
            cx.notify();
        }
    }
    fn virtual_background_apply(
        &mut self,
        source_id: &str,
        mode: Mode,
        background: Background,
        cx: &mut Context<Self>,
    ) -> Value {
        self.flush_filter_edit(cx);
        let result = self.filter_command(set(source_id, mode, background), cx);
        if result["ok"] == true && result["result"]["key_detection"]["detected"] == false {
            self.message = "No se encontró un fondo de un solo color en la imagen: se usa verde puro. Puedes elegir otro color en Filtros › Chroma key.".into();
            cx.notify();
        }
        result
    }
    fn chooses(
        &self,
        button: Button,
        source_id: &str,
        mode: &Mode,
        background: Background,
        cx: &mut Context<Self>,
    ) -> Button {
        let (source_id, mode) = (source_id.to_owned(), mode.clone());
        button.on_click(cx.listener(move |v, _, _, cx| {
            v.virtual_background_apply(&source_id, mode.clone(), background.clone(), cx);
        }))
    }
    /// One background of the picker: a thumbnail (or a flat colour) and its name.
    #[allow(clippy::too_many_arguments)]
    fn background_tile(
        &self,
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        picture: Option<PathBuf>,
        fill: Option<Hsla>,
        selected: bool,
        source_id: &str,
        mode: &Mode,
        background: Background,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (source_id, mode) = (source_id.to_owned(), mode.clone());
        col()
            .id(id)
            .gap(px(2.))
            .w(px(TILE.0))
            .cursor_pointer()
            .child(
                div()
                    .w(px(TILE.0))
                    .h(px(TILE.1))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_2()
                    .border_color(if selected { p.ink } else { p.line })
                    .when_some(fill, |d, fill| d.bg(fill))
                    .when_some(picture, |d, path| {
                        d.child(img(path).size_full().object_fit(ObjectFit::Cover))
                    }),
            )
            .child(label(name, if selected { p.ink } else { p.muted }))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.virtual_background_apply(&source_id, mode.clone(), background.clone(), cx);
            }))
    }

    /// `None` for sources where the feature makes no sense (text, shapes…).
    pub(in crate::ui::studio) fn virtual_background_section(
        &self,
        source_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.virtual_background_source(source_id) {
            return None;
        }
        let p = Palette::new(self.dark);
        let ui = &self.filters_ui.virtual_background;
        let chain = self.chain(source_id);
        let state = feature::state(chain);
        let active = state.as_ref().is_some_and(|s| s.enabled);
        let registered = &self.filters_ui.runtime["registered"];
        let segmentation = registered[FilterKind::PersonSegmentation.native_id()] == true;
        let (owner, previous) = (source_id.to_owned(), state.clone());
        let mut section = property_group("Fondo virtual", p).child(
            Switch::new("virtual-background-enabled")
                .checked(active)
                .label(if active {
                    "Activado"
                } else {
                    "Cambia lo que hay detrás de ti"
                })
                .small()
                .on_click(cx.listener(move |v, on: &bool, _, cx| {
                    if !*on {
                        v.flush_filter_edit(cx);
                        v.filter_command(
                            FilterCommand::VirtualBackground(
                                VirtualBackgroundCommand::ClearVirtualBackground {
                                    source_id: owner.clone(),
                                },
                            ),
                            cx,
                        );
                        return;
                    }
                    // A keyer that was only switched off comes back as it was.
                    let (mode, background) = match &previous {
                        Some(state) => (state.mode.clone(), state.background.clone()),
                        None => (
                            if segmentation {
                                Mode::segmentation()
                            } else {
                                Mode::green_screen()
                            },
                            Background::Bundled {
                                name: BundledBackground::Beach,
                            },
                        ),
                    };
                    v.virtual_background_apply(&owner, mode, background, cx);
                })),
        );
        let Some(state) = state.filter(|s| s.enabled) else {
            return Some(section);
        };
        let green = matches!(state.mode, Mode::GreenScreen { .. });
        // Blur needs the real background, which a chroma key has already removed.
        let kept = |background: &Background| match background {
            Background::Blur { .. } => Background::Bundled {
                name: BundledBackground::Beach,
            },
            other => other.clone(),
        };
        section = section.child(
            wrap()
                .child(
                    self.chooses(
                        quiet("virtual-background-segmentation", "Sin pantalla verde")
                            .selected(!green)
                            .disabled(!segmentation),
                        source_id,
                        &Mode::segmentation(),
                        state.background.clone(),
                        cx,
                    ),
                )
                .child(
                    self.chooses(
                        quiet("virtual-background-green", "Con pantalla verde").selected(green),
                        source_id,
                        &Mode::green_screen(),
                        kept(&state.background),
                        cx,
                    ),
                ),
        );
        let mode = &state.mode;
        let mut tiles: Vec<Stateful<Div>> = Vec::new();
        for (i, (name, path)) in ui.bundled.iter().enumerate() {
            let background = Background::Bundled { name: *name };
            tiles.push(self.background_tile(
                ("virtual-background-bundled", i),
                name.label(),
                Some(path.clone()),
                None,
                state.background == background,
                source_id,
                mode,
                background,
                p,
                cx,
            ));
        }
        let imported = self
            .filters_ui
            .assets
            .iter()
            .filter(|a| matches!(a.kind, AssetKind::Image | AssetKind::Video));
        for (i, asset) in imported.enumerate() {
            let background = Background::Asset {
                asset_id: asset.id.clone(),
            };
            let picture = ui
                .images
                .iter()
                .find(|(id, _)| id == &asset.id)
                .map(|(_, path)| path.clone());
            let video = asset.kind == AssetKind::Video;
            tiles.push(self.background_tile(
                ("virtual-background-asset", i),
                if video { "Vídeo" } else { "Imagen" },
                picture,
                video.then(|| Hsla::from(rgb(0x1b1f27))),
                state.background == background,
                source_id,
                mode,
                background,
                p,
                cx,
            ));
        }
        if !green {
            let radius = match state.background {
                Background::Blur { radius } => radius,
                _ => feature::DEFAULT_BLUR,
            };
            tiles.push(self.background_tile(
                "virtual-background-blur",
                "Desenfocar",
                None,
                Some(Hsla::from(rgb(0x6f7785)).opacity(0.5)),
                matches!(state.background, Background::Blur { .. }),
                source_id,
                mode,
                Background::Blur { radius },
                p,
                cx,
            ));
        }
        for (i, (name, color)) in COLORS.into_iter().enumerate() {
            let background = Background::Color { color };
            tiles.push(self.background_tile(
                ("virtual-background-color", i),
                name,
                None,
                Some(Hsla::from(rgb(color))),
                state.background == background,
                source_id,
                mode,
                background,
                p,
                cx,
            ));
        }
        tiles.push(self.background_tile(
            "virtual-background-none",
            "Sin fondo",
            None,
            None,
            state.background == Background::None,
            source_id,
            mode,
            Background::None,
            p,
            cx,
        ));
        let busy = self.filters_ui.choosing || self.filters_ui.import.is_some();
        let (owner, mode, backdrop) = (
            source_id.to_owned(),
            state.mode.clone(),
            state.backdrop_filter_id.clone().filter(|_| {
                !matches!(state.background, Background::None | Background::Blur { .. })
            }),
        );
        section = section
            .child(label("Fondo", p.secondary))
            .child(wrap().gap(px(6.)).children(tiles))
            .child(
                quiet(
                    "virtual-background-import",
                    if busy {
                        "Importando…"
                    } else {
                        "Usar mi imagen o vídeo…"
                    },
                )
                .icon(IconName::FolderOpen)
                .disabled(busy)
                .on_click(cx.listener(move |v, _, _, cx| {
                    // The import lands on the «Fondo» filter, so one must exist:
                    // the beach holds the place while the file is validated.
                    let filter_id = backdrop.clone().or_else(|| {
                        let placed = v.virtual_background_apply(
                            &owner,
                            mode.clone(),
                            Background::Bundled {
                                name: BundledBackground::Beach,
                            },
                            cx,
                        );
                        placed["result"]["virtual_background"]["backdrop_filter_id"]
                            .as_str()
                            .map(str::to_owned)
                    });
                    if let Some(filter_id) = filter_id {
                        v.import_filter_asset((owner.clone(), filter_id), cx);
                    }
                })),
            );
        match &state.mode {
            Mode::GreenScreen {
                key_color,
                similarity,
                smoothness,
                spill,
            } => {
                let again = Mode::GreenScreen {
                    key_color: None,
                    similarity: *similarity,
                    smoothness: *smoothness,
                    spill: *spill,
                };
                let color = key_color.unwrap_or(0x00ff00);
                section = section.child(
                    row()
                        .child(
                            div()
                                .flex_none()
                                .size(px(22.))
                                .rounded(px(metrics::CONTROL_RADIUS))
                                .border_1()
                                .border_color(p.line)
                                .bg(rgb(color)),
                        )
                        .child(label(format!("Color de la tela · #{color:06X}"), p.muted).flex_1())
                        .child(
                            self.chooses(
                                quiet("virtual-background-detect", "Detectar color")
                                    .tooltip("Toma el color del fondo de la imagen actual"),
                                source_id,
                                &again,
                                state.background.clone(),
                                cx,
                            ),
                        ),
                );
            }
            Mode::Segmentation {
                quality,
                edge_softness,
                edge_shift,
            } => {
                section = section
                    .child(wrap().children(SegmentationQuality::ALL.into_iter().enumerate().map(
                        |(i, value)| {
                            self.chooses(
                                quiet(("virtual-background-quality", i), value.label())
                                    .selected(*quality == value),
                                source_id,
                                &Mode::Segmentation {
                                    quality: value,
                                    edge_softness: *edge_softness,
                                    edge_shift: *edge_shift,
                                },
                                state.background.clone(),
                                cx,
                            )
                        },
                    )))
                    .child(label(
                        "Rápida gasta menos; Precisa recorta mejor el pelo y cuesta más.",
                        p.muted,
                    ));
            }
        }
        if let Some(sliders) = &ui.sliders {
            let keyer = chain.iter().find(|f| f.id == state.keyer_filter_id);
            let json = keyer
                .map(|f| serde_json::to_value(&f.settings).unwrap_or_default())
                .unwrap_or_default();
            section = section.children(sliders.numbers.iter().map(|number| {
                let stored = json
                    .pointer(number.field.pointer)
                    .and_then(Value::as_f64)
                    .unwrap_or(0.);
                col()
                    .gap(px(2.))
                    .child(
                        row()
                            .child(label(number.field.label, p.secondary).flex_1())
                            .child(label(number.field.text(stored), p.muted)),
                    )
                    .child(
                        Slider::new(&number.slider)
                            .accessibility_label(format!("Fondo virtual · {}", number.field.label))
                            .tab_stop(true)
                            .w_full(),
                    )
            }));
        }

        Some(section.child(label(
            "El fondo va pegado a la fuente: se mueve, se oculta y se anima con ella.",
            p.muted,
        )))
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the glob would also bring GPUI's own `test` attribute.
    use super::{
        BLUR, Background, GREEN_SCREEN, Mode, SEGMENTATION, fields, slider_pointers,
    };
    use crate::core::filters::{FilterKind, virtual_background::DEFAULT_BLUR};

    #[test]
    fn every_slider_of_the_control_is_a_real_field_of_its_keyer() {
        let blur = Background::Blur {
            radius: DEFAULT_BLUR,
        };
        for (kind, mode, background, expected) in [
            (
                FilterKind::ChromaKey,
                Mode::green_screen(),
                Background::None,
                GREEN_SCREEN.to_vec(),
            ),
            (
                FilterKind::PersonSegmentation,
                Mode::segmentation(),
                Background::None,
                SEGMENTATION.to_vec(),
            ),
            (
                FilterKind::PersonSegmentation,
                Mode::segmentation(),
                blur,
                [SEGMENTATION.as_slice(), &[BLUR]].concat(),
            ),
        ] {
            let wanted = slider_pointers(&mode, &background);
            assert_eq!(wanted, expected);
            let settings = kind.defaults();
            let known: Vec<_> = fields(&settings, 1920.)
                .into_iter()
                .map(|field| field.pointer)
                .collect();
            let json = serde_json::to_value(&settings).unwrap();
            for pointer in wanted {
                assert!(known.contains(&pointer), "{pointer} has no slider definition");
                assert!(json.pointer(pointer).is_some(), "{pointer} is not a setting");
            }
        }
    }
}
