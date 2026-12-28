# H24 — Motive no se frena mientras produce (actividad de proceso)

28 de diciembre de 2026. Rama `claude/fix-throttle-44f1b5`, base `9239298` (`main`).
MacBookPro18,1 (M1 Pro), macOS 26.6.2 (25G83), OBS 33.0.1.

## Resultado

**macOS frena a Motive cuando nadie puede verlo: todos sus hilos bajan a prioridad 4.
En `main` eso ya no pasaba con una salida activa ni con una captura que entrega
imagen. Sí pasaba con una captura en escena cuya ventana había desaparecido. Ya no.**

- **El freno, medido:** una instancia oculta y sin nada en marcha tiene todos sus
  hilos en prioridad 4 desde unos 34 s después de ocultarla. `status` pasa de p99
  117 ms a 337 ms.
- **Lo que `main` ya cubría:** cada salida sostiene su propia actividad desde H11, y
  un stream de ScreenCaptureKit que entrega imagen mantiene despierta la app por sí
  solo. Grabación y replay no se frenaron ni ocultos ni con la pantalla bloqueada.
- **El hueco:** una captura de ventana sigue en Program y su ventana se cierra. La
  instancia oculta (en esa corrida, además, con la pantalla bloqueada) se frenó a
  los 15 s: `status` p99 997 ms, máximo 1,4 s, 98 frames retrasados en 2 minutos.
- **Con el cambio, ese mismo caso no se frena:** en el mismo estado, 0 de 36 notas
  en prioridad 4, `status` p99 116 ms, máximo 163 ms, 0 frames retrasados. Con 6
  procesos ocupando CPU: p99 492 → 70 ms, máximo 1103 → 76 ms.
- **Nuevo con una salida activa:** la Mac no entra en reposo por inactividad.
  `pmset` lista `PreventUserIdleSystemSleep` mientras graba o corre el replay y deja
  de listarlo al parar. En `main` no aparece nunca.
- **Sin actividad se libera:** oculta y sin nada en marcha se frena igual que en
  `main` (33 s frente a 34 s).
- **Grabación hecha oculta:** 3909 de 3909 frames decodificados, sin huecos y con 0
  frames retrasados; lo mismo que con la ventana visible (3911 de 3911) y que `main`.
- **No pude bloquear la pantalla.** El estado que produje es la app oculta. La Mac
  se bloqueó sola durante algunas corridas y cada una dice en cuántas notas (§4).

## 1. Qué se entrega

| Archivo | Qué hace |
|---|---|
| `src/process_activity.rs` | Decide el nivel a partir de las salidas y de la salud de las fuentes. Pruebas unitarias |
| `native/process-activity.m` | Sostiene la actividad `NSProcessInfo` del nivel. Empieza la nueva antes de terminar la anterior |
| `src/core.rs` | Una llamada al final de `poll_health` y el campo `process_activity` en `status` |
| `build.rs` | Una línea: compila el archivo nativo nuevo |
| `scripts/measure_h24_process_activity.py` | Arranca una instancia propia, la oculta y mide |
| `scripts/fixtures/h24_app_state.m` | Oculta o consulta una sola app, comprobando pid y ejecutable |

| Nivel (`status.process_activity`) | Cuándo | Qué se le dice a macOS |
|---|---|---|
| `idle` | Nada capturado en escena ni saliendo | Nada: puede frenar la app |
| `capture` | Una captura de ventana, pantalla, aplicación o cámara está en escena | `NSActivityUserInitiatedAllowingIdleSystemSleep \| NSActivityLatencyCritical` |
| `output` | Grabación, stream o replay buffer en marcha | `NSActivityUserInitiated \| NSActivityLatencyCritical`: además impide el reposo por inactividad |

Las opciones están comprobadas contra `NSProcessInfo.h` del SDK instalado:
`NSActivityUserInitiated` incluye `NSActivityIdleSystemSleepDisabled` (1 << 20) y la
variante `AllowingIdleSystemSleep` lo quita. Ningún nivel impide que la pantalla se
apague.

## 2. Lo ya establecido

- **H11** dio a cada salida una actividad `UserInitiatedAllowingIdleSystemSleep |
  LatencyCritical` (`native/output-slots.inc`), desde la preparación del encoder hasta
  el fin de sus workers. `docs/h11-architecture-review.md` la describe como alcance
  de lifecycle, no como corrección demostrada. Aquí queda medida: funciona.
- **`LSAppNapIsDisabled`** está en el `Info.plist` que escriben `scripts/bundle.py` y
  `bundle_portable.py`. No evita el freno: el trabajo del sondeo de dispositivos
  (rama `claude/amazing-wescoff-44f1b5`, commit `47dc5b0`, `docs/h24-device-poll.md`;
  esa rama no está en `main`) leyó con `ps` los 15 hilos de la app empaquetada del
  propietario en prioridad 4 con la pantalla bloqueada.
- **`docs/decisions.md`** deja escrito que no se cambia la política de bloqueo ni de
  energía de la Mac y que no se automatiza el desbloqueo. Una actividad de proceso
  no es política global: vive y muere con el proceso que la pide.

## 3. Cómo se midió

`scripts/measure_h24_process_activity.py` arranca un binario de desarrollo de este
checkout (datos y socket en `./var`), monta una situación y lo oculta con
`NSRunningApplication hide` a través de la herramienta propia, que se niega a tocar
cualquier proceso cuyo pid y ejecutable no sean los que arrancó el script. No hace
falta ningún permiso. Después, durante 120 s:

- envía `status` cada 0,25 s y anota la espera de cada respuesta;
- cada 3 s anota la prioridad de cada hilo (`ps -M`), si la app está oculta, si la
  pantalla está bloqueada (`CGSSessionScreenIsLocked`), las aserciones de energía
  del pid (`pmset -g assertions`) y los contadores de libobs.

Una nota cuenta como frenada cuando **todos** los hilos están en prioridad 4 o
menos. Las grabaciones se decodifican con `ffprobe`: frames leídos, frames esperados
por duración y huecos mayores que 1,5 periodos.

Situaciones: `idle` (el proyecto tal como arranca), `capture` (captura de una
ventana de la fixture propia `H21CaptureFixture`), `capture-lost` (la misma, y la
fixture se cierra a los 3 s), `recording`, `replay` y `levels` (recorre los niveles
sin esperar).

«Antes» es `main` (`9239298`, binario `dc5bebfe8c77…`). «Después» es `3429b87`
(binario `c8cf60e9b133…`): las primeras corridas se hicieron con el árbol aún sin
confirmar (en `runs.json` llevan `commit: 9239298`) y `cargo build` sobre el commit
no recompiló nada, mismo hash.

## 4. Evidencia

Datos reducidos en `docs/evidence/h24-process-activity/runs.json`: cada informe sin
su lista de notas, con la serie de prioridades y los conteos. Los informes completos
y dos de las grabaciones quedan en `var/h24-process-activity/`, que git ignora. Hay
una corrida por celda, salvo el caso de la captura perdida, medido sin carga y con
ella. `main-visible-idle-1` se lanzó como `main-locked-idle-1`; la pantalla ya
estaba desbloqueada en todas sus notas y se renombró.

### 4.1 Instancia oculta: antes y después

| Corrida | Binario | Notas ocultas | Notas con pantalla bloqueada | Notas con todos los hilos en 4 | Primera (s) | `status`: n · p50 · p99 · máx (ms) | >1 s | TIMEOUT | Frames retrasados | `process_activity` |
|---|---|---:|---:|---:|---:|---|---:|---:|---:|---|
| `main-hidden-idle-1` | main | 33/33 | 0/33 | 22/33 | 34.5 | 340 · 20.7 · 336.4 · 354.6 | 0 | 0 | 3 | (no existe) |
| `change-hidden-idle-1` | cambio | 37/37 | 0/37 | 27/37 | 33.3 | 388 · 22.9 · 312.8 · 331.0 | 0 | 0 | 6 | idle |
| `main-hidden-capture-1` | main | 37/37 | 0/37 | 0/37 | — | 406 · 24.1 · 125.4 · 163.8 | 0 | 0 | 0 | (no existe) |
| `change-hidden-capture-1` | cambio | 37/37 | 0/37 | 0/37 | — | 393 · 25.2 · 172.9 · 191.7 | 0 | 0 | 0 | capture |
| `main-hidden-capture-lost-1` | main | 35/35 | 35/35 | 31/35 | 15.5 | 271 · 105.9 · 997.0 · 1402.6 | 2 | 0 | 98 | (no existe) |
| `change-hidden-capture-lost-1` | cambio | 36/36 | 36/36 | 0/36 | — | 399 · 30.2 · 115.5 · 162.7 | 0 | 0 | 0 | capture |
| `main-hidden-capture-lost-load-1` | main | 36/36 | 8/36 | 25/36 | 38.0 | 340 · 49.1 · 491.7 · 1103.2 | 1 | 0 | 18 | (no existe) |
| `change-hidden-capture-lost-load-1` | cambio | 37/37 | 37/37 | 0/37 | — | 413 · 20.6 · 69.9 · 76.3 | 0 | 0 | 0 | capture |
| `main-hidden-recording-1` | main | 36/36 | 12/36 | 0/36 | — | 411 · 8.3 · 139.7 · 170.6 | 0 | 0 | 0 | (no existe) |
| `change-hidden-recording-1` | cambio | 35/35 | 0/35 | 0/35 | — | 417 · 5.5 · 129.1 · 136.6 | 0 | 0 | 0 | output |
| `main-hidden-replay-1` | main | 34/34 | 0/34 | 0/34 | — | 416 · 5.3 · 127.7 · 129.9 | 0 | 0 | 0 | (no existe) |
| `change-hidden-replay-1` | cambio | 34/34 | 0/34 | 0/34 | — | 416 · 5.4 · 128.2 · 132.9 | 0 | 0 | 0 | output |

Las columnas de `status` cubren los 120 s ocultos, incluido el tramo anterior al
freno. Contando solo las respuestas posteriores a la primera nota frenada:

| Corrida | n | p50 (ms) | p99 (ms) | máx (ms) | >1 s |
|---|---:|---:|---:|---:|---:|
| `main-hidden-idle-1` | 221 | 24.0 | 337.3 | 354.6 | 0 |
| `change-hidden-idle-1` | 274 | 25.1 | 318.4 | 331.0 | 0 |
| `main-hidden-capture-lost-1` | 223 | 120.5 | 997.0 | 1402.6 | 2 |
| `main-hidden-capture-lost-load-1` (6 procesos de carga) | 209 | 65.3 | 499.6 | 1103.2 | 1 |

Lectura:

- **Sin nada en marcha** la app se frena en los dos binarios. Es lo pedido: liberar
  cuando no produce.
- **Captura que entrega imagen:** no se frena en ninguno. El cambio no mueve ese
  número; solo deja dicho en `status` lo que se sostiene.
- **Captura cuya ventana se cerró:** es la única fila donde antes y después difieren
  en el freno. La fuente informa `SOURCE_UNAVAILABLE` y `capture_delivery: stopped`
  en ambos; con el cambio la app sigue despierta esperando la ventana.
- **Salida activa:** ningún binario se frena y la latencia de `status` es la misma.
  La actividad por salida de H11 ya bastaba.
- La cola de 110–190 ms aparece también con la ventana visible y sin nada en marcha
  (`main-visible-idle-1`: p99 117 ms, 40 de 350 respuestas por encima de 100 ms). Es
  compatible con el sondeo periódico de dispositivos medido en el
  `docs/h24-device-poll.md` de aquella rama; aquí no se volvió a comprobar.

### 4.2 Pantalla bloqueada sin ocultar

La Mac se bloqueó sola durante las dos primeras corridas, hechas con `main`:

| Corrida | Notas con pantalla bloqueada | Notas frenadas | `status`: n · p50 · p99 · máx (ms) | Frames retrasados |
|---|---:|---:|---|---:|
| `main-locked-recording-1` (60 s) | 12/12 | 0/12 | 208 · 12.5 · 108.5 · 136.7 | 0 |
| `main-locked-capture-1` (45 s) | 8/9 | 0/9 | 150 · 35.1 · 123.0 · 157.4 | 7 |

En `main-locked-recording-1`, 2,5 s después de parar la grabación los 17 hilos
estaban en prioridad 4. Lo mismo ocurre al parar una salida con la app oculta, en
los dos binarios. Interpretación: el freno no espera 30 s cuando la app ya llevaba
tiempo sin verse.

### 4.3 Grabaciones

Patrón de prueba, 30 fps, unos 130 s (60 s la de pantalla bloqueada).

| Corrida | Estado | Frames decodificados / esperados | Hueco mayor (ms) | Huecos >1,5 periodos | Retrasados · saltados · descartados | Aserción de reposo |
|---|---|---:|---:|---:|---|---|
| `main-visible-recording-1` | Visible | 3907 / 3907 | 34.0 | 0 | 0 · 0 · 0 | — |
| `change-visible-recording-1` | Visible | 3911 / 3911 | 34.0 | 0 | 0 · 0 · 0 | `PreventUserIdleSystemSleep` |
| `main-hidden-recording-1` | Oculta (12 de 36 notas, además bloqueada) | 3905 / 3905 | 34.0 | 0 | 0 · 0 · 0 | — |
| `change-hidden-recording-1` | Oculta | 3909 / 3909 | 34.0 | 0 | 0 · 0 · 0 | `PreventUserIdleSystemSleep` |
| `main-locked-recording-1` | Pantalla bloqueada | 1805 / 1805 | 34.0 | 0 | 0 · 0 · 0 | — |

La grabación oculta con el cambio no tiene ni un frame retrasado por encima de la
de ventana visible: las dos tienen cero.

### 4.4 Niveles y liberación

`change-levels-1`, leyendo `status` y `pmset` 2,5 s después de cada paso:

| Paso | `process_activity` | Aserciones del pid |
|---|---|---|
| Recién arrancada | `idle` | ninguna |
| Captura en escena | `capture` | ninguna |
| Grabación encima | `output` | `PreventUserIdleSystemSleep`, «Motive: recording, stream or replay buffer» |
| Grabación parada | `capture` | ninguna |

Tras parar la grabación o el replay con la app oculta (`change-hidden-recording-1`,
`change-hidden-replay-1`): `process_activity` vuelve a `idle`, no queda ninguna
aserción y todos los hilos están en prioridad 4 a los 2,5 s.

## 5. Decisiones

1. **Se libera cuando no produce.** No se desactiva App Nap para toda la app ni se
   sostiene una actividad permanente. Consecuencia conocida: una instancia sin
   captura ni salida, oculta o tras la pantalla bloqueada, sigue frenada y responde
   más lento a CLI y MCP (§7).
2. **«Captura en escena» es `active` de la salud de fuentes**, es decir, que la
   fuente está en Program, entregue o no. El caso que más lo necesita es justo el
   que no entrega: la ventana se fue y Motive debe notarlo y recuperarla a tiempo.
   Un patrón, un overlay o una captura fuera de escena no cuentan.
3. **El nivel `capture` conserva `LatencyCritical`.** El SDK lo reserva para «audio
   or video recording»; una captura en vivo con monitoreo de audio es ese tipo de
   trabajo aunque no se escriba a disco, y es lo que ya usa la actividad por salida.
   Permite el reposo por inactividad: sin salida no hay nada que se pierda si la Mac
   duerme.
4. **El nivel `output` impide el reposo por inactividad, no el apagado de pantalla.**
   Una grabación o un stream cortados porque la Mac se durmió son pérdida de
   trabajo; la pantalla apagada no afecta a la salida.
5. **La actividad por salida de H11 queda como está.** Cubre desde la preparación
   del encoder, antes de que el núcleo vea la salida ocupada, y vive en archivos
   compartidos. Conviven: en las corridas de grabación y replay con el cambio
   estuvieron las dos a la vez.
6. **El nivel se decide en un solo sitio, al final de `poll_health`.** Corre una vez
   por segundo y tras varias órdenes. Entrar a un nivel puede tardar hasta un
   segundo; las salidas tienen además su propia actividad desde el primer instante.
   Soltar hasta un segundo tarde es inofensivo.
7. **Sin control en el estudio.** No es una capacidad que el usuario elija; es
   automática. Queda visible por protocolo en `status.process_activity` (CLI y MCP).
8. **Ocultar en lugar de bloquear.** Bloquear la pantalla del propietario es un
   cambio global y `docs/decisions.md` lo descarta. `taskpolicy` no se usó: es otro
   mecanismo.
9. **La captura de prueba usa la fixture H21**, no la ventana de prueba del propio
   binario: sin bundle, esa ventana no tiene identificador y `add_source` la rechaza
   con `INVALID_WINDOW_IDENTITY`.

## 6. Scripts verificadores: `-NSAppSleepDisabled YES`

Un verificador que arranca una instancia **sin** captura ni salida y la deja atrás
(otra ventana delante, pantalla bloqueada en una corrida larga) la verá frenarse:
respuestas más lentas y, con la CPU ocupada, `TIMEOUT` del socket de control
(medido en el `docs/h24-device-poll.md` de aquella rama). Para que eso no contamine
lo que mide:

```python
subprocess.Popen([str(BINARY), '-NSAppSleepDisabled', 'YES'], cwd=ROOT, ...)
```

- Es el dominio de argumentos de Cocoa: vale solo para ese proceso y no escribe
  ninguna preferencia. Nunca `defaults write`: eso sí cambia el entorno global.
- Medido: `change-hidden-idle-awake-1`, sin nada en marcha, oculta y con la pantalla
  bloqueada en las 36 notas, 0 frenadas; `status` p99 118.6 ms, máximo 128.1 ms. Sin
  el argumento, 27 de 37.
- En `scripts/measure_h24_process_activity.py` es `--app-nap off`.
- **No usarlo** en un verificador que compruebe esta función o el comportamiento con
  la app frenada: lo tapa. Tampoco es un ajuste del producto.
- `taskpolicy -b` lleva a la banda de fondo por otro camino. No sirve para evitarla
  ni equivale a este freno.

## 7. Lo que no se verificó

- **Pantalla bloqueada con el cambio y la ventana sin ocultar.** No hay corrida. Con
  el cambio y la pantalla bloqueada solo hay corridas que además estaban ocultas
  (las dos de captura perdida y la de `-NSAppSleepDisabled`).
- **Grabación con el cambio bajo pantalla bloqueada.** No hay; sí con `main`.
- **Cámara, pantalla completa y aplicación.** La regla las cubre por tipo y por
  prueba unitaria. No se abrió ninguna: no son contenido controlado. No se sabe si
  una cámara mantiene despierta la app por sí sola.
- **Stream.** Comparte `outputs.busy()` con la grabación; no se emitió nada.
- **Que la Mac no duerma de verdad.** Solo se comprobó que la aserción existe
  mientras hay salida y desaparece después.
- **El freno de temporizadores, directamente.** Se midió por sus efectos: espera de
  `status` y frames retrasados de libobs.
- **Más de 120 s ocultos** y repeticiones: una corrida por celda.
- **La app empaquetada.** Todo se midió con el binario de desarrollo.
- **Solo audio.** Una entrada de audio sin captura de vídeo en escena no sube el
  nivel: sigue `idle`.
- **Instancia sin nada en marcha.** Sigue frenándose por diseño. Si los agentes
  deben controlar con soltura un estudio que no produce y nadie ve, hace falta otra
  regla (por ejemplo, una actividad breve tras cada orden externa). No se hizo.

## 8. Repetir

```bash
PATH=/opt/homebrew/bin:$PATH RUSTUP_TOOLCHAIN=1.99.1 cargo build --locked
python3 scripts/fixtures/build_h23_fixtures.py
python3 scripts/measure_h24_process_activity.py --label prueba-1 --scenario capture-lost --state hidden
python3 scripts/measure_h24_process_activity.py --label prueba-2 --scenario recording --state hidden --keep-media
python3 scripts/measure_h24_process_activity.py --label prueba-3 --scenario levels
```

`--binary` elige otro binario de este checkout para comparar. Un binario a la vez:
comparten socket. El script solo detiene los procesos que arrancó, por pid.

## 9. Verificación y archivos compartidos

`RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked` sobre este árbol, que incluye `main`:
280 pasan, 0 fallan; 5 son nuevas (`core::process_activity::tests`).

Compartidos tocados: `src/core.rs` (6 líneas añadidas y 1 quitada: módulo, campo,
valor inicial, una llamada en `poll_health` y el campo en la línea de `status`) y
`build.rs` (1 línea). Sin tocar: `native/engine.m`, `native/output-slots.inc`,
`src/control.rs`, `src/ui/`.
