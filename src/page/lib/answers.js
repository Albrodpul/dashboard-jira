export function pendingFor(board, conversation, items) {
  const perms = ((board.permissions && board.permissions.pending) || []).filter((p) => p.conversation === conversation);
  const stuck = (board.stuckDialogs || []).find((x) => x.conversation === conversation) || null;
  const last = [...items].reverse().find((i) => i.kind === "tool" && i.name === "AskUserQuestion");
  const ask = stuck && stuck.kind === "question" && last && last.status === "running" ? last : null;
  return { perms, stuck, ask };
}

export function answerable(ask) {
  const qs = (ask && ask.questions) || [];
  return qs.length > 0 && qs.every((q) => !q.multiSelect && (q.options || []).length > 0 && q.options.length < 9);
}

export function answerKeys(choices, other) {
  if (choices.length === 1 && other != null) return [String(other.index + 1), other.text, "\r"];
  const keys = choices.map((n) => String(n + 1));
  return choices.length > 1 ? [...keys, "\r"] : keys;
}
