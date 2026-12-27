import { state, h, when, fmtDay, post } from "../lib/base.js";
import { t, LOCALE } from "../lib/i18n.js";
import { PALM } from "./battery.js";

export const YOLO_ICON = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M13 2 4 14h7l-1 8 9-12h-7z"/></svg>';
const CLOCK = '<svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/></svg>';
const MOON = '<svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z"/></svg>';

let openMode = null;

function sinceText(iso) {
  const at = Date.parse(iso || "");
  if (!at) return "";
  const day = fmtDay.format(new Date(at));
  return day === fmtDay.format(new Date()) ? t("desde las {time}", { time: when(iso) }) : t("desde el {day}", { day });
}

function hoursMode() {
  const ot = state.config && state.config.overtime;
  if (!ot && state.workHours !== false) return null;
  return {
    id: "hours",
    icon: ot ? CLOCK : MOON,
    name: ot ? t("Fuera de horario") : t("En reposo"),
    note: ot ? sinceText(ot.since) : t("fuera de horario"),
    text: ot ? t("El Mac no se duerme, las sesiones no se duermen solas y el reporte sigue revisando Jira. Termínalo cuando acabes; si se te olvida, se apaga solo al empezar la jornada.") : t("Si necesitas trabajar ahora, actívalo todo: arranca el reporte, el seguimiento y los servidores, y nada se duerme hasta que lo termines."),
    action: ot ? t("Terminar y dormir todo") : t("Activarlo todo"),
    primary: !ot,
    confirm: ot ? t("¿Terminar? Se paran los servidores de desarrollo, se duermen las sesiones sin trabajo pendiente y el Mac vuelve a poder dormirse.") : "",
    run: () => post("/api/overtime", { on: !ot }, ot ? t("Fuera de horario terminado: todo vuelve a dormirse.") : t("Arrancando todo: el reporte, el seguimiento y los servidores, en un par de minutos.")),
  };
}

function autoMode() {
  const c = state.config || {};
  if (!c.yolo) return null;
  const from = Date.parse(c.yoloAt || "") || 0;
  const sent = (state.tasks || []).filter((x) => x.approvedVia === "yolo" && (Date.parse(x.decidedAt || "") || 0) >= from).length;
  const text = t("Las tareas pendientes van solas a su sesión (si no tienen, el tablero crea una con el nombre del epic) y los posibles errores del seguimiento, a la sesión de errores.");
  return {
    id: "auto",
    icon: c.vacation ? PALM : YOLO_ICON,
    name: c.vacation ? t("Vacaciones") : t("YOLO"),
    note: sinceText(c.vacation ? c.vacationAt : c.yoloAt),
    text: c.vacation ? `${text} ${t("Cada noche a las 03:00 se despliega lo que tenga cambios y las tareas hechas pasan a revisión.")}` : text,
    extra: h("span", { class: "power", title: t("Tareas enviadas solas desde que lo encendiste: {n}", { n: sent }) }, [h("small", { text: t("Nivel de poder") }), h("b", { text: ((sent + 1) * 1000).toLocaleString(LOCALE) })]),
    action: t("Apagar"),
    confirm: c.vacation ? t("El modo vacaciones mantiene YOLO encendido. ¿Apagar los dos?") : "",
    run: () => post("/api/config", c.vacation ? { yolo: false, vacation: false } : { yolo: false }, c.vacation ? t("Modo vacaciones y modo YOLO apagados: las tareas nuevas esperan a que pulses Hacer.") : t("Modo YOLO apagado: las tareas nuevas esperan a que pulses Hacer.")),
  };
}

function modePanel(m) {
  const act = h("button", { type: "button", class: `btn${m.primary ? " primary" : ""}`, text: m.action });
  act.addEventListener("click", () => {
    if (m.confirm && !window.confirm(m.confirm)) return;
    act.disabled = true;
    Promise.resolve(m.run()).finally(() => (act.disabled = false));
  });
  return h("div", { class: "mode-panel", id: "mode-panel" }, [h("p", { text: m.text }), h("div", { class: "mode-actions" }, [m.extra || null, act])]);
}

export function modeStrip() {
  const modes = [hoursMode(), autoMode()].filter(Boolean);
  if (!modes.length) return null;
  const open = modes.find((m) => m.id === openMode);
  const box = h("div", { class: "modes" });
  const pills = modes.map((m) => {
    const on = m === open;
    const b = h("button", { type: "button", class: `mode-pill${on ? " open" : ""}`, "aria-expanded": String(on), "aria-controls": "mode-panel", "data-mode": m.id });
    b.innerHTML = m.icon;
    b.append(h("strong", { text: m.name }), m.note ? h("span", { text: m.note }) : "", h("i", { class: "mode-arrow" }));
    b.addEventListener("click", () => {
      openMode = on ? null : m.id;
      const next = modeStrip();
      box.replaceWith(next);
      next.querySelector(`[data-mode="${m.id}"]`).focus();
    });
    return b;
  });
  box.append(h("div", { class: "mode-row" }, pills));
  if (open) box.append(modePanel(open));
  return box;
}
