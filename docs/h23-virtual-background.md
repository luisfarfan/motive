# H23 · Fondo virtual

Rama `claude/feat-virtual-background-f4e429`. Una fuente visual puede cambiar lo
que hay detrás del sujeto con un solo control: con pantalla verde (chroma key)
o sin ella (recorte de persona con Apple Vision), y poner detrás una imagen, un
vídeo, un color, el fondo real desenfocado o nada. Este documento recoge la
investigación, las decisiones, la evidencia real, el coste medido y lo que no
se pudo verificar. Los medios quedan en `var/evidence/` (ignorado).

## 1. Qué se entrega

| Pieza | Dónde |
| --- | --- |
| Filtro `person_segmentation` («Recorte de persona») | `native/virtual-background.inc`, `motive_segmentation_filter` |
| Filtro `backdrop` («Fondo») | `native/virtual-background.inc`, `motive_backdrop_filter` |
| Sonda de un frame sin filtros, para «Detectar color» | `motive_source_probe`, `src/engine_probe.rs` |
| Modelo, validación y comandos | `src/filters/virtual_background/` |
| 4 fondos originales generados por código | `src/filters/virtual_background/backgrounds.rs` |
| Control «Fondo virtual» del inspector de capa | `src/ui/studio/virtual_background.rs` |
| Evidencia reproducible | `scripts/verify_h23_virtual_background.py`, `scripts/observe_h23_virtual_background_ui.py` |

Los dos modos están construidos y verificados en libobs 33.0.1 real (§6).

## 2. Investigación: cómo post-procesa un filtro nativo en el OBS fijado

- Un filtro de vídeo síncrono (`OBS_SOURCE_TYPE_FILTER | OBS_SOURCE_VIDEO`) recibe
  el control en `video_render`. Puede dibujar a su destino con
  `obs_source_process_filter_begin/end` (lo que hacen los filtros de OBS) o
  capturar la cadena anterior en un `gs_texrender` propio y dibujar lo que
  quiera: así funciona ya el `blur` de Motive y así se han hecho estos dos.
- `libobs-metal` (Swift, 33.0.1): las texturas viven en GPU; para leerlas hay
  `gs_stage_texture` + `gs_stagesurface_map`, que en Metal espera al blit y
  devuelve el contenido de un `MTLBuffer` compartido. Para subir datos,
  `gs_texture_map/unmap` sobre una textura dinámica. Las texturas IOSurface
  solo existen para *importar* (captura de pantalla, cámara); no hay ruta
  pública para obtener el IOSurface de un render target, así que no hay
  «zero-copy» hacia Vision sin tocar libobs.
- Vision (`VNGeneratePersonSegmentationRequest`, macOS 12+) acepta un
  `CVPixelBuffer` BGRA y devuelve una máscara `OneComponent8`. Sus tres
  niveles (`fast`, `balanced`, `accurate`) usan modelos distintos; la petición
  con estado (`VNSequenceRequestHandler`) aplica suavizado temporal.

Consecuencia de diseño: **el frame a resolución completa no sale nunca de la
GPU**. El filtro reduce una copia a 384, 512 o 1024 px de ancho (según la
calidad), lee solo esa copia pequeña, la entrega a Vision en una cola serie
propia y sube la máscara resultante como textura R8. El render no espera a
Vision: si hay una inferencia en curso el frame se dibuja con la última
máscara (la más reciente gana). El vídeo no gana latencia; lo que puede
retrasarse es el borde del recorte respecto al movimiento (§7, «edad de la
máscara»).

## 3. Decisiones

1. **La función no guarda estado propio.** Una fuente «tiene fondo virtual»
   cuando su cadena contiene un *keyer* (el primer `chroma_key` o
   `person_segmentation`) y, opcionalmente, un `backdrop` después. El control,
   `status` y el proyecto se derivan de la cadena. Así «Filtros» muestra
   exactamente lo que la función añadió («Chroma key» o «Recorte de persona», y
   «Fondo»), no hay dos verdades que sincronizar y quitar el filtro a mano
   apaga la función de forma coherente.
2. **El fondo se compone dentro de la cadena de filtros, no como otra capa.**
   El encargo pedía colocarlo «directamente detrás de la fuente y mantenerlo
   sincronizado». Un filtro `backdrop` dibuja el fondo ajustado («cover») al
   tamaño de la fuente y encima el resultado del keyer. Con eso la
   sincronización es estructural y no un mecanismo que pueda fallar: misma
   transformación, mismo recorte, misma visibilidad, mismas animaciones y
   transiciones, en todas las escenas y variantes donde aparezca la fuente, y
   desaparece al apagar la función. Una capa hermana habría exigido engancharse
   a cada comando de escena (mover, ocultar, duplicar, variantes vertical y
   horizontal, límite de capas) en archivos compartidos con otras sesiones.
   Contrapartida asumida: el fondo no es una capa independiente que se pueda
   mover aparte; quien quiera eso elige «Sin fondo» y pone su propia capa
   debajo (verificado: queda transparente).
3. **El desenfoque del fondo real vive en el recorte**, no en `backdrop`: tras
   aplicar la máscara el fondo original ya no existe. `background_blur > 0` en
   `person_segmentation` mezcla sujeto nítido sobre el frame desenfocado.
   Por lo mismo «Desenfocar» no existe con pantalla verde
   (`VIRTUAL_BACKGROUND_BLUR_NEEDS_SEGMENTATION`).
4. **Fallo cerrado.** Hasta que llega la primera máscara el recorte no muestra
   la fuente (o muestra solo el desenfoque): nunca se emite la habitación sin
   recortar por un arranque lento del modelo.
5. **Esquema de proyecto v8** solo cuando una cadena usa `person_segmentation`
   o `backdrop`; un proyecto con solo chroma key sigue siendo v7 y los
   anteriores no cambian. Una versión anterior de Motive rechaza un v8 en vez
   de perder el fondo en silencio.
6. **«Detectar color»** no asume verde: renderiza la fuente *sin filtros* a
   160×90, hace un histograma de tono ponderando el borde y devuelve el color
   medio del tono dominante. Exige que cubra ≥ 20 % del frame y ≥ 40 % del
   borde; si no, `KEY_COLOR_NOT_DETECTED` (la UI lo dice y usa verde puro).
7. **Valores por defecto conservadores** del modo verde: similitud 400,
   suavidad 80, derrame 100 (los de OBS). Al encender desde la UI se elige
   «Sin pantalla verde» + Playa, que es el caso del encargo; quien tiene tela
   pulsa «Con pantalla verde».
8. **Fondos incluidos**: Playa, Atardecer, Estudio y Noche se dibujan por
   código (degradados y ruido procedural) a 1280×720 y se escriben en
   `<datos>/backgrounds/<nombre>-v1.png` al primer uso. No se descargó ni
   copió ninguna imagen. Los fondos propios entran por el almacén de assets ya
   existente (imagen o vídeo; el vídeo se reproduce en bucle y sin audio).
9. **Fuentes admitidas**: cámara, ventana, pantalla, aplicación y overlays de
   imagen o vídeo. Texto, formas, widgets y el patrón de prueba se rechazan
   (`VIRTUAL_BACKGROUND_UNSUPPORTED_SOURCE`) y la UI no muestra el control.
10. Enlace nuevo en `build.rs`: frameworks `Vision` y `CoreVideo` del sistema.
    No hay plugin ni recurso nuevo que empaquetar.

## 4. Protocolo (CLI por socket y una herramienta MCP por operación)

| `op` | Efecto |
| --- | --- |
| `virtual_background_capabilities` | modos disponibles en este libobs, calidades, fondos incluidos, esquemas |
| `virtual_background` | estado derivado de la cadena de una fuente y estado nativo (contadores del recorte) |
| `set_virtual_background` | enciende o edita: `mode` + `background`; conserva ids y posiciones de sus filtros |
| `clear_virtual_background` | quita el keyer y el fondo |
| `detect_virtual_background_key` | color dominante del fondo del frame actual |

`mode`: `{"kind":"green_screen","key_color":null|RGB,"similarity","smoothness","spill"}`
(`null` = detectar ahora) o `{"kind":"segmentation","quality":"fast|balanced|accurate","edge_softness","edge_shift"}`.
`background`: `none`, `color{color}`, `bundled{name}`, `asset{asset_id}`,
`blur{radius}`. No se acepta ninguna ruta de archivo. Los filtros siguen siendo
editables con las operaciones de `docs/h23-video-filters.md`, y
`status.video_filters.virtual_backgrounds` lista las fuentes que lo tienen.

## 5. Control en el estudio

Inspector de capa → **Fondo virtual** (encima de «Filtros»): interruptor;
«Sin pantalla verde» / «Con pantalla verde»; con verde, muestra del color y
«Detectar color» más Similitud, Suavidad y Reducción de derrame; sin verde,
calidad Rápida / Equilibrada / Precisa más Suavizado y Ajuste del borde (y el
radio cuando el fondo es «Desenfocar»); selector de fondo con miniaturas
(incluidos, imágenes y vídeos importados, Desenfocar, colores, Sin fondo) y
«Usar mi imagen o vídeo…». Los deslizadores editan el mismo filtro que se ve
en «Filtros», por la misma vía tipada y con el mismo límite de envíos.

## 6. Evidencia real

`scripts/verify_h23_virtual_background.py` arranca una instancia propia desde
este checkout (datos y socket en `./var`), la maneja solo por su socket y
juzga frames de Programa. Contenido controlado: clips generados con ffmpeg y
la ilustración del presentador que ya está en el repositorio
(`design/claude-design/studio-fase-1/assets/59e3….jpg`, solo lectura),
convertida en un clip con paneo. Sin cámara, sin red, sin permisos nuevos.

Última pasada completa, con el binario final: **PASS, 23 comprobaciones**,
salida del proceso propio 0, socket retirado, 0 esperas agotadas
(`var/evidence/h23-vb-final/report.json`, con los frames PNG de cada paso).

1. both modes and the backdrop are registered in libobs
2. unfiltered clip: a red square over the green backdrop
3. «Detectar color» returns the backdrop colour of the live frame
4. a frame without a backdrop is refused, not guessed
5. one click: the backdrop becomes the beach and the square stays
6. the subject keeps moving over a still background
7. the feature is what «Filtros» and status show
8. sliders and a solid colour edit the same two filters in place
9. an imported image of the owner is a background (cover fit)
10. an imported video plays as background
11. without a background the layer below shows through
12. moving and resizing the layer moves its background with it
13. hiding the layer hides its background
14. invalid requests are rejected and change nothing
15. switching it off removes both filters and restores the source
16. the project file is v8 and restores the virtual background
17. a dim green cloth is keyed with its own sampled colour
18. unfiltered illustration clip is on program
19. without a green screen: Vision keeps the person and the room becomes the beach
20. without a background only the person remains
21. blur keeps the real room, out of focus, and the person sharp
22. balanced and accurate separate the illustrated person; every level replaces the room
23. switching mode replaces the keyer and keeps the backdrop filter

Frames de antes y después: `green-before.png` → `green-after-beach.png`
(cuadrado rojo móvil sobre verde puro → sobre la playa), `cloth-before.png` →
`cloth-after.png` (tela verde apagada `#2A9D4F`, color detectado `#299D4E`),
`person-before.png` → `person-beach.png`, `person-blur.png`,
`person-transparent.png`, `person-quality-*.png`.

Detalles que la evidencia deja medidos:

- Fondo de color `0x336699` → píxeles `(51, 101, 153)` en los cinco puntos:
  el fondo no pasa por ninguna conversión de color de más.
- La playa en Programa coincide con el PNG generado a ±1 nivel.
- Al mover la capa a un cuarto del lienzo, el fondo ocupa exactamente ese
  cuarto; al ocultarla, desaparece.
- El proyecto guardado es `version: 8` y al cargarlo los puntos de control
  coinciden a ±6 niveles con los de antes de guardar.

Un fallo real encontrado y corregido durante la verificación: con la calidad
«Precisa» a 1080p el modelo de Vision ocupaba la GPU sin pausa y libobs
perdía frames (108 con retraso en 15 s, y el núcleo dejó de contestar a
`snapshot`). Ahora un nivel cuya inferencia dura más de 40 ms descansa tanto
como trabajó (como mucho la mitad del tiempo de GPU es del recorte); ver
`skipped_paced` en el estado nativo. Tras el cambio, «Precisa» a 1080p dio 0
frames con retraso en las dos pasadas de §7; la pasada 2 completa dio 0 y la
pasada 1 tuvo retrasos en tres filas de 720p (ver allí).

Control del estudio: `scripts/observe_h23_virtual_background_ui.py` abre el
inspector con `MOTIVE_UI_VIRTUAL_BACKGROUND` (solo builds de depuración),
cambia el estado por el socket y captura la ventana propia:
`var/evidence/h23-vb-ui5/` (apagado, pantalla verde, recorte + playa, recorte
+ desenfoque, imagen propia; miniaturas y selección visibles) y
`var/evidence/h23-vb-ui2/green-screen-beach.png` (muestra de color, «Detectar
color» y deslizadores). Las capturas muestran estado, no gestos.

`RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked`: 240 pruebas, 0 fallos.

## 7. Coste medido del recorte de persona

Método (`--measure-only`): un clip de persona a la resolución del lienzo, solo
en Programa, 15 s por ajuste tras 10 s de calentamiento. «CPU proceso» es el
tiempo de CPU del proceso de Motive (`ps`, 100 % = un núcleo); «GPU equipo» es
la utilización que da `IOAccelerator` para **todo el equipo**; el resto son
contadores del propio filtro. Mac: Apple M1 Pro, macOS 26.6.2, **build de
depuración**.

**Advertencia honesta sobre las condiciones.** Durante todas las medidas el
Mac estaba ocupado por otras sesiones (el Motive del propietario y builds de
otras ramas): carga media entre 8 y 47 y la GPU al 50–67 % antes de arrancar
mi proceso. Por eso la CPU y la GPU de las tablas no son el coste aislado del
recorte (fíjese en la fila «sin fondo virtual» de cada bloque, que ya varía
entre 13 % y 78 %); los contadores internos (ms de inferencia, de lectura y
edad de la máscara) son los fiables, y coinciden con la sonda independiente
de Vision hecha antes de escribir el filtro (Rápida 6–9 ms, Equilibrada
16–20 ms, Precisa 55–80 ms por inferencia).

Pasada 1 (`var/evidence/h23-vb-cost1/report.json`). Carga media antes: 12.1 · GPU del equipo antes: 51 %

| Lienzo | Ajuste | CPU proceso | GPU equipo | FPS | Frames con retraso | Filtro ms/frame | Lectura ms | Inferencia ms | Máscaras/s | Edad máscara ms |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 720p30 | sin fondo virtual | 12.6 % | 51.8 % | 30.21 | 0 | — | — | — | — | — |
| 720p30 | Rápida | 34.3 % | 52.9 % | 30.17 | 66 | 13.34 | 5.67 | 36.41 | 12.24 | 61.27 |
| 720p30 | Equilibrada | 32.3 % | 36.8 % | 30.18 | 0 | 1.58 | 1.09 | 24.47 | 30.63 | 33.78 |
| 720p30 | Precisa | 23.5 % | 25.7 % | 30.87 | 10 | 2.27 | 1.39 | 81.03 | 5.66 | 107.16 |
| 720p30 | Equilibrada + desenfoque | 31.9 % | 24.0 % | 30.21 | 131 | 17.17 | 5.47 | 102.77 | 4.37 | 140.26 |
| 1080p30 | sin fondo virtual | 18.4 % | 8.6 % | 30.04 | 0 | — | — | — | — | — |
| 1080p30 | Rápida | 40.6 % | 25.7 % | 30.13 | 0 | 2.5 | 1.87 | 7.03 | 29.94 | 33.42 |
| 1080p30 | Equilibrada | 43.2 % | 22.2 % | 30.08 | 0 | 2.27 | 1.65 | 24.48 | 29.63 | 33.78 |
| 1080p30 | Precisa | 63.2 % | 56.2 % | 30.2 | 0 | 1.26 | 3.17 | 76.73 | 5.71 | 102.14 |
| 1080p30 | Equilibrada + desenfoque | 74.4 % | 59.2 % | 30.05 | 0 | 3.04 | 2.44 | 26.17 | 27.61 | 35.72 |

Las filas «720p30 Rápida», «Precisa» y «Equilibrada + desenfoque» de esta
pasada tienen frames con retraso (66, 10 y 131) e inferencias de 36 y 103 ms
donde las demás filas y la pasada 2 dan 8–10 y 25–31. Lo atribuyo a un pico de
carga ajena porque el mismo ajuste a 1080p y toda la pasada 2 no lo repiten,
pero no está demostrado: se conservan porque son lo medido.

Pasada 2 (`var/evidence/h23-vb-cost2/report.json`), con el equipo aún más
cargado. Carga media antes: 16.1 · GPU del equipo antes: 67 %

| Lienzo | Ajuste | CPU proceso | GPU equipo | FPS | Frames con retraso | Filtro ms/frame | Lectura ms | Inferencia ms | Máscaras/s | Edad máscara ms |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 720p30 | sin fondo virtual | 63.3 % | 68.1 % | 30.34 | 0 | — | — | — | — | — |
| 720p30 | Rápida | 77.6 % | 64.1 % | 30.15 | 0 | 2.65 | 1.86 | 9.62 | 30.15 | 33.27 |
| 720p30 | Equilibrada | 92.3 % | 59.9 % | 30.13 | 0 | 2.16 | 1.86 | 29.35 | 23.38 | 42.39 |
| 720p30 | Precisa | 80.8 % | 61.2 % | 30.41 | 0 | 1.0 | 1.83 | 82.85 | 5.48 | 100.59 |
| 720p30 | Equilibrada + desenfoque | 93.6 % | 63.0 % | 30.61 | 0 | 2.09 | 1.87 | 31.35 | 20.55 | 49.08 |
| 1080p30 | sin fondo virtual | 78.3 % | 59.9 % | 30.25 | 0 | — | — | — | — | — |
| 1080p30 | Rápida | 94.0 % | 61.8 % | 30.26 | 0 | 3.94 | 3.02 | 10.6 | 30.26 | 33.26 |
| 1080p30 | Equilibrada | 104.7 % | 62.0 % | 30.19 | 0 | 2.81 | 2.83 | 30.6 | 20.66 | 48.12 |
| 1080p30 | Precisa | 91.6 % | 60.3 % | 30.16 | 0 | 1.21 | 2.52 | 81.99 | 5.56 | 101.0 |
| 1080p30 | Equilibrada + desenfoque | 101.6 % | 62.3 % | 30.13 | 0 | 2.45 | 2.11 | 30.18 | 21.66 | 46.2 |

Lectura:

- **Latencia de vídeo añadida: 0 frames.** El render nunca espera a Vision.
  El coste en el hilo gráfico es «Filtro ms/frame»: 1–4 ms de los 33 ms de un
  frame a 30 fps en 17 de las 20 filas (13–17 ms en las tres del pico), de los
  cuales 1–3 ms son la lectura de la copia pequeña.
- **Retraso del borde** («Edad máscara»): ≈ 33 ms (un frame) con Rápida, que
  entrega una máscara por frame; 33–49 ms con Equilibrada (20–30 máscaras por
  segundo según la carga); ≈ 100 ms con Precisa, que entrega 5–6 máscaras por
  segundo por el descanso de GPU.
- 1080p cuesta lo mismo que 720p en Vision (la copia que se analiza mide lo
  mismo); solo sube la lectura y la composición (≈ +1 ms por frame).
- Recomendación por defecto: **Equilibrada**. Rápida para equipos justos;
  Precisa solo para sujetos casi quietos.
- No se pudo separar el uso de GPU del proceso (requiere `powermetrics` con
  privilegios, que no se usaron).

## 8. Lo que no se verificó

- **Cámara real y persona real.** No se usó la cámara (macOS pediría permiso)
  ni metraje de personas. El sujeto de prueba es una ilustración del
  repositorio: Vision está entrenado con personas reales y sobre ese dibujo su
  máscara depende del encuadre (por eso el clip se panea dentro del rango en
  que encuentra la figura entera), el nivel Rápida no encuentra a nadie y el
  pelo sale recortado de forma irregular. La calidad del borde con una persona
  real —pelo, manos, movimiento rápido— es lo que el propietario debe mirar
  (§9). Lo verificado es la tubería: Vision recibe el frame derecho, la
  máscara se alinea con la imagen y se aplica en libobs.
- **Coste en un equipo en reposo y en build de lanzamiento** (ver §7).
- **Gestos en la UI.** Las capturas prueban que el control dibuja el estado
  real; los clics, el arrastre de deslizadores y el selector de archivos de
  «Usar mi imagen o vídeo…» no se ejercitaron con eventos sintéticos. Las
  órdenes que envían sí están verificadas por el socket.
- **Durante una grabación o emisión.** Las ediciones de filtros están
  permitidas con salidas activas (regla heredada de los filtros de vídeo),
  pero no se grabó un archivo con el fondo virtual puesto.
- **Vídeo de fondo largo o con audio**: probado con un clip generado de 4 s
  sin audio; el audio de un vídeo de fondo se silencia por diseño.
- **Empaquetado**: `Motive.app` no se reconstruyó; el único cambio de enlace
  son dos frameworks del sistema.
- `cargo fmt` no está instalado para la toolchain fijada y no se instaló
  (sería cambiar el entorno global): el código nuevo sigue el estilo a mano.
- Fuentes de ventana, pantalla y aplicación: admitidas por el modelo, no
  probadas en vivo (necesitan permiso de captura).

## 9. Cómo comprobarlo con la cámara (lo hace el propietario)

1. Abrir Motive y añadir la cámara como fuente (macOS pedirá permiso de
   cámara la primera vez; eso solo puede aceptarlo el propietario).
2. Seleccionar la capa de la cámara → inspector → **Fondo virtual** → activar.
   Debe aparecer la playa detrás en uno o dos segundos (carga del modelo).
3. Mover la cabeza y las manos. Si el borde va por detrás del movimiento,
   elegir «Rápida»; si se come pelo u hombros, «Precisa» o subir «Ajuste del
   borde»; si el borde es duro, subir «Suavizado del borde».
4. Probar «Desenfocar», un color, «Sin fondo» y «Usar mi imagen o vídeo…».
5. Con una tela verde: «Con pantalla verde» → «Detectar color». Si quedan
   restos, subir Similitud; si el sujeto se tiñe de verde, subir Reducción de
   derrame.
6. Mover, redimensionar y ocultar la capa: el fondo debe ir con ella.
7. Guardar el proyecto, cerrar y abrir: el fondo debe volver igual.
8. Por CLI, `virtual_background` con el `source_id` de la cámara devuelve en
   `runtime.keyer.segmentation` los contadores reales (ms por inferencia,
   máscaras por segundo, edad de la máscara) para comparar con §7.

## 10. Archivos compartidos tocados

Ediciones pequeñas y aditivas:

- `build.rs`: +2 frameworks (`Vision`, `CoreVideo`).
- `native/video-filters.inc`: registra los dos ids, incluye
  `virtual-background.inc`, añade su estado a `motive_video_filter_state`.
- `src/engine.rs`: +2 líneas (módulo `engine_probe.rs`).
- `src/core.rs`: 3 líneas (rango de versiones del proyecto vía
  `filters::LATEST_PROJECT_VERSION` y `filters::required_version`).
- `src/filters/mod.rs`, `protocol.rs`, `production.rs`: tipos nuevos, esquema,
  despacho de los comandos y resumen en `status`.
- `src/ui/studio/filters.rs`: paneles de los dos tipos nuevos en «Filtros»,
  campo `virtual_background` en `FiltersUi`, una llamada de sincronización.
- `src/ui/studio/panels.rs`: 1 línea (la sección en el inspector de capa).

No se tocaron `src/control.rs`, `native/engine.m`, `src/ui/studio/mod.rs`,
`docs/decisions.md`, `docs/plan.md` ni `README.md`. `.deps` es un enlace
simbólico ignorado y no está en el índice.
