# H23 · Procesamiento de audio en el mezclador

Rama `claude/feat-audio-processing-2e9722`. Este documento es la única fuente de
decisiones de esta área; no se añadió nada a `docs/decisions.md`, `docs/plan.md`
ni `README.md`.

## 1. Qué ofrece OBS Studio 33 en audio y qué trae el OBS fijado

Inventario hecho sobre el código y los binarios fijados en `.deps/`
(`obs-studio-33.0.1` y `OBS.app`), no sobre memoria.

| Capacidad de OBS 33 | Dónde vive en OBS | En el `.deps` fijado | En Motive tras H23 |
| --- | --- | --- | --- |
| Ganancia (`gain_filter`) | `obs-filters` | sí | sí |
| EQ de 3 bandas (`basic_eq_filter`, cruces en 800 Hz y 5 kHz) | `obs-filters` | sí | sí |
| Invertir polaridad (`invert_polarity_filter`) | `obs-filters` | sí | sí |
| Limitador (`limiter_filter`) | `obs-filters` | sí | sí |
| Puerta de ruido (`noise_gate_filter`) | `obs-filters` | sí | sí |
| Compresor con sidechain/ducking (`compressor_filter`) | `obs-filters` | sí | sí |
| Expansor (`expander_filter`) | `obs-filters` | sí | sí |
| Supresión de ruido (`noise_suppress_filter`, `_v2`) | `obs-filters` | sí, con **RNNoise y Speex** compilados (`rnnoise_create` exportado, cadenas `NoiseSuppress.Method.RNNoise`/`.Speex`); sin NVIDIA | sí, RNNoise y Speex |
| Compresor ascendente (`upward_compressor_filter`) | `obs-filters` | sí | no (fuera de alcance) |
| Retardo de vídeo/audio como filtro (`async_delay_filter`) | `obs-filters` | sí | no; se usa el sync offset de la fuente |
| VST 2.x (`obs-vst`) | plugin aparte | presente en OBS.app | **no**: cargaría código arbitrario |
| NVIDIA Noise Removal / Room Echo | `obs-filters` con SDK NVIDIA | no existe en Mac | no |
| Sync offset por fuente | `obs_source_set_sync_offset` | sí | sí, 0…20 000 ms |
| Mono (downmix) | `OBS_SOURCE_FLAG_FORCE_MONO` | sí | sí |
| Balance (ley del seno) | `obs_source_set_balance_value` | sí | sí |
| Monitorización: apagada / solo monitor / monitor y salida | `obs_source_set_monitoring_type` | en este libobs la API pública es un booleano (`obs_source_set_monitoring_enabled`); `set_monitoring_type` está obsoleta y equivale a «monitor y salida» | sí, los tres modos (ver decisión 6) |
| Dispositivo de monitorización | `obs_set_audio_monitoring_device`, `obs_enum_audio_monitoring_devices` (CoreAudio AudioQueue) | sí | sí |
| 6 pistas de audio por fuente | `obs_source_set_audio_mixers` | sí | sí la máscara; las salidas siguen codificando la pista 1 (decisión 8) |
| Ducking de Windows, «audio de escritorio» global | Windows / ajustes de OBS | no aplica | no |
| Limitador o filtros en el bus maestro | **no existe**: en libobs los filtros de audio son por fuente | — | no (decisión 7) |
| Medidor de reducción de ganancia | OBS no lo expone en ningún filtro | — | sí, medido por Motive (sección 4) |

Motive no cargaba `obs-filters` antes de H23. Ahora el mezclador lo carga al
arrancar solo si `gain_filter` aún no está registrado, de modo que si otra rama
lo añade a la lista de módulos de `native/engine.m` no se carga dos veces.

## 2. Alcance elegido

Construido y alcanzable desde núcleo, CLI, MCP y UI:

- Cadena de filtros tipada por entrada del mezclador, hasta 8 filtros, con
  orden, activar/bypass, edición y borrado: supresión de ruido, puerta,
  compresor (con ducking desde otra entrada), limitador, expansor, ganancia,
  EQ de 3 bandas e invertir polaridad.
- Sync offset, mono, balance, máscara de pistas y monitorización por entrada;
  dispositivo de monitorización global.
- Medición antes y después de cada filtro y reducción de ganancia.
- Persistencia en mezclador v3 que sigue cargando v1 y v2.
- Fixture nuevo `pulse` (1 kHz, −12 dBFS, 1 s sí / 1 s no) para poder medir
  ducking, transitorios, polaridad y sincronía sin micrófono.

Fuera de alcance, a propósito: VST, compresor ascendente, filtro de retardo,
limitador maestro, codificar más de una pista (eso es de la rama de formatos),
offsets negativos.

## 3. Protocolo

Los mismos nombres sirven como `op` en CLI (`motive ctl '{"op":…}'`) y como
herramienta MCP. Todos los campos son obligatorios y no se admite ningún campo
extra, como en el resto del protocolo.

| Comando | Campos | Notas |
| --- | --- | --- |
| `add_audio_filter` | `input_id`, `filter` | devuelve un id `filter-N` que no se reutiliza |
| `update_audio_filter` | `input_id`, `filter_id`, `filter` | mismo `kind` (si no, `AUDIO_FILTER_KIND_MISMATCH`); conserva id y posición |
| `remove_audio_filter` | `input_id`, `filter_id` | marcado destructivo en MCP |
| `move_audio_filter` | `input_id`, `filter_id`, `position` | posición 0 = primero en procesar |
| `set_audio_filter_enabled` | `input_id`, `filter_id`, `enabled` | bypass sin perder ajustes |
| `set_audio_sync_offset` | `input_id`, `offset_ms` | 0…20 000 |
| `set_audio_mono` | `input_id`, `mono` | |
| `set_audio_balance` | `input_id`, `balance` | 0 izquierda, 0.5 centro, 1 derecha |
| `set_audio_monitoring` | `input_id`, `monitoring` | `off`, `monitor_only`, `monitor_and_output` |
| `set_audio_tracks` | `input_id`, `tracks` | lista ordenada de 1…6, puede ser vacía |
| `set_audio_monitoring_device` | `device_id` | `null` = salida predeterminada del sistema; un id debe estar en el inventario |
| `audio_monitoring_devices` | — | consulta; única operación que enumera dispositivos |

`filter` es un objeto etiquetado por `kind` con estos campos y límites, todos
validados en Rust (`src/audio_processing.rs`) antes de tocar libobs:

| `kind` | Campos |
| --- | --- |
| `noise_suppression` | `method` (`rnnoise`/`speex`), `suppress_level_db` −60…0 (solo afecta a Speex) |
| `noise_gate` | `open_threshold_db`, `close_threshold_db` −96…0 (cierre ≤ apertura), `attack_ms`, `hold_ms`, `release_ms` 0…10 000 |
| `compressor` | `ratio` 1…32, `threshold_db` −60…0, `attack_ms` 1…500, `release_ms` 1…1000, `output_gain_db` −32…32, `sidechain_input_id` (id de otra entrada o `null`) |
| `limiter` | `threshold_db` −60…0, `release_ms` 1…1000 |
| `expander` | `ratio` 1…20, `threshold_db` −60…0, `attack_ms` 1…100, `release_ms` 1…1000, `output_gain_db` −32…32, `detector` (`rms`/`peak`) |
| `gain` | `gain_db` −30…30 |
| `three_band_eq` | `low_db`, `mid_db`, `high_db` −20…20 |
| `invert_polarity` | — |

No existe ningún camino por el que CLI o MCP nombren un plugin de OBS o pasen
ajustes en crudo: el `kind` es un enum cerrado, las claves de OBS solo se
escriben en una función privada (`native_settings`) y el lado nativo vuelve a
resolver el tipo contra una tabla cerrada (`audio_filter_table`) y copia
únicamente las claves de esa tabla. `gain_filter`, `vst_filter` o un objeto
`settings` se rechazan con `INVALID_ARGUMENT` (comprobado en la app real,
sección 6).

## 4. Dónde mide cada medidor

Camino de una entrada en libobs (`obs-source.c`), y por tanto en Motive:

```
remuestreo → balance → mono → FILTROS → sync offset → fader → mute → pistas
```

`audio_mixer` y `status` lo dicen en `signal_path` y `meter_points`:

| Medidor | Punto |
| --- | --- |
| `levels.input_peak_dbfs` | después de los filtros, antes del fader |
| `levels.peak_dbfs`, `levels.rms_dbfs` | después de filtros y fader, antes de mute |
| `processing.filters[].input_*` | bloque que entra en ese filtro (ya con balance y mono) |
| `processing.filters[].output_*` | bloque que sale de ese filtro |
| `processing.filters[].gain_reduction_db` | `rms entrada + output_gain − rms salida`, canal más alto; solo compresor, limitador, expansor y puerta (`null` en el resto); `120` = salida en silencio digital |
| `mix` | pista 1, después de fader y mute, antes de recortar |

Las cadenas `meter_point` y `mix_meter_point` de H10/H13 no cambian de valor
(`scripts/plan_h13_native_audio.py` las comprueba); lo que cambia es que ahora
los filtros quedan antes de ese punto, y eso se declara en `meter_points`.

OBS no expone la reducción de ganancia de sus filtros. Motive intercala un
filtro propio de paso (`motive_audio_probe`, no modifica el audio) antes del
primer filtro y después de cada uno; cada sonda mide pico y RMS del último
bloque. La reducción es por tanto una medida real de entrada contra salida, no
un valor calculado a partir de los ajustes.

## 5. Decisiones

1. **Entradas públicas con el id como nombre.** El compresor de OBS busca su
   señal clave con `obs_get_source_by_name`, que solo ve fuentes públicas. Las
   entradas del mezclador pasan de privadas a públicas y se llaman como su id
   (`audio-N`). Ninguna otra parte de Motive enumera fuentes públicas.
2. **Ducking.** La clave es la otra entrada después de sus filtros y antes de
   su fader. Una clave silenciada no atenúa (así se comporta OBS). Una entrada
   no puede ser su propia clave (`AUDIO_SIDECHAIN_SELF`) y la clave debe existir
   (`AUDIO_SIDECHAIN_NOT_FOUND`). Al quitar una entrada, los compresores que la
   usaban quedan sin clave en vez de rechazar el borrado: rechazarlo rompería
   `select_audio`, que sustituye entradas.
3. **OBS no vuelve a resolver la clave** si el nombre no cambia. Tras
   reconectar o renombrar una entrada, Motive fuerza `none → nombre` para que
   el compresor se enganche a la fuente nueva.
4. **Sync offset solo positivo, 0…20 000 ms.** libobs acepta negativos, pero
   con el búfer fijo de mezcla un adelanto real no está demostrado; se ampliará
   solo con evidencia.
5. **Ids de filtro `filter-N` que no se reutilizan**; el contador se guarda.
   Así un `update` tardío nunca cae sobre un filtro distinto.
6. **«Solo monitor» = monitorización activada + ninguna pista.** Es lo que
   permite la API pública de este libobs. Si el dispositivo elegido no está,
   la monitorización se desactiva; nunca se cae a otro dispositivo.
7. **Sin limitador maestro.** libobs no tiene filtros sobre una mezcla de
   salida. Fingirlo (por ejemplo, un limitador por entrada) no protege la suma.
   `status` lo declara: `master_limiter: "unavailable: …"`.
8. **Pistas.** La máscara 1…6 se aplica en el mezclador y se persiste. Las
   salidas siguen codificando solo la pista 1 y los medidores de mezcla miden
   la pista 1; `status.tracks` lo dice (`encoded_by_outputs: [1]`). El muxer y
   `src/output.rs` no se tocan: es terreno de la rama de formatos.
9. **Todo se puede cambiar en directo**, también durante una grabación. Un
   cambio de estructura (añadir, quitar, mover) desengancha y reengancha la
   cadena; durante unos milisegundos la entrada pasa con cadena parcial.
10. **Una cadena que no se puede construir no tumba el mezclador.** Se informa
    por entrada (`processing.applied: false`), y el comando que la provocó
    falla con su código y deshace el cambio en el almacén.
11. **Versión del almacén.** Un documento v1 o v2 se guarda igual que antes
    mientras no use nada nuevo. El primer cambio de procesamiento, el
    dispositivo de monitorización o una entrada `pulse` lo suben a v3. Un
    documento que diga v1/v2 pero traiga contenido de v3 se rechaza.
12. **UI con pasos en vez de deslizadores.** Cada parámetro tiene −−/−/+/++
    con el paso y los límites del catálogo; es exacto, accesible por teclado y
    no dependía de un componente nuevo en `src/ui/studio/mod.rs`.
13. **La enumeración de dispositivos de salida es explícita** (botón o
    `audio_monitoring_devices`), no parte de cada `status`.
14. **El sync offset se aplica desde el hilo de audio con un sesgo de 1 ns.**
    libobs solo recoloca el audio en su búfer cuando el offset *anterior* era
    distinto de cero (`last_sync_offset` en `obs-source.c`): un cambio en vivo
    desde 0 se ignora hasta que la fuente reinicia su temporización. La primera
    medición lo mostró (el pulso se movió 0 ms con 500 ms pedidos). Motive
    guarda el offset deseado, arma la fuente con 1 ns, deja pasar un paquete y
    entonces fija el valor; el offset nativo nunca vuelve a ser 0, así que
    cualquier cambio posterior se recoloca. 1 ns es 20 000 veces menos que una
    muestra. `processing.sync_offset_ns` informa del valor que libobs usa.
15. **Todos los campos de un filtro son obligatorios**, también
    `sidechain_input_id` (`null` = sin clave), igual que el resto del
    protocolo. Un compresor sin ese campo se rechaza con `INVALID_ARGUMENT`.

## 6. Evidencia medida

`scripts/verify_h23_audio.py` arranca el build de desarrollo de este checkout
(datos y socket dentro del worktree, comprobando que el pid que responde es el
que lanzó), lo maneja solo por su socket, graba un MKV corto por caso desde los
fixtures internos y mide la pista AAC con `ffmpeg … -af atrim,astats`; para
separar tonos usa una proyección por ventanas de 100 ms sobre el PCM que
decodifica `ffmpeg`. Al final detiene únicamente el proceso que lanzó. No usa
micrófono, audio del sistema ni monitorización: nada suena por un dispositivo.

Fixtures: tono 440 Hz a −24,00 dBFS de pico (−27,01 dBFS RMS); pulso 1 kHz a
−12 dBFS, 1 s sí / 1 s no. Fader a 0 dB en todos los casos. La pista es AAC a
160 kbps: los picos llevan el rizado del códec (≈ ±0,25 dB), el RMS es la cifra
fina. Ventana medida: del segundo 1,0 al final menos 0,8 s.

Informe completo de la última ejecución (JSON con cada caso, sondas y
ventanas) y su salida de consola, versionados:
`docs/evidence/h23/h23-audio-report.json` y `docs/evidence/h23/verify-run.txt`.
Las grabaciones quedan en `var/recordings/` (no versionado). El script se
ejecutó completo cuatro veces mientras se corregía; las cifras entre
ejecuciones difieren como mucho en 0,02 dB de RMS.

### Niveles y orden de la cadena

| Caso | Cadena | Esperado RMS | Medido RMS / pico (canal L) |
| --- | --- | --- | --- |
| referencia | — | −27,01 | −27,01 / −23,97 |
| ganancia | gain +12 | −15,01 | −15,01 / −11,97 |
| sin limitador | gain +20 | −7,01 | −7,02 / −3,83 |
| **limitador** | gain +20 → limiter −10 | −13,01 (pico −10) | **−13,01 / −9,75** |
| orden inverso | limiter −10 → gain +20 | −7,01 | −7,02 / −3,88 |
| bypass | gain +12 desactivado | −27,01 | −27,02 / −23,96 |

El limitador mantiene el pico en su techo: con −4 dBFS de entrada y techo en
−10 dBFS, el RMS grabado corresponde a una senoidal de −10,00 dBFS de pico y
el pico decodificado es −9,75 dBFS (0,25 dB de rizado AAC, del mismo orden que
en los casos sin limitador). La sonda nativa, antes del códec, da −9,99999 dBFS de
pico a la salida del limitador y 5,97 dB de reducción (6,00 teóricos). Con el
pulso (+10 dB → −2 dBFS contra techo −8, arranques desde silencio) el pico
máximo en 5 s fue −7,87 dBFS y ninguna muestra superó el techo en más de
0,5 dB.

### Puerta de ruido

| Caso | Umbrales | Medido |
| --- | --- | --- |
| tono por debajo | abre −20 / cierra −26 | silencio digital (`-inf` de pico y RMS); reducción informada 120 |
| tono por encima | abre −30 / cierra −36 | −27,02 RMS, reducción 0,0 |

### Compresor

Umbral −30 dBFS, ataque 1 ms, liberación 1000 ms, sin ganancia de salida.

| Entrada (pico) | Ratio | Reducción teórica | RMS esperado | RMS medido | Reducción en `status` |
| --- | --- | --- | --- | --- | --- |
| −24 dBFS | 4:1 | 4,50 dB | −31,51 | −31,47 | 4,45 dB |
| −12 dBFS | 4:1 | 13,50 dB | −28,51 | −28,47 | 13,45 dB |
| −12 dBFS | 2:1 | 9,00 dB | −24,01 | −23,98 | 8,97 dB |

Entre −24 y −12 dBFS de entrada (12 dB) la salida sube 3,00 dB: pendiente
0,2502 dB/dB, es decir un ratio efectivo de **4,00:1** (3,997) para 4:1 pedido. La
reducción que publica `status` coincide con la medida por `ffmpeg` en la
grabación dentro de 0,05 dB.

### Ducking (sidechain)

Tono con compresor 4:1, umbral −30, liberación 50 ms, clave = entrada de
pulso; el pulso enviado solo a la pista 2 para que la grabación contenga
únicamente el tono.

- 440 Hz con la clave en silencio: −24,00 dBFS; con la clave sonando:
  −37,21 dBFS → **13,21 dB de atenuación** (13,50 teóricos: la clave está 18 dB
  sobre el umbral; la diferencia es el rizado del detector con 50 ms de
  liberación).
- La reducción publicada en `status`, leída 16 veces durante 4 s, alterna
  entre 0,0 dB (clave en silencio) y 13,18 dB (clave sonando).
- El tono está atenuado en el 54 % de las ventanas (la clave suena el 50 %).
- 1 kHz en la pista grabada: como máximo −76,9 dBFS en la peor ejecución
  (−100,6 en la última), es decir, la clave no entra en la pista 1.
- Al quitar la entrada clave, el compresor queda con `sidechain_input_id: null`.

### Expansor, EQ y supresión de ruido

| Caso | Medido RMS | Lectura |
| --- | --- | --- |
| expansor 2:1, umbral −20, detector RMS, tono a −27 RMS | −34,00 | 7 dB bajo el umbral → 7 dB de reducción (`status`: 6,98) |
| mismo expansor con gain +12 (tono a −15 RMS) | −15,01 | sobre el umbral: pasa intacto |
| EQ graves −20 | −25,61 | 440 Hz está junto al cruce de 800 Hz de este EQ simple y el nivel **sube** 1,4 dB (las bandas dejan de cancelarse en fase); es una observación del filtro de OBS, no una predicción |
| EQ tres bandas a −20 | −47,02 | las tres bandas suman la señal original: −20,00 dB exactos (esperado −47,01) |
| EQ agudos −20 | −27,06 | 440 Hz queda lejos de la banda alta: intacto |
| supresión RNNoise sobre el tono | −27,00 | el filtro se crea y procesa; deja pasar un tono puro |
| supresión Speex (−30 dB) sobre el tono | −57,04 | trata el tono estacionario como ruido: 30 dB menos |

La supresión de ruido solo queda demostrada como «el backend carga, procesa y
se nota en el nivel». **No está verificada con voz real.**

### Balance, mono, pistas, polaridad, sincronía

| Caso | Esperado | Medido |
| --- | --- | --- |
| balance 0,0 | L −27,01 · R silencio | L −27,02 · R `-inf` |
| balance 1,0 | L silencio · R −27,01 | L `-inf` · R −27,02 |
| balance 0,25 (ley del seno) | L −27,70 · R −35,35 | L −27,70 · R −35,35 |
| balance 0,0 + mono | −33,03 en ambos (mono va después del balance) | −33,04 en ambos |
| pistas `[2]` | ausente de la grabación (pista 1) | `-inf` |
| invertir polaridad (pulso) | primer semiciclo de cada ráfaga cambia de signo | suma de las 20 primeras muestras: +3,64 y +3,70 → −3,63 y −3,69 |
| sync offset 0 → 500 ms durante la grabación | ráfagas 500 ms más tarde | inicios en 0,170 · 2,170 · 4,170 s y, tras el cambio en 5,04 s, 6,670 · 8,670 · 10,670 s → **500,0 ms** (el cambio cayó dentro de una ráfaga y la partió con 500 ms de silencio: es el hueco esperable al retrasar en vivo) |

### Persistencia en la aplicación real

Cadena gain +20 → limiter −10 → compresor con clave, sync 120 ms, balance 0,4,
pistas `[1, 3]`; `save_audio_mixer`, cierre del proceso, arranque de un proceso
nuevo (mezclador vacío), `load_audio_mixer`:

- `var/audio-mixer.json` tiene `version: 3` y coincide con el almacén en memoria.
- El almacén tras reiniciar es idéntico al guardado.
- La cadena nativa vuelve aplicada (`applied: true`, gain/limiter/compressor),
  máscara de pistas 5 (pistas 1 y 3), offset nativo 120 000 000 ns y el
  limitador midiendo −10,00 dBFS de pico.

### Rechazos comprobados contra la app en marcha

| Intento | Código |
| --- | --- |
| `kind: "gain_filter"` (id de plugin de OBS) | `INVALID_ARGUMENT` |
| filtro con objeto `settings` en crudo | `INVALID_ARGUMENT` |
| `kind: "vst_filter"` con ruta | `INVALID_ARGUMENT` |
| `gain_db: 31` | `INVALID_AUDIO_FILTER` |
| compresor con clave = él mismo | `AUDIO_SIDECHAIN_SELF` |
| dispositivo de monitor inexistente | `AUDIO_MONITORING_DEVICE_UNAVAILABLE` |
| pista 7 | `INVALID_AUDIO_TRACKS` |
| sync offset negativo | `INVALID_AUDIO_SYNC_OFFSET` |

Tras los ocho rechazos la entrada sigue sin `processing` en el almacén.

### Pruebas unitarias

`RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked`: **152 passed, 0 failed** (137
antes de H23). Las 15 nuevas cubren catálogo y valores por defecto, límites, rechazo de nombres de plugin
y ajustes en crudo, operaciones de cadena con ids estables, tope de 8 filtros,
reglas de sidechain, ruteo y petición nativa, claves OBS cerradas, pasos de la
UI, parseo estricto por `parse_command`, esquemas MCP, carga de v1/v2 sin
cambios, migración a v3 con ida y vuelta, rechazo de contenido v3 bajo versión
vieja y validación completa de documentos v3.

## 7. Lo que NO está verificado

- **Supresión de ruido con voz real** (RNNoise y Speex): implementada, creada
  y procesando sobre el tono; su efecto sobre habla y ruido real necesita el
  micrófono del propietario.
- **Monitorización por un dispositivo físico**: implementada (tres modos,
  elección de dispositivo, sin caída a otro dispositivo). No se activó en
  ninguna prueba porque sonaría por los altavoces del propietario. Sí se
  comprobó el inventario (`audio_monitoring_devices` listó 2 salidas) y el
  rechazo de un dispositivo inexistente. «Solo monitor» comparte mecanismo con
  el caso «pistas vacías/otra pista», que sí está medido.
- **Filtros sobre micrófono y audio del sistema (CoreAudio / ScreenCaptureKit)**:
  la cadena se engancha igual que en tono y pulso, pero no se ejecutó con esas
  fuentes (requieren permisos y contenido del propietario). Tampoco se volvió a
  ejecutar `scripts/verify_h10_audio.py` ni los verificadores de audio de
  sistema tras hacer públicas las fuentes.
- **Panel «Filtros» de la UI**: compila y usa exactamente los mismos comandos
  medidos arriba, pero no se inspeccionó visualmente ni se pulsó: Motive no
  tiene herramienta propia para automatizar la ventana y no se usó otra.
- **Sync offset** medido solo a 500 ms y 120 ms; el límite de 20 000 ms está
  dentro del búfer máximo de libobs (≈ 21,3 s) pero no se grabó.
- **Pistas 2…6**: se comprobó que salir de la pista 1 saca la entrada de la
  grabación; nadie codifica todavía las otras pistas.
- **Compresor ascendente, VST, limitador maestro**: no construidos (sección 2).
- Reconexión de una entrada clave en caliente (`disconnect`/`reconnect`): el
  reenganche del sidechain está implementado y no medido.

## 8. Archivos

Nuevos: `src/audio_processing.rs`, `native/audio-processing.inc`,
`src/ui/studio/audio_filters.rs`, `scripts/verify_h23_audio.py`,
`docs/h23-audio.md`.

Propios del área, modificados: `src/audio.rs`, `native/audio-mixer.inc`,
`native/system-audio.inc` (acepta el fixture `pulse`), `src/ui/studio/audio.rs`.

Compartidos, con cambios pequeños y aditivos:

- `src/core.rs`: variante `Command::AudioProcessing` (enum sin etiqueta, como
  `ShowControl`), su consulta y su brazo en `apply`; `audio_mixer_status`
  añade las claves nuevas; `remove_audio` libera el sidechain;
  `restore_audio` reaplica las cadenas.
- `src/control.rs`: `audio_monitoring_devices` en la lista de consultas,
  `remove_audio_filter` en la de destructivas, `extend(processing::tools())`,
  tres descripciones del mezclador puestas al día y `pulse` en el esquema de
  `add_audio_input`.
- `src/engine.rs`: tres funciones nuevas (`audio_processing`,
  `audio_monitoring_devices`, `audio_set_monitoring_device`).

Sin tocar: `native/engine.m`, `src/ui/studio/mod.rs`, `src/output.rs`.

Para repetir la evidencia (con Motive de este checkout cerrado):

```bash
cp .deps/OBS.app/Contents/MacOS/obs-ffmpeg-mux target/debug/ && ln -sfn "$PWD/.deps/OBS.app/Contents/Frameworks" target/Frameworks
```

```bash
PATH=/opt/homebrew/bin:$PATH RUSTUP_TOOLCHAIN=1.99.1 cargo build --locked && python3 scripts/verify_h23_audio.py
```
