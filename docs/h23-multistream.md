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

