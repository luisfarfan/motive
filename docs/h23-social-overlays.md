# H23 · Chat y alertas en pantalla

Rama `claude/feat-social-overlays-ea6b4b`. Motive recibe los eventos de la
audiencia desde MOTIVE Connect y los dibuja con sus propias fuentes: un chat
nativo y la alerta que ya existía. No hay fuente de navegador ni servicio de
terceros. Los medios de prueba quedan en `var/evidence/` (ignorado).

## 1. Qué debe hacer el propietario con una cuenta real

Nada de esto se ha probado con una cuenta real: solo con el simulador de Connect.

1. Conectar la cuenta en MOTIVE Connect. Twitch necesita el Client ID de una
   aplicación registrada como *Public*:
   `MOTIVE_CONNECT_TWITCH_CLIENT_ID=… motive-connect daemon` y después
   `motive-connect connections connect twitch`. Según su README, su adaptador de
   Twitch aún no se ha probado contra Twitch; TikTok se lee de forma no oficial y
   sin regalos verificados; YouTube y Kick no están conectados.
2. En Motive, botón «Chat y alertas» de la barra superior → **Conectar**. Eso
   crea la carpeta privada donde irá el permiso.
3. En Terminal, las tres órdenes que muestra el panel (se pueden copiar):
   `motive-connect consumers add motive … --token-file <ruta>`,
   `motive-connect routes prepare motive --kind …` y
   `motive-connect routes approve <route_id>`. Aprobar es decisión de una persona:
   Motive no puede hacerlo ni ofrece una orden para ello.
4. En el panel: **Añadir chat a la escena**, **Añadir alerta a la escena** (con
   las salidas detenidas) y **Activar alertas**. Usar **Probar** antes de emitir.
5. Guardar el proyecto. Si las alertas quedaron activas, vuelven activas en el
   siguiente inicio al restaurar ese proyecto. **Desactivar alertas** lo olvida.

`Mostrar simulados` está apagado de fábrica: una prueba hecha en Connect no
aparece en un directo. Los botones **Probar** de Motive sí salen en el programa.

## 2. Piezas

| Pieza | Dónde |
| --- | --- |
| Consumidor del protocolo 1 | `src/social/client.rs` |
| Evento de Connect → texto limpio | `src/social/event.rs` |
| Preferencias → reglas de Show Control, cola | `src/social/alerts.rs` |
| Comandos, ajustes y mensajes | `src/social/mod.rs`, `src/social_runtime.rs` |
| Entrada de eventos externos a Show Control | `src/show_control/ingress.rs` |
| Acción `present_alert` | `show-control/src/alerts.rs`, `actions.rs` |
| Fuente `chat` | `src/overlays/chat.rs`, `native/overlays/chat*.inc` |
| Panel | `src/ui/studio/social.rs` |

Comandos, iguales en UI, CLI y MCP: `social` (consulta), `configure_social`,
`add_chat_overlay`, `set_chat_style`, `clear_social_chat`, `add_alert_overlay`,
`configure_social_alert`, `activate_social_alerts`, `deactivate_social_alerts`,
`test_social_event`. `status` incluye el bloque `social`.

## 3. Decisiones no obvias

**Conexión**
- El permiso lo escribe `motive-connect` en `social/consumer.token`. Motive lo
  rechaza si no es un archivo normal, propio y 0600. No aparece en `status`,
  registros ni MCP; solo su ruta.
- El socket no se puede elegir por comando: un agente podría redirigirlo y
  quedarse con el permiso. Solo `MOTIVE_CONNECT_SOCKET` al arrancar. Antes de
  enviar el permiso se comprueba que el socket es propio y privado y que responde
  un proceso del mismo usuario.
- Solo se acepta el rol `consumer`; con un permiso de administrador o agente
  Motive no hace ninguna petición.
- Se confirma a Connect solo lo que el estudio ya tomó. Tras una reconexión no
  se repite nada, y lo recibido hace más de 60 s se confirma sin mostrarse.
- Connect no dice a un consumidor si tiene una ruta aprobada. El panel lo indica
  («si no llega nada, revisa la ruta») en lugar de inventar un estado.

**Texto de espectadores**
- Se repite la limpieza de Connect y se añade: una sola línea, longitud máxima,
  sin marcas de dirección y con dos marcas combinantes por letra como mucho.
  Nunca se interpreta como formato; `{viewer}` dentro de un mensaje es texto.
- `status` y MCP dan cuentas e identificadores, nunca texto de espectadores:
  un agente podría tomarlo por una instrucción.

**Chat**
- Máximo de 20 mensajes por fuente; un mensaje ocupa seis líneas como mucho y
  solo se muestra si cabe entero. Los mensajes no cambian la revisión del proyecto.
- La marca de plataforma es una etiqueta de color con siglas, no un logotipo.
- Se dibuja con CoreText: emoji, árabe y japonés se ven bien.
- Un proyecto con esta fuente no abre en versiones anteriores de Motive, que
  rechazan el tipo desconocido.

**Alertas**
- No hay segundo motor: cada tipo es una regla `social-<tipo>` con condiciones,
  mínimo (`amount`) y pausa de Show Control. Las demás reglas y botones se conservan.
- Show Control exige un deck; si no hay, se crea uno con «Ocultar alerta».
- Motive recuerda la fuente activada en `social/settings.json` y reinstala las
  reglas cuando esa fuente existe. Es un ajuste del estudio, no del proyecto. Un
  Live Deck restaurado sigue sin activarse solo: las alertas esperan a que una
  persona lo active y el panel lo dice.
- Cambiar el estilo del chat durante una animación se aplaza y se aplica al
  terminar (`pending`), con aviso en el panel. Antes se rechazaba.
- La cola solo ordena: envía la siguiente cuando la anterior terminó y su widget
  salió de pantalla. Guarda 50, y descarta tras 120 s de espera.
- Si la plataforma no publica el valor de un regalo, la cantidad es desconocida:
  un mínimo mayor que 0 lo descarta, en vez de suponer un valor.
- Quien recibe una suscripción regalada no genera alerta; quien la regala, sí.
- Las alertas usan el texto de OBS (FreeType): se quitan los emoji, y árabe o
  japonés pueden verse mal en ellas (sin comprobar). El chat no tiene ese límite.

## 4. Evidencia

`scripts/verify_h23_social.py`, con el demonio real de Connect en una carpeta
temporal, su simulador y dos grabaciones del programa. El propio script aprueba
la ruta de ese demonio desechable. Ejecución
`var/evidence/h23-social-1798473453123092000`, fotogramas revisados a la vista:
- 16:9: los mensajes entran abajo, suben en orden y los antiguos se desvanecen.
  `<b>` y `{viewer}` se ven como texto; la orden con «!» no aparece.
- Regalo y seguimiento enviados a la vez: «Leo envió Rosa × 5», se desvanece, y
  después «¡Gracias, Marta!». Nunca juntas.
- Connect se detiene y vuelve durante la grabación: la grabación sigue y el
  mensaje posterior aparece.
- 9:16: estilos Panel y Solo texto, con alerta de Bits.
- Sin ruta aprobada llegan 0 eventos; con simulados apagados no se ve ninguno;
  el permiso no está en `status` ni en el registro.

La primera grabación pasó las comprobaciones automáticas pero los fotogramas
mostraron un fallo: mensajes antiguos volvían a entrar como nuevos. Se corrigió
y el script comprueba ahora el orden en pantalla.

`scripts/verify_h23_social_studio.py`: 21 comprobaciones de errores, mínimo,
pausa, ráfaga de 60 mensajes, cambio de estilo durante una alerta, tres inicios
seguidos, desactivación, deck propio de una persona y MCP,
más dos capturas del panel. Encontró que una desactivación rechazada vaciaba la
cola; corregido.

`cargo test --locked`: 276 en Motive (tras fusionar `main`); todas las pruebas de `show-control`.

## 5. Sin verificar o limitado

- Ninguna cuenta ni plataforma real, ni una emisión real.
- Los clics del panel: las capturas muestran cómo se dibuja, y sus botones usan
  los mismos comandos probados por CLI. La tarjeta con alertas activas y la de
  chat no se han visto en captura.
- El cambio automático de sesión de Show Control al acercarse a 512 operaciones
  (unas decenas o cientos de alertas) no se ha ejercitado en una sesión larga.
  Show Control admite 128 historiales guardados y después pide archivar.
- Rendimiento con mucho chat durante horas; no se ha medido CPU ni memoria.
- Una alerta de prueba durante su pausa se acepta y luego se filtra: sube
  `filtered`, pero el panel no lo explica.
- Las animaciones de alerta cambian la revisión del proyecto, como ya hacían.
