use crate::core::{Command, data_dir, error, parse_command};
use crate::instance::Claim;
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::fd::AsRawFd,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::Duration,
};

/// A second launch asked this one to come forward. Not a production command: it
/// changes nothing in the core and agents have no tool for it.
static SHOW_WINDOW: AtomicBool = AtomicBool::new(false);
pub fn take_show_window() -> bool {
    SHOW_WINDOW.swap(false, Ordering::Relaxed)
}

const MAX_MESSAGE: u64 = 65536;
// Requests stay narrow; status can contain a v4 project plus overlay/runtime
// metadata. A lost oversized mutation reply must not become a false failure.
const MAX_RESPONSE: u64 = 1024 * 1024;
pub struct Request {
    pub command: Command,
    pub reply: SyncSender<Value>,
    pub origin: &'static str,
}
pub struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    path: PathBuf,
    /// Released after the socket is gone; see `Drop`.
    _claim: Claim,
}
pub fn socket_path() -> PathBuf {
    data_dir().join("run/motive.sock")
}

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    read_frame(reader, MAX_MESSAGE)
}

pub(crate) fn read_response(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    read_frame(reader, MAX_RESPONSE)
}

fn read_frame(reader: &mut impl BufRead, limit: u64) -> io::Result<Option<Value>> {
    let mut line = String::new();
    let count = reader.take(limit + 1).read_line(&mut line)?;
    if count == 0 {
        return Ok(None);
    }
    if count as u64 > limit || !line.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Mensaje demasiado grande o incompleto",
        ));
    }
    serde_json::from_str(&line)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

impl Server {
    /// The claim proves that this process owns the directory and that any socket
    /// left by a dead one has been removed. Nothing is unlinked here.
    pub fn start(claim: Claim) -> anyhow::Result<(Self, async_channel::Receiver<Request>)> {
        let path = socket_path();
        let listener = UnixListener::bind(&path)
            .map_err(|e| anyhow::anyhow!("CONTROL_UNAVAILABLE: {} ({e})", path.display()))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let (tx, rx) = async_channel::bounded::<Request>(32);
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = stop.clone();
        let thread = thread::spawn(move || {
            while !shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // Darwin accepts inherit the listener's nonblocking flag.
                        // A valid frame may arrive after accept or in fragments;
                        // use bounded blocking IO on this control worker only.
                        if stream
                            .set_nonblocking(false)
                            .and_then(|_| stream.set_read_timeout(Some(Duration::from_secs(5))))
                            .and_then(|_| stream.set_write_timeout(Some(Duration::from_secs(5))))
                            .is_err()
                        {
                            continue;
                        }
                        let result = match read_message(&mut BufReader::new(&stream)) {
                            Ok(Some(value)) if value == json!({"show_window":true}) => {
                                SHOW_WINDOW.store(true, Ordering::Relaxed);
                                json!({"ok":true})
                            }
                            Ok(Some(value)) => {
                                let origin = if value["origin"] == "mcp" {
                                    "MCP"
                                } else {
                                    "CLI"
                                };
                                match parse_command(value["command"].clone()) {
                                    Ok(command) => {
                                        let (reply, answer) = mpsc::sync_channel(1);
                                        if tx
                                            .try_send(Request {
                                                command,
                                                reply,
                                                origin,
                                            })
                                            .is_err()
                                        {
                                            error("BUSY", "Cola de control ocupada")
                                        } else {
                                            answer.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_|error("TIMEOUT","Estado de operación desconocido; consulta status antes de reintentar"))
                                        }
                                    }
                                    Err(_) => error(
                                        "INVALID_ARGUMENT",
                                        "Invalid command fields or values",
                                    ),
                                }
                            }
                            Ok(None) => continue,
                            Err(e) => error("INVALID_REQUEST", e),
                        };
                        let _ = writeln!(stream, "{result}");
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        // Wake on a real connection instead of quantizing RPCs
                        // to a sleep. Timeout bounds Drop's existing join only.
                        let mut event = libc::pollfd {
                            fd: listener.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        let result = unsafe { libc::poll(&mut event, 1, 100) };
                        if result < 0
                            && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
                        {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        Ok((
            Self {
                stop,
                thread: Some(thread),
                path,
                _claim: claim,
            },
            rx,
        ))
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

pub fn send(command: Value, origin: &str) -> Value {
    // Assemble one complete frame before connecting. Never retry a mutation:
    // the core may already have applied it when a response is lost.
    let query = crate::core::overlays::protocol::is_query(command["op"].as_str().unwrap_or(""))
        || crate::core::studio_extras::is_query(command["op"].as_str().unwrap_or(""))
        || crate::core::connectors::is_query(command["op"].as_str().unwrap_or(""))
        || crate::core::multistream::protocol::is_query(command["op"].as_str().unwrap_or(""))
        || crate::core::filters::protocol::is_query(command["op"].as_str().unwrap_or(""))
        || crate::core::social::is_query(command["op"].as_str().unwrap_or(""))
        || crate::core::captions::is_query(command["op"].as_str().unwrap_or(""))
        || crate::core::clip_runtime::is_query(command["op"].as_str().unwrap_or(""))
        || matches!(
            command["op"].as_str(),
            Some(
                "status"
                    | "audio_mixer"
                    | "audio_monitoring_devices"
                    | "scenes"
                    | "devices"
                    | "encoders"
                    | "output_capabilities"
                    | "outputs"
                    | "recordings"
                    | "output_diagnostics"
                    | "output_profiles"
                    | "preflight_output"
                    | "credential_status"
            )
        );
    let mut payload = json!({"command":command,"origin":origin}).to_string();
    payload.push('\n');
    let attempt = || -> anyhow::Result<Value> {
        let mut stream = UnixStream::connect(socket_path())?;
        stream.set_read_timeout(Some(Duration::from_secs(7)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        stream.write_all(payload.as_bytes())?;
        read_response(&mut BufReader::new(stream))?
            .ok_or_else(|| anyhow::anyhow!("Conexión cerrada"))
    };
    let action = match attempt() {
        Err(_) if query => attempt(),
        other => other,
    };
    action.unwrap_or_else(|e| error("STUDIO_UNAVAILABLE", format!("Abre Motive. {e}")))
}

pub(crate) fn tool(
    name: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    readonly: bool,
) -> Value {
    let destructive = matches!(
        name,
        "disconnect_audio_input"
            | "reconnect_audio_input"
            | "save_audio_mixer"
            | "load_audio_mixer"
            | "remove_audio_input"
            | "remove_audio_filter"
            | "remove_scene"
            | "remove_source"
            | "remove_layer"
            | "save_project"
            | "load_project"
            | "snapshot"
            | "shutdown"
            | "set_test_window"
            | "upsert_output_profile"
            | "remove_output_profile"
            | "save_output_profiles"
            | "load_output_profiles"
            | "stop_output"
            | "cancel_output"
            | "stop_output_target"
            | "cancel_output_target"
            | "cancel_remux"
            | "cancel_clip"
            | "cancel_all_outputs"
            | "stop_multistream"
            | "stop_multistream_destination"
            | "request_shutdown"
            | "cancel_transition"
            | "remove_asset"
            | "update_overlay"
            | "overlay_event"
            | "cancel_overlay_animation"
            | "disconnect_account"
    );
    let development = matches!(
        name,
        "snapshot" | "shutdown" | "request_shutdown" | "set_test_window"
    );
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
        "annotations":{"readOnlyHint":readonly,"destructiveHint":destructive,"idempotentHint":readonly,"openWorldHint":false},
        "_meta":{"motive/category":if development {"development"} else {"production"}}})
}
pub fn tools() -> Vec<Value> {
    let mut result = vec![
        tool(
            "disconnect_audio_input",
            "Desconecta solo esta captura, conserva ID/ganancia/mute y la mezcla continua de las demás entradas. No simula hot-unplug.",
            json!({"input_id":{"type":"string"}}),
            &["input_id"],
            false,
        ),
        tool(
            "reconnect_audio_input",
            "Libera/reabre exclusivamente esta entrada. Recuperación explícita, también en vivo; no inicia/reinicia salida.",
            json!({"input_id":{"type":"string"}}),
            &["input_id"],
            false,
        ),
        tool(
            "save_audio_mixer",
            "Guarda audio-mixer.json (v1/v2 sin cambios; v3 cuando hay filtros, ruteo, monitor o pulso) separado de escenas v3 y perfiles. No persiste desconexiones runtime ni medidores.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "load_audio_mixer",
            "Restaura explícitamente el mezclador v1/v2/v3 mientras idle; reutiliza capturas presentes y conserva entradas ausentes en estado failed.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "audio_mixer",
            "Mezclador global compartido: canales, ganancia/mute, peak/RMS post-filtros/post-fader/pre-mute y suma final pre-clamp. Incluye cadena de filtros por canal con reducción de ganancia, sincronía, balance, mono, pistas y monitorización; meter_points dice dónde mide cada medidor.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "add_audio_input",
            "Añade micrófono por UID, tono, pulso de prueba o captura SCK explícita de aplicación/display principal del inventario. Reutiliza identidad; rechaza escritorio más aplicación. Requiere salidas detenidas y permisos existentes; no concede permisos.",
            json!({"name":{"type":"string","minLength":1,"maxLength":80},"source":{"oneOf":[
                {"type":"object","properties":{"kind":{"const":"tone"}},"required":["kind"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"pulse"}},"required":["kind"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"microphone"},"device_id":{"type":"string","minLength":1,"maxLength":511}},"required":["kind","device_id"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"system_application"},"bundle_id":{"type":"string","minLength":1,"maxLength":255}},"required":["kind","bundle_id"],"additionalProperties":false},
                {"type":"object","properties":{"kind":{"const":"system_desktop"},"display_uuid":{"type":"string","pattern":"^[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}$"}},"required":["kind","display_uuid"],"additionalProperties":false}
            ]}}),
            &["name", "source"],
            false,
        ),
        tool(
            "remove_audio_input",
            "Libera un canal del mezclador; requiere salida detenida.",
            json!({"input_id":{"type":"string"}}),
            &["input_id"],
            false,
        ),
        tool(
            "set_audio_gain",
            "Ganancia del canal en libobs, -60..24 dB, también en vivo. No reinicia fuentes ni encoders.",
            json!({"input_id":{"type":"string"},"gain_db":{"type":"number","minimum":-60,"maximum":24}}),
            &["input_id", "gain_db"],
            false,
        ),
        tool(
            "set_audio_mute",
            "Mute/unmute en libobs sin parar la captura ni las demás entradas.",
            json!({"input_id":{"type":"string"},"muted":{"type":"boolean"}}),
            &["input_id", "muted"],
            false,
        ),
        tool(
            "scenes",
            "Escenas, revisión, configuración y transición nativa: preparar/running/completed/cancelled/failed. El progreso sigue el reloj de OBS.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "configure_transition",
            "Configura la transición de escenas: cut, fade, slide, swipe, fade_to_color, luma_wipe o stinger, cada una con sus ajustes. Stinger usa un video ya importado y dura lo que dura el video. Preferencia de sesión, fuera del proyecto. Rechaza cambios durante una transición.",
            json!({"transition":crate::transitions::schema()}),
            &["transition"],
            false,
        ),
        tool(
            "cancel_transition",
            "Cancela la operación indicada. Preparación conserva programa; una transición en marcha corta a la escena anterior. No altera la salida. Repetir el mismo token finalizado es inocuo; token antiguo se rechaza.",
            json!({"operation_id":{"type":"integer","minimum":0}}),
            &["operation_id"],
            false,
        ),
        tool(
            "encoders",
            "Encoders H.264, HEVC y AV1 registrados, capacidad hardware y selección efectiva de grabación.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "set_encoder",
            "Cambia encoder del perfil de grabación seleccionado mientras idle; afecta streaming si comparte ese perfil. auto permite fallback antes de empezar. Persistir perfiles es explícito; proyecto v3 y UDP no cambian.",
            json!({"encoder":{"type":"string","enum":["auto","videotoolbox","x264"]}}),
            &["encoder"],
            false,
        ),
        tool(
            "status",
            "Estado de la producción abierta, revisión y métricas reales.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "devices",
            "Ventanas, pantallas (UUID), aplicaciones por pantalla, cámaras, audio y permisos.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "set_overlay",
            "Activa o desactiva el overlay del video.",
            json!({"visible":{"type":"boolean"}}),
            &["visible"],
            false,
        ),
        tool(
            "system_audio_sources",
            "Consulta destinos de audio de sistema/aplicación e identidad estable con permisos actuales. No inicia captura ni concede permisos.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "video_capabilities",
            "Canvas de producción, espacio lógico estable y límites de captura. Presets nuevos son candidatos hasta verificación de medios decodificados.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "configure_video",
            "Configura el único reloj/canvas OBS en reposo. Conserva coordenadas de diseño, audio y perfiles; persiste en proyecto v5 mediante save_project. Cambiar FPS retira primero la fuente OBS anterior; el cierre SCStream es asíncrono. Cámara conserva preset720p y cadencia propia.",
            json!({"video":{"type":"object","additionalProperties":false,
                "properties":{"version":{"type":"integer","const":1},
                    "resolution":{"type":"string","enum":["legacy540","hd720","full_hd1080"]},
                    "fps":{"type":"integer","enum":[30,60]},
                    "coordinate_space":{"type":"string","const":"design960"}},
                "required":["version","resolution","fps","coordinate_space"]}}),
            &["video"],
            false,
        ),
        tool(
            "set_variant",
            "Cambia composición cuando no hay salida activa.",
            json!({"variant":{"type":"string","enum":["horizontal","vertical"]}}),
            &["variant"],
            false,
        ),
        tool(
            "select_source",
            "Selecciona un ID de ventana de devices; null restaura patrón libobs.",
            json!({"window_id":{"type":["integer","null"],"minimum":0,"maximum":4294967295u64}}),
            &["window_id"],
            false,
        ),
        tool(
            "select_audio",
            "none, tone o un ID de devices. Micrófono requiere permiso del usuario.",
            json!({"id":{"type":"string","minLength":1,"maxLength":512}}),
            &["id"],
            false,
        ),
        tool(
            "select_camera",
            "Selecciona una cámara por UID de devices, con permiso de macOS.",
            json!({"id":{"type":"string","minLength":1,"maxLength":511}}),
            &["id"],
            false,
        ),
        tool(
            "reconnect_sources",
            "Reconecta las fuentes seleccionadas sin iniciar una salida.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "start_recording",
            "Graba localmente a un archivo nuevo; falla si ya hay una salida activa.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "stop_output",
            "Solicita finalizar salida; consulta status hasta idle.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "save_project",
            "Guarda ajustes en el proyecto local fijo.",
            json!({}),
            &[],
            false,
        ),
        tool(
            "load_project",
            "Restaura ajustes validados del proyecto local.",
            json!({}),
            &[],
            false,
        ),
    ];
    let target = json!({"type":"string","enum":["recording","streaming"]});
    result.push(tool("outputs", "Registro compartido recording/streaming: fases, workers, perfiles efectivos, recuperación y métricas por intento.", json!({}), &[], true));
    result.push(tool("configure_capture_fallback", "Con salidas detenidas, elige una escena existente con patrón a pantalla completa y overlays locales. Ante fallo SCK confirmado, un único Cut conserva audio y outputs; no reinicia fuentes. null desactiva. Se guarda en proyecto v6.", json!({"scene_id":{"type":["string","null"]}}), &["scene_id"], false));
    result.push(tool("recordings", "Consulta metadatos acotados de la carpeta fija de grabaciones. closed_unverified no certifica contenido ni integridad; no devuelve medios.", json!({}), &[], true));
    result.push(tool("refresh_recordings", "Actualiza la biblioteca mediante un worker; consulta recordings hasta phase ready/error. No valida ni abre medios.", json!({}), &[], false));
    result.push(tool("output_diagnostics", "Observaciones acotadas de paquetes y finalización del destino. Despacho no confirma escritura ni recepción; no transporta audio/video.", json!({"target":target.clone()}), &["target"], true));
    result.push(tool("remux_recording", "Copia sin recodificar un MKV cerrado de la biblioteca a un MP4 junto a él. Conserva el MKV y nunca reemplaza un MP4. Consulta recordings.remux hasta completed/error/cancelled.", json!({"recording_id":{"type":"string","pattern":"^motive-[0-9]{1,24}\\.mkv$"}}), &["recording_id"], false));
    result.push(tool(
        "cancel_remux",
        "Cancela la conversión en curso y descarta solo su MP4 parcial; el MKV no cambia.",
        json!({}),
        &[],
        false,
    ));
    for (name, description) in [
        (
            "pause_output_target",
            "Pausa solo la grabación activa, sin cerrar el archivo ni afectar la transmisión. outputs.recording.paused lo refleja; repetir es inocuo. Streaming devuelve OUTPUT_PAUSE_UNSUPPORTED.",
        ),
        (
            "resume_output_target",
            "Continúa la grabación pausada en el mismo archivo, sin hueco. active_duration_ms excluye las pausas.",
        ),
        (
            "start_output",
            "Inicia solo este destino con su perfil. Permite grabar y transmitir por loopback a la vez; no cambia fuentes, canvas ni la otra salida.",
        ),
        (
            "stop_output_target",
            "Solicita finalizar solo este destino. Connecting devuelve OUTPUT_CONNECTING; observar native_busy hasta false.",
        ),
        (
            "cancel_output_target",
            "Solicita finalizar solo este destino; durante connecting la cancelación queda diferida hasta el punto seguro de H8.",
        ),
        (
            "recover_output_target",
            "Reconoce solo el fallo de este destino quiescente; permite que la otra salida continúe. No reinicia ni borra medios.",
        ),
    ] {
        result.push(tool(
            name,
            description,
            json!({"target":target}),
            &["target"],
            false,
        ));
    }
    result.push(tool("cancel_all_outputs", "Finaliza todos los destinos con sus barreras independientes; difiere handshakes pendientes. No cierra Motive.", json!({}), &[], false));
    let profile_id =
        json!({"type":"string","minLength":1,"maxLength":48,"pattern":"^[a-z0-9_-]+$"});
    let profile = json!({"type":"object","additionalProperties":false,"properties":{
        "id":profile_id,"encoder":{"type":"string","enum":["auto","videotoolbox","x264"]},
        "bitrate_kbps":{"type":"integer","minimum":250,"maximum":20000},"rate_control":{"const":"cbr"},
        "keyframe_seconds":{"type":"integer","minimum":1,"maximum":10},"frame_reordering":{"type":"boolean"},
        "video_codec":{"type":"string","enum":crate::core::formats::VideoCodec::ALL},
        "container":{"type":"string","enum":crate::core::formats::Container::ALL}},
        "required":["id","encoder","bitrate_kbps","rate_control","keyframe_seconds","frame_reordering"]});
    for (op, description, properties, required, readonly) in [
        (
            "output_capabilities",
            "Capacidades y límites reales; formats lista contenedores, codecs y protocolos con sus combinaciones válidas. Resolución/FPS fijos por canvas.",
            json!({}),
            vec![],
            true,
        ),
        (
            "output_profiles",
            "Perfiles versionados y selección runtime separada del proyecto v3.",
            json!({}),
            vec![],
            true,
        ),
        (
            "upsert_output_profile",
            "Crea/reemplaza un perfil mientras idle; aplica a ambas salidas si comparten ID. video_codec y container van juntos; sin ambos se usa H.264 en MKV. HEVC exige VideoToolbox y AV1 encoder auto. container solo afecta a grabaciones. Guardado explícito.",
            json!({"profile":profile}),
            vec!["profile"],
            false,
        ),
        (
            "remove_output_profile",
            "Elimina un perfil no seleccionado mientras idle.",
            json!({"id":profile_id}),
            vec!["id"],
            false,
        ),
        (
            "select_output_profile",
            "Selecciona un perfil para grabación o streaming mientras idle.",
            json!({"target":target,"profile_id":profile_id}),
            vec!["target", "profile_id"],
            false,
        ),
        (
            "save_output_profiles",
            "Guarda definiciones en output-profiles.json v2; no incluye escenas, selección ni endpoints.",
            json!({}),
            vec![],
            false,
        ),
        (
            "load_output_profiles",
            "Reemplaza perfiles desde archivo local validado (v2, o v1 migrado a H.264/MKV) mientras idle; una selección ausente pasa al primer perfil cargado.",
            json!({}),
            vec![],
            false,
        ),
        (
            "configure_stream",
            "Configura solo protocolo y puerto de 127.0.0.1. Sin claves, URLs ni hosts arbitrarios; RTMPS exige confianza TLS del sistema. SRT llama a un listener; WHIP usa http /live y audio Opus.",
            json!({"endpoint":{"type":"object","properties":{"transport":{"type":"string","enum":crate::core::formats::Transport::ALL},"port":{"type":"integer","minimum":1024,"maximum":65535}},"required":["transport","port"],"additionalProperties":false}}),
            vec!["endpoint"],
            false,
        ),
        (
            "preflight_output",
            "Valida este destino y fuentes/perfil/módulos compartidos; permite la otra salida activa. No conecta a red ni inicializa encoders; no garantiza receptor ni una segunda sesión hardware.",
            json!({"target":target}),
            vec!["target"],
            true,
        ),
        (
            "start_stream",
            "Compatibilidad: inicia la transmisión local solo cuando no hay otra salida ocupada. Para concurrencia usa start_output con target streaming. Sin reintentos automáticos.",
            json!({}),
            vec![],
            false,
        ),
        (
            "recover_output",
            "Compatibilidad: reconoce un único fallo con todas las salidas detenidas. Rechaza ambigüedad; usa recover_output_target para recuperar mientras el otro destino continúa.",
            json!({}),
            vec![],
            false,
        ),
    ] {
        result.push(tool(op, description, properties, &required, readonly));
    }
    result.push(tool("cancel_output", "Solicita parada; durante handshake devuelve cancel_pending sin interrumpir red ni liberar recursos. Consultar status hasta idle/error.", json!({}), &[], false));
    let credential_ref = json!({"type":"string","pattern":"^kc_[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"});
    result.push(tool("credential_status", "Comprueba acceso no interactivo a una referencia de Keychain. Nunca devuelve valor, longitud ni atributos del secreto.", json!({"credential_ref":credential_ref}), &["credential_ref"], true));
    result.push(tool("select_stream_credential", "Selecciona referencia de Keychain vinculada al puerto RTMPS local; null la deselecciona. Registro/reemplazo/borrado solo mediante asistente local, nunca MCP. Cambiar endpoint deselecciona la referencia.", json!({"credential_ref":{"anyOf":[credential_ref,{"type":"null"}]}}), &["credential_ref"], false));
    result.push(tool("request_shutdown", "Desarrollo: solicita parada diferida y cierra únicamente después de terminar todos los workers. Puede esperar el timeout del receptor.", json!({}), &[], false));
    let id = json!({"type":"string","minLength":1,"maxLength":48});
    let name = json!({"type":"string","minLength":1,"maxLength":80});
    let variant = json!({"type":"string","enum":["horizontal","vertical"]});
    let source = json!({"oneOf":[
        {"type":"object","properties":{"kind":{"const":"pattern"}},"required":["kind"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"overlay"},"color":{"type":"integer","minimum":0,"maximum":16777215}},"required":["kind","color"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"window"},"window_id":{"type":"integer","minimum":1,"maximum":4294967295u64}},"required":["kind","window_id"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"display"},"display_uuid":{"type":"string","pattern":"^[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}$"}},"required":["kind","display_uuid"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"application"},"bundle_id":{"type":"string","minLength":1,"maxLength":255},"display_uuid":{"type":"string","pattern":"^[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}$"}},"required":["kind","bundle_id","display_uuid"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"camera"},"device_id":{"type":"string","minLength":1,"maxLength":511}},"required":["kind","device_id"],"additionalProperties":false}
    ]});
    let transform = json!({"type":"object","properties":{
        "x":{"type":"number","minimum":-4096,"maximum":4096},"y":{"type":"number","minimum":-4096,"maximum":4096},
        "width":{"type":"number","minimum":1,"maximum":4096},"height":{"type":"number","minimum":1,"maximum":4096},
        "visible":{"type":"boolean"},"order":{"type":"integer","minimum":0,"maximum":31}},
        "required":["x","y","width","height","visible","order"],"additionalProperties":false});
    for (op, description, properties, required) in [
        (
            "create_scene",
            "Crea y selecciona una escena vacía mientras idle.",
            json!({"name":name}),
            vec!["name"],
        ),
        (
            "rename_scene",
            "Renombra una escena existente.",
            json!({"scene_id":id,"name":name}),
            vec!["scene_id", "name"],
        ),
        (
            "remove_scene",
            "Elimina una escena mientras idle; conserva las fuentes.",
            json!({"scene_id":id}),
            vec!["scene_id"],
        ),
        (
            "select_scene",
            "Cambia de escena durante grabación/RTMP sin reiniciar la salida. Preparación acotada a 8 s; fallo conserva programa. Mismo destino pendiente es idempotente; otro devuelve TRANSITION_BUSY. Consultar scenes/status para resultado. Cut idle permite editar escenas vacías/frías.",
            json!({"scene_id":id}),
            vec!["scene_id"],
        ),
        (
            "add_source",
            "Crea una fuente y capa mientras idle. Window selecciona una ventana; Display captura toda la pantalla explícita; Application sus ventanas en ese display. Usa devices para identidades; no hay fallback ni selección automática. IDs nuevos en state.project.graph.",
            json!({"scene_id":id,"name":name,"source":source}),
            vec!["scene_id", "name", "source"],
        ),
        (
            "remove_source",
            "Libera una fuente sin capas que la referencien.",
            json!({"source_id":id}),
            vec!["source_id"],
        ),
        (
            "add_layer",
            "Reutiliza una fuente en una nueva capa.",
            json!({"scene_id":id,"source_id":id}),
            vec!["scene_id", "source_id"],
        ),
        (
            "remove_layer",
            "Elimina una capa, conservando su fuente.",
            json!({"scene_id":id,"layer_id":id}),
            vec!["scene_id", "layer_id"],
        ),
        (
            "set_transform",
            "Rectángulo contain en píxeles, visibilidad y orden por orientación. Geometría editable durante grabación.",
            json!({"scene_id":id,"layer_id":id,"variant":variant,"transform":transform}),
            vec!["scene_id", "layer_id", "variant", "transform"],
        ),
        (
            "set_overlay_color",
            "Cambia el acento RGB del overlay propio (entero 0xRRGGBB).",
            json!({"source_id":id,"color":{"type":"integer","minimum":0,"maximum":16777215}}),
            vec!["source_id", "color"],
        ),
        (
            "reconnect_source",
            "Recrea una fuente explícita mientras idle; espera datos antes de recuperarla.",
            json!({"source_id":id}),
            vec!["source_id"],
        ),
        (
            "snapshot",
            "Desarrollo: guarda un PNG de la composición en la ubicación local fija; MCP no devuelve video.",
            json!({}),
            vec![],
        ),
        (
            "shutdown",
            "Desarrollo: cierra el estudio solo cuando la salida ha finalizado.",
            json!({}),
            vec![],
        ),
        (
            "set_test_window",
            "Desarrollo: abre/cierra la ventana nativa controlada para pruebas locales.",
            json!({"open":{"type":"boolean"}}),
            vec!["open"],
        ),
    ] {
        result.push(tool(op, description, properties, &required, false));
    }
    result.extend(crate::core::overlays::protocol::tools());
    result.extend(crate::core::studio_extras::tools());
    result.extend(crate::core::clip_runtime::tools());
    result.extend(crate::core::multistream::protocol::tools());
    result.extend(crate::core::audio::processing::tools());
    result.extend(crate::core::connectors::tools());
    result.extend(crate::core::filters::protocol::tools());
    result.extend(crate::core::social::tools());
    result.extend(crate::core::captions::tools());
    result.extend([
        tool("memory_diagnostics", "Diagnóstico de memoria del propio proceso, solo bajo demanda; no inspecciona otras aplicaciones.", json!({}), &[], true),
        tool("creator_packs", "Estado compartido del plan e instalación local de Creator Packs. No instala ni descarga contenido.", json!({}), &[], true),
        tool("destinations", "Destinos RTMPS, SRT y WHIP registrados y aprobaciones locales. Nunca devuelve claves.", json!({}), &[], true),
        tool("select_approved_destination", "Selecciona solo un destino previamente aprobado por ID; null vuelve al modo loopback. No aprueba ni inicia una emisión externa.", json!({"id":{"type":["string","null"],"maxLength":48}}), &["id"], false),
        tool("preflight_destination", "Valida configuración y acceso opaco a Keychain por ID aprobado; no conecta ni verifica entrega.", json!({"id":{"type":"string","minLength":1,"maxLength":48}}), &["id"], true),
        tool("show_control_status", "Estado compartido de reglas, Live Deck, cooldowns, jobs, recibos e historial del owner real.", json!({}), &[], true),
        tool("save_show_control", "Guarda configuración/deck/bindings v1 con recibo durable. expected opcional exige pid/revision/session observados; sin él guarda el estado actual. No persiste autorización para reanudar jobs.", json!({"expected":{"type":"object","additionalProperties":false,"properties":{"pid":{"type":"integer","minimum":1},"revision":{"type":"integer","minimum":0},"session":{"type":"string","minLength":32,"maxLength":32}},"required":["pid","revision","session"]}}), &[], false),
        tool("load_show_control", "Carga explícitamente configuración v1 desarmada. No restaura jobs ni repite triggers.", json!({}), &[], false),
        tool("arm_show_control", "Activa configuración cargada solo para pid/revision exactos y fingerprint de bindings actual. No concede confirmaciones sensibles ni permiso de streaming.", json!({"pid":{"type":"integer","minimum":1},"revision":{"type":"integer","minimum":0}}), &["pid","revision"], false),
        tool("press_show_control", "Activa un botón ya configurado en la sesión owner exacta con event_id estable para deduplicación. Botones sensibles requieren confirmación local; no existe booleano remoto de aprobación.", json!({"session":{"type":"string","minLength":32,"maxLength":32},"button_id":{"type":"string","minLength":1,"maxLength":64},"event_id":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_:.-]+$"}}), &["session","button_id","event_id"], false),
        tool("cancel_show_control", "Registra intención de cancelar el job de la sesión owner exacta y pide cancelación de su operación nativa conocida. No afirma finalización inmediata.", json!({"session":{"type":"string","minLength":32,"maxLength":32},"job_id":{"type":"integer","minimum":1}}), &["session","job_id"], false),
        tool("reconcile_show_control", "Observa explícitamente la operación incierta en su sesión exacta; nunca repite dispatch ni continúa los pasos restantes.", json!({"session":{"type":"string","minLength":32,"maxLength":32},"job_id":{"type":"integer","minimum":1}}), &["session","job_id"], false),
    ]);
    result
}

pub fn rpc(request: Value, initialized: &mut bool) -> Option<Value> {
    let id = request.get("id").cloned();
    let method = request["method"].as_str().unwrap_or("");
    if id.is_none() && method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap_or(Value::Null);
    let failure = |code: i32, message: &str| json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}});
    if request["jsonrpc"] != "2.0" || method.is_empty() {
        return Some(failure(-32600, "Invalid Request"));
    }
    let result = match method {
        "initialize" => {
            *initialized = true;
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"motive-local-control","version":"0.1.0"}})
        }
        "ping" => json!({}),
        _ if !*initialized => return Some(failure(-32002, "Initialize first")),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let name = request["params"]["name"].as_str().unwrap_or("");
            if !tools().iter().any(|t| t["name"] == name) {
                return Some(failure(-32602, "Unknown tool"));
            }
            let mut args = request["params"]
                .get("arguments")
                .cloned()
                .unwrap_or(json!({}));
            let Some(object) = args.as_object_mut() else {
                return Some(failure(-32602, "Arguments must be an object"));
            };
            if object.contains_key("op") {
                return Some(failure(-32602, "Unexpected op argument"));
            }
            object.insert("op".into(), json!(name));
            let response = match parse_command(args.clone()) {
                Ok(_) => send(args, "mcp"),
                Err(_) => error("INVALID_ARGUMENT", "Invalid command fields or values"),
            };
            json!({"content":[{"type":"text","text":response.to_string()}],"isError":response["ok"]!=true})
        }
        _ => return Some(failure(-32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub fn run_mcp() -> anyhow::Result<()> {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut output = io::stdout().lock();
    let mut initialized = false;
    loop {
        let response = match read_message(&mut input) {
            Ok(Some(request)) => rpc(request, &mut initialized),
            Ok(None) => break,
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(response) = response {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_protocol_errors_and_unknown_tools() {
        let mut init = false;
        let r = rpc(
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            &mut init,
        )
        .unwrap();
        assert_eq!(r["error"]["code"], -32002);
        rpc(
            json!({"jsonrpc":"2.0","id":2,"method":"initialize"}),
            &mut init,
        );
        let r = rpc(
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"shell"}}),
            &mut init,
        )
        .unwrap();
        assert_eq!(r["error"]["code"], -32602);
        assert!(
            rpc(
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                &mut init
            )
            .is_none()
        );
    }
    #[test]
    fn bounds_input_size() {
        let input = vec![b'x'; MAX_MESSAGE as usize + 2];
        assert!(read_message(&mut &input[..]).is_err());
    }

    fn response_frame(size: usize) -> Vec<u8> {
        let overhead = serde_json::to_vec(&json!({"text":""})).unwrap().len() + 1;
        let mut frame = serde_json::to_vec(&json!({"text":"x".repeat(size-overhead)})).unwrap();
        frame.push(b'\n');
        assert_eq!(frame.len(), size);
        frame
    }

    #[test]
    fn large_responses_use_separate_limit_over_fragmented_socket() {
        for size in [MAX_MESSAGE as usize + 1, MAX_RESPONSE as usize] {
            let frame = response_frame(size);
            assert!(read_message(&mut &frame[..]).is_err());
            let (mut writer, reader) = UnixStream::pair().unwrap();
            let send = thread::spawn(move || {
                for chunk in frame.chunks(4093) {
                    writer.write_all(chunk).unwrap();
                }
                writer.write_all(b"{\"next\":true}\n").unwrap();
            });
            let mut reader = BufReader::new(reader);
            let value = read_response(&mut reader).unwrap().unwrap();
            assert!(value["text"].as_str().unwrap().len() > 65000);
            assert_eq!(
                read_response(&mut reader).unwrap().unwrap(),
                json!({"next":true})
            );
            assert!(read_response(&mut reader).unwrap().is_none());
            send.join().unwrap();
        }
    }

    #[test]
    fn response_limit_rejects_oversize_and_incomplete_frames() {
        let frame = response_frame(MAX_RESPONSE as usize + 1);
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let send = thread::spawn(move || writer.write_all(&frame).unwrap());
        assert!(read_response(&mut BufReader::new(reader)).is_err());
        send.join().unwrap();
        assert!(read_response(&mut &b"{\"ok\":true}"[..]).is_err());
    }
}
