//! The caption overlay's saved look. What is said is live data: it never enters
//! the project, its revision or `status`.
use super::{color, dimensions, opacity};
use crate::scene::{Layouts, Transform};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptionStyle {
    /// A dark box as wide as each line.
    #[default]
    Box,
    /// One dark band behind every line.
    Band,
    /// White text with a black edge directly over the picture.
    Outline,
}
impl CaptionStyle {
    pub const ALL: [Self; 3] = [Self::Box, Self::Band, Self::Outline];
    pub fn label(self) -> &'static str {
        match self {
            Self::Box => "Caja por línea",
            Self::Band => "Franja",
            Self::Outline => "Texto con borde",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Caption {
    pub style: CaptionStyle,
    pub width: u32,
    pub height: u32,
    pub size: u32,
    pub max_lines: u32,
    /// Longest time a phrase stays after its last change.
    pub hold_seconds: u32,
    pub color: u32,
    pub background: u32,
    pub background_opacity: f32,
    pub opacity: f32,
}
impl Caption {
    pub fn preset(style: CaptionStyle) -> Self {
        Self {
            style,
            width: 960,
            height: 200,
            size: 44,
            max_lines: 2,
            hold_seconds: 4,
            color: 0xffffff,
            background: 0x0b1218,
            background_opacity: match style {
                CaptionStyle::Box => 0.86,
                CaptionStyle::Band => 0.78,
                CaptionStyle::Outline => 0.,
            },
            opacity: 1.,
        }
    }
    /// Another look for the same box, text size and time.
    pub fn restyled(&self, style: CaptionStyle) -> Self {
        Self {
            width: self.width,
            height: self.height,
            size: self.size,
            max_lines: self.max_lines,
            hold_seconds: self.hold_seconds,
            ..Self::preset(style)
        }
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        dimensions(self.width, self.height)?;
        color(self.color)?;
        color(self.background)?;
        opacity(self.opacity)?;
        opacity(self.background_opacity)?;
        anyhow::ensure!(
            self.width >= 320
                && (16..=96).contains(&self.size)
                && (1..=2).contains(&self.max_lines)
                && (1..=10).contains(&self.hold_seconds)
                // Every line fits whole: 1.3 of line height plus the padding.
                && self.size * self.max_lines * 13 / 10 + self.size / 2 <= self.height
                && self.size * 10 <= self.width,
            "CAPTION_LAYOUT_LIMIT"
        );
        Ok(())
    }
}
/// Low and centred in 16:9, inside the 5 % safe margin. In 9:16, wide and
/// above the lower quarter, where phone apps draw their own text and buttons.
/// Both keep the preset's proportion, so nothing is letterboxed.
pub fn layouts(order: u32) -> Layouts {
    Layouts {
        horizontal: Transform::rect(200., 393., 560., 116.666_67, order),
        vertical: Transform::rect(30., 600., 480., 100., order),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::overlays::Definition;

    #[test]
    fn presets_and_layouts_are_valid_and_keep_their_proportion() {
        for style in CaptionStyle::ALL {
            let caption = Caption::preset(style);
            Definition::Caption {
                caption: caption.clone(),
            }
            .validate()
            .unwrap();
            for layout in [layouts(3).horizontal, layouts(3).vertical] {
                layout.validate().unwrap();
                let ratio = layout.width / layout.height;
                assert!((ratio - caption.width as f32 / caption.height as f32).abs() < 0.001);
            }
        }
        let (wide, tall) = (layouts(0).horizontal, layouts(0).vertical);
        assert!(wide.y + wide.height <= 540. * 0.95 && wide.x >= 960. * 0.05);
        assert!(tall.y + tall.height <= 960. * 0.75 && tall.x >= 540. * 0.05);
    }
    #[test]
    fn restyling_keeps_the_box_and_the_time() {
        let mut caption = Caption::preset(CaptionStyle::Box);
        (caption.size, caption.max_lines, caption.hold_seconds) = (36, 1, 7);
        let next = caption.restyled(CaptionStyle::Outline);
        assert_eq!((next.size, next.max_lines, next.hold_seconds), (36, 1, 7));
        assert_eq!(next.background_opacity, 0.);
    }
    #[test]
    fn limits_keep_every_line_whole_and_the_time_bounded() {
        for change in [
            |c: &mut Caption| c.max_lines = 3,
            |c: &mut Caption| c.max_lines = 0,
            |c: &mut Caption| c.hold_seconds = 0,
            |c: &mut Caption| c.hold_seconds = 11,
            |c: &mut Caption| c.height = 100,
            |c: &mut Caption| c.size = 97,
            |c: &mut Caption| c.opacity = f32::NAN,
        ] {
            let mut caption = Caption::preset(CaptionStyle::Box);
            change(&mut caption);
            assert!(caption.validate().is_err());
        }
    }
}
