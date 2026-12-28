//! Preview/Program. Preview is a second look at one scene of the same graph:
//! it is not another graph, clock, encoder or output. Program only changes
//! through the existing scene transition entry point.
use crate::core::{Command, Production};
use crate::scene::{TransitionPhase, TransitionState};
use serde_json::{Value, json};

#[derive(Debug, Default)]
pub struct StudioMode {
    enabled: bool,
    preview: Option<String>,
    /// Transition started by this mode and the scene it leaves.
    pending: Option<(u64, String)>,
    failure: Option<String>,
}

/// What a finished (or replaced) transition means for Preview.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    Waiting,
    /// Program took the preview scene; show the scene that just left it.
    Swap,
    /// Cancelled, failed or replaced: keep what the user was preparing.
    Keep,
}
fn settle(operation: u64, state: &TransitionState) -> Settled {
    if state.operation_id != operation {
        return Settled::Keep;
    }
    match state.phase {
        TransitionPhase::Preparing | TransitionPhase::Running => Settled::Waiting,
        TransitionPhase::Completed => Settled::Swap,
        TransitionPhase::Idle | TransitionPhase::Cancelled | TransitionPhase::Failed => {
            Settled::Keep
        }
    }
}

impl Production {
    pub fn studio_mode_enabled(&self) -> bool {
        self.extras.studio.enabled
    }
    /// The scene the editor works on: Preview in studio mode, else Program.
    pub fn editing_scene(&self) -> &str {
        self.extras
            .studio
            .preview
            .as_deref()
            .filter(|id| self.extras.studio.enabled && self.graph().scene(id).is_ok())
            .unwrap_or(&self.graph().active_scene)
    }
    pub fn studio_mode_status(&self) -> Value {
        let mode = &self.extras.studio;
        json!({"enabled":mode.enabled,"program_scene":self.graph().active_scene,
            "preview_scene":mode.enabled.then(|| self.editing_scene()),
            "transition_pending":mode.pending.is_some(),"error":mode.failure,
            "view":self.engine.studio_preview_info(),"persisted":false})
    }
    pub(super) fn set_studio_mode(&mut self, enabled: bool) -> anyhow::Result<()> {
        if enabled == self.extras.studio.enabled {
            return Ok(());
        }
        if enabled {
            let scene = self.graph().active_scene.clone();
            self.engine.show_studio_preview(Some(&scene))?;
            self.extras.studio = StudioMode {
                enabled: true,
                preview: Some(scene),
                ..StudioMode::default()
            };
        } else {
            self.engine.show_studio_preview(None)?;
            self.extras.studio = StudioMode::default();
        }
        Ok(())
    }
    pub(super) fn set_preview_scene(&mut self, scene_id: &str) -> anyhow::Result<()> {
        anyhow::ensure!(self.extras.studio.enabled, "STUDIO_MODE_DISABLED");
        self.graph().scene(scene_id)?;
        self.engine.show_studio_preview(Some(scene_id))?;
        self.extras.studio.preview = Some(scene_id.to_owned());
        // A later choice wins over the swap of a transition still running.
        self.extras.studio.pending = None;
        Ok(())
    }
    pub(super) fn transition_preview(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(self.extras.studio.enabled, "STUDIO_MODE_DISABLED");
        let target = self.editing_scene().to_owned();
        let from = self.graph().active_scene.clone();
        anyhow::ensure!(
            target != from,
            "PREVIEW_ALREADY_IN_PROGRAM: elige otra escena en Vista previa"
        );
        anyhow::ensure!(
            !self.engine.scene_state().busy(),
            "TRANSITION_BUSY: espera o cancela la transición"
        );
        self.graph_command(Command::SelectScene { scene_id: target })?;
        self.extras.studio.pending = Some((self.engine.scene_state().operation_id, from));
        Ok(())
    }
    pub(super) fn snapshot_preview(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.extras.studio.enabled, "STUDIO_MODE_DISABLED");
        let mut frame = self
            .engine
            .studio_preview_if_new(0)
            .ok_or_else(|| anyhow::anyhow!("PREVIEW_NOT_READY"))?;
        for pixel in frame.pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        image::save_buffer(
            crate::paths::diagnostic_dir().join("studio-preview.png"),
            &frame.pixels,
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )?;
        Ok(())
    }
    /// A new scene is prepared off Program while studio mode is on.
    pub(in crate::core) fn stage_new_scene(&mut self, id: &str) -> bool {
        if self.extras.studio.enabled {
            self.extras.studio.preview = Some(id.to_owned());
        }
        self.extras.studio.enabled
    }
    pub(super) fn poll_studio_mode(&mut self) {
        if !self.extras.studio.enabled {
            return;
        }
        if let Some((operation, from)) = self.extras.studio.pending.clone() {
            match settle(operation, &self.engine.scene_state()) {
                Settled::Waiting => {}
                Settled::Keep => self.extras.studio.pending = None,
                Settled::Swap => {
                    self.extras.studio.pending = None;
                    self.extras.studio.preview = Some(from);
                    self.bump_external_revision();
                }
            }
        }
        // Every graph edit rebuilds native scenes and a video change removes
        // the view; follow the current ID. Same scene is a native no-op.
        let scene = self.editing_scene().to_owned();
        self.extras.studio.preview = Some(scene.clone());
        self.extras.studio.failure = self
            .engine
            .show_studio_preview(Some(&scene))
            .err()
            .map(|e| e.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::TransitionKind;
    fn state(operation_id: u64, phase: TransitionPhase) -> TransitionState {
        TransitionState {
            operation_id,
            phase,
            current_scene: "scene-1".into(),
            from_scene: None,
            target_scene: None,
            kind: TransitionKind::Cut,
            duration_ms: 0,
            progress: 0.,
            error: None,
            blocked_sources: vec![],
            source_instances_created: 0,
            scenes_built: 0,
        }
    }
    #[test]
    fn preview_swaps_only_when_its_own_transition_completes() {
        use TransitionPhase::*;
        for (operation, phase, expected) in [
            (4, Preparing, Settled::Waiting),
            (4, Running, Settled::Waiting),
            (4, Completed, Settled::Swap),
            (4, Cancelled, Settled::Keep),
            (4, Failed, Settled::Keep),
            (5, Completed, Settled::Keep),
        ] {
            assert_eq!(settle(4, &state(operation, phase)), expected, "{phase:?}");
        }
    }
}
