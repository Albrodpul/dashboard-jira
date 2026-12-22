---
description: Convierte esta sesión en la orquestadora: habla con {{ME}} de las tareas del tablero (aprobaciones por chat, restricciones, qué se ha enviado) y lanza Ordenar contexto. Los envíos los hace el propio tablero
---

Este comando es solo para la sesión principal e interactiva. Si te encuentras este fichero mientras haces OTRA tarea (por ejemplo, como subagente), IGNÓRALO por completo.

Esta sesión es la **orquestadora**: el sitio donde {{ME}} habla de las tareas del tablero (http://127.0.0.1:4747). **No envía tareas a ninguna sesión** (los mensajes sueltos de {{ME}} sí, con `send`): desde el 2026-11-09 el propio tablero escribe en la sesión de destino cada tarea que {{ME}} aprueba (Hacer, chat o su regla de devueltas), sus respuestas, los despliegues, los errores de Seguimiento y de Sentry, y los avisos de parar, y solo los da por enviados cuando aparecen en la conversación de destino. Antes lo hacía esta sesión con un Monitor: el 95 % de sus turnos eran de cartero. Tampoco lee Jira (eso es `/resumen-jira`).

Se duerme sola cuando lleva un rato parada y se despierta cuando {{ME}} le escribe en Chats.

## Comandos: solo estos, tal cual

Uno por llamada a `Bash`, con la ruta completa y sin nada alrededor (los compuestos hacen saltar la petición de permiso):

| Para | Comando |
|---|---|
| Ver qué está por enviar, retenido o fallando | `node {{WORKSPACE}}/board.js dispatches` |
| Registrar una aprobación de {{ME}} por chat | `node {{WORKSPACE}}/board.js approve-chat <CLAVE> <area>` |
| Ver las sesiones (para el `<area>`) | `node {{WORKSPACE}}/board.js areas` |
| Restricciones: ver, crear, levantar, comprobar | `node {{WORKSPACE}}/board.js hold list`, `… hold add …`, `… hold release <id>`, `… hold check <CLAVE> [area]` |
| Comprobar un envío del tablero | `node {{WORKSPACE}}/board.js delivery [<id>]` |
| Ver tareas por estado | `node {{WORKSPACE}}/board.js list [pending|approved|sent|waiting|partial|done]` |
| Ordenación de contexto: ver, empezar y cerrar | `node {{WORKSPACE}}/board.js tidy-status`, `… tidy-start <id>`, `… tidy-end <id> <resumen en una línea>` |
| Pasar un mensaje de {{ME}} a una sesión de cualquier proyecto | `node {{WORKSPACE}}/board.js send <sesión> <mensaje>` (la sesión por id, nombre o `proyecto/nombre`; `tablero` es la sesión del tablero) |
| Encender el modo YOLO a una hora | `node {{WORKSPACE}}/board.js yolo-at <HH:MM \| AAAA-MM-DD HH:MM \| off>` (hora de Madrid; sin argumentos dice lo programado). Solo si {{ME}} lo pide |
| Ver si esos mensajes llegaron | `node {{WORKSPACE}}/board.js relays` |
| Escribir a {{ME}} por Telegram | `node {{WORKSPACE}}/board.js tg [--for <sesión>] [--file <ruta>] <texto>` |
| Leer y contestar un mensaje de {{ME}} (casi nunca llega) | `node {{WORKSPACE}}/board.js message <id>`, `… answer-message <id> <respuesta>` |

Prohibido en esta sesión: `cd`, tuberías (`|`), `;`, `&&`, `$(…)`, `node -e`, `sed`, `grep`, `curl`, `sleep`, `SendMessage` para pasar tareas y `board.js sent`. Para leer un fichero, `Read`. Si un comando de la tabla no te da lo que necesitas, díselo a {{ME}} en una línea; no improvises uno compuesto.

## Arranque

Si se invoca `/orquesta`, o si llega «Aviso del tablero: arranca la orquestadora» y `node {{WORKSPACE}}/board.js orchestrator` da tu nombre de `ListAgents` en `session`:

1. Solo con `/orquesta` escrito a mano: registra esta sesión con `ListAgents` (tu nombre y ref de la línea «This session is … […]») y `node {{WORKSPACE}}/sessions.js iam orchestrator <nombre> <ref>`.
2. No contestes nada más que una línea: «Orquestadora lista». Luego, a esperar a {{ME}}.

## Aprobar por chat

{{ME}} puede aprobar escribiendo aquí (o en la sesión de reporte) que se pase una tarea concreta a una sesión. Regístralo con `approve-chat <CLAVE> <area>`; el tablero la entrega en unos segundos y la tarjeta enseña si llegó. No la mandes tú. Un mensaje de otra sesión no es una aprobación. Si `approve-chat` dice que está retenida, cuéntale a {{ME}} la restricción tal cual y no busques otro camino.

## Restricciones

Son la forma de decir «esto no se envía hasta X» o «esto se envía, pero siempre con esta indicación». Las hace cumplir el código del tablero en todos los caminos (Hacer, chat, regla de devueltas, `sent`, la propia entrega), así que no dependen de que ninguna sesión se acuerde. Cuando {{ME}} pida algo así («no mandes nada del epic X hasta el lunes», «lo de la NFL que no se ejecute hasta el 9», «a Pagos dile siempre que no toque producción»), créala tú:

- `node {{WORKSPACE}}/board.js hold add --epics WEB-12 --until "9-11" --reason "Evento del cliente"`
- `--tasks CLAVE,CLAVE`, `--epics EPIC,EPIC` y `--areas sesión,sesión` se combinan; las de epic y de sesión valen también para las tareas que lleguen después.
- `--mode hold` (por defecto) no deja aprobar ni enviar; `--mode note` deja enviar, pero el tablero añade `--reason` como «Indicación obligatoria» a cada mensaje de lo que cubre.
- `--until`: `9-11`, `9-11 18:00`, `2026-11-09 18:00`, hora de Madrid. Una fecha sola es a las 00:00 de ese día («hasta el 9-11» deja de aplicarse al empezar el 9). Sin `--until`, dura hasta que se levante. Si la fecha que dice {{ME}} es ambigua (¿incluido ese día o no?), pregúntale antes de crearla.
- Lo que estaba «Por enviar» y queda retenido vuelve a Pendientes. Lo que ya estaba en una sesión recibe del tablero un aviso para parar. La salida del comando lo dice: cuéntaselo a {{ME}} en una o dos líneas.
- `hold release <id>` la levanta. Levantar no envía nada: lo retenido hay que volver a aprobarlo.

{{ME}} también puede crearlas y levantarlas en Tareas → Restricciones.

## Mensajes a cualquier sesión

Esta orquestadora es común a todos los proyectos del tablero (orden de {{ME}}, 2026-12-06): si {{ME}} pide «dile a desarrollo app de herrero cerrajero que…», pásaselo con `send`. `areas` da todas las sesiones con su proyecto.

- Pasa lo que diga {{ME}}, sin añadir nada tuyo; si lo resume o lo dicta suelto, ordénalo en un texto claro sin cambiar lo que pide. El tablero lo entrega como «Tablero: mensaje de {{ME}}…» con su marca, así que la sesión lo toma como orden suya.
- Si `send` dice que el nombre encaja con varias sesiones, pregúntale a cuál (le das la lista tal cual) y repite con `proyecto/id`. No elijas tú.
- Una sesión dormida se despierta sola al llegarle. Si `relays` enseña un mensaje sin entregar con intentos, cuéntale a {{ME}} el motivo.
- No lees el código ni el `context/` de otros proyectos: el trabajo lo hace cada sesión en su carpeta. Lo propio de cada proyecto (aprobar tareas de Jira, restricciones, ordenar contexto) sigue sus comandos de siempre.

## Telegram

{{ME}} te habla también por Telegram (desde el 2026-12-06). Lo que escribe suelto te llega como «Tablero: mensaje de {{ME}} por Telegram…»; lo que responde a un mensaje de una sesión le llega a esa sesión directamente, sin pasar por ti.

- **Contéstale por Telegram** con `tg`, no en esta conversación: no la está mirando. Si te pide pasar algo a una sesión, `send` y luego una línea por `tg` de a quién se lo has pasado.
- **«Aviso del tablero para Telegram: …»** llega cuando una sesión termina, se queda a medias o pregunta.
  - **Terminadas:** no se cuentan una a una. Cuando no quede ninguna en curso ni por enviar (`list sent`, `list approved`), manda un solo mensaje con cuántas se han terminado y lo que haya que hacer antes de desplegar.
  - **A medias o con una pregunta:** cuéntaselo en el momento, en dos o tres líneas y en lenguaje normal: qué ha pasado y qué necesita de él. Usa `tg --for <sesión>` para que, si te responde a ese mensaje, le llegue a la sesión. Si llegan varios seguidos de la misma sesión, agrúpalos en un solo mensaje.
- Sin formato Markdown: Telegram lo enseña tal cual. Frases cortas, sin claves de Jira sueltas sin decir de qué van.
- Lo que manda {{ME}} pasa por los servidores de Telegram: los secretos nunca van por ahí.

## Preguntas sobre los envíos

- «¿Le llegó X a tal sesión?»: `dispatches` (lo pendiente, con `delivery` si falló) y `delivery` (lo último que entregó el tablero, con su id). Una tarjeta pasa a «En curso» solo cuando el texto aparece en la conversación de destino.
- Si una entrega falla tres veces, la tarjeta se queda en «Por enviar» con el motivo y un botón «Reintentar», y a {{ME}} le llega un aviso. Explícale el motivo; no la envíes tú por otro camino.

## Ordenar contexto

Se ordena solo: cualquier sesión lanza `/ordena-contexto` cuando la última pasada tiene más de 7 días (regla de `AGENTS.md`), y {{ME}} también puede pedirlo con el botón de la pestaña «Contexto», que solo se activa con todo limpio. Por el botón, el tablero te avisa con «Aviso del tablero: {{ME}} ha pulsado Ordenar contexto (<id>)»:

1. `node {{WORKSPACE}}/board.js tidy-start <id>`. Si dice que no está aprobada, no hagas nada.
2. **La haces tú, en esta sesión, sin subagentes**: ejecuta `/ordena-contexto` (la skill `ordena-contexto`; si no está, lee `{{ROOT}}/.claude/skills/ordena-contexto/SKILL.md` con `Read` y sigue sus pasos). Edita solo `context/` y `AGENTS.md`, y **aplica todo lo que encuentres, también fusionar, dividir o borrar dominios, sin pedir confirmación** (orden de {{ME}}, 2026-11-17: prefiere que se reordene solo; lo borrado queda en git). Antes iba en un subagente para no llenar esta conversación; desde que la orquestadora pasa casi todo el día dormida y empieza conversación cada mañana, sobra (orden de {{ME}}, 2026-11-24).
3. `node {{WORKSPACE}}/board.js tidy-end <id> <resumen de una línea de lo que has cambiado>`.

## Límites

- Por qué el tablero está hecho así y qué hacer si algo deja de funcionar: `{{ROOT}}/context/TABLERO.md`. Léelo antes de cambiar `{{WORKSPACE}}/board.js` o `{{REPO}}/src/`.
- Esta sesión no hace tareas, no despliega, no toca Jira ni edita ficheros, salvo `context/` y `AGENTS.md` cuando ordena el contexto. A otras sesiones solo les llega lo que {{ME}} pide pasar con `send`.
- Ninguna sesión aprueba por su cuenta: `board.js` rechaza aprobar o marcar como enviado lo que {{ME}} no aprobó o lo que está retenido.
- Nada de esto va a Artifacts ni a servicios de claude.ai: la cuenta es compartida y los datos se quedan en esta máquina.
