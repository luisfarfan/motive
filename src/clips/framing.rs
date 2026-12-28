//! Which part of a finished picture a vertical clip keeps. Pure geometry: it
//! turns a preset and the source size into one FFmpeg filter graph.
use crate::{
    core::Variant,
    recordings::{LibraryError, error},
    scene::Graph,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const WIDTH: u32 = 1080;
pub const HEIGHT: u32 = 1920;
/// Preview picture, the same graph at a third of the size.
pub const STILL: (u32, u32) = (360, 640);
type Result<T> = std::result::Result<T, LibraryError>;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "area", rename_all = "snake_case", deny_unknown_fields)]
pub enum Region {
    /// The whole picture.
    Full,
    /// The largest centred square.
    Center,
    /// Where the current project places this layer in 16:9.
    Layer { layer_id: String },
}
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "preset", rename_all = "snake_case", deny_unknown_fields)]
pub enum Framing {
    #[default]
    CenterCrop,
    FollowLayer {
        layer_id: String,
    },
    Stacked {
        top: Region,
        bottom: Region,
    },
}
impl Framing {
    pub fn layers(&self) -> Vec<&str> {
        let regions: &[&Region] = match self {
            Self::CenterCrop => &[],
            Self::FollowLayer { layer_id } => return vec![layer_id],
            Self::Stacked { top, bottom } => &[top, bottom],
        };
        regions
            .iter()
            .filter_map(|region| match region {
                Region::Layer { layer_id } => Some(layer_id.as_str()),
                Region::Full | Region::Center => None,
            })
            .collect()
    }
}

/// A rectangle as fractions of the picture.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}
/// Layer rectangles taken when the clip is requested, so later edits to the
/// project cannot move a queued clip.
pub type Areas = BTreeMap<String, Area>;

/// Areas of the layers a framing names. One that is missing or outside the
/// picture is left out: it only matters if the source turns out to be 16:9.
pub fn locate(framing: &Framing, graph: &Graph) -> Areas {
    let (width, height) = crate::core::video::layout_dimensions(Variant::Horizontal);
    let (width, height) = (f64::from(width), f64::from(height));
    framing
        .layers()
        .into_iter()
        .filter_map(|id| {
            let layer = graph
                .scenes
                .iter()
                .flat_map(|scene| &scene.layers)
                .find(|layer| layer.id == id)?;
            let t = &layer.layouts.horizontal;
            let (x, y) = (f64::from(t.x), f64::from(t.y));
            let left = x.clamp(0., width);
            let top = y.clamp(0., height);
            let right = (x + f64::from(t.width)).clamp(0., width);
            let bottom = (y + f64::from(t.height)).clamp(0., height);
            (right - left >= 8. && bottom - top >= 8.).then(|| {
                let area = Area {
                    x: left / width,
                    y: top / height,
                    width: (right - left) / width,
                    height: (bottom - top) / height,
                };
                (id.to_owned(), area)
            })
        })
        .collect()
}

/// Pixels of the source, always even so chroma never shifts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Crop {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}
impl Crop {
    fn new(source: (u32, u32), x: f64, y: f64, width: f64, height: f64) -> Self {
        let even = |v: f64| (v.max(0.).round() as u32) & !1;
        let (w, h) = (source.0 & !1, source.1 & !1);
        let width = even(width).clamp(2, w);
        let height = even(height).clamp(2, h);
        Self {
            x: even(x).min(w - width),
            y: even(y).min(h - height),
            width,
            height,
        }
    }
    fn filter(self) -> String {
        format!("crop={}:{}:{}:{}", self.width, self.height, self.x, self.y)
    }
}
/// The smallest 9:16 window that holds the area, inside the picture. An area
/// too wide for the picture height keeps its centre and loses its sides.
fn window(source: (u32, u32), area: Area) -> Crop {
    let (w, h) = (f64::from(source.0), f64::from(source.1));
    let ratio = f64::from(WIDTH) / f64::from(HEIGHT);
    let height = (area.height * h).max(area.width * w / ratio).min(h);
    let width = (height * ratio).min(w);
    let x = (area.x + area.width / 2.) * w - width / 2.;
    let y = (area.y + area.height / 2.) * h - height / 2.;
    Crop::new(
        source,
        x.clamp(0., w - width),
        y.clamp(0., h - height),
        width,
        height,
    )
}
const FULL: Area = Area {
    x: 0.,
    y: 0.,
    width: 1.,
    height: 1.,
};
fn region(source: (u32, u32), region: &Region, areas: &Areas) -> Result<Crop> {
    let (w, h) = (f64::from(source.0), f64::from(source.1));
    Ok(match region {
        Region::Full => Crop::new(source, 0., 0., w, h),
        Region::Center => {
            let side = w.min(h);
            Crop::new(source, (w - side) / 2., (h - side) / 2., side, side)
        }
        Region::Layer { layer_id } => {
            let a = areas.get(layer_id).ok_or(error("CLIP_LAYER_MISSING"))?;
            Crop::new(source, a.x * w, a.y * h, a.width * w, a.height * h)
        }
    })
}
/// Each picture at full width unless both together would not fit; then the
/// taller one gives way, never below half of the clip.
fn stack(top: Crop, bottom: Crop) -> [(u32, u32); 2] {
    let natural = |c: Crop| f64::from(WIDTH) * f64::from(c.height) / f64::from(c.width);
    let (a, b) = (natural(top), natural(bottom));
    let (half, all) = (f64::from(HEIGHT) / 2., f64::from(HEIGHT));
    let fit = |own: f64, other: f64| own.min(all - other.min(half));
    let size = |c: Crop, height: f64| {
        let width = height * f64::from(c.width) / f64::from(c.height);
        (
            (width.round() as u32 & !1).clamp(2, WIDTH),
            (height.round() as u32 & !1).clamp(2, HEIGHT),
        )
    };
    [size(top, fit(a, b)), size(bottom, fit(b, a))]
}

/// Portrait material is only trimmed; any other shape follows the framing.
pub fn is_vertical(source: (u32, u32)) -> bool {
    source.1 > source.0
}

/// The complete video graph, ending in 1080x1920 or in the preview picture.
pub fn graph(
    source: (u32, u32),
    fps: u32,
    framing: &Framing,
    areas: &Areas,
    still: bool,
) -> Result<String> {
    if source.0 < 16 || source.1 < 16 {
        return Err(error("CLIP_SOURCE_UNSUPPORTED"));
    }
    let fill = |crop: Crop| format!("{},scale={WIDTH}:{HEIGHT}:flags=lanczos", crop.filter());
    let body = match framing {
        _ if is_vertical(source) => fill(window(source, FULL)),
        Framing::CenterCrop => fill(window(source, FULL)),
        Framing::FollowLayer { layer_id } => fill(window(
            source,
            *areas.get(layer_id).ok_or(error("CLIP_LAYER_MISSING"))?,
        )),
        Framing::Stacked { top, bottom } => {
            let crops = [region(source, top, areas)?, region(source, bottom, areas)?];
            let [a, b] = stack(crops[0], crops[1]);
            // Equal space above, between and below.
            let gap = (HEIGHT - a.1 - b.1) / 3 & !1;
            let left = |width: u32| (WIDTH - width) / 2 & !1;
            format!(
                "split=3[back][top][bottom];\
                 [back]{},scale=270:480:flags=bilinear,gblur=sigma=12:steps=2,\
                 eq=brightness=-0.08,scale={WIDTH}:{HEIGHT}:flags=bicubic[fill];\
                 [top]{},scale={}:{}:flags=lanczos[a];\
                 [bottom]{},scale={}:{}:flags=lanczos[b];\
                 [fill][a]overlay={}:{gap}[one];\
                 [one][b]overlay={}:{}",
                window(source, FULL).filter(),
                crops[0].filter(),
                a.0,
                a.1,
                crops[1].filter(),
                b.0,
                b.1,
                left(a.0),
                left(b.0),
                gap + a.1 + gap,
            )
        }
    };
    let end = if still {
        format!(
            "scale={}:{}:flags=area,setsar=1,format=rgba",
            STILL.0, STILL.1
        )
    } else {
        "setsar=1,format=yuv420p".into()
    };
    Ok(format!("[in]fps={fps}:start_time=0,{body},{end}[out]"))
}

#[cfg(test)]
mod tests {
    use super::*;
    const HD: (u32, u32) = (1920, 1080);
    fn area(x: f64, y: f64, width: f64, height: f64) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }
    fn inside(crop: Crop, source: (u32, u32)) -> bool {
        crop.x + crop.width <= source.0
            && crop.y + crop.height <= source.1
            && [crop.x, crop.y, crop.width, crop.height]
                .iter()
                .all(|v| v % 2 == 0)
    }
    #[test]
    fn center_crop_uses_the_full_height_of_every_production_size() {
        assert_eq!(
            window(HD, FULL),
            Crop {
                x: 656,
                y: 0,
                width: 608,
                height: 1080
            }
        );
        for source in [(960, 540), (1280, 720), HD] {
            let crop = window(source, FULL);
            assert!(inside(crop, source), "{crop:?}");
            assert_eq!(crop.height, source.1);
        }
    }
    #[test]
    fn a_followed_layer_stays_whole_and_inside_the_picture() {
        // The default secondary camera, top right: 288x162 at 640,32 of 960x540.
        let camera = area(640. / 960., 32. / 540., 288. / 960., 162. / 540.);
        let crop = window(HD, camera);
        assert!(inside(crop, HD), "{crop:?}");
        assert!(crop.x <= 1280 && crop.x + crop.width >= 1280 + 576);
        assert!(crop.y <= 64 && crop.y + crop.height >= 64 + 324);
        // Corners never push the window outside.
        for corner in [area(0., 0., 0.1, 0.1), area(0.9, 0.9, 0.1, 0.1)] {
            assert!(inside(window(HD, corner), HD));
        }
        // Too wide to fit: full height around its centre.
        let wide = window(HD, area(0., 0.5, 0.8, 0.4));
        assert_eq!((wide.height, wide.y), (1080, 0));
        assert!((wide.x + wide.width / 2).abs_diff(768) <= 2);
    }
    #[test]
    fn stacked_pictures_keep_their_shape_and_fit() {
        let full = region(HD, &Region::Full, &Areas::new()).unwrap();
        let square = region(HD, &Region::Center, &Areas::new()).unwrap();
        assert_eq!(stack(full, full), [(1080, 608), (1080, 608)]);
        assert_eq!(stack(full, square), [(1080, 608), (1080, 1080)]);
        for (top, bottom) in [(square, square), (window(HD, FULL), full)] {
            let [a, b] = stack(top, bottom);
            assert!(a.1 + b.1 <= HEIGHT && a.0 <= WIDTH && b.0 <= WIDTH);
            for (size, crop) in [(a, top), (b, bottom)] {
                let (got, want) = (
                    f64::from(size.0) / f64::from(size.1),
                    f64::from(crop.width) / f64::from(crop.height),
                );
                assert!((got / want - 1.).abs() < 0.01, "{got} {want}");
            }
        }
    }
    #[test]
    fn layers_are_located_in_the_horizontal_layout_and_clipped() {
        let mut project = Graph::default();
        let framing = Framing::Stacked {
            top: Region::Layer {
                layer_id: "overlay-layer".into(),
            },
            bottom: Region::Layer {
                layer_id: "gone".into(),
            },
        };
        let areas = locate(&framing, &project);
        assert_eq!(areas.len(), 1);
        assert_eq!(areas["overlay-layer"].width, 320. / 960.);
        project.scenes[0].layers[1].layouts.horizontal.x = -300.;
        let clipped = locate(&framing, &project)["overlay-layer"];
        assert_eq!((clipped.x, clipped.width), (0., 20. / 960.));
        project.scenes[0].layers[1].layouts.horizontal.x = 2000.;
        assert!(locate(&framing, &project).is_empty());
    }
    #[test]
    fn portrait_sources_ignore_the_framing_and_others_need_their_layer() {
        let framing = Framing::FollowLayer {
            layer_id: "gone".into(),
        };
        let vertical = graph((540, 960), 30, &framing, &Areas::new(), false).unwrap();
        assert!(vertical.contains("crop=540:960:0:0,scale=1080:1920"));
        assert_eq!(
            graph(HD, 30, &framing, &Areas::new(), false)
                .unwrap_err()
                .code,
            "CLIP_LAYER_MISSING"
        );
    }
}
