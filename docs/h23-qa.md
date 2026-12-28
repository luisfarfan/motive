# H23 — Prueba real de la app instalada

28 de diciembre de 2026. macOS 26.6.2, M1 Pro. App: `target/Motive.app`.

- El punto 1 se probó con la compilación `b6e732a`; del 2 al 8, con `756a786`
  (binario de las 10:20:37). El defecto 1 se repitió con `25a2303`
  (11:05:44), la misma de los puntos 9 y 10.
- Los puntos 11 a 15 y el repaso por la ventana de los puntos 5 a 10 se hicieron con
  `328585b`. **El defecto 1 no se repitió ahí**, a petición de quien coordina: su
  arreglo sigue en curso. Tampoco se repitieron los defectos 2 y 6.
- Las capturas están en `var/qa/` y las grabaciones en `var/recordings/`. Ninguna
  de las dos carpetas se versiona.
- «Por la ventana» significa con el ratón y el teclado sobre la app. «Por la CLI»
  significa con `motive ctl`, **sin comprobar la interfaz**.

## Resultado

| Punto | Resultado | Cómo se probó |
|---|---|---|
| 1. Básico | Pasa | Ventana y archivo |
| 2. Transiciones | Pasan los 7 tipos | Ventana y cuadros del archivo |
| 3. Formatos, pausa y conversión | Pasa | Ventana y archivo |
| 4. Modo estudio, repetición y atajo global | Pasa, con el defecto 2 | Ventana y archivo |
| 5. Audio | Pasa, con los defectos 6 y 7 | Ventana, CLI y archivo |
| 6. Cuentas conectadas | Tarjetas y pasos: pasan. **Conectar: sin probar** | Ventana |
| 7. Ventana, cámara y micrófono | **Falla: faltan permisos** | Ventana y CLI |
| 8. Filtros de vídeo | **Falla al añadir recorte o escala grabando** (en `25a2303`); el resto pasa | Ventana, CLI y archivo |
| 9. Chat y alertas | Pasa | Ventana, CLI y archivo |
| 10. Clips verticales | Pasa | Ventana, CLI y archivos |
| 11. Fondo virtual | Pasa con vídeos; sin probar con una cámara | Ventana, CLI y archivo |
| 12. Varios destinos a la vez | Pasa con receptores de esta Mac | Ventana, CLI y archivos recibidos |
| 13. Subtítulos en vivo | Pasa con voz sintética; sin probar con un micrófono | Ventana, CLI y archivos |
| 14. Cierre y arranque limpios | Pasa | Señal TERM y archivo |
| 15. Aviso de captura en blanco | **No se pudo probar** | — |

No hubo caídas ni cuelgues de la app durante las pruebas. Las grabaciones revisadas
decodifican enteras y sin saltos de más de 40 ms, incluida la que cortó el defecto 1.

## Defectos que frenarían a un creador, por gravedad

1. **Añadir el filtro «Recortar» o «Escala» mientras se graba detiene la
   grabación.** Pasó en las 28 pruebas dirigidas. Después no se puede volver a
   grabar hasta reconectar la fuente. [Detalle](#d1)
2. **Con cualquier salida activa no se puede mostrar, ocultar, añadir ni quitar
   nada**, ni siquiera en Vista previa. El búfer de repetición también lo bloquea,
   aunque la app diga «Listo · Salidas detenidas». [Detalle](#d2)
3. **No se puede capturar pantalla, cámara ni micrófono hasta que el propietario dé
   los permisos.** Además, la firma ad-hoc identifica la app por el hash de cada
   compilación, así que es probable que haya que repetirlos al recompilar.
   [Detalle](#d3)
4. **Conectar una cuenta no puede terminar en esta Mac**, ni con un Client ID: la
   documentación indica que el llavero rechaza una app sin identidad de firma. No
   se pudo reproducir sin iniciar sesión. [Detalle](#6-cuentas-conectadas)
5. **«Subir capa» puede mostrar una capa encima en la lista y dejarla debajo en el
   vídeo.** Lo que se graba no coincide con lo que dice la app. [Detalle](#d10)
6. **Silenciar un canal mueve los controles de los demás.** Un clic dirigido a
   «Filtros» cayó en el fader y cambió el volumen mientras se grababa.
   [Detalle](#d5)
7. **«Filtros» de audio abre el panel por arriba, sin ningún filtro a la vista.** Hay
   que bajar mucho, y el panel tapa los medidores. [Detalle](#d6)
8. **Con el búfer de repetición activo, la cabecera no cabe** y el texto «Salidas»
   queda fuera de una ventana de 1440 puntos. [Detalle](#d11)
9. **La biblioteca de grabaciones no ayuda a encontrar una toma:** solo muestra
   nombres numéricos, el tamaño y «Por verificar». [Detalle](#d7)
10. **Los botones que abren paneles no responden a la acción de accesibilidad**, y
    varios iconos no tienen etiqueta. Afecta a VoiceOver. [Detalle](#d8)
11. **Hay mensajes internos o engañosos a la vista**, como
    `MICROPHONE_PERMISSION_DENIED` o «Client ID guardado» con el campo vacío.
    [Detalle](#d9)

### D1

**Un filtro de recorte o escala corta la grabación** · estado:
`08-recuperacion-status.json` · archivo: `motive-1798473559735928.mkv`

1. Empieza a grabar.
2. Añade «Recortar / rellenar» o «Escala / relación de aspecto» a una fuente visible.
   Se probó por la CLI:
   `motive ctl '{"op":"add_video_filter","source_id":"main","kind":"crop"}'`.

- **Esperado:** la grabación sigue y el filtro se aplica.
  `docs/h23-video-filters.md` dice que todos los filtros se admiten con salidas
  activas.
- **Real:** la orden responde bien, pero la grabación se detiene. El siguiente intento
  falla con `RECOVERY_REQUIRED: recupera las fuentes afectadas`. Se sale con
  «Reconectar fuente».
- **Frecuencia:**

| Compilación | Filtro | Paradas |
|---|---|---|
| `756a786` | Recorte, prueba dirigida | 18 de 18 |
| `756a786` | Recorte y escala, añadir y quitar rápido | 4 de 4 |
| `25a2303` | Recorte | 3 de 3 |
| `25a2303` | Escala | 3 de 3 |
| `25a2303` | Los otros diez tipos | 0 de 1 cada uno |

- **No siempre falla:** en la primera grabación, un recorte añadido a los 8 s no la
  cortó; el segundo, a los 16 s, sí. Ese primero no está en la tabla.
- **No la detienen:** quitar, mover, desactivar o ajustar un recorte ya puesto (100
  ajustes seguidos).
- **Causa probable:** recién añadido, el filtro da tamaño 0 durante un instante.
  `native/graph.inc:210` lo convierte en `CAPTURE_NOT_READY` y `src/core.rs:763` llama
  a `cancel_all_outputs()`. Por ese código también cortaría una emisión; no se probó.
- **Rodeo:** añadir el recorte o la escala antes de grabar.

### D2

**Editar con una salida activa** · captura: `04-ocultar-capa-grabando.jpg`

1. Pulsa «Grabar». También ocurre con Salidas → Búfer de repetición → «Activar».
2. Pulsa el ojo de una capa, o «Añadir fuente» → «Patrón».

- **Esperado:** la capa se oculta o se añade. Es lo habitual en directo: mostrar un
  rótulo o esconder una cámara. En modo estudio debería poder prepararse sin que
  salga al aire.
- **Real:** no cambia nada. Abajo aparece
  `OUTPUT_BUSY · OUTPUT_BUSY: espera la finalización de la salida`.
- **También en Vista previa**, sobre una escena que no estaba en Programa
  (`04-anadir-fuente-grabando.jpg`), y solo con el búfer
  (`04-bufer-bloquea-capas.jpg`).
- **Sí funciona en vivo:** mover capas, cambiar de escena, y los cambios de volumen,
  silencio y filtros de audio.
- **Origen:** es deliberado. `src/core.rs`, orden `SetTransform`: «Activation changes
  must be idle so a cold source cannot enter live output». La misma guarda `idle()`
  cubre crear y quitar escenas, fuentes, capas y entradas de audio.
- **Rodeo:** preparar antes una escena por cada combinación de capas.

### D3

**Permisos de macOS**

- **Esperado:** poder añadir la ventana controlada, la cámara y el micrófono.
- **Real:** `SCREEN_PERMISSION_DENIED`, `CAMERA_PERMISSION_DENIED` y
  `MICROPHONE_PERMISSION_DENIED`. Cámara y micrófono están en «not_determined»: aún
  no se ha pedido permiso.
- **Firma:** `codesign` muestra `Signature=adhoc` y el requisito
  `cdhash H"d287add6…"`, que cambia con cada compilación. Que se pierdan los
  permisos al recompilar es una deducción; no se probó.

### D5

**Los controles de audio se desplazan** · captura: `05-botones-pulso-desaparecen.jpg`

1. Añade el tono y el pulso de prueba.
2. Pulsa «Silenciar» en el tono.
3. Pulsa «Filtros» del pulso donde estaba antes.

- **Esperado:** los controles no se mueven.
- **Real:** aparece la línea «Recibiendo audio · Silenciado» y todo baja. La fila
  «Silenciar / 0 dB / Filtros» del pulso queda fuera de la vista hasta desplazar la
  lista. El clic cayó en el fader, que pasó de −6 a −7 dB durante la grabación.

### D6

**«Filtros» no lleva a los filtros** · captura: `05-filtros-abre-arriba.jpg`

1. Con dos entradas, pulsa «Filtros» en el pulso.

- **Esperado:** ver los filtros de ese canal.
- **Real:** se abre «Mixer de audio» por arriba, en «Revisar permiso de micrófono» y
  «Añadir tono de prueba». La sección está abierta más abajo, fuera de la vista.
- El panel tapa los medidores del canal que se ajusta. Los valores solo cambian con
  −−, −, + y ++; no se pueden escribir.

### D7

**Biblioteca de grabaciones** · captura: `03-biblioteca.jpg`

- **Esperado:** fecha, duración, miniatura y un nombre reconocible.
- **Real:** `motive-1798471024917999.mp4 · Por verificar · 9.4 MiB`. No se puede
  renombrar.

### D8

**Accesibilidad**

- **Pasos:** ejecuta la acción de accesibilidad «pulsar» sobre «Biblioteca», «Añadir
  fuente» o «Mi producción».
- **Esperado:** se abre el panel. **Real:** no pasa nada; con el ratón sí. El botón
  «9:16» sí respondió.
- Sin etiqueta: tema, ajustes, perfiles, panel de escenas y ajustes de audio.
- No se probó con VoiceOver encendido.

### D9

**Textos internos y detalles visuales**

- Cambiar de escena durante una transición muestra
  `TRANSITION_BUSY · TRANSITION_BUSY`.
- El aviso de transición dice «running → scene-2 · 100%» o «Transición: completed ·
  destino scene-2».
- La lista de vídeos del stinger muestra `asset-506359668512 · 960 × 540 · 1.2 s`,
  sin el nombre del archivo (`02-stinger.jpg`).
- El aviso de transición empuja las miniaturas de escena hacia abajo mientras dura,
  así que un segundo clic rápido puede fallar.
- En «Perfiles de salida», «Eliminar…» queda cortado (`03-perfil-recortado.jpg`).
- Varios paneles son bajos aunque sobre espacio, y esconden su botón principal.
- «Guardar Client ID» con el campo vacío responde «Client ID guardado en la
  configuración local de Motive». No guarda nada (`06-client-id-vacio.jpg`).
- Añadir el micrófono sin permiso muestra
  `MICROPHONE_PERMISSION_DENIED · MICROPHONE_PERMISSION_DENIED`
  (`07-microfono-sin-permiso.jpg`).
- «Añadir fuente → Ventana» sin permiso dice «No hay dispositivos disponibles», al
  final de la lista (`07-ventana-sin-permiso.jpg`). Las cámaras salen bajo el título
  «Fuentes sin capas · liberar recursos» (`07-webcam-lista.jpg`).
- Un destino caído muestra «Falló: OUTPUT_CONNECT_FAILED», aunque el aviso de debajo
  sí explica qué hacer (`12-panel-varios-destinos.jpg`).
- Los subtítulos salen por defecto encima del overlay por defecto
  (`13-subtitulos-cuadros.png`).
- El panel de subtítulos decía «La última grabación tiene su .srt y su .vtt», pero las
  tres últimas no los tenían. Tampoco avisa si la escena actual no tiene la capa de
  subtítulos.
- El editor de clips ofrece las capas de la escena actual, no las de la grabación. Para
  un vídeo sin alertas propuso «Alertas» (`10-editor-dos-regiones.jpg`).
- El encuadre «Centro» corta los subtítulos quemados: quedó «o sale de este equipo»
  (`10-editor-centro.jpg`).
- En «Fondo virtual», los vídeos propios salen como recuadros negros llamados «Vídeo».
- Al quitar un filtro o marcar un destino, la lista cambia de alto y el siguiente clic
  cae en otro control. Me pasó en ambos casos; el primero acabó en «Subir capa».
- Cambiar el estilo del chat justo cuando una alerta entra o sale se rechaza por la CLI
  con «No se pudo completar. Revisa el estado y vuelve a intentarlo», sin decir que hay
  que esperar. Con la alerta quieta sí se aplica.
- Las cortinillas se eligen por nombre, sin miniatura (`02-lista-cortinillas.jpg`).
- Las escenas que no están en uso muestran «Sin vista previa».
- «Biblioteca» se reabre en la última capa editada, aunque sea de otra escena. Tras
  otro cambio pide «Recarga» y bloquea «Aplicar propiedades».
- X y ancho muestran decimales cortados, como `76.3745`.

### D10

**«Subir capa» deja dos capas con el mismo orden** · capturas: `08-subir-capa.jpg` y
`08-subir-capa-grabacion.png` · archivo: `motive-1798480626497477.mkv`

1. En la escena inicial, abre el menú «…» de «Principal», que ocupa todo el cuadro.
2. Pulsa «Subir capa» una vez.

- **Esperado:** «Principal» tapa a «Overlay», como indica la lista.
- **Real:** la lista muestra «Principal» encima de «Overlay», pero el overlay se sigue
  viendo. Grabé con ese mismo orden, puesto por la CLI, y también sale en el archivo.
- **Causa:** `src/ui/studio/panels.rs:134` suma 1 al orden sin mover la otra capa. Las
  dos quedan en 1, y lista y vídeo resuelven el empate al revés.
- **Comprobación:** con un orden único (3), el overlay sí queda tapado en el archivo.
- **Rodeo:** pulsar «Subir capa» otra vez. Es una deducción; no se probó con el botón.

### D11

**La cabecera se desborda** · captura: `10-cabecera-desbordada.jpg`

1. Con la ventana a 1440 puntos de ancho, activa el búfer de repetición.

- **Esperado:** se ven todos los botones.
- **Real:** aparecen «Guardar repetición» y «Crear clip», y del botón «Salidas» solo
  queda la flecha. «Listo» queda pegado a «Mi producción».

## 1. Básico

**Pasa.** Se veían el patrón y el cuadrado en movimiento. Creé el overlay de texto
«Prueba QA ñá», grabé un MKV y lo detuve.

- `motive-1798471024917999.mkv`: 31,8 s, 955 cuadros, H.264 960×540 y AAC. El texto y
  las tildes se ven en el cuadro (`01-frame-mkv.png`).
- Duró 31,8 s y no 10 s porque mi primer clic cayó fuera de la confirmación de
  parada.

## 2. Transiciones

**Pasan los 7 tipos**, comprobados en los cuadros (`02-transiciones-cuadros.png`):
corte, fundido, deslizar, barrer, fundido a color, cortinilla luma «Iris» y stinger.

- `motive-1798471379094702.mkv`: 195,6 s, 5868 cuadros.
- El stinger era un WebM VP9 con transparencia creado para la prueba. Lo importé por
  la CLI porque el panel Abrir de macOS no se puede manejar en segundo plano: **la
  importación desde la interfaz no está probada**.
- Una duración fuera de rango y un color inválido se rechazan con mensajes claros.
- De las cortinillas solo se comprobó «Iris».

## 3. Formatos

**Pasa.**

| Prueba | Archivo | Resultado |
|---|---|---|
| MP4 híbrido con pausa | `motive-1798471643095388.mp4` | 24,7 s, H.264. En pausa no avanzan los cuadros ni el tiempo |
| MOV híbrido | `motive-1798471711664210.mov` | 8,5 s, H.264 |
| HEVC | `motive-1798471740806672.mov` | 8,0 s, `hvc1` por hardware |
| Convertir a MP4 | `motive-1798471024917999.mp4` | 955 cuadros, como el MKV. El original no cambió (mismo SHA-1) |

La pausa se ve bien indicada (`03-pausa.jpg`). No se probaron MP4 y MOV normales ni
AV1.

## 4. Modo estudio, repetición y atajos

**Modo estudio: pasa.** Vista previa y Programa son independientes
(`04-modo-estudio.jpg`). Moví el overlay en Vista previa mientras grababa: el
movimiento no aparece en el archivo hasta pulsar «Transición»
(`04-estudio-cuadros.png`, `motive-1798471852498285.mov`, 69,4 s).

**Búfer de repetición: pasa.** Configurado a 15 s, guardó dos archivos:

| Guardado | Archivo | Duración |
|---|---|---|
| Con el botón | `motive-1798471974897847.mkv` | 14,6 s |
| Con el atajo global | `motive-1798472064232705.mkv` | 14,0 s |

**Atajo global: pasa.** Asigné ⌃⌥⌘P a «Guardar repetición» y lo pulsé con TextEdit
delante. Motive mostró «Atajo · save_replay» y creó el archivo
(`04-atajo-con-textedit-delante.jpg`). Repetir la combinación en otra acción se
rechaza con un mensaje claro. No se probaron las demás acciones.

## 5. Audio

**Pasa**, con los defectos 6 y 7. Medidas sobre el pulso de −12 dBFS:

| Prueba | Por | Resultado |
|---|---|---|
| Medidores | Ventana | Tono −30 y pulso −18 dBFS con el fader en −6 dB: exacto (`05-medidores.jpg`) |
| Compresor 10:1, umbral −18 | Ventana | Reduce 4,4 dB y lo muestra en vivo |
| Limitador, techo −16 | Ventana | Pico de salida −16,0 dBFS |
| Puerta de ruido, apertura −6 | Ventana | Cierra: silencio total. La tarjeta dice «cerrado» |
| Anular la puerta | Ventana | La señal vuelve. La tarjeta dice «En bypass» |
| Reordenar | Ventana | El limitador pasa delante del compresor |
| Sincronía +100 ms | Ventana | Se aplica |
| Balance a cada lado | CLI y archivo | Suena solo el canal elegido |
| Sincronía 100 → 600 ms | CLI y archivo | El pulso se desplaza 500 ms |
| «Solo monitor» | CLI y archivo | El canal desaparece de la grabación |
| «Monitor y salida» | CLI y archivo | El canal vuelve a la grabación |
| Botones de balance | Ventana | Dos pasos a la izquierda: «izquierda 40 %», −17,0 y −22,8 dBFS |
| «Mezclar a mono» y «Centro» | Ventana | Se aplican |
| Botones de monitor | Ventana | «Monitor y salida» y «Apagada» se aplican (`05-balance-monitor.jpg`) |

Archivo: `motive-1798473291320446.mov`, 31,1 s. La app indica que el monitor estaba
activo, pero **nadie confirmó de oído que sonara**.

## 6. Cuentas conectadas

**Las tarjetas pasan; conectar no se probó.** Recorrí las cuatro en la ventana hasta
donde llegan sin Client ID. No inicié sesión, no escribí ningún dato y no abrí las
consolas de desarrolladores.

- Twitch, YouTube y Kick muestran «Falta configurar» y los pasos numerados. «Conectar
  cuenta» queda desactivado. TikTok muestra «Flujo manual» y «Crear destino manual».
- Los textos son claros y avisan de que conectar una cuenta nunca inicia una emisión.
- Capturas: `06-cuentas.jpg`, `06-twitch.jpg`, `06-youtube.jpg`, `06-kick.jpg` y
  `06-tiktok.jpg`.

Lo que la app pide al propietario:

| Plataforma | Dónde | Qué pide |
|---|---|---|
| Twitch | `dev.twitch.tv/console/apps` | Registrar una app de tipo «Public», con redirección `http://localhost`, y pegar su **Client ID**. Sin secreto |
| YouTube | `console.cloud.google.com/apis/credentials` | Un proyecto con «YouTube Data API v3», un cliente OAuth «App de escritorio» y su cuenta como usuario de prueba. Pegar el **Client ID**; el secreto, solo si Google lo exige. El canal debe tener directos habilitados |
| Kick | `kick.com/settings/developer` | Verificación en dos pasos, una app con retorno exacto `http://localhost:47821/callback`, su **Client ID** y su **client secret** |
| TikTok | `tiktok.com/live/producer` | Sin conexión de cuenta: copiar a mano la URL del servidor y la clave en un destino RTMPS |

- Twitch caduca a los 30 días sin renovar. YouTube, a los 7 si la app está en
  «Testing».
- **Bloqueo previsto:** según `docs/h23-connectors.md`, el llavero necesita una copia
  firmada con identidad propia y esta Mac no tiene ninguna. Conviene resolverlo antes
  de registrar las apps.

## 7. Dispositivos reales

**Falla por permisos** (defecto 3). No apareció ningún aviso de macOS y no aprobé
nada.

- La ventana controlada se abre y aparece en la lista como «Motive — Fuente
  controlada». Al añadirla: `SCREEN_PERMISSION_DENIED`.
- Se detectan la FaceTime HD y el micrófono del MacBook. Al añadirlos, permiso
  denegado.
- Por la ventana pasa lo mismo: «Ventana» no lista nada, el micrófono se rechaza y
  las cámaras se listan. No añadí ninguna cámara desde ahí.
- La app solo pide permisos con los botones «Revisar permiso…», que no pulsé. Por eso no
  se sabe qué app nombraría el aviso de macOS.

## 8. Filtros de vídeo

**Falla** al añadir recorte o escala durante una grabación (defecto 1). Lo demás pasa.
Esta tabla se hizo por la CLI sobre el patrón y se comprobó en los cuadros grabados.

| Prueba, durante la grabación | Resultado |
|---|---|
| Clave de croma | «Verde» borra la franja verdosa; con color propio, borra la azul |
| Corrección de color, saturación −1 | Queda en grises |
| Recorte, 320 px por la izquierda | Recorta y centra la imagen |
| LUT incluido «Blanco y negro» | Se aplica |
| LUT `.cube` importado, que invierte colores | Se aplica |
| Desenfoque, radio 24 | Desenfoca el patrón; el overlay sigue nítido |
| Máscara PNG importada | Oculta la mitad derecha |
| Reordenar máscara y recorte | El resultado cambia, como debe |
| Desactivar la máscara | Deja de afectar y conserva su sitio |
| Quitar todo | Vuelve la imagen original |

- Cuadros: `08-filtros-cuadros.png` y `08-orden-cuadros.png`.
- Archivos: `motive-1798473559735928.mkv` (cortado a los 15,9 s por el defecto 1) y
  `motive-1798474136142552.mkv` (7,8 s, con el recorte puesto antes de grabar).
- **En la ventana, con las salidas detenidas, pasa:** añadir «Corrección de color» y
  «Desenfoque», arrastrar «Tono» y «Saturación» con el resultado en vivo
  (`08-deslizadores.jpg`), reordenar, desactivar y quitar.
- **Sin probar:** el selector de archivos. El LUT y la máscara se importaron con
  `import_asset`.

## 9. Chat y alertas

**Pasa.** Usé los eventos de prueba de Motive, sin cuentas y con la conexión
a MOTIVE Connect apagada. La tabla se hizo por la CLI y se ve en los cuadros (`09-chat-alertas-cuadros.png`,
`motive-1798474359384579.mkv`, 48 s).

| Prueba, durante la grabación | Resultado |
|---|---|
| Tres mensajes de chat | Entran abajo y suben; el emoji se ve bien |
| Seguimiento, suscripción, suscripción regalada, Bits y regalo | Salen las cinco, con su texto |
| Varias alertas pedidas a la vez | Hacen cola y salen de una en una |
| Borrar el chat | Desaparece del vídeo |
| Mínimo de Bits por encima de la prueba | Se rechaza y explica que revises el mínimo |
| Probar sin activar las alertas | «Activa las alertas antes de probar una» |
| Cambiar el estilo del chat con otra salida activa | Funciona si no hay una alerta en pantalla |

- Con el tamaño inicial, el texto del chat se ve muy pequeño en 960×540.
- **En la ventana pasa:** añadir el chat y la alerta, «Probar mensaje», los estilos
  «Panel» y «Solo texto», «Activar alertas», «Probar» en dos tipos y abrir «Ajustar»
  (`09-panel-chat-alertas.jpg`).
- **Sin probar:** una cuenta real y la conexión con MOTIVE Connect.

## 10. Clips verticales

**Pasa.** Los clips son MP4 H.264 y AAC de 1080×1920 y decodifican enteros.
La carpeta conserva los originales; el que se comprobó no cambió (mismo SHA-256).

| Prueba | Resultado |
|---|---|
| Centro | 6,0 s, 180 cuadros |
| Seguir una capa | 6,0 s; el overlay queda entero |
| Dos regiones: todo y centro | 6,0 s |
| Dos regiones: capa y centro | 6,0 s |
| Original HEVC en MOV | 5,0 s, 150 cuadros |
| Cancelar al 20 % | Se cancela y borra el archivo parcial |
| Rango de 0,5 s, rango fuera del vídeo y capa inexistente | Los tres se rechazan con su código |
| «Crear clip» rápido con el búfer activo | Guarda la repetición y un clip de 9,3 s |
| «Crear clip» rápido sin búfer | Pide activar el búfer |

- Cuadros de los cinco primeros: `10-clips-cuadros.png`.
- Los clips de 6 s tardaron entre 5 y 27 s. La Mac estaba muy cargada (87 de media), así
  que esos tiempos no sirven para juzgar el rendimiento.
- **En la ventana pasa:** arrastré los dos extremos del rango de 0:05.6 a 0:15.8, con
  vista previa, probé los tres encuadres y pulsé «Crear clip».
  `motive-1798480712701188-clip.mp4` dura 10,2 s, 306 cuadros, sin saltos.
- **«Crear clip» de la cabecera pasa:** con el búfer activo muestra el avance y crea
  `motive-1798480825138473-clip.mp4`, 19,9 s y 596 cuadros.

## 11. Fondo virtual

**Pasa** con dos vídeos propios: una tela verde y una persona dibujada. No se probó con
una cámara ni con una persona real.

- **Ventana:** el interruptor «Cambia lo que hay detrás de ti» puso la playa al momento.
  Funcionan los dos modos, «Atardecer» y «Ajuste del borde». El color de la tela se
  detectó solo (`11-panel-fondo-virtual.jpg`, `11-panel-pantalla-verde.jpg`).
- **Grabando, por la CLI:** siete cambios de fondo, entre ellos desenfoque, color,
  imagen propia y apagado, no cortaron la grabación. `motive-1798480170744817.mkv`:
  15,7 s, 472 cuadros, sin saltos (`11-fondo-virtual-cuadros.png`).
- Alrededor del pelo y el cuello quedan restos oscuros. Al ser un dibujo, no sirve para
  juzgar la calidad con una persona.
- Por la CLI, detectar el color sin tela verde y pedir desenfoque con pantalla verde se
  rechazan, pero con el mensaje en inglés.

## 12. Varios destinos a la vez

**Pasa**, solo con receptores propios en `127.0.0.1`. No se emitió a ningún servidor
externo.

| Prueba | Resultado |
|---|---|
| RTMP, SRT, WHIP y grabación a la vez, por la CLI | Activos en 0,8 s con un solo codificador |
| Recibido frente a enviado | RTMP 424 de 425 cuadros; SRT 472 de 477; WHIP 418 de 418. Sin errores |
| Cerrar el receptor RTMP | Lo detecta en 0,1 s; los demás y la grabación siguen |
| Detener solo SRT | WHIP sigue |
| Emisión simple al mismo tiempo | Se rechaza y explica por qué |
| Tarjeta «Varios destinos a la vez» en «Salidas» | Elegir, transmitir, recuperar y detener funcionan |

- Grabación: `motive-1798480213874015.mkv`, 26,1 s, 783 cuadros, sin saltos.
- **En la ventana solo recibió RTMP** (847 cuadros). SRT falló porque mi receptor no
  llegó a arrancar. La app lo aisló bien: RTMP siguió en vivo y SRT ofreció
  «Recuperar» (`12-panel-varios-destinos.jpg`).

## 13. Subtítulos en vivo

**Pasa** con una voz sintética de macOS. No se probó con un micrófono. No apareció ningún
aviso de permisos.

- `motive-1798480380591412.mkv`, 26,3 s, con sus `.srt` y `.vtt` de 8 entradas y texto
  correcto. El texto aparece a los 0,8 s y queda firme a los 2,1 s.
- Con un tono en vez de voz no escribe nada ni crea archivos.
- Sin entrada de audio, o con un idioma sin modelo (Español de España), lo explica con
  un mensaje claro.
- **Ventana:** encender, apagar y el aviso «Subtítulos · escuchando» funcionan
  (`13-panel-subtitulos.jpg`).

## 14. Cierre y arranque limpios

**Pasa.** Envié `kill -TERM` a la app mientras grababa.

- Se cerró en 1,2 s y retiró su socket.
- `motive-1798480327801115.mkv`: 18,4 s, 550 cuadros, decodifica entero.
- `open` la devolvió en 0,7 s, sin pasos manuales. Abrirla dos veces no crea otra copia.
- No se probó un cierre forzado con `kill -KILL`.

## 15. Aviso de captura en blanco

**No se pudo probar.** Hace falta capturar una ventana, y la app no tiene el permiso de
grabación de pantalla.

## Qué no se pudo probar

| Qué | Por qué |
|---|---|
| Conectar una cuenta real | Son pasos del propietario |
| Imagen real de ventana o cámara, y sonido del micrófono | Faltan permisos |
| Aviso de captura en blanco | Falta el permiso de pantalla |
| Aviso de permisos de macOS y qué app nombra | Solo sale con «Revisar permiso…», que no pulsé |
| Oír el monitor de audio | Hace falta una persona |
| Fondo virtual y subtítulos con una persona real | Faltan cámara y micrófono |
| Emitir a una plataforma | Es un paso del propietario |
| Importar un vídeo, un LUT, una máscara o un fondo desde la interfaz | El panel Abrir no se maneja en segundo plano |
| «Mi producción → Abrir ventana controlada» desde el menú | No se llegó a pulsar; se abrió por la CLI |
| Mover la ventana desde la cabecera | Dos intentos sin efecto, uno empezado sobre los iconos: no concluyente |

## Notas

- **No es un defecto:** la ventana pareció congelarse varias veces
  (`05-ventana-congelada.jpg`). Otras sesiones abrían su propio Motive justo encima y
  macOS deja de pintar una ventana tapada. El núcleo seguía respondiendo.
- **La app no es autónoma:** busca libobs en `.deps/`, fuera del bundle. A las 10:18
  un arranque abortó porque ese enlace estaba roto
  (`motive-2026-12-28-101824.ips`); ya se corrigió en `a0b6443`.
- **Socket viejo tras un cierre:** otra sesión informó de que la app no volvía a abrir
  hasta borrar `var/run/motive.sock`. Con `328585b` no ocurre tras `kill -TERM`
  (punto 14). Tras un cierre forzado no se probó.
- **Interrupción ajena:** entre las 10:20 y las 10:37 otra sesión restauró la carpeta de
  OBS. Ningún defecto de esta lista depende de ese corte. A las 11:05 la app se
  recompiló y se reinició, y con ello se perdió la sesión de prueba, que no se había
  guardado.
- **Estado final:** app abierta con `328585b` en una sesión limpia, sin filtros ni salidas
  activas. Quedan estas huellas de la prueba:
  - Importados: `stinger-qa.webm`, `qa-invertir.cube`, `qa-mascara.png`, `qa-verde.mp4` y
    `qa-persona.mp4`.
  - Los subtítulos quedaron configurados en Español (México) y con la entrada `audio-1`,
    que ya no existe.
  - `var/connectors/config.json` tiene una entrada vacía de Twitch.
  - Hay varias grabaciones y clips cortos, y TextEdit con un documento vacío.
