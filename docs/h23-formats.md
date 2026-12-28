# H23 — Formatos, codecs y protocolos de salida

Contenedores MP4/MOV, HEVC y AV1, pausa de la grabación, conversión a MP4, SRT y
WHIP sobre el OBS 33.0.1 fijado. Verificado el 2026-12-28 en un M1 Pro con macOS
26.6.2, con patrón y tono propios y receptores en `127.0.0.1`. **Ninguna
plataforma ni servidor externo fue contactado.**

## Contrato

| Contenedor | Módulo OBS | Codecs | Si Motive se detiene de golpe |
| --- | --- | --- | --- |
| `mkv` (por defecto) | `ffmpeg_muxer` | H.264, HEVC, AV1 | reproducible, sin los últimos segundos |
| `hybrid_mp4` | `mp4_output` | H.264, HEVC, AV1 | reproducible, sin los últimos segundos |
| `hybrid_mov` | `mov_output` | H.264, HEVC | reproducible, sin los últimos segundos |
| `mp4` | `ffmpeg_muxer` | H.264, HEVC, AV1 | **se pierde completo** |
| `mov` | `ffmpeg_muxer` | H.264, HEVC | **se pierde completo** |

| Protocolo | Video | Audio | Local | Destino aprobado |
| --- | --- | --- | --- | --- |
| RTMP | H.264, HEVC | AAC | sí | no |
| RTMPS | H.264, HEVC | AAC | sí | sí, clave de transmisión |
| SRT | H.264, HEVC | AAC | sí, sin cifrar | sí, frase AES |
| WHIP | H.264 | Opus | sí, HTTP sin token | sí, HTTPS y token |

La matriz vive en `src/formats.rs` y se publica en `output_capabilities.formats`.
Los errores son `CODEC_ENCODER_UNSUPPORTED`, `CODEC_CONTAINER_UNSUPPORTED`,
`CODEC_PROTOCOL_UNSUPPORTED`, `ENCODER_UNAVAILABLE`, `OUTPUT_UNAVAILABLE` y
`SERVICE_UNAVAILABLE`; los tres últimos dependen de lo que libobs registró.

Comandos nuevos, iguales en UI, CLI y MCP:

```sh
motive ctl '{"op":"pause_output_target","target":"recording"}'
motive ctl '{"op":"resume_output_target","target":"recording"}'
motive ctl '{"op":"remux_recording","recording_id":"motive-123.mkv"}'
motive ctl '{"op":"cancel_remux"}'
motive ctl '{"op":"configure_stream","endpoint":{"transport":"srt","port":9000}}'
```

## Decisiones

1. **Híbrido en lugar de fragmentado.** El MP4/MOV híbrido de OBS escribe
   fragmentos mientras graba y un índice normal al cerrar. Ofrecer además la
   variante solo fragmentada añadiría una opción peor.
2. **MKV sigue siendo el valor por defecto.** MP4 y MOV simples se ofrecen con una
   advertencia visible en el formulario del perfil.
3. **Perfil v2** añade `video_codec` y `container`. Un archivo v1 se migra en
   memoria a H.264/MKV; solo un guardado explícito escribe v2. v2 no adivina campos
   ausentes. `upsert_output_profile` con la forma v1 sigue funcionando.
   Una versión anterior de Motive no puede leer un archivo v2.
4. **El audio no es una opción.** Opus se usa solo en WHIP, que no admite AAC.
5. **HEVC y AV1 no cambian de codec si fallan.** HEVC tiene solo VideoToolbox y AV1
   solo libaom. El fallback a x264 existe únicamente para H.264.
6. **AV1 solo graba.** El M1 Pro de la prueba no lo codifica por hardware. No se
   ofrece en RTMP ni WHIP aunque OBS lo declare: no se verificó.
7. **HEVC por WHIP no se ofrece**: su soporte en receptores es desigual y no se probó.
8. **RIST no se ofrece.** Comparte módulo con SRT, pero no hay receptor fijado con
   qué comprobarlo.
9. **Pausar es solo de la grabación.** Cada salida tiene su par de encoders, así que
   la transmisión no lo nota. `phase` sigue en `active`; `paused` y
   `paused_duration_ms` son campos nuevos y `active_duration_ms` excluye pausas.
   Detener o cerrar en pausa finaliza el archivo normalmente.
10. **Convertir copia, no recodifica.** El MKV se abre solo para lectura y nunca se
    borra. El MP4 aparece con su nombre final al terminar, sin reemplazar otro. Exige
    espacio libre, admite un trabajo a la vez y el cierre de Motive lo cancela.
11. **SRT y WHIP se liberan en segundo plano.** OBS une sus hilos al destruirlos y
    WHIP puede esperar hasta 8 s por HTTP. La salida sigue ocupada (`stopping`) hasta el final.
    Cancelar mientras conectan espera a OBS, igual que RTMP.
12. **Significado del secreto en Keychain por protocolo.** RTMPS: clave. SRT: frase AES
    de 10 a 79 caracteres, nunca enviada; la aplicación, sin la primera barra, viaja
    como `streamid` legible. WHIP: token Bearer. El protocolo forma parte del vínculo
    de Keychain: cambiarlo exige otra clave y otra aprobación. La frase y el token
    aceptan los mismos caracteres que la clave: `A-Z a-z 0-9 - _ . ~`.
13. **Los secretos locales siguen siendo solo RTMPS.**

En `src/destinations.rs` cambió únicamente `DestinationProtocol` (`srt`, `whip`), la
URL que se deriva de él y el nombre de protocolo del vínculo. La forma y la versión
del archivo son las mismas, y los vínculos RTMPS existentes no cambian.

## Evidencia

`scripts/verify_h23_formats.py` inicia el `target/Motive.app` de este checkout, usa
MCP y detiene ese proceso por pid. Cada archivo se decodifica completo con ffmpeg 8.1.1;
se cuentan frames y se exige tono y una imagen no vacía. Los medios y JSON quedan en
`var/evidence/h23` y `var/recordings`, fuera de git.

### Grabaciones (960×540, 30 FPS, 2500 kb/s)

Todas sin errores de decodificación, sin huecos y con AAC 48 kHz estéreo.

| Codec / contenedor | Frames | Video s | Audio s | Etiqueta |
| --- | --- | --- | --- | --- |
| H.264 MKV | 91 | 3.033 | 3.029 | — |
| H.264 MP4 híbrido | 93 | 3.100 | 3.093 | avc1 |
| H.264 MOV híbrido | 92 | 3.067 | 3.051 | avc1 |
| H.264 MP4 | 94 | 3.133 | 3.115 | avc1 |
| H.264 MOV | 93 | 3.100 | 3.072 | avc1 |
| HEVC MKV | 92 | 3.066 | 3.072 | — |
| HEVC MP4 híbrido | 93 | 3.100 | 3.072 | hvc1 |
| HEVC MOV híbrido | 93 | 3.100 | 3.093 | hvc1 |
| HEVC MP4 | 93 | 3.100 | 3.093 | hvc1 |
| HEVC MOV | 93 | 3.100 | 3.093 | hvc1 |
| AV1 MKV | 93 | 3.100 | 3.072 | — |
| AV1 MP4 híbrido | 94 | 3.133 | 3.115 | av01 |
| AV1 MP4 | 92 | 3.067 | 3.051 | av01 |

`active_duration_ms` supera al archivo en unos 0.2 s de forma constante: cuenta desde
la señal de inicio de OBS hasta la petición de parada, no frames escritos.

### Pausa

MP4 híbrido con dos pausas (5.223 s en total) junto a una transmisión SRT:

- Tiempo sin pausa medido fuera de Motive: 6.077 s. Archivo: **187 frames, 6.233 s**,
  audio 6.208 s, ningún hueco mayor que 33.3 ms.
- La diferencia con `active_duration_ms` es 0.225 s; una grabación sin pausas en la
  misma sesión dio 0.201 s: menos de un frame de diferencia para dos pausas.
- La transmisión simultánea entregó 452 frames, 15.067 s, sin huecos.
- `pause_output_target` sobre streaming devuelve `OUTPUT_PAUSE_UNSUPPORTED`.
- Cerrar Motive con la grabación en pausa y SRT activo tardó 2.6 s, salió con código
  0 y dejó un MOV híbrido de 62 frames que decodifica completo.

### Transmisión local

| Ruta | Receptor | Frames | Video s | Audio |
| --- | --- | --- | --- | --- |
| RTMP H.264 | ffmpeg | 122 | 4.066 | AAC 4.075 s |
| RTMP HEVC | ffmpeg | 123 | 4.099 | AAC 4.096 s |
| SRT H.264 | libsrt | 113 | 3.767 | AAC 3.733 s |
| SRT HEVC | libsrt | 110 | 3.667 | AAC 3.648 s |
| WHIP H.264 | libdatachannel + ffmpeg | 146 | 4.879 | Opus 4.900 s |

El receptor (`scripts/h23_receivers.py`) usa las bibliotecas ya fijadas en `.deps`, así
que emisor y receptor comparten implementación de SRT y WebRTC; la decodificación sí es
independiente. En WHIP llegaron 147 frames RTP con separación máxima de 33.3 ms; ffmpeg
guardó 146 y muestra un salto de 75 ms al primer segundo, cuando ajusta su reloj.

SRT entrega unos 0.4 s menos que el tiempo informado, frente a 0.2 s en RTMP: OBS
cierra sin vaciar lo que queda en cola. El final exacto de un directo SRT puede perderse.

Fallos SRT: sin receptor, `OUTPUT_CONNECT_FAILED` a los 3.1 s; cancelar mientras conecta
terminó en 3.2 s y `status` respondió siempre en 120 ms o menos; receptor perdido,
`OUTPUT_DISCONNECTED` en 0.2 s. Los tres piden recuperación explícita; tras los dos
primeros se comprobó que `recover_output_target` permite volver a transmitir.

### Conversión a MP4

H.264 (95 frames), HEVC (91) y AV1 (92): mismo número de frames y mismas duraciones en
MKV y MP4, y el SHA-256 del MKV no cambió. Convertir la grabación en curso devuelve
`RECORDING_IN_USE`; repetir, `REMUX_OUTPUT_EXISTS`.

### Interrupción

SIGKILL simultáneo a Motive y a su muxer tras unos 6 s de grabación:

| Contenedor | Resultado |
| --- | --- |
| MKV | reproducible, 3.97 s |
| MP4 híbrido | reproducible, 4.0 s de video y 2.0 s de audio |
| MOV híbrido | reproducible, 4.0 s de video y 3.5 s de audio, último paquete cortado |
| MP4 | ilegible |
| MOV | ilegible |

Se pierden hasta unos 4 s con keyframes cada 2 s. Fue una muerte de proceso, no un
corte de energía.

### AV1 por software (8000 kb/s, patrón sintético)

| Lienzo | CPU de Motive con H.264 | con AV1 | Frames AV1 |
| --- | --- | --- | --- |
| 960×540 a 30 | 8 % | 20 % | 182 de 182 |
| 1920×1080 a 30 | 13 % | 44 % | 183 de 183 |
| 1920×1080 a 60 | 19 % | 73 % | 364 de 364 |

100 % es un núcleo, con otras compilaciones en marcha. El patrón es mucho más fácil que
una cámara o un juego: estas cifras no garantizan AV1 a 1080p60 con contenido real.

### Interfaz

Se capturó solo la ventana de este checkout: formulario de perfil, destinos, salidas con
grabación en pausa y SRT, y conversión terminada. La pantalla estaba bloqueada, así que un
parche temporal, ya revertido, abrió cada panel. **Ningún botón se pulsó**; sus comandos
son los mismos que se probaron por MCP.

## No verificado

- Destinos aprobados SRT y WHIP: hoja de Keychain, frase AES, token Bearer y HTTPS
  requieren al propietario ante la app y un servidor real. Sus URL y vínculos solo
  tienen pruebas unitarias.
- RTMPS con HEVC, y cualquier plataforma real.
- Cámara, micrófono y captura de pantalla con los codecs nuevos.
- Grabaciones largas, disco lleno y cancelación de una conversión larga en vivo (la
  política de archivos sí tiene pruebas unitarias).
- WHIP sigue redirecciones HTTP y OBS reenvía el token al nuevo host: usar solo
  servidores de confianza.

## Límites conocidos

- La build portable no incluye `obs-webrtc`: allí WHIP informa `SERVICE_UNAVAILABLE`.
- Tras una muerte del proceso, Motive no borra su socket de control y rechaza iniciar
  hasta retirarlo a mano. Es el comportamiento anterior a H23.
- `docs/h14-recordings.md` describe una biblioteca solo MKV; ahora lista también
  `motive-<dígitos>.mp4` y `.mov`.
