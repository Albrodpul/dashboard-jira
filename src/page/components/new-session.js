import { state, h } from "../lib/base.js";
import { t } from "../lib/i18n.js";

const GEMINI = "antigravity";
const EFFORTS = { low: t("bajo"), medium: t("medio"), high: t("alto"), xhigh: t("muy alto") };
const CHOICES = [
  { value: "", agent: "", model: "" },
  { value: "gemini-4-neon-medium", agent: GEMINI, model: "gemini-4-neon-medium" },
  { value: "gemini-4-carbon-medium", agent: GEMINI, model: "gemini-4-carbon-medium" },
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

function claudeLabel() {
  const p = (state.sessionProfiles || {}).area;
  if (!p || !p.model) return "Claude";
  const model = String(p.model).replace(/^claude-/, "").split("-")[0];
  return `Claude ${model.charAt(0).toUpperCase()}${model.slice(1)} · ${EFFORTS[p.effort] || p.effort || ""}`.trim();
}

export function askNewSession(question, suggested = "") {
  return new Promise((resolve) => {
    const name = h("input", { type: "text", class: "ns-name", maxlength: "60", value: suggested, "aria-label": t("Nombre de la sesión"), required: true });
    const agent = h("select", { class: "ns-agent", "aria-label": t("Agente") }, CHOICES.map((c) => h("option", { value: c.value, text: c.agent ? geminiLabel(c.model) : t("{label} (de serie)", { label: claudeLabel() }) })));
    const cancel = h("button", { type: "button", class: "btn subtle", text: t("Cancelar") });
    const create = h("button", { type: "submit", class: "btn primary", text: t("Crear") });
    const form = h("form", { method: "dialog", class: "ns-form" }, [
      h("strong", { text: question }),
      name,
      h("label", { class: "ns-field" }, [h("span", { class: "meta", text: t("Agente") }), agent]),
      h("p", { class: "meta ns-note", text: t("Gemini va con Antigravity CLI en este ordenador. Su modelo se elige ahora y no se cambia después.") }),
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
      const c = CHOICES.find((x) => x.value === agent.value) || CHOICES[0];
      answer = { name: n, agent: c.agent, model: c.model };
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
