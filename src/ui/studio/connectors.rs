//! «Conectar cuenta»: the owner's view of the H23 connectors. Everything drawn
//! here comes from the metadata-only status. The one secret that can be typed
//! (an app's client secret) goes straight to the Keychain and its masked field
//! is cleared; tokens and stream keys never reach this file.
use super::*;
use crate::core::connectors::{ConnectorCommand, Platform, explain};
use gpui_kit::component::{
    Sizable, WindowExt,
    dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
    input::{Input, InputState},
};
use std::{cell::RefCell, rc::Rc};

/// Platforms with an official OAuth route; their order is the field order.
const OAUTH: [Platform; 3] = [Platform::Twitch, Platform::Youtube, Platform::Kick];
const PRIVACY: [(&str, &str); 3] = [
    ("private", "Privada"),
    ("unlisted", "Oculta"),
    ("public", "Pública"),
];

fn slot(platform: Platform) -> Option<usize> {
    OAUTH.iter().position(|item| *item == platform)
}

pub(super) struct ConnectorsUi {
    client_id: [Entity<InputState>; 3],
    client_secret: [Entity<InputState>; 3],
    broadcast_title: Entity<InputState>,
    privacy: &'static str,
    /// YouTube requires an explicit audience declaration; there is no default.
    made_for_kids: Option<bool>,
    /// The platform whose app configuration is unfolded.
    setup: Option<Platform>,
}
impl ConnectorsUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Studio>) -> Self {
        let mut input = |masked: bool, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(masked)
                    .placeholder(placeholder)
            })
        };
        Self {
            client_id: [
                input(false, "Client ID de tu app de Twitch"),
                input(false, "Client ID del cliente de escritorio"),
                input(false, "Client ID de tu app de Kick"),
            ],
            client_secret: [
                input(true, ""),
                input(true, "Client secret (opcional)"),
                input(true, "Client secret de tu app de Kick"),
            ],
            broadcast_title: input(false, "Título de la emisión"),
            privacy: "private",
            made_for_kids: None,
            setup: None,
        }
    }
}

/// Spanish relative time for a past instant.
fn ago(now: u64, then: u64) -> String {
    match now.saturating_sub(then) {
        0..=89 => "hace un momento".into(),
        s @ 90..=5_399 => format!("hace {} min", s / 60),
        s @ 5_400..=172_799 => format!("hace {} h", s / 3_600),
        s => format!("hace {} días", s / 86_400),
    }
}
/// Spanish remaining time until a future instant.
fn remaining(now: u64, then: u64) -> String {
    match then.saturating_sub(now) {
        0 => "ya caducó".into(),
        1..=89 => "caduca en menos de 2 min".into(),
        s @ 90..=5_399 => format!("caduca en {} min", s / 60),
        s @ 5_400..=172_799 => format!("caduca en {} h", s / 3_600),
        s => format!("caduca en {} días", s / 86_400),
    }
}
/// Only an https page, or a loopback stand-in when test endpoints are set.
fn openable(url: &str, test_endpoints: bool) -> bool {
    let plain = !url.chars().any(|c| c.is_control() || c.is_whitespace());
    plain
        && (url.starts_with("https://") || (test_endpoints && url.starts_with("http://127.0.0.1:")))
}
fn failure(error: &anyhow::Error) -> String {
    let code = error.to_string();
    format!("{code} · {}", explain(&code))
}
fn chip(text: &'static str, tone: Hsla) -> Div {
    row()
        .flex_none()
        .gap(px(6.))
        .px(px(8.))
        .h(px(20.))
        .rounded_full()
        .bg(tone.opacity(0.1))
        .text_color(tone)
        .text_size(px(11.))
        .child(dot(tone))
        .child(text)
}
/// One line on how the platform lets a local app connect.
fn summary(platform: Platform) -> &'static str {
    match platform {
        Platform::Twitch => "Código de dispositivo oficial · sin secreto",
        Platform::Youtube => "OAuth oficial de escritorio con PKCE · secreto opcional",
        Platform::Kick => "OAuth oficial con PKCE · Kick exige el «client secret» de tu app",
        Platform::Tiktok => "Sin API oficial para apps locales · clave manual",
    }
}
fn note(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .text_size(px(11.))
        .text_color(color)
        .child(text.into())
}
/// What the owner must register, in the order the platform asks for it.
fn steps(platform: Platform, redirect: &str) -> Vec<String> {
    match platform {
        Platform::Twitch => vec![
            "1. Registra una aplicación en la consola de desarrolladores de Twitch con tipo de cliente «Public».".into(),
            "2. Como URL de redirección sirve http://localhost; el código de dispositivo no la usa.".into(),
            "3. Pega aquí su Client ID. Twitch no pide secreto para este flujo.".into(),
        ],
        Platform::Youtube => vec![
            "1. En Google Cloud crea un proyecto y activa «YouTube Data API v3».".into(),
            "2. Crea un cliente OAuth de tipo «App de escritorio» y añade tu cuenta como usuario de prueba.".into(),
            "3. Pega aquí el Client ID. Si Google rechaza el intercambio, guarda también el «client secret» de ese cliente.".into(),
        ],
        Platform::Kick => vec![
            "1. Activa la verificación en dos pasos en Kick y crea una app en Ajustes → Developer.".into(),
            format!("2. Registra exactamente esta dirección de retorno: {redirect}"),
            "3. Pega aquí el Client ID y guarda el «client secret»; Kick lo exige.".into(),
        ],
        Platform::Tiktok => vec![
            "1. En TikTok LIVE Producer elige emitir con software externo y copia la URL del servidor y la clave.".into(),
            "2. En Destinos RTMPS crea un destino con el host y la aplicación de esa URL.".into(),
            "3. Asocia la clave en el asistente seguro y aprueba el destino.".into(),
        ],
    }
}

impl Studio {
    fn connector_row(&self, platform: Platform) -> Value {
        self.production.connectors_status()["platforms"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["platform"] == platform.name())
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// Reloads the Client ID drafts and empties every secret field.
    pub(super) fn prepare_connectors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (index, platform) in OAUTH.into_iter().enumerate() {
            let saved = self.connector_row(platform)["client_id"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            self.connectors_ui.client_id[index]
                .update(cx, |state, cx| state.set_value(saved, window, cx));
            self.connectors_ui.client_secret[index]
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.connectors_ui.setup = None;
        cx.notify();
    }

    fn connector_run(
        &mut self,
        command: ConnectorCommand,
        success: &'static str,
        cx: &mut Context<Self>,
    ) -> bool {
        let done = self.command(Command::Connector(command), "UI", cx)["ok"] == true;
        if done {
            self.message = success.into();
            cx.notify();
        }
        done
    }

    fn save_connector_client_id(&mut self, platform: Platform, cx: &mut Context<Self>) -> bool {
        let Some(index) = slot(platform) else {
            return false;
        };
        let typed = self.connectors_ui.client_id[index]
            .read(cx)
            .value()
            .trim()
            .to_owned();
        self.connector_run(
            ConnectorCommand::ConfigureConnector {
                platform,
                client_id: (!typed.is_empty()).then_some(typed),
            },
            "Client ID guardado en la configuración local de Motive.",
            cx,
        )
    }

    fn save_connector_secret(
        &mut self,
        platform: Platform,
        remove: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = slot(platform) else {
            return;
        };
        let field = self.connectors_ui.client_secret[index].clone();
        let typed = field.read(cx).value().to_string();
        // The draft leaves the field before anything can fail or be drawn again.
        field.update(cx, |state, cx| state.set_value("", window, cx));
        let result = if remove {
            self.production
                .set_connector_client_secret_local(platform, None)
        } else if typed.is_empty() {
            Err(anyhow::anyhow!("INVALID_CLIENT_SECRET"))
        } else {
            self.production
                .set_connector_client_secret_local(platform, Some(typed))
        };
        self.message = match result {
            Ok(()) if remove => "Secreto eliminado del llavero.".into(),
            Ok(()) => {
                "Secreto guardado en el llavero de este Mac. Motive no lo muestra ni lo exporta."
                    .into()
            }
            Err(error) => failure(&error),
        };
        cx.notify();
    }

    fn connect_account(&mut self, platform: Platform, cx: &mut Context<Self>) {
        if let Some(index) = slot(platform) {
            let typed = self.connectors_ui.client_id[index]
                .read(cx)
                .value()
                .trim()
                .to_owned();
            let saved = self.connector_row(platform)["client_id"]
                .as_str()
                .map(str::to_owned);
            if !typed.is_empty()
                && saved.as_deref() != Some(typed.as_str())
                && !self.save_connector_client_id(platform, cx)
            {
                return;
            }
        }
        if self.connector_run(
            ConnectorCommand::ConnectAccount { platform },
            "Conexión iniciada. Autoriza a Motive en la página de la plataforma; aquí no se escribe ninguna contraseña.",
            cx,
        ) {
            self.connectors_ui.setup = None;
        }
    }

    fn open_connector_page(&mut self, url: &str, test_endpoints: bool, cx: &mut Context<Self>) {
        self.message = if openable(url, test_endpoints) {
            cx.open_url(url);
            "Página abierta en tu navegador predeterminado.".into()
        } else {
            "Motive no abre esa dirección: no es una página https de la plataforma.".into()
        };
        cx.notify();
    }

    fn copy_connector_text(&mut self, text: String, what: &'static str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.message = format!("{what} en el portapapeles.");
        cx.notify();
    }

    fn open_destinations_from_connectors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_destination_draft(None, window, cx);
        self.panel = Some(Panel::Destinations);
        self.picker = None;
        cx.notify();
    }

    fn confirm_disconnect_account(
        &mut self,
        platform: Platform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = self.connector_row(platform);
        let login = item["account"]["login"].as_str().unwrap_or("").to_owned();
        let kept = match item["account"]["destination_id"].as_str() {
            Some(id) => format!(
                " El destino «{id}» y su clave se conservan; elimínalo en Destinos RTMPS si ya no lo quieres."
            ),
            None => String::new(),
        };
        let description = format!(
            "Desconectar @{login} de {}. Motive pide a la plataforma que revoque el permiso y borra del llavero los permisos de esta cuenta.{kept}",
            platform.label()
        );
        let request = Rc::new(RefCell::new(Some(platform)));
        let weak = cx.entity().downgrade();
        self.panel = None;
        window.open_dialog(cx, move |dialog, _, _| {
            let request = request.clone();
            let weak = weak.clone();
            dialog
                .title(Text::new(
                    "connector-disconnect-title".into(),
                    "Desconectar cuenta".into(),
                ))
                .child(Text::new(
                    "connector-disconnect-body".into(),
                    description.clone().into(),
                ))
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.label("Cancelar")))
                        .child(
                            DialogAction::new()
                                .child(control("confirm-disconnect-account", "Desconectar")),
                        ),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text("Desconectar")
                        .cancel_text("Cancelar")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let Some(platform) = request.borrow_mut().take() else {
                                return true;
                            };
                            let _ = weak.update(cx, |view, cx| {
                                view.connector_run(
                                    ConnectorCommand::DisconnectAccount { platform },
                                    "Desconexión solicitada. Los permisos se borran del llavero aunque la plataforma no responda.",
                                    cx,
                                );
                            });
                            true
                        }),
                )
        });
        cx.notify();
    }

    fn prepare_youtube_broadcast(&mut self, cx: &mut Context<Self>) {
        let title = self
            .connectors_ui
            .broadcast_title
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let Some(made_for_kids) = self.connectors_ui.made_for_kids else {
            self.message =
                "Indica si la emisión es contenido para niños; YouTube exige declararlo.".into();
            cx.notify();
            return;
        };
        self.connector_run(
            ConnectorCommand::PrepareConnectorBroadcast {
                platform: Platform::Youtube,
                title,
                privacy: self.connectors_ui.privacy.into(),
                made_for_kids,
            },
            "Preparando la emisión en YouTube. No se transmite nada.",
            cx,
        );
    }

    pub(super) fn connectors_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let status = self.production.connectors_status();
        let now = status["now"].as_u64().unwrap_or(0);
        let closing = self.production.shutdown_requested
            || self.production.status()["output_lifecycle"]["shutdown_pending"] == true;
        let mut body = col().gap(px(12.)).child(label(
            "Motive obtiene el servidor y la clave de emisión por la API oficial de cada plataforma. Permisos y claves viven solo en el llavero de este Mac; la CLI y los agentes no pueden leerlos.",
            p.secondary,
        ));
        if let Some(code) = status["load_error"].as_str() {
            body = body.child(label(format!("{code} · {}", explain(code)), p.warn));
        }
        for (index, item) in status["platforms"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if let Ok(platform) = serde_json::from_value::<Platform>(item["platform"].clone()) {
                body = body.child(self.connector_card(index, platform, item, now, closing, p, cx));
            }
        }
        body.child(note(
            "Conectar una cuenta nunca inicia una emisión. Cada destino creado queda en borrador hasta que lo revises y apruebes, y emitir siempre pide tu confirmación en Motive.",
            p.muted,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn connector_card(
        &self,
        index: usize,
        platform: Platform,
        item: &Value,
        now: u64,
        closing: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let account = &item["account"];
        let job = &item["job"];
        let connected = account.is_object();
        let missing: Vec<&str> = item["missing"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let (state, tone) = if job.is_object() {
            if job["phase"] == "awaiting_user" {
                ("Esperando tu autorización", p.warn)
            } else {
                ("En curso", p.secondary)
            }
        } else if connected && account["needs_reconnect"] == true {
            ("Vuelve a conectar", p.warn)
        } else if connected {
            ("Conectada", p.ready)
        } else if item["official_api"] != true {
            ("Flujo manual", p.muted)
        } else if !missing.is_empty() {
            ("Falta configurar", p.warn)
        } else {
            ("Lista para conectar", p.secondary)
        };
        let card = col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.line)
            .child(
                row()
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(metrics::BODY))
                            .child(platform.label()),
                    )
                    .child(chip(state, tone)),
            )
            .child(note(summary(platform), p.muted));
        let card = if item["test_endpoints"] == true {
            card.child(label(
                "Esta plataforma apunta a servidores de prueba en 127.0.0.1 (config.json). No es la plataforma real.",
                p.warn,
            ))
        } else {
            card
        };
        let card = if job.is_object() {
            self.connector_progress(card, index, platform, item, now, p, cx)
        } else if connected {
            self.connector_account(card, index, platform, item, now, closing, p, cx)
        } else if item["official_api"] == true {
            self.connector_setup(card, index, platform, item, &missing, closing, p, cx)
        } else {
            self.connector_manual(card, index, platform, item, p, cx)
        };
        match item["last"]["error"]["code"].as_str() {
            Some(code) if !job.is_object() => card.child(label(
                format!(
                    "{code} · {}",
                    item["last"]["error"]["message"]
                        .as_str()
                        .unwrap_or_else(|| explain(code))
                ),
                p.warn,
            )),
            _ => card,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn connector_progress(
        &self,
        card: Div,
        index: usize,
        platform: Platform,
        item: &Value,
        now: u64,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let job = &item["job"];
        let authorization = &job["authorization"];
        let test_endpoints = item["test_endpoints"] == true;
        let cancel = quiet(("connector-cancel", index), "Cancelar")
            .disabled(job["cancel_requested"] == true)
            .accessibility_label(format!("Cancelar operación de {}", platform.label()))
            .on_click(cx.listener(move |view, _, _, cx| {
                let result = view.production.cancel_connector(platform);
                view.message = match result {
                    Ok(()) => "Cancelación solicitada.".into(),
                    Err(error) => failure(&error),
                };
                cx.notify();
            }));
        let Some(url) = authorization["browser_url"].as_str().map(str::to_owned) else {
            let caption = if job["cancel_requested"] == true {
                "Cancelando…"
            } else {
                match job["kind"].as_str().unwrap_or("") {
                    "connect" => "Contactando con la plataforma…",
                    "refresh" => "Renovando el permiso…",
                    "sync_destination" => "Obteniendo el servidor y la clave de emisión…",
                    "prepare_broadcast" => "Preparando la emisión…",
                    "disconnect" => "Revocando el permiso y borrando el llavero…",
                    _ => "Trabajando…",
                }
            };
            return card
                .child(label(caption, p.secondary))
                .child(row().child(cancel));
        };
        let expiry = remaining(now, authorization["expires_at"].as_u64().unwrap_or(0));
        let code = authorization["user_code"].as_str().map(str::to_owned);
        let mut card = card;
        if let Some(code) = &code {
            card = card
                .child(label(
                    format!(
                        "Escribe este código en la página de activación de {} e inicia sesión allí. Motive no ve tu contraseña.",
                        platform.label()
                    ),
                    p.secondary,
                ))
                .child(
                    row()
                        .child(
                            div()
                                .px(px(10.))
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .rounded(px(metrics::CONTROL_RADIUS))
                                .bg(p.sunken)
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(Text::new(
                                    ("connector-user-code", index).into(),
                                    code.clone().into(),
                                )),
                        )
                        .child(note(format!("El código {expiry}."), p.muted)),
                );
        } else {
            card = card.child(label(
                format!(
                    "Autoriza a Motive en la página de {}. Al terminar, el navegador vuelve a este Mac y la conexión se completa sola. El permiso de autorización {expiry}.",
                    platform.label()
                ),
                p.secondary,
            ));
        }
        let open = url.clone();
        let mut actions = row().flex_wrap().child(
            control(("connector-open", index), "Abrir página de autorización")
                .icon(IconName::ExternalLink)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.open_connector_page(&open, test_endpoints, cx);
                })),
        );
        if let Some(code) = code {
            actions = actions.child(
                quiet(("connector-copy-code", index), "Copiar código")
                    .icon(IconName::Copy)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.copy_connector_text(code.clone(), "Código copiado", cx);
                    })),
            );
        }
        card.child(actions.child(cancel))
    }

    #[allow(clippy::too_many_arguments)]
    fn connector_account(
        &self,
        card: Div,
        index: usize,
        platform: Platform,
        item: &Value,
        now: u64,
        closing: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let account = &item["account"];
        let name = platform.label();
        let stale = account["needs_reconnect"] == true;
        let destination = account["destination_id"].as_str();
        let mut card = card
            .child(
                div()
                    .text_size(px(metrics::BODY))
                    .text_color(p.ink)
                    .child(format!(
                        "{} · @{}",
                        account["display_name"].as_str().unwrap_or(""),
                        account["login"].as_str().unwrap_or("")
                    )),
            )
            .child(note(
                format!(
                    "Conectada {} · permiso renovado {} · el acceso actual {}",
                    ago(now, account["connected_at"].as_u64().unwrap_or(now)),
                    ago(now, account["refreshed_at"].as_u64().unwrap_or(now)),
                    remaining(now, account["access_expires_at"].as_u64().unwrap_or(0))
                ),
                p.muted,
            ));
        if stale {
            card = card.child(label(
                format!(
                    "El permiso caducó o fue revocado en {name}. Desconecta y vuelve a conectar la cuenta."
                ),
                p.warn,
            ));
        }
        card = card.child(label(
            match destination {
                Some(id) => format!(
                    "Destino «{id}» · clave obtenida {}. Revísalo y apruébalo en Destinos RTMPS antes de emitir.",
                    ago(now, account["key_synced_at"].as_u64().unwrap_or(now))
                ),
                None => "Todavía no hay un destino para esta cuenta.".into(),
            },
            p.secondary,
        ));
        let mut primary = row().flex_wrap().child(
            control(
                ("connector-sync", index),
                if destination.is_some() {
                    "Actualizar destino y clave"
                } else {
                    "Crear destino"
                },
            )
            .disabled(closing || stale)
            .accessibility_label(format!("Crear o actualizar el destino de {name}"))
            .on_click(cx.listener(move |view, _, _, cx| {
                view.connector_run(
                    ConnectorCommand::SyncConnectorDestination { platform },
                    "Obteniendo el servidor y la clave. El destino quedará en borrador.",
                    cx,
                );
            })),
        );
        if destination.is_some() {
            primary = primary.child(
                quiet(("connector-destinations", index), "Abrir destinos").on_click(cx.listener(
                    |view, _, window, cx| view.open_destinations_from_connectors(window, cx),
                )),
            );
        }
        card = card.child(primary).child(
            row()
                .flex_wrap()
                .child(
                    quiet(("connector-refresh", index), "Renovar permiso")
                        .disabled(closing || stale)
                        .accessibility_label(format!("Renovar permiso de {name}"))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.connector_run(
                                ConnectorCommand::RefreshConnector { platform },
                                "Renovando el permiso con la plataforma.",
                                cx,
                            );
                        })),
                )
                .child(
                    quiet(("connector-disconnect", index), "Desconectar…")
                        .disabled(closing)
                        .accessibility_label(format!("Desconectar cuenta de {name}"))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.confirm_disconnect_account(platform, window, cx);
                        })),
                ),
        );
        if platform == Platform::Youtube && destination.is_some() {
            card = self.youtube_broadcast(card, account, now, closing || stale, p, cx);
        }
        card.child(note(
            item["limits"].as_str().unwrap_or("").to_owned(),
            p.muted,
        ))
    }

    fn youtube_broadcast(
        &self,
        card: Div,
        account: &Value,
        now: u64,
        disabled: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = &self.connectors_ui;
        let mut block = col()
            .gap(px(8.))
            .pt(px(8.))
            .border_t_1()
            .border_color(p.line)
            .child(label("Emisión de YouTube", p.secondary).font_weight(FontWeight::SEMIBOLD))
            .child(note(
                "Crea una emisión en tu canal y la vincula al flujo de Motive. YouTube la pone en directo al recibir señal y la termina al cortar. Prepararla no transmite nada.",
                p.muted,
            ));
        if let Some(title) = account["broadcast"]["title"].as_str() {
            let privacy = account["broadcast"]["privacy"].as_str().unwrap_or("");
            block = block.child(label(
                format!(
                    "Preparada {}: «{title}» · {}{}",
                    ago(
                        now,
                        account["broadcast"]["created_at"].as_u64().unwrap_or(now)
                    ),
                    PRIVACY
                        .iter()
                        .find(|(id, _)| *id == privacy)
                        .map_or(privacy, |(_, caption)| caption),
                    if account["broadcast"]["made_for_kids"] == true {
                        " · contenido para niños"
                    } else {
                        ""
                    }
                ),
                p.ink,
            ));
        }
        block = block
            .child(
                Input::new(&ui.broadcast_title)
                    .aria_label("Título de la emisión")
                    .small()
                    .w_full(),
            )
            .child(row().flex_wrap().children(PRIVACY.map(|(id, caption)| {
                quiet((ElementId::from("broadcast-privacy"), id), caption)
                    .selected(ui.privacy == id)
                    .accessibility_label(format!("Privacidad {caption}"))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.connectors_ui.privacy = id;
                        cx.notify();
                    }))
            })))
            .child(
                row().flex_wrap().children(
                    [
                        (false, "No es para niños", "kids-no"),
                        (true, "Es para niños", "kids-yes"),
                    ]
                    .map(|(value, caption, id)| {
                        quiet((ElementId::from("broadcast-audience"), id), caption)
                            .selected(ui.made_for_kids == Some(value))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.connectors_ui.made_for_kids = Some(value);
                                cx.notify();
                            }))
                    }),
                ),
            )
            .child(
                row().child(
                    control("prepare-youtube-broadcast", "Preparar emisión")
                        .disabled(disabled)
                        .on_click(cx.listener(|view, _, _, cx| view.prepare_youtube_broadcast(cx))),
                ),
            );
        card.child(block)
    }

    #[allow(clippy::too_many_arguments)]
    fn connector_setup(
        &self,
        card: Div,
        index: usize,
        platform: Platform,
        item: &Value,
        missing: &[&str],
        closing: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = platform.label();
        let Some(field) = slot(platform) else {
            return card;
        };
        let typed = !self.connectors_ui.client_id[field]
            .read(cx)
            .value()
            .trim()
            .is_empty();
        let secret_missing = missing.contains(&"client_secret");
        let ready = (typed || !missing.contains(&"client_id")) && !secret_missing;
        let connect = control(("connector-connect", index), "Conectar cuenta")
            .disabled(closing || !ready)
            .accessibility_label(format!("Conectar cuenta de {name}"))
            .on_click(cx.listener(move |view, _, _, cx| view.connect_account(platform, cx)));
        if self.connectors_ui.setup != Some(platform) {
            let caption = match (missing.contains(&"client_id"), secret_missing) {
                (true, true) => {
                    format!("Faltan el Client ID y el «client secret» de tu aplicación de {name}.")
                }
                (true, false) => format!("Falta el Client ID de tu aplicación de {name}."),
                (false, true) => format!("Falta el «client secret» de tu aplicación de {name}."),
                (false, false) => format!(
                    "Aplicación registrada: {}",
                    item["client_id"].as_str().unwrap_or("")
                ),
            };
            let unfold = if missing.is_empty() {
                quiet(("connector-setup", index), "Configuración")
            } else {
                control(("connector-setup", index), "Configurar")
            }
            .accessibility_label(format!("Configurar la aplicación de {name}"))
            .on_click(cx.listener(move |view, _, _, cx| {
                view.connectors_ui.setup = Some(platform);
                cx.notify();
            }));
            if missing.is_empty() {
                return card
                    .child(label(caption, p.secondary))
                    .child(row().flex_wrap().child(connect).child(unfold));
            }
            return card.child(
                row()
                    .child(div().flex_1().min_w_0().child(label(caption, p.secondary)))
                    .child(unfold.flex_none()),
            );
        }
        let redirect = item["redirect_uri"].as_str().unwrap_or("").to_owned();
        let register = item["register_url"].as_str().unwrap_or("").to_owned();
        let mut card = card;
        if !missing.is_empty() {
            card = card.child(label(
                match (missing.contains(&"client_id"), secret_missing) {
                    (true, true) => format!(
                        "Faltan el Client ID y el «client secret» de tu aplicación de {name}. Motive no trae ninguno: los registras tú."
                    ),
                    (true, false) => format!(
                        "Falta el Client ID de tu aplicación de {name}. Motive no trae ninguno: lo registras tú."
                    ),
                    _ => format!("Falta el «client secret» de tu aplicación de {name}."),
                },
                p.warn,
            ));
        }
        card = card
            .children(
                steps(platform, &redirect)
                    .into_iter()
                    .map(|step| label(step, p.secondary)),
            )
            .child(
                row()
                    .flex_wrap()
                    .child(
                        quiet(
                            ("connector-register", index),
                            "Abrir consola de desarrolladores",
                        )
                        .icon(IconName::ExternalLink)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.open_connector_page(&register, false, cx);
                        })),
                    )
                    .when(platform == Platform::Kick, |actions| {
                        actions.child(
                            quiet(
                                ("connector-copy-redirect", index),
                                "Copiar dirección de retorno",
                            )
                            .icon(IconName::Copy)
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.copy_connector_text(
                                        redirect.clone(),
                                        "Dirección de retorno copiada",
                                        cx,
                                    );
                                },
                            )),
                        )
                    }),
            )
            .child(forms::field(
                "Client ID",
                &self.connectors_ui.client_id[field],
                p,
            ))
            .child(
                row().child(
                    quiet(("connector-save-id", index), "Guardar Client ID")
                        .disabled(closing)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.save_connector_client_id(platform, cx);
                        })),
                ),
            );
        if item["client_secret"] != "none" {
            let stored = item["client_secret_set"] == true;
            card = card
                .child(forms::field(
                    if item["client_secret"] == "required" {
                        "Client secret (obligatorio; se guarda en el llavero)"
                    } else {
                        "Client secret (opcional; se guarda en el llavero)"
                    },
                    &self.connectors_ui.client_secret[field],
                    p,
                ))
                .child(
                    row()
                        .flex_wrap()
                        .child(
                            quiet(("connector-save-secret", index), "Guardar en el llavero")
                                .disabled(closing)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.save_connector_secret(platform, false, window, cx);
                                })),
                        )
                        .when(stored, |actions| {
                            actions.child(
                                quiet(("connector-remove-secret", index), "Quitar secreto")
                                    .disabled(closing)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.save_connector_secret(platform, true, window, cx);
                                    })),
                            )
                        })
                        .child(note(
                            if stored {
                                "Hay un secreto guardado. Motive no puede mostrarlo."
                            } else {
                                "No hay ningún secreto guardado."
                            },
                            if stored { p.ready } else { p.muted },
                        )),
                );
        }
        card.child(row().flex_wrap().child(connect).child(
            quiet(("connector-fold", index), "Ocultar configuración").on_click(cx.listener(
                |view, _, _, cx| {
                    view.connectors_ui.setup = None;
                    cx.notify();
                },
            )),
        ))
        .child(note(
            item["limits"].as_str().unwrap_or("").to_owned(),
            p.muted,
        ))
    }

    fn connector_manual(
        &self,
        card: Div,
        index: usize,
        platform: Platform,
        item: &Value,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let page = item["register_url"].as_str().unwrap_or("").to_owned();
        let unfolded = self.connectors_ui.setup == Some(platform);
        let actions = row()
            .flex_wrap()
            .child(
                control(("connector-manual", index), "Crear destino manual").on_click(cx.listener(
                    |view, _, window, cx| view.open_destinations_from_connectors(window, cx),
                )),
            )
            .child(
                quiet(
                    ("connector-manual-steps", index),
                    if unfolded {
                        "Ocultar pasos"
                    } else {
                        "Ver pasos"
                    },
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.connectors_ui.setup = (!unfolded).then_some(platform);
                    cx.notify();
                })),
            );
        if !unfolded {
            return card
                .child(label(
                    "No hay conexión de cuenta: copia tú la dirección y la clave desde TikTok.",
                    p.secondary,
                ))
                .child(actions);
        }
        card.child(label(
            item["limits"].as_str().unwrap_or("").to_owned(),
            p.secondary,
        ))
        .children(
            steps(platform, "")
                .into_iter()
                .map(|step| label(step, p.secondary)),
        )
        .child(
            actions.child(
                quiet(("connector-manual-page", index), "Abrir LIVE Producer")
                    .icon(IconName::ExternalLink)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_connector_page(&page, false, cx);
                    })),
            ),
        )
        .child(note(
            "Motive solo emite por RTMPS y admite claves con letras, números, guion, guion bajo, punto y tilde. Si TikTok entrega una dirección RTMP sin TLS o una clave con «?» o «&», no se podrá guardar.",
            p.muted,
        ))
    }

    pub(super) fn connectors_action(&self, cx: &mut Context<Self>) -> Button {
        quiet("open-connectors", "Conectar cuenta…")
            .icon(IconName::CircleUser)
            .on_click(cx.listener(|view, _, window, cx| {
                view.prepare_connectors(window, cx);
                view.panel = Some(Panel::Connectors);
                view.picker = None;
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{ago, openable, remaining, steps};
    use crate::core::connectors::Platform;

    #[test]
    fn relative_times_read_naturally() {
        assert_eq!(ago(1_000, 990), "hace un momento");
        assert_eq!(ago(10_000, 10_000 - 600), "hace 10 min");
        assert_eq!(ago(100_000, 100_000 - 7_200), "hace 2 h");
        assert_eq!(ago(1_000_000, 1_000_000 - 259_200), "hace 3 días");
        assert_eq!(ago(5, 9), "hace un momento");
        assert_eq!(remaining(100, 100), "ya caducó");
        assert_eq!(remaining(100, 50), "ya caducó");
        assert_eq!(remaining(100, 160), "caduca en menos de 2 min");
        assert_eq!(remaining(0, 1_800), "caduca en 30 min");
        assert_eq!(remaining(0, 14_400), "caduca en 4 h");
        assert_eq!(remaining(0, 2_592_000), "caduca en 30 días");
    }

    #[test]
    fn only_https_pages_open_outside_tests() {
        assert!(openable(
            "https://www.twitch.tv/activate?device-code=ABCD",
            false
        ));
        assert!(!openable("http://127.0.0.1:4000/authorize", false));
        assert!(openable("http://127.0.0.1:4000/authorize", true));
        for url in [
            "http://example.com/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://id.kick.com/\nfile:///x",
            "https://id.kick.com/ x",
            "",
        ] {
            assert!(!openable(url, true), "{url}");
        }
    }

    #[test]
    fn every_platform_explains_what_to_register() {
        for platform in Platform::ALL {
            assert_eq!(steps(platform, "http://localhost:47821/callback").len(), 3);
        }
        assert!(
            steps(Platform::Kick, "http://localhost:47821/callback")[1]
                .contains("http://localhost:47821/callback")
        );
    }
}
