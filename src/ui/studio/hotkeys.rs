//! Settings screen for global shortcuts. Production owns and registers them.
use super::*;

impl Studio {
    /// Runs on the owner heartbeat, like every other local input.
    pub(super) fn poll_hotkeys(&mut self, cx: &mut Context<Self>) {
        if self.production.hotkey_capturing().is_some() && self.panel != Some(Panel::Hotkeys) {
            self.production.cancel_hotkey_capture();
        }
        if let Some(result) = self.production.poll_hotkey_capture() {
            self.message = result.unwrap_or_else(|error| error.to_string());
        }
        while let Some(action) = self.production.take_hotkey() {
            match self.production.hotkey_command(&action) {
                Ok(command) => {
                    self.command(command, "Atajo", cx);
                }
                Err(error) => self.message = error.to_string(),
            }
        }
    }
    pub(super) fn hotkeys_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let capturing = self.production.hotkey_capturing();
        let rows = self
            .production
            .hotkey_rows()
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let waiting = capturing == Some(&item.action);
                let bound = item.shortcut.is_some();
                let missing = item.error == Some("HOTKEY_TARGET_MISSING");
                let (assign, clear) = (item.action.clone(), item.action);
                col()
                    .py(px(4.))
                    .child(
                        row()
                            .child(label(item.label, p.ink).flex_1().min_w_0().truncate())
                            .children(
                                item.shortcut
                                    .filter(|_| !waiting)
                                    .map(|shortcut| label(shortcut, p.secondary)),
                            )
                            .when(!missing, |d| {
                                d.child(
                                    quiet(
                                        ("assign-hotkey", index),
                                        if waiting {
                                            "Pulsa las teclas…"
                                        } else if bound {
                                            "Cambiar"
                                        } else {
                                            "Asignar"
                                        },
                                    )
                                    .selected(waiting)
                                    .on_click(cx.listener(
                                        move |v, _, _, cx| {
                                            if v.production.hotkey_capturing() == Some(&assign) {
                                                v.production.cancel_hotkey_capture();
                                            } else {
                                                v.production.begin_hotkey_capture(assign.clone());
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .when(bound && !waiting, |d| {
                                d.child(
                                    quiet(("clear-hotkey", index), "")
                                        .icon(IconName::X)
                                        .tooltip("Quitar atajo")
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.message = match v.production.clear_hotkey(&clear) {
                                                Ok(()) => "Atajo eliminado".into(),
                                                Err(error) => error.to_string(),
                                            };
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .children(item.error.map(|code| {
                        label(
                            match code {
                                "HOTKEY_TARGET_MISSING" => {
                                    "La escena, entrada o botón ya no existe. Quita este atajo."
                                }
                                "HOTKEY_IN_USE" => "Otra app usa esta combinación. Elige otra.",
                                _ => "macOS no aceptó esta combinación. Elige otra.",
                            },
                            p.warn,
                        )
                    }))
            })
            .collect::<Vec<_>>();
        col()
            .gap(px(6.))
            .child(label(
                "Funcionan aunque otra app esté delante y no necesitan permisos de macOS.",
                p.secondary,
            ))
            .children(self.production.hotkeys_error().map(|code| {
                label(
                    format!("{code}: no se cargaron los atajos guardados"),
                    p.warn,
                )
            }))
            .children(rows)
            .child(label(
                "Usa ⌘ o ⌃ con otro modificador, o F13–F20. Esc cancela.",
                p.muted,
            ))
            .child(label(
                "En modo estudio, el atajo de una escena la prepara en Vista previa. Iniciar una transmisión no admite atajo: requiere confirmación aquí.",
                p.muted,
            ))
    }
}
