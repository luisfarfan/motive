# H23 — congelamiento de una ventana externa al cambiar el foco (H17 B10 / CAP-01)

28 de diciembre de 2026. Rama `claude/fix-focus-freeze-56e771`, base `2f06297`.
MacBookPro18,1 (M1 Pro), macOS 26.6.2 (25G83), OBS 33.0.1.

## Resultado

**CAP-01 sigue abierto. No se ha cambiado el producto.**

- **El foco por sí solo no congela la captura en esta Mac.** Con Stage Manager
  apagado, el contenido avanzó en todos los cambios de foco confirmados, con el
  módulo original de OBS, con el de Motive y sin OBS.
- **La suspensión nace en macOS.** Al minimizar, un cliente de ScreenCaptureKit
  sin OBS ni Motive recibe `suspended` y deja de recibir superficies. OBS y los
  parches de Motive no son necesarios para producirla.
- **Qué función de macOS suspendió la ventana en H15 y H17 no está demostrado.**
  Stage Manager es la hipótesis más fuerte (sección 4). Aquí está apagado y
  encenderlo es un ajuste global que solo puede cambiar el propietario.
- **Crear otro stream no recupera una ventana minimizada:** el nuevo nace
  `suspended`. No se añade una reconexión automática que no ayudaría.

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

## 4. Causa: qué se sabe

Descartado como causa necesaria o suficiente en estas pruebas:

- el cambio de foco, la oclusión total y el cambio de Space, por sí solos;
- los parches de Motive y el módulo de OBS, como condición para que haya `suspended`;
- el productor: en H17 seguía dibujando.

A favor de Stage Manager:

1. `join-all` evitó el congelamiento en H15. Apple documenta que esa opción permite
   a la ventana unirse a los conjuntos de otras apps.
2. H14 vio la ventana como miniatura inclinada y con bounds de 196×97.
3. En H17 los bounds cambiaron solo para WindowServer mientras otra app tenía el foco.
4. Con Stage Manager apagado, la misma secuencia no falla.

Falta lo decisivo: encenderlo y ver aparecer y desaparecer el fallo. H20 tampoco
lo reprodujo, y su estado se desconoce. Hasta entonces es una inferencia.

## 5. Decisiones

- No se toca `native/`, `src/` ni los parches: no hay causa demostrada.
- No se añade reconexión automática. No ayuda con la ventana minimizada y el
  lifetime asíncrono de SCStream sigue sin barrera (H21).
- Se conserva lo existente: aviso `CAPTURE_SUSPENDED`, rechazo al iniciar y escena
  segura si está configurada. Sin escena segura, una suspensión con la ventana aún
  en la lista deja la última imagen en la grabación, con aviso.
- No se usó el lock físico canónico: vive en el checkout principal, fuera del
  alcance de esta rama. Los ensayos esperan a que teclado y ratón estén quietos.
- **Permiso de pantalla:** no se pidió ni se cambió. Los procesos lanzados desde
  esta sesión pasan `CGPreflightScreenCaptureAccess`; se interpreta que macOS los
  atribuye a la app Claude, que ya lo tenía. Motive abierto por su cuenta puede
  necesitar su propio permiso. Solo se capturaron ventanas de las fixtures.

## 6. Lo que debe hacer el propietario

1. Ajustes del Sistema → Escritorio y Dock → activar **Stage Manager**.
2. Avisar a la sesión y dejar teclado y ratón quietos unos tres minutos.
3. Volver a apagarlo al terminar, si se desea.

La sesión ejecuta entonces, uno detrás de otro, en este worktree:

```sh
python3 scripts/fixtures/build_h23_fixtures.py
python3 scripts/h23_scenarios.py --target h21 --plan stage --require-stage-manager --output var/evidence/h23-stage-default
python3 scripts/h23_scenarios.py --target h21 --plan stage --arm join-all --require-stage-manager --output var/evidence/h23-stage-joinall
python3 scripts/verify_h23_focus_freeze.py --variant upstream --output var/evidence/h23-stage-upstream
python3 scripts/verify_h23_focus_freeze.py --variant motive --output var/evidence/h23-stage-motive
```

Aquí `--arm` cambia la ventana que **toma** el foco, no la capturada.

| Resultado con Stage Manager | Conclusión y paso siguiente |
|---|---|
| `default` congela, `join-all` no | Causa demostrada. El arreglo candidato es que la ventana de Motive use `canJoinAllApplications`, para no apartar la ventana capturada; hay que probarlo en Motive |
| Ambos congelan | Causa demostrada, sin arreglo desde la ventana de Motive. Explicarlo en el aviso y recomendar escena segura |
| Ninguno congela | Stage Manager queda descartado para esta secuencia; buscar otra hipótesis |

Ese arreglo solo cubriría el paso a Motive. Al cambiar a cualquier otra app, Stage
Manager seguiría apartando la ventana capturada.

## 7. Verificación

- `RUSTUP_TOOLCHAIN=1.99.1 cargo test --locked`: 137 pruebas, 0 fallos.
- Sin verificar: Stage Manager encendido, RTMP, Mission Control a través de Motive y tomas largas. Las grabaciones duran unos 30 s.
