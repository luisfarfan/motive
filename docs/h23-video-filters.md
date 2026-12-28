# H23 · Filtros de vídeo en fuentes visuales

Rama `claude/feat-video-filters-e1791b`. Cada fuente visual tiene una cadena
ordenada y tipada de filtros que se controla igual desde la UI, la CLI y MCP,
se guarda en el proyecto y se aplica en libobs 33.0.1. Este documento recoge el
inventario, las decisiones no obvias, la evidencia real y lo que no se pudo
verificar. Los medios quedan en `var/evidence/` (ignorado), no en el repositorio.

## 1. Inventario frente al OBS fijado

`.deps/OBS.app/Contents/PlugIns/obs-filters.plugin` (33.0.1) registra estos
filtros de vídeo. Motive expone un tipo por fila y siempre la versión más nueva.

| Tipo de Motive (`kind`) | Id de OBS | Estado |
| --- | --- | --- |
| `chroma_key` | `chroma_key_filter_v2` | expuesto, verificado |
| `color_key` | `color_key_filter_v2` | expuesto, verificado |
| `luma_key` | `luma_key_filter_v2` | expuesto, verificado |
| `crop` | `crop_filter` | expuesto, verificado (recorte y relleno) |
| `color_correction` | `color_filter_v2` | expuesto, verificado |
| `lut` | `clut_filter` | expuesto, verificado (7 LUT incluidos, PNG y `.cube` importados) |
| `image_mask` | `mask_filter_v2` | expuesto, verificado (5 modos) |
| `sharpen` | `sharpness_filter_v2` | expuesto, verificado |
| `scroll` | `scroll_filter` | expuesto, verificado |
| `scale` | `scale_filter` | expuesto, verificado |
| `render_delay` | `gpu_delay` | expuesto, verificado en una grabación |
| `blur` | `motive_blur_filter` | propio de Motive, verificado |
| — | `hdr_tonemap_filter`, `sdr_on_hdr_filter` | no expuestos: el lienzo de Motive es SDR Rec. 709 y no hay fuentes HDR que verificar |
| — | `async_delay_filter` | no expuesto: retrasa vídeo asíncrono junto con su audio; `gpu_delay` cubre el retardo de imagen sin tocar el audio |

OBS no trae desenfoque. `blur` es un filtro de efecto propio y pequeño
(`native/video-filters.inc`): gaussiano separable en dos pasadas con su propio
`texrender`, radio 0–64 px. Se comprobó en Metal sobre contenido real (§5).

## 2. Modelo y protocolo

`src/filters/mod.rs` define el modelo; no existe ninguna ruta que acepte un
nombre de plugin de OBS ni ajustes OBS en bruto (regla de `docs/h11-comparison.md`).

- `VisualSource.filters: Vec<Filter>`, con `Filter { id, enabled, settings }`.
  `id` es `filter-N`, único en el proyecto y estable ante reordenaciones.
- `FilterSettings` es un enum etiquetado por `kind` con `deny_unknown_fields`:
  cada tipo tiene sus campos y sus límites numéricos (`filters::limits`),
  validados en Rust antes de llegar a libobs. El tipo de un filtro no cambia
  con `update_video_filter` (`FILTER_KIND_IMMUTABLE`).
- Hasta 8 filtros por fuente (`FILTER_LIMIT`). El índice 0 se aplica primero.

Operaciones (CLI por socket y una herramienta MCP por cada una):

| `op` | Efecto |
| --- | --- |
| `video_filter_capabilities` | tipos, disponibilidad real en libobs, esquema, valores por defecto, LUT incluidos |
| `video_filters` | cadena de una fuente más su estado nativo |
| `add_video_filter` | añade al final con los valores por defecto del tipo |
| `update_video_filter` | sustituye los ajustes tipados de un filtro |
| `set_video_filter_enabled` | activa o desactiva sin perder su sitio |
| `move_video_filter` | mueve a un índice |
| `remove_video_filter` | quita |

Las ediciones devuelven `source_id`, `filter_id` y la cadena resultante.
`status.video_filters` informa `project_version`, `max_per_source` y `runtime`
(tipos registrados y, por fuente, tamaño base, tamaño filtrado, filtros
adjuntos con su `native_type` e índice nativo, y si hay monitor de fotogramas).

Límites principales: similitud, suavidad y derrame 1–1000; opacidad 0–1;
contraste −4…4; brillo −1…1; gamma −1…1 en las claves y −3…3 en corrección de
color; saturación −1…5; tono ±180°; bordes de recorte ±4096 px; tamaño de
recorte 0–8192; velocidad de desplazamiento ±500 px/s; tamaño de escala
16–4096; relación de aspecto 1–100; retardo 0–500 ms; radio de desenfoque 0–64.

Códigos de rechazo observados en ejecución: `INVALID_ARGUMENT` (tipo
desconocido o ajustes en bruto), `INVALID_FILTER_SETTINGS`,
`FILTER_KIND_IMMUTABLE`, `INVALID_ASSET_ID`, `FILTER_UNAVAILABLE`,
`SOURCE_UNAVAILABLE`, `INVALID_FILTER_INDEX`, `FILTER_LIMIT`, `ASSET_IN_USE`.

## 3. Decisiones no obvias

1. **Nombres con `video_filter`.** La rama de audio añade filtros de audio; los
   `op` llevan el prefijo para no chocar al fusionar.
2. **Orden.** El índice 0 de Motive es el primer filtro que ve la imagen. En
   libobs el índice 0 del array es el que se dibuja el último, así que el
   puente invierte el orden; `native_index` lo deja a la vista.
3. **Ediciones durante la grabación o la emisión.** Todas las operaciones de
   filtros se admiten con salidas activas; solo se rechazan con el cierre en
   curso. Usan una ruta nativa ligera (`motive_sync_source_filters`) que no
   reconstruye la escena ni toca los codificadores. Verificado en §5.
4. **Preparar y confirmar.** El puente crea y configura todos los filtros de la
   cadena antes de adjuntar ninguno; si uno falla no cambia nada y el grafo de
   Rust se conserva. `motive_sync_graph` vuelve a aplicar la cadena cuando las
   fuentes se reconstruyen.
5. **`obs-filters` se carga bajo demanda** desde `native/video-filters.inc`, y
   solo si `crop_filter` aún no está registrado. `native/engine.m` no cambia.
   La rama de audio carga el mismo módulo con su propia guarda (`gain_filter`):
   gana quien llegue primero y ambas guardas deben sobrevivir a la fusión.
6. **Lista cerrada en C.** Además de la validación en Rust, el puente solo crea
   los doce ids de la tabla del §1.
7. **LUT.** La fuente es un enum cerrado: uno de los siete PNG incluidos en el
   módulo o un recurso del almacén (`src/overlays/assets.rs`). Un `.cube` se
   importa como recurso `lut` nuevo: se analiza, se limita (1D hasta 65536
   entradas, 3D hasta 65³) y se reescribe en forma canónica
   (`src/overlays/assets/lut.rs`); OBS nunca lee el archivo original. Un LUT en
   PNG debe ser una imagen de 512 × 512.
8. **Máscara.** La imagen es siempre un recurso del almacén. Un recurso usado
   por un filtro no se puede eliminar (`ASSET_IN_USE`).
9. **Escala «lienzo».** El tamaño del lienzo se resuelve en Rust al aplicar la
   cadena; no se pasa el modo de OBS que depende del lienzo global.
10. **Recorte ±4096.** OBS admite ±8192; el límite menor mantiene una captura 5K
    con relleno por debajo de las texturas de 16384 px de Metal.
11. **`render_delay` de 0 a 500 ms**, como OBS. `async_delay_filter` no se expone.
12. **HDR.** Sin lienzo ni fuentes HDR no hay nada que verificar; no se expone.
13. **Versión de proyecto.** El esquema pasa a 7 únicamente cuando alguna fuente
    tiene filtros; sin filtros el archivo conserva la versión que ya tenía y los
    proyectos antiguos cargan igual. Si otra rama reclama también la 7, hay que
    renumerar al fusionar (`filters::PROJECT_VERSION` y `schema_version` en
    `src/core.rs`).
14. **Monitor de cámara.** `motive_frame_watch` es un filtro asíncrono privado
    de las fuentes de cámara. Comparte el array de filtros con los de efecto,
    pero libobs los recorre por separado (`filter_async_video` salta los de
    efecto y el dibujado atraviesa los asíncronos), así que conviven. El puente
    nunca lo quita ni lo cuenta en la cadena del usuario; `frame_monitor` lo
    informa.
15. **Colores en la UI.** El selector del Kit es un popover y el inspector de
    capa ya lo es; para no anidarlos, el editor de color va en línea sobre
    `ColorPickerState`: muestra, hexadecimal, tono/saturación/luminosidad y
    muestras rápidas.
16. **Gancho de inspección visual.** Solo en compilaciones de depuración,
    `MOTIVE_UI_FILTERS` abre el inspector de la primera capa en el primer
    fotograma, con los filtros indicados añadidos por los mismos comandos
    tipados. Existe porque una ventana lanzada sin sesión interactiva solo pinta
    sus primeros fotogramas y el proyecto no usa eventos de entrada sintéticos.
    Las compilaciones de publicación lo ignoran. Está en una única función
    (`inspect_on_launch`, `src/ui/studio/filters.rs`) por si se prefiere quitarlo.
17. **Paquete portable.** `obs-filters` se añade a `PLUGINS`
    (`scripts/portable_support.py`). El módulo solo enlaza `libobs` y
    `libSystem`, así que el cierre de frameworks no cambia. El paquete no se
    reconstruyó aquí (§6).

## 4. UI

Sección «Filtros» en «Propiedades de capa» (`src/ui/studio/filters.rs`):

- lista de la cadena con interruptor de activación, mover antes/después,
  quitar y selección para desplegar los ajustes;
- «Añadir filtro» con los doce tipos; se desactiva el que libobs no registre y
  todo el menú al llegar a ocho;
- por filtro: deslizadores para los valores numéricos (envío en vivo limitado
  a uno cada 70 ms y siempre el valor final), editores de color en línea,
  botones para modos, interruptores para opciones y, en LUT y máscara, la lista
  de recursos válidos más «Importar…» (selector de archivos → bandeja privada →
  importación saneada → se asigna al filtro al terminar).

La UI no valida por su cuenta: construye el `FilterSettings` tipado y envía el
mismo comando que la CLI; un rechazo del núcleo se muestra y el control vuelve
al valor guardado. Los deslizadores de píxeles se acotan al tamaño de la fuente
para que sean utilizables; los límites completos siguen disponibles por CLI/MCP.
La importación de archivos necesita las salidas detenidas (regla existente de
`import_asset`); asignar un recurso ya importado funciona durante la grabación.

## 5. Evidencia real

### Núcleo, libobs y grabación

`scripts/verify_h23_video_filters.py` arranca su propia instancia desde este
checkout (datos y socket en `var/`, comprueba el pid del par del socket), usa
solo contenido propio (una carta PNG generada, una máscara, un `.cube`, un
vídeo generado) y cierra únicamente el proceso que inició.

Ejecución `var/evidence/h23-run7`, binario del commit `9796322`: **PASS, 47
comprobaciones, 0 fallos**, salida 0 del proceso, socket retirado, ningún
`TIMEOUT`. (`h23-run6`, sobre el commit anterior del núcleo, dio el mismo
resultado; los commits posteriores a `9796322` solo tocan la UI, los scripts de
captura y este documento.) Cada filtro se compara con el fotograma sin filtrar
de la misma fuente (`snapshot` del programa, 960 × 540).

| Filtro | Resultado medido |
| --- | --- |
| Clave de croma | el verde (0,255,1) deja ver el fondo magenta; sujeto y azul intactos |
| Clave de color | azul → fondo; con color propio, naranja → fondo |
| Clave de luminancia | gris 31 → fondo; gris 224 intacto |
| Recorte | relativo 640 × 270, absoluto 320 × 270, relleno 1280 × 540 |
| Corrección de color | saturación −1 → grises; tono 180° rojo → (0,213,212); multiplicar rojo: blanco → (255,0,0); opacidad 0,5 |
| LUT incluidos | los siete, cada uno con su efecto; `original` no cambia nada |
| LUT importados | PNG 512 × 512 (inversión) y `.cube` 17³ (rojo ↔ azul); intensidad 0,5 |
| Máscara / mezcla | alfa, multiplicar, sumar y restar con media imagen blanca y media negra |
| Enfocar | detalle: mín/máx 75/184 → 0/255 |
| Desenfoque | desviación del detalle 27,61 → 0,0 (radio 16) y 13,27 (radio 3) |
| Escala | 480 × 540 con bandas laterales; 96 × 54 remuestrea; aspecto 1:1; lienzo sin cambio |
| Desplazamiento | la imagen se mueve entre capturas, se detiene a velocidad 0; límite 320 × 270 |
| Retardo de render | 500 ms a 30 FPS: desfase medido 51,3 px frente a 55 esperados, en el MKV |

También verificado en esa ejecución:

- el orden cambia el resultado (recorte→escala 320 × 270, escala→recorte
  160 × 270) y `native_index` lo refleja; un filtro desactivado conserva su
  sitio y deja de afectar (diferencia 0,0);
- ocho comandos inválidos se rechazan sin tocar la cadena;
- el proyecto guarda versión 7 con filtros (4 sin ellos) y al cargarlo la
  imagen filtrada es idéntica (diferencia 0,0);
- una sincronización completa de la escena mantiene la cadena adjunta;
- los filtros funcionan sobre un vídeo importado, que es una fuente asíncrona;
- **edición durante la grabación**: MKV H.264 960 × 540 de 184 fotogramas en un
  único flujo continuo; el retardo y una corrección de color añadidos a mitad
  cambian solo los fotogramas posteriores. Las 148 ediciones de filtros de la
  ejecución tardaron 6 ms de mediana (máximo 0,12 s).

### UI

`scripts/observe_h23_filters_ui.py` lanza una instancia propia por caso con
`MOTIVE_UI_FILTERS` y captura solo la ventana de ese proceso
(`screencapture -l`). Ejecución `var/evidence/h23-ui-6`: 15 capturas (cadena
vacía con el menú de añadir, los doce tipos, recorte absoluto y una cadena de
tres). Revisadas una a una: cada panel muestra sus controles con los valores
guardados y sin desbordes en el popover de 420 px. Con el binario final,
`h23-ui-8` repite tres paneles: dos son idénticos píxel a píxel y el tercero
solo añade el aviso de formularios que provoca una importación por CLI.

Lo que estas capturas **no** prueban son los gestos: arrastrar un deslizador,
pulsar un botón o usar el selector de archivos no se ejercitaron, porque la
pantalla estaba bloqueada y el proyecto no usa entrada sintética. Los mismos
comandos que emiten esos controles sí están verificados por socket.

### Pruebas automáticas

`RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked`: **152 pruebas, 0 fallos** (137
antes de esta rama). Las quince nuevas cubren validación de cada tipo en ambos
extremos de sus límites, rechazo de ids de plugin, rutas y ajustes en bruto,
orden y movimiento con ids estables, límite de ocho, cadenas falsificadas,
traducción a los ajustes de libobs, persistencia y versión de proyecto
(incluida la carga de proyectos anteriores), el esquema de las herramientas, la
disponibilidad nativa, el saneado de `.cube` y, para la UI, que cada deslizador
y cada color edita un campo real y que los dos extremos de cada deslizador son
valores que el núcleo acepta.

## 6. No verificado

- Gestos reales en la UI (arrastre, clics, selector de archivos, importación
  desde el panel). Pendiente de una persona con la sesión desbloqueada.
- Fuente de cámara con filtros y monitor de fotogramas a la vez: necesita
  permiso de cámara. La convivencia se razona en el código (§3.14) y se probó
  una fuente asíncrona sin monitor (vídeo importado).
- Capturas de pantalla, ventana o aplicación con filtros: necesitan permiso de
  grabación de pantalla.
- Fuentes o lienzo HDR.
- El paquete portable con `obs-filters`: no se construyó (sin compilaciones de
  publicación en esta tarea). Quien lo construya debe revisar que los avisos de
  terceros cubren lo que el módulo oficial enlaza estáticamente (RNNoise y
  SpeexDSP, que usan los filtros de audio).
- Emisión en directo con filtros: solo se grabó a archivo.

## 7. Semántica de OBS observada

- libobs mezcla en luz lineal: opacidad 0,5 de verde sobre magenta da gris 187
  en sRGB, no 128.
- Enfocar solo cambia píxeles cuyos vecinos difieren entre sí; no afecta a un
  borde duro entre dos zonas planas. Hace falta contenido con textura.
- La escala como último filtro no remuestrea de forma destructiva: declara un
  tamaño y un muestreo nuevos. Las capas de Motive encajan ese tamaño dentro de
  su caja, de modo que un cambio de aspecto se ve como bandas, y un filtro
  posterior trabaja a la resolución declarada.
- El primer filtro de cada tipo compila su efecto: el primer LUT tardó entre
  0,7 y 1,4 s en verse.
- `gpu_delay` deja la fuente en negro mientras se llena la cola (≈0,5 s a 500 ms).
- El LUT `black_and_white` es un blanco y negro con filtro rojo: los grises no
  cambian.

## 8. Archivos compartidos tocados

Todo aditivo:

- `src/core.rs`: `mod filters`, variante sin etiqueta `Command::Filter`,
  despacho a `apply_filter`, `filters_native_graph` en `native_graph`,
  `schema_version`, rango de versiones en `validate_project_video`,
  `video_filters` en `status`, `filters: vec![]` en literales de `VisualSource`.
- `src/control.rs`: consultas y `extend(tools())`.
- `src/ui/studio/mod.rs`: `mod filters;`, campo `filters_ui` y su valor inicial.
- `src/ui/studio/panels.rs` y `workspace.rs`: una línea cada uno.
- `src/scene.rs`, `src/engine.rs`, `src/overlays/assets.rs`,
  `src/overlays/production.rs`, `src/creator_packs.rs`,
  `src/ui/studio/creative/library.rs`, `native/graph.inc`,
  `scripts/portable_support.py`: cambios pequeños.
- `native/engine.m`, `Cargo.toml`, `Cargo.lock`, `docs/decisions.md`,
  `docs/plan.md` y `README.md` no se tocaron.

`Command::Filter` es una variante `#[serde(untagged)]`; sus `op` no coinciden
con los de ninguna otra rama conocida.

## 9. Seguimientos (fuera de este alcance)

- El sondeo de dispositivos de 1 s en el hilo principal (`Studio::new` →
  `Engine::devices` → estado de permisos de AVFoundation) puede bloquear el
  núcleo varios segundos con la máquina cargada y provocar `TIMEOUT` en el
  socket. Diagnosticado con `sample` sin ningún filtro en uso; ya existía.
- El inspector de capa limita su alto a 540 px y antepone cuatro botones de
  capa: los ajustes de un filtro largo quedan bajo el pliegue y hay que
  desplazarse. Reordenar ese panel es una decisión de diseño aparte.
