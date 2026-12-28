# H23 — congelamiento de una ventana externa al cambiar el foco (H17 B10 / CAP-01)

28 de diciembre de 2026. Rama `claude/fix-focus-freeze-56e771`, base `2f06297`.
MacBookPro18,1 (M1 Pro), macOS 26.6.2 (25G83), OBS 33.0.1.

## Resultado

**Con Stage Manager encendido, el fallo se reproduce y volver a Motive ya no lo
provoca. CAP-01 no queda cerrado: pasar a una tercera app sigue sin cubrir.**

- **Causa del fallo reproducido:** al activar una app, Stage Manager aparta las
  ventanas de las demás. ScreenCaptureKit deja entonces de entregar el contenido
  de la ventana capturada. Ocurre sin OBS y con los módulos `upstream` y `motive`.
- **Arreglo:** la ventana principal de Motive puede compartir escenario con otras
  apps (`canJoinAllApplications`). Las grabaciones con cambios de foco repetidos
  pasan con ambos módulos.
- **Sin cubrir:** al pasar a una app que no sea Motive, la ventana capturada se
  aparta igual. Motive no avisa: informó `receiving` con la imagen vacía.
- **Relación con H15/H17:** misma reacción a `join-all`, distinta forma. Allí hubo
  `suspended` y última imagen retenida; aquí, `complete` e imagen vacía. No está
  demostrado que sea exactamente el mismo fallo.
- **El foco por sí solo no congela:** con Stage Manager apagado, el contenido
  avanzó en todos los cambios de foco confirmados.

## 1. Lo ya establecido

| Etapa | Ensayo | Qué mostró |
|---|---|---|
| H14 | Fixture AppKit | `suspended`, cero superficies. La herramienta de UI la veía como miniatura inclinada |
| H14 | Ventana GPUI propia | Avanza; no resuelve el caso anterior |
| H14 B3 | A→B→A, `default` / `join-all` | Inconcluso, foco sin corroborar. En A1 la ventana medía 196×97 para WindowServer |
| H15 B3/B4 | `default`, foco corroborado | FAIL: ~15,4 s congelados con Motive al frente |
| H15 B3 | `join-all`, mismo recorrido | PASS en las tres fases; solo cambia `collectionBehavior` de la fixture |
| H17 B7 | `default`, dos tomas | FAIL: 15,4/15,6 s. 29 muestras `suspended`; los bounds de WindowServer cambian y los de AppKit no |
| H17 B9/B10 | Ventana recreada, 0×0 y −3812 | Fallo distinto, corregido con el rechazo de geometría. B10 no repitió el foco |
| H20 C1r4 | Módulos `upstream` y `motive` | Ambos PASS: no reproducido en esa secuencia |
| H21 C4/C8 | Minimizar, fullscreen, Spaces | Minimizar da `suspended`; al restaurar vuelven superficies en el mismo stream |

Los registros no dicen si Stage Manager estaba encendido en H20. H14 sí menciona
«el entorno de Stage Manager ya existente» en la Mac de entonces. La evidencia
original de `var/evidence` de H14–H21 no está en esta Mac: solo se pudieron leer
los informes.

## 2. Ensayos sin OBS ni Motive

`scripts/fixtures/h23_sck_probe.m` abre un `SCStream` sobre una ventana de las
fixtures propias, con el filtro, el intervalo a 30 FPS y la cola de OBS. Usa BGRA
en lugar de RGBAHalf para leer píxeles. Registra cada cambio de estado, los
callbacks del delegate, los bounds de WindowServer y el contador de 16 bits leído
de la imagen. `scripts/h23_scenarios.py` conduce las fases.

| Situación | Estado SCK | Superficies | Contador (ticks / esperados) | WindowServer |
|---|---|---:|---:|---|
| Fixture al frente | complete, idle | 145 | 47 / 47 | 680×272, visible |
| Otra app al frente | complete | 144 | 45 / 45 | 680×272, visible |
| Tapada por completo | complete | 45 | 45 / 45 | 680×272, visible |
| Otra app en fullscreen (otro Space) | complete | 45 | 44 / 44 | 680×272, fuera de pantalla |
| Mission Control | complete | 148 | 0 / 46 | 188×85, visible |
| Minimizada | **suspended** | **0** | **0 / 45** | sin ventana en la lista |
| Restaurada, mismo stream | complete | 140 | 44 / 44 | 600×272, visible |

Tapada o en otro Space llegan unas 10 superficies por segundo, el ritmo del
contenido, y no se pierde ningún tick.

**Minimizar.** `suspended` llegó en las tres tomas analizadas al empezar la animación, 31–51 ms
antes de la primera muestra con bounds reducidos (muestreo de 100 ms). En la toma
sin segundo cliente, `complete` volvió al terminar la animación de restaurar.

**Mission Control.** macOS entrega superficies `complete` sin ningún píxel opaco
(área pintada 0×0). Motive las clasificaría como `receiving`. Es un fallo distinto
de CAP-01, y confirma que ver bounds reducidos no basta para diagnosticar
`suspended`. No se grabó este caso a través de Motive.

**Segundo stream durante la suspensión.** Recibió un único callback `suspended` y
cero superficies (tres tomas).

**Dos clientes a la vez.** Al terminar el segundo proceso, el primero recibió
`didStopWithError` −3805 (conexión interrumpida) en 5 de 5 tomas, dos de ellas con
la ventana normal al frente. Ambos procesos comparten ejecutable y app
responsable, así que no se generaliza a otras parejas. Por eso, en las otras tres,
de minimizar, la fase «restaurada» no cuenta como recuperación fallida.

## 3. Ensayos con Motive

`scripts/verify_h23_focus_freeze.py` usa la compilación debug de esta rama en un
bundle con identificador propio, graba MKV 1080p30 con tono, alterna el foco tres
veces y decodifica el archivo entero. Lee el contador en uno de cada seis frames.

| Medida | `motive` | `upstream` |
|---|---:|---:|
| Fases con foco corroborado | 7 / 7 | 7 / 7 |
| Frames, decodificación sin errores | 905 | 905 |
| Salto máximo de PTS | 34 ms | 34 ms |
| Muestras ilegibles | 0 | 0 |
| Repetición del contador entre muestras | ninguna | ninguna |
| Estado SCK | 901 complete, 11 idle, 0 suspended | no observable |

SHA-256: módulo `motive` `1907c761…5aecf`, módulo `upstream` `188ec5f5…c7269`,
ejecutable `850f0a66…b89f6`, MKV `f76d7dc5…a4f5e` y `b4be04a2…aff88`.
Evidencia local en `var/evidence/h23-focus-{motive,upstream}-2/`.

Una toma previa (`h23-focus-motive-1`) queda **BLOCKED**: otra app tomó el foco en
tres fases. Su último tramo minimizó la ventana: Motive pasó por
`CAPTURE_SUSPENDED`, informó la fuente no disponible y detuvo la grabación. Al
restaurar, la misma fuente volvió a `receiving` sin recrearse y la grabación
siguió detenida, como manda la política actual.

Con el módulo `upstream` (`h23-minimize-upstream`) ocurrió lo mismo: fuente no
disponible y grabación detenida. El verificador marca FAIL porque tras la parada no
hay imagen que decodificar; las tres fases de foco previas avanzaron sin saltos.

No se ensayó la «ventana controlada» de Motive («Mi producción → Abrir ventana
controlada»): pertenece al propio proceso y no reproduce el caso externo.

### Con Stage Manager encendido

Ajuste activado por la sesión coordinadora con aprobación del propietario; esta
sesión solo lo leyó (`GloballyEnabled` = 1).

Stream sin OBS ni Motive. `--arm` cambia solo la ventana que **toma** el foco:

| Ventana que toma el foco | Fase | Estado SCK | Contador (ticks / esperados) | WindowServer | Área opaca |
|---|---|---|---:|---|---|
| `default` | capturada al frente | complete | 35 / 35 | 600×272 | 140×64 |
| `default` | otra app al frente | complete | **0 / 36** | 139×102 | **0×0** |
| `join-all` | capturada al frente | complete | 36 / 36 | 600×272 | 600×272 |
| `join-all` | otra app al frente | complete | 36 / 36 | 600×272 | 600×272 |
| `join-all` | vuelta | complete | 36 / 35 | 600×272 | 600×272 |

En la toma `default` la ventana ya estaba apartada al crear el stream, que nació a
139×102; de ahí el área de 140×64. Su fase de vuelta (0 / 36) no cuenta: el foco lo
tenía otra app. En la primera fase, una app ajena apareció al frente en algunas
muestras. Por eso la prueba principal son estas grabaciones con Motive:

| Medida | `motive` antes | `upstream` antes | `motive` con arreglo | `upstream` con arreglo |
|---|---:|---:|---:|---:|
| Veredicto | FAIL | BLOCKED | PASS | PASS |
| Fases con foco corroborado | 5 / 5 | 4 / 5 | 7 / 7 | 7 / 7 |
| Muestras ilegibles con Motive al frente | **28 / 28** | **27 / 27** | **0 / 43** | **0 / 41** |
| Muestras ilegibles con la ventana capturada al frente | 2 / 44 | 0 / 40 | 0 / 57 | 0 / 55 |
| Frames, decodificación sin errores | 659 | 647 | 927 | 912 |
| Salto máximo de PTS | 34 ms | 34 ms | 34 ms | 34 ms |

- Antes, la ventana desaparece de la imagen (fondo negro) cuando Motive está al
  frente y vuelve al activarla. Con el arreglo, el contador avanza en las 7 fases.
- `upstream` antes queda BLOCKED porque otra app estuvo al frente en parte de una
  fase. La otra fase con Motive al frente sí está corroborada: 14 / 14 ilegibles.
- Con la imagen vacía, Motive informó `receiving` o `static_or_unobserved`, sin
  aviso, y la grabación siguió activa.
- La Motive instalada del propietario estaba abierta durante estas grabaciones.

Ejecutable antes `5f2dacc9…`, con arreglo `01677321…`; mismos módulos que arriba.
Evidencia local en `var/evidence/h23-stage-{motive,upstream,fixed,fixed-upstream}-1/`
y `h23-stage-{default,join-all}/`.

## 4. Causa

Demostrado para el fallo reproducido aquí:

1. Con Stage Manager apagado, la secuencia no falla; encendido, falla.
2. Falla sin OBS y con ambos módulos: los parches de Motive no lo causan.
3. Cambiar solo `collectionBehavior` de la ventana que toma el foco lo evita, en
   la fixture y en Motive.
4. El fallo coincide con la reducción de la ventana a miniatura en WindowServer.

No demostrado: que H15 y H17 fueran este mismo caso. A favor están la miniatura de
196×97 de H14, los bounds que cambian solo para WindowServer y el PASS de `join-all`
en H15. En contra, el estado: allí `suspended`, aquí `complete`. Se desconoce por
qué difieren; tampoco consta si Stage Manager estaba encendido en H20.

## 5. Decisiones

- **Arreglo mínimo:** `motive_lifecycle_share_stage` en `native/lifecycle.m`, llamado
  una vez desde `src/main.rs` al abrir la ventana principal. No toca captura,
  salidas ni parches, y no reinicia nada.
- **Efecto visible:** con Stage Manager, la ventana de Motive puede quedar junto a
  las de otras apps. Apple indica que la opción también alcanza los Spaces de
  pantalla completa; ese comportamiento no se probó con Motive.
- **No se añade todavía un aviso para la tercera app.** El estado SCK no sirve
  porque sigue en `complete`. Hace falta otra señal, que la distinga de Mission
  Control y de un cambio normal de tamaño, y comprobarla con Stage Manager encendido.
- No se añade reconexión automática. No ayuda con la ventana minimizada y el
  lifetime asíncrono de SCStream sigue sin barrera (H21).
- Se conserva lo existente: aviso `CAPTURE_SUSPENDED`, rechazo al iniciar y escena
  segura si está configurada.
- No se usó el lock físico canónico: vive en el checkout principal, fuera del
  alcance de esta rama. Los ensayos esperan a que teclado y ratón estén quietos.
- **Permiso de pantalla:** no se pidió ni se cambió. Los procesos lanzados desde
  esta sesión pasan `CGPreflightScreenCaptureAccess`; se interpreta que macOS los
  atribuye a la app Claude, que ya lo tenía. Motive abierto por su cuenta puede
  necesitar su propio permiso. Solo se capturaron ventanas de las fixtures.

## 6. Repetir y continuar

Con Stage Manager encendido y teclado y ratón quietos, uno detrás de otro:

```sh
RUSTUP_TOOLCHAIN=1.99.1 cargo build --locked
python3 scripts/fixtures/build_h23_fixtures.py
python3 scripts/h23_scenarios.py --target h21 --plan stage --require-stage-manager --output var/evidence/NUEVA-1
python3 scripts/verify_h23_focus_freeze.py --variant motive --cycles 3 --seconds 4 --output var/evidence/NUEVA-2
```

Pendiente para cerrar CAP-01: detectar la ventana apartada por una tercera app,
informarla como fuente perdida y grabar ese recorrido. Mientras tanto, apagar Stage
Manager evita el fallo en las secuencias probadas.

## 7. Verificación

- `RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked`: 137 pruebas, 0 fallos, con el arreglo.
- Sin verificar: tercera app a través de Motive, pantalla completa y otros Spaces con
  el arreglo, RTMP, Mission Control a través de Motive y tomas largas. Las
  grabaciones duran entre 20 y 31 s. `cargo fmt` no está instalado en 1.99.1.
