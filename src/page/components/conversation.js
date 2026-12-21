import { h, when } from "../lib/base.js";
import { t } from "../lib/i18n.js";
import { markdown } from "../lib/markdown.js";

const POLL_MS = 3000;
const LIMIT = 150;
const VIEW_KEY = "chat-view";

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

function renderItem(item, open) {
  if (item.kind === "user") {
    return h("div", { class: "conv-msg conv-user" }, [
      h("div", { class: "conv-bubble" }, [item.from ? h("span", { class: "conv-from", text: item.from }) : null, h("span", { class: "conv-text", text: item.text })]),
      item.at ? h("span", { class: "conv-at", text: when(item.at) }) : null,
    ]);
  }
  if (item.kind === "assistant") {
    const body = h("div", { class: "conv-md" });
    body.innerHTML = markdown(item.text);
    return h("div", { class: "conv-msg conv-assistant" }, [body]);
  }
  if (item.kind === "subagent") {
    const card = h("div", { class: "conv-agent" }, [
      h("div", { class: "conv-agent-head" }, [stateDot(item.status), h("strong", { text: item.description || t("Subagente") }), h("span", { class: "conv-agent-type", text: item.agentType || "" })]),
    ]);
    if (item.result) {
      const d = h("details", { class: "conv-agent-result", "data-id": item.id || "" }, [h("summary", { text: t("Resultado") }), h("div", { class: "conv-md" })]);
      d.lastChild.innerHTML = markdown(item.result);
      if (open.has(item.id)) d.open = true;
      card.appendChild(d);
    }
    return card;
  }
  const d = h("details", { class: `conv-tool${item.status === "error" ? " err" : ""}`, "data-id": item.id || "" }, [
    h("summary", {}, [stateDot(item.status), h("span", { class: "conv-tool-name", text: toolName(item.name) }), h("span", { class: "conv-tool-sum", text: item.summary || "" })]),
    h("pre", { class: "conv-tool-out", text: item.result || item.summary || "" }),
  ]);
  if (open.has(item.id)) d.open = true;
  return d;
}

export function conversationView(conversation, onUnsupported) {
  const note = h("p", { class: "conv-note", hidden: true });
  const list = h("div", { class: "conv-list" });
  const empty = h("p", { class: "conv-empty", hidden: true, text: t("Aún no hay mensajes que mostrar.") });
  const root = h("div", { class: "conv-view", hidden: true, role: "log", "aria-label": t("Conversación") }, [note, list, empty]);
  const open = new Set();
  let nodes = [];
  let ids = [];
  let keys = [];
  let lastBody = "";
  let timer = null;
  let busy = false;
  let active = false;

  root.addEventListener(
    "toggle",
    (e) => {
      const id = e.target.getAttribute && e.target.getAttribute("data-id");
      if (!id) return;
      if (e.target.open) open.add(id);
      else open.delete(id);
    },
    true
  );

  const atBottom = () => root.scrollHeight - root.scrollTop - root.clientHeight < 48;
  const rebuild = (items) => {
    nodes = items.map((x) => renderItem(x, open));
    list.replaceChildren(...nodes);
  };
  const update = (items) => {
    const nextIds = items.map(identity);
    const nextKeys = items.map((x) => JSON.stringify(x));
    const shift = nextIds.length ? ids.indexOf(nextIds[0]) : -1;
    const aligned = shift >= 0 && ids.slice(shift).every((id, i) => i >= nextIds.length || id === nextIds[i]) && ids.length - shift <= nextIds.length;
    if (!aligned) rebuild(items);
    else {
      for (const n of nodes.slice(0, shift)) n.remove();
      nodes = nodes.slice(shift);
      const oldKeys = keys.slice(shift);
      items.forEach((item, i) => {
        if (i < nodes.length) {
          if (oldKeys[i] === nextKeys[i]) return;
          const n = renderItem(item, open);
          nodes[i].replaceWith(n);
          nodes[i] = n;
          return;
        }
        const n = renderItem(item, open);
        list.appendChild(n);
        nodes.push(n);
      });
    }
    ids = nextIds;
    keys = nextKeys;
    empty.hidden = items.length > 0;
  };

  const poll = () => {
    if (!active || busy || document.hidden || !root.isConnected) return;
    busy = true;
    fetch(`/api/conversation?conversation=${encodeURIComponent(conversation)}&limit=${LIMIT}`, { cache: "no-store" })
      .then((r) => (r.ok ? r.text() : Promise.reject(new Error(`error ${r.status}`))))
      .then((body) => {
        if (body === lastBody) return;
        lastBody = body;
        const data = JSON.parse(body);
        if (data.unsupported) {
          if (onUnsupported) onUnsupported();
          return;
        }
        const pinned = atBottom() || !nodes.length;
        note.hidden = !data.cut;
        note.textContent = data.cut ? t("Solo se muestra lo más reciente; lo anterior está en la terminal.") : "";
        update(Array.isArray(data.items) ? data.items : []);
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
