import { h, button, when, toast, requestOrFail, render, empty, reviewer, ticketLink } from "../lib/base.js";
import { t, LOCALE } from "../lib/i18n.js";

let data = null;
let requestedAt = 0;
const fmtWeek = new Intl.DateTimeFormat(LOCALE, { day: "2-digit", month: "2-digit", timeZone: "UTC" });
const pct = (a, b) => (b ? Math.round((100 * a) / b) : null);
const pctText = (a, b) => (b ? `${pct(a, b)} %` : "—");

function load(force) {
  if (!force && Date.now() - requestedAt < 60000) return;
  requestedAt = Date.now();
  fetch("/api/learning", { cache: "no-store" })
    .then((r) => r.json())
    .then((d) => {
      data = d;
      render();
    })
    .catch(() => {});
}

function rateBar(value) {
  if (value == null) return h("span", { class: "meta", text: "—" });
  return h("span", { class: "rate-bar" }, [h("i", { style: `width:${Math.min(100, value)}%` }), h("b", { text: `${value} %` })]);
}

function table(title, note, headers, rows, numeric = []) {
  const cls = (i) => (numeric.includes(i) ? "num" : i === 0 ? "first" : "");
  if (!rows.length) return null;
  return h("section", { class: "learning-table" }, [
    h("h3", { text: title }),
    note ? h("p", { class: "meta", text: note }) : null,
    h("div", { class: "learning-scroll" }, [
      h("table", {}, [
        h("thead", {}, [h("tr", {}, headers.map((c, i) => h("th", { scope: "col", class: cls(i), text: c })))]),
        h("tbody", {}, rows.map((f) => h("tr", {}, f.map((c, i) => (c instanceof Node ? h("td", { class: cls(i), "data-label": headers[i] }, [c]) : h("td", { class: cls(i), "data-label": headers[i], text: c })))))),
      ]),
    ]),
  ]);
}

function rateWith(x, minimum) {
  if (x.deliveries < minimum) return h("span", { class: "meta", text: "—" });
  return h("span", {}, [h("b", { text: pctText(x.returns, x.deliveries) }), h("span", { class: "meta", text: ` ${t("de {n}", { n: x.deliveries })}` })]);
}

export function renderLearning(root) {
  load(false);
  const reread = button(t("Volver a leer Jira"), {
    title: t("Lee de Jira lo que ha cambiado desde la última lectura. Tarda unos minutos y no gasta cuota de Claude."),
    onClick: (b) => {
      b.disabled = true;
      requestOrFail("/api/learning-read", {})
        .then((d) => toast(d.started ? t("Leyendo Jira en segundo plano. Vuelve en unos minutos.") : t("Ya se está leyendo Jira.")))
        .catch(() => toast(t("No se pudo lanzar la lectura.")))
        .then(() => setTimeout(() => load(true), 1500));
    },
  });
  const read = data && data.read;
  root.appendChild(
    h("div", { class: "issues-bar" }, [
      h("span", { class: "meta", text: data && data.reading ? t("Leyendo Jira ahora…") : read ? t("Leído de Jira a las {time} ({n} tickets)", { time: when(read.at), n: read.tickets }) : t("Todavía no se ha leído Jira: la primera lectura tarda unos minutos.") }),
      reread,
    ])
  );
  root.appendChild(h("p", { class: "setup-note learning-note", text: t("Todo va en tasas por entrega, no en cifras absolutas: el número de tareas crece porque el equipo mete IA en cada vez más flujos de trabajo, y eso no dice nada de si se aprende. Una devolución es una tarea que otra persona saca de revisión; las vueltas que haces tú no cuentan.") }));
  if (!data) return root.appendChild(empty(t("Cargando…"), ""));
  const weeks = data.weeks.filter((s) => s.deliveries || s.returns);
  if (!weeks.length) return root.appendChild(empty(t("Sin datos todavía."), t("Aparecen en cuanto termine la primera lectura de Jira.")));

  const blocks = [
    table(
      t("Semana a semana"),
      t("Tasa de devolución, tareas que se devuelven otra vez después de corregirse («Repiten»), comentarios de {reviewer} por cada entrega y, cuando la sesión lo apunta, si la causa de la devolución ya estaba escrita en context/. «A la primera» cuenta cada tarea una sola vez, la semana en que se miró por primera vez; la tasa cuenta todas las vueltas.", { reviewer: reviewer() }),
      [t("Semana"), t("A la primera"), t("Entregas"), t("Devueltas"), t("Tasa"), t("Repiten"), t("Coment. de {reviewer} por entrega", { reviewer: reviewer() }), t("Causa ya escrita"), t("Causa nueva")],
      weeks.map((s) => [
        t("lun {date}", { date: fmtWeek.format(new Date(s.monday + "T12:00:00Z")) }),
        rateWith({ returns: s.firstOk, deliveries: s.firstOk + s.firstBack }, 1),
        String(s.deliveries),
        String(s.returns),
        rateBar(pct(s.returns, s.deliveries)),
        String(s.repeated),
        s.deliveries ? (s.reviewerComments / s.deliveries).toLocaleString(LOCALE, { minimumFractionDigits: 2, maximumFractionDigits: 2 }) : "—",
        s.written ? String(s.written) : "",
        s.new ? String(s.new) : "",
      ]),
      [1, 2, 3, 4, 5, 6, 7, 8]
    ),
    firstTry(data.firstTry),
    table(
      t("Por área"),
      t("Cada sesión de área con las tareas de sus epics. Compara las últimas 4 semanas con las 4 anteriores, y con lo que había antes de que el área tuviera contexto (solo si hubo al menos 3 entregas). El contexto empieza en la primera fecha del historial de sus dominios."),
      [t("Área"), t("Dominios"), t("Contexto desde"), t("Antes del contexto"), t("4 sem. anteriores"), t("Últimas 4 sem.")],
      data.areas.map((a) => [
        a.name,
        h("span", { title: a.domains.join(", ") || t("Ningún dominio cita sus tickets"), text: String(a.domains.length) }),
        a.contextSince ? a.contextSince.split("-").reverse().slice(0, 2).join("/") : "—",
        rateWith(a.before, 3),
        rateWith(a.previous, 1),
        rateWith(a.recent, 1),
      ]),
      [1, 2, 3, 4, 5]
    ),
    table(
      t("Últimas causas apuntadas"),
      t("Las sesiones las apuntan al cerrar una tarea devuelta. «Ya escrita» quiere decir que el contexto lo tenía y no se usó: ahí hay que mirar por qué no se encontró."),
      [t("Tarea"), t("Causa"), t("Nota")],
      (data.recentCauses || []).map((c) => [c.key, c.cause === "written" ? t("Ya escrita") : t("Nueva"), c.note])
    ),
  ];
  for (const b of blocks) if (b) root.appendChild(b);
  const notes = reviewerNotes(data.reviewerNotes || []);
  if (notes) root.appendChild(notes);
}

function firstTry(d) {
  if (!d || !d.rows.length) return null;
  const since = data.closingSince ? ` ${t("Las comprobaciones de cierre se exigen desde el {date}.", { date: data.closingSince.split("-").reverse().join("/") })}` : "";
  return table(
    t("Aceptadas a la primera"),
    `${t("De las tareas que {reviewer} miró por primera vez cada semana, cuántas aceptó sin devolverlas. Arriba, por proyecto de Jira; debajo, por sesión.", { reviewer: reviewer() })}${since}`,
    [t("Área"), ...d.mondays.map((m) => t("lun {date}", { date: fmtWeek.format(new Date(m + "T12:00:00Z")) }))],
    d.rows.map((r) => [r.group ? h("b", { text: r.name }) : r.name, ...r.weeks.map((w) => (w.all ? h("span", {}, [h("b", { text: String(w.ok) }), h("span", { class: "meta", text: ` ${t("de {n}", { n: w.all })}` })]) : ""))]),
    d.mondays.map((_, i) => i + 1)
  );
}

function reviewerNotes(list) {
  if (!list.length) return null;
  const who = reviewer();
  return h("section", { class: "learning-table reviewer-notes" }, [
    h("h3", { text: t("Lo que ha pedido {reviewer}", { reviewer: who }) }),
    h("p", { class: "meta", text: t("Sus comentarios en Jira, en tus tickets y en los de los demás, con la causa que apuntó la sesión. Lo nuevo tiene que acabar en el criterio que leen el revisor y el probador.") }),
    h("div", { class: "rn-list" }, list.map((n) =>
      h("article", { class: "rn-item" }, [
        h("div", { class: "rn-head" }, [
          ticketLink(n.key),
          h("span", { class: "meta", text: when(n.at) }),
          h("span", { class: `chip${n.mine ? "" : " muted"}`, text: n.mine ? t("Tuyo") : t("De otro") }),
          n.returned ? h("span", { class: "chip warn", text: t("Devuelta") }) : null,
          n.cause ? h("span", { class: `chip${n.cause.cause === "new" ? " ok" : ""}`, title: n.cause.note || "", text: n.cause.cause === "written" ? t("Causa: ya escrita") : t("Causa: nueva") }) : null,
        ]),
        h("p", { class: "rn-text", text: n.text }),
      ])
    )),
  ]);
}
