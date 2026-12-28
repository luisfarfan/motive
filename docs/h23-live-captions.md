# H23 · Subtítulos en vivo, reconocidos en este Mac

Rama `claude/feat-live-captions-ad0a4e`. Este documento es la única fuente de
decisiones de esta área; no se tocó `docs/decisions.md`, `docs/plan.md` ni `README.md`.

## 1. Qué hace

Motive escucha una entrada del mezclador, la transcribe con el reconocimiento de
macOS y:

- dibuja el texto con una fuente «Subtítulos» (una o dos líneas). Lo provisional
  se ve atenuado, se corrige en su sitio y pasa a blanco al quedar firme;
- escribe un `.srt` y un `.vtt` junto a cada grabación hecha con los subtítulos
  encendidos, y la biblioteca de grabaciones los lista.

**El audio no sale del equipo.** Se usa `SpeechAnalyzer` (macOS 26), que solo
funciona con modelos instalados en el Mac. `SFSpeechRecognizer`, que puede usar
servidores de Apple, no se usa en la app. Si falta el modelo del idioma, los
subtítulos lo dicen (`CAPTIONS_MODEL_MISSING`) y siguen apagados.

## 2. Qué tiene que hacer el propietario

1. macOS 26 o posterior. En macOS 15 la función se queda apagada y lo explica.
2. Permitir el **micrófono** a Motive (Ajustes del Sistema → Privacidad y
   seguridad → Micrófono) y añadirlo al mezclador.
3. Abrir «Subtítulos» en la cabecera y elegir idioma. En este Mac están
   instalados Español (México), Inglés (EE. UU.) e Inglés (Reino Unido). Para
   Español (España) o Español (EE. UU.) hay que pulsar «Descargar modelo de
   Apple»; es la única acción que usa la red.
4. Con las salidas detenidas, «Añadir subtítulos a la escena».
5. «Encender subtítulos». La cabecera muestra «Subtítulos · escuchando».

En las pruebas macOS **no** mostró ningún aviso de reconocimiento de voz. El
texto de uso (`NSSpeechRecognitionUsageDescription`) está en el Info.plist de
`scripts/bundle.py` y `scripts/bundle_portable.py` por precaución. Si apareciera
un aviso, lo decide el propietario.

## 3. Comandos (CLI, MCP e interfaz)

| `op` | Efecto |
| --- | --- |
| `captions` | Estado: fase, entrada, idioma, modelos, fuentes, retraso, archivos |
| `configure_captions {input_id\|null, language}` | `null` = primer micrófono del mezclador |
| `set_captions {enabled}` | Enciende o apaga |
| `add_caption_overlay {scene_id, style}` | `box`, `band` u `outline`; salidas detenidas |
| `set_caption_style {source_id, style}` | También en vivo |
| `install_caption_language {language}` | Descarga el modelo de Apple |

Ninguna respuesta contiene lo que se dijo: solo si hay texto en pantalla. La
verificación busca las frases en todas las respuestas y en el registro de la app.

## 4. Decisiones

- **Siempre arrancan apagados.** Se guardan entrada e idioma, nunca «encendido».
- **No se cambia de entrada por su cuenta.** Si la elegida desaparece, se avisa.
- **Después de los filtros y del silencio.** Una entrada silenciada no se
  transcribe. La toma copia bloques a una cola sin esperas: si se llena, pierde
  audio para los subtítulos, nunca para la mezcla.
- **Motor.** `SpeechTranscriber` si su modelo está instalado (inglés aquí); si no,
  `DictationTranscriber` (español aquí).
- **Inicio de frase según el audio.** Los modelos dan el inicio de la primera
  palabra hasta 0,5 s tarde (español) o pegado a la frase anterior (inglés). Se
  busca dónde vuelve la voz tras al menos 200 ms de silencio, guardando solo
  niveles de 20 ms de los dos últimos minutos, no audio. Si hay demasiado ruido,
  se estima por la longitud de la palabra.
- **Tiempo de la grabación.** Los tiempos se pasan a la línea de tiempo del
  archivo con las marcas de sus paquetes de vídeo, así que las pausas cuentan.
- **Archivos.** Dos líneas de hasta 42 caracteres y 6 s como máximo. Nunca se
  sobrescribe un archivo existente. Sin voz no se crean.
- **En pantalla** cada frase dura 4 s sin cambios (ajustable de 1 a 10). Quedar
  firme no alarga ese tiempo.
- **App Nap.** Mientras escucha, Motive pide a macOS que no lo suspenda.

## 5. Evidencia

Voz sintética de `say` (Paulina y Samantha) en un archivo, introducida en una
entrada real del mezclador en tiempo real. Todo lo posterior es real: filtros,
toma, reconocimiento de Apple, overlay, grabación y archivos. No se usaron
resultados inyectados en estas grabaciones.

La vía de prueba es `MOTIVE_TEST_SPEECH_FILE`, que sustituye el tono «pulse».

```bash
python3 scripts/verify_h23_captions.py --language es-MX
```

Cada ejecución graba en 16:9 con una pausa de unos 3 s y en 9:16.
Últimas ejecuciones, con el código final:

| | es-MX | en-US |
| --- | --- | --- |
| Evidencia (`var/evidence/`) | `h23-captions-es-MX-1798478549588653000` | `h23-captions-en-US-1798478484996482000` |
| Peor error al inicio de un subtítulo | 0,12 s | 0,01 s |
| Peor error al final | 0,45 s | 0,74 s |
| Primer texto tras empezar a hablar (mediana) | 0,85 s | 0,79 s |
| Firme tras la última palabra (mediana) | 2,2 s | 1,1 s |
| Bloques de audio perdidos | 0 | 0 |

- El objetivo de medio segundo se cumple en todos los inicios. En inglés dos
  finales lo superan (0,61 y 0,74 s): el subtítulo se queda un poco más. Incluye
  0,25 s añadidos a propósito para leer.
- `final-frames.png`, en la carpeta de es-MX, muestra texto apareciendo y quedando
  firme en ambos idiomas y formatos. `wide-sheet.png` y `tall-sheet.png` están en
  cada carpeta.
- La comprobación de texto exige un 85 % de parecido, salvo en la frase más
  afectada por la pausa y en la que el archivo empieza a medias.
- **Repeticiones.** Antes de llegar aquí fallaron varias ejecuciones por inicios
  tardíos, inicios adelantados y frases cortadas. Los inicios se corrigieron en
  el código; lo de las frases cortadas era una exigencia incorrecta del script.
  Con el código final hay una ejecución completa por idioma.
- Apagar los subtítulos o cerrar Motive a mitad de una grabación deja los
  archivos escritos hasta ese momento (comprobado; cierre en 2,1 s).
- `cargo test --locked`: 282 pruebas, 0 fallos.

### Coste

Un núcleo = 100 %. Compilación de depuración, misma grabación con subtítulos
apagados y encendidos, dos medidas de cada:

| | Motive apagados | Motive encendidos | `localspeechrecognition` (macOS) |
| --- | --- | --- | --- |
| es-MX | 69,1 / 69,8 % | 70,3 / 70,7 % | 3,7 / 4,4 % |
| en-US | 70,4 / 69,3 % | 70,0 / 70,3 % | 2,1 / 1,9 % |

En total, entre un 2 y un 6 % de un núcleo. La máquina tenía otros procesos
pesados y las diferencias en Motive son del tamaño del ruido. Se midió antes del
último ajuste (niveles de audio), que no se volvió a medir.

### Interfaz

Capturas de la ventana propia en `var/evidence/h23-captions-ui-1798477487` y
`-1798477549`: panel apagado, escuchando, modelo ausente, añadir y estilos. Las
hizo `scripts/observe_h23_captions_ui.py`. Después cambió la frase «Retraso
habitual…»; no se pudo capturar de nuevo porque Stage Manager encogió la ventana.

## 6. Sin verificar

- **Micrófono y voz real.** Nada se probó con una persona ni con ruido de sala.
- Descargar un modelo: no se ejecutó, porque baja archivos de Apple.
- La app empaquetada: se ejecutó el binario de desarrollo.
- Los clics en el panel: se vieron los estados y se probaron los comandos.
- Inglés (Reino Unido), y cualquier emisión.

## 7. Límites

- El reconocimiento se equivoca («and end the camera» por «and then the camera»).
- **Hablar sin pausas**: con 40 s seguidos en español, el motor solo dio el texto
  por firme al final. Hasta entonces se ve atenuado y puede cambiar.
- Empezar, pausar o reanudar una grabación a mitad de palabra parte esa palabra.
- Los `.srt` y `.vtt` se escriben al terminar; un cierre forzado los pierde.
- La repetición instantánea y los clips no reciben subtítulos en archivo.
- En la composición por defecto, el subtítulo puede tapar otro overlay inferior.
