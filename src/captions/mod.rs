//! «Subtítulos»: speech recognised on this Mac, drawn by a native overlay and
//! written beside each recording.
//!
//! `recognizer` listens, `live` holds what is on screen, `cues` writes the files
//! and `../caption_runtime.rs` joins them on the one Production owner.
//! Recognition only exists on the device: there is no server to fall back to.
pub mod cues;
pub mod live;
pub mod recognizer;

use super::overlays::caption::CaptionStyle;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Identifier and name in the interface.
pub const LANGUAGES: [(&str, &str); 5] = [
    ("es-MX", "Español (México)"),
    ("es-ES", "Español (España)"),
    ("es-US", "Español (EE. UU.)"),
    ("en-US", "Inglés (EE. UU.)"),
    ("en-GB", "Inglés (Reino Unido)"),
];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum CaptionCommand {
    Captions,
    ConfigureCaptions {
        /// `None` follows the mixer's first microphone.
        input_id: Option<String>,
        language: String,
    },
    SetCaptions {
        enabled: bool,
    },
    AddCaptionOverlay {
        scene_id: String,
        style: CaptionStyle,
    },
    SetCaptionStyle {
        source_id: String,
        style: CaptionStyle,
    },
    InstallCaptionLanguage {
        language: String,
    },
}
pub fn is_query(op: &str) -> bool {
    op == "captions"
}

/// Whether captions are on is never saved: listening starts by hand every time.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub version: u32,
    pub input_id: Option<String>,
    pub language: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            input_id: None,
            language: LANGUAGES[0].0.into(),
        }
    }
}
impl Settings {
    fn path(directory: &Path) -> PathBuf {
        directory.join("captions.json")
    }
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.version == 1, "CAPTIONS_SETTINGS_INVALID");
        check_language(&self.language)?;
        anyhow::ensure!(
            self.input_id
                .as_ref()
                .is_none_or(|id| !id.is_empty() && id.len() <= 70),
            "CAPTIONS_INPUT_MISSING"
        );
        Ok(())
    }
    /// The settings and whether an unreadable file was left aside.
    pub fn load(directory: &Path) -> (Self, bool) {
        let bytes = match std::fs::read(Self::path(directory)) {
            Ok(bytes) => bytes,
            Err(error) => {
                let missing = error.kind() == std::io::ErrorKind::NotFound;
                return (Self::default(), !missing);
            }
        };
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(settings) if settings.validate().is_ok() => (settings, false),
            _ => (Self::default(), true),
        }
    }
    pub fn save(&self, directory: &Path) -> anyhow::Result<()> {
        self.validate()?;
        super::studio_extras::write_private(
            &Self::path(directory),
            &serde_json::to_vec_pretty(self)?,
        )
        .map_err(|_| anyhow::anyhow!("CAPTIONS_STORAGE"))
    }
}
pub fn check_language(id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        LANGUAGES.iter().any(|language| language.0 == id),
        "CAPTIONS_LANGUAGE_UNSUPPORTED"
    );
    Ok(())
}

pub fn explain(code: &str) -> &'static str {
    match code {
        "CAPTIONS_INPUT_REQUIRED" => {
            "Añade un micrófono al mezclador o elige otra entrada para los subtítulos."
        }
        "CAPTIONS_INPUT_MISSING" => {
            "La entrada elegida ya no está en el mezclador. Elige otra; Motive no escucha una distinta por su cuenta."
        }
        "CAPTIONS_MODEL_MISSING" => {
            "macOS no tiene el modelo de este idioma. Descárgalo o elige otro idioma; el audio no se envía a ningún servidor."
        }
        "CAPTIONS_LANGUAGE_UNSUPPORTED" => {
            "macOS no reconoce este idioma en el equipo, y Motive no usa servidores. Elige otro."
        }
        "CAPTIONS_NEED_MACOS_26" => {
            "El reconocimiento en el equipo necesita macOS 26 o posterior. Los subtítulos quedan apagados."
        }
        "CAPTIONS_AUDIO_FORMAT" => "El reconocimiento de macOS no aceptó el audio.",
        "CAPTIONS_RECOGNITION_FAILED" => {
            "El reconocimiento de macOS se detuvo. Vuelve a encender los subtítulos."
        }
        "CAPTIONS_OVERLOADED" => {
            "El reconocimiento se retrasó más de un minuto y se apagó. Libera CPU y vuelve a encenderlo."
        }
        "CAPTIONS_UNAVAILABLE" => "No se pudo iniciar el reconocimiento.",
        "CAPTIONS_INSTALL_FAILED" => {
            "macOS no pudo descargar el modelo. Comprueba la conexión y el espacio libre."
        }
        "CAPTIONS_INSTALL_BUSY" => "Ya se está descargando un modelo.",
        "CAPTIONS_STOPPING" => "Se está terminando la última frase. Espera un momento.",
        "CAPTIONS_FILE_FAILED" => "No se pudieron escribir los subtítulos junto a la grabación.",
        "CAPTIONS_STORAGE" => "No se pudieron guardar los ajustes de subtítulos.",
        "CAPTIONS_SETTINGS_INVALID" => {
            "No se pudieron leer los ajustes guardados. Se usan los de fábrica; el archivo no se cambia hasta que guardes otros."
        }
        "CAPTION_SOURCE_INVALID" => "Esa fuente no es de subtítulos.",
        "SHUTDOWN_PENDING" => "El estudio se está cerrando.",
        "OUTPUT_BUSY" => "Detén la grabación o la emisión para añadir fuentes.",
        _ => "No se pudo completar. Revisa el estado y vuelve a intentarlo.",
    }
}

pub fn tools() -> Vec<Value> {
    use crate::control::tool;
    let id = json!({"type":"string","minLength":1,"maxLength":70});
    let style = json!({"enum":["box","band","outline"]});
    let language = json!({"enum":LANGUAGES.map(|l| l.0)});
    vec![
        tool(
            "captions",
            "Subtítulos en vivo: si están encendidos y escuchando, entrada, idioma, modelos disponibles en este Mac, fuentes, retraso y archivos .srt/.vtt. Nunca devuelve lo que se dijo.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "configure_captions",
            "Elige la entrada del mezclador y el idioma. input_id null usa el primer micrófono. El reconocimiento ocurre solo en este Mac.",
            json!({"input_id":{"type":["string","null"],"maxLength":70},"language":language}),
            &["input_id", "language"],
            false,
        ),
        tool(
            "set_captions",
            "Enciende o apaga los subtítulos. Encendidos, transcriben la entrada elegida en este Mac y cada grabación recibe .srt y .vtt. Siempre arrancan apagados.",
            json!({"enabled":{"type":"boolean"}}),
            &["enabled"],
            false,
        ),
        tool(
            "add_caption_overlay",
            "Crea una fuente de subtítulos en una escena, con composición propia para 16:9 y 9:16. Requiere las salidas detenidas.",
            json!({"scene_id":id,"style":style}),
            &["scene_id", "style"],
            false,
        ),
        tool(
            "set_caption_style",
            "Cambia el estilo y los colores de una fuente de subtítulos, también en vivo. Conserva tamaño, líneas y tiempo; para el resto usa update_overlay.",
            json!({"source_id":id,"style":style}),
            &["source_id", "style"],
            false,
        ),
        tool(
            "install_caption_language",
            "Pide a macOS que descargue de Apple el modelo de un idioma para reconocerlo en el equipo. Usa la red y espacio en disco; hazlo solo si la persona lo pidió.",
            json!({"language":language}),
            &["language"],
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Command, parse_command};

    #[test]
    fn commands_are_typed_and_every_tool_is_a_command() {
        for value in [
            json!({"op":"captions"}),
            json!({"op":"configure_captions","input_id":null,"language":"es-MX"}),
            json!({"op":"set_captions","enabled":true}),
            json!({"op":"add_caption_overlay","scene_id":"scene-1","style":"box"}),
            json!({"op":"set_caption_style","source_id":"source-1","style":"outline"}),
            json!({"op":"install_caption_language","language":"en-GB"}),
        ] {
            let name = value["op"].clone();
            assert!(matches!(parse_command(value), Ok(Command::Caption(_))));
            assert!(tools().iter().any(|tool| tool["name"] == name), "{name}");
        }
        assert_eq!(tools().len(), 6);
        for value in [
            json!({"op":"set_captions","enabled":"yes"}),
            json!({"op":"set_captions","enabled":true,"text":"x"}),
            json!({"op":"add_caption_overlay","scene_id":"scene-1","style":"neon"}),
        ] {
            assert!(parse_command(value).is_err());
        }
    }
    #[test]
    fn settings_round_trip_and_a_bad_file_is_not_trusted() {
        let directory =
            std::env::temp_dir().join(format!("motive-captions-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        assert_eq!(Settings::load(&directory), (Settings::default(), false));
        let settings = Settings {
            input_id: Some("audio-1".into()),
            language: "en-US".into(),
            ..Settings::default()
        };
        settings.save(&directory).unwrap();
        assert_eq!(Settings::load(&directory), (settings.clone(), false));
        let unknown = Settings {
            language: "tlh".into(),
            ..settings
        };
        assert!(unknown.save(&directory).is_err());
        std::fs::write(Settings::path(&directory), b"{\"version\":9}").unwrap();
        assert_eq!(Settings::load(&directory), (Settings::default(), true));
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn every_failure_says_what_to_do() {
        let fallback = explain("?");
        for code in [
            "CAPTIONS_MODEL_MISSING",
            "CAPTIONS_LANGUAGE_UNSUPPORTED",
            "CAPTIONS_AUDIO_FORMAT",
            "CAPTIONS_RECOGNITION_FAILED",
            "CAPTIONS_NEED_MACOS_26",
            "CAPTIONS_INSTALL_FAILED",
        ] {
            assert_ne!(explain(code), fallback, "{code}");
        }
    }
}
