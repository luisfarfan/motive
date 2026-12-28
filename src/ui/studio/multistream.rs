//! Presentation of the simultaneous destinations. Production owns the policy;
//! the confirmation sheet is the only way to start an outside destination.
use super::*;
use crate::core::{
    destinations::group::{GroupMember, GroupStartRequest, GroupTarget},
    multistream::{DestinationRef, MAX_DESTINATIONS, MultistreamCommand as Multi, Selection},
    output::Transport,
};
use gpui_kit::component::{
    WindowExt,
    checkbox::Checkbox,
    dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
};
use std::{cell::RefCell, rc::Rc};

/// Test receivers offered without typing; commands accept any loopback port.
const LOCAL: [(Transport, u16); 3] = [
    (Transport::Rtmp, 19351),
    (Transport::Srt, 19352),
    (Transport::Whip, 19353),
];
const UPLOAD_MBPS: [u32; 5] = [10, 20, 50, 100, 300];

/// Program is leaving this Mac or being recorded.
pub(super) fn on_air(status: &Value) -> bool {
    crate::core::output::OutputTarget::ALL
        .iter()
        .any(|target| status["outputs"][target.name()]["phase"] == "active")
        || count(status, |d| d["phase"] == "active") > 0
}
pub(super) fn count(status: &Value, wanted: impl Fn(&Value) -> bool) -> usize {
    status["outputs"]["multistream"]["destinations"]
        .as_array()
        .map_or(0, |items| items.iter().filter(|d| wanted(d)).count())
}
fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tone {
    Quiet,
    Good,
    Warn,
}
/// One line per destination: phase first, then only what was measured.
fn describe_state(d: &Value) -> (String, Tone) {
    if let Some(code) = d["failure"]["code"].as_str() {
        let ending = if d["native_busy"] == true {
            " · finalizando"
        } else {
            ""
        };
        return (format!("Falló: {code}{ending}"), Tone::Warn);
    }
    if d["cancel_deferred"] == true {
        return ("Se detendrá al terminar de conectar".into(), Tone::Warn);
    }
    match d["phase"].as_str() {
        Some("starting" | "connecting") => return ("Conectando".into(), Tone::Warn),
        Some("stopping") => return ("Finalizando".into(), Tone::Warn),
        Some("active") => {}
        _ => {
            return match d["selection_error"].as_str() {
                Some(code) => (format!("No disponible: {code}"), Tone::Warn),
                None => ("Detenido".into(), Tone::Quiet),
            };
        }
    }
    let health = &d["health"];
    let (word, tone) = match health["level"].as_str() {
        Some("good") => ("estable", Tone::Good),
        Some("warning") => ("con pérdidas leves", Tone::Warn),
        Some("critical") => ("la conexión no alcanza", Tone::Warn),
        Some("stalled") => ("sin enviar datos", Tone::Warn),
        _ => ("midiendo", Tone::Good),
    };
    let mut text = format!(
        "En vivo {} · {word}",
        clock(d["active_duration_ms"].as_u64().unwrap_or(0))
    );
    if let Some(kbps) = health["sent_kbps"].as_u64() {
        text += &format!(" · {kbps} kb/s");
    }
    if let Some(lost) = health["dropped_percent"].as_f64() {
        text += &format!(" · {lost:.1} % perdido");
    }
    (text, tone)
}
/// Encoders and upload the selection needs, known before starting.
fn describe_plan(plan: &Value, destinations: usize) -> String {
    let encoders = plan["video_encoders"].as_array().map_or(0, Vec::len);
    let video = match (encoders, destinations) {
        (1, 1) => "1 encoder de video".into(),
        (1, _) => format!("1 encoder de video compartido por {destinations} destinos"),
        _ => format!("{encoders} encoders de video para {destinations} destinos"),
    };
    let upload = plan["required_upload_kbps"].as_u64().unwrap_or(0);
    if upload == 0 {
        format!("{video} · no usa tu conexión")
    } else {
        format!("{video} · subida {:.1} Mb/s", upload as f64 / 1000.)
    }
}
fn describe_member(member: &GroupMember) -> String {
    let profile = format!(
        "{} · {} · {} kb/s",
        profile_codec(member),
        member.profile.id,
        member.profile.bitrate_kbps
    );
    match &member.target {
        GroupTarget::Approved(spec) => format!(
            "{}\n   {} · {}:{}{}\n   {profile}",
            spec.name,
            spec.protocol.transport().label(),
            spec.host.as_str(),
            spec.port,
            spec.application.as_str(),
        ),
        GroupTarget::Local(_) => format!("{} (en este Mac)\n   {profile}", member.name()),
    }
}
fn profile_codec(member: &GroupMember) -> &'static str {
    member.profile.video_codec.label()
}
/// Everything the owner accepts with one answer.
fn sheet(members: &[GroupMember], plan: &Value) -> String {
    let list = members
        .iter()
        .enumerate()
        .map(|(index, member)| format!("{}. {}", index + 1, describe_member(member)))
        .collect::<Vec<_>>()
        .join("\n");
    let warnings: String = plan["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["message"].as_str())
        .map(|message| format!("\n{message}"))
        .collect();
    let srt = members.iter().any(
        |m| matches!(&m.target, GroupTarget::Approved(s) if s.protocol.transport() == Transport::Srt),
    );
    format!(
        "{list}\n\n{}{warnings}\n\nConfirmar inicia la emisión hacia todos los destinos de esta lista. Cada uno se detiene por separado y Motive no reconecta solo.{} La autorización caduca si el estado cambia o pasan 60 segundos.",
        describe_plan(
            plan,
            plan["video_encoders"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["destinations"].as_array())
                .map(Vec::len)
                .sum()
        ),
        if srt {
            " SRT cifra los medios, pero no verifica un certificado del receptor."
        } else {
            ""
        }
    )
}

impl Studio {
    /// Every row: approved destinations, then local receivers, then anything a
    /// command selected that is in neither list.
    fn multistream_choices(&self) -> Vec<(DestinationRef, String)> {
        let mut choices: Vec<_> = self.production.destinations_status()["destinations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| d["approval"] == "approved")
            .filter_map(|d| {
                let id = d["destination"]["id"].as_str()?.to_owned();
                let protocol = d["destination"]["protocol"].as_str()?.to_uppercase();
                let name = d["destination"]["name"].as_str().unwrap_or(&id);
                let name = format!("{name} · {protocol}");
                Some((DestinationRef::Approved { id }, name))
            })
            .collect();
        let local = |transport: Transport, port: u16| {
            format!("Prueba en este Mac · {} :{port}", transport.label())
        };
        choices.extend(LOCAL.map(|(transport, port)| {
            (
                DestinationRef::Local { transport, port },
                local(transport, port),
            )
        }));
        for selection in self.production.multistream_selection() {
            if !choices.iter().any(|(d, _)| *d == selection.destination) {
                let name = match &selection.destination {
                    DestinationRef::Local { transport, port } => local(*transport, *port),
                    DestinationRef::Approved { id } => id.clone(),
                };
                choices.push((selection.destination, name));
            }
        }
        choices
    }
    fn select_multistream(&mut self, destinations: Vec<Selection>, cx: &mut Context<Self>) {
        self.command(
            Command::Multistream(Multi::SelectMultistream { destinations }),
            "UI",
            cx,
        );
    }
    fn toggle_multistream(&mut self, destination: DestinationRef, cx: &mut Context<Self>) {
        let mut next = self.production.multistream_selection();
        if let Some(index) = next.iter().position(|s| s.destination == destination) {
            next.remove(index);
        } else {
            next.push(Selection {
                destination,
                profile_id: None,
            });
        }
        self.select_multistream(next, cx);
    }
    /// Streaming profile, then each saved profile, then back.
    fn cycle_multistream_profile(&mut self, key: &str, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.forms.profiles.iter().map(|p| p.id.clone()).collect();
        let mut next = self.production.multistream_selection();
        if let Some(selection) = next.iter_mut().find(|s| s.destination.key() == key) {
            selection.profile_id = match &selection.profile_id {
                None => ids.first().cloned(),
                Some(id) => {
                    let index = ids.iter().position(|p| p == id);
                    index.and_then(|i| ids.get(i + 1).cloned())
                }
            };
        }
        self.select_multistream(next, cx);
    }
    pub(super) fn request_multistream_start(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.production.prepare_multistream_start_local() {
            Ok(request) => self.confirm_multistream_start(request, window, cx),
            Err(error) => {
                self.message = format!("{error} · No se inició ningún destino.");
                cx.notify();
            }
        }
    }
    fn confirm_multistream_start(
        &mut self,
        request: GroupStartRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plan = self.production.multistream_status()["plan"].clone();
        let description = sheet(request.members(), &plan);
        let total = request.members().len();
        let action = match total {
            1 => "Transmitir a 1 destino".to_owned(),
            _ => format!("Transmitir a {total} destinos"),
        };
        let request = Rc::new(RefCell::new(Some(request)));
        let weak = cx.entity().downgrade();
        self.panel = None;
        window.open_dialog(cx, move |dialog, _, _| {
            let (request, weak) = (request.clone(), weak.clone());
            dialog
                .title(Text::new(
                    "multistream-start-title".into(),
                    "Confirmar transmisión simultánea".into(),
                ))
                .child(Text::new(
                    "multistream-start-body".into(),
                    description.clone().into(),
                ))
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|b| b.label("Cancelar")))
                        .child(
                            DialogAction::new()
                                .child(control("start-multistream-confirmed", action.clone())),
                        ),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(action.clone())
                        .cancel_text("Cancelar")
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let Some(request) = request.borrow_mut().take() else {
                                return true;
                            };
                            let _ = weak.update(cx, |view, cx| {
                                view.message =
                                    match view.production.start_multistream_local(request) {
                                        Ok(()) => "Inicio solicitado. Sigue cada destino en Salidas y comprueba la recepción en cada plataforma.".into(),
                                        Err(error) => format!("{error} · No se inició ningún destino."),
                                    };
                                cx.notify();
                            });
                            true
                        }),
                )
        });
        cx.notify();
    }
    /// Debug builds only, for captures without synthetic input. The value of
    /// `MOTIVE_UI_MULTISTREAM` is a JSON selection for the typed command, and
    /// opens the outputs panel; `sheet:` before it opens the confirmation sheet
    /// and `live:` starts it. A covered window paints only its first frames, so
    /// everything is ready before the first one.
    pub(super) fn inspect_multistream_on_launch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cfg!(debug_assertions) || std::mem::replace(&mut self.multistream_inspected, true) {
            return;
        }
        let Ok(wanted) = std::env::var("MOTIVE_UI_MULTISTREAM") else {
            return;
        };
        let (mode, selection) = match wanted.split_once(":[") {
            Some((mode, rest)) => (mode.to_owned(), format!("[{rest}")),
            None => (String::new(), wanted),
        };
        self.panel = Some(Panel::Output);
        self.multistream_first = true;
        self.prepare_forms(window, cx);
        if let Ok(destinations) = serde_json::from_str::<Vec<Selection>>(&selection) {
            self.select_multistream(destinations, cx);
        }
        // Sources need a moment before any start can be prepared.
        for _ in 0..80 {
            if mode.is_empty() || self.production.prepare_multistream_start_local().is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        match mode.as_str() {
            "sheet" => self.request_multistream_start(window, cx),
            "live" => {
                self.command(Command::Multistream(Multi::StartMultistream), "UI", cx);
                for _ in 0..50 {
                    std::thread::sleep(Duration::from_millis(100));
                    self.production.poll_health();
                }
            }
            _ => {}
        }
    }
    fn multistream_row(
        &self,
        status: &Value,
        destination: DestinationRef,
        name: String,
        full: bool,
        closing: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = Palette::new(self.dark);
        let key = destination.key();
        let state = status["outputs"]["multistream"]["destinations"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|d| d["key"] == key.as_str());
        let busy = state.is_some_and(|d| d["native_busy"] == true);
        let id = |prefix: &'static str| (ElementId::from(prefix), SharedString::from(key.clone()));
        let toggled = destination.clone();
        let mut entry = col().gap(px(2.)).child(
            Checkbox::new(id("multistream-choice"))
                .label(name)
                .checked(state.is_some())
                .disabled(busy || closing || (full && state.is_none()))
                .on_click(cx.listener(move |v, _: &bool, _, cx| {
                    v.toggle_multistream(toggled.clone(), cx);
                })),
        );
        let Some(state) = state else { return entry };
        let (text, tone) = describe_state(state);
        let color = match tone {
            Tone::Quiet => p.muted,
            Tone::Good => p.live,
            Tone::Warn => p.warn,
        };
        let command = |command: Multi| Command::Multistream(command);
        let key_for = key.clone();
        entry = entry.child(
            row()
                .pl(px(24.))
                .child(dot(color))
                .child(label(text, color).flex_1().min_w_0())
                .when(busy, |row| {
                    let stop = command(Multi::StopMultistreamDestination {
                        destination: key.clone(),
                    });
                    row.child(
                        self.action(id("multistream-stop"), "Detener", stop, cx)
                            .disabled(state["cancel_requested"] == true),
                    )
                })
                .when(!busy && state["recovery_required"] == true, |row| {
                    let recover = command(Multi::RecoverMultistreamDestination {
                        destination: key.clone(),
                    });
                    row.child(self.action(id("multistream-recover"), "Recuperar", recover, cx))
                }),
        );
        if !busy {
            let profile = state["profile_id"].as_str().map_or_else(
                || {
                    format!(
                        "Perfil de streaming ({})",
                        state["profile"]["id"].as_str().unwrap_or("—")
                    )
                },
                |id| format!("Perfil {id}"),
            );
            entry = entry.child(
                div().pl(px(16.)).child(
                    quiet(
                        id("multistream-profile"),
                        format!("{profile} · {} kb/s", state["profile"]["bitrate_kbps"]),
                    )
                    .tooltip("Cambiar al siguiente perfil. Con ajustes iguales, los destinos comparten encoder.")
                    .disabled(closing)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.cycle_multistream_profile(&key_for, cx);
                    })),
                ),
            );
        }
        entry
    }
    pub(super) fn multistream_card(&self, status: &Value, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let multi = &status["outputs"]["multistream"];
        let closing = status["output_lifecycle"]["shutdown_pending"] == true;
        let single = status["outputs"]["streaming"]["native_busy"] == true;
        let selected = count(status, |_| true);
        let waiting = count(status, |d| d["native_busy"] != true);
        let running = selected - waiting;
        let failed = count(status, |d| d["recovery_required"] == true);
        let live = count(status, |d| d["phase"] == "active");
        let (caption, color) = if failed > 0 {
            (format!("{live} en vivo · {failed} con error"), p.warn)
        } else if running > 0 {
            (format!("{live} de {running} en vivo"), p.live)
        } else if selected == 0 {
            (format!("Elige hasta {MAX_DESTINATIONS} destinos"), p.muted)
        } else {
            (format!("{selected} elegidos · detenidos"), p.muted)
        };
        let choices: Vec<_> = self
            .multistream_choices()
            .into_iter()
            .map(|(destination, name)| {
                self.multistream_row(
                    status,
                    destination,
                    name,
                    selected >= MAX_DESTINATIONS,
                    closing,
                    cx,
                )
            })
            .collect();
        let start = match (running, waiting) {
            (0, 0) => "Transmitir".to_owned(),
            (0, 1) => "Transmitir a 1 destino".to_owned(),
            (0, n) => format!("Transmitir a {n} destinos"),
            (_, 0) => "Todos transmitiendo".to_owned(),
            (_, n) => format!("Añadir {n} a la transmisión"),
        };
        let mut card = col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(p.sunken)
            .child(
                row().child(dot(color)).child(
                    label("Varios destinos a la vez", p.ink).font_weight(FontWeight::SEMIBOLD),
                ),
            )
            .child(label(caption, color))
            .children(choices)
            .child(
                row()
                    .child(
                        control("multistream-start", start)
                            .icon(IconName::Radio)
                            .disabled(closing || single || waiting == 0 || failed > 0)
                            .on_click(cx.listener(|v, _, window, cx| {
                                let pending = v.production.multistream_status();
                                let outside = pending["destinations"].as_array().is_some_and(|d| {
                                    d.iter()
                                        .any(|d| d["outside"] == true && d["native_busy"] != true)
                                });
                                if outside {
                                    v.request_multistream_start(window, cx);
                                } else {
                                    v.command(
                                        Command::Multistream(Multi::StartMultistream),
                                        "UI",
                                        cx,
                                    );
                                }
                            })),
                    )
                    .when(running > 0, |row| {
                        row.child(
                            control("multistream-stop-all", "Detener todos")
                                .icon(IconName::Square)
                                .on_click(cx.listener(|v, _, w, cx| {
                                    v.confirm_command(
                                        Command::Multistream(Multi::StopMultistream),
                                        w,
                                        cx,
                                    );
                                })),
                        )
                    }),
            );
        if single {
            card = card.child(label(
                "Detén la transmisión única para usar varios destinos.",
                p.warn,
            ));
        }
        if failed > 0 {
            card = card.child(label(
                "Los demás destinos continúan. Recupera el que falló antes de volver a iniciarlo; Motive no reconecta solo.",
                p.warn,
            ));
        }
        if selected > 0 {
            let plan = &multi["plan"];
            card = card.child(label(describe_plan(plan, selected), p.secondary));
            for warning in plan["warnings"].as_array().into_iter().flatten() {
                card = card.child(label(
                    warning["message"].as_str().unwrap_or_default().to_owned(),
                    p.warn,
                ));
            }
        }
        let declared = multi["upload_kbps"].as_u64();
        let speeds = UPLOAD_MBPS.map(|mbps| {
            let kbps = mbps * 1000;
            self.action(
                (
                    ElementId::from("multistream-upload"),
                    SharedString::from(mbps.to_string()),
                ),
                format!("{mbps}"),
                Command::Multistream(Multi::ConfigureMultistreamUpload {
                    // Pressing the current one forgets it.
                    upload_kbps: (declared != Some(kbps.into())).then_some(kbps),
                }),
                cx,
            )
            .selected(declared == Some(kbps.into()))
        });
        card.child(label(
            match declared {
                Some(kbps) => format!("Tu subida declarada: {:.0} Mb/s", kbps as f64 / 1000.),
                None => "¿Cuál es tu velocidad de subida, en Mb/s?".into(),
            },
            p.secondary,
        ))
        .child(row().flex_wrap().children(speeds))
        .children(
            multi["settings_error"]
                .as_str()
                .map(|code| label(format!("{code}: indica de nuevo tu subida"), p.warn)),
        )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` attribute would shadow this one.
    use super::{GroupMember, GroupTarget, Tone, describe_state, sheet};
    use crate::core::output::{LocalEndpoint, OutputProfile, Transport};
    use serde_json::{Value, json};

    #[test]
    fn one_sheet_names_every_destination_host_profile_and_warning() {
        let approved = |id: &str, protocol: &str, bitrate_kbps| GroupMember {
            key: id.into(),
            target: GroupTarget::Approved(
                serde_json::from_value(
                    json!({"id":id,"name":format!("Canal {id}"),"protocol":protocol,
                    "host":format!("{id}.example.com"),"port":443,"application":"/live",
                    "credential_ref":"kc_12345678-1234-1234-1234-123456789abc"}),
                )
                .unwrap(),
            ),
            profile: OutputProfile {
                bitrate_kbps,
                ..OutputProfile::default()
            },
        };
        let members = [
            approved("uno", "rtmps", 6000),
            approved("dos", "srt", 3000),
            GroupMember {
                key: "local:rtmp:19351".into(),
                target: GroupTarget::Local(LocalEndpoint {
                    transport: Transport::Rtmp,
                    port: 19351,
                }),
                profile: OutputProfile::default(),
            },
        ];
        let plan = json!(crate::core::multistream::plan::plan(
            &members,
            &json!({"videotoolbox_id":"vt"}),
            Some(9000)
        ));
        let text = sheet(&members, &plan);
        for wanted in [
            "1. Canal uno",
            "uno.example.com:443/live",
            "6000 kb/s",
            "2. Canal dos",
            "dos.example.com:443/live",
            "3. Receptor local RTMP :19351 (en este Mac)",
            "3 encoders de video para 3 destinos",
            "Habrá cortes",
            "no verifica un certificado",
            "60 segundos",
        ] {
            assert!(text.contains(wanted), "{wanted}\n{text}");
        }
        assert!(
            !text.contains("kc_"),
            "no credential reference in the sheet"
        );
    }
    #[test]
    fn a_row_says_what_was_measured_and_nothing_more() {
        let state = |value: Value| describe_state(&value);
        assert_eq!(state(json!({"phase":"idle"})).1, Tone::Quiet);
        assert_eq!(
            state(json!({"phase":"idle","selection_error":"DESTINATION_NOT_APPROVED"})).1,
            Tone::Warn
        );
        let (text, tone) = state(json!({"phase":"active","active_duration_ms":61_000,
            "health":{"level":"good","sent_kbps":2650,"dropped_percent":null}}));
        assert_eq!(text, "En vivo 00:01:01 · estable · 2650 kb/s");
        assert_eq!(tone, Tone::Good);
        let (text, tone) = state(json!({"phase":"active","active_duration_ms":0,
            "health":{"level":"critical","sent_kbps":900,"dropped_percent":7.25}}));
        assert!(text.ends_with("la conexión no alcanza · 900 kb/s · 7.2 % perdido"));
        assert_eq!(tone, Tone::Warn);
        let (text, _) = state(json!({"phase":"error","native_busy":false,
            "failure":{"code":"OUTPUT_DISCONNECTED"}}));
        assert_eq!(text, "Falló: OUTPUT_DISCONNECTED");
    }
}
