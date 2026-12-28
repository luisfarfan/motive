//! Vertical clips as studio commands: what the UI, CLI, MCP and the shortcut
//! ask for. The conversion itself lives in `clips` and its worker process.
use super::{
    Command, Production, admit_shutdown_mutation, command_error, data_dir, show_control,
    studio_extras::replay::SavePhase,
};
use crate::clips::{
    self, ClipPhase, Order,
    framing::{self, Framing},
    worker::{DEFAULT_MS, MAX_MS, MIN_MS},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

const FILE: &str = "vertical-clip.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClipCommand {
    Clips,
    CreateClip {
        recording_id: String,
        framing: Framing,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_ms: Option<u64>,
    },
    /// Writes one framed picture of the source, never a file in the library.
    PreviewClip {
        recording_id: String,
        framing: Framing,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at_ms: Option<u64>,
    },
    CancelClip,
    /// The framing of the one-step action; creating a clip also sets it.
    SetClipFraming {
        framing: Framing,
    },
    SaveReplayClip,
}
/// Queries the control client may repeat after a lost reply.
pub fn is_query(op: &str) -> bool {
    op == "clips"
}

#[derive(Default)]
pub(super) struct State {
    framing: Framing,
    load_error: Option<&'static str>,
    /// A replay being saved for a clip, with the layers of that moment.
    pending: Option<(u64, Order)>,
    /// Why the last one-step action made no clip.
    failure: Option<String>,
    announced: Option<u64>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Store {
    version: u32,
    framing: Framing,
}
impl State {
    pub(super) fn load(directory: &Path) -> Self {
        let mut state = Self::default();
        match fs::read(directory.join(FILE)) {
            Ok(bytes) => match serde_json::from_slice::<Store>(&bytes) {
                Ok(store) if store.version == 1 => state.framing = store.framing,
                _ => state.load_error = Some("CLIP_CONFIGURATION_INVALID"),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => state.load_error = Some("CLIP_CONFIGURATION_UNREADABLE"),
        }
        state
    }
}
fn picture() -> PathBuf {
    crate::paths::diagnostic_dir().join("clip-preview.png")
}

impl Production {
    pub fn clip_framing(&self) -> &Framing {
        &self.clip.framing
    }
    pub fn clips(&self) -> &clips::Clips {
        &self.recordings.clips
    }
    fn clips_status(&self) -> Value {
        json!({"version":1,"job":self.clips().status(),"queued":self.clips().queued(),
            "preview":self.clips().still(),"framing":self.clip.framing,"framing_error":self.clip.load_error,
            "replay_pending":self.clip.pending.is_some(),"replay_failure":self.clip.failure,
            "limits":{"default_ms":DEFAULT_MS,"min_ms":MIN_MS,"max_ms":MAX_MS,"queue":clips::QUEUE},
            "output":{"width":framing::WIDTH,"height":framing::HEIGHT,"container":"mp4","video":"h264","audio":"aac"}})
    }
    fn clip_order(
        &self,
        recording_id: String,
        framing: Framing,
        start_ms: Option<u64>,
        end_ms: Option<u64>,
    ) -> Order {
        let areas = framing::locate(&framing, self.graph());
        clips::order(recording_id, framing, areas, start_ms, end_ms)
    }
    /// A file some output is still writing has no end to clip from.
    fn clip_source_closed(&self, id: &str) -> anyhow::Result<()> {
        let recording = &self.output_snapshot().recording;
        let save = self.replay().last_save();
        let saving = save.phase == SavePhase::Saving
            && save.path.as_deref().map(Path::new)
                == Some(self.recordings.directory().join(id).as_path());
        anyhow::ensure!(
            !saving && !(recording.native_busy && self.recordings.owns(recording, id)),
            "RECORDING_IN_USE: espera a que termine la grabación"
        );
        Ok(())
    }
    fn set_clip_framing(&mut self, framing: Framing) -> anyhow::Result<()> {
        if self.clip.framing != framing || self.clip.load_error.is_some() {
            let bytes = serde_json::to_vec_pretty(&Store {
                version: 1,
                framing: framing.clone(),
            })?;
            super::studio_extras::write_private(&data_dir().join(FILE), &bytes)?;
            self.clip.framing = framing;
            self.clip.load_error = None;
        }
        Ok(())
    }
    fn save_replay_clip(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.clip.pending.is_none(),
            "REPLAY_SAVE_BUSY: espera a que termine el guardado anterior"
        );
        // Checked first: a full queue must not look like a clip on its way.
        self.recordings.clips.room()?;
        let order = self.clip_order(String::new(), self.clip.framing.clone(), None, None);
        self.save_replay()?;
        self.clip.failure = None;
        self.clip.pending = Some((self.replay().last_save().id, order));
        Ok(())
    }
    pub(super) fn apply_clip(&mut self, command: ClipCommand, origin: &str) -> Value {
        if matches!(command, ClipCommand::Clips) {
            return json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"clips":self.clips_status()});
        }
        let label = serde_json::to_value(&command).expect("typed command")["op"]
            .as_str()
            .expect("tagged command")
            .to_owned();
        // A picture changes nothing that another client could have read.
        let picture_only = matches!(command, ClipCommand::PreviewClip { .. });
        let result = (|| -> anyhow::Result<()> {
            admit_shutdown_mutation(
                &Command::Clip(command.clone()),
                self.shutdown_pending,
                self.shutdown_requested,
            )?;
            match command {
                ClipCommand::Clips => unreachable!(),
                ClipCommand::CreateClip {
                    recording_id,
                    framing,
                    start_ms,
                    end_ms,
                } => {
                    self.clip_source_closed(&recording_id)?;
                    let order = self.clip_order(recording_id, framing.clone(), start_ms, end_ms);
                    let directory = self.recordings.directory().to_owned();
                    self.recordings.clips.create(&directory, order)?;
                    self.set_clip_framing(framing)?;
                }
                ClipCommand::PreviewClip {
                    recording_id,
                    framing,
                    at_ms,
                } => {
                    self.clip_source_closed(&recording_id)?;
                    let order = self.clip_order(recording_id, framing, at_ms, None);
                    let directory = self.recordings.directory().to_owned();
                    self.recordings
                        .clips
                        .preview(&directory, order, &picture())?;
                }
                ClipCommand::CancelClip => self.recordings.clips.cancel(),
                ClipCommand::SetClipFraming { framing } => self.set_clip_framing(framing)?,
                ClipCommand::SaveReplayClip => self.save_replay_clip()?,
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                if !picture_only {
                    self.bump_revision(show_control::ledger::Cause::Command);
                    self.last_action = format!("{origin} · {label} · revisión {}", self.revision);
                }
                json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"clips":self.clips_status()})
            }
            Err(e) => {
                let mut response = command_error(e);
                response["revision"] = json!(self.revision);
                response["clips"] = self.clips_status();
                response
            }
        }
    }
    /// For the UI while a clip or a picture is being made: no health checks.
    pub fn poll_clip_jobs(&mut self) {
        self.recordings.poll();
        self.poll_clips();
    }
    /// Called once per health poll, after the replay buffer settled.
    pub(super) fn poll_clips(&mut self) {
        if let Some((id, _)) = &self.clip.pending {
            let save = self.replay().last_save().clone();
            if save.id != *id || save.phase != SavePhase::Saving {
                let (id, mut order) = self.clip.pending.take().expect("checked above");
                let result = if save.id == id && save.phase == SavePhase::Completed {
                    order.recording_id = save
                        .path
                        .as_deref()
                        .and_then(|path| Path::new(path).file_name()?.to_str())
                        .unwrap_or_default()
                        .to_owned();
                    let directory = self.recordings.directory().to_owned();
                    self.recordings
                        .clips
                        .create(&directory, order)
                        .map_err(|e| e.code.to_owned())
                } else {
                    Err(save.failure.unwrap_or("REPLAY_SAVE_FAILED".into()))
                };
                if let Err(code) = result {
                    self.last_action = format!("{code}: no se creó el clip");
                    self.clip.failure = Some(code);
                }
                self.bump_external_revision();
            }
        }
        let ended = self
            .clips()
            .status()
            .filter(|s| s.phase != ClipPhase::Running && self.clip.announced != Some(s.sequence));
        if let Some(status) = ended {
            self.clip.announced = Some(status.sequence);
            self.last_action = match (status.phase, status.error) {
                (ClipPhase::Completed, _) => format!("Clip vertical listo: {}", status.output_id),
                (ClipPhase::Cancelled, _) => "Clip cancelado".into(),
                (_, failure) => format!(
                    "{}: no se creó el clip",
                    failure.map_or("CLIP_WORKER_FAILED", |f| f.code)
                ),
            };
            self.bump_external_revision();
        }
    }
}

pub fn tools() -> Vec<Value> {
    use crate::control::tool;
    let id = json!({"type":"string","pattern":"^motive-[0-9]{1,24}(-clip)?\\.(mkv|mp4|mov)$"});
    let region = json!({"oneOf":[
        {"type":"object","properties":{"area":{"enum":["full","center"]}},"required":["area"],"additionalProperties":false},
        {"type":"object","properties":{"area":{"const":"layer"},"layer_id":{"type":"string","minLength":1,"maxLength":48}},"required":["area","layer_id"],"additionalProperties":false}]});
    let framing = json!({"description":"Encuadre para material 16:9; el material 9:16 solo se recorta en el tiempo.","oneOf":[
        {"type":"object","properties":{"preset":{"const":"center_crop"}},"required":["preset"],"additionalProperties":false},
        {"type":"object","properties":{"preset":{"const":"follow_layer"},"layer_id":{"type":"string","minLength":1,"maxLength":48}},"required":["preset","layer_id"],"additionalProperties":false},
        {"type":"object","properties":{"preset":{"const":"stacked"},"top":region,"bottom":region},"required":["preset","top","bottom"],"additionalProperties":false}]});
    let ms = |text: &str| json!({"type":"integer","minimum":0,"description":text});
    vec![
        tool(
            "clips",
            "Estado de los clips verticales: trabajo actual o último, cola, vista previa, encuadre rápido y límites.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "create_clip",
            "Crea un MP4 vertical 1080x1920 (H.264/AAC) desde una grabación o repetición cerrada de la biblioteca. Sin rango usa los últimos 30 s; máximo 180 s. No cambia el original ni publica nada. Asíncrono: consulta clips.job.",
            json!({"recording_id":id,"framing":framing,"start_ms":ms("Inicio en la grabación"),"end_ms":ms("Final en la grabación")}),
            &["recording_id", "framing"],
            false,
        ),
        tool(
            "preview_clip",
            "Escribe una imagen PNG local con el encuadre aplicado (clips.preview.path) e informa duración y tamaño del original. MCP no devuelve la imagen.",
            json!({"recording_id":id,"framing":framing,"at_ms":ms("Momento de la grabación")}),
            &["recording_id", "framing"],
            false,
        ),
        tool(
            "cancel_clip",
            "Cancela el clip que se está creando y borra su archivo incompleto. Los que esperan en la cola continúan.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "set_clip_framing",
            "Guarda el encuadre que usa save_replay_clip. create_clip también lo actualiza.",
            json!({"framing":framing}),
            &["framing"],
            false,
        ),
        tool(
            "save_replay_clip",
            "Guarda la repetición y crea un clip vertical de sus últimos 30 s con el último encuadre. Requiere el búfer de repetición activo.",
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
        let center = json!({"preset":"center_crop"});
        let layer = json!({"preset":"follow_layer","layer_id":"layer-3"});
        let stacked = json!({"preset":"stacked","top":{"area":"layer","layer_id":"layer-3"},"bottom":{"area":"center"}});
        for value in [
            json!({"op":"clips"}),
            json!({"op":"create_clip","recording_id":"motive-1.mkv","framing":center}),
            json!({"op":"create_clip","recording_id":"motive-1.mkv","framing":layer,"start_ms":0,"end_ms":9000}),
            json!({"op":"preview_clip","recording_id":"motive-1.mkv","framing":stacked,"at_ms":10}),
            json!({"op":"cancel_clip"}),
            json!({"op":"set_clip_framing","framing":stacked}),
            json!({"op":"save_replay_clip"}),
        ] {
            assert!(
                matches!(parse_command(value.clone()), Ok(Command::Clip(_))),
                "{value}"
            );
        }
        for value in [
            json!({"op":"create_clip","recording_id":"motive-1.mkv"}),
            json!({"op":"create_clip","recording_id":"motive-1.mkv","framing":{"preset":"zoom"}}),
            json!({"op":"create_clip","recording_id":"motive-1.mkv","framing":center,"output":"/tmp/x.mp4"}),
            json!({"op":"create_clip","recording_id":"motive-1.mkv","framing":center,"start_ms":-1}),
            json!({"op":"set_clip_framing","framing":{"preset":"center_crop","layer_id":"x"}}),
            json!({"op":"save_replay_clip","framing":center}),
        ] {
            assert!(parse_command(value.clone()).is_err(), "{value}");
        }
    }
    #[test]
    fn every_command_has_one_tool_and_queries_agree() {
        let tools = tools();
        assert_eq!(tools.len(), 6);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(
                tool["annotations"]["readOnlyHint"],
                is_query(name),
                "{name}"
            );
        }
    }
    #[test]
    fn a_damaged_saved_framing_is_reported_and_not_used() {
        let directory = std::env::temp_dir().join(format!("motive-clip-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        assert_eq!(State::load(&directory).load_error, None);
        for (text, expected, failed) in [
            (
                r#"{"version":1,"framing":{"preset":"follow_layer","layer_id":"cam"}}"#,
                Framing::FollowLayer {
                    layer_id: "cam".into(),
                },
                false,
            ),
            (
                r#"{"version":2,"framing":{"preset":"center_crop"}}"#,
                Framing::CenterCrop,
                true,
            ),
        ] {
            fs::write(directory.join(FILE), text).unwrap();
            let state = State::load(&directory);
            assert_eq!(state.framing, expected);
            assert_eq!(state.load_error.is_some(), failed);
        }
        fs::remove_dir_all(directory).unwrap();
    }
}
