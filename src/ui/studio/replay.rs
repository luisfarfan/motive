//! Presentation of the replay buffer. Production owns its state and files.
use super::*;
use crate::core::studio_extras::StudioExtrasCommand as Extras;

const DURATIONS: [u32; 5] = [15, 30, 60, 120, 300];
const MEMORY: [u32; 4] = [128, 256, 512, 1024];

impl Studio {
    /// Header shortcut, only while there is something to save.
    pub(super) fn replay_save_control(
        &self,
        status: &Value,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let slot = &status["outputs"]["replay_buffer"];
        (slot["phase"] == "active").then(|| {
            let saving = slot["last_save"]["phase"] == "saving";
            control(
                "save-replay-header",
                if saving {
                    "Guardando…"
                } else {
                    "Guardar repetición"
                },
            )
            .icon(IconName::Save)
            .disabled(saving)
            .tooltip(SharedString::from(format!(
                "Guardar los últimos {} segundos en un MKV",
                slot["expected_seconds"]
            )))
            .on_click(cx.listener(|v, _, _, cx| {
                v.command(Command::StudioExtras(Extras::SaveReplay), "UI", cx);
            }))
        })
    }
    pub(super) fn replay_card(&self, status: &Value, cx: &mut Context<Self>) -> Div {
        let p = Palette::new(self.dark);
        let slot = &status["outputs"]["replay_buffer"];
        let busy = slot["native_busy"] == true;
        let failed = slot["recovery_required"] == true;
        let closing = status["output_lifecycle"]["shutdown_pending"] == true;
        let active = slot["phase"] == "active";
        let config = self.production.replay().config();
        let (caption, color) = match slot["phase"].as_str() {
            Some("active") => ("Conservando en memoria", p.ready),
            Some("starting") => ("Iniciando", p.warn),
            Some("stopping") => ("Finalizando", p.warn),
            Some("error") => ("Requiere recuperación", p.warn),
            _ => ("Detenido", p.muted),
        };
        let run = |command: Extras| Command::StudioExtras(command);
        let toggle = if failed {
            self.action(
                "replay-recover",
                "Recuperar",
                run(Extras::RecoverReplayBuffer),
                cx,
            )
            .disabled(busy)
        } else if busy {
            self.action("replay-stop", "Detener", run(Extras::StopReplayBuffer), cx)
                .disabled(!active)
        } else {
            self.action(
                "replay-start",
                "Activar",
                run(Extras::StartReplayBuffer),
                cx,
            )
        };
        let choice = |id: &'static str, text: String, selected: bool, next: (u32, u32)| {
            quiet(
                (ElementId::from(id), SharedString::from(text.clone())),
                text,
            )
            .selected(selected)
            .disabled(busy || closing)
            .on_click(cx.listener(move |v, _, _, cx| {
                v.command(
                    Command::StudioExtras(Extras::ConfigureReplayBuffer {
                        duration_seconds: next.0,
                        memory_limit_mb: next.1,
                    }),
                    "UI",
                    cx,
                );
            }))
        };
        let durations = DURATIONS.map(|seconds| {
            choice(
                "replay-duration",
                format!("{seconds} s"),
                config.duration_seconds == seconds,
                (seconds, config.memory_limit_mb),
            )
        });
        let memory = MEMORY.map(|megabytes| {
            choice(
                "replay-memory",
                format!("{megabytes} MiB"),
                config.memory_limit_mb == megabytes,
                (config.duration_seconds, megabytes),
            )
        });
        let expected = slot["expected_seconds"].as_u64().unwrap_or(0);
        let mut card = col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(p.sunken)
            .child(row().child(dot(color)).child(
                label("Búfer de repetición", p.ink).font_weight(FontWeight::SEMIBOLD),
            ))
            .child(label(caption, color))
            .child(
                row()
                    .child(toggle.disabled(closing && !busy))
                    .child(
                        self.action("replay-save", "Guardar ahora", run(Extras::SaveReplay), cx)
                            .disabled(!active || slot["last_save"]["phase"] == "saving"),
                    )
                    .child(
                        self.action(
                            "replay-save-clip",
                            "Guardar y crear clip",
                            Command::Clip(crate::core::clip_runtime::ClipCommand::SaveReplayClip),
                            cx,
                        )
                        .disabled(!active || slot["last_save"]["phase"] == "saving"),
                    ),
            )
            .child(label("Duración", p.secondary))
            .child(row().flex_wrap().children(durations))
            .child(label("Límite de memoria", p.secondary))
            .child(row().flex_wrap().children(memory))
            .child(label(
                format!(
                    "Conserva unos {expected} s con el perfil de grabación. Necesita {} MiB para {} s.",
                    slot["estimated_memory_mb"], config.duration_seconds
                ),
                if expected < u64::from(config.duration_seconds) {
                    p.warn
                } else {
                    p.muted
                },
            ));
        if let Some(code) = slot["configuration_error"].as_str() {
            card = card.child(label(
                format!("{code}: se usan los valores por defecto"),
                p.warn,
            ));
        }
        if let Some(code) = slot["failure"]["code"].as_str() {
            card = card.child(label(code.to_owned(), p.warn));
        }
        let save = &slot["last_save"];
        let file = save["path"]
            .as_str()
            .and_then(|path| std::path::Path::new(path).file_name()?.to_str())
            .unwrap_or("—");
        match save["phase"].as_str() {
            Some("saving") => card.child(label("Guardando la repetición…", p.warn)),
            Some("completed") => card.child(
                label(
                    format!(
                        "Última repetición: {file} · {:.1} MiB",
                        save["bytes"].as_u64().unwrap_or(0) as f64 / 1_048_576.
                    ),
                    p.secondary,
                )
                .truncate(),
            ),
            Some("failed") => card.child(label(
                format!(
                    "{}: la repetición no se guardó",
                    save["failure"].as_str().unwrap_or("REPLAY_SAVE_FAILED")
                ),
                p.warn,
            )),
            _ => card,
        }
    }
}
