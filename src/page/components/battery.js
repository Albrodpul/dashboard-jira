import { h, state, toast, render, requestOrFail, refresh } from "../lib/base.js";
import { t, tn, LOCALE } from "../lib/i18n.js";

export function batteryLevel(bat) {
  if (!bat) return "";
  if (bat.charging) return "charging";
  if (!bat.onAC && bat.percent <= 20) return "low";
  if (!bat.onAC && bat.percent <= 35) return "mid";
  return "ok";
}

export function batteryText(bat) {
  if (!bat) return "";
  if (bat.charging) return t("Cargando");
  if (bat.onAC) return bat.percent >= 99 ? t("Cargada") : t("Enchufado");
  return t("Con batería");
}

export function batteryIcon(bat, size = 26) {
  const pct = Math.max(0, Math.min(100, bat ? bat.percent : 0));
  const inner = 18 * (pct / 100);
  const bolt = bat && bat.charging ? '<path class="bat-bolt" d="M13.6 2.6 9.4 8.3h2.9l-1.1 4.1 4.3-5.9h-3z"/>' : "";
  const plug = bat && bat.onAC && !bat.charging ? '<path class="bat-plug" d="M10.5 5.2v4.6M13.5 5.2v4.6"/>' : "";
  const svg = `<svg viewBox="0 0 26 15" width="${size}" height="${Math.round((size * 15) / 26)}" aria-hidden="true"><rect class="bat-shell" x="0.75" y="0.75" width="21.5" height="13.5" rx="3.5"/><rect class="bat-cap" x="23.2" y="4.6" width="2.1" height="5.8" rx="1"/><rect class="bat-fill" x="2.5" y="2.5" width="${inner.toFixed(2)}" height="10" rx="2"/>${bolt}${plug}</svg>`;
  const el = h("span", { class: `battery ${batteryLevel(bat)}` });
  el.innerHTML = svg;
  return el;
}

export function batteryBadge(bat, label = "Mac") {
  if (!bat) return null;
  const when = new Date(bat.at).toLocaleTimeString(LOCALE, { timeZone: "Europe/Madrid", hour: "2-digit", minute: "2-digit" });
  return h("span", { class: `battery-badge ${batteryLevel(bat)}`, title: t("Batería del Mac: {percent} %, {state} (leída a las {time})", { percent: bat.percent, state: batteryText(bat).toLowerCase(), time: when }) }, [
    label ? h("span", { class: "battery-label", text: label }) : null,
    batteryIcon(bat),
    h("span", { class: "battery-pct", text: `${bat.percent}%` }),
  ]);
}

export const COFFEE = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M17 8h1a4 4 0 0 1 0 8h-1"/><path d="M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4z"/><path d="M6 2v2M10 2v2M14 2v2"/></svg>';
export const PALM = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M13 8c0-2.76-2.46-5-5.5-5S2 5.24 2 8h2l1-1 1 1h4"/><path d="M13 7.14A5.82 5.82 0 0 1 16.5 6c3.04 0 5.5 2.24 5.5 5h-3l-1-1-1 1h-3"/><path d="M5.89 9.71c-2.15 2.15-2.3 5.47-.35 7.43l4.24-4.25.7-.7.71-.71 2.12-2.12c-1.95-1.96-5.27-1.8-7.42.35"/><path d="M11 15.5c.5 2.5-.17 4.5-1 6.5h4c2-5.5-.5-12-1-14"/></svg>';

export function nextWake(wake) {
  const [hh, mm] = (wake || "06:00").split(":").map(Number);
  const d = new Date();
  d.setHours(hh, mm, 0, 0);
  do d.setDate(d.getDate() + 1);
  while (d.getDay() === 0 || d.getDay() === 6);
  return d;
}

export function awakeUntil(mp) {
  const until = mp && mp.stayAwakeUntil ? new Date(mp.stayAwakeUntil) : null;
  return until && until > new Date() ? until : null;
}

export function wakeLabel(d) {
  return d.toLocaleString(LOCALE, { weekday: "long", hour: "2-digit", minute: "2-digit" });
}

export function setStayAwake(mp, on) {
  const schedule = (mp && mp.schedule) || { wake: "06:00", sleep: "21:00" };
  const target = on ? nextWake(schedule.wake) : null;
  return requestOrFail("/api/mac-power/stay-awake", { until: target ? target.toISOString() : null }).then((r) => {
    if (mp) mp.stayAwakeUntil = r && r.stayAwakeUntil ? r.stayAwakeUntil : null;
    toast(on ? t("El Mac no se dormirá hasta el {when}.", { when: wakeLabel(target) }) : t("El Mac vuelve a su horario: se dormirá a las {sleep}.", { sleep: schedule.sleep }));
    render();
  });
}

export function stayAwakeLabel(mp) {
  const until = awakeUntil(mp);
  const label = until ? t("Mac despierto hasta el {when}. Pulsa para volver al horario.", { when: wakeLabel(until) }) : t("Mac despierto esta noche: pulsa para que no se duerma hasta la próxima hora de despertar (si es viernes, hasta el lunes).");
  return state.config && state.config.vacation ? `${label} ${t("El modo vacaciones ya lo mantiene despierto.")}` : label;
}

export function vacationLabel() {
  const on = !!(state.config && state.config.vacation);
  return on
    ? t("Modo vacaciones activo: YOLO siempre encendido, el Mac despierto y, cada noche a las 03:00, despliegue de lo que tenga cambios y las tareas hechas a revisión. Pulsa para apagarlo.")
    : t("Modo vacaciones: deja YOLO siempre encendido y el Mac despierto y, cada noche a las 03:00, despliega a develop y producción (versión Z) los proyectos con cambios y pasa a revisión, en el tablero y en Jira, las tareas hechas. Te lo cuenta por Telegram.");
}

export function toggleVacation() {
  const on = !(state.config && state.config.vacation);
  if (on) {
    const pending = state.config && state.config.yolo ? 0 : (state.tasks || []).filter((x) => x.status === "pending").length;
    const yolo = pending ? ` ${tn(pending, "Enciende el modo YOLO: la tarea de Pendientes se enviará ya.", "Enciende el modo YOLO: las {n} tareas de Pendientes se enviarán ya.")}` : "";
    if (!window.confirm(`${t("¿Activar el modo vacaciones? Cada noche a las 03:00 desplegará a develop y producción lo que tenga cambios y pasará a revisión en Jira las tareas hechas.")}${yolo}`)) return Promise.resolve();
  }
  return requestOrFail("/api/config", { vacation: on }).then(() => {
    toast(on ? t("Modo vacaciones activo. YOLO queda encendido y el Mac no se dormirá.") : t("Modo vacaciones apagado. YOLO sigue como estaba; apágalo aparte si quieres."));
    return refresh(true);
  });
}

export function vacationButton(cls) {
  const on = !!(state.config && state.config.vacation);
  const label = vacationLabel();
  const b = h("button", { class: `${cls}${on ? " on" : ""}`, type: "button", title: label, "aria-label": label, "aria-pressed": String(on) });
  b.innerHTML = PALM;
  b.addEventListener("click", () => {
    b.disabled = true;
    toggleVacation()
      .catch((e) => toast(t("No se pudo guardar: {error}", { error: e.message })))
      .finally(() => (b.disabled = false));
  });
  return b;
}

export function stayAwakeButton(cls = "stay-awake") {
  const mp = state.cluster && state.cluster.macPower;
  if (!mp || mp.allowed === null) return null;
  const until = awakeUntil(mp);
  const label = stayAwakeLabel(mp);
  const b = h("button", { class: `${cls}${until ? " on" : ""}`, type: "button", title: label, "aria-label": label, "aria-pressed": String(!!until) });
  b.innerHTML = COFFEE;
  b.addEventListener("click", () => {
    b.disabled = true;
    setStayAwake(mp, !until).catch((e) => toast(t("No se pudo guardar: {error}", { error: e.message }))).finally(() => (b.disabled = false));
  });
  return b;
}
