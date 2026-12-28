import { livePanel } from "../components/terminal.js";
import { sessionNutria } from "../components/nutria.js";
import { state, h, button, toast, requestOrFail, render, refresh, empty, switchView } from "../lib/base.js";
import { currentProject, mixedProjects as mixed, projectName } from "../components/project-filter.js";
import { t } from "../lib/i18n.js";
import { askNewSession, claudeLabelOf, geminiLabel, geminiOf } from "../components/new-session.js";

let talkTo = "board";
try {
  talkTo = localStorage.getItem("talk-to") || "board";
} catch (e) {}
const setTalk = (k) => {
  talkTo = k;
  try {
    localStorage.setItem("talk-to", k);
  } catch (e) {}
};
const TALK_NAMES = {
  reporter: "Sesión de reporte",
  orchestrator: "Orquestadora",
  board: "Tablero",
  deploy: "Despliegue",
  errors: "Errores sentry",
  followUp: "Seguimiento",
};
const areaTalk = (id) => {
  const a = id && state.areas.find((x) => x.id === id);
  return a && a.conversation ? { conversation: a.conversation, session: a.sessionName || a.name } : null;
};
const talkSession = (to) => ({ reporter: state.reporterStatus, orchestrator: state.orchestrator, board: state.boardStatus, followUp: state.followUpStatus, deploy: areaTalk(state.deployerArea), errors: areaTalk(state.sentry && state.sentry.errorsArea) })[to] || null;
const FIXED_TALK = ["board", "reporter", "orchestrator", "followUp", "deploy", "errors"];
const pin = () => {
  const el = h("span", { class: "talk-pin", title: t("Sesión fija del tablero"), "aria-label": t("fija") });
  el.innerHTML = '<svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg>';
  return el;
};
const SHARED_TALK = ["board"];
function shownFixed() {
  const picked = currentProject();
  const main = ((state.jiraSetup && state.jiraSetup.workspaces) || [])[0];
  return picked && main && picked !== main.id ? SHARED_TALK : FIXED_TALK;
}

export function openTalk(conversation) {
  setTalk(FIXED_TALK.find((k) => (talkSession(k) || {}).conversation === conversation) || conversation);
  switchView("talk", true);
}

function otherLiveSessions() {
  const fixed = new Set(FIXED_TALK.map((k) => (talkSession(k) || {}).conversation).filter(Boolean));
  const live = new Map(((state.sessions && state.sessions.list) || []).map((s) => [s.conversation, s]));
  const own = shownFixed() === SHARED_TALK ? new Set(state.areas.filter((a) => a.conversation && !a.unnamed).map((a) => a.conversation)) : new Set();
  return (state.hosted || []).filter((x) => !x.waitingForVsCode && !fixed.has(x.conversation) && (live.has(x.conversation) || own.has(x.conversation))).map((x) => ({ conversation: x.conversation, name: talkName(x.conversation), session: x.name }));
}

const workspaceList = () => (state.jiraSetup && state.jiraSetup.workspaces) || [];

function projectOfTalk(conversation) {
  const area = state.areas.find((a) => a.conversation === conversation && a.project);
  const live = ((state.sessions && state.sessions.list) || []).find((s) => s.conversation === conversation && s.project);
  return (area && area.project) || (live && live.project) || (workspaceList()[0] || {}).id;
}

const keptOpen = () => new Set(state.areas.filter((a) => a.keepOpen && a.conversation).map((a) => a.conversation));

function talkGroups(fixedShown, others) {
  const kept = keptOpen();
  const fixedRows = fixedShown.map((k) => [k, t(TALK_NAMES[k]), (talkSession(k) || {}).conversation]);
  const allRows = others.map((o) => [o.conversation, o.name, o.conversation]);
  for (const c of kept) if (!allRows.some((r) => r[2] === c)) allRows.push([c, talkName(c), c]);
  const keptRows = allRows.filter((r) => kept.has(r[2]));
  const openRows = allRows.filter((r) => !kept.has(r[2]));
  if (!mixed()) return [[t("Fijas"), [...fixedRows, ...keptRows]], [t("Abiertas"), openRows]];
  const main = (workspaceList()[0] || {}).id;
  const groups = [[t("Común a todos"), fixedRows.filter(([k]) => SHARED_TALK.includes(k))]];
  const byProject = new Map(workspaceList().map((p) => [p.id, { fixed: [], open: [] }]));
  byProject.get(main).fixed.push(...fixedRows.filter(([k]) => !SHARED_TALK.includes(k)));
  for (const row of [...keptRows, ...openRows]) {
    const id = projectOfTalk(row[2]);
    if (!byProject.has(id)) byProject.set(id, { fixed: [], open: [] });
    byProject.get(id)[kept.has(row[2]) ? "fixed" : "open"].push(row);
  }
  for (const [id, { fixed, open }] of byProject) {
    const name = projectName(id);
    groups.push([name, [...fixed, ...open]]);
  }
  return groups;
}

let talkQuery = "";
const fold = (x) => String(x || "").normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();

function talkSearchText(k, label, conversation) {
  const area = state.areas.find((a) => a.conversation && a.conversation === conversation);
  const hosted = (state.hosted || []).find((x) => x.conversation && x.conversation === conversation);
  const parts = [label, TALK_NAMES[k] && t(TALK_NAMES[k]), hosted && hosted.name, conversation && mixed() ? projectName(projectOfTalk(conversation)) : ""];
  if (area) parts.push(area.name, area.sessionName, ...Object.entries(area.epics || {}).flat());
  return fold(parts.filter(Boolean).join(" "));
}

function searchedGroups(groups) {
  const q = fold(talkQuery).trim();
  if (!q) return groups;
  const shown = new Set(groups.flatMap(([, rows]) => rows.map((r) => r[2])).filter(Boolean));
  const hit = (row) => talkSearchText(...row).includes(q);
  const out = groups.map(([title, rows]) => [title, rows.filter(hit)]);
  const asleep = state.areas.filter((a) => a.conversation && !a.unnamed && !shown.has(a.conversation)).map((a) => [a.conversation, a.name || a.sessionName, a.conversation]).filter(hit);
  if (asleep.length) out.push([t("Dormidas"), asleep]);
  return out.filter(([, rows]) => rows.length);
}

function talkName(conversation) {
  const area = state.areas.find((a) => a.conversation === conversation && a.name);
  if (area) return area.name;
  const live = ((state.sessions && state.sessions.list) || []).find((s) => s.conversation === conversation);
  const hosted = (state.hosted || []).find((x) => x.conversation === conversation);
  return (live && (live.title || live.name)) || (hosted && hosted.name) || t("Sesión");
}

async function newTalkSession(b) {
  const project = currentProject();
  const choice = await askNewSession(mixed() ? t("Nombre de la sesión nueva (en {project}; para otro proyecto, elígelo arriba)", { project: projectName((workspaceList()[0] || {}).id) }) : t("Nombre de la sesión nueva"), "");
  if (!choice) return;
  const name = choice.name;
  b.disabled = true;
  b.textContent = t("Creando…");
  requestOrFail("/api/new-session", { title: name.trim(), project: project || undefined, ...(choice.fields || {}) })
    .then((d) => {
      if (d.conversation) {
        justCreated.add(d.conversation);
        setTalk(d.conversation);
      }
      toast(d.open ? t("Sesión «{name}» creada.", { name: name.trim() }) : t("Sesión «{name}» creada; está arrancando.", { name: name.trim() }));
      return refresh(true);
    })
    .catch((e) => toast(choice.agent && e && e.message ? t("No se pudo crear la sesión: {error}", { error: e.message }) : t("No se pudo crear la sesión.")))
    .then(() => render());
}

const TALK_STATES = { busy: ["busy", t("Trabajando")], idle: ["on", t("Esperando")], waiting: ["bad", t("Espera tu respuesta")] };

function talkActivity(conversation) {
  if (!conversation) return ["", t("Sin registrar")];
  const live = ((state.sessions && state.sessions.list) || []).find((x) => x.conversation === conversation);
  if (live && live.status === "idle" && live.background) return ["on", t("Esperando · con proceso de fondo")];
  if (live && live.agent && !live.status) return live.activity === "busy" ? ["busy", t("Trabajando")] : live.activity === "asking" ? ["bad", t("Espera tu respuesta")] : live.activity === "idle" ? ["on", t("Esperando")] : ["on", t("Abierta")];
  if (live) return TALK_STATES[live.status] || ["bad", live.status ? t("Estado «{status}»", { status: live.status }) : t("Abierta")];
  const hosted = (state.hosted || []).some((x) => x.conversation === conversation && !x.waitingForVsCode);
  return ["", hosted ? t("Dormida") : t("Fuera del tablero")];
}

export function renderTalk(root) {
  const others = otherLiveSessions();
  const fixedShown = shownFixed();
  const kept = keptOpen();
  const list = h("nav", { class: "talk-list", "aria-label": t("Qué sesión ver") });
  const items = h("div", { class: "talk-list-items" });
  const fill = () => fillItems(items, talkGroups(fixedShown, others).filter(([, rows]) => rows.length), kept, (k) => { setTalk(k); render(); });
  list.appendChild(items);
  fill();
  list.appendChild(h("button", { type: "button", class: "talk-new", title: t("Abre una sesión nueva en el tablero para hablar con ella"), text: t("+ Sesión nueva"), onclick: (e) => newTalkSession(e.currentTarget) }));
  list.appendChild(searchBox(fill));
  const main = h("div", { class: "talk-main" });
  root.appendChild(h("div", { class: "talk-layout" }, [list, main]));
  renderTalkMain(main, others);
}

function stateLine(conversation, dot, activity) {
  const gemini = geminiOf(conversation);
  const label = gemini ? geminiLabel(gemini.model) : claudeLabelOf(conversation);
  const mark = dot === "busy" ? "talk-spin" : dot === "on" ? "talk-live" : "";
  if (!mark) return h("span", { class: "talk-item-state", text: label ? `${activity} · ${label}` : activity });
  return h("span", { class: "talk-item-state", title: activity }, [h("span", { class: mark, role: "img", "aria-label": activity }), h("span", { text: label || activity })]);
}

function talkItem([k, label, conversation], kept, onPick) {
  const [dot, activity] = talkActivity(conversation);
  return h("button", { type: "button", class: "talk-item", "aria-current": k === talkTo ? "true" : "false", onclick: () => onPick(k) }, [
    sessionNutria(TALK_NAMES[k] || label, dot),
    h("span", { class: "talk-item-text" }, [h("span", { class: "talk-item-name" }, [label, mixed() && (FIXED_TALK.includes(k) || kept.has(k)) ? pin() : null]), stateLine(conversation, dot, activity)]),
  ]);
}

function fillItems(items, groups, kept, onPick) {
  items.textContent = "";
  const found = searchedGroups(groups);
  if (!found.length) items.appendChild(h("p", { class: "talk-list-none", text: t("Ninguna sesión encaja.") }));
  for (const [title, rows] of found) {
    items.appendChild(h("div", { class: "talk-list-title", text: title }));
    for (const row of rows) items.appendChild(talkItem(row, kept, onPick));
  }
}

let pickerOpen = false;
const closePicker = () => {
  pickerOpen = false;
  talkQuery = "";
};

function searchBox(onChange) {
  const input = h("input", { type: "search", class: "find-input talk-find", placeholder: t("Buscar una sesión"), value: talkQuery, "aria-label": t("Buscar una sesión") });
  input.addEventListener("input", () => {
    talkQuery = input.value;
    for (const other of document.querySelectorAll(".talk-find")) if (other !== input) other.value = input.value;
    onChange();
  });
  return input;
}

function renderTalkMain(root, others) {
  const groups = talkGroups(shownFixed(), others).filter(([, rows]) => rows.length);
  const choices = groups.flatMap(([, rows]) => rows);
  if (/^[0-9a-f-]{36}$/.test(talkTo) && !choices.some(([k]) => k === talkTo)) groups.push([t("Otras"), [[talkTo, t("Sesión abierta")]]]);
  const kept = keptOpen();
  const current = choices.find(([k]) => k === talkTo) || [talkTo, /^[0-9a-f-]{36}$/.test(talkTo) ? talkName(talkTo) : t(TALK_NAMES[talkTo] || "Sesión"), /^[0-9a-f-]{36}$/.test(talkTo) ? talkTo : (talkSession(talkTo) || {}).conversation];
  const [dot, what] = talkActivity(current[2]);
  const pick = h("button", { type: "button", class: "chat-pick", "aria-expanded": String(pickerOpen), "aria-label": t("Qué sesión ver"), onclick: () => { if (pickerOpen) closePicker(); else pickerOpen = true; render(); } }, [
    sessionNutria(TALK_NAMES[current[0]] || current[1], dot),
    h("span", { class: "talk-item-text" }, [h("span", { class: "talk-item-name", text: current[1] }), stateLine(current[2], dot, what)]),
    h("span", { class: "chat-pick-chev", "aria-hidden": "true", text: pickerOpen ? "▴" : "▾" }),
  ]);
  const newButton = h("button", { type: "button", class: "btn chat-new", text: t("+ Nueva"), onclick: (e) => newTalkSession(e.currentTarget) });
  root.appendChild(h("div", { class: "chat-select-row" }, [pick, newButton]));
  if (pickerOpen) {
    const items = h("div", { class: "chat-picker-items" });
    const fill = () => fillItems(items, groups, kept, (k) => { closePicker(); setTalk(k); render(); });
    const find = searchBox(fill);
    find.addEventListener("keydown", (e) => { if (e.key === "Escape") { closePicker(); render(); } });
    fill();
    root.appendChild(h("div", { class: "chat-picker" }, [find, items]));
  }
  const other = others.find((o) => o.conversation === talkTo) || (/^[0-9a-f-]{36}$/.test(talkTo) ? { conversation: talkTo, name: t("Sesión nueva") } : null);
  const awake = other && ((state.sessions && state.sessions.list) || []).some((x) => x.conversation === other.conversation);
  const sleeping = other && !awake && !justCreated.has(other.conversation) && (!others.includes(other) || shownFixed() === SHARED_TALK);
  if (sleeping) {
    const name = talkName(other.conversation);
    return sleepingTalk(root, other.conversation, name, t("«{name}» está dormida.", { name }));
  }
  if (other) {
    const close = button(t("Cerrar sesión"), {
      cls: "subtle",
      title: t("La cierra y la quita de Chats. Su conversación sigue en el historial y se puede volver a abrir desde Sesiones."),
      onClick: (b) => {
        if (!window.confirm(t("¿Cerrar «{name}»? Si está a mitad de algo, se corta. La conversación no se borra.", { name: other.name }))) return;
        b.disabled = true;
        requestOrFail("/api/host/action", { action: "sleep", conversation: other.conversation, name: other.session || other.name })
          .then(() => {
            setTalk("board");
            toast(t("«{name}» cerrada. Está en Sesiones si la quieres volver a abrir.", { name: other.name }));
            return refresh(true);
          })
          .catch((e) => {
            b.disabled = false;
            toast(t("No se pudo cerrar: {error}", { error: e.message }));
          });
      },
    });
    const panel = livePanel(other.conversation, other.name);
    const head = panel.querySelector(".term-head");
    const old = head.querySelector(".talk-close");
    if (old) old.remove();
    close.classList.add("talk-close");
    head.appendChild(close);
    return root.appendChild(panel);
  }
  const target = talkSession(talkTo);
  const label = t(TALK_NAMES[talkTo]);
  if (!target || !target.conversation) return root.appendChild(empty(t("{name} no está registrada.", { name: label }), t("Regístrala con su comando para poder verla aquí.")));
  const hosted = (state.hosted || []).some((x) => x.conversation === target.conversation && !x.waitingForVsCode);
  if (!hosted) return root.appendChild(empty(t("{name} no vive en el tablero.", { name: label }), t("Llévala al tablero desde Sesiones para verla aquí en directo.")));
  const running = ((state.sessions && state.sessions.list) || []).some((x) => x.conversation === target.conversation);
  if (!running) return sleepingTalk(root, target.conversation, target.session || TALK_NAMES[talkTo], t("{name} está dormida.", { name: label }));
  root.appendChild(livePanel(target.conversation, target.session || TALK_NAMES[talkTo]));
}

const justCreated = new Set();

function sleepingTalk(root, conversation, name, title) {
  root.appendChild(empty(title, t("Se abre sola cuando le llega algo. Si quieres hablar con ella ahora, ábrela.")));
  root.appendChild(
    h("div", { class: "talk-actions" }, [
      button(t("Abrir"), {
        cls: "primary",
        onClick: (b) => {
          b.disabled = true;
          requestOrFail("/api/host/action", { action: "open", conversation, name })
            .then((r) => {
              toast(r.startedOver ? t("La conversación anterior de «{name}» ya no existe: empieza de cero.", { name }) : t("Abriendo «{name}»…", { name }));
              return refresh(true);
            })
            .catch((e) => {
              b.disabled = false;
              toast(t("No se pudo abrir: {error}", { error: e.message }));
            });
        },
      }),
    ])
  );
}
