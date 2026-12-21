import { h, when, state, refresh } from "../lib/base.js";
import { t } from "../lib/i18n.js";
import { markdown } from "../lib/markdown.js";
import { decide } from "./permissions.js";
import { pendingFor, answerable, answerKeys } from "../lib/answers.js";

const POLL_MS = 3000;
const LIMIT = 150;
const VIEW_KEY = "chat-view";
const KEY_GAP_MS = 900;

export function savedView() {
  try {
    return localStorage.getItem(VIEW_KEY) === "conversation" ? "conversation" : "terminal";
  } catch (e) {
    return "terminal";
  }
}

export function saveView(view) {
  try {
    if (view === "conversation") localStorage.setItem(VIEW_KEY, view);
    else localStorage.removeItem(VIEW_KEY);
  } catch (e) {}
  document.dispatchEvent(new CustomEvent("chat-view", { detail: view }));
}

function stateDot(status) {
  const label = status === "running" ? t("En marcha") : status === "error" ? t("Con error") : t("Hecho");
  const cls = status === "running" ? "talk-spin" : `conv-dot ${status === "error" ? "err" : "ok"}`;
  return h("span", { class: cls, role: "img", title: label, "aria-label": label });
}

function toolName(name) {
  return String(name || "").startsWith("mcp__") ? "MCP" : name;
}

function identity(item) {
  if (item.id) return `${item.kind}:${item.id}`;
  return `${item.kind}:${item.at || ""}:${String(item.text || "").slice(0, 60)}`;
}

function md(text, cls = "conv-md") {
  const body = h("div", { class: cls });
  body.innerHTML = markdown(text);
  return body;
}

function keepOpen(d, key, ctx) {
  d.setAttribute("data-id", key);
  if (ctx.open.has(key)) d.open = true;
  return d;
}

function agentCard(item, ctx) {
  const key = identity(item);
  const dotSlot = h("span", { class: "conv-agent-dot" });
  const hint = h("span", { class: "conv-agent-hint" });
  const head = h("summary", { class: "conv-agent-head" }, [dotSlot, h("strong", { text: item.description || t("Subagente") }), h("span", { class: "conv-agent-type", text: item.agentType || "" }), hint]);
  const result = h("div", { class: "conv-agent-result" });
  const note = h("p", { class: "conv-note", text: t("Cargando…") });
  const nested = h("div", { class: "conv-list conv-nested" });
  const d = keepOpen(h("details", { class: "conv-agent" }, [head, h("div", { class: "conv-agent-body" }, [result, note, nested])]), key, ctx);
  const list = listOf(nested, ctx);
  let current = item;
  let loaded = false;
  let busy = false;
  let lastBody = "";
  const paint = () => {
    dotSlot.replaceChildren(stateDot(current.status));
    hint.textContent = current.status === "running" && current.hint ? current.hint : "";
    hint.hidden = !hint.textContent;
    result.replaceChildren(...(current.result ? [h("p", { class: "conv-agent-label", text: t("Resultado") }), md(current.result)] : []));
  };
  const load = () => {
    if (busy || !current.id) return;
    busy = true;
    fetch(`/api/conversation?conversation=${encodeURIComponent(ctx.conversation)}&agent=${encodeURIComponent(current.id)}&limit=${LIMIT}`, { cache: "no-store" })
      .then((r) => (r.ok ? r.text() : Promise.reject(new Error(`error ${r.status}`))))
      .then((body) => {
        loaded = true;
        if (body === lastBody) return;
        lastBody = body;
        const data = JSON.parse(body);
        const items = Array.isArray(data.items) ? data.items : [];
        list.update(items);
        note.hidden = items.length > 0;
        note.textContent = data.missing ? t("No hay detalle guardado de este subagente.") : t("Aún no ha hecho nada.");
      })
      .catch(() => {
        note.hidden = false;
        note.textContent = t("No se pudo leer el subagente; se reintenta solo.");
        lastBody = "";
      })
      .finally(() => (busy = false));
  };
  d.addEventListener("toggle", () => d.open && load());
  d.patch = (next) => {
    current = next;
    paint();
  };
  d.refresh = () => {
    if (!d.open) return;
    if (current.status === "running" || !loaded) load();
    list.refresh();
  };
  paint();
  return d;
}

function renderItem(item, ctx) {
  if (item.kind === "user") {
    return h("div", { class: "conv-msg conv-user" }, [
      h("div", { class: "conv-bubble" }, [item.from ? h("span", { class: "conv-from", text: item.from }) : null, h("span", { class: "conv-text", text: item.text })]),
      item.at ? h("span", { class: "conv-at", text: when(item.at) }) : null,
    ]);
  }
  if (item.kind === "assistant") return h("div", { class: "conv-msg conv-assistant" }, [md(item.text)]);
  if (item.kind === "thinking") return keepOpen(h("details", { class: "conv-think" }, [h("summary", { text: t("Pensamiento") }), md(item.text)]), identity(item), ctx);
  if (item.kind === "subagent") return agentCard(item, ctx);
  const d = h("details", { class: `conv-tool${item.status === "error" ? " err" : ""}` }, [
    h("summary", {}, [stateDot(item.status), h("span", { class: "conv-tool-name", text: toolName(item.name) }), h("span", { class: "conv-tool-sum", text: item.summary || "" })]),
    h("pre", { class: "conv-tool-out", text: item.result || item.summary || "" }),
  ]);
  return keepOpen(d, identity(item), ctx);
}

function listOf(container, ctx) {
  let nodes = [];
  let ids = [];
  let keys = [];
  const rebuild = (items) => {
    nodes = items.map((x) => renderItem(x, ctx));
    container.replaceChildren(...nodes);
  };
  return {
    update(items) {
      const nextIds = items.map(identity);
      const nextKeys = items.map((x) => JSON.stringify(x));
      const shift = nextIds.length ? ids.indexOf(nextIds[0]) : -1;
      const aligned = shift >= 0 && ids.length - shift <= nextIds.length && ids.slice(shift).every((id, i) => id === nextIds[i]);
      if (!aligned) rebuild(items);
      else {
        for (const n of nodes.slice(0, shift)) n.remove();
        nodes = nodes.slice(shift);
        const oldKeys = keys.slice(shift);
        items.forEach((item, i) => {
          if (i < nodes.length) {
            if (oldKeys[i] === nextKeys[i]) return;
            if (nodes[i].patch) return nodes[i].patch(item);
            const n = renderItem(item, ctx);
            nodes[i].replaceWith(n);
            nodes[i] = n;
            return;
          }
          const n = renderItem(item, ctx);
          container.appendChild(n);
          nodes.push(n);
        });
      }
      ids = nextIds;
      keys = nextKeys;
    },
    refresh() {
      for (const n of nodes) if (n.refresh) n.refresh();
    },
  };
}

export function conversationView(conversation, opts = {}) {
  const { onUnsupported, send, openTerminal } = typeof opts === "function" ? { onUnsupported: opts } : opts;
  const note = h("p", { class: "conv-note", hidden: true });
  const list = h("div", { class: "conv-list" });
  const empty = h("p", { class: "conv-empty", hidden: true, text: t("Aún no hay mensajes que mostrar.") });
  const pending = h("div", { class: "conv-pending", "aria-live": "polite" });
  const root = h("div", { class: "conv-view", hidden: true, role: "log", "aria-label": t("Conversación") }, [note, list, empty, pending]);
  const ctx = { conversation, open: new Set() };
  const main = listOf(list, ctx);
  const answered = new Map();
  let items = [];
  let pendingKey = "";
  let lastBody = "";
  let timer = null;
  let busy = false;
  let active = false;

  root.addEventListener(
    "toggle",
    (e) => {
      const id = e.target.getAttribute && e.target.getAttribute("data-id");
      if (!id) return;
      if (e.target.open) ctx.open.add(id);
      else ctx.open.delete(id);
    },
    true
  );

  const atBottom = () => root.scrollHeight - root.scrollTop - root.clientHeight < 48;
  const soon = () => {
    refresh(true);
    setTimeout(poll, 1500);
  };
  const typeKeys = (keys) => {
    if (!send) return;
    keys.forEach((k, i) => setTimeout(() => send(k), i * KEY_GAP_MS));
  };
  const markAnswered = (id, text) => {
    answered.set(id, text);
    paintPending(true);
    soon();
  };
  const doneCard = (title, text) => h("div", { class: "conv-pending-card answered" }, [h("strong", { text: title }), h("p", { class: "conv-pending-done", text })]);

  const permCard = (p) => {
    if (answered.has(p.id)) return doneCard(p.label || t("Permiso"), answered.get(p.id));
    const act = (decision, label, cls) =>
      h("button", {
        class: `btn${cls ? " " + cls : ""}`,
        type: "button",
        text: label,
        onclick: (e) => {
          const r = decide(p, decision, e.currentTarget);
          if (r) r.then((ok) => ok !== false && markAnswered(p.id, decision === "deny" ? t("Denegado.") : t("Permitido.")));
        },
      });
    const actions = [act("allow", t("Permitir"), "primary")];
    if (!p.protected && !p.native) actions.push(act("always", t("Permitir siempre")));
    actions.push(act("deny", t("Denegar"), "subtle"));
    return h("div", { class: "conv-pending-card" }, [h("span", { class: "conv-pending-kind", text: t("Pide permiso") }), h("strong", { text: p.label || "" }), p.detail ? h("pre", { class: "conv-pending-text", text: p.detail }) : null, h("div", { class: "conv-pending-actions" }, actions)]);
  };

  const terminalButton = () => (openTerminal ? h("button", { class: "btn", type: "button", text: t("Ábrelo en el terminal"), onclick: () => openTerminal() }) : null);

  const screenCard = (stuck, why) =>
    h("div", { class: "conv-pending-card" }, [
      h("span", { class: "conv-pending-kind", text: stuck.kind === "question" ? t("Te está preguntando algo") : t("Parada en un diálogo") }),
      why ? h("p", { class: "conv-pending-why", text: why }) : null,
      stuck.text ? h("pre", { class: "conv-pending-text", text: stuck.text }) : null,
      h("div", { class: "conv-pending-actions" }, [terminalButton()]),
    ]);

  const askCard = (ask) => {
    if (answered.has(ask.id)) return doneCard(t("Pregunta"), answered.get(ask.id));
    const qs = ask.questions;
    const picks = qs.map(() => null);
    const submit = h("button", { class: "btn primary", type: "button", text: t("Enviar respuestas"), disabled: true });
    const blocks = qs.map((q, qi) => {
      const buttons = q.options.map((o, oi) =>
        h(
          "button",
          {
            type: "button",
            class: "conv-option",
            "aria-pressed": qs.length > 1 ? "false" : null,
            onclick: () => {
              if (qs.length === 1) {
                typeKeys(answerKeys([oi]));
                return markAnswered(ask.id, t("Respondido: {answer}", { answer: o.label }));
              }
              picks[qi] = oi;
              buttons.forEach((b, i) => b.setAttribute("aria-pressed", String(i === oi)));
              submit.disabled = picks.some((x) => x === null);
            },
          },
          [h("span", { class: "conv-option-label", text: o.label }), o.description ? h("span", { class: "conv-option-desc", text: o.description }) : null]
        )
      );
      return h("div", { class: "conv-question" }, [q.header ? h("span", { class: "conv-pending-kind", text: q.header }) : null, h("strong", { text: q.question }), h("div", { class: "conv-options" }, buttons)]);
    });
    const kids = [...blocks];
    if (qs.length === 1) {
      const input = h("input", { type: "text", class: "conv-other-input", placeholder: t("Otra respuesta"), "aria-label": t("Otra respuesta") });
      const go = () => {
        const text = input.value.trim();
        if (!text) return input.focus();
        typeKeys(answerKeys([0], { index: qs[0].options.length, text }));
        markAnswered(ask.id, t("Respondido: {answer}", { answer: text }));
      };
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          go();
        }
      });
      kids.push(h("div", { class: "conv-other" }, [input, h("button", { class: "btn", type: "button", text: t("Enviar"), onclick: go })]));
    } else {
      submit.addEventListener("click", () => {
        if (picks.some((x) => x === null)) return;
        typeKeys(answerKeys(picks));
        markAnswered(ask.id, t("Respondido: {answer}", { answer: picks.map((p, i) => qs[i].options[p].label).join(" · ") }));
      });
      kids.push(h("div", { class: "conv-pending-actions" }, [submit, terminalButton()]));
    }
    return h("div", { class: "conv-pending-card" }, kids);
  };

  const paintPending = (force) => {
    const { perms, stuck, ask } = pendingFor(state, conversation, items);
    const key = JSON.stringify([perms.map((p) => p.id), stuck && stuck.kind, ask ? ask.id : stuck && stuck.text, [...answered.keys()]]);
    if (!force && key === pendingKey) return;
    pendingKey = key;
    const cards = perms.map(permCard);
    if (ask && (answerable(ask) || answered.has(ask.id)) && send) cards.push(askCard(ask));
    else if (ask) cards.push(screenCard(stuck, answerable(ask) ? "" : t("Esta pregunta no se puede contestar desde aquí (varias opciones a la vez o demasiadas): contéstala en el terminal.")));
    else if (stuck && !perms.length) cards.push(screenCard(stuck, ""));
    pending.replaceChildren(...cards);
  };

  const poll = () => {
    if (!active || busy || document.hidden || !root.isConnected) return;
    busy = true;
    const pinned = atBottom();
    fetch(`/api/conversation?conversation=${encodeURIComponent(conversation)}&limit=${LIMIT}`, { cache: "no-store" })
      .then((r) => (r.ok ? r.text() : Promise.reject(new Error(`error ${r.status}`))))
      .then((body) => {
        if (body !== lastBody) {
          lastBody = body;
          const data = JSON.parse(body);
          if (data.unsupported) {
            if (onUnsupported) onUnsupported();
            return;
          }
          note.hidden = !data.cut;
          note.textContent = data.cut ? t("Solo se muestra lo más reciente; lo anterior está en la terminal.") : "";
          items = Array.isArray(data.items) ? data.items : [];
          main.update(items);
          empty.hidden = items.length > 0;
        }
        main.refresh();
        paintPending(false);
        if (pinned) root.scrollTop = root.scrollHeight;
      })
      .catch(() => {
        note.hidden = false;
        note.textContent = t("No se pudo leer la conversación; se reintenta sola.");
        lastBody = "";
      })
      .finally(() => (busy = false));
  };

  const onVisible = () => {
    if (!document.hidden) poll();
  };

  return {
    root,
    show() {
      if (active) return;
      active = true;
      root.hidden = false;
      lastBody = "";
      poll();
      timer = setInterval(poll, POLL_MS);
      document.addEventListener("visibilitychange", onVisible);
      requestAnimationFrame(() => (root.scrollTop = root.scrollHeight));
    },
    hide() {
      active = false;
      root.hidden = true;
      clearInterval(timer);
      timer = null;
      document.removeEventListener("visibilitychange", onVisible);
    },
    pinBottom() {
      if (active) root.scrollTop = root.scrollHeight;
    },
    poll,
  };
}
