//! "Filtros" section of the layer inspector. The typed chain lives in
//! Production; this module only owns the control entities of the filter being
//! edited and sends `FilterCommand`s, so UI, CLI and MCP share one validation.
use super::*;
use crate::core::{
    data_dir,
    filters::{
        BackdropSource, BundledBackground, BundledLut, Filter, FilterCommand, FilterKind,
        FilterSettings, KeyColor, LutSource, MAX_FILTERS_PER_SOURCE, MaskMode, Sampling,
        ScaleTarget, SegmentationQuality, limits,
    },
    overlays::{
        OverlayCommand,
        assets::{Asset, AssetCatalog, AssetKind, AssetStatus, StagedImport},
    },
};
use gpui_kit::component::{
    Sizable,
    color_picker::{ColorPickerEvent, ColorPickerState},
    input::Input,
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
};

/// A drag sends at most this often; the last value is always sent.
const LIVE_INTERVAL: Duration = Duration::from_millis(70);
const SWATCHES: [u32; 8] = [
    0x00ff00, 0x0000ff, 0xff00ff, 0xff0000, 0xffffff, 0x808080, 0x000000, 0xffb547,
];

#[derive(Default)]
pub(super) struct FiltersUi {
    /// Source shown by the open layer inspector.
    source: Option<String>,
    selected: Option<String>,
    adding: bool,
    controls: Option<Controls>,
    /// Managed assets offered to LUT and mask filters, read when first needed.
    assets: Vec<Asset>,
    assets_loaded: bool,
    choosing: bool,
    import: Option<Import>,
    queued: Option<Edit>,
    last_send: Option<Instant>,
    flush_scheduled: bool,
    /// Native filter state (registered kinds, source sizes) of one revision.
    runtime: Value,
    runtime_revision: Option<u64>,
    /// Debug builds only, see `inspect_on_launch`.
    inspect: Option<bool>,
    virtual_background: virtual_background::Ui,
}
#[path = "virtual_background.rs"]
mod virtual_background;
struct Controls {
    signature: String,
    numbers: Vec<Number>,
    colors: Vec<ColorControl>,
}
struct Number {
    field: Field,
    slider: Entity<SliderState>,
    dragging: bool,
}
struct ColorControl {
    pointer: &'static str,
    title: &'static str,
    picker: Entity<ColorPickerState>,
}
/// One value of one filter, addressed by JSON pointer into its typed settings.
struct Edit {
    source_id: String,
    filter_id: String,
    pointer: &'static str,
    value: Value,
}
struct Import {
    operation: u64,
    _staged: StagedImport,
    source_id: String,
    filter_id: String,
}
#[derive(Clone, Copy)]
struct Field {
    pointer: &'static str,
    label: &'static str,
    range: (f32, f32),
    step: f32,
    unit: &'static str,
}
impl Field {
    fn integer(&self) -> bool {
        self.step >= 1.
    }
    fn json(&self, value: f32) -> Value {
        if self.integer() {
            Value::from(value.round() as i64)
        } else {
            Value::from((f64::from(value) * 1000.).round() / 1000.)
        }
    }
    fn text(&self, value: f64) -> String {
        if self.integer() {
            format!("{value:.0}{}", self.unit)
        } else {
            format!("{value:.2}{}", self.unit)
        }
    }
}
fn span<T: Into<f64> + Copy>((min, max): (T, T)) -> (f32, f32) {
    (min.into() as f32, max.into() as f32)
}
/// Sliders of one filter, in the order they are shown. `extent` is the larger
/// side of the source, which keeps pixel sliders usable; the full limits stay
/// reachable from CLI and MCP and are validated in the core either way.
fn fields(settings: &FilterSettings, extent: f32) -> Vec<Field> {
    use limits::*;
    let f = |pointer, label, range, step, unit| Field {
        pointer,
        label,
        range,
        step,
        unit,
    };
    let key = |fields: &mut Vec<Field>| {
        fields.extend([
            f("/opacity", "Opacidad", UNIT, 0.01, ""),
            f("/contrast", "Contraste", KEY_CONTRAST, 0.01, ""),
            f("/brightness", "Brillo", SIGNED_UNIT, 0.01, ""),
            f("/gamma", "Gamma", SIGNED_UNIT, 0.01, ""),
        ])
    };
    let edge = (
        (-extent).max(CROP_EDGE.0 as f32),
        extent.min(CROP_EDGE.1 as f32),
    );
    let size = (0., (extent * 2.).min(CROP_SIZE.1 as f32));
    match settings {
        FilterSettings::ChromaKey { .. } => {
            let mut all = vec![
                f("/similarity", "Similitud", span(KEY), 1., ""),
                f("/smoothness", "Suavidad", span(KEY), 1., ""),
                f("/spill", "Reducción de derrame", span(KEY), 1., ""),
            ];
            key(&mut all);
            all
        }
        FilterSettings::ColorKey { .. } => {
            let mut all = vec![
                f("/similarity", "Similitud", span(KEY), 1., ""),
                f("/smoothness", "Suavidad", span(KEY), 1., ""),
            ];
            key(&mut all);
            all
        }
        FilterSettings::LumaKey { .. } => vec![
            f("/luma_max", "Luma máxima", UNIT, 0.01, ""),
            f("/luma_max_smooth", "Suavizado máximo", UNIT, 0.01, ""),
            f("/luma_min", "Luma mínima", UNIT, 0.01, ""),
            f("/luma_min_smooth", "Suavizado mínimo", UNIT, 0.01, ""),
        ],
        FilterSettings::Crop { relative: true, .. } => vec![
            f("/left", "Izquierda", edge, 1., " px"),
            f("/top", "Arriba", edge, 1., " px"),
            f("/right", "Derecha", edge, 1., " px"),
            f("/bottom", "Abajo", edge, 1., " px"),
        ],
        FilterSettings::Crop { .. } => vec![
            f("/left", "X", edge, 1., " px"),
            f("/top", "Y", edge, 1., " px"),
            f("/width", "Ancho", size, 1., " px"),
            f("/height", "Alto", size, 1., " px"),
        ],
        FilterSettings::ColorCorrection { .. } => vec![
            f("/gamma", "Gamma", GAMMA, 0.01, ""),
            f("/contrast", "Contraste", CONTRAST, 0.01, ""),
            f("/brightness", "Brillo", SIGNED_UNIT, 0.01, ""),
            f("/saturation", "Saturación", SATURATION, 0.01, ""),
            f("/hue_shift", "Tono", HUE, 1., "°"),
            f("/opacity", "Opacidad", UNIT, 0.01, ""),
        ],
        FilterSettings::Lut { .. } => vec![f("/amount", "Intensidad", UNIT, 0.01, "")],
        FilterSettings::ImageMask { .. } => vec![f("/opacity", "Opacidad", UNIT, 0.01, "")],
        FilterSettings::Sharpen { .. } => vec![f("/sharpness", "Nitidez", UNIT, 0.01, "")],
        FilterSettings::Scroll {
            limit_width,
            limit_height,
            ..
        } => {
            let limit = (SCROLL_LIMIT.0 as f32, size.1.max(16.));
            let mut all = vec![
                f(
                    "/speed_x",
                    "Velocidad horizontal",
                    SCROLL_SPEED,
                    1.,
                    " px/s",
                ),
                f("/speed_y", "Velocidad vertical", SCROLL_SPEED, 1., " px/s"),
            ];
            if limit_width.is_some() {
                all.push(f("/limit_width", "Ancho visible", limit, 1., " px"));
            }
            if limit_height.is_some() {
                all.push(f("/limit_height", "Alto visible", limit, 1., " px"));
            }
            all
        }
        FilterSettings::Scale { target, .. } => match target {
            ScaleTarget::Canvas => vec![],
            ScaleTarget::Size { .. } => vec![
                f("/target/width", "Ancho", span(SCALE_SIZE), 1., " px"),
                f("/target/height", "Alto", span(SCALE_SIZE), 1., " px"),
            ],
            ScaleTarget::AspectRatio { .. } => vec![
                f("/target/width", "Proporción · ancho", span(ASPECT), 1., ""),
                f("/target/height", "Proporción · alto", span(ASPECT), 1., ""),
            ],
        },
        FilterSettings::RenderDelay { .. } => {
            vec![f("/delay_ms", "Retardo", span(DELAY_MS), 1., " ms")]
        }
        FilterSettings::Blur { .. } => vec![f("/radius", "Radio", BLUR_RADIUS, 0.5, " px")],
        FilterSettings::PersonSegmentation { .. } => vec![
            f("/edge_softness", "Suavizado del borde", UNIT, 0.01, ""),
            f("/edge_shift", "Ajuste del borde", EDGE_SHIFT, 0.01, ""),
            f(
                "/background_blur",
                "Desenfoque del fondo real",
                BLUR_RADIUS,
                0.5,
                " px",
            ),
        ],
        FilterSettings::Backdrop { .. } => vec![],
    }
}
fn color_fields(settings: &FilterSettings) -> Vec<(&'static str, &'static str)> {
    match settings {
        FilterSettings::ChromaKey {
            key: KeyColor::Custom,
            ..
        }
        | FilterSettings::ColorKey {
            key: KeyColor::Custom,
            ..
        } => vec![("/key_color", "Color clave")],
        FilterSettings::ColorCorrection { .. } => vec![
            ("/color_multiply", "Multiplicar color"),
            ("/color_add", "Sumar color"),
        ],
        FilterSettings::ImageMask { .. } => vec![("/color", "Color")],
        FilterSettings::Backdrop {
            background: BackdropSource::Color { .. },
        } => vec![("/background/color", "Color de fondo")],
        _ => vec![],
    }
}
fn rgb_of(color: Hsla) -> u32 {
    let c = color.to_rgb();
    let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
    channel(c.r) << 16 | channel(c.g) << 8 | channel(c.b)
}
fn asset_label(asset: &Asset) -> String {
    let short: String = asset.sha256.chars().take(6).collect();
    match asset.kind {
        AssetKind::Lut if asset.height == 3 => format!(".cube {0}³ · {short}", asset.width),
        AssetKind::Lut => format!(".cube 1D {} · {short}", asset.width),
        AssetKind::Video => format!("Vídeo {}×{} · {short}", asset.width, asset.height),
        _ => format!("PNG {}×{} · {short}", asset.width, asset.height),
    }
}
fn is_lut(asset: &Asset) -> bool {
    asset.kind == AssetKind::Lut
        || (asset.kind == AssetKind::Image && asset.width == 512 && asset.height == 512)
}
/// Which managed assets a filter can use.
#[derive(Clone, Copy, PartialEq)]
enum Wanted {
    Lut,
    Mask,
    Backdrop,
}
impl Wanted {
    fn admits(self, asset: &Asset) -> bool {
        match self {
            Self::Lut => is_lut(asset),
            Self::Mask => asset.kind == AssetKind::Image,
            Self::Backdrop => matches!(asset.kind, AssetKind::Image | AssetKind::Video),
        }
    }
}
fn wrap() -> Div {
    div().flex().flex_wrap().gap(px(4.))
}

type Target = (String, String);

impl Studio {
    /// Source of the layer shown by the inspector. The active scene is tried
    /// first, then the others, so the section also follows an inspector that
    /// shows a scene which is not on program.
    fn layer_source(&self) -> Option<String> {
        let graph = self.production.graph();
        let layer = self.selected_layer.as_ref()?;
        let active = graph.scene(&graph.active_scene).ok();
        active
            .into_iter()
            .chain(graph.scenes.iter())
            .flat_map(|scene| scene.layers.iter())
            .find(|l| &l.id == layer)
            .map(|l| l.source_id.clone())
    }
    fn chain(&self, source_id: &str) -> &[Filter] {
        self.production
            .graph()
            .sources
            .iter()
            .find(|s| s.id == source_id)
            .map(|s| s.filters.as_slice())
            .unwrap_or_default()
    }
    fn filter_command(&mut self, command: FilterCommand, cx: &mut Context<Self>) -> Value {
        self.command(Command::Filter(command), "UI", cx)
    }
    fn filter_modify(
        &mut self,
        (source_id, filter_id): &Target,
        change: impl FnOnce(&mut FilterSettings),
        cx: &mut Context<Self>,
    ) {
        self.flush_filter_edit(cx);
        let Some(mut settings) = self
            .chain(source_id)
            .iter()
            .find(|f| &f.id == filter_id)
            .map(|f| f.settings.clone())
        else {
            return;
        };
        change(&mut settings);
        self.filter_command(
            FilterCommand::UpdateVideoFilter {
                source_id: source_id.clone(),
                filter_id: filter_id.clone(),
                settings,
            },
            cx,
        );
    }
    /// Latest value of a control being dragged. Sends now when the last send
    /// is old enough or the gesture ended; otherwise one trailing send follows.
    fn queue_filter_edit(&mut self, edit: Edit, finished: bool, cx: &mut Context<Self>) {
        if self.filters_ui.queued.as_ref().is_some_and(|queued| {
            queued.pointer != edit.pointer || queued.filter_id != edit.filter_id
        }) {
            self.flush_filter_edit(cx);
        }
        self.filters_ui.queued = Some(edit);
        if finished
            || self
                .filters_ui
                .last_send
                .is_none_or(|at| at.elapsed() >= LIVE_INTERVAL)
        {
            self.flush_filter_edit(cx);
        } else if !self.filters_ui.flush_scheduled {
            self.filters_ui.flush_scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LIVE_INTERVAL).await;
                let _ = this.update(cx, |view, cx| {
                    view.filters_ui.flush_scheduled = false;
                    view.flush_filter_edit(cx);
                });
            })
            .detach();
        }
    }
    fn flush_filter_edit(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.filters_ui.queued.take() else {
            return;
        };
        self.filters_ui.last_send = Some(Instant::now());
        let Some(filter) = self
            .chain(&edit.source_id)
            .iter()
            .find(|f| f.id == edit.filter_id)
        else {
            return;
        };
        let mut json = serde_json::to_value(&filter.settings).unwrap_or_default();
        let Some(slot) = json.pointer_mut(edit.pointer) else {
            return;
        };
        *slot = edit.value;
        // Out-of-range or inconsistent values are rejected by the core, whose
        // message is shown; the control then returns to the stored value.
        if let Ok(settings) = serde_json::from_value::<FilterSettings>(json)
            && settings != filter.settings
        {
            self.filter_command(
                FilterCommand::UpdateVideoFilter {
                    source_id: edit.source_id,
                    filter_id: edit.filter_id,
                    settings,
                },
                cx,
            );
        }
    }
    fn add_filter(&mut self, source_id: &str, kind: FilterKind, cx: &mut Context<Self>) {
        let result = self.filter_command(
            FilterCommand::AddVideoFilter {
                source_id: source_id.to_owned(),
                kind,
            },
            cx,
        );
        if let Some(id) = result["result"]["filter_id"].as_str() {
            self.filters_ui.selected = Some(id.to_owned());
            self.filters_ui.adding = false;
        }
    }
    fn refresh_filter_assets(&mut self) {
        // The tolerant inventory: one damaged object must not empty the picker.
        let listed = self
            .production
            .apply(Command::Overlay(OverlayCommand::AssetInventory), "UI");
        self.filters_ui.assets =
            serde_json::from_value::<Vec<AssetStatus>>(listed["result"]["assets"].clone())
                .unwrap_or_default()
                .into_iter()
                .filter(|status| status.error.is_none())
                .map(|status| status.asset)
                .collect();
    }
    /// File picker → private inbox → the same sanitising import as the creative
    /// library. The new asset is assigned to the filter that asked for it.
    fn import_filter_asset(&mut self, target: Target, cx: &mut Context<Self>) {
        if self.filters_ui.choosing || self.filters_ui.import.is_some() {
            return;
        }
        self.filters_ui.choosing = true;
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Importar para el filtro".into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match selection.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.pop(),
                Ok(Ok(None)) => None,
                _ => {
                    let _ = this.update(cx, |v, cx| {
                        v.filters_ui.choosing = false;
                        v.message = "ASSET_SELECTION_UNAVAILABLE".into();
                        cx.notify();
                    });
                    return;
                }
            };
            let Some(path) = path else {
                let _ = this.update(cx, |v, cx| {
                    v.filters_ui.choosing = false;
                    cx.notify();
                });
                return;
            };
            let staged = cx
                .background_executor()
                .spawn(async move { AssetCatalog::new(data_dir())?.stage_selected_file(&path) })
                .await;
            let started = this.update(cx, |v, cx| {
                v.filters_ui.choosing = false;
                match staged {
                    Ok(staged) => {
                        let r = v.command(
                            Command::Overlay(OverlayCommand::ImportAsset {
                                file_name: staged.file_name().into(),
                            }),
                            "UI",
                            cx,
                        );
                        if let Some(operation) = r["result"]["import"]["operation_id"].as_u64() {
                            v.message = format!("Validando el archivo · importación {operation}…");
                            v.filters_ui.import = Some(Import {
                                operation,
                                _staged: staged,
                                source_id: target.0,
                                filter_id: target.1,
                            });
                        }
                    }
                    Err(error) => v.message = error.to_string(),
                }
                cx.notify();
                v.filters_ui.import.is_some()
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if !matches!(this.update(cx, |v, cx| v.poll_filter_import(cx)), Ok(false)) {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }
    /// True once the pending import reached a final state.
    fn poll_filter_import(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(import) = &self.filters_ui.import else {
            return true;
        };
        let status = self.production.overlay_status();
        let job = &status["import"];
        if job["operation_id"] == import.operation && job["phase"] == "running" {
            return false;
        }
        let import = self.filters_ui.import.take().unwrap();
        let asset = (job["operation_id"] == import.operation && job["phase"] == "completed")
            .then(|| serde_json::from_value::<Asset>(job["asset"].clone()).ok())
            .flatten();
        self.refresh_filter_assets();
        let target = (import.source_id, import.filter_id);
        let kind = self
            .chain(&target.0)
            .iter()
            .find(|f| f.id == target.1)
            .map(|f| f.settings.kind());
        match (asset, kind) {
            (Some(asset), Some(FilterKind::Lut)) if is_lut(&asset) => {
                self.filter_modify(
                    &target,
                    |s| {
                        if let FilterSettings::Lut { lut, .. } = s {
                            *lut = LutSource::Asset { asset_id: asset.id }
                        }
                    },
                    cx,
                );
            }
            (Some(asset), Some(FilterKind::ImageMask)) if asset.kind == AssetKind::Image => {
                self.filter_modify(
                    &target,
                    |s| {
                        if let FilterSettings::ImageMask { asset_id, .. } = s {
                            *asset_id = Some(asset.id)
                        }
                    },
                    cx,
                );
            }
            (Some(asset), Some(FilterKind::Backdrop)) if Wanted::Backdrop.admits(&asset) => {
                self.filter_modify(
                    &target,
                    |s| {
                        if let FilterSettings::Backdrop { background } = s {
                            *background = BackdropSource::Asset { asset_id: asset.id }
                        }
                    },
                    cx,
                );
            }
            (Some(_), Some(FilterKind::Lut)) => {
                self.message =
                    "El archivo se importó, pero no es un LUT: usa .cube o un PNG de 512 × 512."
                        .into();
            }
            (Some(_), Some(_)) => {
                self.message =
                    "El archivo se importó, pero este filtro necesita una imagen.".into();
            }
            (Some(_), None) => {}
            (None, _) => {
                self.message = format!(
                    "Importación {}: {}",
                    import.operation,
                    job["error"]["code"]
                        .as_str()
                        .unwrap_or("ASSET_IMPORT_FAILED")
                );
            }
        }
        cx.notify();
        true
    }

    /// Visual checks without synthetic input events. A debug build started
    /// with `MOTIVE_UI_FILTERS` opens the inspector of the first layer on its
    /// first frame and keeps the last filter of the chain expanded. The value
    /// is a JSON list of kinds or complete settings to add first, through the
    /// same typed commands as the buttons; `1` adds nothing. Release builds
    /// ignore the variable.
    fn inspect_on_launch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Wanted {
            Kind(FilterKind),
            Settings(FilterSettings),
        }
        if !cfg!(debug_assertions) || self.filters_ui.inspect.is_some() {
            return;
        }
        let wanted = std::env::var("MOTIVE_UI_FILTERS").ok();
        self.filters_ui.inspect = Some(wanted.is_some());
        let graph = self.production.graph();
        let first = graph
            .scene(&graph.active_scene)
            .ok()
            .and_then(|scene| scene.layers.first())
            .map(|layer| (layer.id.clone(), layer.source_id.clone()));
        let (Some(wanted), Some((layer, source_id))) = (wanted, first) else {
            return;
        };
        for wanted in serde_json::from_str::<Vec<Wanted>>(&wanted).unwrap_or_default() {
            let (kind, settings) = match wanted {
                Wanted::Kind(kind) => (kind, None),
                Wanted::Settings(settings) => (settings.kind(), Some(settings)),
            };
            let added = self.filter_command(
                FilterCommand::AddVideoFilter {
                    source_id: source_id.clone(),
                    kind,
                },
                cx,
            );
            if let (Some(filter_id), Some(settings)) =
                (added["result"]["filter_id"].as_str(), settings)
            {
                self.filter_command(
                    FilterCommand::UpdateVideoFilter {
                        source_id: source_id.clone(),
                        filter_id: filter_id.to_owned(),
                        settings,
                    },
                    cx,
                );
            }
        }
        self.selected_layer = Some(layer);
        self.panel = Some(Panel::Layer);
        self.prepare_forms(w, cx);
        self.prepare_overlay_inspector(w, cx);
    }
    /// Keeps one set of control entities for the filter being edited and
    /// mirrors the stored values into controls that are not being dragged.
    pub(super) fn sync_filter_controls(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.inspect_on_launch(w, cx);
        let source = (self.panel == Some(Panel::Layer))
            .then(|| self.layer_source())
            .flatten();
        if source != self.filters_ui.source {
            self.flush_filter_edit(cx);
            self.filters_ui.source = source.clone();
            self.filters_ui.selected = None;
            self.filters_ui.adding = false;
            self.filters_ui.runtime_revision = None;
            self.filters_ui.assets_loaded = false;
        }
        if source.is_some() && self.filters_ui.runtime_revision != Some(self.production.revision) {
            self.filters_ui.runtime = self.production.engine.video_filter_state();
            self.filters_ui.runtime_revision = Some(self.production.revision);
        }
        self.sync_virtual_background(source.as_deref(), w, cx);
        if self.filters_ui.inspect == Some(true)
            && let Some(source_id) = &source
        {
            self.filters_ui.selected = self.chain(source_id).last().map(|f| f.id.clone());
            self.filters_ui.adding = self.filters_ui.selected.is_none();
        }
        let filter = source.as_ref().and_then(|source_id| {
            let selected = self.filters_ui.selected.as_ref()?;
            self.chain(source_id)
                .iter()
                .find(|f| &f.id == selected)
                .cloned()
        });
        let (Some(source_id), Some(filter)) = (source, filter) else {
            self.filters_ui.selected = None;
            self.filters_ui.controls = None;
            return;
        };
        if !self.filters_ui.assets_loaded
            && matches!(
                filter.settings,
                FilterSettings::Lut { .. }
                    | FilterSettings::ImageMask { .. }
                    | FilterSettings::Backdrop { .. }
            )
        {
            self.refresh_filter_assets();
            self.filters_ui.assets_loaded = true;
        }
        let extent = self.filters_ui.runtime["sources"]
            .as_array()
            .and_then(|sources| sources.iter().find(|s| s["id"] == source_id.as_str()))
            .map(|s| {
                s["base_width"]
                    .as_f64()
                    .unwrap_or(0.)
                    .max(s["base_height"].as_f64().unwrap_or(0.))
            })
            .filter(|extent| *extent >= 16.)
            .unwrap_or(1920.) as f32;
        let json = serde_json::to_value(&filter.settings).unwrap_or_default();
        let number_fields = fields(&filter.settings, extent);
        let colors = color_fields(&filter.settings);
        let signature = format!(
            "{}|{extent}|{}|{}",
            filter.id,
            number_fields
                .iter()
                .map(|f| f.pointer)
                .collect::<Vec<_>>()
                .join(","),
            colors.iter().map(|c| c.0).collect::<Vec<_>>().join(",")
        );
        if self
            .filters_ui
            .controls
            .as_ref()
            .is_none_or(|c| c.signature != signature)
        {
            let target: Target = (source_id.clone(), filter.id.clone());
            let numbers = number_fields
                .into_iter()
                .map(|field| {
                    let value = json
                        .pointer(field.pointer)
                        .and_then(Value::as_f64)
                        .unwrap_or(0.) as f32;
                    // A stored value outside the comfortable range stays reachable.
                    let (min, max) = (field.range.0.min(value), field.range.1.max(value));
                    let slider = cx.new(|_| {
                        SliderState::new()
                            .min(min)
                            .max(max)
                            .step(field.step)
                            .default_value(value)
                    });
                    let target = target.clone();
                    cx.subscribe_in(&slider, w, move |v, _, event, _, cx| {
                        let (value, finished) = match event {
                            SliderEvent::Change(value) => (value.start(), false),
                            SliderEvent::Release(value) => (value.start(), true),
                        };
                        if let Some(number) = v.filters_ui.controls.as_mut().and_then(|c| {
                            c.numbers
                                .iter_mut()
                                .find(|n| n.field.pointer == field.pointer)
                        }) {
                            number.dragging = !finished;
                        }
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
            let colors = colors
                .into_iter()
                .map(|(pointer, title)| {
                    let picker = cx.new(|cx| ColorPickerState::new(w, cx));
                    let target = target.clone();
                    cx.subscribe_in(&picker, w, move |v, _, event, _, cx| {
                        let ColorPickerEvent::Change(Some(color)) = event else {
                            return;
                        };
                        v.queue_filter_edit(
                            Edit {
                                source_id: target.0.clone(),
                                filter_id: target.1.clone(),
                                pointer,
                                value: Value::from(rgb_of(*color)),
                            },
                            false,
                            cx,
                        );
                    })
                    .detach();
                    ColorControl {
                        pointer,
                        title,
                        picker,
                    }
                })
                .collect();
            self.filters_ui.controls = Some(Controls {
                signature,
                numbers,
                colors,
            });
        }
        let queued = self.filters_ui.queued.as_ref().map(|edit| edit.pointer);
        let controls = self.filters_ui.controls.as_ref().unwrap();
        for number in &controls.numbers {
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
        for color in &controls.colors {
            let Some(stored) = json.pointer(color.pointer).and_then(Value::as_u64) else {
                continue;
            };
            let shown = color.picker.read(cx).value().map(rgb_of);
            if queued != Some(color.pointer) && shown != Some(stored as u32) {
                color.picker.update(cx, |picker, cx| {
                    picker.set_value(Hsla::from(rgb(stored as u32)), w, cx)
                });
            }
        }
    }

    fn sends(&self, button: Button, command: FilterCommand, cx: &mut Context<Self>) -> Button {
        button.on_click(cx.listener(move |v, _, _, cx| {
            v.filter_command(command.clone(), cx);
        }))
    }
    /// A button that rewrites one aspect of the selected filter's settings.
    fn setter(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        selected: bool,
        target: &Target,
        change: impl Fn(&mut FilterSettings) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        let target = target.clone();
        quiet(id, text)
            .selected(selected)
            .on_click(cx.listener(move |v, _, _, cx| v.filter_modify(&target, &change, cx)))
    }
    fn toggle(
        &self,
        id: impl Into<ElementId>,
        text: &'static str,
        checked: bool,
        target: &Target,
        change: impl Fn(&mut FilterSettings, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Switch {
        let target = target.clone();
        Switch::new(id)
            .checked(checked)
            .label(text)
            .small()
            .on_click(cx.listener(move |v, on: &bool, _, cx| {
                let on = *on;
                v.filter_modify(&target, |s| change(s, on), cx)
            }))
    }
    fn asset_choices(
        &self,
        target: &Target,
        current: Option<&str>,
        wanted: Wanted,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = &self.filters_ui;
        let candidates: Vec<&Asset> = ui.assets.iter().filter(|a| wanted.admits(a)).collect();
        let busy = ui.choosing || ui.import.is_some();
        let import_target = target.clone();
        wrap()
            .children(candidates.into_iter().enumerate().map(|(i, asset)| {
                let id = asset.id.clone();
                self.setter(
                    ("filter-asset", i),
                    asset_label(asset),
                    current == Some(asset.id.as_str()),
                    target,
                    move |s| match s {
                        FilterSettings::Lut { lut, .. } => {
                            *lut = LutSource::Asset {
                                asset_id: id.clone(),
                            }
                        }
                        FilterSettings::ImageMask { asset_id, .. } => *asset_id = Some(id.clone()),
                        FilterSettings::Backdrop { background } => {
                            *background = BackdropSource::Asset {
                                asset_id: id.clone(),
                            }
                        }
                        _ => {}
                    },
                    cx,
                )
            }))
            .child(
                quiet(
                    "filter-import",
                    if busy {
                        "Importando…"
                    } else {
                        match wanted {
                            Wanted::Lut => "Importar .cube o PNG 512 × 512…",
                            Wanted::Mask => "Importar imagen…",
                            Wanted::Backdrop => "Importar imagen o vídeo…",
                        }
                    },
                )
                .icon(IconName::FolderOpen)
                .disabled(busy)
                .on_click(
                    cx.listener(move |v, _, _, cx| {
                        v.import_filter_asset(import_target.clone(), cx)
                    }),
                ),
            )
            .text_color(p.ink)
    }
    /// Choices that are not sliders: modes, sources and switches of one kind.
    fn filter_choices(
        &self,
        target: &Target,
        settings: &FilterSettings,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut content = col().gap(px(8.));
        match settings {
            FilterSettings::ChromaKey { key, .. } | FilterSettings::ColorKey { key, .. } => {
                let chroma = matches!(settings, FilterSettings::ChromaKey { .. });
                let keys = [
                    (KeyColor::Green, "Verde"),
                    (KeyColor::Blue, "Azul"),
                    (KeyColor::Red, "Rojo"),
                    (KeyColor::Magenta, "Magenta"),
                    (KeyColor::Custom, "Personalizado"),
                ];
                content = content.child(
                    wrap().children(
                        keys.into_iter()
                            .filter(|(k, _)| !(chroma && *k == KeyColor::Red))
                            .enumerate()
                            .map(|(i, (k, text))| {
                                self.setter(
                                    ("filter-key", i),
                                    text,
                                    *key == k,
                                    target,
                                    move |s| {
                                        if let FilterSettings::ChromaKey { key, .. }
                                        | FilterSettings::ColorKey { key, .. } = s
                                        {
                                            *key = k
                                        }
                                    },
                                    cx,
                                )
                            }),
                    ),
                );
            }
            FilterSettings::Crop { relative, .. } => {
                content = content.child(
                    wrap().children(
                        [(true, "Recortar bordes"), (false, "Posición y tamaño")]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (mode, text))| {
                                self.setter(
                                    ("filter-crop", i),
                                    text,
                                    *relative == mode,
                                    target,
                                    move |s| {
                                        if let FilterSettings::Crop { relative, .. } = s {
                                            *relative = mode
                                        }
                                    },
                                    cx,
                                )
                            }),
                    ),
                );
                if *relative {
                    content = content.child(label("Los valores negativos añaden margen.", p.muted));
                }
            }
            FilterSettings::Lut {
                lut,
                passthrough_alpha,
                ..
            } => {
                let bundled = match lut {
                    LutSource::Bundled { name } => Some(*name),
                    LutSource::Asset { .. } => None,
                };
                let asset = match lut {
                    LutSource::Asset { asset_id } => Some(asset_id.as_str()),
                    LutSource::Bundled { .. } => None,
                };
                content = content
                    .child(label("LUT incluidos", p.secondary))
                    .child(wrap().children(BundledLut::ALL.into_iter().enumerate().map(
                        |(i, name)| {
                            self.setter(
                                ("filter-lut", i),
                                name.label(),
                                bundled == Some(name),
                                target,
                                move |s| {
                                    if let FilterSettings::Lut { lut, .. } = s {
                                        *lut = LutSource::Bundled { name }
                                    }
                                },
                                cx,
                            )
                        },
                    )))
                    .child(label("LUT importados", p.secondary))
                    .child(self.asset_choices(target, asset, Wanted::Lut, p, cx))
                    .child(self.toggle(
                        "filter-lut-alpha",
                        "Conservar la transparencia de la fuente",
                        *passthrough_alpha,
                        target,
                        |s, on| {
                            if let FilterSettings::Lut {
                                passthrough_alpha, ..
                            } = s
                            {
                                *passthrough_alpha = on
                            }
                        },
                        cx,
                    ));
            }
            FilterSettings::ImageMask {
                mode,
                asset_id,
                stretch,
                ..
            } => {
                content = content
                    .child(wrap().children(MaskMode::ALL.into_iter().enumerate().map(
                        |(i, value)| {
                            self.setter(
                                ("filter-mask-mode", i),
                                value.label(),
                                *mode == value,
                                target,
                                move |s| {
                                    if let FilterSettings::ImageMask { mode, .. } = s {
                                        *mode = value
                                    }
                                },
                                cx,
                            )
                        },
                    )))
                    .child(label(
                        if asset_id.is_some() {
                            "Imagen de máscara"
                        } else {
                            "Imagen de máscara · elige una para que el filtro actúe"
                        },
                        p.secondary,
                    ))
                    .child(self.asset_choices(target, asset_id.as_deref(), Wanted::Mask, p, cx))
                    .child(self.toggle(
                        "filter-mask-stretch",
                        "Estirar la imagen a la fuente",
                        *stretch,
                        target,
                        |s, on| {
                            if let FilterSettings::ImageMask { stretch, .. } = s {
                                *stretch = on
                            }
                        },
                        cx,
                    ));
            }
            FilterSettings::Scroll {
                limit_width,
                limit_height,
                looping,
                ..
            } => {
                content = content
                    .child(self.toggle(
                        "filter-scroll-loop",
                        "Repetir en bucle",
                        *looping,
                        target,
                        |s, on| {
                            if let FilterSettings::Scroll { looping, .. } = s {
                                *looping = on
                            }
                        },
                        cx,
                    ))
                    .child(self.toggle(
                        "filter-scroll-width",
                        "Limitar el ancho visible",
                        limit_width.is_some(),
                        target,
                        |s, on| {
                            if let FilterSettings::Scroll { limit_width, .. } = s {
                                *limit_width = on.then_some(640)
                            }
                        },
                        cx,
                    ))
                    .child(self.toggle(
                        "filter-scroll-height",
                        "Limitar el alto visible",
                        limit_height.is_some(),
                        target,
                        |s, on| {
                            if let FilterSettings::Scroll { limit_height, .. } = s {
                                *limit_height = on.then_some(360)
                            }
                        },
                        cx,
                    ));
            }
            FilterSettings::Scale {
                target: scale,
                sampling,
                undistort,
            } => {
                let modes = [
                    (ScaleTarget::Canvas, "Lienzo"),
                    (
                        ScaleTarget::Size {
                            width: 1280,
                            height: 720,
                        },
                        "Tamaño",
                    ),
                    (
                        ScaleTarget::AspectRatio {
                            width: 16,
                            height: 9,
                        },
                        "Relación de aspecto",
                    ),
                ];
                content = content
                    .child(wrap().children(modes.into_iter().enumerate().map(
                        |(i, (mode, text))| {
                            self.setter(
                                ("filter-scale-mode", i),
                                text,
                                std::mem::discriminant(scale) == std::mem::discriminant(&mode),
                                target,
                                move |s| {
                                    if let FilterSettings::Scale { target, .. } = s
                                        && std::mem::discriminant(target)
                                            != std::mem::discriminant(&mode)
                                    {
                                        *target = mode
                                    }
                                },
                                cx,
                            )
                        },
                    )))
                    .child(label("Muestreo", p.secondary))
                    .child(wrap().children(Sampling::ALL.into_iter().enumerate().map(
                        |(i, value)| {
                            self.setter(
                                ("filter-sampling", i),
                                value.label(),
                                *sampling == value,
                                target,
                                move |s| {
                                    if let FilterSettings::Scale { sampling, .. } = s {
                                        *sampling = value
                                    }
                                },
                                cx,
                            )
                        },
                    )))
                    .child(self.toggle(
                        "filter-undistort",
                        "Compensar la distorsión al ensanchar",
                        *undistort,
                        target,
                        |s, on| {
                            if let FilterSettings::Scale { undistort, .. } = s {
                                *undistort = on
                            }
                        },
                        cx,
                    ))
                    .child(label(
                        "La capa encaja el tamaño declarado dentro de su caja.",
                        p.muted,
                    ));
            }
            FilterSettings::RenderDelay { .. } => {
                content = content.child(label(
                    "La imagen queda en negro mientras se llena el retardo.",
                    p.muted,
                ));
            }
            FilterSettings::PersonSegmentation { quality, .. } => {
                content = content
                    .child(label("Calidad del recorte", p.secondary))
                    .child(wrap().children(SegmentationQuality::ALL.into_iter().enumerate().map(
                        |(i, value)| {
                            self.setter(
                                ("filter-segmentation-quality", i),
                                value.label(),
                                *quality == value,
                                target,
                                move |s| {
                                    if let FilterSettings::PersonSegmentation { quality, .. } = s {
                                        *quality = value
                                    }
                                },
                                cx,
                            )
                        },
                    )))
                    .child(label(
                        "Apple Vision recorta a la persona en este Mac. Con desenfoque 0 el fondo queda transparente.",
                        p.muted,
                    ));
            }
            FilterSettings::Backdrop { background } => {
                let bundled = match background {
                    BackdropSource::Bundled { name } => Some(*name),
                    _ => None,
                };
                let asset = match background {
                    BackdropSource::Asset { asset_id } => Some(asset_id.as_str()),
                    _ => None,
                };
                content = content
                    .child(
                        wrap()
                            .child(self.setter(
                                "filter-backdrop-color",
                                "Color",
                                matches!(background, BackdropSource::Color { .. }),
                                target,
                                |s| {
                                    if let FilterSettings::Backdrop { background } = s
                                        && !matches!(background, BackdropSource::Color { .. })
                                    {
                                        *background = BackdropSource::Color { color: 0x1b2838 }
                                    }
                                },
                                cx,
                            ))
                            .children(BundledBackground::ALL.into_iter().enumerate().map(
                                |(i, name)| {
                                    self.setter(
                                        ("filter-backdrop-bundled", i),
                                        name.label(),
                                        bundled == Some(name),
                                        target,
                                        move |s| {
                                            if let FilterSettings::Backdrop { background } = s {
                                                *background = BackdropSource::Bundled { name }
                                            }
                                        },
                                        cx,
                                    )
                                },
                            )),
                    )
                    .child(label("Imágenes y vídeos importados", p.secondary))
                    .child(self.asset_choices(target, asset, Wanted::Backdrop, p, cx))
                    .child(label(
                        "El fondo cubre toda la fuente y se dibuja detrás de lo que dejan los filtros anteriores.",
                        p.muted,
                    ));
            }
            _ => {}
        }
        content
    }
    fn filter_panel(
        &self,
        target: &Target,
        filter: &Filter,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let json = serde_json::to_value(&filter.settings).unwrap_or_default();
        let panel = col()
            .gap(px(8.))
            .pl(px(10.))
            .border_l_2()
            .border_color(p.line)
            .child(self.filter_choices(target, &filter.settings, p, cx));
        let Some(controls) = self
            .filters_ui
            .controls
            .as_ref()
            .filter(|c| c.signature.starts_with(&format!("{}|", filter.id)))
        else {
            return panel;
        };
        let mut colors = Vec::new();
        for color in &controls.colors {
            let state = color.picker.read(cx);
            let shown = state.value().unwrap_or_else(|| Hsla::from(rgb(0x000000)));
            let sliders = state.sliders();
            let picker = color.picker.clone();
            colors.push(
                col()
                    .gap(px(4.))
                    .child(label(color.title, p.secondary))
                    .child(
                        row()
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(28.))
                                    .rounded(px(metrics::CONTROL_RADIUS))
                                    .border_1()
                                    .border_color(p.line)
                                    .bg(shown),
                            )
                            .child(
                                Input::new(state.hex_input())
                                    .aria_label(color.title)
                                    .small()
                                    .w(px(104.)),
                            )
                            .child(
                                wrap()
                                    .flex_1()
                                    .children(SWATCHES.into_iter().enumerate().map(
                                        |(i, swatch)| {
                                            let picker = picker.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "filter-swatch-{}-{i}",
                                                    color.pointer
                                                )))
                                                .size(px(18.))
                                                .rounded(px(4.))
                                                .border_1()
                                                .border_color(p.line)
                                                .bg(rgb(swatch))
                                                .cursor_pointer()
                                                .on_click(move |_, w, cx| {
                                                    picker.update(cx, |state, cx| {
                                                        state.update_color(
                                                            Hsla::from(rgb(swatch)),
                                                            w,
                                                            cx,
                                                        )
                                                    })
                                                })
                                        },
                                    )),
                            ),
                    )
                    .children(
                        [
                            ("Tono", sliders.hue()),
                            ("Saturación", sliders.saturation()),
                            ("Luminosidad", sliders.lightness()),
                        ]
                        .map(|(name, slider)| {
                            row()
                                .child(label(name, p.muted).w(px(84.)).flex_none())
                                .child(
                                    Slider::new(slider)
                                        .accessibility_label(format!("{} · {name}", color.title))
                                        .tab_stop(true)
                                        .flex_1(),
                                )
                        }),
                    ),
            );
        }
        let mut numbers = Vec::new();
        for number in &controls.numbers {
            let stored = json
                .pointer(number.field.pointer)
                .and_then(Value::as_f64)
                .unwrap_or(0.);
            numbers.push(
                col()
                    .gap(px(2.))
                    .child(
                        row()
                            .child(label(number.field.label, p.secondary).flex_1())
                            .child(label(number.field.text(stored), p.muted)),
                    )
                    .child(
                        Slider::new(&number.slider)
                            .accessibility_label(number.field.label)
                            .tab_stop(true)
                            .w_full(),
                    ),
            );
        }
        // A key starts with its colour; tints follow the main sliders.
        if matches!(
            filter.settings,
            FilterSettings::ChromaKey { .. } | FilterSettings::ColorKey { .. }
        ) {
            panel.children(colors).children(numbers)
        } else {
            panel.children(numbers).children(colors)
        }
    }
    /// The chain of one source: order, enable, add, remove and the settings
    /// of the selected filter. Edits are allowed while outputs are active.
    pub(super) fn filters_section(&self, source_id: &str, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let chain = self.chain(source_id);
        let ui = &self.filters_ui;
        let registered = &ui.runtime["registered"];
        let full = chain.len() >= MAX_FILTERS_PER_SOURCE;
        let mut section = property_group("Filtros", p).child(
            row()
                .child(
                    label(
                        if chain.is_empty() {
                            "Sin filtros en esta fuente.".to_owned()
                        } else {
                            format!(
                                "{} de {MAX_FILTERS_PER_SOURCE} · se aplican de arriba abajo",
                                chain.len()
                            )
                        },
                        p.muted,
                    )
                    .flex_1(),
                )
                .child(
                    quiet("filter-add", "Añadir filtro")
                        .icon(IconName::Plus)
                        .selected(ui.adding)
                        .disabled(full)
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.filters_ui.adding = !v.filters_ui.adding;
                            cx.notify();
                        })),
                ),
        );
        if ui.adding && !full {
            section = section.child(wrap().children(FilterKind::ALL.into_iter().enumerate().map(
                |(i, kind)| {
                    let source_id = source_id.to_owned();
                    quiet(("filter-kind", i), kind.label())
                        .disabled(registered[kind.native_id()] != true)
                        .on_click(
                            cx.listener(move |v, _, _, cx| v.add_filter(&source_id, kind, cx)),
                        )
                },
            )));
        }
        for (index, filter) in chain.iter().enumerate() {
            let target: Target = (source_id.to_owned(), filter.id.clone());
            let selected = ui.selected.as_deref() == Some(filter.id.as_str());
            let moved = |index: usize| FilterCommand::MoveVideoFilter {
                source_id: target.0.clone(),
                filter_id: target.1.clone(),
                index: index as u32,
            };
            let (enable, open) = (target.clone(), filter.id.clone());
            section = section.child(
                row()
                    .gap(px(4.))
                    .child(
                        Switch::new(("filter-enabled", index))
                            .checked(filter.enabled)
                            .small()
                            .tooltip(if filter.enabled {
                                "Desactivar filtro"
                            } else {
                                "Activar filtro"
                            })
                            .on_click(cx.listener(move |v, on: &bool, _, cx| {
                                v.filter_command(
                                    FilterCommand::SetVideoFilterEnabled {
                                        source_id: enable.0.clone(),
                                        filter_id: enable.1.clone(),
                                        enabled: *on,
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            quiet(("filter-open", index), filter.settings.kind().label())
                                .selected(selected)
                                .tooltip(if selected {
                                    "Ocultar ajustes"
                                } else {
                                    "Mostrar ajustes"
                                })
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.flush_filter_edit(cx);
                                    v.filters_ui.selected = (v.filters_ui.selected.as_deref()
                                        != Some(open.as_str()))
                                    .then(|| open.clone());
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(
                        self.sends(
                            quiet(("filter-up", index), "")
                                .icon(IconName::ChevronUp)
                                .tooltip("Aplicar antes")
                                .disabled(index == 0),
                            moved(index.saturating_sub(1)),
                            cx,
                        ),
                    )
                    .child(
                        self.sends(
                            quiet(("filter-down", index), "")
                                .icon(IconName::ChevronDown)
                                .tooltip("Aplicar después")
                                .disabled(index + 1 == chain.len()),
                            moved(index + 1),
                            cx,
                        ),
                    )
                    .child(
                        self.sends(
                            quiet(("filter-remove", index), "")
                                .icon(IconName::X)
                                .tooltip("Quitar filtro"),
                            FilterCommand::RemoveVideoFilter {
                                source_id: target.0.clone(),
                                filter_id: target.1.clone(),
                            },
                            cx,
                        ),
                    ),
            );
            if selected {
                section = section.child(self.filter_panel(&target, filter, p, cx));
            }
        }
        section
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the glob would also bring GPUI's own `test` attribute.
    use super::{Field, color_fields, fields, rgb_of};
    use crate::core::filters::{FilterKind, FilterSettings};
    use gpui_kit::{Hsla, rgb};
    use serde_json::{Value, json};

    /// The control tables cannot be clicked in a test, so they are checked
    /// against the typed model: every slider and colour edits a field that
    /// exists, and both ends of every slider are values the core accepts.
    #[test]
    fn every_control_edits_a_real_field_within_the_core_limits() {
        let mut variants: Vec<FilterSettings> =
            FilterKind::ALL.into_iter().map(|k| k.defaults()).collect();
        let extra = json!([
            {"kind":"chroma_key","key":"custom","key_color":2146368,"similarity":400,
             "smoothness":80,"spill":100,"opacity":1.0,"contrast":0.0,"brightness":0.0,"gamma":0.0},
            {"kind":"color_key","key":"custom","key_color":16744192,"similarity":80,
             "smoothness":50,"opacity":1.0,"contrast":0.0,"brightness":0.0,"gamma":0.0},
            {"kind":"crop","relative":false,"left":0,"top":0,"right":0,"bottom":0,
             "width":640,"height":360},
            {"kind":"scroll","speed_x":0.0,"speed_y":0.0,"limit_width":640,"limit_height":360,
             "looping":true},
            {"kind":"scale","target":{"mode":"size","width":1280,"height":720},
             "sampling":"lanczos","undistort":false},
            {"kind":"scale","target":{"mode":"aspect_ratio","width":16,"height":9},
             "sampling":"area","undistort":true}
        ]);
        variants.extend(serde_json::from_value::<Vec<FilterSettings>>(extra).unwrap());
        let mut sliders = 0;
        for settings in &variants {
            let stored = serde_json::to_value(settings).unwrap();
            for extent in [16., 960., 1920., 8192.] {
                for field in fields(settings, extent) {
                    sliders += 1;
                    let context = format!("{:?} {}", settings.kind(), field.pointer);
                    assert!(
                        field.range.0 < field.range.1 && field.step > 0.,
                        "{context}"
                    );
                    assert!(
                        stored
                            .pointer(field.pointer)
                            .and_then(Value::as_f64)
                            .is_some(),
                        "{context}"
                    );
                    for end in [field.range.0, field.range.1] {
                        let mut edited = stored.clone();
                        *edited.pointer_mut(field.pointer).unwrap() = field.json(end);
                        let typed = serde_json::from_value::<FilterSettings>(edited)
                            .unwrap_or_else(|e| panic!("{context} at {end}: {e}"));
                        assert_eq!(typed.kind(), settings.kind());
                        typed
                            .validate()
                            .unwrap_or_else(|e| panic!("{context} at {end}: {e}"));
                    }
                }
            }
            for (pointer, _) in color_fields(settings) {
                let mut edited = stored.clone();
                assert!(stored.pointer(pointer).and_then(Value::as_u64).is_some());
                *edited.pointer_mut(pointer).unwrap() =
                    Value::from(rgb_of(Hsla::from(rgb(0x20c040))));
                let typed = serde_json::from_value::<FilterSettings>(edited).unwrap();
                typed.validate().unwrap();
            }
        }
        assert!(sliders > 100);
        // Keys show their colour editor only for a custom key.
        assert!(color_fields(&FilterKind::ChromaKey.defaults()).is_empty());
        assert_eq!(color_fields(&variants[FilterKind::ALL.len()]).len(), 1);
        assert_eq!(
            color_fields(&FilterKind::ColorCorrection.defaults()).len(),
            2
        );
    }

    #[test]
    fn colours_and_numbers_are_written_as_the_model_expects() {
        assert_eq!(rgb_of(Hsla::from(rgb(0x20c040))), 0x20c040);
        assert_eq!(rgb_of(Hsla::from(rgb(0xffffff))), 0xffffff);
        assert_eq!(rgb_of(Hsla::from(rgb(0x000000))), 0);
        let integer = Field {
            pointer: "/similarity",
            label: "",
            range: (1., 1000.),
            step: 1.,
            unit: "",
        };
        assert_eq!(integer.json(419.6), json!(420));
        assert_eq!(integer.text(420.), "420");
        let fraction = Field {
            step: 0.01,
            unit: " px",
            ..integer
        };
        assert_eq!(fraction.json(0.3333), json!(0.333));
        assert_eq!(fraction.text(0.5), "0.50 px");
    }
}
