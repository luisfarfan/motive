//! Studio mode and the other studio extras on the one Production owner.
//! One command family and one state field keep the shared core files small.
#[path = "hotkeys.rs"]
pub mod hotkeys;
#[path = "replay.rs"]
pub mod replay;
#[path = "studio_mode.rs"]
pub mod studio_mode;

use super::{Command, Production, admit_shutdown_mutation, command_error, output, show_control};
use replay::{MEGABYTES, ReplayBuffer, ReplayConfig, SECONDS};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum StudioExtrasCommand {
    StudioMode,
    SetStudioMode {
        enabled: bool,
    },
    SetPreviewScene {
        scene_id: String,
    },
    TransitionPreview,
    /// Writes the current Preview frame beside the Program snapshot.
    SnapshotPreview,
    ReplayBuffer,
    ConfigureReplayBuffer {
        duration_seconds: u32,
        memory_limit_mb: u32,
    },
    StartReplayBuffer,
    StopReplayBuffer,
    SaveReplay,
    RecoverReplayBuffer,
    /// Read-only: assigning a shortcut is a local UI operation.
    Hotkeys,
}
impl StudioExtrasCommand {
    pub fn query(&self) -> bool {
        matches!(self, Self::StudioMode | Self::ReplayBuffer | Self::Hotkeys)
    }
}
/// Queries the control client may repeat after a lost reply.
pub fn is_query(op: &str) -> bool {
    matches!(op, "studio_mode" | "replay_buffer" | "hotkeys")
}

#[derive(Default)]
pub(super) struct State {
    pub(super) studio: studio_mode::StudioMode,
    pub(super) replay: ReplayBuffer,
    pub(super) hotkeys: hotkeys::Hotkeys,
}
impl State {
    pub(super) fn load(directory: &Path) -> Self {
        Self {
            replay: ReplayBuffer::load(directory),
            hotkeys: hotkeys::Hotkeys::load(directory),
            ..Self::default()
        }
    }
}
/// Replaces a private settings file completely or leaves the old one.
pub(in crate::core) fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let temp = path.with_extension("json.tmp");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(temp, path)?;
    Ok(())
}

impl Production {
    pub(super) fn apply_studio_extras(
        &mut self,
        command: StudioExtrasCommand,
        origin: &str,
    ) -> Value {
        let label = serde_json::to_value(&command).expect("typed command")["op"]
            .as_str()
            .expect("tagged command")
            .to_owned();
        match &command {
            StudioExtrasCommand::StudioMode => {
                return json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"studio_mode":self.studio_mode_status()});
            }
            StudioExtrasCommand::ReplayBuffer => {
                return json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"replay_buffer":self.replay_status()});
            }
            StudioExtrasCommand::Hotkeys => {
                return json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"hotkeys":self.hotkeys_status()});
            }
            _ => debug_assert!(!command.query()),
        }
        let result = (|| -> anyhow::Result<()> {
            // Like the other outputs, stopping is still possible while closing.
            if !matches!(command, StudioExtrasCommand::StopReplayBuffer) {
                admit_shutdown_mutation(
                    &Command::StudioExtras(command.clone()),
                    self.shutdown_pending,
                    self.shutdown_requested,
                )?;
            }
            match command {
                StudioExtrasCommand::StudioMode
                | StudioExtrasCommand::ReplayBuffer
                | StudioExtrasCommand::Hotkeys => {
                    unreachable!()
                }
                StudioExtrasCommand::SetStudioMode { enabled } => self.set_studio_mode(enabled),
                StudioExtrasCommand::SetPreviewScene { scene_id } => {
                    self.set_preview_scene(&scene_id)
                }
                StudioExtrasCommand::TransitionPreview => self.transition_preview(),
                StudioExtrasCommand::SnapshotPreview => self.snapshot_preview(),
                StudioExtrasCommand::ConfigureReplayBuffer {
                    duration_seconds,
                    memory_limit_mb,
                } => self.configure_replay(ReplayConfig {
                    duration_seconds,
                    memory_limit_mb,
                }),
                StudioExtrasCommand::StartReplayBuffer => self.start_replay(),
                StudioExtrasCommand::StopReplayBuffer => {
                    self.stop_replay();
                    Ok(())
                }
                StudioExtrasCommand::SaveReplay => self.save_replay(),
                StudioExtrasCommand::RecoverReplayBuffer => self.recover_replay(),
            }
        })();
        self.poll_health();
        match result {
            Ok(()) => {
                self.bump_revision(show_control::ledger::Cause::Command);
                self.last_action = format!("{origin} · {label} · revisión {}", self.revision);
                json!({"ok":true,"state":self.status()})
            }
            Err(e) => {
                let mut response = command_error(e);
                response["revision"] = json!(self.revision);
                response["transition"] = json!(self.engine.scene_state());
                response["studio_mode"] = self.studio_mode_status();
                response["replay_buffer"] = self.replay_status();
                response
            }
        }
    }
    /// Called once per health poll, after Program's own transition settled.
    pub(super) fn poll_studio_extras(&mut self) {
        self.poll_studio_mode();
        self.poll_replay();
        self.poll_clips();
        self.poll_hotkeys();
    }
}

pub fn tools() -> Vec<Value> {
    use crate::control::tool;
    vec![
        tool(
            "studio_mode",
            "Modo estudio: si está activo, escena en Vista previa, escena en Programa y coste medido de la segunda vista.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "set_studio_mode",
            "Activa o desactiva Vista previa/Programa. Apagado por defecto y no se guarda en el proyecto. No cambia Programa ni las salidas.",
            json!({"enabled":{"type":"boolean"}}),
            &["enabled"],
            false,
        ),
        tool(
            "set_preview_scene",
            "Elige la escena que se prepara y edita en Vista previa. No cambia Programa. Requiere modo estudio activo.",
            json!({"scene_id":{"type":"string","minLength":1,"maxLength":48}}),
            &["scene_id"],
            false,
        ),
        tool(
            "transition_preview",
            "Lleva Vista previa a Programa con la transición configurada (configure_transition). Al completarse, la escena anterior queda en Vista previa. Consulta transition en status para el resultado.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "snapshot_preview",
            "Guarda un diagnóstico PNG local de Vista previa (var/evidence/studio-preview.png). Requiere modo estudio activo.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "replay_buffer",
            "Estado del búfer de repetición: duración y memoria configuradas, límites, segundos esperados y último guardado. También en status.outputs.replay_buffer.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "configure_replay_buffer",
            "Duración y memoria máximas del búfer de repetición. El límite de memoria manda: consulta expected_seconds. Requiere el búfer detenido; se guarda localmente.",
            json!({"duration_seconds":{"type":"integer","minimum":SECONDS.start(),"maximum":SECONDS.end()},
                "memory_limit_mb":{"type":"integer","minimum":MEGABYTES.start(),"maximum":MEGABYTES.end()}}),
            &["duration_seconds", "memory_limit_mb"],
            false,
        ),
        tool(
            "start_replay_buffer",
            "Empieza a conservar en memoria los últimos segundos de Programa con el perfil de grabación actual. No escribe ningún archivo hasta save_replay.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "stop_replay_buffer",
            "Detiene el búfer de repetición y descarta lo no guardado. Un guardado ya aceptado termina antes.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "save_replay",
            "Guarda en un MKV local los últimos segundos del búfer activo. Es asíncrono: consulta replay_buffer.last_save hasta completed o failed.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "recover_replay_buffer",
            "Reconoce un fallo del búfer de repetición ya detenido. No lo vuelve a iniciar.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "hotkeys",
            "Lista los atajos globales, su acción y si macOS los registró. Solo lectura: se asignan y quitan en la app.",
            json!({}),
            &[],
            true,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::parse_command;
    #[test]
    fn commands_are_closed_and_share_the_strict_parser() {
        for value in [
            json!({"op":"studio_mode"}),
            json!({"op":"set_studio_mode","enabled":true}),
            json!({"op":"set_preview_scene","scene_id":"scene-1"}),
            json!({"op":"transition_preview"}),
            json!({"op":"snapshot_preview"}),
            json!({"op":"replay_buffer"}),
            json!({"op":"configure_replay_buffer","duration_seconds":20,"memory_limit_mb":64}),
            json!({"op":"start_replay_buffer"}),
            json!({"op":"stop_replay_buffer"}),
            json!({"op":"save_replay"}),
            json!({"op":"recover_replay_buffer"}),
            json!({"op":"hotkeys"}),
        ] {
            assert!(
                matches!(
                    parse_command(value.clone()).unwrap(),
                    Command::StudioExtras(_)
                ),
                "{value}"
            );
        }
        for value in [
            json!({"op":"set_studio_mode"}),
            json!({"op":"set_studio_mode","enabled":"yes"}),
            json!({"op":"set_preview_scene","scene_id":"scene-1","cut":true}),
            json!({"op":"transition_preview","kind":"fade"}),
            json!({"op":"save_replay","path":"/tmp/x.mkv"}),
            json!({"op":"configure_replay_buffer","duration_seconds":20}),
        ] {
            assert!(parse_command(value.clone()).is_err(), "{value}");
        }
    }
    #[test]
    fn every_command_has_one_tool_and_queries_agree() {
        let tools = tools();
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(
                tool["annotations"]["readOnlyHint"],
                is_query(name),
                "{name}"
            );
        }
        assert_eq!(tools.len(), 12);
    }
}
