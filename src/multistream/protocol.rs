//! Commands and tools of the multistream. Nothing here can approve an outside
//! destination: that start exists only as a local call from the app.
use super::MAX_DESTINATIONS;
use crate::{control::tool, core::output::Transport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DestinationRef {
    /// An ID the owner already approved in the app.
    Approved { id: String },
    /// A test receiver on this Mac; the host is never a parameter.
    Local { transport: Transport, port: u16 },
}
impl DestinationRef {
    /// Approved IDs cannot contain ':', so both kinds share one key space.
    pub fn key(&self) -> String {
        match self {
            Self::Approved { id } => id.clone(),
            Self::Local { transport, port } => format!("local:{}:{port}", transport.name()),
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub destination: DestinationRef,
    /// Null follows the current streaming profile.
    pub profile_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum MultistreamCommand {
    Multistream,
    PreflightMultistream,
    SelectMultistream { destinations: Vec<Selection> },
    ConfigureMultistreamUpload { upload_kbps: Option<u32> },
    StartMultistream,
    StopMultistreamDestination { destination: String },
    StopMultistream,
    RecoverMultistreamDestination { destination: String },
}
impl MultistreamCommand {
    pub fn query(&self) -> bool {
        matches!(self, Self::Multistream | Self::PreflightMultistream)
    }
    /// Stopping stays possible while the app is closing.
    pub fn stops(&self) -> bool {
        matches!(
            self,
            Self::StopMultistream | Self::StopMultistreamDestination { .. }
        )
    }
}
/// Queries the control client may repeat after a lost reply.
pub fn is_query(op: &str) -> bool {
    matches!(op, "multistream" | "preflight_multistream")
}

pub fn tools() -> Vec<Value> {
    let key = json!({"destination":{"type":"string","minLength":1,"maxLength":48}});
    vec![
        tool(
            "multistream",
            "Estado de la transmisión simultánea: destinos elegidos, fase, fallo, estadísticas y salud de cada uno, encoders compartidos y subida necesaria. También en status.outputs.multistream. Nunca devuelve claves.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "preflight_multistream",
            "Comprueba cada destino elegido y suma la subida necesaria. No conecta ni inicia nada. confirmation_required indica que el inicio debe confirmarlo el propietario en la app.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "select_multistream",
            "Elige de 0 a 4 destinos para transmitir a la vez: aprobados por ID o receptores en este Mac. profile_id null usa el perfil de streaming; ajustes iguales comparten encoder. Un destino que está transmitiendo no se puede quitar ni cambiar. No inicia nada.",
            json!({"destinations":{"type":"array","maxItems":MAX_DESTINATIONS,"items":{"type":"object","additionalProperties":false,
                "properties":{
                    "destination":{"oneOf":[
                        {"type":"object","additionalProperties":false,"properties":{"kind":{"const":"approved"},"id":{"type":"string","minLength":1,"maxLength":48}},"required":["kind","id"]},
                        {"type":"object","additionalProperties":false,"properties":{"kind":{"const":"local"},"transport":{"enum":["rtmp","srt","whip"]},"port":{"type":"integer","minimum":1024,"maximum":65535}},"required":["kind","transport","port"]}]},
                    "profile_id":{"type":["string","null"],"maxLength":48}},
                "required":["destination","profile_id"]}}}),
            &["destinations"],
            false,
        ),
        tool(
            "configure_multistream_upload",
            "Guarda la velocidad de subida declarada por el propietario, en kb/s, para avisar si no alcanza; null la olvida. Motive no mide la conexión.",
            json!({"upload_kbps":{"type":["integer","null"],"minimum":super::UPLOAD_KBPS.start(),"maximum":super::UPLOAD_KBPS.end()}}),
            &["upload_kbps"],
            false,
        ),
        tool(
            "start_multistream",
            "Inicia los destinos elegidos que no estén transmitiendo, solo si todos ellos son receptores de este Mac. Con cualquier destino externo devuelve LOCAL_STREAM_APPROVAL_REQUIRED: lo confirma el propietario en la app.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "stop_multistream_destination",
            "Detiene un destino por su key; los demás y la grabación siguen. Si aún conecta, se detiene al terminar la conexión.",
            key.clone(),
            &["destination"],
            false,
        ),
        tool(
            "stop_multistream",
            "Detiene todos los destinos simultáneos. La grabación y el búfer de repetición siguen.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "recover_multistream_destination",
            "Reconoce el fallo de un destino ya detenido. No lo vuelve a iniciar.",
            key,
            &["destination"],
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Command, parse_command};
    #[test]
    fn commands_are_closed_and_share_the_strict_parser() {
        let local = json!({"kind":"local","transport":"srt","port":19360});
        for value in [
            json!({"op":"multistream"}),
            json!({"op":"preflight_multistream"}),
            json!({"op":"select_multistream","destinations":[]}),
            json!({"op":"select_multistream","destinations":[
                {"destination":local,"profile_id":null},
                {"destination":{"kind":"approved","id":"twitch"},"profile_id":"low"}]}),
            json!({"op":"configure_multistream_upload","upload_kbps":20000}),
            json!({"op":"configure_multistream_upload","upload_kbps":null}),
            json!({"op":"start_multistream"}),
            json!({"op":"stop_multistream_destination","destination":"twitch"}),
            json!({"op":"stop_multistream"}),
            json!({"op":"recover_multistream_destination","destination":"twitch"}),
        ] {
            assert!(
                matches!(
                    parse_command(value.clone()).unwrap(),
                    Command::Multistream(_)
                ),
                "{value}"
            );
        }
        for value in [
            // No host, URL, key or remote approval has a place in the protocol.
            json!({"op":"select_multistream","destinations":[{"destination":{"kind":"local","transport":"rtmp","port":19360,"host":"example.com"},"profile_id":null}]}),
            json!({"op":"select_multistream","destinations":[{"destination":{"kind":"approved","id":"a","key":"secret"},"profile_id":null}]}),
            json!({"op":"select_multistream","destinations":[{"destination":{"kind":"url","url":"rtmp://a"},"profile_id":null}]}),
            json!({"op":"select_multistream","destinations":[{"destination":local}]}),
            json!({"op":"start_multistream","confirmed":true}),
            json!({"op":"start_multistream","destinations":["a"]}),
            json!({"op":"configure_multistream_upload"}),
            json!({"op":"stop_multistream_destination"}),
        ] {
            assert!(parse_command(value.clone()).is_err(), "{value}");
        }
    }
    #[test]
    fn every_command_has_one_tool_and_queries_agree() {
        let tools = tools();
        assert_eq!(tools.len(), 8);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert_eq!(
                tool["annotations"]["readOnlyHint"],
                is_query(name),
                "{name}"
            );
        }
        let stop = |name| tools.iter().find(|t| t["name"] == name).unwrap();
        for name in ["stop_multistream", "stop_multistream_destination"] {
            assert_eq!(stop(name)["annotations"]["destructiveHint"], true);
        }
    }
}
