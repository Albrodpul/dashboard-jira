import { state, h } from "../lib/base.js";
import { t } from "../lib/i18n.js";

const GEMINI = "antigravity";
const EFFORTS = { low: t("bajo"), medium: t("medio"), high: t("alto"), xhigh: t("muy alto"), max: t("máximo") };
const CLAUDE_EFFORTS = ["low", "medium", "high", "xhigh", "max"];
export const GEMINI_FAMILIES = [
  { id: "neon", label: "Neon", efforts: ["low", "medium", "high", "xhigh"] },
  { id: "carbon", label: "Carbon", efforts: ["low", "medium", "high"] },
  { id: "hydrogen", label: "Hydrogen", efforts: ["low", "medium", "high", "xhigh"] },
];
const MODELS = [
  { group: "Claude", id: "fable", label: "Fable", efforts: CLAUDE_EFFORTS },
  { group: "Claude", id: "opus", label: "Opus", efforts: CLAUDE_EFFORTS },
  { group: "Claude", id: "sonnet", label: "Sonnet", efforts: CLAUDE_EFFORTS },
  { group: "Claude", id: "haiku", label: "Haiku", efforts: CLAUDE_EFFORTS },
  { group: "Gemini", id: "neon", label: "Neon", efforts: ["low", "medium", "high", "xhigh"] },
  { group: "Gemini", id: "carbon", label: "Carbon", efforts: ["low", "medium", "high"] },
  { group: "Gemini", id: "hydrogen", label: "Hydrogen", efforts: ["low", "medium", "high", "xhigh"] },
];

export function geminiLabel(model) {
  const m = /^gemini-\d+-([a-z]+)-([a-z]+)$/.exec(String(model || ""));
  if (!m) return "Gemini";
  return `Gemini ${m[1].charAt(0).toUpperCase()}${m[1].slice(1)} · ${EFFORTS[m[2]] || m[2]}`;
}

export function geminiOf(conversation) {
  if (!conversation) return null;
  const hosted = (state.hosted || []).find((x) => x.conversation === conversation);
  const area = (state.areas || []).find((a) => a.conversation === conversation);
  const found = [hosted, area].find((x) => x && x.agent);
  return found && found.agent === GEMINI ? { model: found.model || "" } : null;
}

export function claudeLabelOf(conversation) {
  const p = (state.convProfiles || {})[conversation];
  if (!p || !p.model) return "";
  const m = MODELS.find((x) => x.id === String(p.model).replace(/^claude-/, "").split("-")[0]);
  return `${m ? m.label : p.model}${p.effort ? ` · ${EFFORTS[p.effort] || p.effort}` : ""}`;
}

function claudeDefaults() {
  const p = (state.sessionProfiles || {}).area || {};
  const model = String(p.model || "opus").replace(/^claude-/, "").split("-")[0];
  return { model: MODELS.some((m) => m.id === model) ? model : "opus", effort: p.effort || "medium" };
}

function fieldsOf(modelId, effort, defaults) {
  const m = MODELS.find((x) => x.id === modelId) || MODELS[1];
  if (m.group === "Gemini") return { agent: GEMINI, model: `gemini-4-${m.id}-${effort}` };
  const out = {};
  if (m.id !== defaults.model) out.model = m.id;
  if (effort !== defaults.effort) out.effort = effort;
  return out;
}

export function askNewSession(question, suggested = "") {
  return new Promise((resolve) => {
    const name = h("input", { type: "text", class: "ns-name", maxlength: "60", value: suggested, "aria-label": t("Nombre de la sesión"), required: true });
    const defaults = claudeDefaults();
    const model = h("select", { class: "ns-model", "aria-label": t("Modelo") }, ["Claude", "Gemini"].map((g) => h("optgroup", { label: g }, MODELS.filter((m) => m.group === g).map((m) => h("option", { value: m.id, text: m.id === defaults.model ? t("{label} (de serie)", { label: `${g} ${m.label}` }) : `${g} ${m.label}` })))));
    const effort = h("select", { class: "ns-effort", "aria-label": t("Esfuerzo") });
    const fillEfforts = (keep) => {
      const m = MODELS.find((x) => x.id === model.value) || MODELS[1];
      const wanted = m.efforts.includes(keep) ? keep : m.efforts.includes("medium") ? "medium" : m.efforts[0];
      effort.replaceChildren(...m.efforts.map((e) => h("option", { value: e, text: m.group === "Claude" && m.id === defaults.model && e === defaults.effort ? t("{label} (de serie)", { label: EFFORTS[e] }) : EFFORTS[e] })));
      effort.value = wanted;
    };
    model.value = defaults.model;
    fillEfforts(defaults.effort);
    model.addEventListener("change", () => fillEfforts(effort.value));
    const cancel = h("button", { type: "button", class: "btn subtle", text: t("Cancelar") });
    const create = h("button", { type: "submit", class: "btn primary", text: t("Crear") });
    const form = h("form", { method: "dialog", class: "ns-form" }, [
      h("strong", { text: question }),
      name,
      h("div", { class: "ns-row" }, [h("label", { class: "ns-field" }, [h("span", { class: "meta", text: t("Modelo") }), model]), h("label", { class: "ns-field" }, [h("span", { class: "meta", text: t("Esfuerzo") }), effort])]),
      h("p", { class: "meta ns-note", text: t("Gemini va con Antigravity CLI en este ordenador. Modelo y esfuerzo se pueden cambiar luego desde el chat, sin pasar de Claude a Gemini ni al revés.") }),
      h("div", { class: "actions" }, [cancel, create]),
    ]);
    const dialog = h("dialog", { class: "ns-dialog" }, [form]);
    let answer = null;
    form.addEventListener("submit", (e) => {
      const n = name.value.trim();
      if (!n) {
        e.preventDefault();
        return name.focus();
      }
      const fields = fieldsOf(model.value, effort.value, defaults);
      answer = { name: n, agent: fields.agent || "", fields };
    });
    cancel.addEventListener("click", () => dialog.close());
    dialog.addEventListener("close", () => {
      dialog.remove();
      resolve(answer);
    });
    document.body.appendChild(dialog);
    dialog.showModal();
    name.focus();
    name.select();
  });
}
