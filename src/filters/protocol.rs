//! MCP schemas and the capability report. Both are derived from the same
//! limits that `FilterSettings::validate` enforces.
use super::{limits::*, *};

fn object(fields: Value) -> Value {
    let required = fields
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    json!({"type":"object","properties":fields,"required":required,"additionalProperties":false})
}
fn tagged(kind: &str, mut fields: Value) -> Value {
    fields["kind"] = json!({"const":kind});
    object(fields)
}
fn float((minimum, maximum): (f32, f32)) -> Value {
    json!({"type":"number","minimum":minimum,"maximum":maximum})
}
fn int<T: Serialize>((minimum, maximum): (T, T)) -> Value {
    json!({"type":"integer","minimum":minimum,"maximum":maximum})
}
fn optional(schema: Value) -> Value {
    json!({"anyOf":[schema,{"type":"null"}]})
}
fn names<T: Serialize>(values: &[T]) -> Value {
    json!({"enum":values})
}
pub fn settings_schema() -> Value {
    let color = int((0, COLOR));
    let asset = json!({"type":"string","pattern":"^asset-[0-9a-f]{64}$"});
    let boolean = json!({"type":"boolean"});
    json!({"oneOf":[
        tagged("chroma_key",json!({"key":{"enum":["green","blue","magenta","custom"]},"key_color":color,
            "similarity":int(KEY),"smoothness":int(KEY),"spill":int(KEY),"opacity":float(UNIT),
            "contrast":float(KEY_CONTRAST),"brightness":float(SIGNED_UNIT),"gamma":float(SIGNED_UNIT)})),
        tagged("color_key",json!({"key":{"enum":["green","blue","red","magenta","custom"]},"key_color":color,
            "similarity":int(KEY),"smoothness":int(KEY),"opacity":float(UNIT),
            "contrast":float(KEY_CONTRAST),"brightness":float(SIGNED_UNIT),"gamma":float(SIGNED_UNIT)})),
        tagged("luma_key",json!({"luma_max":float(UNIT),"luma_min":float(UNIT),
            "luma_max_smooth":float(UNIT),"luma_min_smooth":float(UNIT)})),
        tagged("crop",json!({"relative":boolean,"left":int(CROP_EDGE),"top":int(CROP_EDGE),
            "right":int(CROP_EDGE),"bottom":int(CROP_EDGE),"width":int(CROP_SIZE),"height":int(CROP_SIZE)})),
        tagged("color_correction",json!({"gamma":float(GAMMA),"contrast":float(CONTRAST),
            "brightness":float(SIGNED_UNIT),"saturation":float(SATURATION),"hue_shift":float(HUE),
            "opacity":float(UNIT),"color_multiply":color,"color_add":color})),
        tagged("lut",json!({"lut":{"oneOf":[
                object(json!({"source":{"const":"bundled"},"name":names(&BundledLut::ALL)})),
                object(json!({"source":{"const":"asset"},"asset_id":asset}))]},
            "amount":float(UNIT),"passthrough_alpha":boolean})),
        tagged("image_mask",json!({"mode":names(&MaskMode::ALL),"asset_id":optional(asset.clone()),
            "color":color,"opacity":float(UNIT),"stretch":boolean})),
        tagged("sharpen",json!({"sharpness":float(UNIT)})),
        tagged("scroll",json!({"speed_x":float(SCROLL_SPEED),"speed_y":float(SCROLL_SPEED),
            "limit_width":optional(int(SCROLL_LIMIT)),"limit_height":optional(int(SCROLL_LIMIT)),
            "looping":boolean})),
        tagged("scale",json!({"target":{"oneOf":[
                object(json!({"mode":{"const":"canvas"}})),
                object(json!({"mode":{"const":"size"},"width":int(SCALE_SIZE),"height":int(SCALE_SIZE)})),
                object(json!({"mode":{"const":"aspect_ratio"},"width":int(ASPECT),"height":int(ASPECT)}))]},
            "sampling":names(&Sampling::ALL),"undistort":boolean})),
        tagged("render_delay",json!({"delay_ms":int(DELAY_MS)})),
        tagged("blur",json!({"radius":float(BLUR_RADIUS)})),
        tagged("person_segmentation",json!({"quality":names(&SegmentationQuality::ALL),
            "edge_softness":float(UNIT),"edge_shift":float(EDGE_SHIFT),"background_blur":float(BLUR_RADIUS)})),
        tagged("backdrop",json!({"background":{"oneOf":[
            object(json!({"source":{"const":"color"},"color":color})),
            object(json!({"source":{"const":"bundled"},"name":names(&BundledBackground::ALL)})),
            object(json!({"source":{"const":"asset"},"asset_id":asset}))]}}))
    ]})
}
/// Read-only description for agents and the UI. `runtime` is the native
/// observation, so a filter the loaded module lacks is reported unavailable.
pub fn capabilities(runtime: &Value) -> Value {
    let kinds = FilterKind::ALL
        .iter()
        .map(|kind| {
            json!({"kind":kind,"label":kind.label(),
                "origin":if kind.is_motive() {"motive"} else {"obs-filters 33.0.1"},
                "available":runtime["registered"][kind.native_id()] == true,
                "defaults":kind.defaults()})
        })
        .collect::<Vec<_>>();
    json!({"kinds":kinds,"settings":settings_schema(),
        "limits":{"filters_per_source":MAX_FILTERS_PER_SOURCE},
        "order":"index 0 is applied first, directly on the source",
        "bundled_luts":BundledLut::ALL.iter().map(|l|json!({"name":l,"label":l.label()})).collect::<Vec<_>>(),
        "assets":{"lut":"import_asset: .cube (1D ≤ 65536, 3D ≤ 65) or a 512x512 image","mask":"import_asset: PNG JPEG or WebP image","backdrop":"import_asset: image or video"},
        "bundled_backgrounds":BundledBackground::ALL.iter().map(|b|json!({"name":b,"label":b.label()})).collect::<Vec<_>>(),
        "live_edit":"all filter commands are admitted while recording or streaming",
        "not_exposed":{"hdr_tonemap_filter":"canvas and sources are SDR Rec.709","sdr_on_hdr_filter":"canvas is SDR","async_delay_filter":"render_delay covers every source kind"},
        "project_schema":PROJECT_VERSION,"virtual_background_schema":VIRTUAL_BACKGROUND_VERSION,"module_loaded":runtime["module_loaded"] == true})
}
pub fn is_query(op: &str) -> bool {
    matches!(op, "video_filter_capabilities" | "video_filters") || virtual_background::is_query(op)
}
pub fn tools() -> Vec<Value> {
    let id = json!({"type":"string","minLength":1,"maxLength":48});
    let filter = json!({"type":"string","pattern":"^filter-[0-9]{1,10}$"});
    let entries = [
        (
            "video_filter_capabilities",
            "Filtros de video tipados disponibles, límites numéricos, valores por defecto, LUT incluidos y schema de settings. No acepta IDs de plugins ni settings OBS.",
            json!({}),
        ),
        (
            "video_filters",
            "Cadena ordenada de filtros de una fuente visual y su observación nativa. El índice 0 se aplica primero.",
            json!({"source_id":id}),
        ),
        (
            "add_video_filter",
            "Añade al final de la cadena un filtro del tipo indicado con valores por defecto; devuelve filter_id estable. Permitido durante grabación. Proyecto pasa a v7.",
            json!({"source_id":id,"kind":names(&FilterKind::ALL)}),
        ),
        (
            "update_video_filter",
            "Reemplaza los settings tipados completos de un filtro; el tipo es inmutable y cada número se valida contra sus límites. Permitido durante grabación.",
            json!({"source_id":id,"filter_id":filter,"settings":settings_schema()}),
        ),
        (
            "set_video_filter_enabled",
            "Activa o desactiva un filtro conservando su posición, ID y settings.",
            json!({"source_id":id,"filter_id":filter,"enabled":{"type":"boolean"}}),
        ),
        (
            "move_video_filter",
            "Mueve un filtro a un índice existente de la cadena de su fuente (0 = se aplica primero).",
            json!({"source_id":id,"filter_id":filter,"index":{"type":"integer","minimum":0,"maximum":MAX_FILTERS_PER_SOURCE - 1}}),
        ),
        (
            "remove_video_filter",
            "Elimina un filtro de la cadena de su fuente.",
            json!({"source_id":id,"filter_id":filter}),
        ),
    ];
    entries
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
            if matches!(op, "update_video_filter" | "remove_video_filter") {
                tool["annotations"]["destructiveHint"] = json!(true);
            }
            tool
        })
        .chain(virtual_background::tools())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_parses_as_a_typed_command_and_schemas_cover_every_kind() {
        let tools = tools();
        assert_eq!(tools.len(), 7 + virtual_background::tools().len());
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(tool["annotations"]["readOnlyHint"], is_query(name));
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
        let schema = settings_schema();
        let variants = schema["oneOf"].as_array().unwrap();
        assert_eq!(variants.len(), FilterKind::ALL.len());
        for kind in FilterKind::ALL {
            let wire = serde_json::to_value(kind.defaults()).unwrap();
            let variant = variants
                .iter()
                .find(|v| v["properties"]["kind"]["const"] == wire["kind"])
                .unwrap_or_else(|| panic!("schema for {kind:?}"));
            // Schema and typed settings name exactly the same fields.
            let mut declared = variant["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            let mut actual = wire
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            declared.sort();
            actual.sort();
            assert_eq!(declared, actual, "{kind:?}");
        }
    }

    #[test]
    fn capabilities_report_native_availability_without_inventing_it() {
        let loaded = json!({"module_loaded":true,"registered":{"crop_filter":true,"motive_blur_filter":true}});
        let report = capabilities(&loaded);
        let available = |kind: &str| {
            report["kinds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|k| k["kind"] == kind)
                .unwrap()["available"]
                .clone()
        };
        assert_eq!(available("crop"), true);
        assert_eq!(available("blur"), true);
        assert_eq!(available("chroma_key"), false);
        assert_eq!(
            capabilities(&json!({"available":false}))["module_loaded"],
            false
        );
        assert_eq!(report["bundled_luts"].as_array().unwrap().len(), 7);
    }
}
