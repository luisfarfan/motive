//! «Subtítulos»: a view of the caption status and typed commands. It shows
//! whether Motive listens and to what, never what was said.
use super::*;
use crate::core::{
    captions::{CaptionCommand, explain},
    overlays::caption::CaptionStyle,
};

fn note(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .text_size(px(11.))
        .text_color(color)
        .child(text.into())
}
fn card(title: &'static str, p: Palette) -> Div {
    col()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(8.))
        .bg(p.sunken)
        .child(label(title, p.ink).font_weight(FontWeight::SEMIBOLD))
}
/// One line for the header and the panel, and its colour.
fn summary(captions: &Value, p: Palette) -> (&'static str, Hsla) {
    match captions["phase"].as_str() {
        Some("listening") if captions["input"]["muted"] == true => ("Entrada silenciada", p.warn),
        Some("listening") => ("Escuchando", p.ready),
        Some("starting") => ("Preparando", p.warn),
        Some("no_audio") => ("Sin audio de la entrada", p.warn),
        Some("stopping") => ("Terminando la última frase", p.warn),
        Some("error") => ("Se apagaron", p.warn),
        _ => ("Apagados", p.muted),
    }
}

impl Studio {
    /// Visual checks without synthetic input: a debug build started with
    /// `MOTIVE_UI_CAPTIONS` shows this panel on its first frame; the values
    /// `language` and `screen` show only that card.
    pub(super) fn open_captions_on_launch(&mut self, cx: &mut Context<Self>) {
        if cfg!(debug_assertions)
            && !std::mem::replace(&mut self.captions_launched, true)
            && std::env::var_os("MOTIVE_UI_CAPTIONS").is_some()
        {
            self.panel = Some(Panel::Captions);
            self.production.check_caption_languages();
            cx.notify();
        }
    }
    fn caption_button(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        success: &'static str,
        command: CaptionCommand,
        cx: &mut Context<Self>,
    ) -> Button {
        quiet(id, text).on_click(cx.listener(move |v, _, _, cx| {
            let command = Command::Caption(command.clone());
            if v.command(command, "UI", cx)["ok"] == true {
                v.message = success.into();
                cx.notify();
            }
        }))
    }
    /// Beside the output state while captions are on, in every view.
    pub(super) fn captions_indicator(&self, status: &Value) -> Option<Div> {
        let captions = &status["captions"];
        if captions["phase"] == "off" {
            return None;
        }
        let (text, color) = summary(captions, Palette::new(self.dark));
        Some(
            row()
                .ml(px(6.))
                .px(px(12.))
                .h(px(30.))
                // In a narrow window the text gives way; its dot never does.
                .min_w(px(30.))
                .overflow_hidden()
                .rounded_full()
                .bg(color.opacity(0.08))
                .text_color(color)
                .child(dot(color))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("Subtítulos · {}", text.to_lowercase())),
                ),
        )
    }
    pub(super) fn captions_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let status = self.production.captions_status();
        if cfg!(debug_assertions) {
            match std::env::var("MOTIVE_UI_CAPTIONS").as_deref() {
                Ok("language") => return self.captions_language_card(&status, p, cx),
                Ok("screen") => return self.captions_screen_card(&status, p, cx),
                _ => {}
            }
        }
        col()
            .gap(px(12.))
            .child(label(
                "Lo que dices, escrito en pantalla. macOS lo reconoce en este equipo: el audio no sale de aquí.",
                p.secondary,
            ))
            .child(self.captions_listen_card(&status, p, cx))
            .child(self.captions_language_card(&status, p, cx))
            .child(self.captions_screen_card(&status, p, cx))
    }
    fn captions_listen_card(&self, status: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let enabled = status["enabled"] == true;
        let (text, color) = summary(status, p);
        let mut body = card("Escuchar", p)
            .child(row().child(dot(color)).child(label(text, color)))
            .child(
                row().child(
                    self.caption_button(
                        "captions-toggle",
                        if enabled {
                            "Apagar subtítulos"
                        } else {
                            "Encender subtítulos"
                        },
                        if enabled {
                            "Motive dejó de escuchar."
                        } else {
                            "Subtítulos encendidos."
                        },
                        CaptionCommand::SetCaptions { enabled: !enabled },
                        cx,
                    )
                    .selected(enabled)
                    .disabled(status["phase"] == "stopping"),
                ),
            );
        if let Some(message) = status["message"].as_str() {
            body = body.child(note(message.to_owned(), p.warn));
        }
        let language = status["language"].as_str().unwrap_or("").to_owned();
        let chosen = status["input_id"].as_str();
        let choose =
            |id, text: String, input_id: Option<String>, selected, cx: &mut Context<Self>| {
                self.caption_button(
                    ("captions-input", id),
                    text,
                    "Entrada de los subtítulos guardada.",
                    CaptionCommand::ConfigureCaptions {
                        input_id,
                        language: language.clone(),
                    },
                    cx,
                )
                .selected(selected)
            };
        let first = match (chosen, status["input"]["name"].as_str()) {
            (None, Some(name)) => format!("Primer micrófono · {name}"),
            _ => "Primer micrófono".into(),
        };
        let mut inputs = vec![choose(0usize, first, None, chosen.is_none(), cx)];
        for (index, input) in self.production.caption_inputs().into_iter().enumerate() {
            let selected = chosen == Some(input.0.as_str());
            inputs.push(choose(index + 1, input.1, Some(input.0), selected, cx));
        }
        body = body
            .child(label("Entrada", p.secondary))
            .child(row().flex_wrap().children(inputs))
            .child(note(
                "Se escucha después de sus filtros. Si la silencias en el mixer, deja de transcribirse.",
                p.muted,
            ));
        if let (Some(partial), Some(settled)) = (
            status["delay_ms"]["first_text"].as_u64(),
            status["delay_ms"]["settled"].as_u64(),
        ) {
            body = body.child(note(
                format!(
                    "Retraso habitual: aparece {:.1} s después de empezar a hablar y queda firme {:.1} s después de la última palabra.",
                    partial as f64 / 1000.,
                    settled as f64 / 1000.
                ),
                p.muted,
            ));
        }
        body
    }
    fn captions_language_card(&self, status: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut body = card("Idioma", p);
        let current = status["language"].as_str().unwrap_or("");
        let languages = status["languages"].as_array().cloned().unwrap_or_default();
        let input_id = status["input_id"].as_str().map(str::to_owned);
        let buttons: Vec<_> = languages
            .iter()
            .enumerate()
            .map(|(index, language)| {
                let id = language["id"].as_str().unwrap_or("");
                self.caption_button(
                    ("captions-language", index),
                    language["name"].as_str().unwrap_or(id).to_owned(),
                    "Idioma de los subtítulos guardado.",
                    CaptionCommand::ConfigureCaptions {
                        input_id: input_id.clone(),
                        language: id.into(),
                    },
                    cx,
                )
                .selected(id == current)
            })
            .collect();
        body = body.child(row().flex_wrap().children(buttons));
        let model = languages
            .iter()
            .find(|language| language["id"] == current)
            .and_then(|language| language["model"].as_str());
        body = match model {
            Some("installed") => body.child(note("Modelo listo en este Mac.", p.ready)),
            Some("not_installed") => body
                .child(note(explain("CAPTIONS_MODEL_MISSING"), p.warn))
                .child(
                    row().child(
                        self.caption_button(
                            "captions-install",
                            "Descargar modelo de Apple",
                            "macOS está descargando el modelo.",
                            CaptionCommand::InstallCaptionLanguage {
                                language: current.into(),
                            },
                            cx,
                        )
                        .disabled(status["install"]["language"].is_string()),
                    ),
                ),
            Some("unsupported") => {
                body.child(note(explain("CAPTIONS_LANGUAGE_UNSUPPORTED"), p.warn))
            }
            _ => body.child(note("Comprobando el modelo de este idioma…", p.muted)),
        };
        if status["install"]["language"].is_string() {
            body = body.child(note("Descargando el modelo…", p.secondary));
        }
        if let Some(message) = status["install"]["message"].as_str() {
            body = body.child(note(message.to_owned(), p.warn));
        }
        body
    }
    fn captions_screen_card(&self, status: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let idle = self.production.status()["output"] == "idle";
        let mut body = card("En pantalla y en tus grabaciones", p);
        let sources = status["sources"].as_array().cloned().unwrap_or_default();
        for (index, source) in sources.iter().enumerate() {
            let id = source["source_id"].as_str().unwrap_or("").to_owned();
            body = body.child(label(
                source["name"].as_str().unwrap_or("Subtítulos").to_owned(),
                p.secondary,
            ));
            let styles = CaptionStyle::ALL.map(|style| {
                self.caption_button(
                    (ElementId::from(("captions-style", index)), style.label()),
                    style.label(),
                    "Estilo de subtítulos aplicado.",
                    CaptionCommand::SetCaptionStyle {
                        source_id: id.clone(),
                        style,
                    },
                    cx,
                )
                .selected(source["style"] == serde_json::json!(style))
            });
            body = body.child(row().flex_wrap().children(styles));
        }
        if sources.is_empty() {
            body = body
                .child(note(
                    "Se añaden a la escena que editas, con su lugar en horizontal y en vertical.",
                    p.muted,
                ))
                .child(
                    row().child(
                        self.caption_button(
                            "captions-add",
                            "Añadir subtítulos a la escena",
                            "Fuente de subtítulos añadida.",
                            CaptionCommand::AddCaptionOverlay {
                                scene_id: self.production.editing_scene().to_owned(),
                                style: CaptionStyle::default(),
                            },
                            cx,
                        )
                        .disabled(!idle),
                    ),
                );
            if !idle {
                body = body.child(note(explain("OUTPUT_BUSY"), p.muted));
            }
        }
        body = body.child(note(
            "Cada grabación hecha con los subtítulos encendidos recibe también un .srt y un .vtt al terminar.",
            p.muted,
        ));
        let last = &status["recording"]["last"];
        let (text, color) = match last["state"].as_str() {
            _ if status["recording"]["finishing"] == true => (
                "Escribiendo los subtítulos de la última grabación…",
                p.secondary,
            ),
            Some("written") => ("La última grabación tiene su .srt y su .vtt.", p.ready),
            Some("no_speech") => (
                "En la última grabación no se reconoció voz; no se crearon archivos.",
                p.muted,
            ),
            Some(_) => (explain("CAPTIONS_FILE_FAILED"), p.warn),
            None => return body,
        };
        body.child(note(text, color))
    }
}
