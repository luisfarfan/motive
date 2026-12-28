//! «Chat y alertas»: a view of the social status and typed commands. Setting
//! up MOTIVE Connect is shown as steps for the person; nothing here runs them.
use super::*;
use crate::core::{
    overlays::chat::ChatStyle,
    social::{
        SocialCommand, TestEvent,
        alerts::{Entrance, Kind},
        explain,
    },
};
use gpui_kit::component::input::InputState;

const ENTRANCES: [(Entrance, &str); 4] = [
    (Entrance::None, "Sin animación"),
    (Entrance::Fade, "Aparecer"),
    (Entrance::Slide, "Deslizar"),
    (Entrance::Scale, "Crecer"),
];

pub(super) struct SocialUi {
    /// The alert kind whose text and limits are unfolded.
    editing: Option<Kind>,
    minimum: Entity<InputState>,
    cooldown: Entity<InputState>,
    title: Entity<InputState>,
    subtitle: Entity<InputState>,
    entrance: Entrance,
    /// Debug builds only, see `open_social_on_launch`.
    launched: bool,
    only_alerts: bool,
}
impl SocialUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Studio>) -> Self {
        let mut input = || cx.new(|cx| InputState::new(window, cx));
        Self {
            editing: None,
            minimum: input(),
            cooldown: input(),
            title: input(),
            subtitle: input(),
            entrance: Entrance::default(),
            launched: false,
            only_alerts: false,
        }
    }
}
fn note(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .text_size(px(11.))
        .text_color(color)
        .child(text.into())
}
fn heading(text: &'static str, p: Palette) -> Div {
    label(text, p.ink).font_weight(FontWeight::SEMIBOLD)
}
fn card(p: Palette) -> Div {
    col().gap(px(8.)).p(px(12.)).rounded(px(8.)).bg(p.sunken)
}
fn yes_no(value: bool) -> &'static str {
    if value { "Sí" } else { "No" }
}

impl Studio {
    /// Visual checks without synthetic input: a debug build started with
    /// `MOTIVE_UI_SOCIAL` shows this panel on its first frame; naming an alert
    /// kind shows only the alerts card with that kind unfolded. Release builds ignore the variable.
    pub(super) fn open_social_on_launch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !cfg!(debug_assertions) || std::mem::replace(&mut self.social_ui.launched, true) {
            return;
        }
        if let Ok(wanted) = std::env::var("MOTIVE_UI_SOCIAL") {
            self.panel = Some(Panel::Social);
            if let Ok(kind) = serde_json::from_value(Value::String(wanted)) {
                self.edit_social_alert(kind, w, cx);
                self.social_ui.only_alerts = true;
            }
            cx.notify();
        }
    }
    fn social_run(
        &mut self,
        command: SocialCommand,
        success: &'static str,
        cx: &mut Context<Self>,
    ) -> bool {
        let reply = self.command(Command::Social(command), "UI", cx);
        let done = reply["ok"] == true;
        if done {
            self.message = if reply["result"]["pending"] == true {
                "Hay una animación en curso. El estilo se aplicará al terminar.".into()
            } else {
                success.into()
            };
            cx.notify();
        }
        done
    }
    fn social_button(
        &self,
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        success: &'static str,
        command: SocialCommand,
        cx: &mut Context<Self>,
    ) -> Button {
        quiet(id, text).on_click(cx.listener(move |v, _, _, cx| {
            v.social_run(command.clone(), success, cx);
        }))
    }
    fn edit_social_alert(&mut self, kind: Kind, w: &mut Window, cx: &mut Context<Self>) {
        let preference = self.production.social_alert_preference(kind).clone();
        let ui = &mut self.social_ui;
        ui.editing = Some(kind);
        ui.entrance = preference.entrance;
        for (field, value) in [
            (&ui.minimum, preference.minimum.to_string()),
            (&ui.cooldown, preference.cooldown_seconds.to_string()),
            (&ui.title, preference.title),
            (&ui.subtitle, preference.subtitle),
        ] {
            field.update(cx, |state, cx| state.set_value(value, w, cx));
        }
        cx.notify();
    }
    fn save_social_alert(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let number = |field: &Entity<InputState>| forms::integer(&field.read(cx).value());
        let (minimum, cooldown) = (
            number(&self.social_ui.minimum),
            number(&self.social_ui.cooldown),
        );
        let (Ok(minimum), Ok(cooldown_seconds)) = (minimum, cooldown) else {
            self.message = explain("INVALID_ALERT_SETTINGS").into();
            cx.notify();
            return;
        };
        let command = SocialCommand::ConfigureSocialAlert {
            kind,
            enabled: self.production.social_alert_preference(kind).enabled,
            minimum,
            cooldown_seconds,
            title: self.social_ui.title.read(cx).value().to_string(),
            subtitle: self.social_ui.subtitle.read(cx).value().to_string(),
            entrance: self.social_ui.entrance,
        };
        if self.social_run(command, "Alerta guardada.", cx) {
            self.social_ui.editing = None;
        }
    }
    fn toggle_social_alert(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let preference = self.production.social_alert_preference(kind).clone();
        self.social_run(
            SocialCommand::ConfigureSocialAlert {
                kind,
                enabled: !preference.enabled,
                minimum: preference.minimum,
                cooldown_seconds: preference.cooldown_seconds,
                title: preference.title,
                subtitle: preference.subtitle,
                entrance: preference.entrance,
            },
            "Alerta actualizada.",
            cx,
        );
    }

    pub(super) fn social_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let status = self.production.social_status();
        if self.social_ui.only_alerts {
            return self.social_alerts_card(&status, p, cx);
        }
        col()
            .gap(px(12.))
            .child(label(
                "Los mensajes y eventos de tu audiencia, dibujados por Motive. Sin fuente de navegador ni servicios de terceros.",
                p.secondary,
            ))
            .child(self.social_connection_card(&status, p, cx))
            .child(self.social_chat_card(&status, p, cx))
            .child(self.social_alerts_card(&status, p, cx))
    }
    fn social_connection_card(&self, status: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let connection = &status["connection"];
        let enabled = connection["enabled"] == true;
        let (caption, color) = match connection["phase"].as_str() {
            Some("connected") => ("Conectado", p.ready),
            Some("connecting") => ("Conectando", p.warn),
            Some("daemon_absent") => ("Esperando a MOTIVE Connect", p.warn),
            Some("unregistered") => ("Falta registrar Motive", p.warn),
            Some("refused") => ("Requiere tu revisión", p.warn),
            _ => ("Desconectado", p.muted),
        };
        let simulated = status["show_simulated"] == true;
        let commands = status["hide_commands"] == true;
        let configure = |connect, show_simulated, hide_commands| SocialCommand::ConfigureSocial {
            connect,
            show_simulated,
            hide_commands,
        };
        let mut body = card(p)
            .child(
                row()
                    .child(dot(color))
                    .child(heading("MOTIVE Connect", p))
                    .child(label(caption, color)),
            )
            .child(row().child(self.social_button(
                "social-connect",
                if enabled { "Desconectar" } else { "Conectar" },
                if enabled {
                    "Motive ya no escucha a MOTIVE Connect."
                } else {
                    "Motive se conectará a MOTIVE Connect cuando esté en marcha."
                },
                configure(!enabled, simulated, commands),
                cx,
            )));
        if let Some(message) = connection["message"].as_str() {
            body = body.child(note(message.to_owned(), color));
        }
        if enabled && connection["phase"] != "connected" {
            body = body.child(label("Pasos tuyos, en Terminal", p.secondary));
            for (index, step) in connection["person_steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .enumerate()
            {
                let command = step.to_owned();
                body = body
                    .child(note(format!("{}. {step}", index + 1), p.ink).font_family("Menlo"))
                    .child(
                        row().child(quiet(("social-copy-step", index), "Copiar").on_click(
                            cx.listener(move |v, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                                v.message = "Orden en el portapapeles.".into();
                                cx.notify();
                            }),
                        )),
                    );
            }
            body = body.child(note(
                "Aprobar la ruta decide qué eventos recibe Motive. Ni Motive ni un agente pueden aprobarla por ti.",
                p.muted,
            ));
        }
        if connection["phase"] == "connected" {
            body = body.child(note(
                format!(
                    "{} eventos recibidos. Si no llega nada, revisa que la ruta esté aprobada en MOTIVE Connect.",
                    connection["received"]
                ),
                p.muted,
            ));
        }
        body.child(
            row()
                .flex_wrap()
                .child(
                    self.social_button(
                        "social-simulated",
                        format!("Mostrar simulados: {}", yes_no(simulated)),
                        "Ajuste guardado.",
                        configure(enabled, !simulated, commands),
                        cx,
                    )
                    .selected(simulated),
                )
                .child(
                    self.social_button(
                        "social-commands",
                        format!("Ocultar órdenes «!»: {}", yes_no(commands)),
                        "Ajuste guardado.",
                        configure(enabled, simulated, !commands),
                        cx,
                    )
                    .selected(commands),
                ),
        )
    }
    fn social_chat_card(&self, status: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let idle = self.production.status()["output"] == "idle";
        let scene_id = self.production.editing_scene().to_owned();
        let mut body = card(p).child(heading("Chat en pantalla", p));
        let sources = status["chat"]["sources"].as_array().cloned();
        for (index, source) in sources.iter().flatten().enumerate() {
            let id = source["source_id"].as_str().unwrap_or("").to_owned();
            body = body.child(label(
                format!(
                    "{} · {} mensajes visibles",
                    source["name"].as_str().unwrap_or("Chat"),
                    source["on_screen"].as_array().map_or(0, Vec::len)
                ),
                p.secondary,
            ));
            let styles = ChatStyle::ALL.map(|style| {
                self.social_button(
                    (ElementId::from(("social-style", index)), style.label()),
                    style.label(),
                    "Estilo de chat aplicado.",
                    SocialCommand::SetChatStyle {
                        source_id: id.clone(),
                        style,
                    },
                    cx,
                )
                .selected(source["style"] == serde_json::json!(style))
            });
            body = body.child(row().flex_wrap().children(styles));
            if !source["pending_style"].is_null() {
                body = body.child(note(
                    "El nuevo estilo se aplicará al terminar la animación.",
                    p.muted,
                ));
            }
        }
        if sources.is_none_or(|sources| sources.is_empty()) {
            body = body
                .child(note(
                    "Se añade a la escena que editas, con su lugar en horizontal y en vertical.",
                    p.muted,
                ))
                .child(
                    row().child(
                        self.social_button(
                            "social-add-chat",
                            "Añadir chat a la escena",
                            "Chat añadido.",
                            SocialCommand::AddChatOverlay {
                                scene_id,
                                style: ChatStyle::default(),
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
        body.child(
            row()
                .flex_wrap()
                .child(self.social_button(
                    "social-test-chat",
                    "Probar mensaje",
                    "Mensaje de prueba enviado al programa.",
                    SocialCommand::TestSocialEvent {
                        event: TestEvent::Chat,
                    },
                    cx,
                ))
                .child(self.social_button(
                    "social-clear-chat",
                    "Vaciar chat",
                    "Chat vacío.",
                    SocialCommand::ClearSocialChat,
                    cx,
                )),
        )
    }
    fn social_alerts_card(&self, status: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let alerts = &status["alerts"];
        let active = alerts["active"] == true;
        let idle = self.production.status()["output"] == "idle";
        let source = alerts["sources"][0]["source_id"].as_str();
        let mut body = card(p).child(
            row()
                .child(dot(if active { p.ready } else { p.muted }))
                .child(heading("Alertas", p))
                .child(label(
                    if active { "Activas" } else { "Inactivas" },
                    if active { p.ready } else { p.muted },
                )),
        );
        let main = if active {
            self.social_button(
                "social-deactivate",
                "Desactivar alertas",
                "Alertas desactivadas.",
                SocialCommand::DeactivateSocialAlerts,
                cx,
            )
        } else if let Some(id) = source {
            self.social_button(
                "social-activate",
                "Activar alertas",
                "Alertas activas. Sus reglas están en Live Deck.",
                SocialCommand::ActivateSocialAlerts {
                    source_id: id.into(),
                },
                cx,
            )
        } else {
            self.social_button(
                "social-add-alert",
                "Añadir alerta a la escena",
                "Fuente de alerta añadida. Falta activar las alertas.",
                SocialCommand::AddAlertOverlay {
                    scene_id: self.production.editing_scene().to_owned(),
                },
                cx,
            )
            .disabled(!idle)
        };
        body = body.child(row().child(main));
        if !alerts["resume_source_id"].is_null() {
            body = body
                .child(note(
                    "Las dejaste activas. Volverán solas cuando restaures el proyecto que tiene la alerta.",
                    p.muted,
                ))
                .child(row().child(self.social_button(
                    "social-forget",
                    "No reactivar",
                    "Motive ya no activará las alertas solas.",
                    SocialCommand::DeactivateSocialAlerts,
                    cx,
                )));
        }
        if let Some(message) = alerts["waiting_message"].as_str() {
            body = body.child(note(message.to_owned(), p.warn));
        }
        if let Some(code) = alerts["last_failure"].as_str() {
            body = body.child(note(
                format!("Última alerta no mostrada: {code}. {}", explain(code)),
                p.warn,
            ));
        }
        if active {
            body = body.child(note(
                format!(
                    "{} mostradas · {} en espera",
                    alerts["raised"], alerts["queued"]
                ),
                p.muted,
            ));
        }
        for kind in Kind::ALL {
            body = body.child(self.social_kind_row(kind, active, p, cx));
        }
        body
    }
    fn social_kind_row(&self, kind: Kind, active: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let preference = self.production.social_alert_preference(kind);
        let editing = self.social_ui.editing == Some(kind);
        let mut body = col().gap(px(4.)).child(
            row()
                .child(label(kind.label(), p.ink).flex_1())
                .child(
                    quiet(
                        ("social-toggle", kind as usize),
                        if preference.enabled { "Sí" } else { "No" },
                    )
                    .accessibility_label(SharedString::from(format!(
                        "Mostrar alertas de {}",
                        kind.label()
                    )))
                    .selected(preference.enabled)
                    .on_click(cx.listener(move |v, _, _, cx| v.toggle_social_alert(kind, cx))),
                )
                .child(
                    quiet(
                        ("social-edit", kind as usize),
                        if editing { "Cerrar" } else { "Ajustar" },
                    )
                    .on_click(cx.listener(move |v, _, w, cx| {
                        if editing {
                            v.social_ui.editing = None;
                            cx.notify();
                        } else {
                            v.edit_social_alert(kind, w, cx);
                        }
                    })),
                )
                .child(
                    self.social_button(
                        ("social-test", kind as usize),
                        "Probar",
                        "Alerta de prueba en cola. Aparece en el programa.",
                        SocialCommand::TestSocialEvent { event: kind.into() },
                        cx,
                    )
                    .disabled(!active || !preference.enabled),
                ),
        );
        if !editing {
            return body;
        }
        let ui = &self.social_ui;
        body = body
            .child(forms::field("Título", &ui.title, p))
            .child(forms::field("Subtítulo", &ui.subtitle, p))
            .child(note(
                "Puedes usar {viewer}, {provider}, {amount}, {count}, {item}, {unit}, {message}, {months} y {tier}.",
                p.muted,
            ));
        if let Some(quantity) = kind.quantity() {
            body = body
                .child(forms::field("Mínimo", &ui.minimum, p))
                .child(note(
                    format!("Compara {quantity}. 0 acepta todo, también una cantidad desconocida."),
                    p.muted,
                ));
        }
        let entrances = ENTRANCES.map(|(entrance, text)| {
            quiet(("social-entrance", entrance as usize), text)
                .selected(ui.entrance == entrance)
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.social_ui.entrance = entrance;
                    cx.notify();
                }))
        });
        body.child(forms::field(
            "Pausa entre alertas · segundos",
            &ui.cooldown,
            p,
        ))
        .child(row().flex_wrap().children(entrances))
        .child(
            control(("social-save", kind as usize), "Guardar alerta")
                .on_click(cx.listener(move |v, _, _, cx| v.save_social_alert(kind, cx))),
        )
    }
}
