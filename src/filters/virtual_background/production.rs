//! Owner-thread side of «Fondo virtual»: the same prepare-and-commit path as
//! any other filter edit, plus the frame probe for key colour detection.
use super::*;
use crate::core::{Production, command_error};

const PROBE: (u32, u32) = (160, 90);

impl Production {
    fn virtual_background_source(&self, source_id: &str) -> anyhow::Result<&VisualSource> {
        self.graph()
            .sources
            .iter()
            .find(|s| s.id == source_id)
            .ok_or_else(|| anyhow::anyhow!("SOURCE_UNAVAILABLE"))
    }
    /// Dominant backdrop colour of the current frame of a source, unfiltered.
    fn detect_key(&self, source_id: &str) -> anyhow::Result<detect::Detection> {
        let pixels = self.engine.source_probe(source_id, PROBE.0, PROBE.1)?;
        detect::dominant_key(&pixels, PROBE.0, PROBE.1).ok_or_else(|| {
            anyhow::anyhow!(
                "KEY_COLOR_NOT_DETECTED: no single saturated colour covers the backdrop of this frame"
            )
        })
    }
    fn virtual_background_runtime(&self, source_id: &str, state: Option<&State>) -> Value {
        let runtime = self.engine.video_filter_state();
        let filters = runtime["sources"]
            .as_array()
            .and_then(|a| a.iter().find(|s| s["id"] == source_id))
            .map(|s| s["filters"].clone())
            .unwrap_or(Value::Null);
        let find = |id: Option<&str>| {
            id.and_then(|id| filters.as_array()?.iter().find(|f| f["id"] == id).cloned())
                .unwrap_or(Value::Null)
        };
        json!({"keyer":find(state.map(|s| s.keyer_filter_id.as_str())),
            "backdrop":find(state.and_then(|s| s.backdrop_filter_id.as_deref()))})
    }
    pub(in crate::core) fn virtual_background_summary(&self) -> Value {
        self.graph()
            .sources
            .iter()
            .filter_map(|s| {
                let state = state(&s.filters)?;
                let mut value = serde_json::to_value(&state).unwrap();
                value["source_id"] = json!(s.id);
                Some(value)
            })
            .collect()
    }
    pub(in crate::core) fn apply_virtual_background(
        &mut self,
        command: VirtualBackgroundCommand,
        origin: &str,
    ) -> Value {
        let query = command.query();
        let label = serde_json::to_value(&command).unwrap()["op"]
            .as_str()
            .unwrap()
            .to_owned();
        let result = (|| -> anyhow::Result<Value> {
            match &command {
                VirtualBackgroundCommand::VirtualBackgroundCapabilities => {
                    return Ok(capabilities(&self.engine.video_filter_state()));
                }
                VirtualBackgroundCommand::VirtualBackground { source_id } => {
                    let source = self.virtual_background_source(source_id)?;
                    let state = state(&source.filters);
                    return Ok(json!({"source_id":source_id,"supported":supports(source),
                        "virtual_background":state,
                        "runtime":self.virtual_background_runtime(source_id, state.as_ref())}));
                }
                VirtualBackgroundCommand::DetectVirtualBackgroundKey { source_id } => {
                    self.virtual_background_source(source_id)?;
                    return Ok(json!({"source_id":source_id,"detection":self.detect_key(source_id)?}));
                }
                _ => {}
            }
            anyhow::ensure!(
                !self.shutdown_pending && !self.shutdown_requested,
                "SHUTDOWN_PENDING: native output must finish before exit"
            );
            let source_id = command.source_id().expect("mutations name a source");
            let mut graph = self.graph().clone();
            let mut detection = Value::Null;
            match &command {
                VirtualBackgroundCommand::SetVirtualBackground {
                    mode, background, ..
                } => {
                    let mut mode = mode.clone();
                    if let Mode::GreenScreen { key_color, .. } = &mut mode
                        && key_color.is_none()
                    {
                        // One click: use what the frame shows; a source without a
                        // frame or without a clear backdrop starts from pure green.
                        anyhow::ensure!(
                            supports(self.virtual_background_source(source_id)?),
                            "VIRTUAL_BACKGROUND_UNSUPPORTED_SOURCE: use a camera, a capture, an image or a video"
                        );
                        match self.detect_key(source_id) {
                            Ok(found) => {
                                *key_color = Some(found.color);
                                detection = json!({"detected":true,"detection":found});
                            }
                            Err(e) => {
                                *key_color = Some(0x00ff00);
                                detection = json!({"detected":false,"fallback":"green",
                                    "reason":e.to_string()});
                            }
                        }
                    }
                    apply(&mut graph, source_id, &mode, background)?;
                }
                VirtualBackgroundCommand::ClearVirtualBackground { .. } => {
                    clear(&mut graph, source_id)?;
                }
                _ => unreachable!("queries returned above"),
            }
            let chain = self.commit_filter_chain(graph, source_id)?;
            Ok(json!({"source_id":source_id,"virtual_background":state(&chain),
                "key_detection":detection,"filters":chain}))
        })();
        match result {
            Ok(result) => {
                if !query {
                    self.poll_health();
                    self.bump_revision(crate::core::show_control::ledger::Cause::Command);
                    self.last_action = format!("{origin} · {label} · revisión {}", self.revision);
                }
                let mut value = json!({"ok":true,"pid":std::process::id(),"revision":self.revision,"result":result});
                if !query {
                    value["state"] = self.status();
                }
                value
            }
            Err(e) => {
                let mut value = command_error(e);
                value["revision"] = json!(self.revision);
                value
            }
        }
    }
}
