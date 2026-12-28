# Pendientes de Motive

Estado al 28 de diciembre de 2026, al cerrar la tanda H23/H24. Todo lo terminado está
en `main`. El detalle de cada área está en su documento
`docs/h23-*.md` o `docs/h24-*.md`; aquí solo está lo que falta.

## 1. Pasos que solo puede hacer el propietario

| Qué | Para qué | Dónde se explica |
|---|---|---|
| Instalar en esta Mac el certificado de Apple Developer | Que macOS no trate cada compilación como una app nueva, y que el llavero acepte guardar cuentas y claves. **Conviene hacerlo antes que lo demás de esta tabla** | `h23-connectors.md`, `h23-qa.md` D3 y D4 |
| Dar a Motive permiso de grabación de pantalla, cámara y micrófono | Capturas reales, subtítulos y fondo virtual | `h23-qa.md` D3 |
| Registrar las apps de Twitch, YouTube y Kick y pegar sus Client ID (Kick pide también el secreto) | Conectar cuentas | `h23-qa.md`, punto 6 |

## 2. Defectos abiertos, por gravedad

Los números D son los de `h23-qa.md`, que tiene los pasos para reproducirlos.

1. **D2. Con una salida activa no se pueden mostrar, ocultar, añadir ni quitar capas.**
   También lo bloquea el búfer de repetición. Es una guarda deliberada en
   `src/core.rs`, así que primero hay que decidir cómo levantarla sin meter una fuente
   fría en directo.
2. **D10. «Subir capa» deja dos capas con el mismo orden** y la lista no coincide con el
   vídeo. Causa en `src/ui/studio/panels.rs:134`. Es un arreglo corto.
3. **Con Stage Manager, pasar a una tercera app deja en blanco la ventana capturada.**
   Motive avisa, pero no puede evitarlo. Volver a Motive sí está resuelto.
4. **D5. Silenciar un canal desplaza los controles de los demás**, y un clic puede
   caer en el fader durante una grabación.
5. **D6. «Filtros» de audio abre el panel lejos de los filtros.**
6. **D11. La cabecera se desborda** a 1440 puntos con el búfer de repetición activo.
7. **D7. La biblioteca de grabaciones** no muestra fecha, duración ni miniatura, y no
   deja renombrar.
8. **D8. Accesibilidad:** botones que no responden a VoiceOver e iconos sin etiqueta.
9. **D9. Textos internos o engañosos** y detalles visuales.

## 3. Arreglado, pendiente de comprobar

- **D1. Recortar o Escala detenían la grabación.** Arreglado; el guion completo pasó
  53 de 53 en `bc898e7`, y en la app instalada una grabación siguió tras añadir y quitar
  tres recortes y tres escalas por la CLI. Falta repetirlo por la ventana, durante una
  emisión y con capturas reales. La ronda larga no se completó: con la Mac muy cargada una orden no
  tuvo respuesta en 20 s y no se sabe por qué. Hay que repetirla con la Mac libre y
  revisar el límite de espera de 200 ms (`h23-video-filters.md` §10).
- **Congelamiento al cambiar de foco.** Falta una pasada limpia con la pantalla
  desbloqueada, Stage Manager encendido y ninguna otra app tomando el foco. También una
  prueba larga y otra emitiendo.
- **Segunda copia de Motive:** falta ver que la ventana existente pase al frente.
  `python3 scripts/verify_h23_clean_start.py second`.

## 4. Trabajo a medias

- **Responder rápido a agentes con Motive oculto, y que una entrada de audio cuente como
  captura.** Código escrito y **sin compilar** en `claude/fix-throttle-44f1b5`, commit
  `d270f4c`. No está en `main`. Falta compilar, medir y fusionar.

## 5. Nunca probado con uso real

- Emisión a Twitch, YouTube, Kick o TikTok, simple o a varios destinos.
- Conectar una cuenta real y el chat de una cuenta real con MOTIVE Connect.
- Fondo virtual con cámara y una persona; subtítulos y supresión de ruido con voz real.
- Oír el monitor de audio.
- Importar archivos con el panel Abrir desde la interfaz.
- Cuatro destinos a la vez, 1080p durante mucho tiempo y una conexión saturada.
- El paquete portátil con todo lo nuevo.

## 6. Funciones no hechas

- Cámara virtual: necesita el certificado y Xcode completo (`h23-studio-extras.md`).
- Fuente de navegador (H22, en laboratorio).
- Plantillas de escena.
- Asistente por voz o agente en vivo.
- Transición Move, sonido en el stinger y transiciones nuevas en Live Deck.
- Limitador en el máster (libobs no lo permite directamente), RIST y Facebook Live.
- App notarizada con instalador.

## 7. Documentación y limpieza

- `README.md`, `docs/plan.md` y `docs/decisions.md` siguen describiendo el estado
  anterior; por ejemplo, excluyen el multistream.
- `docs/h23-formats.md` aún lista el socket viejo como límite. Ya está resuelto.
- `scripts/bundle.py` se niega a compilar si hay cualquier proceso llamado `motive`,
  aunque sea de otra copia.
- Quedan los worktrees de esta tanda en `.claude/worktrees/`. Sus ramas están en `main`,
  salvo el commit de la sección 4.
- La prueba dejó recursos `qa-*`, `stinger-qa.webm` y grabaciones cortas en la app.

## Por dónde seguir

1. Certificado y permisos (sección 1).
2. Arreglar D10 y D2.
3. Una emisión privada real de principio a fin.
