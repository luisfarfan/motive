# H23 — Modo estudio, búfer de repetición, atajos globales y cámara virtual

Fecha: 2026-12-28. Base: `2f06297`. Rama: `claude/feat-studio-extras-05cc50`.

| Parte | Estado |
|---|---|
| Modo estudio (Vista previa y Programa) | Implementado y ejecutado en una instancia propia |
| Búfer de repetición | Implementado; archivos guardados y decodificados |
| Atajos globales | Implementados; falta que una persona pulse las teclas |
| Cámara virtual | Solo investigación: no es viable con la firma actual |

La interfaz de las tres primeras partes compila y su lógica corre, pero **nadie
la ha revisado a ojo ni con el ratón**: la pantalla de la Mac estaba bloqueada
(ver «Sin verificar»).

## 1. Modo estudio

Apagado por defecto y solo durante la sesión: no se guarda. Al encenderlo, la
Vista previa empieza en la escena de Programa. Elegir una escena en la interfaz
la lleva a Vista previa, los editores trabajan sobre ella y «Transición» la
envía a Programa con la transición ya configurada.

Decisiones:

- `transition_preview` usa la misma entrada que `select_scene`. No añade tipos
  ni ajustes de transición.
- Al completarse, Vista previa y Programa se intercambian, como en OBS. Si la
  transición se cancela o falla, no se intercambian.
- `select_scene` por CLI o MCP sigue cambiando Programa directamente. Así no
  cambia el significado de una orden existente.
- Crear una escena en modo estudio la deja en Vista previa; Programa no cambia.
- La Vista previa se dibuja en una textura privada y no puede llegar a ninguna
  salida. Una fuente visible solo en ella cuenta como «mostrada» en libobs.
- Cambiar resolución u orientación la apaga y la vuelve a crear con el tamaño
  nuevo.

### Coste de la segunda vista

La vista es de 960 × 540 (o 540 × 960), a 30 FPS como máximo aunque el lienzo
sea de 1080p60. Cada pasada dibuja la escena otra vez y copia unos 2 MB de la
GPU a la CPU, además de la copia que ya hace la vista de Programa.

Medido en un M1 Pro con otras sesiones compilando:

| Prueba | Apagado | Encendido |
|---|---|---|
| 1080p60 grabando, CPU del proceso | 15,4–15,7 % | 15,9–17,9 % |
| 1080p60 grabando, frames atrasados | 0 de 737 | 0 de 744 |
| 1080p60, tiempo por pasada en el hilo gráfico | — | 1,3 ms de media |
| 540p30, memoria residente | 132–133 MB | 135–139 MB |

La primera versión copiaba la textura recién dibujada y el controlador esperaba
a la GPU en el hilo que también compone Programa. Con la Mac cargada, eso llegó
a 10–17 ms por pasada y a 50 frames atrasados de 187 en una muestra (5 de 153
con la vista apagada). Ahora dibujar, copiar y leer ocurren en pasadas
consecutivas. En pruebas alternadas la media bajó de 1,3–1,7 ms a 0,6–1,2 ms.
**No se repitió la medición con aquella misma carga**, así que no está demostrado
que el atraso desaparezca en una Mac saturada. Por eso sigue apagado por
defecto. El precio es un frame más de retraso en la Vista previa.

La tabla se midió con la pantalla bloqueada: no incluye lo que cuesta pintar la
segunda imagen en la ventana.

## 2. Búfer de repetición

Tercera salida independiente (`outputs.replay_buffer`) sobre el `replay_buffer`
de `obs-ffmpeg`, que OBS 33.0.1 incluye. Tiene inicio y parada explícitos, y cada
guardado crea un archivo en `var/recordings/`.

| Ajuste | Límites | Por defecto |
|---|---|---|
| Duración | 5–300 s | 30 s |
| Memoria | 16–1024 MiB | 256 MiB |

Decisiones:

- Usa codificadores propios con el codificador, bitrate e intervalo de keyframe
  del perfil de grabación. Siempre produce H.264/AAC en MKV.
- El archivo dura hasta N segundos menos, como mucho, un intervalo de keyframe:
  libobs descarta grupos completos. Si la memoria no alcanza para N segundos,
  gana el límite de memoria; `expected_seconds` lo indica.
- La configuración se guarda al aplicarla (`replay-buffer.json`, permisos 0600).
  El búfer nunca arranca solo.
- Detener espera a un guardado ya aceptado. El cierre de la app también. Un
  guardado que no termina en 10 s se declara fallido.
- Un archivo reservado que queda vacío se borra; uno parcial se conserva.
- Perder una fuente no detiene el búfer. «Detener todo» y el cierre sí.
- Un fallo se reconoce con su propia orden y no bloquea grabación ni emisión.
- Las órdenes antiguas `start_recording` y `start_local_stream` exigen que no
  haya ninguna salida activa, así que se rechazan con el búfer en marcha.
  `start_output` no tiene esa restricción.

## 3. Atajos globales

Usan `RegisterEventHotKey` de Carbon en modo exclusivo. macOS entrega solo las
combinaciones registradas, así que no hace falta permiso de Accesibilidad ni de
Supervisión de entrada, y Motive no ve ninguna otra tecla. La captura en la
pantalla de ajustes usa un monitor local, que solo recibe teclas ya dirigidas a
Motive.

Acciones: ir a una escena, iniciar o detener la grabación, guardar la
repetición, silenciar una entrada, ejecutar la transición del modo estudio y
pulsar un botón del Live Deck. **Iniciar una transmisión no existe como acción**
y un archivo que la pida no se carga.

Decisiones:

- Se exigen dos modificadores y que uno sea ⌘ o ⌃, o bien F13–F20. Un atajo
  global le quita esas teclas a todas las apps.
- Conflictos detectados: repetido en Motive, reservado por macOS
  (`CopySymbolicHotKeys`) y en uso por otra app que lo tenga registrado.
- Los agentes solo tienen `hotkeys`, de lectura. Asignar y quitar son métodos
  locales de la interfaz; no existen como orden del protocolo.
- En modo estudio, el atajo de una escena la prepara en Vista previa, igual que
  un clic.
- Un botón sensible del Live Deck se rechaza: sigue pidiendo confirmación en la
  app.
- El atajo de grabación no pide confirmación al detener.
- Si se borra la escena, entrada o botón, el atajo se marca y se puede quitar.
  No se borra solo.
- Los atajos son teclas físicas. El texto mostrado sigue la distribución actual.

## 4. Órdenes

Disponibles por CLI y MCP, con validación en Rust:

| Área | Consulta | Acciones |
|---|---|---|
| Modo estudio | `studio_mode` | `set_studio_mode`, `set_preview_scene`, `transition_preview`, `snapshot_preview` |
| Repetición | `replay_buffer` | `configure_replay_buffer`, `start_replay_buffer`, `stop_replay_buffer`, `save_replay`, `recover_replay_buffer` |
| Atajos | `hotkeys` | ninguna |

## 5. Verificación

`cargo test --locked`: 149 pruebas pasan. Lo demás se ejecutó en un bundle debug
propio, con el patrón y los overlays integrados, dentro de este worktree. Los
archivos de `var/` no se versionan.

**Modo estudio**

- `motive-1798467756381413.mkv`: 12,3 s, H.264/AAC. El color medio muestra dos
  fundidos de 1 s, de Programa a la escena preparada y de vuelta.
- Repetido con la vista definitiva: `motive-1798468721549035.mkv`.
- Programa y Vista previa de la misma escena se ven iguales en dos capturas
  internas.
- Grabación 1080p60 de 26 s con el modo encendido y apagado: decodifica entera,
  sin frames descartados.

**Repetición**, configurada a 10 s con keyframe cada 2 s

- Tres guardados de 9,26 s, 9,13 s y 9,03 s. Todos pasan `ffprobe` y decodifican.
- Uno ocurrió mientras se grababa y otro justo antes de detener el búfer.
- Cerrar la app con un guardado pendiente terminó el archivo antes de salir.

**Atajos**

- `scripts/fixtures/hotkeys_check.m`: registro, duplicado, cola, liberación y
  nuevo registro.
- Otro proceso no pudo tomar las combinaciones con Motive abierto y sí al
  cerrarlo. Una combinación ocupada antes apareció como `HOTKEY_IN_USE`.
- `scripts/fixtures/hotkeys_inject.m` envía dentro de la app el evento de Carbon.
  Con él funcionaron las seis acciones; el botón sensible no creó ningún trabajo
  y guardar sin búfer no cambió nada.

### Sin verificar

- **Pulsar teclas reales con otra app delante.** El evento de la prueba es
  sintético y no pasa por el servidor de ventanas.
- **La interfaz.** Con la pantalla bloqueada, la ventana quedó en su primer
  frame: se ven el botón «Modo estudio» y el icono de teclado, nada más. Faltan
  por revisar las dos vistas, la tarjeta de repetición y la pantalla de atajos,
  incluida la captura de una combinación.
- Cámara, micrófono, captura de pantalla y cuentas de plataformas: no se usaron.
- Uso prolongado y búferes grandes: el máximo probado fue de 10 s y 64 MiB.

## 6. Cámara virtual: estudio

**No es viable con la firma actual de Motive.** No se instaló ni se intentó
instalar ninguna extensión.

### Qué exige macOS

Desde macOS 12.3 el camino es una Camera Extension de CoreMediaIO, y Apple
recomienda usarla en lugar de los antiguos plug-ins DAL. Es una extensión de
sistema, y la documentación pide:

- Que la app esté en `/Applications` para activarla.
- El entitlement `com.apple.developer.system-extension.install` en la app.
- Sandbox en la extensión y un App Group compartido con la app.
- La extensión en `Contents/Library/SystemExtensions`.
- Que un administrador la permita en Ajustes del Sistema la primera vez.

Fuentes de Apple:
[crear una Camera Extension](https://developer.apple.com/documentation/coremediaio/creating-a-camera-extension-with-core-media-i-o),
[instalar extensiones](https://developer.apple.com/documentation/systemextensions/installing-system-extensions-and-drivers),
[entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.system-extension.install),
[pruebas](https://developer.apple.com/documentation/driverkit/debugging-and-testing-system-extensions).

Esas páginas no dicen de forma literal que haga falta Developer ID, ni hablan de
firmas ad hoc. Una respuesta en los foros de Apple, vista solo como resultado de
búsqueda, dice que el entitlement es restringido y necesita un perfil de
aprovisionamiento. Lo que sí se comprobó directamente es cómo lo hace OBS.

### Cómo lo hace OBS 33.0.1

Leído del bundle y del código en `.deps/`:

- Incluye `com.obsproject.obs-studio.mac-camera-extension.systemextension`, para
  macOS 13 o posterior.
- App y extensión van firmadas con el mismo Developer ID (equipo `2MMRE5MTB8`) y
  comparten App Group. La app lleva hardened runtime y el entitlement.
- La extensión está escrita en Swift, con un flujo de salida que leen las apps y
  otro de entrada por el que OBS envía los frames.
- El plugin solicita la activación y trata tres casos: app fuera de
  `/Applications`, aprobación pendiente y reinicio necesario.

Motive no puede reutilizar esa extensión: pertenece a la firma y al App Group de
OBS.

### Situación de esta Mac

- Motive está firmado ad hoc, sin equipo.
- No hay identidades de firma válidas. Queda una de Apple Development que caducó
  el 19 de octubre de 2026, y ese tipo tampoco sirve para distribuir.
- Solo hay Command Line Tools y la protección SIP está activa.

### Qué haría falta

1. Cuenta del Apple Developer Program y un certificado Developer ID vigente.
2. App ID, App Group y perfil con el entitlement de extensiones.
3. Una extensión propia con sus flujos de salida y entrada.
4. Envío de los frames de Programa a la extensión, sin tocar el reloj de OBS.
5. Firma con hardened runtime, notarización e instalación en `/Applications`.
6. Interfaz para los estados: sin instalar, pendiente de aprobar, reinicio
   necesario y activa.

Los puntos 1 y 2 dependen del propietario. Mientras no existan, no conviene
escribir la extensión: no se podría activar sin relajar la seguridad de la Mac.

## 7. Notas para el merge

- `src/core.rs`: líneas `mod`, una variante de `Command`, un campo, claves de
  estado y llamadas a módulos propios. `outputs` tiene ahora una tercera clave.
- `native/output-slots.inc`: `motive_output_state` añade el estado del búfer.
- `native/replay-buffer.inc` se incluye justo después de `encoding.inc`.
- Los editores usan `production.editing_scene()` en vez de la escena activa.
  Código nuevo de otras ramas que edite capas debería hacer lo mismo.
- Rama de formatos: si cambia `output_slot`, revisar `replay-buffer.inc`, que lo
  usa. Su `replay_prepare_video` es propio y no llama a `prepare_encoded_video`:
  un códec nuevo de grabación no llega solo al búfer.
- Rama de transiciones: aquí no se construye ningún `TransitionConfig`.
