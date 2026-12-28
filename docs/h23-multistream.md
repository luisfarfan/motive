# H23 — Transmisión simultánea a varios destinos

Fecha: 2026-12-28. Base: `756a786`. Rama: `claude/feat-multistream-014109`.

Una producción puede salir hasta a **cuatro destinos a la vez**, además de la
grabación. Los hitos anteriores lo excluían; el propietario lo pidió de forma
explícita y las reglas de seguridad de los destinos siguen vigentes.

| Parte | Estado |
|---|---|
| Núcleo, encoders compartidos, estado por destino | Implementado y ejecutado contra receptores locales |
| CLI y MCP | Implementado; las mismas órdenes que usa la interfaz |
| Interfaz (casillas, filas, hoja de confirmación) | Implementada; ver «Interfaz» para lo observado |
| Destinos externos aprobados | Reglas cubiertas por pruebas; **sin emisión real** (ver «Sin verificar») |

## 1. Órdenes

```sh
motive ctl '{"op":"select_multistream","destinations":[
  {"destination":{"kind":"local","transport":"rtmp","port":19351},"profile_id":null},
  {"destination":{"kind":"local","transport":"srt","port":19352},"profile_id":null}]}'
motive ctl '{"op":"preflight_multistream"}'
motive ctl '{"op":"start_multistream"}'
motive ctl '{"op":"stop_multistream_destination","destination":"local:srt:19352"}'
motive ctl '{"op":"stop_multistream"}'
```

| `op` | Qué hace |
|---|---|
| `multistream` | Estado: selección, plan, estado, estadísticas y salud de cada destino |
| `select_multistream` | Elige de cero a cuatro destinos, cada uno con su perfil o `null` (el de streaming) |
| `configure_multistream_upload` | Declara la velocidad de subida en kb/s, o `null` |
| `preflight_multistream` | Encoders, subida necesaria, avisos y si hará falta confirmar en la app |
| `start_multistream` | Inicia lo elegido que no esté en marcha. **Solo si todo es local** |
| `stop_multistream_destination` | Detiene uno |
| `stop_multistream` | Detiene todos los destinos; la grabación sigue |
| `recover_multistream_destination` | Reconoce el fallo de uno para poder volver a iniciarlo |

Un destino aprobado se elige con `{"kind":"approved","id":"…"}` y su clave es ese
identificador; la de uno local es `local:<transporte>:<puerto>`. El mismo estado
aparece en `status.outputs.multistream`. `cancel_all_outputs` y el cierre de Motive
detienen también estos destinos.

Las órdenes de transmisión única no cambian. Los dos modos se excluyen: con uno en
marcha, el otro responde `OUTPUT_BUSY`.

## 2. Qué permite libobs 33.0.1

Leído en el código fijado en `.deps` y comprobado en ejecución:

- **Un encoder sirve a varias salidas de cualquier protocolo.** Guarda una lista de
  receptores y los paquetes se comparten por referencia. RTMP, SRT y WHIP usan el
  mismo video H.264.
- **WHIP necesita Opus.** Se añade un encoder de audio, no uno de video.
- **Un destino puede entrar tarde.** Espera al siguiente fotograma clave.
- **El encoder se cierra al irse su última salida activa.** Si el único destino en
  marcha se detiene mientras otro aún conecta, el segundo se queda sin paquetes.
  `native/multistream.inc` mantiene una salida nula («keeper») unida a cada par de
  encoders desde antes de la primera conexión hasta que termina la última.
- **Un error del propio encoder detiene todas las salidas que lo comparten.** Es el
  precio de compartir. La grabación usa siempre su propio encoder.
- **Congestión y fotogramas descartados solo existen en RTMP(S).** De SRT y WHIP se
  conocen los bytes enviados.

## 3. Decisiones

1. **Se comparte encoder solo con ajustes iguales**: códec, encoder efectivo, bitrate,
   intervalo de fotogramas clave y reordenación. El nombre del perfil no cuenta. El
   plan muestra los grupos antes de iniciar y avisa con `EXTRA_VIDEO_ENCODERS`.
2. **La resolución es la del lienzo para todos.** No hay escalado por destino.
3. **La selección vive en memoria**, como el destino único. Solo se guarda la subida
   declarada, en `<datos>/multistream.json`.
4. **Motive no mide la conexión.** Hacerlo exigiría enviar datos a un servidor
   externo. El propietario declara su subida; sin ese dato el aviso lo dice.
5. **Subida necesaria** = (video + 160 kb/s de audio) × 1.10 por cada destino externo.
   Avisa por encima del 75 % y del 100 %, pero no impide iniciar. Los receptores
   locales no cuentan.
6. **Una sola hoja lista todos los destinos externos** con nombre, protocolo, host y
   perfil. La autorización vale 60 segundos, un solo uso, y solo para esos destinos
   exactos en ese estado. Cualquier cambio la invalida.
7. **Las órdenes nunca inician un destino externo.** Con uno solo en el grupo se
   rechaza el grupo entero con `LOCAL_STREAM_APPROVAL_REQUIRED`, antes de consultar
   el llavero.
8. **Se puede añadir un destino a otros en marcha**, con una confirmación nueva. Quitar
   o cambiar uno que transmite exige detenerlo antes.
9. **Iniciar da error solo si fallan todos.** Si falla uno, los demás siguen y su fila
   lo explica.
10. **Sin reconexión.** Un destino caído queda en `error` hasta que alguien use
    `recover_multistream_destination` y vuelva a iniciar. Si OBS termina una salida «sin error» sin
    que nadie lo pidiera, se informa `OUTPUT_ENDED`.
11. **La salud describe lo que sale de esta Mac**, en ventanas de 6 s: pérdidas leves
    desde 1 %, críticas desde 5 % (o congestión de 50 % y 90 %), y `stalled` si no sale
    nada. No prueba que la plataforma lo reciba.
12. **No hay RTMPS local en este modo**; esa prueba sigue en la transmisión única.
13. **Detener mientras conecta espera a OBS**, igual que en la transmisión única.

## 4. Evidencia

Todo con receptores propios en `127.0.0.1` (ffmpeg para RTMP; libsrt y libdatachannel
de `.deps` para SRT y WHIP), compilación de desarrollo, M1 Pro. Nunca un servidor externo.

```sh
python3 scripts/verify_h23_multistream.py --output var/evidence/X protocol handover separate kill close
python3 scripts/verify_h23_multistream.py --output var/evidence/X --seconds 180 soak
python3 scripts/verify_h23_multistream.py --output var/evidence/X cpu
python3 scripts/observe_h23_multistream_ui.py --output var/evidence/X
```

### Tres minutos: RTMP + SRT + WHIP + grabación

Un encoder de video y dos de audio para los tres destinos; 960 × 540 a 30 FPS.

| Archivo | Fotogramas entregados por OBS | Recibidos | Diferencia | Errores al decodificar |
|---|---:|---:|---:|---:|
| RTMP | 5390 | 5390 | 0 | 0 |
| SRT | 5442 | 5437 | −5 | 0 |
| WHIP (RTP) | 5383 | 5382 | −1 | 0 |
| Grabación | 5469 | 5468 | −1 | 0 |

- Ningún hueco: el mayor intervalo entre fotogramas fue de 34 ms (en WHIP, 33.3 ms medido
  en el RTP recibido).
- **Imágenes idénticas**: 5377 fotogramas consecutivos de SRT y 5382 de WHIP, ya
  decodificados, coinciden uno a uno con los de RTMP.
- Los totales difieren entre destinos porque cada uno empieza en el fotograma clave
  siguiente a su conexión (hasta 2 s).
- Los 5 de SRT son el final: OBS cierra SRT sin vaciar su cola, también con un solo destino.
- La prueba admite 3 fotogramas de diferencia, 12 en SRT, y ningún hueco intermedio.

El archivo WHIP lo escribe un relé de ffmpeg que pone marcas de tiempo de llegada, con
saltos y repeticiones propias (hasta 511 ms). Por eso su continuidad se mide en el RTP y su
decodificación se comprueba sin ese reloj. Se verificó que esa comprobación detecta daños:
alterar 40 bytes de imagen produce error.

### Caída de un receptor

Con los tres destinos y la grabación en marcha se mató el receptor RTMP:

- Motive lo detectó en 0.2 s (`OUTPUT_DISCONNECTED`) y no reintentó.
- SRT, WHIP y la grabación siguieron sin huecos hasta el final (−4, 0 y 0 fotogramas).
- `start_multistream` se rechazó con `RECOVERY_REQUIRED` hasta recuperarlo.
- Tras recuperarlo, un receptor nuevo se unió a los otros dos con el mismo encoder. Detenerlo
  después no afectó al resto.

### Otros recorridos

- **Bitrate distinto en uno de tres:** dos encoders, aviso previo, 1062 kb/s frente a 2662.
- **Salida del único activo mientras otro conecta:** el segundo recibió los 142 fotogramas.
- **Sin receptor en uno:** falla solo ese (`OUTPUT_CONNECT_FAILED`).
- **Cerrar Motive con dos destinos en vivo:** 1.2 s, código 0, archivos íntegros.
- **Rechazos:** cinco destinos, repetidos, desconocido, transmisión única a la vez, cambiar
  el lienzo o quitar un destino en marcha.

### Coste de CPU

1080p30, puntos de **un** núcleo (100 = un núcleo entero) añadidos por transmitir. Cada
medida de 8 s se resta de la media del reposo justo antes y después; se descarta si ese
reposo cambió más de 5 puntos. RTMP local, sin grabar.

| Destinos | Encoders de video | Encoder | Motive (mediana) | Medidas |
|---|---:|---|---:|---|
| 1 | 1 | hardware | +4.1 | 3.7, 4.1, 4.9 |
| 2 compartidos | 1 | hardware | +5.7 | 4.7, 5.7, 6.5 |
| 3 compartidos | 1 | hardware | +4.6 | 4.4, 4.6, 5.5 |
| 2 con ajustes distintos | 2 | hardware | +7.7 | 5.8, 9.6 |
| 3 con ajustes distintos | 3 | hardware | +8.3 | 7.3, 9.3 |
| 1 | 1 | x264 | +24.6 | 23.7, 25.5 |
| 3 compartidos | 1 | x264 | +24.5 | 24.2, 24.9 |
| 2 con ajustes distintos | 2 | x264 | +46.4 | 44.2, 48.6 |

- **Compartiendo encoder, pasar de uno a tres destinos no tiene un coste que se distinga del
  ruido** (alrededor de 1 punto).
- Cada codificación x264 adicional cuesta unos 22 puntos; por hardware, entre 1 y 4.
- El proceso de codificación de macOS (`VTEncoderXPCService`), aparte de Motive, añade
  alrededor de 1 punto con un encoder y unos 2 con dos o tres.
- Las tres primeras filas son de una ejecución y las demás de otra anterior, con dos medidas
  válidas cada una: sirven para comparar magnitudes, no décimas.
- El reposo de esta compilación de depuración ronda los 62–68 puntos por dibujar la ventana.
- Otras sesiones cargaban el Mac. Con una prueba de estrés ajena (carga 111 en 10 núcleos),
  Motive, sin emitir, dejó de responder unos 37 s y luego contestó. No se diagnosticó la
  causa; otra sesión ya había descrito bloqueos del sondeo de dispositivos con carga alta.

## 5. Interfaz

La tarjeta «Varios destinos a la vez» está en el panel **Salidas**: una casilla por destino
aprobado y por receptor local, su perfil, su fila de estado con «Detener» o «Recuperar», el
plan de encoders y subida, «Transmitir a N destinos» y «Detener todos». Con algún destino
externo, el botón abre la hoja de confirmación.

Observado en capturas de la ventana real: selección, una fila en vivo junto a otra fallida, y
la hoja (captada durante su animación de entrada, con receptores locales). La ventana no se
repinta cuando está tapada o la pantalla bloqueada, así que las compilaciones de depuración
aceptan `MOTIVE_UI_MULTISTREAM` para dejarla preparada en el primer fotograma y poner la
tarjeta arriba. **Nadie ha pulsado los controles con el ratón.**

## 6. Sin verificar

- **Ninguna emisión a un destino externo.** Este Mac no tiene la identidad de firma que exige
  el llavero. La autorización de grupo, los rechazos y la lista de la hoja están cubiertos por
  pruebas de Rust, no por un recorrido completo.
- Pulsar las casillas, los botones y la confirmación.
- Cuatro destinos en marcha a la vez: se probó con tres; el límite de cuatro, solo al elegir.
- Avisos de salud con una conexión realmente saturada: solo pruebas unitarias. En local todo
  salió «estable».
- HEVC y AV1 en este modo, y un fallo real del encoder compartido.
- Tres minutos a 1080p: la prueba larga fue a 960 × 540; a 1080p30 solo las medidas de CPU.

## 7. Notas para la fusión

- `Command::Multistream` es otra variante sin etiqueta. Ningún `op` coincide con los existentes.
- `production_busy()` sustituye a `outputs.busy()` donde importa «algo está emitiendo o
  grabando». `status.outputs.multistream` no es una ranura: recorrer con `OutputTarget::ALL`.
- `native/encoding.inc` y `native/output-slots.inc` se separaron en funciones reutilizables.
- Archivos compartidos con cambios pequeños: `src/core.rs`, `src/control.rs`,
  `native/engine.m`, `src/ui/studio/mod.rs`.
