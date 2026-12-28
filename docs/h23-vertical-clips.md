# H23 · Clips verticales al instante

Rama `claude/feat-vertical-clips-81d510`. Desde una repetición guardada o
cualquier grabación de la biblioteca, Motive crea un MP4 vertical (H.264/AAC,
1080 × 1920, 30 o 60 fps según el original) en segundo plano. El original no se
toca, ningún archivo se sobrescribe y nada se publica. Los medios de prueba
quedan en `var/` (ignorado), no en el repositorio.

## 1. Contrato

| `op` | Efecto |
| --- | --- |
| `clips` | consulta: trabajo actual o último, cola, vista previa, encuadre guardado |
| `create_clip` | `recording_id`, `framing`, `start_ms?`, `end_ms?` |
| `preview_clip` | un fotograma PNG de 360 × 640 con ese encuadre (`at_ms?`) |
| `cancel_clip` | detiene el clip en curso; los que esperan siguen |
| `set_clip_framing` | guarda el encuadre de la acción rápida |
| `save_replay_clip` | guarda la repetición y crea un clip con el último encuadre |

La CLI usa el socket y hay una herramienta MCP por operación. MCP recibe estado
y rutas, nunca video.

Encuadres (`framing.preset`), solo para originales 16:9:

- `center_crop`: ventana 9:16 en el centro.
- `follow_layer { layer_id }`: la menor ventana 9:16 que contiene entero el
  rectángulo de la capa. Si la capa es más ancha que lo que cabe, altura
  completa centrada en ella.
- `stacked { top, bottom }`: dos regiones sobre un fondo desenfocado del mismo
  video. Cada región es `full`, `center` o `layer`.

Un original 9:16 solo se recorta en el tiempo, sea cual sea el encuadre.

Rango: por defecto los últimos 30 s; mínimo 1 s, máximo 180 s. El archivo se
llama `motive-<µs>-clip.mp4` y la biblioteca lo marca con `clip: true`.

En el estudio: «Clip vertical» en cada grabación abre el editor (vista previa,
encuadre, inicio y final) dentro del panel Grabaciones; con el buffer de
repetición activo aparece «Crear clip» en la barra. «Guardar repetición y crear
clip vertical» es una acción de atajo asignable, sin tecla por defecto.

## 2. Decisiones

1. **Motor: las libav\* que ya trae OBS.app** (avformat 62, avcodec 62,
   avfilter 11, avutil 60). Se comprobó que incluyen `h264_videotoolbox`,
   `libx264`, `aac` y los filtros usados. No hay dependencia nueva ni ffmpeg
   del sistema en el producto; el de Homebrew solo verifica resultados. Las
   cabeceras salen de `.deps`, donde ya las exigía `build_obs_outputs.py`.
2. **Proceso aparte**: `motive clip-worker`, el mismo ejecutable, con la orden
   por stdin y el progreso por stdout. Un fallo al decodificar no puede tumbar
   una emisión y cancelar es terminar ese proceso. Se lanza con
   `taskpolicy -c utility` para que ceda ante el programa en vivo.
3. **VideoToolbox primero; `libx264 veryfast` si falla.** 8 Mb/s a 30 fps y
   12 Mb/s a 60, AAC 192 kb/s, GOP de 2 s, índice al principio del archivo.
4. **Escritura a un parcial oculto y publicación con `RENAME_EXCL`**: un clip a
   medias nunca aparece en la biblioteca ni reemplaza nada. Se comprueba antes
   el espacio libre, y los parciales de una caída se limpian después.
5. **Máximo de 180 s**: es el límite de YouTube Shorts y el más bajo de los tres
   destinos habituales según
   [esta comparación](https://personaxpand.com/blog/video-length-limits) y
   [esta otra](https://autoclip.dev/blog/short-form-video-length-limits-2026).
   Son fuentes de terceros, no documentación de las plataformas.
6. **Un clip a la vez y hasta 8 en cola.** Al cerrar Motive se cancela el actual
   y se vacía la cola; la repetición ya guardada se conserva.
7. **Si falta la capa, error `CLIP_LAYER_MISSING`** en la acción rápida, sin
   cambiar de encuadre a escondidas; la repetición sí queda guardada. El editor,
   donde el resultado se ve antes, abre en «Centro».
8. **El archivo que se está grabando se rechaza** con `RECORDING_IN_USE`.

## 3. Evidencia

`scripts/verify_h23_clips.py quick vertical horizontal live`, con una instancia
propia, patrón, overlays y tono de prueba. Cada clip se decodifica entero con
`ffmpeg -xerror` y se cuentan sus fotogramas. La sincronía se mide con escenas
negras y silencios, comparando cada evento del clip con el del original.

Clip de **30 segundos** a 1080p60, Mac con otras sesiones trabajando (carga
entre 10 y 19):

| Encuadre | Proceso | Total | Fotogramas | Video / audio | Error A/V |
| --- | --- | --- | --- | --- | --- |
| Centro | 11,40 s | 11,52 s | 1800 | 30,000 / 29,972 s | 0,3 ms |
| Capa | 11,38 s | 11,59 s | 1800 | 30,000 / 29,972 s | 0,3 ms |
| Dos regiones (capa + centro) | 12,32 s | 12,43 s | 1800 | 30,000 / 29,972 s | 0,3 ms |
| Dos regiones (todo + todo) | 11,02 s | 11,20 s | 1800 | 30,000 / 29,972 s | 0,3 ms |

Una corrida anterior dio 10,05–10,14 s y un error A/V de hasta 5,3 ms. El
detector de silencio avanza en pasos de 5 ms: esa es la precisión real de la
medida, no 0,3 ms. No hay deriva entre los 8 eventos.

| Otro caso | Resultado |
| --- | --- |
| Rango 5,25–12,75 s | 450 fotogramas, 7,5 s, proceso 3,03 s |
| Original 9:16 a 30 fps | 305 fotogramas, 10,17 s, proceso 2,13 s |
| Acción rápida (960 × 540, capa) | 1 MKV y 1 clip nuevos, proceso 1,92 s; dos más en cola, completados |
| Acción rápida sin buffer | `REPLAY_NOT_ACTIVE` |
| Cancelar al 25 % | `cancelled` en 0,03 s; había parcial y la carpeta queda idéntica |
| Cerrar Motive a mitad de clip | 1,66 s, sin restos |
| Capa inexistente, rango imposible | error con código, ningún archivo |
| Original tras cinco clips | mismo SHA-256 |
| Grabación 1080p60 mientras se crean clips | 0 fotogramas perdidos, separación máxima 17,0 ms, igual que sin clips |

Fotogramas extraídos: `var/evidence/h23-clips/sheet.png` (original, los cuatro
encuadres, rango, 9:16 y acción rápida). Revisados a ojo: encuadres correctos.

Interfaz: `scripts/observe_h23_clips_ui.py` captura solo la ventana propia. Se
revisaron los tres encuadres, un original 9:16, la ventana compacta, la
biblioteca y un clip en curso. Al verlas se corrigió un botón cortado, los
tiradores del rango recortados y «Crear clip», que quedaba bajo el pliegue.

`cargo test --locked`: 241 pruebas pasan.

## 4. Límites

- El rectángulo de una capa sale del proyecto **actual**. Si la escena o el
  diseño eran otros al grabar, el recorte sigue la posición de ahora. Una capa
  que se mueve durante el video no se persigue.
- El encuadre guardado sobrevive al reinicio, pero apunta a una capa del
  proyecto: hasta cargar ese proyecto la acción rápida da `CLIP_LAYER_MISSING`.
- La cola no se conserva al cerrar.
- El clip vuelve a codificar: hay una generación de pérdida.
- Una vez, una acción rápida tardó 13,6 s en vez de unos 2 s, con el equipo muy
  cargado. No se repitió; la explicación probable es la prioridad reducida.

## 5. No verificado

- Uso con ratón y teclado reales: arrastrar el rango, pulsar los botones y
  disparar el atajo. Las capturas prueban lo que se dibuja, no el gesto.
- El botón «Crear clip» de la barra no aparece en ninguna captura.
- El respaldo `libx264` ante un fallo real de VideoToolbox.
- El paquete portátil. `bundle_portable.py` sigue las dependencias del
  ejecutable y debería copiar las cuatro libav\*, pero no se generó.
- Grabaciones HEVC o AV1 como origen, cámara real y subida a una plataforma.
- `clippy`: no está instalado para el toolchain 1.99.1.

## 6. Integración

Nuevos: `native/clip.c`, `src/clips/`, `src/clip_runtime.rs`,
`src/ui/studio/clips.rs` y los dos scripts.

Compartidos, con cambios pequeños y aditivos: `src/core.rs` (módulo, variante
`Command::Clip`, estado, despacho y `cancel_remux` → `stop_conversions` en los
dos cierres), `src/control.rs`, `src/ui/studio/mod.rs`. También `build.rs`,
`src/main.rs`, `src/recordings.rs`, `src/remux.rs`, `src/replay.rs`,
`src/hotkeys.rs`, `src/studio_extras.rs` y `src/ui/studio/{chrome,recordings,replay}.rs`.
`native/engine.m` y `src/ui/studio/panels.rs` no cambian.
