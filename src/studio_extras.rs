//! Studio mode and the other studio extras on the one Production owner.
//! One command family and one state field keep the shared core files small.
#[path = "studio_mode.rs"]
pub mod studio_mode;

use super::{Command, Production, admit_shutdown_mutation, command_error, show_control};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum StudioExtrasCommand {
    StudioMode,
    SetStudioMode { enabled: bool },
    SetPreviewScene { scene_id: String },
    TransitionPreview,
}
impl StudioExtrasCommand {
    pub fn query(&self) -> bool {
        matches!(self, Self::StudioMode)
    }
}
/// Queries the control client may repeat after a lost reply.
pub fn is_query(op: &str) -> bool {
    matches!(op, "studio_mode")
}

#[derive(Default)]
pub(super) struct State {
    pub(super) studio: studio_mode::StudioMode,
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
            _ => debug_assert!(!command.query()),
        }
        let result = (|| -> anyhow::Result<()> {
            admit_shutdown_mutation(
                &Command::StudioExtras(command.clone()),
                self.shutdown_pending,
                self.shutdown_requested,
            )?;
            match command {
                StudioExtrasCommand::StudioMode => unreachable!(),
                StudioExtrasCommand::SetStudioMode { enabled } => self.set_studio_mode(enabled),
                StudioExtrasCommand::SetPreviewScene { scene_id } => {
                    self.set_preview_scene(&scene_id)
                }
                StudioExtrasCommand::TransitionPreview => self.transition_preview(),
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
                response
            }
        }
    }
    /// Called once per health poll, after Program's own transition settled.
    pub(super) fn poll_studio_extras(&mut self) {
        self.poll_studio_mode();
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
        assert_eq!(tools.len(), 4);
    }
}
