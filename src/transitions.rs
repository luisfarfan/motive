//! Typed scene transition settings. Each variant carries only the settings its
//! official OBS source reads; limits are checked here, before native code.
//! This is a session preference: projects continue to describe compositions.
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MIN_MS: u32 = 100;
pub const MAX_MS: u32 = 5000;
/// Media admitted by the asset store never exceeds 60 s.
const MAX_STINGER_POINT_MS: u32 = 60_000;

/// Images shipped in `obs-transitions/luma_wipes` of the pinned OBS, with the
/// Spanish label shown in the studio. A closed list: never a caller's path.
pub const LUMA_WIPES: [(&str, &str); 34] = [
    ("linear-h", "Lineal horizontal"),
    ("linear-v", "Lineal vertical"),
    ("linear-topleft", "Lineal sup. izq."),
    ("linear-topright", "Lineal sup. der."),
    ("barndoor-h", "Puertas horizontal"),
    ("barndoor-v", "Puertas vertical"),
    ("barndoor-topleft", "Puertas sup. izq."),
    ("barndoor-botleft", "Puertas inf. izq."),
    ("blinds-h", "Persianas"),
    ("box-topleft", "Caja sup. izq."),
    ("box-topright", "Caja sup. der."),
    ("box-botleft", "Caja inf. izq."),
    ("box-botright", "Caja inf. der."),
    ("burst", "Explosión"),
    ("checkerboard-small", "Tablero"),
    ("circles", "Círculos"),
    ("clock", "Reloj"),
    ("cloud", "Nube"),
    ("curtain", "Cortina"),
    ("fan", "Abanico"),
    ("fractal", "Fractal"),
    ("iris", "Iris"),
    ("parallel-zigzag-h", "Zigzag paralelo horizontal"),
    ("parallel-zigzag-v", "Zigzag paralelo vertical"),
    ("sinus9", "Ondas"),
    ("spiral", "Espiral"),
    ("square", "Cuadrado"),
    ("squares", "Cuadrados"),
    ("stripes", "Rayas"),
    ("strips-h", "Tiras horizontal"),
    ("strips-v", "Tiras vertical"),
    ("watercolor", "Acuarela"),
    ("zigzag-h", "Zigzag horizontal"),
    ("zigzag-v", "Zigzag vertical"),
];

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    #[default]
    Cut,
    Fade,
    Slide,
    Swipe,
    FadeToColor,
    LumaWipe,
    Stinger,
}
impl TransitionKind {
    pub const ALL: [Self; 7] = [
        Self::Cut,
        Self::Fade,
        Self::Slide,
        Self::Swipe,
        Self::FadeToColor,
        Self::LumaWipe,
        Self::Stinger,
    ];
    /// Stable index shared with `transition_ids` in native/scene-switch.inc.
    pub fn index(self) -> u32 {
        self as u32
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Corte",
            Self::Fade => "Fundido",
            Self::Slide => "Deslizar",
            Self::Swipe => "Barrer",
            Self::FadeToColor => "Fundido a color",
            Self::LumaWipe => "Cortinilla luma",
            Self::Stinger => "Stinger",
        }
    }
}

/// Direction in which the picture moves, as in OBS.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Left,
    Right,
    Up,
    Down,
}
impl Direction {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Left, "Izquierda"),
        (Self::Right, "Derecha"),
        (Self::Up, "Arriba"),
        (Self::Down, "Abajo"),
    ];
    fn obs(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// Every setting is explicit: the command protocol rejects missing fields, so
/// what a client sends is exactly what `status` reports back.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransitionConfig {
    Cut {
        duration_ms: u32,
    },
    Fade {
        duration_ms: u32,
    },
    Slide {
        duration_ms: u32,
        direction: Direction,
    },
    Swipe {
        duration_ms: u32,
        direction: Direction,
        /// False uncovers the target; true brings the target in on top.
        swipe_in: bool,
    },
    FadeToColor {
        duration_ms: u32,
        /// 0xRRGGBB.
        color: u32,
        /// Percentage of the duration at which the solid color is reached.
        switch_point: u8,
    },
    LumaWipe {
        duration_ms: u32,
        image: String,
        invert: bool,
        /// Edge softness, percentage.
        softness: u8,
    },
    /// The video's own length sets the duration.
    Stinger {
        asset_id: String,
        /// Milliseconds into the video at which the scene changes underneath.
        transition_point_ms: u32,
    },
}
impl Default for TransitionConfig {
    fn default() -> Self {
        Self::Cut { duration_ms: 0 }
    }
}
impl TransitionConfig {
    pub fn kind(&self) -> TransitionKind {
        match self {
            Self::Cut { .. } => TransitionKind::Cut,
            Self::Fade { .. } => TransitionKind::Fade,
            Self::Slide { .. } => TransitionKind::Slide,
            Self::Swipe { .. } => TransitionKind::Swipe,
            Self::FadeToColor { .. } => TransitionKind::FadeToColor,
            Self::LumaWipe { .. } => TransitionKind::LumaWipe,
            Self::Stinger { .. } => TransitionKind::Stinger,
        }
    }
    /// Requested duration; 0 for Cut and for Stinger, whose media decides it.
    pub fn duration_ms(&self) -> u32 {
        match self {
            Self::Cut { duration_ms }
            | Self::Fade { duration_ms }
            | Self::Slide { duration_ms, .. }
            | Self::Swipe { duration_ms, .. }
            | Self::FadeToColor { duration_ms, .. }
            | Self::LumaWipe { duration_ms, .. } => *duration_ms,
            Self::Stinger { .. } => 0,
        }
    }
    pub fn asset_id(&self) -> Option<&str> {
        match self {
            Self::Stinger { asset_id, .. } => Some(asset_id),
            _ => None,
        }
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        match self {
            Self::Cut { duration_ms } => {
                ensure!(*duration_ms == 0, "INVALID_TRANSITION: Cut requires 0 ms")
            }
            Self::Stinger {
                asset_id,
                transition_point_ms,
            } => {
                crate::core::overlays::assets::validate_id(asset_id)?;
                ensure!(
                    *transition_point_ms <= MAX_STINGER_POINT_MS,
                    "INVALID_TRANSITION: the transition point must be 0–60000 ms"
                );
            }
            timed => ensure!(
                (MIN_MS..=MAX_MS).contains(&timed.duration_ms()),
                "INVALID_TRANSITION: duration must be 100–5000 ms"
            ),
        }
        match self {
            Self::FadeToColor {
                color,
                switch_point,
                ..
            } => {
                ensure!(
                    *color <= 0xffffff,
                    "INVALID_TRANSITION: color must be 0x000000–0xffffff"
                );
                // At 0 or 100 OBS divides by an empty interval (smoothstep).
                ensure!(
                    (1..=99).contains(switch_point),
                    "INVALID_TRANSITION: switch_point must be 1–99 %"
                );
            }
            Self::LumaWipe {
                image, softness, ..
            } => {
                ensure!(
                    LUMA_WIPES.iter().any(|(id, _)| id == image),
                    "INVALID_TRANSITION: unknown luma wipe image"
                );
                ensure!(
                    *softness <= 100,
                    "INVALID_TRANSITION: softness must be 0–100 %"
                );
            }
            _ => {}
        }
        Ok(())
    }
    /// A stinger must be a managed video that is still playing at the point.
    pub fn validate_stinger(&self, video: bool, media_ms: Option<u64>) -> anyhow::Result<()> {
        if let Self::Stinger {
            transition_point_ms,
            ..
        } = self
        {
            ensure!(
                video,
                "INVALID_TRANSITION: a stinger requires a video asset"
            );
            ensure!(
                media_ms.is_some_and(|ms| u64::from(*transition_point_ms) < ms),
                "INVALID_TRANSITION: the transition point is past the end of the video"
            );
        }
        Ok(())
    }
    /// Settings object read by the corresponding official OBS source.
    /// `path` is the verified managed file of a stinger.
    pub fn obs_settings(&self, path: Option<&str>) -> Value {
        match self {
            Self::Cut { .. } | Self::Fade { .. } => json!({}),
            Self::Slide { direction, .. } => json!({"direction":direction.obs()}),
            Self::Swipe {
                direction,
                swipe_in,
                ..
            } => json!({"direction":direction.obs(),"swipe_in":swipe_in}),
            Self::FadeToColor {
                color,
                switch_point,
                ..
            } => {
                // OBS stores colors as 0xAABBGGRR.
                let bgr = (color & 0xff) << 16 | (color & 0xff00) | color >> 16;
                json!({"color":0xff00_0000_u32 | bgr,"switch_point":switch_point})
            }
            Self::LumaWipe {
                image,
                invert,
                softness,
                ..
            } => json!({"luma_image":format!("{image}.png"),"luma_invert":invert,
                "luma_softness":f64::from(*softness) / 100.}),
            // tp_type 0 is milliseconds. Software decoding keeps VideoToolbox
            // free for the outputs; imported media is bounded to 1080p60.
            Self::Stinger {
                transition_point_ms,
                ..
            } => json!({"path":path.unwrap_or_default(),"tp_type":0,
                "transition_point":transition_point_ms,"hw_decode":false}),
        }
    }
}

/// Input schema published to MCP; the CLI accepts exactly the same object.
pub fn schema() -> Value {
    let ms = json!({"type":"integer","minimum":MIN_MS,"maximum":MAX_MS});
    let percent = |min, max| json!({"type":"integer","minimum":min,"maximum":max});
    let direction = json!({"type":"string","enum":["left","right","up","down"]});
    let wipes: Vec<_> = LUMA_WIPES.iter().map(|(id, _)| *id).collect();
    let variant = |kind: &str, mut properties: Value| {
        properties["kind"] = json!({"const":kind});
        let required: Vec<_> = properties.as_object().unwrap().keys().cloned().collect();
        json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
    };
    json!({"oneOf":[
        variant("cut", json!({"duration_ms":{"const":0}})),
        variant("fade", json!({"duration_ms":ms})),
        variant("slide", json!({"duration_ms":ms,"direction":direction})),
        variant("swipe", json!({"duration_ms":ms,"direction":direction,"swipe_in":{"type":"boolean"}})),
        variant("fade_to_color", json!({"duration_ms":ms,"color":{"type":"integer","minimum":0,"maximum":0xffffff},"switch_point":percent(1, 99)})),
        variant("luma_wipe", json!({"duration_ms":ms,"image":{"type":"string","enum":wipes},"invert":{"type":"boolean"},"softness":percent(0, 100)})),
        variant("stinger", json!({"asset_id":{"type":"string","pattern":"^asset-[0-9a-f]{64}$"},"transition_point_ms":{"type":"integer","minimum":0,"maximum":MAX_STINGER_POINT_MS}}))
    ]})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same entry point as CLI and MCP, then the limits applied by the core.
    fn parse(transition: Value) -> anyhow::Result<TransitionConfig> {
        let command = json!({"op":"configure_transition","transition":transition});
        let crate::core::Command::ConfigureTransition { transition } =
            crate::core::parse_command(command)?
        else {
            unreachable!()
        };
        transition.validate()?;
        Ok(transition)
    }
    fn asset() -> String {
        format!("asset-{}", "a".repeat(64))
    }
    /// One valid object per kind, with all of its settings.
    fn valid() -> Vec<Value> {
        vec![
            json!({"kind":"cut","duration_ms":0}),
            json!({"kind":"fade","duration_ms":500}),
            json!({"kind":"slide","duration_ms":500,"direction":"left"}),
            json!({"kind":"swipe","duration_ms":500,"direction":"up","swipe_in":false}),
            json!({"kind":"fade_to_color","duration_ms":500,"color":0x112233,"switch_point":50}),
            json!({"kind":"luma_wipe","duration_ms":500,"image":"clock","invert":true,"softness":3}),
            json!({"kind":"stinger","asset_id":asset(),"transition_point_ms":500}),
        ]
    }
    fn with(mut value: Value, key: &str, new: impl Into<Value>) -> Value {
        value[key] = new.into();
        value
    }

    #[test]
    fn every_kind_is_accepted_and_reported_back_unchanged() {
        for (value, kind) in valid().into_iter().zip(TransitionKind::ALL) {
            let config = parse(value.clone()).unwrap();
            assert_eq!(config.kind(), kind);
            assert_eq!(serde_json::to_value(&config).unwrap(), value);
            // Every setting is required and no foreign one is accepted.
            for key in value.as_object().unwrap().keys() {
                let mut missing = value.clone();
                missing.as_object_mut().unwrap().remove(key);
                assert!(parse(missing).is_err(), "{value} without {key}");
            }
            assert!(parse(with(value, "queue", true)).is_err());
        }
        assert!(TransitionConfig::default().validate().is_ok());
    }
    #[test]
    fn durations_have_bounded_official_semantics() {
        let mut values = valid();
        assert!(parse(with(values.remove(0), "duration_ms", 1)).is_err());
        values.pop(); // A stinger has no duration of its own.
        for value in values {
            for (ms, ok) in [
                (-1, false),
                (0, false),
                (99, false),
                (100, true),
                (5000, true),
                (5001, false),
            ] {
                let value = with(value.clone(), "duration_ms", ms);
                assert_eq!(parse(value.clone()).is_ok(), ok, "{value}");
            }
        }
    }
    #[test]
    fn stinger_requires_a_managed_asset_and_a_reachable_point() {
        let value = valid().pop().unwrap();
        let good = parse(value.clone()).unwrap();
        assert_eq!(good.asset_id(), Some(asset().as_str()));
        good.validate_stinger(true, Some(501)).unwrap();
        for (video, length) in [(false, Some(501)), (true, Some(500)), (true, None)] {
            assert!(good.validate_stinger(video, length).is_err());
        }
        for bad in [
            json!({"kind":"stinger","duration_ms":500}),
            with(value.clone(), "duration_ms", 500),
            with(value.clone(), "asset_id", "/tmp/a.webm"),
            with(value.clone(), "transition_point_ms", 60001),
            with(value, "transition_point_ms", -1),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }
    #[test]
    fn out_of_range_settings_are_rejected() {
        let [_, fade, slide, _, color, luma, _]: [Value; 7] = valid().try_into().unwrap();
        for bad in [
            with(fade.clone(), "kind", "move"),
            with(fade, "direction", "left"),
            with(slide.clone(), "direction", "diagonal"),
            with(slide, "swipe_in", true),
            with(color.clone(), "color", 0x1000000),
            with(color.clone(), "switch_point", 0),
            with(color, "switch_point", 100),
            with(luma.clone(), "image", "../clock"),
            with(luma.clone(), "image", "clock.png"),
            with(luma, "softness", 101),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
    }
    #[test]
    fn settings_map_to_the_keys_read_by_obs() {
        let settings: Vec<_> = valid()
            .into_iter()
            .map(|v| parse(v).unwrap().obs_settings(Some("/managed.mkv")))
            .collect();
        assert_eq!(
            settings,
            [
                json!({}),
                json!({}),
                json!({"direction":"left"}),
                json!({"direction":"up","swipe_in":false}),
                json!({"color":0xff332211_u32,"switch_point":50}),
                json!({"luma_image":"clock.png","luma_invert":true,"luma_softness":0.03}),
                json!({"path":"/managed.mkv","tp_type":0,"transition_point":500,"hw_decode":false}),
            ]
        );
    }
    #[test]
    fn wipe_list_is_exactly_the_one_bundled_with_the_pinned_obs() {
        use std::collections::{BTreeMap, BTreeSet};
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            ".deps/OBS.app/Contents/PlugIns/obs-transitions.plugin/Contents/Resources/luma_wipes/wipes.json",
        );
        let bundled: BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let bundled: BTreeSet<_> = bundled.into_values().collect();
        let ours: BTreeSet<_> = LUMA_WIPES
            .iter()
            .map(|(id, _)| format!("{id}.png"))
            .collect();
        assert_eq!(ours, bundled);
        assert!(ours.iter().all(|f| file.with_file_name(f).is_file()));
    }
    #[test]
    fn schema_lists_every_kind_with_the_settings_it_requires() {
        let schema = schema();
        for (entry, value) in schema["oneOf"].as_array().unwrap().iter().zip(valid()) {
            assert_eq!(entry["properties"]["kind"]["const"], value["kind"]);
            let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
            let mut required: Vec<String> =
                serde_json::from_value(entry["required"].clone()).unwrap();
            keys.sort();
            required.sort();
            assert_eq!(required, keys);
        }
        assert_eq!(
            schema["oneOf"].as_array().unwrap().len(),
            TransitionKind::ALL.len()
        );
        assert_eq!(TransitionKind::Stinger.index(), 6);
    }
}
