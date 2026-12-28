//! Transition picker: a local draft of the typed settings, applied as one command.
use super::forms::{field, integer};
use super::*;
use crate::{core::overlays::assets::AssetKind, transitions::*};
use gpui_kit::component::input::InputState;

/// Text and choices exactly as shown; only `build` turns them into a command.
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    kind: TransitionKind,
    direction: Direction,
    swipe_in: bool,
    image: String,
    invert: bool,
    asset_id: Option<String>,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            kind: TransitionKind::Cut,
            direction: Direction::Left,
            swipe_in: false,
            image: LUMA_WIPES[0].0.into(),
            invert: false,
            asset_id: None,
        }
    }
}
struct Texts<'a> {
    duration: &'a str,
    color: &'a str,
    switch_point: &'a str,
    softness: &'a str,
    stinger_point: &'a str,
}
fn percent(text: &str) -> Result<u8, &'static str> {
    integer(text)?
        .try_into()
        .map_err(|_| "Usa un porcentaje de 0 a 100")
}
fn hex_color(text: &str) -> Result<u32, &'static str> {
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Usa un color RGB hexadecimal de seis dígitos");
    }
    u32::from_str_radix(text, 16).map_err(|_| "Color fuera de rango")
}
fn build(draft: &Draft, text: Texts) -> Result<TransitionConfig, &'static str> {
    let direction = draft.direction;
    let duration = || integer(text.duration);
    let config = match draft.kind {
        TransitionKind::Cut => TransitionConfig::default(),
        TransitionKind::Fade => TransitionConfig::Fade {
            duration_ms: duration()?,
        },
        TransitionKind::Slide => TransitionConfig::Slide {
            duration_ms: duration()?,
            direction,
        },
        TransitionKind::Swipe => TransitionConfig::Swipe {
            duration_ms: duration()?,
            direction,
            swipe_in: draft.swipe_in,
        },
        TransitionKind::FadeToColor => TransitionConfig::FadeToColor {
            duration_ms: duration()?,
            color: hex_color(text.color)?,
            switch_point: percent(text.switch_point)?,
        },
        TransitionKind::LumaWipe => TransitionConfig::LumaWipe {
            duration_ms: duration()?,
            image: draft.image.clone(),
            invert: draft.invert,
            softness: percent(text.softness)?,
        },
        TransitionKind::Stinger => TransitionConfig::Stinger {
            asset_id: draft.asset_id.clone().ok_or("Elige un video importado")?,
            transition_point_ms: integer(text.stinger_point)?,
        },
    };
    config.validate().map_err(|_| {
        "Ajustes fuera de límites: duración 100–5000 ms, cambio 1–99 %, suavidad 0–100 %, punto 0–60000 ms"
    })?;
    Ok(config)
}

pub(super) struct TransitionForm {
    draft: Draft,
    color: Entity<InputState>,
    switch_point: Entity<InputState>,
    softness: Entity<InputState>,
    stinger_point: Entity<InputState>,
}
impl TransitionForm {
    pub fn new(w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let mut input =
            |value: &'static str| cx.new(|cx| InputState::new(w, cx).default_value(value));
        Self {
            draft: Draft::default(),
            color: input("000000"),
            switch_point: input("50"),
            softness: input("3"),
            stinger_point: input("500"),
        }
    }
}

impl Studio {
    /// Show the configuration in force, also after a change made by CLI or MCP.
    pub(super) fn load_transition_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Ok(config) = serde_json::from_value::<TransitionConfig>(
            self.production.status()["transition_configuration"].clone(),
        ) else {
            return;
        };
        let mut texts = vec![];
        let form = &mut self.forms.transition;
        form.draft.kind = config.kind();
        match config {
            TransitionConfig::Cut { .. } | TransitionConfig::Fade { .. } => {}
            TransitionConfig::Slide { direction, .. } => form.draft.direction = direction,
            TransitionConfig::Swipe {
                direction,
                swipe_in,
                ..
            } => {
                form.draft.direction = direction;
                form.draft.swipe_in = swipe_in;
            }
            TransitionConfig::FadeToColor {
                color,
                switch_point,
                ..
            } => {
                texts.push((form.color.clone(), format!("{color:06x}")));
                texts.push((form.switch_point.clone(), switch_point.to_string()));
            }
            TransitionConfig::LumaWipe {
                image,
                invert,
                softness,
                ..
            } => {
                form.draft.image = image;
                form.draft.invert = invert;
                texts.push((form.softness.clone(), softness.to_string()));
            }
            TransitionConfig::Stinger {
                asset_id,
                transition_point_ms,
            } => {
                form.draft.asset_id = Some(asset_id);
                texts.push((form.stinger_point.clone(), transition_point_ms.to_string()));
            }
        }
        if self.forms.transition.draft.kind == TransitionKind::Stinger {
            self.refresh_assets();
        }
        for (field, value) in texts {
            field.update(cx, |s, cx| s.set_value(value, w, cx));
        }
    }
    fn apply_transition_draft(&mut self, cx: &mut Context<Self>) {
        let form = &self.forms.transition;
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let (duration, color, switch_point) = (
            read(&self.forms.fade_ms),
            read(&form.color),
            read(&form.switch_point),
        );
        let (softness, stinger_point) = (read(&form.softness), read(&form.stinger_point));
        let result = build(
            &form.draft,
            Texts {
                duration: &duration,
                color: &color,
                switch_point: &switch_point,
                softness: &softness,
                stinger_point: &stinger_point,
            },
        );
        match result {
            Ok(transition) => self.form_submit(Command::ConfigureTransition { transition }, cx),
            Err(e) => {
                self.message = e.into();
                cx.notify();
            }
        }
    }
    /// A quiet toggle that edits the draft only.
    fn draft_choice(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        selected: bool,
        cx: &mut Context<Self>,
        edit: impl Fn(&mut Draft) + 'static,
    ) -> Button {
        quiet(id, text)
            .selected(selected)
            .on_click(cx.listener(move |v, _, _, cx| {
                edit(&mut v.forms.transition.draft);
                cx.notify();
            }))
    }
    fn wrapped() -> Div {
        row().flex_wrap().gap(px(4.))
    }
    pub(super) fn transition_settings(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let form = &self.forms.transition;
        let draft = &form.draft;
        let status = self.production.status();
        let current =
            serde_json::from_value::<TransitionConfig>(status["transition_configuration"].clone())
                .unwrap_or_default();
        let busy = matches!(
            status["transition"]["phase"].as_str(),
            Some("preparing" | "running")
        );
        let timed = !matches!(draft.kind, TransitionKind::Cut | TransitionKind::Stinger);
        let has_direction = matches!(draft.kind, TransitionKind::Slide | TransitionKind::Swipe);
        let kinds = TransitionKind::ALL.into_iter().map(|kind| {
            quiet(("transition-kind", kind.index() as usize), kind.label())
                .selected(draft.kind == kind)
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.forms.transition.draft.kind = kind;
                    if kind == TransitionKind::Stinger {
                        v.refresh_assets();
                    }
                    cx.notify();
                }))
        });
        let mut body = col()
            .gap(px(8.))
            .child(label("Transición entre escenas", p.ink).font_weight(FontWeight::SEMIBOLD))
            .child(label(
                format!(
                    "En uso: {}{}",
                    current.kind().label(),
                    match current.duration_ms() {
                        0 => String::new(),
                        ms => format!(" · {ms} ms"),
                    }
                ),
                p.secondary,
            ))
            .child(Self::wrapped().children(kinds));
        if timed {
            body = body.child(field("Duración (100–5000 ms)", &self.forms.fade_ms, p));
        }
        if has_direction {
            body = body.child(label("Dirección", p.secondary)).child(
                Self::wrapped().children(Direction::ALL.into_iter().enumerate().map(
                    |(i, (direction, name))| {
                        self.draft_choice(
                            ("transition-direction", i),
                            name,
                            draft.direction == direction,
                            cx,
                            move |d| d.direction = direction,
                        )
                    },
                )),
            );
        }
        body = match draft.kind {
            TransitionKind::Swipe => body.child(
                Self::wrapped()
                    .child(self.draft_choice(
                        "transition-swipe-out",
                        "Descubrir la escena nueva",
                        !draft.swipe_in,
                        cx,
                        |d| d.swipe_in = false,
                    ))
                    .child(self.draft_choice(
                        "transition-swipe-in",
                        "Entrar encima",
                        draft.swipe_in,
                        cx,
                        |d| d.swipe_in = true,
                    )),
            ),
            TransitionKind::FadeToColor => body
                .child(field("Color (RGB hexadecimal)", &form.color, p))
                .child(field(
                    "Momento del color pleno (1–99 %)",
                    &form.switch_point,
                    p,
                )),
            TransitionKind::LumaWipe => body
                .child(label("Imagen de la cortinilla", p.secondary))
                .child(Self::wrapped().children(LUMA_WIPES.iter().enumerate().map(
                    |(i, (id, name))| {
                        self.draft_choice(
                            ("transition-wipe", i),
                            *name,
                            draft.image == *id,
                            cx,
                            move |d| d.image = (*id).into(),
                        )
                    },
                )))
                .child(field("Suavidad del borde (0–100 %)", &form.softness, p))
                .child(self.draft_choice(
                    "transition-invert",
                    "Invertir la cortinilla",
                    draft.invert,
                    cx,
                    |d| d.invert = !d.invert,
                )),
            TransitionKind::Stinger => self.stinger_settings(body, p, cx),
            _ => body,
        };
        body.child(
            control("transition-apply", "Aplicar transición")
                .disabled(busy)
                .on_click(cx.listener(|v, _, _, cx| v.apply_transition_draft(cx))),
        )
    }
    fn stinger_settings(&self, body: Div, p: Palette, cx: &mut Context<Self>) -> Div {
        let form = &self.forms.transition;
        let videos: Vec<_> = self
            .managed_assets()
            .iter()
            .filter(|row| row.asset.kind == AssetKind::Video && row.error.is_none())
            .collect();
        body.child(label("Video del stinger", p.secondary))
            .when(videos.is_empty(), |d| {
                d.child(label(
                    "No hay videos importados. Añade un MP4, MOV o WebM en la biblioteca de overlays.",
                    p.warn,
                ))
            })
            .child(Self::wrapped().children(videos.iter().enumerate().map(|(i, row)| {
                let id = row.asset.id.clone();
                self.draft_choice(
                    ("transition-stinger", i),
                    format!(
                        "{} · {} × {} · {:.1} s",
                        &row.asset.id[..18],
                        row.asset.width,
                        row.asset.height,
                        row.asset.duration_ms.unwrap_or(0) as f64 / 1000.
                    ),
                    form.draft.asset_id.as_deref() == Some(row.asset.id.as_str()),
                    cx,
                    move |d| d.asset_id = Some(id.clone()),
                )
            })))
            .child(field(
                "Punto de cambio de escena (ms desde el inicio)",
                &form.stinger_point,
                p,
            ))
            .child(label(
                "Dura lo que el video y se reproduce sin sonido. La transparencia requiere WebM VP8/VP9 con canal alfa.",
                p.muted,
            ))
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: GPUI also exports a `test` attribute.
    use super::{Draft, Texts, build};
    use crate::transitions::{TransitionConfig, TransitionKind};
    fn texts() -> Texts<'static> {
        Texts {
            duration: "700",
            color: "ff8000",
            switch_point: "40",
            softness: "5",
            stinger_point: "250",
        }
    }
    #[test]
    fn every_kind_builds_the_command_the_core_accepts() {
        for kind in TransitionKind::ALL {
            let draft = Draft {
                kind,
                asset_id: Some(format!("asset-{}", "b".repeat(64))),
                ..Default::default()
            };
            let config = build(&draft, texts()).unwrap();
            assert_eq!(config.kind(), kind);
            let wire = serde_json::to_value(&config).unwrap();
            assert_eq!(
                serde_json::from_value::<TransitionConfig>(wire).unwrap(),
                config
            );
        }
    }
    #[test]
    fn invalid_text_never_becomes_a_command() {
        let draft = |kind| Draft {
            kind,
            ..Default::default()
        };
        assert!(build(&draft(TransitionKind::Stinger), texts()).is_err());
        let mut text = texts();
        text.duration = "99";
        assert!(build(&draft(TransitionKind::Slide), text).is_err());
        for color in ["fff", "+12345", "gg0000"] {
            let mut text = texts();
            text.color = color;
            assert!(build(&draft(TransitionKind::FadeToColor), text).is_err());
        }
        let mut text = texts();
        text.softness = "300";
        assert!(build(&draft(TransitionKind::LumaWipe), text).is_err());
    }
}
