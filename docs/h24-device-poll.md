# H24 · Sondeo de dispositivos fuera del hilo propietario

Rama `claude/amazing-wescoff-44f1b5`, sobre `25a2303`. El sondeo de un segundo
del estudio ya no espera en el hilo que posee `Production` a WindowServer,
LaunchServices, AVFoundation ni TCC: el propietario prepara solo su mitad, un
hilo de trabajo pregunta el resto y el resultado se recoge en un latido
posterior. La lista, sus claves, la cadencia y las rutas bajo demanda no
cambian. Este documento recoge el fallo, el cambio, el método de medida, los
resultados reales —incluidos los que no salieron bien— y lo que queda fuera.
Los datos quedan en `var/h24-device-poll/` (ignorado), no en el repositorio.

Resumen de lo medido en una instancia propia, con la máquina cargada:

- con el proceso en prioridad normal, 560 `status` seguidos con 20 procesos
  ocupando las 10 CPU: máximo **19 ms** (antes 130–286 ms) y el sondeo aplicado
  148 veces de 148, una por segundo;
- con el proceso en la banda limitada de macOS y carga ligera, que es la
  condición que reproduce el `TIMEOUT` original: **14 `TIMEOUT` en 461
  `status` antes, 0 en 826 después**, en dos pares de ejecuciones. Pero siguen
  llegando respuestas de segundos (12 de 826 por encima de 1 s, máximo 5,3 s)
  por otras esperas del hilo principal que no son el sondeo (§5.2): ahí el
  margen bajo los 5 s **no** queda demostrado;
- con el proceso en la banda limitada y todas las CPU ocupadas a prioridad
  normal, el proceso entero deja de ejecutarse durante decenas de segundos, con
  o sin este cambio. Ningún cambio en el sondeo lo evita (§6).

## 1. Qué fallaba

El latido de `Studio::new` (33 ms) llamaba una vez por segundo a
`Engine::devices()` en el hilo propietario. `motive_devices()` compone la lista
con respuestas de otros procesos:

| Parte | A quién pregunta |
| --- | --- |
| ventanas | WindowServer (`CGWindowListCopyWindowInfo`) y LaunchServices: `NSRunningApplication` por cada ventana, con su política de activación y su identificador |
| cámaras | AVFoundation (`AVCaptureDeviceDiscoverySession`) |
| permisos | TCC: `authorizationStatusForMediaType:` cuatro veces, y `CGPreflightScreenCaptureAccess` |
| audio | coreaudiod, a través de `obs_get_source_properties("coreaudio_input_capture")` |
| pantallas | AppKit (`NSScreen`) |

En condiciones normales eso ocupa al propietario entre 0,12 y 0,17 s de cada
segundo (medido con el comando `devices`, que hace lo mismo). Cuando macOS baja
la prioridad del proceso (§6), cada una de esas esperas pasa a durar segundos y
el servidor de control, que espera 5 s al propietario, responde `TIMEOUT`.

Reproducido en una instancia propia del binario sin modificar
(`baseline-nap-light-1`, §5.2). Dos muestras de `sample` tomadas con una
respuesta pendiente; el hilo principal está ahí en todas las muestras de cada
una (772 y 773):

```
Studio::new (mod.rs:90) → heartbeat (mod.rs:101) → Engine::devices (engine.rs:507)
  → window_inventory (engine.m:340, 341) → -[NSRunningApplication activationPolicy]
    y bundleIdentifier → _LSCopyApplicationInformation
    → xpc_connection_send_message_with_reply_sync

Studio::new (mod.rs:90) → heartbeat (mod.rs:101) → Engine::devices (engine.rs:507)
  → permission_status (engine.m:407) → +[AVCaptureDevice authorizationStatusForMediaType:]
    → TCCAccessPreflight → xpc_connection_send_message_with_reply_sync
```

La segunda es la traza del diagnóstico original (`docs/h23-video-filters.md`
§9). La primera muestra que el estado de permisos no era la única espera: el
inventario de ventanas pesa tanto o más.

## 2. Qué cambia

**Nativo (`native/engine.m`).** `motive_devices` queda partido en dos mitades:

- `motive_devices_begin()` — hilo propietario. Lee el inventario de audio
  (libobs) y las pantallas (AppKit) y los devuelve en un objeto retenido.
- `motive_devices_finish(begun)` — cualquier hilo. Pregunta cámaras, ventanas,
  aplicaciones y permisos y compone el mismo JSON que antes.
- `motive_devices_discard(begun)` libera una mitad que nadie va a terminar.
- `motive_devices()` sigue existiendo: las dos mitades seguidas en el hilo que
  llama, para quien necesita la lista de ese instante.

El estado de permisos se pregunta una vez por tipo de medio en lugar de dos
(cuatro viajes a TCC → dos); los valores publicados son los mismos.

**Motor (`src/engine.rs`).** `Engine::device_query()` devuelve un `DeviceQuery`
(`Send`, se descarta al soltarlo) y `DeviceQuery::finish()` lo termina.

**UI (`src/ui/studio/device_poll.rs`, nuevo).** `DevicePoll` tiene un hilo
`motive-devices` y dos canales de capacidad 1:

- `request_devices()`, una vez por segundo desde el latido: ejecuta la mitad
  del propietario y entrega el trabajo. Si la consulta anterior no ha vuelto,
  no pide otra: una respuesta lenta retrasa la siguiente petición en vez de
  acumular cola.
- `receive_devices()`, en cada latido: `try_recv`, nunca espera.
- El hilo no se une nunca: una respuesta que tarde segundos no puede retener
  al propietario ni al cierre. Si el hilo no llega a arrancar, las peticiones
  fallan y la lista se refresca solo bajo demanda.
- `refresh_devices()` es la lectura síncrona que ya hacían los clics; además
  marca como antigua cualquier respuesta pedida antes, para que no sustituya a
  una lista más reciente.
- Con un selector abierto no se pide ni se aplica nada, igual que antes.

**Solo para medir.** En compilaciones de depuración, la variable
`MOTIVE_DEVICE_POLL_TRACE` hace que cada respuesta recibida escriba una línea
`MOTIVE_DEVICE_POLL {…}` en stderr con tiempos y recuentos, nunca nombres. Las
compilaciones de publicación ignoran la variable.

## 3. Qué no cambia

- El JSON de dispositivos: mismas claves y mismos valores.
- La cadencia de un segundo y la congelación de la lista con un selector
  abierto.
- Todas las llamadas a libobs siguen en el hilo propietario.
  `obs_get_source_properties` no puede salir de él: recorre sin cerrojo la
  tabla de tipos de fuente, y Motive registra módulos más tarde desde el
  propietario (`obs-filters`, bajo demanda).
- Las lecturas bajo demanda siguen siendo síncronas en el propietario, porque
  necesitan la lista de ese instante: el comando `devices` (`core.rs:1618`), la
  admisión de ventanas (`core.rs:1219`, `core.rs:1265`), el arranque, la
  comprobación de la ventana controlada y los cuatro clics de la UI
  (`devices.rs` ×2, `chrome.rs`, `audio.rs`).

Diferencia observable: la lista de la UI se aplica cuando vuelve el hilo de
trabajo, unos 0,1–0,2 s después de pedirla (mediana medida 115 ms, más un
latido como mucho), en lugar de en el mismo latido.

## 4. Método

`scripts/measure_h24_device_poll.py` arranca **su propia instancia** de
desarrollo desde este checkout (datos y socket en `var/`; exige que el socket
no exista y comprueba el pid del par), y detiene solo los procesos que inició,
por pid. No usa captura, dispositivos, red ni otra instancia de Motive. En cada
ejecución:

- lanza N procesos que ocupan CPU (`--burners`, por defecto 2 × núcleos);
- envía `status` por el socket de control, 0,25 s después de cada respuesta, y
  anota cada viaje en `status.jsonl`;
- envía `devices` cada 10 s (la ruta síncrona, como referencia);
- abre la ventana controlada a un tercio de la ejecución y la cierra a dos
  tercios, para ver si la lista sondeada la sigue;
- si una respuesta lleva pendiente más de 1 s, toma un `sample` del
  propietario en ese momento (hasta cuatro);
- anota la prioridad de los hilos del propietario (`ps -M`) al arrancar, cada
  5 s y al final, la carga media y las líneas `MOTIVE_DEVICE_POLL`.

Dos interruptores afectan solo al proceso que el script inicia:
`--app-nap off` lo lanza con `-NSAppSleepDisabled YES` (dominio de argumentos
de Cocoa; no escribe ninguna preferencia) y `--background` lo pone en la banda
limitada con `taskpolicy -b -p <pid>` en cuanto responde.

Condiciones: Mac con Apple M1 Pro (8 + 2 núcleos), macOS 26.6.2, compilaciones de
depuración. Binario base: `25a2303` sin modificar, compilado en este mismo
worktree (`target/debug/motive-baseline`, sha256 `f9e20ca6bb45…`). Binario con
el cambio: sha256 `7f1c407418bd…`, compilado del código de este commit
(comprobado: `cargo build` no recompilaba nada). `smoke-fixed` y `fixed-1`
usaron una compilación anterior del mismo cambio (`42758f733555…`; la
diferencia son comentarios) y las ejecuciones `-2` de carga ligera, una
recompilación posterior del mismo código (`c36516c2b440…`).

Para repetirlo (cada orden tarda lo que dura la ejecución más unos segundos):

```bash
PATH=/opt/homebrew/bin:$PATH RUSTUP_TOOLCHAIN=1.99.1 cargo build --locked
python3 scripts/measure_h24_device_poll.py --label fixed-awake --app-nap off --seconds 150
python3 scripts/measure_h24_device_poll.py --label fixed-throttled --background --burners 6 --seconds 150
```

Para comparar con el código anterior hay que compilarlo aparte y pasarlo con
`--binary`. El binario de desarrollo lleva compilada la ruta de `var/`, así que
dos binarios del mismo worktree no pueden ejecutarse a la vez.

**Interferencia.** Durante varias ejecuciones otra sesión midió su propia
instancia en otro worktree con sus propios procesos de carga, y la pantalla se
bloqueó sola a mitad de la serie. Ninguna de las dos cosas estaba bajo control
de esta tarea. La carga media de cada ejecución está en su informe y en las
tablas; las comparaciones válidas son las de la misma fila de condiciones.

## 5. Resultados

Tiempos de ida y vuelta de `status`, con percentiles calculados sobre
`status.jsonl`. «> 50 ms», «> 100 ms» y «> 1 s» son recuentos.

### 5.1 Máquina cargada, proceso en prioridad normal

20 procesos de carga a prioridad normal sobre 10 CPU.

| Ejecución | Binario | Carga media (1 min) | `status` | p50 | p95 | p99 | máx | > 50 ms | > 100 ms | `TIMEOUT` |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `baseline-1` | base | 49–90 | 611 | 9,8 ms | 151 ms | 176 ms | 286 ms | 147 | 125 | 0 |
| `fixed-1` ¹ | cambio | — | 498 | 6,9 ms | 19,0 ms | 23,1 ms | 27 ms | 0 | 0 | 0 |
| `baseline-awake-1` ² | base | 174–188 | 529 | 8,1 ms | 89 ms | 103 ms | 130 ms | 100 | 7 | 0 |
| `fixed-awake-1` ² | cambio | 177–227 | 560 | 6,7 ms | 11,8 ms | 14,5 ms | 19 ms | 0 | 0 | 0 |

¹ Primeros 134 s. Después la pantalla se bloqueó, el proceso entero dejó de
ejecutarse unos 40 s y el script de entonces terminó con error sin escribir
informe; los datos son los de `status.jsonl`. Ver §6.
² Lanzadas con `-NSAppSleepDisabled YES`, con la pantalla bloqueada. Los hilos
siguieron en prioridad normal toda la ejecución (hilo principal en 46).

Con el código anterior, uno de cada cuatro o cinco `status` esperaba detrás del
sondeo (0,13–0,16 s del propietario cada segundo). Con el cambio no hay ninguno
por encima de 27 ms. Sin la banda limitada no apareció ninguna espera de
segundos en ninguno de los dos binarios: la carga de CPU por sí sola no
produce el `TIMEOUT`.

El comando `devices`, que sigue siendo síncrono, tardó 0,12–0,17 s en el
binario base y 0,07–0,10 s con el cambio (dos viajes a TCC menos).

### 5.2 Proceso en la banda limitada

Todos los hilos del propietario en prioridad 4 (§6).

| Ejecución | Binario | Cómo llegó a la banda | Carga propia | Carga media (1 min) | `status` | p50 | p95 | máx | > 1 s | `TIMEOUT` | sin respuesta (30 s) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `baseline-nap-light-1` | base | `taskpolicy -b` | 6 | 35–129 | 114 | 31 ms | 5,32 s | 5,87 s | 14 | **11** | 0 |
| `fixed-nap-light-1` | cambio | `taskpolicy -b` | 6 | 12–29 | 454 | 23 ms | 131 ms | 4,01 s | 3 | **0** | 0 |
| `fixed-nap-light-2` | cambio | `taskpolicy -b` | 6 | 21–51 | 372 | 32 ms | 244 ms | 5,26 s | 9 | **0** | 0 |
| `baseline-nap-light-2` | base | `taskpolicy -b` | 6 | 12–19 | 347 | 27 ms | 389 ms | 5,35 s | 7 | **3** | 0 |
| `baseline-bg-1` ³ | base | `taskpolicy -b` | 20 | — | 5 | 15 s | — | 16,5 s | 5 | 5 | después, todas |
| `baseline-2` | base | pantalla bloqueada | 20 | 244–258 | 104 | 8,8 ms | 93 ms | 30 s | 2 | 0 | 2 |
| `fixed-2` | cambio | pantalla bloqueada | 20 | 91–270 | 119 | 5,9 ms | 11,8 ms | 26,3 s | 5 | 0 | 0 |

³ El script de entonces terminó con error al no recibir respuesta; sin informe.

**Carga ligera (6 procesos, quedan CPU libres).** Es la condición que
reproduce el fallo original. Dos pares de ejecuciones, el segundo en orden
inverso:

- Base: 14 `status` respondieron `TIMEOUT` (11 y 3) tras 5,1–5,9 s, y también
  siete `devices`; en el primer par la apertura de la ventana controlada falló
  tras 6,1 s. Las cuatro muestras del primer par encuentran el hilo principal
  en el sondeo del latido (trazas de §1).
- Cambio: ningún `TIMEOUT` en 826 `status`. Ninguna muestra encuentra ya al
  propietario esperando a WindowServer, LaunchServices o TCC desde el latido;
  cuando aparece en esas llamadas es por el comando `devices` síncrono. El
  sondeo se aplicó 124 de 124 y 96 de 96 veces.
- El cambio **no** deja las respuestas «muy por debajo» de 5 s en esta banda:
  12 de 826 tardaron más de 1 s, y una 5,26 s (respondida, sin `TIMEOUT`). Las
  causas que quedaron muestreadas son otras esperas del hilo principal:

  | Respuesta | Dónde estaba el hilo principal |
  | --- | --- |
  | 4,0 s (`-1`) | la mitad del propietario, que esa vez tardó 3,9 s (mediana 1,0 ms, p99 29 ms): `motive_devices_begin → audio_inventory → obs_get_source_properties → coreaudio_enum_devices → AudioObjectGetPropertyData`, esperando a la HAL de CoreAudio mientras otro hilo del proceso, también en prioridad 4, reconciliaba la lista de dispositivos (`HALC_ShellSimpleProxyList::Reconcile`). Es la parte que debe quedarse en el propietario (§3) |
  | 5,26 s (`-2`, a los 5 s de arrancar) | AppKit, sin código de Motive: `-[NSApplication _setNeedsUpdateToReflectAutomaticTerminationState]` y `_updateCanQuitQuietlyAndSafely → _LSSetApplicationInformationItem → xpc_connection_send_message_with_reply_sync` |
  | 3,2 s (`-2`) | ninguna espera única: trabajo ordinario del latido y del bucle de eventos (atender un comando, serializar el estado, dibujar), que avanza despacio |
  | 2,9 s (`-2`) | el latido, en la copia del fotograma de vista previa: `Engine::frame_if_new → Engine::frame (engine.rs:294) → vec! → malloc → madvise` durante toda la muestra |

  El resto (hasta 4,0 s) no se muestreó: el script toma cuatro muestras por
  ejecución.
- El comando `devices` tardó 4,98 s una vez y 2,8 s otra, y tres veces en
  torno a 1 s (el resto, 0,11–0,40 s). La muestra del de 2,8 s encuentra el
  hilo principal en TCC y en el inventario de ventanas: la ruta bajo demanda
  sigue esperando en el propietario y aquí roza la ventana.
- La carga ambiente no fue igual dentro de cada par, y perjudicó una vez a
  cada binario: en el primero la base arrancó con la máquina todavía ocupada
  por la serie anterior (16 s hasta responder, frente a 1,3 s); en el segundo
  fue el binario con el cambio el que tuvo más carga (21–51 frente a 12–19).

**Todas las CPU ocupadas (20 procesos a prioridad normal).** Aquí el cambio no
basta, y ningún cambio del sondeo bastaría. Un proceso en prioridad 4 no
recibe CPU mientras haya hilos de prioridad normal listos en todos los
núcleos:

- `fixed-2`: cinco `status` tardaron 2,0, 26,3, 22,6, 9,1 y 10,0 s; `devices`
  tardó 8,6 s y 2,6 s y luego no respondió en 30 s. El hilo de trabajo llegó
  a tardar 35,7 s en una consulta y la mitad del propietario 0,29 s y 1,1 s.
  No hubo código `TIMEOUT` porque el propietario no estaba esperando al
  sondeo: sencillamente no se ejecutaba.
- `baseline-2`: dos `status` sin respuesta en 30 s; `devices`, igual.
- En `fixed-1`, la muestra tomada durante la parada encuentra todos los hilos
  inactivos y el hilo de control en `poll`: nadie estaba bloqueado, nadie
  corría.

### 5.3 El sondeo sigue actualizando la lista

| Ejecución | Sondeos recibidos / aplicados | Entre aplicaciones (p50 / máx) | Mitad del propietario (p50 / máx) | Hilo de trabajo (p50 / máx) | Ventana controlada en la lista tras `set_test_window` |
| --- | --- | --- | --- | --- | --- |
| `smoke-fixed` (sin carga, 24 s) | 23 / 23 | 1,03 s / 1,07 s | 0,68 ms / 0,91 ms | 87 ms / 222 ms | 0,93 s |
| `fixed-awake-1` | 148 / 148 | 1,01 s / 1,09 s | 0,65 ms / 1,9 ms | 115 ms / 202 ms | 0,37 s |
| `fixed-nap-light-1` | 124 / 124 | 1,07 s / 9,9 s | 1,0 ms / 3,9 s | 169 ms / 4,4 s | 0,85 s |
| `fixed-nap-light-2` | 96 / 96 | 1,17 s / 11,0 s | 1,5 ms / 158 ms | 217 ms / 9,3 s | 2,99 s |
| `fixed-2` | 32 / 32 | 1,02 s / 51 s | 0,62 ms / 1,1 s | 115 ms / 35,7 s | 1,13 s |

Cada sondeo trajo la lista completa (último de `fixed-awake-1`: 12 ventanas,
1 pantalla, 11 aplicaciones, 4 cámaras, 3 entradas de audio) y el estado de
permisos (`screen_permission` cierto; cámara y micrófono `not_determined`, que
es el estado real de este binario).

### 5.4 Pruebas automáticas

`PATH=/opt/homebrew/bin:$PATH RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked`:
**263 superadas, 0 fallos**, sobre el árbol de este commit. Cuatro son nuevas,
en `device_poll.rs`, y usan un `finish` de prueba en lugar del nativo:

- el propietario recibe la respuesta del hilo de trabajo sin esperarla;
- una sola consulta a la vez;
- una respuesta anterior a un refresco del propietario se marca como antigua;
- un hilo de trabajo perdido deja al propietario libre, no bloqueado.

## 6. Hallazgo: la banda limitada de macOS

El `TIMEOUT` no lo produce la carga de CPU sino la suma de dos cosas: un
propietario que espera a otros procesos y un proceso al que macOS ha bajado la
prioridad. Lo observado:

- `ps -M -p <pid> -o pri` de una instancia recién lanzada: hilo principal en
  46, el resto entre 19 y 55. Sin tocarla, **todos** los hilos acaban en 4,
  la prioridad máxima de la banda limitada de XNU: en `baseline-2`, antes de
  minuto y medio; en `fixed-2`, anotado al final de la ejecución. Las
  peticiones que el proceso envía a los servicios del sistema heredan esa
  prioridad.
- Coincide con la pantalla bloqueada, que es como queda una sesión
  desatendida: `ioreg` dio `IOConsoleLocked = No` a las 11:19 y a las 12:00 y
  `Yes` a las 11:48 y a las 11:53, y la parada de `fixed-1` empezó a las
  11:24:54. Con la pantalla desbloqueada, `baseline-1` no tuvo ninguna parada
  en 180 s (esa ejecución aún no anotaba prioridades).
- La instancia empaquetada del propietario del proyecto
  (`target/Motive.app`, solo observada con `ps`): sus 15 hilos en 4 con la
  pantalla bloqueada y de vuelta a 19–55 con la pantalla desbloqueada. Su
  `Info.plist` declara `LSAppNapIsDisabled`; no lo impide.
- `-NSAppSleepDisabled YES` en la línea de órdenes sí lo impide: con la
  pantalla bloqueada, `baseline-awake-1` y `fixed-awake-1` mantuvieron el hilo
  principal en 46 durante los 150 s.
- Las salidas ya declaran una actividad mientras emiten o graban
  (`native/output-slots.inc`, `NSActivityUserInitiatedAllowingIdleSystemSleep |
  NSActivityLatencyCritical`). No se midió si eso mantiene al proceso fuera de
  la banda.
- `log show` no devolvió nada en esta sesión, así que no hay registro del
  sistema que nombre el mecanismo (App Nap u otro); lo anterior es lo medido.

Consecuencia: una instancia sin salidas activas queda en la banda limitada
cuando la pantalla se bloquea (no se midió si basta con que su ventana quede
tapada). Con este cambio su propietario
ya no espera al sondeo, que era la causa de los `TIMEOUT` medidos. Pero en esa
banda cualquier otra espera del hilo principal también se alarga a segundos
(AppKit, la HAL de audio, una reserva de memoria grande: §5.2), y si además
todas las CPU están ocupadas el proceso no corre y el socket no responde, haga
lo que haga el sondeo.

## 7. Límites y no verificado

- Solo compilaciones de depuración; no se compiló ni midió una de publicación.
- No se midió con salidas activas, con capturas ni con fuentes en escena.
- La congelación con un selector abierto y los refrescos por clic no se
  ejercitaron en una instancia viva: están cubiertos por lectura del código y
  por la prueba de la respuesta antigua.
- No se cambió ningún permiso de macOS, así que no se observó una transición
  de permiso a través del sondeo; solo valores estables.
- No se pudo mostrar la retirada de una ventana: tras cerrar la ventana
  controlada, la lista la siguió incluyendo hasta el final de la ejecución
  (unos 45 s) con la pantalla bloqueada, y entre 22 y 42 s con la pantalla
  desbloqueada. Ocurre igual en el binario base y en el comando `devices`
  síncrono, así que no depende del sondeo.
- La banda limitada «natural» depende del bloqueo de pantalla, que esta tarea
  no controla; `taskpolicy -b` es su sustituto reproducible.
- Dos ejecuciones por binario con carga ligera en §5.2 y una en el resto; la
  carga ambiente no fue igual entre ejecuciones (§4).
- Los `status` lentos de la banda limitada solo están explicados donde hubo
  muestra (cuatro por ejecución).

## 8. Archivos tocados

| Archivo | Cambio |
| --- | --- |
| `native/engine.m` | `motive_devices_begin` / `_finish` / `_discard`; permisos una vez por medio |
| `src/engine.rs` | `DeviceQuery`, `Engine::device_query` |
| `src/ui/studio/device_poll.rs` | nuevo: `DevicePoll`, las tres rutas de `Studio`, cuatro pruebas |
| `src/ui/studio/mod.rs` | campo, arranque del hilo y las dos llamadas del latido |
| `src/ui/studio/devices.rs`, `chrome.rs`, `audio.rs` | los clics usan `refresh_devices()` |
| `scripts/measure_h24_device_poll.py` | nuevo: la medida de §4 |
| `docs/h24-device-poll.md` | este documento |

## 9. Seguimientos (fuera de este alcance)

- **Mantener el proceso fuera de la banda limitada** mientras atiende el
  control. Es lo único que protege los dos casos de §5.2: fuera de la banda,
  el máximo medido fue 19 ms con el doble de procesos que CPU.
  Dos caminos: que el producto declare una actividad mientras el núcleo está
  vivo (cuesta energía con la app en reposo: decisión del propietario), o que
  los scripts de verificación lancen su instancia con `-NSAppSleepDisabled
  YES`, que no toca el producto.
  Hecho después, en parte (`docs/h24-process-activity.md`): el producto declara
  una actividad mientras captura o emite, no en reposo, y ese documento recoge
  la guía de `-NSAppSleepDisabled YES` para los scripts. Una instancia sin nada
  en marcha sigue entrando en la banda limitada.
- **Rutas bajo demanda en el propietario**: el comando `devices` y la admisión
  de ventanas siguen esperando a WindowServer, LaunchServices y TCC (4,98 s en
  la banda limitada). Sacarlas del propietario cambia cuándo responde el
  protocolo.
- **Inventario de audio en el propietario**: 3,9 s una vez en la banda
  limitada. Moverlo exige proteger el registro de módulos de libobs o
  enumerar CoreAudio sin libobs.
- **Copia del fotograma de vista previa en el latido** (`Engine::frame`): una
  reserva grande por fotograma nuevo; en la banda limitada llegó a ocupar al
  propietario una muestra entera.
- **Arreglo duplicado: resuelto.** La rama `claude/feat-video-filters-e1791b`
  llevó otro arreglo del mismo sondeo (`fa0bbef`, `a53fee0`), con el mismo
  diseño y sobre las mismas líneas. Esa rama lo retiró y no está en `main`;
  queda solo para comparar en la referencia local
  `refs/backup/feat-video-filters-e1791b-device-poll` (`c7419a1`). El arreglo de
  este documento entró en `main` con `79a87aa` y es el único.
- **Servidor de control de un solo hilo**: un comando lento retrasa a todos
  los clientes; un `status` espera detrás de un `devices`.
- **Cierre de la ventana controlada**: tarda decenas de segundos en salir de
  la lista, o no sale, con la pantalla bloqueada (§7).
