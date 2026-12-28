//! Typed video filter chains for visual sources (H23).
//!
//! A chain is an ordered list owned by one `VisualSource`; index 0 is applied
//! first, directly on the source. Every kind maps to exactly one filter that
//! the pinned OBS 33.0.1 `obs-filters` module registers, or to Motive's own
//! blur. CLI, MCP and UI share these closed types: no command carries an OBS
//! plugin id, an OBS settings object or a filesystem path.
use crate::scene::Graph;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub mod production;
pub mod protocol;
pub mod virtual_background;

pub const MAX_FILTERS_PER_SOURCE: usize = 8;
/// Project schema that first describes filter chains.
pub const PROJECT_VERSION: u32 = 7;
/// Project schema that first describes the virtual background filters
/// (`person_segmentation`, `backdrop`). A v7 reader does not know them.
pub const VIRTUAL_BACKGROUND_VERSION: u32 = 8;
/// Newest project schema this build reads and writes.
pub const LATEST_PROJECT_VERSION: u32 = VIRTUAL_BACKGROUND_VERSION;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    ChromaKey,
    ColorKey,
    LumaKey,
    Crop,
    ColorCorrection,
    Lut,
    ImageMask,
    Sharpen,
    Scroll,
    Scale,
    RenderDelay,
    Blur,
    PersonSegmentation,
    Backdrop,
}
impl FilterKind {
    pub const ALL: [Self; 14] = [
        Self::ChromaKey,
        Self::ColorKey,
        Self::LumaKey,
        Self::Crop,
        Self::ColorCorrection,
        Self::Lut,
        Self::ImageMask,
        Self::Sharpen,
        Self::Scroll,
        Self::Scale,
        Self::RenderDelay,
        Self::Blur,
        Self::PersonSegmentation,
        Self::Backdrop,
    ];
    /// Versioned libobs source id. The native bridge keeps the same closed list.
    pub fn native_id(self) -> &'static str {
        match self {
            Self::ChromaKey => "chroma_key_filter_v2",
            Self::ColorKey => "color_key_filter_v2",
            Self::LumaKey => "luma_key_filter_v2",
            Self::Crop => "crop_filter",
            Self::ColorCorrection => "color_filter_v2",
            Self::Lut => "clut_filter",
            Self::ImageMask => "mask_filter_v2",
            Self::Sharpen => "sharpness_filter_v2",
            Self::Scroll => "scroll_filter",
            Self::Scale => "scale_filter",
            Self::RenderDelay => "gpu_delay",
            Self::Blur => "motive_blur_filter",
            Self::PersonSegmentation => "motive_segmentation_filter",
            Self::Backdrop => "motive_backdrop_filter",
        }
    }
    /// Spanish label for the studio UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::ChromaKey => "Clave de croma",
            Self::ColorKey => "Clave de color",
            Self::LumaKey => "Clave de luminancia",
            Self::Crop => "Recortar / rellenar",
            Self::ColorCorrection => "Corrección de color",
            Self::Lut => "Aplicar LUT",
            Self::ImageMask => "Máscara / mezcla de imagen",
            Self::Sharpen => "Enfocar",
            Self::Scroll => "Desplazamiento",
            Self::Scale => "Escala / relación de aspecto",
            Self::RenderDelay => "Retardo de render",
            Self::Blur => "Desenfoque",
            Self::PersonSegmentation => "Recorte de persona",
            Self::Backdrop => "Fondo",
        }
    }
    pub fn defaults(self) -> FilterSettings {
        match self {
            Self::ChromaKey => FilterSettings::ChromaKey {
                key: KeyColor::Green,
                key_color: 0x00ff00,
                similarity: 400,
                smoothness: 80,
                spill: 100,
                opacity: 1.,
                contrast: 0.,
                brightness: 0.,
                gamma: 0.,
            },
            Self::ColorKey => FilterSettings::ColorKey {
                key: KeyColor::Green,
                key_color: 0x00ff00,
                similarity: 80,
                smoothness: 50,
                opacity: 1.,
                contrast: 0.,
                brightness: 0.,
                gamma: 0.,
            },
            Self::LumaKey => FilterSettings::LumaKey {
                luma_max: 1.,
                luma_min: 0.,
                luma_max_smooth: 0.,
                luma_min_smooth: 0.,
            },
            Self::Crop => FilterSettings::Crop {
                relative: true,
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
                width: 0,
                height: 0,
            },
            Self::ColorCorrection => FilterSettings::ColorCorrection {
                gamma: 0.,
                contrast: 0.,
                brightness: 0.,
                saturation: 0.,
                hue_shift: 0.,
                opacity: 1.,
                color_multiply: 0xffffff,
                color_add: 0x000000,
            },
            Self::Lut => FilterSettings::Lut {
                lut: LutSource::Bundled {
                    name: BundledLut::Original,
                },
                amount: 1.,
                passthrough_alpha: false,
            },
            Self::ImageMask => FilterSettings::ImageMask {
                mode: MaskMode::AlphaMaskColor,
                asset_id: None,
                color: 0xffffff,
                opacity: 1.,
                stretch: false,
            },
            Self::Sharpen => FilterSettings::Sharpen { sharpness: 0.08 },
            Self::Scroll => FilterSettings::Scroll {
                speed_x: 0.,
                speed_y: 0.,
                limit_width: None,
                limit_height: None,
                looping: true,
            },
            Self::Scale => FilterSettings::Scale {
                target: ScaleTarget::Canvas,
                sampling: Sampling::Bicubic,
                undistort: false,
            },
            Self::RenderDelay => FilterSettings::RenderDelay { delay_ms: 0 },
            Self::Blur => FilterSettings::Blur { radius: 8. },
            Self::PersonSegmentation => FilterSettings::PersonSegmentation {
                quality: SegmentationQuality::Balanced,
                edge_softness: 0.5,
                edge_shift: 0.,
                background_blur: 0.,
            },
            Self::Backdrop => FilterSettings::Backdrop {
                background: BackdropSource::Color { color: 0x1b2838 },
            },
        }
    }
    /// Kinds of Motive's own, registered by the native bridge itself.
    pub fn is_motive(self) -> bool {
        matches!(self, Self::Blur | Self::PersonSegmentation | Self::Backdrop)
    }
    /// Kinds a project older than `VIRTUAL_BACKGROUND_VERSION` cannot hold.
    pub fn requires_v8(self) -> bool {
        matches!(self, Self::PersonSegmentation | Self::Backdrop)
    }
}

/// Apple Vision person segmentation quality levels.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SegmentationQuality {
    Fast,
    Balanced,
    Accurate,
}
impl SegmentationQuality {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Balanced, Self::Accurate];
    fn native(self) -> u32 {
        match self {
            Self::Fast => 0,
            Self::Balanced => 1,
            Self::Accurate => 2,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Rápida",
            Self::Balanced => "Equilibrada",
            Self::Accurate => "Precisa",
        }
    }
}
/// Scenes drawn by Motive itself (`virtual_background::backgrounds`).
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BundledBackground {
    Beach,
    Sunset,
    Studio,
    Night,
}
impl BundledBackground {
    pub const ALL: [Self; 4] = [Self::Beach, Self::Sunset, Self::Studio, Self::Night];
    pub fn label(self) -> &'static str {
        match self {
            Self::Beach => "Playa",
            Self::Sunset => "Atardecer",
            Self::Studio => "Estudio",
            Self::Night => "Noche",
        }
    }
    /// Versioned basename inside the private `backgrounds` data directory.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Beach => "beach-v1.png",
            Self::Sunset => "sunset-v1.png",
            Self::Studio => "studio-v1.png",
            Self::Night => "night-v1.png",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum BackdropSource {
    Color {
        color: u32,
    },
    /// One of Motive's own generated scenes.
    Bundled {
        name: BundledBackground,
    },
    /// Managed image or video asset; a video loops without audio.
    Asset {
        asset_id: String,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyColor {
    Green,
    Blue,
    Red,
    Magenta,
    Custom,
}
impl KeyColor {
    fn native(self) -> &'static str {
        match self {
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Red => "red",
            Self::Magenta => "magenta",
            Self::Custom => "custom",
        }
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BundledLut {
    Original,
    BlackAndWhite,
    Grayscale,
    Invert,
    Posterize,
    RedIsolated,
    TealLowsOrangeHighs,
}
impl BundledLut {
    pub const ALL: [Self; 7] = [
        Self::Original,
        Self::BlackAndWhite,
        Self::Grayscale,
        Self::Invert,
        Self::Posterize,
        Self::RedIsolated,
        Self::TealLowsOrangeHighs,
    ];
    /// Basename inside the pinned module's `LUTs` data directory.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Original => "original.png",
            Self::BlackAndWhite => "black_and_white.png",
            Self::Grayscale => "grayscale.png",
            Self::Invert => "invert.png",
            Self::Posterize => "posterize.png",
            Self::RedIsolated => "red_isolated.png",
            Self::TealLowsOrangeHighs => "teal_lows_orange_highs.png",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Original (neutro)",
            Self::BlackAndWhite => "Blanco y negro",
            Self::Grayscale => "Escala de grises",
            Self::Invert => "Invertir",
            Self::Posterize => "Posterizar",
            Self::RedIsolated => "Rojo aislado",
            Self::TealLowsOrangeHighs => "Sombras teal · luces naranja",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum LutSource {
    /// One of the LUTs shipped with the pinned `obs-filters` module.
    Bundled { name: BundledLut },
    /// Managed asset: a 512×512 PNG LUT or an imported `.cube`.
    Asset { asset_id: String },
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MaskMode {
    AlphaMaskColor,
    AlphaMaskAlpha,
    BlendMultiply,
    BlendAdd,
    BlendSubtract,
}
impl MaskMode {
    pub const ALL: [Self; 5] = [
        Self::AlphaMaskColor,
        Self::AlphaMaskAlpha,
        Self::BlendMultiply,
        Self::BlendAdd,
        Self::BlendSubtract,
    ];
    fn native(self) -> &'static str {
        match self {
            Self::AlphaMaskColor => "mask_color_filter.effect",
            Self::AlphaMaskAlpha => "mask_alpha_filter.effect",
            Self::BlendMultiply => "blend_mul_filter.effect",
            Self::BlendAdd => "blend_add_filter.effect",
            Self::BlendSubtract => "blend_sub_filter.effect",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::AlphaMaskColor => "Máscara alfa (canal de color)",
            Self::AlphaMaskAlpha => "Máscara alfa (canal alfa)",
            Self::BlendMultiply => "Mezcla: multiplicar",
            Self::BlendAdd => "Mezcla: sumar",
            Self::BlendSubtract => "Mezcla: restar",
        }
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Sampling {
    Point,
    Bilinear,
    Bicubic,
    Lanczos,
    Area,
}
impl Sampling {
    pub const ALL: [Self; 5] = [
        Self::Point,
        Self::Bilinear,
        Self::Bicubic,
        Self::Lanczos,
        Self::Area,
    ];
    fn native(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Bilinear => "bilinear",
            Self::Bicubic => "bicubic",
            Self::Lanczos => "lanczos",
            Self::Area => "area",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Point => "Punto",
            Self::Bilinear => "Bilineal",
            Self::Bicubic => "Bicúbico",
            Self::Lanczos => "Lanczos",
            Self::Area => "Área",
        }
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScaleTarget {
    /// The canvas base resolution at the time the chain is applied.
    Canvas,
    Size {
        width: u32,
        height: u32,
    },
    AspectRatio {
        width: u32,
        height: u32,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilterSettings {
    ChromaKey {
        key: KeyColor,
        key_color: u32,
        similarity: u32,
        smoothness: u32,
        spill: u32,
        opacity: f32,
        contrast: f32,
        brightness: f32,
        gamma: f32,
    },
    ColorKey {
        key: KeyColor,
        key_color: u32,
        similarity: u32,
        smoothness: u32,
        opacity: f32,
        contrast: f32,
        brightness: f32,
        gamma: f32,
    },
    LumaKey {
        luma_max: f32,
        luma_min: f32,
        luma_max_smooth: f32,
        luma_min_smooth: f32,
    },
    /// Relative: the four edges, negative values pad. Absolute: `left`/`top`
    /// are the origin and `width`/`height` the kept size.
    Crop {
        relative: bool,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: u32,
        height: u32,
    },
    ColorCorrection {
        gamma: f32,
        contrast: f32,
        brightness: f32,
        saturation: f32,
        hue_shift: f32,
        opacity: f32,
        color_multiply: u32,
        color_add: u32,
    },
    Lut {
        lut: LutSource,
        amount: f32,
        passthrough_alpha: bool,
    },
    ImageMask {
        mode: MaskMode,
        asset_id: Option<String>,
        color: u32,
        opacity: f32,
        stretch: bool,
    },
    Sharpen {
        sharpness: f32,
    },
    Scroll {
        speed_x: f32,
        speed_y: f32,
        limit_width: Option<u32>,
        limit_height: Option<u32>,
        looping: bool,
    },
    Scale {
        target: ScaleTarget,
        sampling: Sampling,
        undistort: bool,
    },
    RenderDelay {
        delay_ms: u32,
    },
    Blur {
        radius: f32,
    },
    /// Person matte from Apple Vision. `background_blur` 0 leaves the
    /// background transparent; above 0 the real background stays, blurred.
    PersonSegmentation {
        quality: SegmentationQuality,
        edge_softness: f32,
        edge_shift: f32,
        background_blur: f32,
    },
    /// Draws a background behind what the chain produced so far.
    Backdrop {
        background: BackdropSource,
    },
}

/// Numeric limits, shared by validation, capabilities, MCP schemas and the UI.
pub mod limits {
    pub const COLOR: u32 = 0xff_ffff;
    pub const KEY: (u32, u32) = (1, 1000);
    pub const UNIT: (f32, f32) = (0., 1.);
    pub const KEY_CONTRAST: (f32, f32) = (-4., 4.);
    pub const SIGNED_UNIT: (f32, f32) = (-1., 1.);
    pub const GAMMA: (f32, f32) = (-3., 3.);
    pub const CONTRAST: (f32, f32) = (-4., 4.);
    pub const SATURATION: (f32, f32) = (-1., 5.);
    pub const HUE: (f32, f32) = (-180., 180.);
    /// Narrower than OBS (±8192) so a padded 5K capture stays below the
    /// 16384-pixel Metal texture limit.
    pub const CROP_EDGE: (i32, i32) = (-4096, 4096);
    pub const CROP_SIZE: (u32, u32) = (0, 8192);
    pub const SCROLL_SPEED: (f32, f32) = (-500., 500.);
    pub const SCROLL_LIMIT: (u32, u32) = (1, 8192);
    pub const SCALE_SIZE: (u32, u32) = (16, 4096);
    pub const ASPECT: (u32, u32) = (1, 100);
    pub const DELAY_MS: (u32, u32) = (0, 500);
    pub const BLUR_RADIUS: (f32, f32) = (0., 64.);
    pub const EDGE_SHIFT: (f32, f32) = (-1., 1.);
}

fn float(name: &str, value: f32, (min, max): (f32, f32)) -> anyhow::Result<()> {
    anyhow::ensure!(
        value.is_finite() && value >= min && value <= max,
        "INVALID_FILTER_SETTINGS: {name} must be within {min}..={max}"
    );
    Ok(())
}
fn integer<T: PartialOrd + std::fmt::Display + Copy>(
    name: &str,
    value: T,
    (min, max): (T, T),
) -> anyhow::Result<()> {
    anyhow::ensure!(
        value >= min && value <= max,
        "INVALID_FILTER_SETTINGS: {name} must be within {min}..={max}"
    );
    Ok(())
}
fn color(name: &str, value: u32) -> anyhow::Result<()> {
    anyhow::ensure!(
        value <= limits::COLOR,
        "INVALID_FILTER_SETTINGS: {name} must be 24-bit RGB"
    );
    Ok(())
}
/// Motive colours are 0xRRGGBB; libobs `vec4_from_rgba` reads 0xBBGGRR.
fn native_color(rgb: u32) -> u32 {
    ((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff)
}
/// f32 → the same decimal spelling the JSON control surface shows.
fn number(value: f32) -> Value {
    json!((f64::from(value) * 1e6).round() / 1e6)
}

impl FilterSettings {
    pub fn kind(&self) -> FilterKind {
        match self {
            Self::ChromaKey { .. } => FilterKind::ChromaKey,
            Self::ColorKey { .. } => FilterKind::ColorKey,
            Self::LumaKey { .. } => FilterKind::LumaKey,
            Self::Crop { .. } => FilterKind::Crop,
            Self::ColorCorrection { .. } => FilterKind::ColorCorrection,
            Self::Lut { .. } => FilterKind::Lut,
            Self::ImageMask { .. } => FilterKind::ImageMask,
            Self::Sharpen { .. } => FilterKind::Sharpen,
            Self::Scroll { .. } => FilterKind::Scroll,
            Self::Scale { .. } => FilterKind::Scale,
            Self::RenderDelay { .. } => FilterKind::RenderDelay,
            Self::Blur { .. } => FilterKind::Blur,
            Self::PersonSegmentation { .. } => FilterKind::PersonSegmentation,
            Self::Backdrop { .. } => FilterKind::Backdrop,
        }
    }
    pub fn asset_id(&self) -> Option<&str> {
        match self {
            Self::Lut {
                lut: LutSource::Asset { asset_id },
                ..
            } => Some(asset_id),
            Self::ImageMask {
                asset_id: Some(asset_id),
                ..
            } => Some(asset_id),
            Self::Backdrop {
                background: BackdropSource::Asset { asset_id },
            } => Some(asset_id),
            _ => None,
        }
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        use limits::*;
        match self {
            Self::ChromaKey {
                key,
                key_color,
                similarity,
                smoothness,
                spill,
                opacity,
                contrast,
                brightness,
                gamma,
            } => {
                anyhow::ensure!(
                    *key != KeyColor::Red,
                    "INVALID_FILTER_SETTINGS: chroma key supports green, blue, magenta or custom"
                );
                color("key_color", *key_color)?;
                integer("similarity", *similarity, KEY)?;
                integer("smoothness", *smoothness, KEY)?;
                integer("spill", *spill, KEY)?;
                float("opacity", *opacity, UNIT)?;
                float("contrast", *contrast, KEY_CONTRAST)?;
                float("brightness", *brightness, SIGNED_UNIT)?;
                float("gamma", *gamma, SIGNED_UNIT)?;
            }
            Self::ColorKey {
                key_color,
                similarity,
                smoothness,
                opacity,
                contrast,
                brightness,
                gamma,
                ..
            } => {
                color("key_color", *key_color)?;
                integer("similarity", *similarity, KEY)?;
                integer("smoothness", *smoothness, KEY)?;
                float("opacity", *opacity, UNIT)?;
                float("contrast", *contrast, KEY_CONTRAST)?;
                float("brightness", *brightness, SIGNED_UNIT)?;
                float("gamma", *gamma, SIGNED_UNIT)?;
            }
            Self::LumaKey {
                luma_max,
                luma_min,
                luma_max_smooth,
                luma_min_smooth,
            } => {
                float("luma_max", *luma_max, UNIT)?;
                float("luma_min", *luma_min, UNIT)?;
                float("luma_max_smooth", *luma_max_smooth, UNIT)?;
                float("luma_min_smooth", *luma_min_smooth, UNIT)?;
                anyhow::ensure!(
                    luma_min <= luma_max,
                    "INVALID_FILTER_SETTINGS: luma_min must not exceed luma_max"
                );
            }
            Self::Crop {
                left,
                top,
                right,
                bottom,
                width,
                height,
                ..
            } => {
                integer("left", *left, CROP_EDGE)?;
                integer("top", *top, CROP_EDGE)?;
                integer("right", *right, CROP_EDGE)?;
                integer("bottom", *bottom, CROP_EDGE)?;
                integer("width", *width, CROP_SIZE)?;
                integer("height", *height, CROP_SIZE)?;
            }
            Self::ColorCorrection {
                gamma,
                contrast,
                brightness,
                saturation,
                hue_shift,
                opacity,
                color_multiply,
                color_add,
            } => {
                float("gamma", *gamma, GAMMA)?;
                float("contrast", *contrast, CONTRAST)?;
                float("brightness", *brightness, SIGNED_UNIT)?;
                float("saturation", *saturation, SATURATION)?;
                float("hue_shift", *hue_shift, HUE)?;
                float("opacity", *opacity, UNIT)?;
                color("color_multiply", *color_multiply)?;
                color("color_add", *color_add)?;
            }
            Self::Lut { lut, amount, .. } => {
                if let LutSource::Asset { asset_id } = lut {
                    crate::core::overlays::assets::validate_id(asset_id)?;
                }
                float("amount", *amount, UNIT)?;
            }
            Self::ImageMask {
                asset_id,
                color: c,
                opacity,
                ..
            } => {
                if let Some(id) = asset_id {
                    crate::core::overlays::assets::validate_id(id)?;
                }
                color("color", *c)?;
                float("opacity", *opacity, UNIT)?;
            }
            Self::Sharpen { sharpness } => float("sharpness", *sharpness, UNIT)?,
            Self::Scroll {
                speed_x,
                speed_y,
                limit_width,
                limit_height,
                ..
            } => {
                float("speed_x", *speed_x, SCROLL_SPEED)?;
                float("speed_y", *speed_y, SCROLL_SPEED)?;
                if let Some(v) = limit_width {
                    integer("limit_width", *v, SCROLL_LIMIT)?;
                }
                if let Some(v) = limit_height {
                    integer("limit_height", *v, SCROLL_LIMIT)?;
                }
            }
            Self::Scale { target, .. } => match target {
                ScaleTarget::Canvas => {}
                ScaleTarget::Size { width, height } => {
                    integer("width", *width, SCALE_SIZE)?;
                    integer("height", *height, SCALE_SIZE)?;
                }
                ScaleTarget::AspectRatio { width, height } => {
                    integer("width", *width, ASPECT)?;
                    integer("height", *height, ASPECT)?;
                }
            },
            Self::RenderDelay { delay_ms } => integer("delay_ms", *delay_ms, DELAY_MS)?,
            Self::Blur { radius } => float("radius", *radius, BLUR_RADIUS)?,
            Self::PersonSegmentation {
                edge_softness,
                edge_shift,
                background_blur,
                ..
            } => {
                float("edge_softness", *edge_softness, UNIT)?;
                float("edge_shift", *edge_shift, EDGE_SHIFT)?;
                float("background_blur", *background_blur, BLUR_RADIUS)?;
            }
            Self::Backdrop { background } => match background {
                BackdropSource::Color { color: c } => color("color", *c)?,
                BackdropSource::Bundled { .. } => {}
                BackdropSource::Asset { asset_id } => {
                    crate::core::overlays::assets::validate_id(asset_id)?
                }
            },
        }
        Ok(())
    }
    /// The only place where typed settings become libobs settings. `paths`
    /// supplies already-verified managed or bundled files; `canvas` is the
    /// base resolution used by `ScaleTarget::Canvas`.
    pub fn native_settings(&self, path: Option<&str>, canvas: (u32, u32)) -> Value {
        match self {
            Self::ChromaKey {
                key,
                key_color,
                similarity,
                smoothness,
                spill,
                opacity,
                contrast,
                brightness,
                gamma,
            } => json!({"key_color_type":key.native(),"key_color":native_color(*key_color),
                "similarity":similarity,"smoothness":smoothness,"spill":spill,
                "opacity":number(*opacity),"contrast":number(*contrast),
                "brightness":number(*brightness),"gamma":number(*gamma)}),
            Self::ColorKey {
                key,
                key_color,
                similarity,
                smoothness,
                opacity,
                contrast,
                brightness,
                gamma,
            } => json!({"key_color_type":key.native(),"key_color":native_color(*key_color),
                "similarity":similarity,"smoothness":smoothness,
                "opacity":number(*opacity),"contrast":number(*contrast),
                "brightness":number(*brightness),"gamma":number(*gamma)}),
            Self::LumaKey {
                luma_max,
                luma_min,
                luma_max_smooth,
                luma_min_smooth,
            } => json!({"luma_max":number(*luma_max),"luma_min":number(*luma_min),
                "luma_max_smooth":number(*luma_max_smooth),"luma_min_smooth":number(*luma_min_smooth)}),
            Self::Crop {
                relative,
                left,
                top,
                right,
                bottom,
                width,
                height,
            } => json!({"relative":relative,"left":left,"top":top,"right":right,"bottom":bottom,
                "cx":width,"cy":height}),
            Self::ColorCorrection {
                gamma,
                contrast,
                brightness,
                saturation,
                hue_shift,
                opacity,
                color_multiply,
                color_add,
            } => json!({"gamma":number(*gamma),"contrast":number(*contrast),
                "brightness":number(*brightness),"saturation":number(*saturation),
                "hue_shift":number(*hue_shift),"opacity":number(*opacity),
                "color_multiply":native_color(*color_multiply),"color_add":native_color(*color_add)}),
            Self::Lut {
                amount,
                passthrough_alpha,
                ..
            } => json!({"image_path":path.unwrap_or(""),"clut_amount":number(*amount),
                "passthrough_alpha":passthrough_alpha}),
            Self::ImageMask {
                mode,
                color,
                opacity,
                stretch,
                ..
            } => json!({"type":mode.native(),"image_path":path.unwrap_or(""),
                "color":native_color(*color),"opacity":number(*opacity),"stretch":stretch}),
            Self::Sharpen { sharpness } => json!({"sharpness":number(*sharpness)}),
            Self::Scroll {
                speed_x,
                speed_y,
                limit_width,
                limit_height,
                looping,
            } => json!({"speed_x":number(*speed_x),"speed_y":number(*speed_y),
                "limit_cx":limit_width.is_some(),"cx":limit_width.unwrap_or(100),
                "limit_cy":limit_height.is_some(),"cy":limit_height.unwrap_or(100),
                "loop":looping}),
            Self::Scale {
                target,
                sampling,
                undistort,
            } => {
                let resolution = match target {
                    ScaleTarget::Canvas => format!("{}x{}", canvas.0, canvas.1),
                    ScaleTarget::Size { width, height } => format!("{width}x{height}"),
                    ScaleTarget::AspectRatio { width, height } => format!("{width}:{height}"),
                };
                json!({"resolution":resolution,"sampling":sampling.native(),"undistort":undistort})
            }
            Self::RenderDelay { delay_ms } => json!({"delay_ms":delay_ms}),
            Self::Blur { radius } => json!({"radius":number(*radius)}),
            Self::PersonSegmentation {
                quality,
                edge_softness,
                edge_shift,
                background_blur,
            } => json!({"quality":quality.native(),"edge_softness":number(*edge_softness),
                "edge_shift":number(*edge_shift),"background_blur":number(*background_blur)}),
            // The backdrop filter reads 0xRRGGBB. A managed video is always `.mkv`.
            Self::Backdrop { background } => match background {
                BackdropSource::Color { color } => json!({"mode":"color","color":color,"path":""}),
                _ => json!({"mode":if path.is_some_and(|p| p.ends_with(".mkv")) {"video"} else {"image"},
                    "color":0,"path":path.unwrap_or("")}),
            },
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub id: String,
    pub enabled: bool,
    pub settings: FilterSettings,
}

/// Structural validation of one chain. `ids` holds every other id of the graph.
pub fn validate_chain<'a>(
    chain: &'a [Filter],
    ids: &mut BTreeSet<&'a String>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        chain.len() <= MAX_FILTERS_PER_SOURCE,
        "FILTER_LIMIT: at most {MAX_FILTERS_PER_SOURCE} filters per source"
    );
    for filter in chain {
        anyhow::ensure!(
            filter.id.len() <= 48
                && filter.id.starts_with("filter-")
                && filter.id[7..].bytes().all(|b| b.is_ascii_digit())
                && filter.id.len() > 7
                && ids.insert(&filter.id),
            "INVALID_FILTER: unique filter-N id required"
        );
        filter.settings.validate()?;
    }
    Ok(())
}
pub fn any(graph: &Graph) -> bool {
    graph.sources.iter().any(|s| !s.filters.is_empty())
}
/// Lowest schema able to describe the chains of `graph`: 0 without filters,
/// 7 with the OBS-backed kinds and the blur, 8 with the virtual background kinds.
pub fn required_version(graph: &Graph) -> u32 {
    let mut kinds = graph
        .sources
        .iter()
        .flat_map(|s| s.filters.iter())
        .map(|f| f.settings.kind())
        .peekable();
    if kinds.peek().is_none() {
        0
    } else if kinds.any(FilterKind::requires_v8) {
        VIRTUAL_BACKGROUND_VERSION
    } else {
        PROJECT_VERSION
    }
}
/// Filters are the only reason a project is v7 or v8; older shapes keep their version.
pub fn schema_version(graph: &Graph, base: u32) -> u32 {
    base.max(required_version(graph))
}
pub fn asset_refs(graph: &Graph) -> impl Iterator<Item = String> + '_ {
    graph
        .sources
        .iter()
        .flat_map(|s| s.filters.iter())
        .filter_map(|f| f.settings.asset_id().map(str::to_owned))
}
fn allocate_id(graph: &mut Graph) -> String {
    loop {
        let id = format!("filter-{}", graph.next_id);
        graph.next_id += 1;
        if !graph
            .sources
            .iter()
            .any(|s| s.filters.iter().any(|f| f.id == id))
        {
            return id;
        }
    }
}
fn chain_mut<'a>(graph: &'a mut Graph, source_id: &str) -> anyhow::Result<&'a mut Vec<Filter>> {
    graph
        .sources
        .iter_mut()
        .find(|s| s.id == source_id)
        .map(|s| &mut s.filters)
        .ok_or_else(|| anyhow::anyhow!("SOURCE_UNAVAILABLE"))
}
fn position(chain: &[Filter], filter_id: &str) -> anyhow::Result<usize> {
    chain
        .iter()
        .position(|f| f.id == filter_id)
        .ok_or_else(|| anyhow::anyhow!("FILTER_UNAVAILABLE"))
}

/// Closed command surface. `op` names carry `video_filter` so they cannot be
/// confused with audio processing.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilterCommand {
    VideoFilterCapabilities,
    VideoFilters {
        source_id: String,
    },
    AddVideoFilter {
        source_id: String,
        kind: FilterKind,
    },
    UpdateVideoFilter {
        source_id: String,
        filter_id: String,
        settings: FilterSettings,
    },
    SetVideoFilterEnabled {
        source_id: String,
        filter_id: String,
        enabled: bool,
    },
    MoveVideoFilter {
        source_id: String,
        filter_id: String,
        index: u32,
    },
    RemoveVideoFilter {
        source_id: String,
        filter_id: String,
    },
    /// «Fondo virtual»: a simple control that edits the same chains.
    #[serde(untagged)]
    VirtualBackground(virtual_background::VirtualBackgroundCommand),
}
impl FilterCommand {
    pub fn query(&self) -> bool {
        match self {
            Self::VirtualBackground(command) => command.query(),
            _ => matches!(
                self,
                Self::VideoFilterCapabilities | Self::VideoFilters { .. }
            ),
        }
    }
    pub fn source_id(&self) -> Option<&str> {
        match self {
            Self::VideoFilterCapabilities => None,
            Self::VirtualBackground(command) => command.source_id(),
            Self::VideoFilters { source_id }
            | Self::AddVideoFilter { source_id, .. }
            | Self::UpdateVideoFilter { source_id, .. }
            | Self::SetVideoFilterEnabled { source_id, .. }
            | Self::MoveVideoFilter { source_id, .. }
            | Self::RemoveVideoFilter { source_id, .. } => Some(source_id),
        }
    }
    pub fn filter_id(&self) -> Option<&str> {
        match self {
            Self::UpdateVideoFilter { filter_id, .. }
            | Self::SetVideoFilterEnabled { filter_id, .. }
            | Self::MoveVideoFilter { filter_id, .. }
            | Self::RemoveVideoFilter { filter_id, .. } => Some(filter_id),
            _ => None,
        }
    }
    /// Pure edit of a proposed graph. Returns the id of an added filter.
    /// Nothing native is touched and the caller's graph is unchanged on error.
    pub fn edit(&self, graph: &mut Graph) -> anyhow::Result<Option<String>> {
        let mut added = None;
        match self {
            Self::VideoFilterCapabilities
            | Self::VideoFilters { .. }
            | Self::VirtualBackground(_) => {}
            Self::AddVideoFilter { source_id, kind } => {
                anyhow::ensure!(
                    chain_mut(graph, source_id)?.len() < MAX_FILTERS_PER_SOURCE,
                    "FILTER_LIMIT: at most {MAX_FILTERS_PER_SOURCE} filters per source"
                );
                let id = allocate_id(graph);
                chain_mut(graph, source_id)?.push(Filter {
                    id: id.clone(),
                    enabled: true,
                    settings: kind.defaults(),
                });
                added = Some(id);
            }
            Self::UpdateVideoFilter {
                source_id,
                filter_id,
                settings,
            } => {
                settings.validate()?;
                let chain = chain_mut(graph, source_id)?;
                let index = position(chain, filter_id)?;
                anyhow::ensure!(
                    chain[index].settings.kind() == settings.kind(),
                    "FILTER_KIND_IMMUTABLE: remove the filter and add another kind"
                );
                chain[index].settings = settings.clone();
            }
            Self::SetVideoFilterEnabled {
                source_id,
                filter_id,
                enabled,
            } => {
                let chain = chain_mut(graph, source_id)?;
                let index = position(chain, filter_id)?;
                chain[index].enabled = *enabled;
            }
            Self::MoveVideoFilter {
                source_id,
                filter_id,
                index,
            } => {
                let chain = chain_mut(graph, source_id)?;
                let from = position(chain, filter_id)?;
                anyhow::ensure!(
                    (*index as usize) < chain.len(),
                    "INVALID_FILTER_INDEX: index must address an existing position"
                );
                let filter = chain.remove(from);
                chain.insert(*index as usize, filter);
            }
            Self::RemoveVideoFilter {
                source_id,
                filter_id,
            } => {
                let chain = chain_mut(graph, source_id)?;
                let index = position(chain, filter_id)?;
                chain.remove(index);
            }
        }
        graph.validate()?;
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Command, parse_command};

    fn add(graph: &mut Graph, source: &str, kind: FilterKind) -> String {
        FilterCommand::AddVideoFilter {
            source_id: source.into(),
            kind,
        }
        .edit(graph)
        .unwrap()
        .unwrap()
    }
    fn order(graph: &Graph) -> Vec<FilterKind> {
        graph.sources[0]
            .filters
            .iter()
            .map(|f| f.settings.kind())
            .collect()
    }

    #[test]
    fn every_kind_has_valid_defaults_and_a_distinct_native_filter() {
        let mut native = BTreeSet::new();
        for kind in FilterKind::ALL {
            let settings = kind.defaults();
            assert_eq!(settings.kind(), kind);
            settings.validate().unwrap();
            assert!(native.insert(kind.native_id()));
            assert!(
                settings
                    .native_settings(Some("/managed/file"), (960, 540))
                    .is_object()
            );
            // The wire shape is exactly the typed shape: no optional fields.
            let wire = serde_json::to_value(&settings).unwrap();
            assert_eq!(wire["kind"], json!(kind));
            assert_eq!(
                serde_json::from_value::<FilterSettings>(wire).unwrap(),
                settings
            );
        }
        assert_eq!(native.len(), 14);
    }

    #[test]
    fn numeric_limits_are_enforced_at_both_edges() {
        let ok = |v: Value| serde_json::from_value::<FilterSettings>(v)?.validate();
        let chroma = |field: &str, value: Value| {
            let mut v = serde_json::to_value(FilterKind::ChromaKey.defaults()).unwrap();
            v[field] = value;
            v
        };
        for (field, low, high, below, above) in [
            ("similarity", json!(1), json!(1000), json!(0), json!(1001)),
            ("smoothness", json!(1), json!(1000), json!(0), json!(1001)),
            ("spill", json!(1), json!(1000), json!(0), json!(1001)),
            ("opacity", json!(0.0), json!(1.0), json!(-0.01), json!(1.01)),
            ("contrast", json!(-4.0), json!(4.0), json!(-4.1), json!(4.1)),
            (
                "brightness",
                json!(-1.0),
                json!(1.0),
                json!(-1.1),
                json!(1.1),
            ),
            ("gamma", json!(-1.0), json!(1.0), json!(-1.1), json!(1.1)),
            (
                "key_color",
                json!(0),
                json!(0xffffff),
                json!(-1),
                json!(0x1000000),
            ),
        ] {
            assert!(ok(chroma(field, low)).is_ok(), "{field} low");
            assert!(ok(chroma(field, high)).is_ok(), "{field} high");
            assert!(ok(chroma(field, below)).is_err(), "{field} below");
            assert!(ok(chroma(field, above)).is_err(), "{field} above");
        }
        assert!(ok(chroma("key", json!("red"))).is_err());
        assert!(ok(chroma("key", json!("custom"))).is_ok());
        for (value, valid) in [
            (
                json!({"kind":"crop","relative":true,"left":-4096,"top":0,"right":4096,"bottom":0,"width":0,"height":8192}),
                true,
            ),
            (
                json!({"kind":"crop","relative":true,"left":-4097,"top":0,"right":0,"bottom":0,"width":0,"height":0}),
                false,
            ),
            (
                json!({"kind":"crop","relative":false,"left":0,"top":0,"right":0,"bottom":0,"width":8193,"height":0}),
                false,
            ),
            (
                json!({"kind":"luma_key","luma_max":0.2,"luma_min":0.3,"luma_max_smooth":0.0,"luma_min_smooth":0.0}),
                false,
            ),
            (
                json!({"kind":"color_correction","gamma":3.0,"contrast":-4.0,"brightness":1.0,"saturation":5.0,"hue_shift":-180.0,"opacity":0.0,"color_multiply":16777215,"color_add":0}),
                true,
            ),
            (
                json!({"kind":"color_correction","gamma":3.0,"contrast":-4.0,"brightness":1.0,"saturation":5.1,"hue_shift":-180.0,"opacity":0.0,"color_multiply":16777215,"color_add":0}),
                false,
            ),
            (json!({"kind":"sharpen","sharpness":1.0}), true),
            (json!({"kind":"sharpen","sharpness":1.5}), false),
            (json!({"kind":"render_delay","delay_ms":500}), true),
            (json!({"kind":"render_delay","delay_ms":501}), false),
            (json!({"kind":"blur","radius":64.0}), true),
            (json!({"kind":"blur","radius":64.5}), false),
            (
                json!({"kind":"scroll","speed_x":500.0,"speed_y":-500.0,"limit_width":8192,"limit_height":null,"looping":false}),
                true,
            ),
            (
                json!({"kind":"scroll","speed_x":501.0,"speed_y":0.0,"limit_width":null,"limit_height":null,"looping":true}),
                false,
            ),
            (
                json!({"kind":"scroll","speed_x":0.0,"speed_y":0.0,"limit_width":0,"limit_height":null,"looping":true}),
                false,
            ),
            (
                json!({"kind":"scale","target":{"mode":"size","width":4096,"height":16},"sampling":"lanczos","undistort":true}),
                true,
            ),
            (
                json!({"kind":"scale","target":{"mode":"size","width":4097,"height":16},"sampling":"lanczos","undistort":true}),
                false,
            ),
            (
                json!({"kind":"scale","target":{"mode":"aspect_ratio","width":0,"height":9},"sampling":"area","undistort":false}),
                false,
            ),
            (
                json!({"kind":"lut","lut":{"source":"bundled","name":"grayscale"},"amount":0.5,"passthrough_alpha":true}),
                true,
            ),
            (
                json!({"kind":"lut","lut":{"source":"bundled","name":"grayscale"},"amount":1.5,"passthrough_alpha":true}),
                false,
            ),
            (
                json!({"kind":"lut","lut":{"source":"asset","asset_id":"../../etc/passwd"},"amount":1.0,"passthrough_alpha":false}),
                false,
            ),
            (
                json!({"kind":"image_mask","mode":"blend_add","asset_id":"/tmp/mask.png","color":0,"opacity":1.0,"stretch":false}),
                false,
            ),
        ] {
            assert_eq!(ok(value.clone()).is_ok(), valid, "{value}");
        }
        // Non-finite values cannot arrive through JSON, but typed callers can build them.
        assert!(
            FilterSettings::Blur { radius: f32::NAN }
                .validate()
                .is_err()
        );
        assert!(
            FilterSettings::Sharpen {
                sharpness: f32::INFINITY
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn commands_never_accept_plugin_ids_paths_or_raw_settings() {
        for value in [
            // Unknown kind / arbitrary OBS plugin id.
            json!({"op":"add_video_filter","source_id":"main","kind":"noise_suppress_filter_v2"}),
            json!({"op":"add_video_filter","source_id":"main","kind":"chroma_key","obs_id":"x"}),
            // Raw OBS settings object.
            json!({"op":"update_video_filter","source_id":"main","filter_id":"filter-2","settings":{"key_color_type":"green","similarity":400}}),
            // A filesystem path where a managed asset or bundled name is expected.
            json!({"op":"update_video_filter","source_id":"main","filter_id":"filter-2","settings":{"kind":"lut","image_path":"/etc/hosts","amount":1.0,"passthrough_alpha":false}}),
            json!({"op":"update_video_filter","source_id":"main","filter_id":"filter-2","settings":{"kind":"lut","lut":{"source":"bundled","name":"../../secret"},"amount":1.0,"passthrough_alpha":false}}),
            // Extra and missing fields.
            json!({"op":"update_video_filter","source_id":"main","filter_id":"filter-2","settings":{"kind":"sharpen","sharpness":0.5,"extra":1}}),
            json!({"op":"update_video_filter","source_id":"main","filter_id":"filter-2","settings":{"kind":"blur"}}),
            json!({"op":"move_video_filter","source_id":"main","filter_id":"filter-2","index":-1}),
            json!({"op":"set_video_filter_enabled","source_id":"main","filter_id":"filter-2"}),
        ] {
            assert!(parse_command(value.clone()).is_err(), "{value}");
        }
        let accepted = parse_command(json!({"op":"update_video_filter","source_id":"main","filter_id":"filter-2","settings":{"kind":"blur","radius":4.5}})).unwrap();
        assert!(matches!(
            accepted,
            Command::Filter(FilterCommand::UpdateVideoFilter { .. })
        ));
        assert!(matches!(
            parse_command(json!({"op":"video_filter_capabilities"})).unwrap(),
            Command::Filter(FilterCommand::VideoFilterCapabilities)
        ));
    }

    #[test]
    fn chain_keeps_stable_ids_through_add_move_toggle_update_and_remove() {
        let mut graph = Graph::default();
        let a = add(&mut graph, "main", FilterKind::Crop);
        let b = add(&mut graph, "main", FilterKind::ColorCorrection);
        let c = add(&mut graph, "main", FilterKind::Blur);
        assert_eq!(
            order(&graph),
            [
                FilterKind::Crop,
                FilterKind::ColorCorrection,
                FilterKind::Blur
            ]
        );
        assert!(a != b && b != c && a != c);
        // Ids are unique across sources and never reused after removal.
        let other = add(&mut graph, "overlay", FilterKind::Sharpen);
        assert!(![&a, &b, &c].contains(&&other));

        let command = |op: FilterCommand, graph: &mut Graph| op.edit(graph);
        command(
            FilterCommand::MoveVideoFilter {
                source_id: "main".into(),
                filter_id: c.clone(),
                index: 0,
            },
            &mut graph,
        )
        .unwrap();
        assert_eq!(
            order(&graph),
            [
                FilterKind::Blur,
                FilterKind::Crop,
                FilterKind::ColorCorrection
            ]
        );
        command(
            FilterCommand::MoveVideoFilter {
                source_id: "main".into(),
                filter_id: c.clone(),
                index: 2,
            },
            &mut graph,
        )
        .unwrap();
        assert_eq!(
            order(&graph),
            [
                FilterKind::Crop,
                FilterKind::ColorCorrection,
                FilterKind::Blur
            ]
        );
        assert!(
            command(
                FilterCommand::MoveVideoFilter {
                    source_id: "main".into(),
                    filter_id: c.clone(),
                    index: 3,
                },
                &mut graph,
            )
            .unwrap_err()
            .to_string()
            .starts_with("INVALID_FILTER_INDEX")
        );
        command(
            FilterCommand::SetVideoFilterEnabled {
                source_id: "main".into(),
                filter_id: b.clone(),
                enabled: false,
            },
            &mut graph,
        )
        .unwrap();
        assert!(!graph.sources[0].filters[1].enabled);
        assert_eq!(graph.sources[0].filters[1].id, b);

        command(
            FilterCommand::UpdateVideoFilter {
                source_id: "main".into(),
                filter_id: c.clone(),
                settings: FilterSettings::Blur { radius: 20. },
            },
            &mut graph,
        )
        .unwrap();
        assert_eq!(
            graph.sources[0].filters[2].settings,
            FilterSettings::Blur { radius: 20. }
        );
        // Kind is immutable and a rejected edit leaves the proposal's source intact.
        let before = graph.sources[0].filters.clone();
        for rejected in [
            FilterCommand::UpdateVideoFilter {
                source_id: "main".into(),
                filter_id: c.clone(),
                settings: FilterSettings::Sharpen { sharpness: 0.5 },
            },
            FilterCommand::UpdateVideoFilter {
                source_id: "main".into(),
                filter_id: c.clone(),
                settings: FilterSettings::Blur { radius: 65. },
            },
            FilterCommand::RemoveVideoFilter {
                source_id: "main".into(),
                filter_id: other.clone(),
            },
            FilterCommand::RemoveVideoFilter {
                source_id: "missing".into(),
                filter_id: a.clone(),
            },
        ] {
            let mut proposal = graph.clone();
            assert!(rejected.edit(&mut proposal).is_err());
        }
        assert_eq!(graph.sources[0].filters, before);

        command(
            FilterCommand::RemoveVideoFilter {
                source_id: "main".into(),
                filter_id: a.clone(),
            },
            &mut graph,
        )
        .unwrap();
        assert_eq!(
            graph.sources[0]
                .filters
                .iter()
                .map(|f| f.id.clone())
                .collect::<Vec<_>>(),
            [b, c]
        );
        let again = add(&mut graph, "main", FilterKind::Crop);
        assert_ne!(again, a);
    }

    #[test]
    fn chain_is_bounded_and_graph_validation_rejects_forged_chains() {
        let mut graph = Graph::default();
        for _ in 0..MAX_FILTERS_PER_SOURCE {
            add(&mut graph, "main", FilterKind::Sharpen);
        }
        let mut proposal = graph.clone();
        assert!(
            FilterCommand::AddVideoFilter {
                source_id: "main".into(),
                kind: FilterKind::Sharpen
            }
            .edit(&mut proposal)
            .unwrap_err()
            .to_string()
            .starts_with("FILTER_LIMIT")
        );
        graph.validate().unwrap();
        // A hand-edited project cannot smuggle duplicate ids, foreign id
        // shapes, out-of-range settings or an oversized chain.
        let mut duplicate = graph.clone();
        let copied = duplicate.sources[0].filters[0].clone();
        duplicate.sources[1].filters.push(copied);
        assert!(duplicate.validate().is_err());
        let mut shape = graph.clone();
        shape.sources[0].filters[0].id = "main".into();
        assert!(shape.validate().is_err());
        let mut range = graph.clone();
        range.sources[0].filters[0].settings = FilterSettings::Sharpen { sharpness: 2. };
        assert!(range.validate().is_err());
        let mut long = graph.clone();
        long.sources[0].filters.push(Filter {
            id: "filter-999".into(),
            enabled: true,
            settings: FilterKind::Sharpen.defaults(),
        });
        assert!(long.validate().is_err());
    }

    #[test]
    fn native_settings_use_libobs_colour_order_units_and_resolved_files() {
        assert_eq!(native_color(0x112233), 0x332211);
        let chroma = FilterSettings::ChromaKey {
            key: KeyColor::Custom,
            key_color: 0xff8000,
            similarity: 420,
            smoothness: 90,
            spill: 110,
            opacity: 0.75,
            contrast: 0.5,
            brightness: -0.25,
            gamma: 0.1,
        }
        .native_settings(None, (960, 540));
        assert_eq!(chroma["key_color_type"], "custom");
        assert_eq!(chroma["key_color"], 0x0080ff);
        assert_eq!(chroma["similarity"], 420);
        assert_eq!(chroma["opacity"], 0.75);
        assert_eq!(chroma["gamma"], 0.1);
        let lut = FilterKind::Lut
            .defaults()
            .native_settings(Some("/app/LUTs/original.png"), (960, 540));
        assert_eq!(lut["image_path"], "/app/LUTs/original.png");
        assert_eq!(lut["clut_amount"], 1.0);
        let mask = FilterKind::ImageMask
            .defaults()
            .native_settings(None, (960, 540));
        assert_eq!(mask["type"], "mask_color_filter.effect");
        assert_eq!(mask["image_path"], "");
        for (target, expected) in [
            (ScaleTarget::Canvas, "1280x720"),
            (
                ScaleTarget::Size {
                    width: 640,
                    height: 360,
                },
                "640x360",
            ),
            (
                ScaleTarget::AspectRatio {
                    width: 4,
                    height: 3,
                },
                "4:3",
            ),
        ] {
            let scale = FilterSettings::Scale {
                target,
                sampling: Sampling::Area,
                undistort: false,
            }
            .native_settings(None, (1280, 720));
            assert_eq!(scale["resolution"], expected);
            assert_eq!(scale["sampling"], "area");
        }
        let scroll = FilterSettings::Scroll {
            speed_x: 50.,
            speed_y: 0.,
            limit_width: Some(320),
            limit_height: None,
            looping: false,
        }
        .native_settings(None, (960, 540));
        assert_eq!(scroll["limit_cx"], true);
        assert_eq!(scroll["cx"], 320);
        assert_eq!(scroll["limit_cy"], false);
        assert_eq!(scroll["loop"], false);
        let crop = FilterSettings::Crop {
            relative: false,
            left: 10,
            top: 20,
            right: 0,
            bottom: 0,
            width: 300,
            height: 200,
        }
        .native_settings(None, (960, 540));
        assert_eq!(crop["relative"], false);
        assert_eq!(
            (crop["cx"].as_u64(), crop["cy"].as_u64()),
            (Some(300), Some(200))
        );
    }

    #[test]
    fn project_v7_persists_chains_and_older_projects_still_load() {
        use crate::core::{Project, parse_project, serialize_project};
        // Every pre-filter project keeps its version and bytes.
        let legacy = Project::default();
        let legacy_bytes = serialize_project(&legacy).unwrap();
        assert!(!String::from_utf8_lossy(&legacy_bytes).contains("filters"));
        let reloaded = parse_project(&legacy_bytes).unwrap();
        assert_eq!(reloaded.version, 3);
        assert!(!any(reloaded.graph.as_ref().unwrap()));

        let mut graph = Graph::default();
        let crop = add(&mut graph, "main", FilterKind::Crop);
        let key = add(&mut graph, "main", FilterKind::ChromaKey);
        let blur = add(&mut graph, "overlay", FilterKind::Blur);
        FilterCommand::SetVideoFilterEnabled {
            source_id: "main".into(),
            filter_id: key.clone(),
            enabled: false,
        }
        .edit(&mut graph)
        .unwrap();
        FilterCommand::MoveVideoFilter {
            source_id: "main".into(),
            filter_id: key.clone(),
            index: 0,
        }
        .edit(&mut graph)
        .unwrap();
        let project = Project {
            version: schema_version(&graph, 3),
            graph: Some(graph.clone()),
            ..Project::default()
        };
        assert_eq!(project.version, PROJECT_VERSION);
        let bytes = serialize_project(&project).unwrap();
        let loaded = parse_project(&bytes).unwrap();
        let loaded_graph = loaded.graph.as_ref().unwrap();
        assert_eq!(loaded.version, 7);
        assert_eq!(
            loaded_graph.sources[0]
                .filters
                .iter()
                .map(|f| (f.id.clone(), f.enabled))
                .collect::<Vec<_>>(),
            [(key.clone(), false), (crop.clone(), true)]
        );
        assert_eq!(loaded_graph.sources[1].filters[0].id, blur);
        assert_eq!(loaded_graph.sources[0].filters, graph.sources[0].filters);
        // Saving what was loaded is byte-identical: no drift in number spelling.
        assert_eq!(serialize_project(&loaded).unwrap(), bytes);

        // A chain may not hide inside an older schema, in memory or on disk.
        for version in [3, 4, 6] {
            let downgraded = Project {
                version,
                capture_safe_scene: None,
                ..project.clone()
            };
            assert!(serialize_project(&downgraded).is_err(), "v{version}");
        }
        let mut document: Value = serde_json::from_slice(&bytes).unwrap();
        document["version"] = json!(3);
        assert!(parse_project(&serde_json::to_vec(&document).unwrap()).is_err());
        // Stored chains get the same validation as commands.
        for (pointer, value) in [
            ("/graph/sources/0/filters/1/settings/left", json!(99999)),
            ("/graph/sources/0/filters/1/settings/obs_id", json!("x")),
            ("/graph/sources/0/filters/1/id", json!("filter-x")),
            (
                "/graph/sources/1/filters/0/settings",
                json!({"kind":"raw","settings":{"path":"/etc/hosts"}}),
            ),
        ] {
            let mut forged: Value = serde_json::from_slice(&bytes).unwrap();
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            forged.pointer_mut(parent).unwrap()[key] = value;
            assert!(
                parse_project(&serde_json::to_vec(&forged).unwrap())
                    .and_then(|p| p.graph.unwrap().validate())
                    .is_err(),
                "{pointer}"
            );
        }
        // v7 without filters stays loadable (a chain emptied by hand).
        let mut empty: Value = serde_json::from_slice(&bytes).unwrap();
        for source in empty["graph"]["sources"].as_array_mut().unwrap() {
            source.as_object_mut().unwrap().remove("filters");
        }
        assert!(parse_project(&serde_json::to_vec(&empty).unwrap()).is_ok());
    }

    #[test]
    fn graph_serialization_omits_empty_chains_and_roundtrips_order() {
        let mut graph = Graph::default();
        let plain = serde_json::to_value(&graph).unwrap();
        assert!(plain["sources"][0].get("filters").is_none());
        assert_eq!(schema_version(&graph, 3), 3);
        add(&mut graph, "main", FilterKind::Scroll);
        add(&mut graph, "main", FilterKind::Lut);
        let stored = serde_json::to_vec(&graph).unwrap();
        let loaded: Graph = serde_json::from_slice(&stored).unwrap();
        loaded.validate().unwrap();
        assert_eq!(loaded.sources[0].filters, graph.sources[0].filters);
        assert_eq!(order(&loaded), [FilterKind::Scroll, FilterKind::Lut]);
        assert_eq!(schema_version(&loaded, 3), 7);
        assert_eq!(schema_version(&loaded, 6), 7);
        assert!(asset_refs(&loaded).next().is_none());
        let asset = format!("asset-{}", "a".repeat(64));
        let mut with_asset = loaded.clone();
        with_asset.sources[0].filters[1].settings = FilterSettings::Lut {
            lut: LutSource::Asset {
                asset_id: asset.clone(),
            },
            amount: 1.,
            passthrough_alpha: false,
        };
        with_asset.validate().unwrap();
        assert_eq!(asset_refs(&with_asset).collect::<Vec<_>>(), [asset]);
    }
}
