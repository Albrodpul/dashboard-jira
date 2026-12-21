const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("path");
const { pathToFileURL } = require("url");

const lib = (name) => import(pathToFileURL(path.join(__dirname, "..", "src", "page", "lib", name)).href);

test("an option is answered with its number, another answer through the option after the last one, several questions with Enter on submit", async () => {
  const { answerKeys } = await lib("answers.js");
  assert.deepEqual(answerKeys([1]), ["2"]);
  assert.deepEqual(answerKeys([0], { index: 3, text: "Purple" }), ["4", "Purple", "\r"]);
  assert.deepEqual(answerKeys([0, 1]), ["1", "2", "\r"]);
});

test("only single-choice questions with up to eight options can be answered from the view", async () => {
  const { answerable } = await lib("answers.js");
  const q = (n, multiSelect = false) => ({ question: "Q", multiSelect, options: Array.from({ length: n }, (_, i) => ({ label: `o${i}` })) });
  assert.equal(answerable({ questions: [q(3)] }), true);
  assert.equal(answerable({ questions: [q(2), q(2)] }), true);
  assert.equal(answerable({ questions: [q(3, true)] }), false);
  assert.equal(answerable({ questions: [q(9)] }), false);
  assert.equal(answerable({ questions: [] }), false);
  assert.equal(answerable(null), false);
});

test("a question is pending only while the board sees it on screen and its tool has no answer yet", async () => {
  const { pendingFor } = await lib("answers.js");
  const c = "11111111-2222-4333-8444-000000000001";
  const ask = { kind: "tool", name: "AskUserQuestion", id: "q1", status: "running", questions: [] };
  const board = { permissions: { pending: [{ id: "p1", conversation: c }, { id: "p2", conversation: "other" }] }, stuckDialogs: [{ conversation: c, kind: "question", text: "Ask" }] };
  const r = pendingFor(board, c, [ask]);
  assert.deepEqual(r.perms.map((p) => p.id), ["p1"]);
  assert.equal(r.ask.id, "q1");
  assert.equal(pendingFor({ ...board, stuckDialogs: [] }, c, [ask]).ask, null);
  assert.equal(pendingFor(board, c, [{ ...ask, status: "ok" }]).ask, null);
  assert.equal(pendingFor({}, c, []).stuck, null);
});

test("markdown escapes HTML and only links http(s)", async () => {
  const { markdown } = await lib("markdown.js");
  const out = markdown("**hi** <script>x</script> [a](javascript:alert(1)) [b](https://e.com) `<i>`");
  assert.ok(out.includes("<strong>hi</strong>"));
  assert.ok(out.includes("&lt;script&gt;"));
  assert.ok(!out.includes('href="javascript'));
  assert.ok(out.includes('<a href="https://e.com"'));
  assert.ok(out.includes("<code>&lt;i&gt;</code>"));
});
