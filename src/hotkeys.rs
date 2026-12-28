//! Global shortcuts for a closed set of production actions. Agents may list
//! them; only the local settings screen can assign or clear one, so none of
//! the mutating methods here is a Command.
use crate::core::{Command, Production, data_dir, output::OutputTarget, show_control};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, c_char},
    fs,
    path::Path,
};

const FILE: &str = "hotkeys.json";
const LIMIT: usize = 64;
const COMMAND: u8 = 1;
const SHIFT: u8 = 2;
const CONTROL: u8 = 8;
const KEY_ESCAPE: u16 = 53;
const KEY_Z: u16 = 6;

unsafe extern "C" {
    fn motive_hotkey_register(index: u32, code: u16, modifiers: u32) -> i32;
    fn motive_hotkey_unregister_all();
    fn motive_hotkey_take() -> i32;
    fn motive_hotkey_system_reserved(code: u16, modifiers: u32) -> bool;
    fn motive_hotkey_capture_begin();
    fn motive_hotkey_capture_end();
    fn motive_hotkey_capture_take(code: *mut u16, modifiers: *mut u32) -> bool;
    fn motive_hotkey_label(code: u16, modifiers: u32) -> *mut c_char;
    fn motive_free(value: *mut c_char);
}

/// Everything a shortcut can do. Starting a stream is deliberately absent: it
/// needs a confirmation inside the app.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HotkeyAction {
    SelectScene { scene_id: String },
    ToggleRecording,
    SaveReplay,
    /// Saves the replay and makes a vertical clip with the quick framing.
    SaveReplayClip,
    ToggleMute { input_id: String },
    TransitionPreview,
    LiveDeck { button_id: String },
}
/// A physical key and modifier bits (command 1, shift 2, option 4, control 8).
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KeyCombo {
    pub code: u16,
    pub modifiers: u8,
}
impl KeyCombo {
    /// A global shortcut takes the keys away from every app, so it must be a
    /// combination nobody types: two modifiers, or a key above F12.
    pub fn validate(self) -> anyhow::Result<()> {
        anyhow::ensure!(self.code < 128 && self.modifiers < 16, "HOTKEY_INVALID");
        let above_f12 = matches!(self.code, 105 | 107 | 113 | 106 | 64 | 79 | 80 | 90);
        anyhow::ensure!(
            above_f12
                || (self.modifiers.count_ones() >= 2 && self.modifiers & (COMMAND | CONTROL) != 0),
            "HOTKEY_MODIFIERS_REQUIRED: usa ⌘ o ⌃ junto con otro modificador, o una tecla F13–F20"
        );
        anyhow::ensure!(
            !(self.code == KEY_Z && self.modifiers == COMMAND | SHIFT),
            "HOTKEY_RESERVED: ⇧⌘Z rehace cambios en el editor"
        );
        Ok(())
    }
    pub fn label(self) -> String {
        let raw = unsafe { motive_hotkey_label(self.code, self.modifiers.into()) };
        let label = unsafe { CStr::from_ptr(raw) }
            .to_string_lossy()
            .into_owned();
        unsafe { motive_free(raw) };
        label
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    action: HotkeyAction,
    key: KeyCombo,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    version: u32,
    bindings: Vec<Binding>,
}
impl Store {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.version == 1 && self.bindings.len() <= LIMIT,
            "HOTKEYS_INVALID"
        );
        for (index, binding) in self.bindings.iter().enumerate() {
            binding.key.validate()?;
            anyhow::ensure!(
                self.bindings[..index]
                    .iter()
                    .all(|other| other.key != binding.key && other.action != binding.action),
                "HOTKEY_DUPLICATE"
            );
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Hotkeys {
    bindings: Vec<Binding>,
    /// Registration result of each binding, by index.
    errors: Vec<Option<&'static str>>,
    load_error: Option<&'static str>,
    capturing: Option<HotkeyAction>,
    registered: bool,
    next_event: u64,
}
impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.release();
    }
}
/// One row of the settings screen.
pub struct HotkeyRow {
    pub action: HotkeyAction,
    pub label: String,
    pub shortcut: Option<String>,
    pub error: Option<&'static str>,
}
impl Hotkeys {
    pub fn load(directory: &Path) -> Self {
        let mut hotkeys = Self::default();
        match fs::read(directory.join(FILE)) {
            Ok(bytes) => match serde_json::from_slice::<Store>(&bytes)
                .ok()
                .filter(|store| store.validate().is_ok())
            {
                Some(store) => hotkeys.bindings = store.bindings,
                None => hotkeys.load_error = Some("HOTKEYS_INVALID"),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => hotkeys.load_error = Some("HOTKEYS_UNREADABLE"),
        }
        hotkeys
    }
    fn release(&mut self) {
        if self.registered {
            unsafe { motive_hotkey_unregister_all() };
            self.registered = false;
        }
        if self.capturing.take().is_some() {
            unsafe { motive_hotkey_capture_end() };
        }
    }
    fn register(&mut self) {
        unsafe { motive_hotkey_unregister_all() };
        self.registered = true;
        self.errors = (0..)
            .zip(&self.bindings)
            .map(|(index, binding)| {
                let key = binding.key;
                match unsafe { motive_hotkey_register(index, key.code, key.modifiers.into()) } {
                    0 => None,
                    -9878 => Some("HOTKEY_IN_USE"),
                    _ => Some("HOTKEY_UNAVAILABLE"),
                }
            })
            .collect();
    }
    /// Applies a complete new list, or keeps the old one and says why.
    fn replace(&mut self, bindings: Vec<Binding>, added: bool) -> anyhow::Result<()> {
        let store = Store {
            version: 1,
            bindings,
        };
        store.validate()?;
        let bytes = serde_json::to_vec_pretty(&store)?;
        let previous = std::mem::replace(&mut self.bindings, store.bindings);
        self.register();
        let failure = self.errors.last().copied().flatten().filter(|_| added);
        let result = match failure {
            Some(code) => Err(anyhow::anyhow!(
                "{code}: macOS no aceptó la combinación; otra app puede estar usándola"
            )),
            None => super::write_private(&data_dir().join(FILE), &bytes),
        };
        if result.is_err() {
            self.bindings = previous;
            self.register();
        } else {
            self.load_error = None;
        }
        result
    }
}

impl Production {
    fn hotkey_label(&self, action: &HotkeyAction) -> Option<String> {
        Some(match action {
            HotkeyAction::ToggleRecording => "Iniciar o detener la grabación".into(),
            HotkeyAction::SaveReplay => "Guardar repetición".into(),
            HotkeyAction::SaveReplayClip => "Guardar repetición y crear clip vertical".into(),
            HotkeyAction::TransitionPreview => "Transición de Vista previa a Programa".into(),
            HotkeyAction::SelectScene { scene_id } => {
                format!("Escena · {}", self.graph().scene(scene_id).ok()?.name)
            }
            HotkeyAction::ToggleMute { input_id } => {
                format!(
                    "Silenciar · {}",
                    self.audio_mixer.input(input_id).ok()?.name
                )
            }
            HotkeyAction::LiveDeck { button_id } => {
                let status = self.show_control_status();
                let button = status["deck"]["buttons"]
                    .as_array()?
                    .iter()
                    .find(|button| button["id"] == *button_id)?;
                format!("Live Deck · {}", button["label"].as_str()?)
            }
        })
    }
    fn hotkey_row(&self, action: HotkeyAction) -> HotkeyRow {
        let hotkeys = &self.extras.hotkeys;
        let index = hotkeys.bindings.iter().position(|b| b.action == action);
        let label = self.hotkey_label(&action);
        HotkeyRow {
            error: index.and_then(|i| {
                if label.is_none() {
                    Some("HOTKEY_TARGET_MISSING")
                } else {
                    hotkeys.errors.get(i).copied().flatten()
                }
            }),
            label: label.unwrap_or_else(|| "Acción sin destino".into()),
            shortcut: index.map(|i| hotkeys.bindings[i].key.label()),
            action,
        }
    }
    /// Every action the current production offers, then bindings whose scene,
    /// input or button no longer exists so they can still be cleared.
    pub fn hotkey_rows(&self) -> Vec<HotkeyRow> {
        let status = self.show_control_status();
        let mut actions = vec![
            HotkeyAction::ToggleRecording,
            HotkeyAction::SaveReplay,
            HotkeyAction::SaveReplayClip,
            HotkeyAction::TransitionPreview,
        ];
        actions.extend(
            self.graph()
                .scenes
                .iter()
                .map(|scene| HotkeyAction::SelectScene {
                    scene_id: scene.id.clone(),
                }),
        );
        actions.extend(
            self.audio_mixer
                .inputs
                .iter()
                .map(|input| HotkeyAction::ToggleMute {
                    input_id: input.id.clone(),
                }),
        );
        actions.extend(
            status["deck"]["buttons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|button| {
                    Some(HotkeyAction::LiveDeck {
                        button_id: button["id"].as_str()?.to_owned(),
                    })
                }),
        );
        for binding in &self.extras.hotkeys.bindings {
            if !actions.contains(&binding.action) {
                actions.push(binding.action.clone());
            }
        }
        actions
            .into_iter()
            .map(|action| self.hotkey_row(action))
            .collect()
    }
    pub(super) fn hotkeys_status(&self) -> Value {
        let bindings: Vec<_> = self
            .extras
            .hotkeys
            .bindings
            .iter()
            .map(|binding| {
                let row = self.hotkey_row(binding.action.clone());
                json!({"action":binding.action,"label":row.label,"shortcut":row.shortcut,"key":binding.key,
                    "registered":self.extras.hotkeys.registered && !matches!(row.error, Some("HOTKEY_IN_USE" | "HOTKEY_UNAVAILABLE")),
                    "error":row.error})
            })
            .collect();
        json!({"bindings":bindings,"limit":LIMIT,"error":self.extras.hotkeys.load_error,
            "assignment":"local_ui_only","permissions_required":[],
            "actions":["select_scene","toggle_recording","save_replay","save_replay_clip","toggle_mute","transition_preview","live_deck"]})
    }
    pub fn hotkeys_error(&self) -> Option<&'static str> {
        self.extras.hotkeys.load_error
    }
    pub fn hotkey_capturing(&self) -> Option<&HotkeyAction> {
        self.extras.hotkeys.capturing.as_ref()
    }
    /// Waits for one combination. Own shortcuts are released meanwhile so
    /// pressing one can be reported as a duplicate instead of firing.
    pub fn begin_hotkey_capture(&mut self, action: HotkeyAction) {
        unsafe {
            motive_hotkey_unregister_all();
            motive_hotkey_capture_begin();
        }
        self.extras.hotkeys.capturing = Some(action);
    }
    pub fn cancel_hotkey_capture(&mut self) {
        if self.extras.hotkeys.capturing.take().is_some() {
            unsafe { motive_hotkey_capture_end() };
            self.extras.hotkeys.register();
        }
    }
    /// `Some` once a combination was pressed: assigned, rejected or cancelled.
    pub fn poll_hotkey_capture(&mut self) -> Option<anyhow::Result<String>> {
        let action = self.extras.hotkeys.capturing.clone()?;
        let (mut code, mut modifiers) = (0, 0);
        if !unsafe { motive_hotkey_capture_take(&mut code, &mut modifiers) } {
            return None;
        }
        self.cancel_hotkey_capture();
        if code == KEY_ESCAPE && modifiers == 0 {
            return Some(Ok("Asignación cancelada".into()));
        }
        let key = KeyCombo {
            code,
            modifiers: modifiers as u8,
        };
        Some(
            self.assign_hotkey(action, key)
                .map(|()| format!("Atajo asignado: {}", key.label())),
        )
    }
    fn assign_hotkey(&mut self, action: HotkeyAction, key: KeyCombo) -> anyhow::Result<()> {
        key.validate()?;
        anyhow::ensure!(
            self.hotkey_label(&action).is_some(),
            "HOTKEY_TARGET_MISSING"
        );
        if let Some(other) = self
            .extras
            .hotkeys
            .bindings
            .iter()
            .find(|binding| binding.key == key && binding.action != action)
        {
            anyhow::bail!(
                "HOTKEY_DUPLICATE: {} ya se usa en «{}»",
                key.label(),
                self.hotkey_row(other.action.clone()).label
            );
        }
        anyhow::ensure!(
            !unsafe { motive_hotkey_system_reserved(key.code, key.modifiers.into()) },
            "HOTKEY_SYSTEM_CONFLICT: macOS ya usa {}",
            key.label()
        );
        let mut bindings = self.extras.hotkeys.bindings.clone();
        bindings.retain(|binding| binding.action != action);
        anyhow::ensure!(bindings.len() < LIMIT, "HOTKEY_LIMIT");
        bindings.push(Binding { action, key });
        self.extras.hotkeys.replace(bindings, true)
    }
    pub fn clear_hotkey(&mut self, action: &HotkeyAction) -> anyhow::Result<()> {
        self.cancel_hotkey_capture();
        let mut bindings = self.extras.hotkeys.bindings.clone();
        bindings.retain(|binding| binding.action != *action);
        self.extras.hotkeys.replace(bindings, false)
    }
    pub fn take_hotkey(&mut self) -> Option<HotkeyAction> {
        let index = usize::try_from(unsafe { motive_hotkey_take() }).ok()?;
        self.extras
            .hotkeys
            .bindings
            .get(index)
            .map(|binding| binding.action.clone())
    }
    /// The same command the UI would send for this action right now.
    pub fn hotkey_command(&mut self, action: &HotkeyAction) -> anyhow::Result<Command> {
        use super::StudioExtrasCommand as Extras;
        Ok(match action {
            HotkeyAction::SelectScene { scene_id } => {
                self.graph().scene(scene_id)?;
                let scene_id = scene_id.clone();
                if self.studio_mode_enabled() {
                    Command::StudioExtras(Extras::SetPreviewScene { scene_id })
                } else {
                    Command::SelectScene { scene_id }
                }
            }
            HotkeyAction::ToggleRecording => {
                let target = OutputTarget::Recording;
                if self.output_snapshot().get(target).native_busy {
                    Command::StopOutputTarget { target }
                } else {
                    Command::StartOutput { target }
                }
            }
            HotkeyAction::SaveReplay => Command::StudioExtras(Extras::SaveReplay),
            HotkeyAction::SaveReplayClip => {
                Command::Clip(crate::core::clip_runtime::ClipCommand::SaveReplayClip)
            }
            HotkeyAction::TransitionPreview => Command::StudioExtras(Extras::TransitionPreview),
            HotkeyAction::ToggleMute { input_id } => Command::SetAudioMute {
                input_id: input_id.clone(),
                muted: !self.audio_mixer.input(input_id)?.muted,
            },
            HotkeyAction::LiveDeck { button_id } => {
                let session = self.show_control_status()["session"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("SHOW_CONTROL_UNCONFIGURED"))?
                    .to_owned();
                self.extras.hotkeys.next_event += 1;
                Command::ShowControl(show_control::ShowControlCommand::PressShowControl {
                    session,
                    button_id: button_id.clone(),
                    event_id: format!(
                        "hotkey-{}-{}",
                        std::process::id(),
                        self.extras.hotkeys.next_event
                    ),
                })
            }
        })
    }
    pub(super) fn poll_hotkeys(&mut self) {
        if self.shutdown_requested {
            self.extras.hotkeys.release();
        } else if !self.extras.hotkeys.registered {
            self.extras.hotkeys.register();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(code: u16, modifiers: u8) -> KeyCombo {
        KeyCombo { code, modifiers }
    }
    #[test]
    fn shortcuts_need_a_combination_nobody_types() {
        for (combo, ok) in [
            (key(15, COMMAND | SHIFT), true),
            (key(15, CONTROL | 4), true),
            (key(15, COMMAND), false),
            (key(15, SHIFT | 4), false),
            (key(15, 0), false),
            (key(105, 0), true),
            (key(122, 0), false),
            (key(KEY_Z, COMMAND | SHIFT), false),
            (key(200, COMMAND | SHIFT), false),
            (key(15, 16 | COMMAND | SHIFT), false),
        ] {
            assert_eq!(combo.validate().is_ok(), ok, "{combo:?}");
        }
    }
    #[test]
    fn actions_are_a_closed_set_without_streaming() {
        for value in [
            json!({"kind":"select_scene","scene_id":"scene-1"}),
            json!({"kind":"toggle_recording"}),
            json!({"kind":"save_replay"}),
            json!({"kind":"save_replay_clip"}),
            json!({"kind":"toggle_mute","input_id":"input-1"}),
            json!({"kind":"transition_preview"}),
            json!({"kind":"live_deck","button_id":"goal"}),
        ] {
            assert!(serde_json::from_value::<HotkeyAction>(value).is_ok());
        }
        for value in [
            json!({"kind":"start_stream"}),
            json!({"kind":"start_output","target":"streaming"}),
            json!({"kind":"live_deck","button_id":"goal","confirmed":true}),
        ] {
            assert!(
                serde_json::from_value::<HotkeyAction>(value.clone()).is_err(),
                "{value}"
            );
        }
    }
    #[test]
    fn agents_cannot_assign_or_clear() {
        for op in [
            "assign_hotkey",
            "set_hotkey",
            "clear_hotkey",
            "begin_hotkey_capture",
        ] {
            assert!(crate::core::parse_command(json!({"op":op})).is_err());
            assert!(
                crate::control::tools()
                    .iter()
                    .all(|tool| tool["name"] != op),
                "{op}"
            );
        }
        assert!(crate::core::parse_command(json!({"op":"hotkeys"})).is_ok());
    }
    #[test]
    fn stored_bindings_reject_duplicates_and_unknown_versions() {
        let binding = |action, combo| Binding { action, key: combo };
        let store = |version, bindings| Store { version, bindings };
        let record = binding(HotkeyAction::ToggleRecording, key(15, COMMAND | SHIFT));
        let replay = binding(HotkeyAction::SaveReplay, key(1, COMMAND | SHIFT));
        assert!(
            store(1, vec![record.clone(), replay.clone()])
                .validate()
                .is_ok()
        );
        assert!(store(2, vec![record.clone()]).validate().is_err());
        let same_key = binding(HotkeyAction::SaveReplay, record.key);
        assert!(store(1, vec![record.clone(), same_key]).validate().is_err());
        let same_action = binding(HotkeyAction::ToggleRecording, replay.key);
        assert!(store(1, vec![record, same_action]).validate().is_err());
    }
}
