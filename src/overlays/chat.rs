//! The chat overlay's saved look. Messages are live data: they never enter the
//! project, its revision or `status`.
use super::{color, dimensions, opacity};
use crate::scene::{Layouts, Transform};
use serde::{Deserialize, Serialize};

pub const MAX_MESSAGES: u32 = 20;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatStyle {
    /// One rounded card per message.
    #[default]
    Cards,
    /// One panel behind the whole list.
    Panel,
    /// Shadowed text directly over the picture.
    Minimal,
}
impl ChatStyle {
    pub const ALL: [Self; 3] = [Self::Cards, Self::Panel, Self::Minimal];
    pub fn label(self) -> &'static str {
        match self {
            Self::Cards => "Tarjetas",
            Self::Panel => "Panel",
            Self::Minimal => "Solo texto",
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Chat {
    pub style: ChatStyle,
    pub width: u32,
    pub height: u32,
    pub size: u32,
    pub max_messages: u32,
    /// 0 keeps a message until newer ones push it out.
    pub lifetime_seconds: u32,
    pub show_platform: bool,
    pub color: u32,
    pub accent: u32,
    pub background: u32,
    pub background_opacity: f32,
    pub opacity: f32,
}
impl Chat {
    pub fn preset(style: ChatStyle) -> Self {
        Self {
            style,
            width: 640,
            height: 800,
            size: 28,
            max_messages: 8,
            lifetime_seconds: 0,
            show_platform: true,
            color: 0xf4f7fa,
            accent: 0x33e8b5,
            background: 0x111e29,
            background_opacity: match style {
                ChatStyle::Cards => 0.82,
                ChatStyle::Panel => 0.7,
                ChatStyle::Minimal => 0.,
            },
            opacity: 1.,
        }
    }
    /// Another look for the same box, limits and text size.
    pub fn restyled(&self, style: ChatStyle) -> Self {
        Self {
            width: self.width,
            height: self.height,
            size: self.size,
            max_messages: self.max_messages,
            lifetime_seconds: self.lifetime_seconds,
            show_platform: self.show_platform,
            ..Self::preset(style)
        }
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        dimensions(self.width, self.height)?;
        for value in [self.color, self.accent, self.background] {
            color(value)?;
        }
        opacity(self.opacity)?;
        opacity(self.background_opacity)?;
        anyhow::ensure!(
            self.width >= 200
                && self.height >= 120
                && (14..=64).contains(&self.size)
                && self.size * 5 <= self.height
                && self.size * 8 <= self.width
                && (1..=MAX_MESSAGES).contains(&self.max_messages)
                && self.lifetime_seconds <= 3600,
            "CHAT_LAYOUT_LIMIT"
        );
        Ok(())
    }
}
/// Beside the picture in 16:9; larger in 9:16, above the space where phone
/// apps draw their own controls. Both keep
/// the preset's 4:5 proportion, so nothing is letterboxed.
pub fn layouts(order: u32) -> Layouts {
    Layouts {
        horizontal: Transform::rect(656., 150., 280., 350., order),
        vertical: Transform::rect(24., 356., 384., 480., order),
    }
}
/// Top centre in 16:9; below the platform's own top bar in 9:16.
pub fn alert_layouts(order: u32) -> Layouts {
    Layouts {
        horizontal: Transform::rect(260., 28., 440., 110., order),
        vertical: Transform::rect(40., 150., 460., 115., order),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::overlays::Definition;

    #[test]
    fn presets_and_layouts_are_valid_and_keep_their_proportion() {
        for style in ChatStyle::ALL {
            let chat = Chat::preset(style);
            Definition::Chat { chat: chat.clone() }.validate().unwrap();
            for layout in [layouts(3).horizontal, layouts(3).vertical] {
                layout.validate().unwrap();
                let ratio = layout.width / layout.height;
                assert!((ratio - chat.width as f32 / chat.height as f32).abs() < 0.001);
            }
        }
        alert_layouts(3).horizontal.validate().unwrap();
        alert_layouts(3).vertical.validate().unwrap();
    }
    #[test]
    fn restyling_keeps_the_box_and_limits() {
        let mut chat = Chat::preset(ChatStyle::Cards);
        (chat.width, chat.max_messages, chat.show_platform) = (900, 3, false);
        let next = chat.restyled(ChatStyle::Minimal);
        assert_eq!(
            (next.width, next.max_messages, next.show_platform),
            (900, 3, false)
        );
        assert_eq!(next.background_opacity, 0.);
    }
    #[test]
    fn limits_keep_at_least_one_readable_message() {
        for change in [
            |c: &mut Chat| c.max_messages = 0,
            |c: &mut Chat| c.max_messages = 21,
            |c: &mut Chat| c.size = 65,
            |c: &mut Chat| c.height = 130,
            |c: &mut Chat| c.lifetime_seconds = 3601,
            |c: &mut Chat| c.background_opacity = f32::NAN,
        ] {
            let mut chat = Chat::preset(ChatStyle::Cards);
            change(&mut chat);
            assert!(chat.validate().is_err());
        }
    }
}
