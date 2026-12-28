//! «Fondo virtual» (H23): one simple control over the filter chain.
//!
//! The feature stores nothing of its own. A source has a virtual background
//! when its chain holds a *keyer* (the first `chroma_key` or
//! `person_segmentation` filter) and, optionally, a `backdrop` filter after
//! it. Turning the feature on, changing it or turning it off edits exactly
//! those filters, so «Filtros», `status`, project files and this control can
//! never disagree: they are the same data.
use super::*;
use crate::scene::{SourceKind, VisualSource};

pub mod backgrounds;
pub mod detect;
pub mod production;

/// Chroma key values the preset starts from: OBS' own defaults for a green screen.
pub const DEFAULT_SIMILARITY: u32 = 400;
pub const DEFAULT_SMOOTHNESS: u32 = 80;
pub const DEFAULT_SPILL: u32 = 100;
pub const DEFAULT_BLUR: f32 = 24.;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Mode {
    /// A real green (or any single-colour) backdrop, removed with Chroma Key.
    /// `key_color: null` samples the backdrop colour from the current frame.
    GreenScreen {
        key_color: Option<u32>,
        similarity: u32,
        smoothness: u32,
        spill: u32,
    },
    /// No backdrop: Apple Vision separates the person.
    Segmentation {
        quality: SegmentationQuality,
        edge_softness: f32,
        edge_shift: f32,
    },
}
impl Mode {
    pub fn green_screen() -> Self {
        Self::GreenScreen {
            key_color: None,
            similarity: DEFAULT_SIMILARITY,
            smoothness: DEFAULT_SMOOTHNESS,
            spill: DEFAULT_SPILL,
        }
    }
    pub fn segmentation() -> Self {
        Self::Segmentation {
            quality: SegmentationQuality::Balanced,
            edge_softness: 0.5,
            edge_shift: 0.,
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Background {
    /// Transparent: the layers below the source show through.
    None,
    Color {
        color: u32,
    },
    Bundled {
        name: BundledBackground,
    },
    /// Imported image or video from the asset store.
    Asset {
        asset_id: String,
    },
    /// The real background, blurred. Needs person segmentation: a chroma key
    /// has no real background left to blur.
    Blur {
        radius: f32,
    },
}
/// What the control shows for one source, derived from its chain.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct State {
    pub enabled: bool,
    pub mode: Mode,
    pub background: Background,
    pub keyer_filter_id: String,
    pub backdrop_filter_id: Option<String>,
}

fn is_keyer(filter: &Filter) -> bool {
    matches!(
        filter.settings,
        FilterSettings::ChromaKey { .. } | FilterSettings::PersonSegmentation { .. }
    )
}
/// Indices of the keyer and of the first backdrop after it.
fn slots(chain: &[Filter]) -> Option<(usize, Option<usize>)> {
    let keyer = chain.iter().position(is_keyer)?;
    let backdrop = chain[keyer + 1..]
        .iter()
        .position(|f| matches!(f.settings, FilterSettings::Backdrop { .. }))
        .map(|i| keyer + 1 + i);
    Some((keyer, backdrop))
}
/// Motive stores the colour OBS will key: a named key is its exact RGB value.
fn key_rgb(key: KeyColor, custom: u32) -> u32 {
    match key {
        KeyColor::Green => 0x00ff00,
        KeyColor::Blue => 0x0099ff,
        KeyColor::Magenta => 0xff00ff,
        KeyColor::Red => 0xff0000,
        KeyColor::Custom => custom,
    }
}
pub fn state(chain: &[Filter]) -> Option<State> {
    let (keyer, backdrop) = slots(chain)?;
    let mut blur = None;
    let mode = match &chain[keyer].settings {
        FilterSettings::ChromaKey {
            key,
            key_color,
            similarity,
            smoothness,
            spill,
            ..
        } => Mode::GreenScreen {
            key_color: Some(key_rgb(*key, *key_color)),
            similarity: *similarity,
            smoothness: *smoothness,
            spill: *spill,
        },
        FilterSettings::PersonSegmentation {
            quality,
            edge_softness,
            edge_shift,
            background_blur,
        } => {
            if *background_blur > 0. {
                blur = Some(*background_blur);
            }
            Mode::Segmentation {
                quality: *quality,
                edge_softness: *edge_softness,
                edge_shift: *edge_shift,
            }
        }
        _ => unreachable!("slots returns a keyer"),
    };
    let background = match (
        blur,
        backdrop
            .filter(|i| chain[*i].enabled)
            .map(|i| &chain[i].settings),
    ) {
        (Some(radius), _) => Background::Blur { radius },
        (None, Some(FilterSettings::Backdrop { background })) => match background {
            BackdropSource::Color { color } => Background::Color { color: *color },
            BackdropSource::Bundled { name } => Background::Bundled { name: *name },
            BackdropSource::Asset { asset_id } => Background::Asset {
                asset_id: asset_id.clone(),
            },
        },
        _ => Background::None,
    };
    Some(State {
        enabled: chain[keyer].enabled,
        mode,
        background,
        keyer_filter_id: chain[keyer].id.clone(),
        backdrop_filter_id: backdrop.map(|i| chain[i].id.clone()),
    })
}
/// Sources a person or a backdrop can appear in. Text, shapes and widgets are
/// generated graphics; the test pattern has nothing to separate.
pub fn supports(source: &VisualSource) -> bool {
    match &source.overlay {
        Some(definition) => matches!(
            definition,
            crate::core::overlays::Definition::Image { .. }
                | crate::core::overlays::Definition::Video { .. }
        ),
        None => matches!(
            source.spec,
            SourceKind::Camera { .. }
                | SourceKind::Window { .. }
                | SourceKind::Display { .. }
                | SourceKind::Application { .. }
        ),
    }
}
fn source_index(graph: &Graph, source_id: &str) -> anyhow::Result<usize> {
    let index = graph
        .sources
        .iter()
        .position(|s| s.id == source_id)
        .ok_or_else(|| anyhow::anyhow!("SOURCE_UNAVAILABLE"))?;
    anyhow::ensure!(
        supports(&graph.sources[index]),
        "VIRTUAL_BACKGROUND_UNSUPPORTED_SOURCE: use a camera, a capture, an image or a video"
    );
    Ok(index)
}
fn keyer_settings(
    mode: &Mode,
    background: &Background,
    previous: Option<&FilterSettings>,
) -> anyhow::Result<FilterSettings> {
    Ok(match mode {
        Mode::GreenScreen {
            key_color,
            similarity,
            smoothness,
            spill,
        } => {
            anyhow::ensure!(
                !matches!(background, Background::Blur { .. }),
                "VIRTUAL_BACKGROUND_BLUR_NEEDS_SEGMENTATION: a keyed backdrop has no real background to blur"
            );
            let key_color = key_color.ok_or_else(|| {
                anyhow::anyhow!("INVALID_ARGUMENT: key_color must be resolved before editing")
            })?;
            // Fine tuning done in «Filtros» (opacity, contrast…) survives the simple control.
            let (opacity, contrast, brightness, gamma) = match previous {
                Some(FilterSettings::ChromaKey {
                    opacity,
                    contrast,
                    brightness,
                    gamma,
                    ..
                }) => (*opacity, *contrast, *brightness, *gamma),
                _ => (1., 0., 0., 0.),
            };
            FilterSettings::ChromaKey {
                key: if key_color == 0x00ff00 {
                    KeyColor::Green
                } else {
                    KeyColor::Custom
                },
                key_color,
                similarity: *similarity,
                smoothness: *smoothness,
                spill: *spill,
                opacity,
                contrast,
                brightness,
                gamma,
            }
        }
        Mode::Segmentation {
            quality,
            edge_softness,
            edge_shift,
        } => FilterSettings::PersonSegmentation {
            quality: *quality,
            edge_softness: *edge_softness,
            edge_shift: *edge_shift,
            background_blur: match background {
                Background::Blur { radius } => {
                    anyhow::ensure!(
                        *radius > 0.,
                        "INVALID_FILTER_SETTINGS: blur radius must be above 0"
                    );
                    *radius
                }
                _ => 0.,
            },
        },
    })
}
fn backdrop_settings(background: &Background) -> Option<FilterSettings> {
    let background = match background {
        Background::None | Background::Blur { .. } => return None,
        Background::Color { color } => BackdropSource::Color { color: *color },
        Background::Bundled { name } => BackdropSource::Bundled { name: *name },
        Background::Asset { asset_id } => BackdropSource::Asset {
            asset_id: asset_id.clone(),
        },
    };
    Some(FilterSettings::Backdrop { background })
}
/// Pure edit: makes the chain of `source_id` express `mode` and `background`.
/// Existing filters keep their id and position; a keyer of the other kind is
/// replaced in place. Nothing changes on error.
pub fn apply(
    graph: &mut Graph,
    source_id: &str,
    mode: &Mode,
    background: &Background,
) -> anyhow::Result<()> {
    let source = source_index(graph, source_id)?;
    let mut chain = graph.sources[source].filters.clone();
    let found = slots(&chain);
    let previous = found.map(|(keyer, _)| &chain[keyer].settings);
    let keyer = keyer_settings(mode, background, previous)?;
    keyer.validate()?;
    let backdrop = backdrop_settings(background);
    if let Some(settings) = &backdrop {
        settings.validate()?;
    }
    let mut next_id = graph.next_id;
    let mut allocate = |graph: &Graph| loop {
        let id = format!("filter-{next_id}");
        next_id += 1;
        if !graph
            .sources
            .iter()
            .any(|s| s.filters.iter().any(|f| f.id == id))
        {
            return id;
        }
    };
    let keyer_index = match found {
        Some((index, _)) => {
            if chain[index].settings.kind() != keyer.kind() {
                chain[index].id = allocate(graph);
            }
            chain[index].settings = keyer;
            chain[index].enabled = true;
            index
        }
        None => {
            chain.push(Filter {
                id: allocate(graph),
                enabled: true,
                settings: keyer,
            });
            chain.len() - 1
        }
    };
    match (found.and_then(|(_, backdrop)| backdrop), backdrop) {
        (Some(index), Some(settings)) => {
            chain[index].settings = settings;
            chain[index].enabled = true;
        }
        (Some(index), None) => {
            chain.remove(index);
        }
        (None, Some(settings)) => chain.insert(
            keyer_index + 1,
            Filter {
                id: allocate(graph),
                enabled: true,
                settings,
            },
        ),
        (None, None) => {}
    }
    anyhow::ensure!(
        chain.len() <= MAX_FILTERS_PER_SOURCE,
        "FILTER_LIMIT: at most {MAX_FILTERS_PER_SOURCE} filters per source"
    );
    let mut proposed = graph.clone();
    proposed.next_id = next_id;
    proposed.sources[source].filters = chain;
    proposed.validate()?;
    *graph = proposed;
    Ok(())
}
/// Removes the keyer and its backdrop. Other filters are left alone.
pub fn clear(graph: &mut Graph, source_id: &str) -> anyhow::Result<()> {
    let chain = chain_mut(graph, source_id)?;
    let (keyer, backdrop) =
        slots(chain).ok_or_else(|| anyhow::anyhow!("VIRTUAL_BACKGROUND_INACTIVE"))?;
    if let Some(index) = backdrop {
        chain.remove(index);
    }
    chain.remove(keyer);
    graph.validate()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum VirtualBackgroundCommand {
    VirtualBackgroundCapabilities,
    VirtualBackground {
        source_id: String,
    },
    SetVirtualBackground {
        source_id: String,
        mode: Mode,
        background: Background,
    },
    ClearVirtualBackground {
        source_id: String,
    },
    DetectVirtualBackgroundKey {
        source_id: String,
    },
}
impl VirtualBackgroundCommand {
    pub fn query(&self) -> bool {
        matches!(
            self,
            Self::VirtualBackgroundCapabilities
                | Self::VirtualBackground { .. }
                | Self::DetectVirtualBackgroundKey { .. }
        )
    }
    pub fn source_id(&self) -> Option<&str> {
        match self {
            Self::VirtualBackgroundCapabilities => None,
            Self::VirtualBackground { source_id }
            | Self::SetVirtualBackground { source_id, .. }
            | Self::ClearVirtualBackground { source_id }
            | Self::DetectVirtualBackgroundKey { source_id } => Some(source_id),
        }
    }
}
pub fn is_query(op: &str) -> bool {
    matches!(
        op,
        "virtual_background_capabilities" | "virtual_background" | "detect_virtual_background_key"
    )
}
pub fn mode_schema() -> Value {
    use limits::*;
    json!({"oneOf":[
        {"type":"object","additionalProperties":false,
            "required":["kind","key_color","similarity","smoothness","spill"],
            "properties":{"kind":{"const":"green_screen"},
                "key_color":{"anyOf":[{"type":"integer","minimum":0,"maximum":COLOR},{"type":"null"}],
                    "description":"0xRRGGBB; null detecta el color del fondo en el fotograma actual"},
                "similarity":{"type":"integer","minimum":KEY.0,"maximum":KEY.1},
                "smoothness":{"type":"integer","minimum":KEY.0,"maximum":KEY.1},
                "spill":{"type":"integer","minimum":KEY.0,"maximum":KEY.1}}},
        {"type":"object","additionalProperties":false,
            "required":["kind","quality","edge_softness","edge_shift"],
            "properties":{"kind":{"const":"segmentation"},"quality":{"enum":SegmentationQuality::ALL},
                "edge_softness":{"type":"number","minimum":UNIT.0,"maximum":UNIT.1},
                "edge_shift":{"type":"number","minimum":EDGE_SHIFT.0,"maximum":EDGE_SHIFT.1}}}
    ]})
}
pub fn background_schema() -> Value {
    use limits::*;
    let tagged = |kind: &str, fields: Value| {
        let mut properties = fields;
        properties["kind"] = json!({"const":kind});
        let required = properties
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        json!({"type":"object","additionalProperties":false,"required":required,"properties":properties})
    };
    json!({"oneOf":[
        tagged("none", json!({})),
        tagged("color", json!({"color":{"type":"integer","minimum":0,"maximum":COLOR}})),
        tagged("bundled", json!({"name":{"enum":BundledBackground::ALL}})),
        tagged("asset", json!({"asset_id":{"type":"string","pattern":"^asset-[0-9a-f]{64}$"}})),
        tagged("blur", json!({"radius":{"type":"number","exclusiveMinimum":0,"maximum":BLUR_RADIUS.1}}))
    ]})
}
pub fn tools() -> Vec<Value> {
    let id = json!({"type":"string","minLength":1,"maxLength":48});
    [
        (
            "virtual_background_capabilities",
            "Fondo virtual: modos (pantalla verde con Clave de croma, o recorte de persona con Apple Vision), calidades, fondos incluidos, límites y disponibilidad nativa.",
            json!({}),
        ),
        (
            "virtual_background",
            "Estado del fondo virtual de una fuente, derivado de su cadena de filtros, y su observación nativa (máscara, tiempos de inferencia).",
            json!({"source_id":id}),
        ),
        (
            "set_virtual_background",
            "Activa o cambia el fondo virtual de una fuente: añade o actualiza el filtro que recorta (chroma_key o person_segmentation) y el filtro backdrop con el fondo. key_color null detecta el color del fondo. Permitido durante grabación.",
            json!({"source_id":id,"mode":mode_schema(),"background":background_schema()}),
        ),
        (
            "clear_virtual_background",
            "Desactiva el fondo virtual: quita de la cadena el filtro que recorta y su fondo. Los demás filtros no cambian.",
            json!({"source_id":id}),
        ),
        (
            "detect_virtual_background_key",
            "Analiza el fotograma actual sin filtros de una fuente y devuelve el color dominante de su fondo para la Clave de croma. No cambia nada.",
            json!({"source_id":id}),
        ),
    ]
    .into_iter()
    .map(|(op, description, fields)| {
        let required = fields
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let mut tool =
            crate::control::tool(op, description, fields.clone(), &required, is_query(op));
        if op == "clear_virtual_background" {
            tool["annotations"]["destructiveHint"] = json!(true);
        }
        tool
    })
    .collect()
}
/// Read-only description for agents and the UI.
pub fn capabilities(runtime: &Value) -> Value {
    let registered = |kind: FilterKind| runtime["registered"][kind.native_id()] == true;
    json!({
        "modes":[
            {"kind":"green_screen","label":"Con pantalla verde","filter":"chroma_key",
                "available":registered(FilterKind::ChromaKey),
                "defaults":Mode::green_screen(),
                "key_color":"null samples the dominant backdrop colour of the current unfiltered frame"},
            {"kind":"segmentation","label":"Sin pantalla verde","filter":"person_segmentation",
                "available":registered(FilterKind::PersonSegmentation),
                "defaults":Mode::segmentation(),
                "engine":"Apple Vision VNGeneratePersonSegmentationRequest, on device, no model download",
                "qualities":SegmentationQuality::ALL.iter().map(|q| json!({"name":q,"label":q.label()})).collect::<Vec<_>>()}],
        "backgrounds":{
            "kinds":["none","color","bundled","asset","blur"],
            "bundled":BundledBackground::ALL.iter().map(|b| json!({"name":b,"label":b.label(),
                "width":backgrounds::WIDTH,"height":backgrounds::HEIGHT,"origin":"generated by Motive"})).collect::<Vec<_>>(),
            "asset":"import_asset: PNG, JPEG or WebP image, or a video (loops, no audio)",
            "blur":"segmentation only",
            "fit":"cover: fills the source rectangle, keeps the aspect, crops the overflow",
            "available":registered(FilterKind::Backdrop)},
        "schema":{"mode":mode_schema(),"background":background_schema()},
        "storage":"the filter chain of the source; no separate state",
        "sources":"camera, window, display, application, image and video",
        "live_edit":"admitted while recording or streaming",
        "project_schema":VIRTUAL_BACKGROUND_VERSION})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Command, parse_command};

    fn camera() -> Graph {
        let mut graph = Graph::default();
        graph.sources[0].spec = SourceKind::Camera {
            device_id: "fixture-camera".into(),
        };
        graph
    }
    fn kinds(graph: &Graph) -> Vec<FilterKind> {
        graph.sources[0]
            .filters
            .iter()
            .map(|f| f.settings.kind())
            .collect()
    }
    fn green(color: u32) -> Mode {
        Mode::GreenScreen {
            key_color: Some(color),
            similarity: DEFAULT_SIMILARITY,
            smoothness: DEFAULT_SMOOTHNESS,
            spill: DEFAULT_SPILL,
        }
    }
    fn beach() -> Background {
        Background::Bundled {
            name: BundledBackground::Beach,
        }
    }

    #[test]
    fn green_screen_preset_is_a_chroma_key_plus_a_backdrop_and_round_trips() {
        let mut graph = camera();
        assert_eq!(state(&graph.sources[0].filters), None);
        apply(&mut graph, "main", &green(0x00ff00), &beach()).unwrap();
        assert_eq!(
            kinds(&graph),
            [FilterKind::ChromaKey, FilterKind::Backdrop]
        );
        let shown = state(&graph.sources[0].filters).unwrap();
        assert!(shown.enabled);
        assert_eq!(shown.mode, green(0x00ff00));
        assert_eq!(shown.background, beach());
        // The chain is what «Filtros» edits: OBS' own defaults for a green key.
        assert_eq!(
            graph.sources[0].filters[0].settings,
            FilterKind::ChromaKey.defaults()
        );
        // A sampled colour becomes a custom key.
        apply(&mut graph, "main", &green(0x12a05c), &beach()).unwrap();
        assert!(matches!(
            graph.sources[0].filters[0].settings,
            FilterSettings::ChromaKey {
                key: KeyColor::Custom,
                key_color: 0x12a05c,
                ..
            }
        ));
        assert_eq!(
            state(&graph.sources[0].filters).unwrap().mode,
            green(0x12a05c)
        );
    }

    #[test]
    fn edits_keep_ids_and_positions_and_leave_other_filters_alone() {
        let mut graph = camera();
        FilterCommand::AddVideoFilter {
            source_id: "main".into(),
            kind: FilterKind::ColorCorrection,
        }
        .edit(&mut graph)
        .unwrap();
        apply(&mut graph, "main", &green(0x00ff00), &beach()).unwrap();
        FilterCommand::AddVideoFilter {
            source_id: "main".into(),
            kind: FilterKind::Sharpen,
        }
        .edit(&mut graph)
        .unwrap();
        let ids = |g: &Graph| {
            g.sources[0]
                .filters
                .iter()
                .map(|f| f.id.clone())
                .collect::<Vec<_>>()
        };
        let before = ids(&graph);
        assert_eq!(
            kinds(&graph),
            [
                FilterKind::ColorCorrection,
                FilterKind::ChromaKey,
                FilterKind::Backdrop,
                FilterKind::Sharpen
            ]
        );
        // Sliders and another background: same filters, same order.
        let mode = Mode::GreenScreen {
            key_color: Some(0x00ff00),
            similarity: 520,
            smoothness: 40,
            spill: 10,
        };
        apply(&mut graph, "main", &mode, &Background::Color { color: 0x336699 }).unwrap();
        assert_eq!(ids(&graph), before);
        assert_eq!(state(&graph.sources[0].filters).unwrap().mode, mode);
        // Fine tuning made in «Filtros» is kept by the simple control.
        if let FilterSettings::ChromaKey { opacity, .. } = &mut graph.sources[0].filters[1].settings
        {
            *opacity = 0.75;
        }
        apply(&mut graph, "main", &mode, &beach()).unwrap();
        assert!(matches!(
            graph.sources[0].filters[1].settings,
            FilterSettings::ChromaKey { opacity, .. } if opacity == 0.75
        ));
        // No background: the backdrop filter goes, the keyer stays.
        apply(&mut graph, "main", &mode, &Background::None).unwrap();
        assert_eq!(
            kinds(&graph),
            [
                FilterKind::ColorCorrection,
                FilterKind::ChromaKey,
                FilterKind::Sharpen
            ]
        );
        assert_eq!(
            state(&graph.sources[0].filters).unwrap().background,
            Background::None
        );
        // Switching mode replaces the keyer in place, under a new id.
        apply(&mut graph, "main", &Mode::segmentation(), &beach()).unwrap();
        assert_eq!(
            kinds(&graph),
            [
                FilterKind::ColorCorrection,
                FilterKind::PersonSegmentation,
                FilterKind::Backdrop,
                FilterKind::Sharpen
            ]
        );
        assert_ne!(graph.sources[0].filters[1].id, before[1]);
        graph.validate().unwrap();
        // Off removes exactly the two filters of the feature.
        clear(&mut graph, "main").unwrap();
        assert_eq!(
            kinds(&graph),
            [FilterKind::ColorCorrection, FilterKind::Sharpen]
        );
        assert_eq!(state(&graph.sources[0].filters), None);
        assert!(
            clear(&mut graph, "main")
                .unwrap_err()
                .to_string()
                .starts_with("VIRTUAL_BACKGROUND_INACTIVE")
        );
    }

    #[test]
    fn blur_lives_in_the_segmentation_filter_and_is_refused_for_a_green_screen() {
        let mut graph = camera();
        let blur = Background::Blur { radius: 20. };
        assert!(
            apply(&mut graph, "main", &green(0x00ff00), &blur)
                .unwrap_err()
                .to_string()
                .starts_with("VIRTUAL_BACKGROUND_BLUR_NEEDS_SEGMENTATION")
        );
        assert!(graph.sources[0].filters.is_empty());
        apply(&mut graph, "main", &Mode::segmentation(), &blur).unwrap();
        assert_eq!(kinds(&graph), [FilterKind::PersonSegmentation]);
        assert!(matches!(
            graph.sources[0].filters[0].settings,
            FilterSettings::PersonSegmentation { background_blur, .. } if background_blur == 20.
        ));
        assert_eq!(state(&graph.sources[0].filters).unwrap().background, blur);
        // From blur to an image: the blur is switched off and a backdrop appears.
        apply(&mut graph, "main", &Mode::segmentation(), &beach()).unwrap();
        assert_eq!(
            kinds(&graph),
            [FilterKind::PersonSegmentation, FilterKind::Backdrop]
        );
        assert!(matches!(
            graph.sources[0].filters[0].settings,
            FilterSettings::PersonSegmentation { background_blur, .. } if background_blur == 0.
        ));
        for radius in [0., -1., 64.5, f32::NAN] {
            assert!(
                apply(
                    &mut graph,
                    "main",
                    &Mode::segmentation(),
                    &Background::Blur { radius }
                )
                .is_err(),
                "{radius}"
            );
        }
        assert_eq!(state(&graph.sources[0].filters).unwrap().background, beach());
    }

    #[test]
    fn invalid_requests_change_nothing() {
        let mut graph = camera();
        let untouched = serde_json::to_value(&graph).unwrap();
        let rejected = |graph: &mut Graph, source: &str, mode: Mode, background: Background| {
            apply(graph, source, &mode, &background)
                .unwrap_err()
                .to_string()
        };
        assert!(rejected(&mut graph, "missing", green(0), beach()).starts_with("SOURCE_UNAVAILABLE"));
        // The second default source is a generated overlay colour.
        assert!(
            rejected(&mut graph, "overlay", green(0), beach())
                .starts_with("VIRTUAL_BACKGROUND_UNSUPPORTED_SOURCE")
        );
        assert!(
            rejected(&mut graph, "main", Mode::green_screen(), beach())
                .starts_with("INVALID_ARGUMENT")
        );
        for mode in [
            Mode::GreenScreen {
                key_color: Some(0x1_000000),
                similarity: 400,
                smoothness: 80,
                spill: 100,
            },
            Mode::GreenScreen {
                key_color: Some(0),
                similarity: 0,
                smoothness: 80,
                spill: 100,
            },
            Mode::GreenScreen {
                key_color: Some(0),
                similarity: 400,
                smoothness: 1001,
                spill: 100,
            },
            Mode::Segmentation {
                quality: SegmentationQuality::Fast,
                edge_softness: 1.5,
                edge_shift: 0.,
            },
            Mode::Segmentation {
                quality: SegmentationQuality::Fast,
                edge_softness: 0.5,
                edge_shift: -1.5,
            },
        ] {
            assert!(
                rejected(&mut graph, "main", mode.clone(), beach())
                    .starts_with("INVALID_FILTER_SETTINGS"),
                "{mode:?}"
            );
        }
        assert!(
            rejected(
                &mut graph,
                "main",
                green(0),
                Background::Color { color: 0x1_000000 }
            )
            .starts_with("INVALID_FILTER_SETTINGS")
        );
        assert!(
            rejected(
                &mut graph,
                "main",
                green(0),
                Background::Asset {
                    asset_id: "../etc/passwd".into()
                }
            )
            .starts_with("INVALID_ASSET_ID")
        );
        assert_eq!(serde_json::to_value(&graph).unwrap(), untouched);
        // A full chain has no room for the two filters.
        for _ in 0..MAX_FILTERS_PER_SOURCE - 1 {
            FilterCommand::AddVideoFilter {
                source_id: "main".into(),
                kind: FilterKind::Sharpen,
            }
            .edit(&mut graph)
            .unwrap();
        }
        let full = serde_json::to_value(&graph).unwrap();
        assert!(rejected(&mut graph, "main", green(0), beach()).starts_with("FILTER_LIMIT"));
        assert_eq!(serde_json::to_value(&graph).unwrap(), full);
        apply(&mut graph, "main", &green(0), &Background::None).unwrap();
    }

    #[test]
    fn a_keyer_added_from_the_filter_panel_is_the_same_feature() {
        let mut graph = camera();
        FilterCommand::AddVideoFilter {
            source_id: "main".into(),
            kind: FilterKind::ChromaKey,
        }
        .edit(&mut graph)
        .unwrap();
        let shown = state(&graph.sources[0].filters).unwrap();
        assert_eq!(shown.mode, green(0x00ff00));
        assert_eq!(shown.background, Background::None);
        // A disabled keyer is the control switched off without losing its place.
        graph.sources[0].filters[0].enabled = false;
        assert!(!state(&graph.sources[0].filters).unwrap().enabled);
        // A backdrop placed before the keyer is not its background.
        let mut other = camera();
        FilterCommand::AddVideoFilter {
            source_id: "main".into(),
            kind: FilterKind::Backdrop,
        }
        .edit(&mut other)
        .unwrap();
        assert_eq!(state(&other.sources[0].filters), None);
        apply(&mut other, "main", &Mode::segmentation(), &beach()).unwrap();
        assert_eq!(
            kinds(&other),
            [
                FilterKind::Backdrop,
                FilterKind::PersonSegmentation,
                FilterKind::Backdrop
            ]
        );
    }

    #[test]
    fn projects_with_the_feature_are_v8_and_survive_a_round_trip() {
        let mut graph = camera();
        assert_eq!(required_version(&graph), 0);
        FilterCommand::AddVideoFilter {
            source_id: "main".into(),
            kind: FilterKind::Sharpen,
        }
        .edit(&mut graph)
        .unwrap();
        assert_eq!(required_version(&graph), PROJECT_VERSION);
        // A green screen without a background is plain v7: an older build reads it.
        apply(&mut graph, "main", &green(0x00ff00), &Background::None).unwrap();
        assert_eq!(schema_version(&graph, 6), PROJECT_VERSION);
        apply(&mut graph, "main", &green(0x00ff00), &beach()).unwrap();
        assert_eq!(schema_version(&graph, 6), VIRTUAL_BACKGROUND_VERSION);
        let saved = serde_json::to_string(&graph).unwrap();
        let loaded: Graph = serde_json::from_str(&saved).unwrap();
        loaded.validate().unwrap();
        assert_eq!(
            state(&loaded.sources[0].filters),
            state(&graph.sources[0].filters)
        );
        assert_eq!(
            serde_json::to_value(&loaded).unwrap(),
            serde_json::to_value(&graph).unwrap()
        );
    }

    #[test]
    fn commands_parse_as_typed_and_reject_raw_or_unknown_fields() {
        let parsed = parse_command;
        for command in [
            json!({"op":"virtual_background_capabilities"}),
            json!({"op":"virtual_background","source_id":"main"}),
            json!({"op":"clear_virtual_background","source_id":"main"}),
            json!({"op":"detect_virtual_background_key","source_id":"main"}),
            json!({"op":"set_virtual_background","source_id":"main",
                "mode":{"kind":"green_screen","key_color":null,"similarity":400,"smoothness":80,"spill":100},
                "background":{"kind":"bundled","name":"beach"}}),
            json!({"op":"set_virtual_background","source_id":"main",
                "mode":{"kind":"segmentation","quality":"accurate","edge_softness":0.5,"edge_shift":0.0},
                "background":{"kind":"blur","radius":24.0}}),
        ] {
            assert!(
                matches!(
                    parsed(command.clone()),
                    Ok(Command::Filter(FilterCommand::VirtualBackground(_)))
                ),
                "{command}"
            );
        }
        for command in [
            json!({"op":"set_virtual_background","source_id":"main",
                "mode":{"kind":"segmentation","quality":"ultra","edge_softness":0.5,"edge_shift":0.0},
                "background":{"kind":"none"}}),
            json!({"op":"set_virtual_background","source_id":"main",
                "mode":{"kind":"green_screen","key_color":null,"similarity":400,"smoothness":80,"spill":100},
                "background":{"kind":"file","path":"/Users/x/beach.png"}}),
            json!({"op":"set_virtual_background","source_id":"main",
                "mode":{"kind":"green_screen","key_color":null,"similarity":400,"smoothness":80,"spill":100,"plugin":"x"},
                "background":{"kind":"none"}}),
            json!({"op":"set_virtual_background","source_id":"main",
                "mode":{"kind":"segmentation","quality":"fast","edge_softness":0.5,"edge_shift":0.0},
                "background":{"kind":"bundled","name":"mars"}}),
            json!({"op":"clear_virtual_background","source_id":"main","force":true}),
        ] {
            assert!(parsed(command.clone()).is_err(), "{command}");
        }
    }

    #[test]
    fn every_tool_matches_its_command_and_the_schemas_name_the_typed_fields() {
        let tools = tools();
        assert_eq!(tools.len(), 5);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(tool["annotations"]["readOnlyHint"], is_query(name));
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
        let fields = |schema: &Value, kind: &str| {
            let variant = schema["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["properties"]["kind"]["const"] == kind)
                .unwrap_or_else(|| panic!("schema for {kind}"));
            let mut names = variant["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            names.sort();
            names
        };
        let actual = |value: Value| {
            let mut names = value.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
            names.sort();
            (value["kind"].as_str().unwrap().to_owned(), names)
        };
        for mode in [Mode::green_screen(), Mode::segmentation()] {
            let (kind, names) = actual(serde_json::to_value(&mode).unwrap());
            assert_eq!(fields(&mode_schema(), &kind), names);
        }
        for background in [
            Background::None,
            Background::Color { color: 1 },
            beach(),
            Background::Asset {
                asset_id: format!("asset-{}", "0".repeat(64)),
            },
            Background::Blur { radius: 1. },
        ] {
            let (kind, names) = actual(serde_json::to_value(&background).unwrap());
            assert_eq!(fields(&background_schema(), &kind), names);
        }
        let report = capabilities(&json!({"registered":{"chroma_key_filter_v2":true}}));
        assert_eq!(report["modes"][0]["available"], true);
        assert_eq!(report["modes"][1]["available"], false);
        assert_eq!(report["backgrounds"]["bundled"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn only_sources_that_can_show_a_person_are_supported() {
        let graph = Graph::default();
        assert!(!supports(&graph.sources[0])); // test pattern
        assert!(!supports(&graph.sources[1])); // overlay colour
        let mut source = graph.sources[0].clone();
        for (spec, expected) in [
            (
                SourceKind::Camera {
                    device_id: "c".into(),
                },
                true,
            ),
            (
                SourceKind::Display {
                    display_uuid: "d".into(),
                },
                true,
            ),
            (SourceKind::Pattern, false),
        ] {
            source.spec = spec;
            assert_eq!(supports(&source), expected);
        }
        source.overlay = Some(crate::core::overlays::Definition::Video {
            asset_id: format!("asset-{}", "0".repeat(64)),
            opacity: 1.,
            looping: true,
        });
        assert!(supports(&source));
    }
}
