import { h, state, toast, render, requestOrFail } from "../lib/base.js";
import { t, LOCALE } from "../lib/i18n.js";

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

export const MOON = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg>';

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

export function stayAwakeButton() {
  const mp = state.cluster && state.cluster.macPower;
  if (!mp || mp.allowed === null) return null;
  const until = awakeUntil(mp);
  const label = until ? t("Despierto hasta el {when}. Pulsa para volver al horario.", { when: wakeLabel(until) }) : t("Esta noche no se duerme: pulsa para dejar el Mac despierto hasta la próxima hora de despertar.");
  const b = h("button", { class: `stay-awake${until ? " on" : ""}`, type: "button", title: label, "aria-label": label, "aria-pressed": String(!!until) });
  b.innerHTML = MOON;
  b.appendChild(h("span", { class: "stay-awake-text", text: until ? t("Despierto") : t("Noche") }));
  b.addEventListener("click", () => {
    b.disabled = true;
    setStayAwake(mp, !until).catch((e) => toast(t("No se pudo guardar: {error}", { error: e.message }))).finally(() => (b.disabled = false));
  });
  return b;
}
