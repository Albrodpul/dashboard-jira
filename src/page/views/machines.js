import { state, h, button, when, toast, requestOrFail, render, empty, showing } from "../lib/base.js";
import { batteryIcon, batteryText, awakeUntil, wakeLabel, setStayAwake, toggleVacation } from "../components/battery.js";
import { t } from "../lib/i18n.js";
import { group, row as srow, toggle, note } from "../components/settings-ui.js";
import { quotaRows } from "../components/report.js";

let data = null;
let loading = false;
let busy = false;

function load() {
  if (loading) return;
  loading = true;
  fetch("/api/cluster/machines", { cache: "no-store" })
    .then((r) => r.json())
    .then((d) => (data = d))
    .catch(() => (data = { error: t("No se pudo leer el estado de los equipos.") }))
    .finally(() => {
      loading = false;
      if ((showing("machines") || showing("claude"))) render();
    });
}

setInterval(() => (showing("machines") || showing("claude")) && !document.hidden && load(), 5000);

function act(target, action, label) {
  busy = true;
  render();
  requestOrFail("/api/cluster/command", { target, action })
    .then(() => toast(label))
    .catch((e) => toast(t("No se pudo: {error}", { error: e.message })))
    .finally(() => {
      busy = false;
      setTimeout(load, 1500);
    });
}

const hostOf = (url) => {
  try {
    return new URL(url).hostname;
  } catch (e) {
    return "";
  }
};

function boardOf(device) {
  const boards = [data.self, data.peer].filter(Boolean);
  return boards.find((b) => b.self && hostOf(b.self) === device.dns) || null;
}

const ICON = {
  macOS: '<rect x="4" y="4" width="16" height="11" rx="1.5"/><path d="M2 19h20l-1.5-2.5h-17z"/>',
  windows: '<rect x="2.5" y="3.5" width="19" height="13" rx="1.5"/><path d="M8 20.5h8M12 16.5v4"/>',
};
const deviceIcon = (os) => {
  const el = h("span", { class: "dev-icon", "aria-hidden": "true" });
  el.innerHTML = `<svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${ICON[os] || ICON.windows}</svg>`;
  return el;
};
const fact = (label, value) => h("span", { class: "dev-fact" }, [h("span", { class: "dev-label", text: label }), " ", h("span", { class: "dev-value" }, [].concat(value))]);
const fmtDate = (d) => (d ? d.split("-").reverse().join("/") : "");

function deviceRow(device) {
  const b = boardOf(device);
  const commander = b && b.role === "primary";
  const isMac = device.os === "macOS";
  const status = !device.online ? ["off", t("Desconectado")] : !b ? ["warn", data.self && hostOf(data.self.peer) === device.dns ? t("Su tablero no responde") : t("Sin tablero")] : commander ? ["on", t("Manda")] : ["idle", t("En espera")];
  const facts = [];
  const mp = state.cluster && state.cluster.macPower;
  if (isMac && mp && mp.battery) facts.push(fact(t("Batería"), h("span", { class: "dev-battery" }, [batteryIcon(mp.battery, 24), `${mp.battery.percent} % · ${batteryText(mp.battery).toLowerCase()}`])));
  if (!device.online && device.lastSeen) facts.push(fact(t("Visto"), when(device.lastSeen)));
  if (b && commander) facts.push(fact(t("Manda desde"), when(b.since)));
  if (b && !commander && device.online) facts.push(fact(t("Copia"), t("datos {data} · conversaciones {chats}", { data: b.lastSnapshot ? when(b.lastSnapshot) : t("nunca"), chats: b.lastTranscripts ? when(b.lastTranscripts) : t("nunca") })));
  if (b && b.claudeToken && !b.claudeToken.sessions) facts.push(fact("Token", t("no tiene; cópialo desde «Cuenta de Claude»")));
  if (b && b.claudeToken && b.claudeToken.sessions && !b.claudeToken.vscode) facts.push(fact("VS Code", t("aún con /login")));
  const label = h("span", { class: "dev-name" }, [h("strong", { text: (b && b.label) || device.name }), h("span", { class: `dev-status ${status[0]}` }, [h("span", { class: "dot" }), status[1]])]);
  const desc = h("span", { class: "sg-desc dev-desc" }, [h("span", { text: [device.name, device.ip].filter(Boolean).join(" · ") }), ...facts]);
  const action = b && device.online && !commander ? button(t("Que mande el {label}", { label: b.label }), { disabled: busy, onClick: () => window.confirm(t("¿Pasar el mando al {label}? El otro ordenador para sus sesiones y este las retoma.", { label: b.label })) && act(b.label, "take", t("Pasando el mando al {label}…", { label: b.label })) }) : null;
  return srow(label, desc, action, { lead: deviceIcon(device.os), cls: `dev-row${commander ? " is-commander" : ""}${device.online ? "" : " offline"}` });
}

let job = { state: "idle" };
let jobTimer = null;
let jobBusy = false;
let jobLoaded = false;
let codeDraft = "";

function pollJob() {
  fetch("/api/claude-token/setup", { cache: "no-store" })
    .then((r) => r.json())
    .then((j) => {
      const changed = JSON.stringify(j) !== JSON.stringify(job);
      job = j;
      jobLoaded = true;
      const typing = document.activeElement && document.activeElement.classList.contains("token-code");
      if (changed && !typing && (showing("machines") || showing("claude"))) render();
      clearTimeout(jobTimer);
      if (j.state === "running") jobTimer = setTimeout(pollJob, 2000);
      if (j.state === "done") setTimeout(load, 1500);
    })
    .catch(() => {});
}

function jobAction(body, label) {
  jobBusy = true;
  render();
  requestOrFail("/api/claude-token/setup", body)
    .then((j) => {
      job = j;
      if (label) toast(label);
    })
    .catch((e) => toast(t("No se pudo: {error}", { error: e.message })))
    .finally(() => {
      jobBusy = false;
      render();
      pollJob();
    });
}

function tokenRenew() {
  const box = h("div", { class: "token-renew" });
  const startButton = (label) =>
    button(label, {
      cls: "primary",
      disabled: jobBusy,
      onClick: () => window.confirm(t("Se abrirá el navegador en este ordenador para autorizar con la cuenta de empresa. El token se guardará aquí y en el otro ordenador, y también para VS Code. ¿Seguir?")) && jobAction({ action: "start" }),
    });
  if (job.state === "running") {
    box.appendChild(h("p", { class: "setup-note", text: t("Se ha abierto el navegador en este ordenador: quien tenga la cuenta de empresa tiene que autorizar. Si no está delante, cópiale el enlace y mándaselo.") }));
    if (job.url)
      box.appendChild(
        h("div", { class: "actions" }, [
          h("a", { class: "btn link", href: job.url, target: "_blank", rel: "noopener noreferrer", text: t("Abrir el enlace de autorización") }),
          button(t("Copiar el enlace"), { onClick: () => navigator.clipboard.writeText(job.url).then(() => toast(t("Enlace copiado.")), () => toast(t("No se pudo copiar."))) }),
        ])
      );
    if (job.asksCode) {
      const input = h("input", { type: "text", class: "token-code", placeholder: t("Código que da la página al autorizar"), "aria-label": t("Código de autorización"), oninput: (e) => (codeDraft = e.target.value) });
      input.value = codeDraft;
      box.appendChild(h("div", { class: "actions" }, [input, button(t("Enviar el código"), { cls: "primary", disabled: jobBusy, onClick: () => input.value.trim() && (jobAction({ action: "code", code: input.value.trim() }, t("Código enviado.")), (codeDraft = "")) })]));
    }
    if (job.tail) box.appendChild(h("pre", { class: "token-tail", text: job.tail }));
    box.appendChild(h("div", { class: "actions" }, [button(t("Cancelar"), { cls: "subtle", disabled: jobBusy, onClick: () => jobAction({ action: "cancel" }) })]));
    return box;
  }
  if (job.state === "done") {
    const peer = job.peer === true ? t("y copiado al otro ordenador") : job.peer === false ? t("pero el otro ordenador no responde") : "";
    box.appendChild(h("p", { class: "setup-note", text: t("Listo: token guardado en este ordenador {peer}, caduca hacia el {date}. Ya vale también para VS Code: ciérralo del todo y ábrelo de nuevo en los dos ordenadores.", { peer, date: (job.expires || "").split("-").reverse().join("/") }) }));
    const acts = [startButton(t("Renovar otra vez"))];
    if (job.peer === false) acts.unshift(button(t("Copiar al otro ordenador"), { cls: "primary", disabled: jobBusy, onClick: () => jobAction({ action: "copy" }) }));
    box.appendChild(h("div", { class: "actions" }, acts));
    return box;
  }
  const mine = data.self && data.self.claudeToken, theirs = data.peer && data.peer.claudeToken;
  if (mine && mine.sessions && theirs && !theirs.sessions) {
    box.appendChild(h("p", { class: "setup-note warn", text: t("Este ordenador tiene el token y el otro no (estaría apagado al renovarlo).") }));
    box.appendChild(h("div", { class: "actions" }, [button(t("Copiar al otro ordenador"), { cls: "primary", disabled: jobBusy, onClick: () => jobAction({ action: "copy" }, t("Token copiado al otro ordenador.")) })]));
  }
  if (job.state === "failed") box.appendChild(h("p", { class: "setup-note warn", text: t("No se ha renovado: {error}", { error: job.error || t("error desconocido") }) }));
  if (job.state === "failed" && job.tail) box.appendChild(h("pre", { class: "token-tail", text: job.tail }));
  const exp = (mine && mine.expires) || (theirs && theirs.expires);
  box.appendChild(srow(exp ? t("Caduca el {date}", { date: fmtDate(exp) }) : t("Sin token"), t("Vale para las sesiones y VS Code, en los dos ordenadores. Renuévalo si caduca o si todas las sesiones caen con «Failed to authenticate». Con claude.ai abierto en la cuenta de empresa, lo autorizas tú solo."), startButton(t("Renovar"))));
  return box;
}

function devicesReady(root) {
  if (!data) {
    load();
    root.appendChild(empty(t("Mirando los equipos…"), ""));
    return false;
  }
  if (data.error) return root.appendChild(note(data.error, true)) && false;
  return true;
}

export function renderMachines(root) {
  if (!devicesReady(root)) return;
  if (!data.devices) root.appendChild(empty(t("No se pudo leer Tailscale en este ordenador."), ""));
  else root.appendChild(group(t("Equipos"), data.devices.map(deviceRow), { foot: t("El mando solo cambia cuando lo pasas con el botón o si el que manda deja de responder (apagado o suspendido): entonces el otro lo toma al minuto y lo conserva cuando el primero vuelve. Al encender por la mañana, un ordenador solo coge el mando si no manda ninguno.") }));
  root.appendChild(macSchedule());
}

export function renderSchedule(root) {
  root.appendChild(workSchedule());
  root.appendChild(vacationGroup());
}

function vacationGroup() {
  const on = !!(state.config && state.config.vacation);
  const sw = toggle(on, (checked, box) => {
    box.checked = on;
    box.disabled = true;
    toggleVacation()
      .catch((e) => toast(t("No se pudo guardar: {error}", { error: e.message })))
      .finally(() => (box.disabled = false));
  }, t("Modo vacaciones"));
  const last = state.config && state.config.vacationLastRun;
  const desc = [t("Para cuando no estás: deja YOLO siempre encendido y el Mac despierto y, cada noche a las 03:00, despliega a develop y producción (versión Z) los proyectos con cambios y pasa a revisión, en el tablero y en Jira, las tareas hechas. Te lo cuenta por Telegram."), on && last ? t("Última pasada: la noche del {day}.", { day: last }) : ""].filter(Boolean).join(" ");
  return group(t("Vacaciones"), [srow(t("Modo vacaciones"), desc, sw)], { foot: t("También con la palmera de la barra de arriba. Al apagarlo, YOLO se queda como esté.") });
}

export function renderClaude(root) {
  if (!devicesReady(root)) return;
  root.appendChild(group(t("Token de las sesiones"), [tokenRenew()]));
  root.appendChild(group(t("Cuota del plan"), quotaRows(), { foot: t("La misma que ves arriba a la derecha. Las sesiones del tablero y tus chats gastan del mismo plan.") }));
  if (!jobLoaded) pollJob();
}

const scheduleDrafts = {};

function keepDraft(key, current) {
  const d = scheduleDrafts[key];
  if (!d) return current;
  const { saved, ...values } = d;
  if (saved && Object.keys(values).every((k) => values[k] === current[k])) {
    delete scheduleDrafts[key];
    return current;
  }
  return { ...current, ...values };
}

function timeInput(key, field, value) {
  const input = h("input", { type: "time", value, class: "time-input" });
  const keep = () => {
    const d = scheduleDrafts[key] || {};
    delete d.saved;
    scheduleDrafts[key] = { ...d, [field]: input.value };
  };
  input.addEventListener("input", keep);
  input.addEventListener("change", keep);
  return input;
}

function workSchedule() {
  const s = state.workSchedule || { start: "07:30", end: "18:30" };
  const v = keepDraft("work", s);
  const start = timeInput("work", "start", v.start);
  const end = timeInput("work", "end", v.end);
  const daily = timeInput("work", "daily", v.daily || "17:00");
  const save = button(t("Guardar"), {
    onClick: (b) => {
      b.disabled = true;
      requestOrFail("/api/work-hours", { start: start.value, end: end.value, daily: daily.value })
        .then(() => {
          scheduleDrafts.work = { start: start.value, end: end.value, daily: daily.value, saved: true };
          toast(t("Jornada de {start} a {end}, de lunes a viernes; la daily se redacta a las {daily}.", { start: start.value, end: end.value, daily: daily.value }));
        })
        .catch((e) => toast(t("No se pudo guardar: {error}", { error: e.message })))
        .finally(() => (b.disabled = false));
    },
  });
  const rows = [srow(t("Empieza"), t("Arrancan las sesiones fijas, se vigila Jira y salen los seguimientos."), start), srow(t("Acaba"), t("Se paran los proyectos. Fuera de la jornada, solo con «Activarlo todo»."), end), srow(t("Hora de la daily"), t("Cuando se redacta el resumen del día."), daily)];
  const mp = (state.cluster && state.cluster.macPower) || null;
  const toMin = (x) => Number(x.slice(0, 2)) * 60 + Number(x.slice(3));
  const warn = mp && mp.schedule && (toMin(mp.schedule.wake) > toMin(s.start) || toMin(mp.schedule.sleep) < toMin(s.end)) ? note(t("El Mac está despierto de {wake} a {sleep}: no cubre toda la jornada.", { wake: mp.schedule.wake, sleep: mp.schedule.sleep }), true) : null;
  return group(t("Jornada, de lunes a viernes"), rows, { foot: [warn, h("div", { class: "actions" }, [save])].filter(Boolean) });
}

function weeklyOffRow(mp, s) {
  const on = s.weeklyOff !== false;
  const sw = toggle(on, (checked, box) => {
    box.disabled = true;
    requestOrFail("/api/mac-power", { weeklyOff: checked })
      .then(() => toast(checked ? t("Se apagará los viernes a las {sleep} y se encenderá el lunes a las {wake}.", { sleep: s.sleep, wake: s.wake }) : t("Ya no se apaga los viernes: el fin de semana se queda dormido.")))
      .finally(() => (box.disabled = false));
  }, t("Apagarlo el fin de semana"));
  const desc = [h("span", { class: "sg-desc", text: t("El viernes a las {sleep} se apaga y el lunes a las {wake} se enciende. Un reinicio a la semana limpia memoria y procesos atascados; apagado o dormido gasta lo mismo de batería.", { sleep: s.sleep, wake: s.wake }) })];
  if (on && mp && mp.autoLogin === false) desc.push(note([t("Falta activar el inicio de sesión automático: sin él, el lunes se encenderá pero se quedará en la pantalla de contraseña y no arrancará nada hasta que entres."), h("p", { class: "meta", text: t("Ajustes del Sistema → Usuarios y grupos → «Iniciar sesión automáticamente como» → tu usuario.") })], true));
  return srow(t("Apagarlo el fin de semana"), h("span", { class: "sg-desc-wrap" }, desc), sw);
}

function stayAwakeRow(mp) {
  const until = awakeUntil(mp);
  const sw = toggle(!!until, (checked, box) => {
    box.disabled = true;
    setStayAwake(mp, checked).finally(() => (box.disabled = false));
  }, t("Esta noche no se duerme"));
  const desc = until ? t("Despierto hasta el {when}. Apágalo para volver al horario.", { when: wakeLabel(until) }) : t("Lo deja despierto hasta la próxima hora de despertar (si es viernes, hasta el lunes). También con la taza de café de la barra de arriba.");
  return srow(t("Esta noche no se duerme"), desc, sw);
}

function macSchedule() {
  const mp = (state.cluster && state.cluster.macPower) || null;
  const s = (mp && mp.schedule) || { wake: "06:00", sleep: "21:00" };
  const v = keepDraft("mac", s);
  const wake = timeInput("mac", "wake", v.wake);
  const sleep = timeInput("mac", "sleep", v.sleep);
  const save = button(t("Guardar"), {
    onClick: (b) => {
      b.disabled = true;
      requestOrFail("/api/mac-power", { wake: wake.value, sleep: sleep.value })
        .then(() => (scheduleDrafts.mac = { wake: wake.value, sleep: sleep.value, saved: true }))
        .then(() => toast(t("El Mac se despertará a las {wake} y se dormirá a las {sleep}, de lunes a viernes.", { wake: wake.value, sleep: sleep.value })))
        .finally(() => (b.disabled = false));
    },
  });
  const rows = [srow(t("Se despierta"), t("De lunes a viernes. No se duerme ni con la tapa cerrada; solo si baja del 10 % sin cargador."), wake), srow(t("Se duerme"), null, sleep), stayAwakeRow(mp)];
  const foot = [h("div", { class: "actions" }, [save])];
  if (mp && mp.allowed === false)
    foot.unshift(
      note([
        t("Falta un permiso para que el Mac pueda programar su despertar y quedarse despierto con la tapa cerrada. Ejecuta esto una vez en la terminal del Mac (te pedirá tu contraseña):"),
        h("code", { class: "cmd", text: "echo \"$(whoami) ALL=(root) NOPASSWD: /usr/bin/pmset\" | sudo tee /etc/sudoers.d/nutria-pmset" }),
        h("p", { class: "meta", text: t("Solo permite al tablero usar pmset, el ajuste de energía del Mac; nada más.") }),
      ], true)
    );
  return h("div", { class: "sg-stack" }, [group(t("Mac despierto"), rows, { foot }), group(t("Fin de semana"), [weeklyOffRow(mp, s)])]);
}
