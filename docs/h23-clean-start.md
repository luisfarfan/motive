# H23: arrancar siempre, cerrar en orden

Tras un `SIGTERM`, un `SIGKILL` o una caída, Motive no volvía a abrir hasta borrar
`run/motive.sock` a mano. `Server::start` nunca retiraba un socket existente y no
distinguía el de un proceso vivo del de uno muerto.

## Qué hace ahora

**Una sola instancia por carpeta de datos** (`src/instance.rs`). Antes de crear
ventana o motor, el arranque toma `flock` sobre `run/motive.lock`. El bloqueo es del
kernel y desaparece con el proceso, también con `SIGKILL`.

| Situación | Resultado |
| --- | --- |
| Bloqueo libre, sin socket | Arranca |
| Bloqueo libre, socket que rechaza la conexión tres veces | Lo borra, avisa `STALE_SOCKET_REMOVED` y arranca |
| Bloqueo libre, socket que responde (un Motive anterior a este cambio) | `ALREADY_RUNNING`; no toca el socket |
| Bloqueo ocupado y el estudio responde | `ALREADY_RUNNING` con su pid, código de salida 1; pide a la otra ventana que pase al frente |
| Bloqueo ocupado, cerrándose o sin responder | Espera hasta 5 s y arranca si queda libre; si no, `ALREADY_RUNNING` |
| La ruta existe y no es un socket | Error claro; no borra nada |

**`SIGTERM` y `SIGINT`** (`native/lifecycle.m`) siguen el mismo `request_shutdown` que
Salir, sin diálogo: detienen salidas, esperan a que terminen los archivos y retiran el
socket. Una segunda señal, un segundo o más después, termina el proceso en el acto. Si
la interfaz no atiende la primera en 15 s, también termina: un Motive congelado no debe
exigir `SIGKILL`.

**Restos de una muerte brusca.** Al arrancar, con el bloqueo tomado, borra solo los
temporales con los nombres exactos que genera Motive (`.import-…`, `picked-…`,
`.motive-….partial.mp4`, `.connectors-…tmp` y similares).

## Decisiones

- `motive.lock` no se borra nunca: borrarlo permitiría a dos arranques bloquear
  archivos distintos.
- `SIGINT` queda ignorado, no capturado, porque los hijos heredan solo lo ignorado.
  Ctrl-C llega a todo el grupo y mataría al multiplexor de OBS antes de cerrar el
  archivo. `SIGTERM` conserva su acción normal en los hijos.
- Si quien lanza Motive ya ignoraba la señal (`nohup`), se respeta.
- Pasar la ventana al frente es un mensaje local del socket, no una orden de
  producción: no aparece en las herramientas MCP.
- Una grabación sin terminar no se borra: es evidencia y suele reproducirse.
- Como en Salir, los cambios de proyecto sin guardar se pierden.

## Otros archivos revisados

Proyecto, perfiles, mezclador, preferencias, destinos, conexiones y catálogo se escriben
en un temporal y se renombran: una muerte deja el archivo anterior completo.
`assets/.lock` también es `flock`. `tone.wav` se reescribe en cada arranque. El proceso
de clips termina solo al perder a su padre. Revisado leyendo el código, no con una
muerte en mitad de cada escritura. Un temporal de recursos sí podía estorbar: su nombre
lleva el pid, y un pid repetido habría hecho fallar la siguiente importación.

## Verificación (28 de diciembre de 2026)

Instancia propia del worktree, patrón y tono internos, sin intervención manual entre
pasos. `RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked`: 266 pruebas, todas pasan; 7 son de
`src/instance.rs`.

```bash
python3 scripts/verify_h23_clean_start.py kill term second race signals cycles
```

Necesita `target/Motive.app` de este checkout. Se ejecutó por grupos; cada uno deja su
JSON en `var/evidence/h23/clean-start-*.json`.

| Grupo | Observado |
| --- | --- |
| `kill`: arrancar, `kill -9`, arrancar | El socket queda, `ctl` da `Connection refused (os error 61)` y el siguiente arranque responde en 1,1 s: `STALE_SOCKET_REMOVED`, `LEFTOVERS_REMOVED` |
| `term`: `kill -TERM` grabando en MKV, MP4 y MP4 híbrido | Salida 0 en 1,4–1,5 s, socket retirado, archivo de 4,1–4,2 s decodificado entero sin errores, arranque siguiente en 1,0–1,2 s |
| `term`: `SIGINT` a todo el grupo grabando en MKV | Salida 0 en 2,0 s, 4,1 s decodificados sin errores |
| `second`: segundo arranque mientras se graba | Rechazo en 0,05 s, código 1; la primera sigue grabando con el mismo socket y su archivo decodifica entero |
| `race`: seis arranques a la vez sobre un socket huérfano | Queda uno; cinco `ALREADY_RUNNING` |
| `cycles`: 20 ciclos de `kill -9` (10 en reposo, 5 grabando, 5 arrancando) | 20 de 20 vuelven, en 1,0–1,8 s; las 5 grabaciones decodifican sin errores |
| `signals`: `native/lifecycle.m` en un programa mínimo | Dueño congelado: termina a los 16 s. Segunda señal a 1,5 s: termina. Señal doble a 0,1 s: se cuenta como una |

Mensaje del segundo arranque:

```json
{"ok":false,"error":{"code":"ALREADY_RUNNING","message":"Motive ya está abierto (proceso 62731). Se usa la ventana existente."}}
```

## Sin verificar y límites

- **Pasar la ventana al frente:** la pantalla estaba bloqueada y ahí ninguna aplicación
  puede pasar al frente. Con la pantalla desbloqueada, `verify_h23_clean_start.py second`
  lo comprueba y falla si no ocurre.
- No se probó `open Motive.app` ni la app instalada; se lanzó el binario del bundle.
- El límite de 15 s y la segunda señal se probaron con el código nativo real, no
  congelando Motive.
- No se probó `SIGTERM` con una transmisión, un clip o una conversión en curso. Usan el
  mismo cierre que Salir.
- Con `kill -9` el multiplexor de OBS sobrevive y cierra el MKV. Si también muere, o en
  MP4 híbrido, el archivo puede quedar sin final; no hay reparación automática.
- `docs/h23-formats.md` aún describe el socket huérfano como límite conocido; ya no lo es.
  Varios verificadores antiguos siguen negándose a empezar si existe el socket.
