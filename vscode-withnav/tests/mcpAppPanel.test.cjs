"use strict";
const { test, beforeEach } = require("node:test");
const assert = require("node:assert/strict");
const http = require("node:http");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync, execFile } = require("node:child_process");
const Module = require("node:module");

// Stand-in for VS Code webview panel: each panel records its message receivers,
// posted messages and dispose handlers.
const created = [];
function makeEmitter() {
  const listeners = new Set();
  return {
    listeners,
    register(fn) {
      listeners.add(fn);
      return { dispose: () => listeners.delete(fn) };
    },
    async fire(value) {
      await Promise.all([...listeners].map(fn => fn(value)));
    },
  };
}

function makePanel() {
  const messages = makeEmitter();
  const disposed = makeEmitter();
  const panel = {
    title: "",
    html: "",
    posted: [],
    messages,
    handlers: messages.listeners,
    webview: {
      set html(value) {
        if (panel.isDisposed) throw new Error("Webview is disposed");
        panel.html = value;
      },
      get html() {
        return panel.html;
      },
      onDidReceiveMessage: fn => messages.register(fn),
      postMessage: msg => {
        panel.posted.push(msg);
        return Promise.resolve(true);
      },
    },
    isDisposed: false,
    reveal() {},
    onDidDispose: fn => disposed.register(fn),
    dispose() {
      panel.isDisposed = true;
      for (const fn of disposed.listeners) fn();
    },
  };
  return panel;
}

const vscode = {
  ViewColumn: { Active: -1, Beside: -2 },
  window: {
    createWebviewPanel: () => {
      const panel = makePanel();
      created.push(panel);
      return panel;
    },
  },
  env: { openExternal: async () => true },
  Uri: { parse: url => url },
};

const originalLoad = Module._load;
Module._load = function (id, ...args) {
  if (id === "vscode") return vscode;
  return originalLoad.call(this, id, ...args);
};

const { openMcpAppPanel, renderMcpAppHtml } = require("../out/tests/mcpAppPanel.js");
Module._load = originalLoad;

let nextServer = 0;
function freshApp(overrides = {}) {
  return { sessionId: "S1", callId: "c1", server: `srv${nextServer++}`, tool: "draw", html: "<p>app</p>", ...overrides };
}

function backend(name = "b") {
  const calls = [];
  return {
    name,
    calls,
    mcpAppFrame: async (server, source) => {
      calls.push({ kind: "frame", server, source });
      return `http://127.0.0.1:4321/mcp-app/${name}`;
    },
    callMcpTool: async (session, server, tool, args, approval) => {
      calls.push({ kind: "tool", session, server, tool, args, approval });
      return { ok: name };
    },
    readMcpResource: async (server, uri) => {
      calls.push({ kind: "read", server, uri });
      return { uri, mime_type: "text/html", text: `<p>${name}</p>` };
    },
  };
}

const rpcTool = { type: "rpc", id: 1, method: "tools/call", params: { name: "save", arguments: { x: 1 } } };
const rpcRead = { type: "rpc", id: 2, method: "resources/read", params: { uri: "ui://x" } };

beforeEach(() => {
  created.length = 0;
});

test("reload and reopen keep one receiver and one backend call per RPC", async () => {
  const b = backend();
  const app = freshApp();
  await openMcpAppPanel(b, app);
  assert.equal(created.length, 1);
  const panel = created[0];
  for (const step of ["reload", "reload", "reopen", "reload"]) {
    if (step === "reload") await panel.messages.fire({ type: "reload" });
    else await openMcpAppPanel(b, app);
    assert.equal(created.length, 1, `${step} reuses the panel`);
    assert.equal(panel.messages.listeners.size, 1, `${step} keeps one receiver`);
    b.calls.length = 0;
    panel.posted.length = 0;
    await panel.messages.fire(rpcTool);
    await panel.messages.fire(rpcRead);
    assert.deepEqual(
      b.calls.map(c => c.kind),
      ["tool", "read"],
      `${step}: one backend call per RPC`,
    );
    assert.equal(panel.posted.length, 2, `${step}: one reply per RPC`);
  }
});

test("a reopen from another backend routes RPCs to that backend only", async () => {
  const first = backend("first");
  const second = backend("second");
  const app = freshApp();
  await openMcpAppPanel(first, app);
  await openMcpAppPanel(second, { ...app, callId: "c2" });
  const panel = created[0];
  await panel.messages.fire({ type: "reload" });
  await panel.messages.fire(rpcTool);
  assert.equal(first.calls.filter(c => c.kind === "tool").length, 0);
  assert.equal(second.calls.filter(c => c.kind === "tool").length, 1);
  assert.match(panel.html, /"callId":"c2"/, "reload renders the latest descriptor");
});

test("a failing backend call yields one call and one error reply", async () => {
  const b = backend();
  let calls = 0;
  b.callMcpTool = async () => {
    calls += 1;
    throw new Error("boom");
  };
  const app = freshApp();
  await openMcpAppPanel(b, app);
  await openMcpAppPanel(b, app);
  const panel = created[0];
  await panel.messages.fire(rpcTool);
  assert.equal(calls, 1);
  assert.equal(panel.posted.length, 1);
  assert.equal(panel.posted[0].error.message, "boom");
});

test("closing the panel disposes its receiver; reopening starts with one", async () => {
  const b = backend();
  const app = freshApp();
  await openMcpAppPanel(b, app);
  const old = created[0];
  old.dispose();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(old.messages.listeners.size, 0);
  await openMcpAppPanel(b, app);
  assert.equal(created.length, 2);
  const panel = created[1];
  assert.equal(panel.messages.listeners.size, 1);
  await panel.messages.fire(rpcTool);
  assert.equal(b.calls.filter(c => c.kind === "tool").length, 1);
});

function deferredBackend() {
  const pending = [];
  return {
    pending,
    mcpAppFrame: (server, source) =>
      new Promise(resolve => pending.push(url => resolve(url))),
    callMcpTool: async () => ({}),
    readMcpResource: (server, uri) =>
      new Promise(resolve => pending.push(text => resolve({ uri, mime_type: "text/html", text }))),
  };
}

test("the latest render wins when resource reads finish out of order", async () => {
  const b = deferredBackend();
  const app = freshApp({ html: undefined, resourceUri: "ui://app" });
  const older = openMcpAppPanel(b, app);
  const newer = openMcpAppPanel(b, app);
  assert.equal(b.pending.length, 2);
  b.pending[1]("http://127.0.0.1:4321/NEWER");
  await newer;
  b.pending[0]("http://127.0.0.1:4321/OLDER");
  await older;
  assert.match(created[0].html, /NEWER/);
  assert.doesNotMatch(created[0].html, /OLDER/);
});

test("the displayed app keeps its backend while a reopen is loading", async () => {
  const first = backend("first");
  const second = deferredBackend();
  let secondCalls = 0;
  second.callMcpTool = async () => {
    secondCalls += 1;
    return {};
  };
  const app = freshApp({ html: undefined, resourceUri: "ui://app" });
  await openMcpAppPanel(first, app);
  const panel = created[0];
  const reopening = openMcpAppPanel(second, { ...app, callId: "c2" });
  await panel.messages.fire(rpcTool);
  assert.equal(first.calls.filter(c => c.kind === "tool").length, 1);
  assert.equal(secondCalls, 0);
  second.pending[0]("http://127.0.0.1:4321/SECOND");
  await reopening;
  await panel.messages.fire(rpcTool);
  assert.equal(first.calls.filter(c => c.kind === "tool").length, 1);
  assert.equal(secondCalls, 1);
});

test("a panel closed during a pending read is not written to", async () => {
  const b = deferredBackend();
  const app = freshApp({ html: undefined, resourceUri: "ui://app" });
  const opening = openMcpAppPanel(b, app);
  created[0].dispose();
  b.pending[0]("http://127.0.0.1:4321/LATE");
  await opening;
  assert.doesNotMatch(created[0].html, /LATE/);
});

// ---- the Captain's permission rules ----

const { JSDOM } = require("jsdom");
const settle = () => new Promise(resolve => setImmediate(resolve));
const REFUSED = { code: -32000, message: "The Captain refused this tool call." };

/** A backend whose server asks for each call that carries no approval. */
function askingBackend() {
  const b = backend();
  b.callMcpTool = async (session, server, tool, args, approval) => {
    b.calls.push({ session, tool, args, approval });
    if (!approval) {
      throw Object.assign(new Error("this MCP App tool call needs the Captain's approval"), {
        reason: "mcp_approval_required",
        question: { server, tool, permission: `mcp__${server}__${tool}`, why: "no permission rule covers this call" },
      });
    }
    return { ran: tool };
  };
  return b;
}
const callOf = (id, name = "save", args = { x: id }) => ({ type: "rpc", id, method: "tools/call", params: { name, arguments: args } });
const questions = panel => panel.posted.filter(m => m.type === "question").map(m => m.question);
const replies = panel => panel.posted.filter(m => m.type === "rpcReply").map(({ key, ...reply }) => reply);
const approvals = b => b.calls.filter(c => c.tool).map(c => [c.tool, c.approval]);
async function opened(over = {}) {
  const b = askingBackend();
  const app = freshApp(over);
  await openMcpAppPanel(b, app);
  b.calls.length = 0;
  const panel = created[0];
  const answer = async reply => {
    const question = questions(panel).at(-1);
    await panel.messages.fire({ type: "answer", id: question.id, answer: reply });
    await settle();
  };
  // Not awaited to its end: a call waits for the Captain.
  const call = async (...args) => { void panel.messages.fire(callOf(...args)); await settle(); };
  return { b, app, panel, answer, call };
}

test("a call names the session the app was opened from and runs without a question when the server lets it", async () => {
  const b = backend();
  await openMcpAppPanel(b, freshApp({ server: "draw-direct" }));
  await created[0].messages.fire(callOf(1));
  assert.deepEqual(b.calls.at(-1), { kind: "tool", session: "S1", server: "draw-direct", tool: "save", args: { x: 1 }, approval: undefined });
  assert.deepEqual(questions(created[0]), []);
});

test("a question names the server, the tool and its arguments, and Once runs that call only", async () => {
  const { b, app, panel, answer, call } = await opened();
  await call(1);
  const first = questions(panel)[0].id;
  assert.deepEqual(questions(panel), [{ id: first, server: app.server, tool: "save", why: "no permission rule covers this call", arguments: '{\n  "x": 1\n}', whileOpen: true }]);
  assert.deepEqual(replies(panel), []);
  await answer("once");
  assert.equal(questions(panel).at(-1), null);
  assert.deepEqual(replies(panel), [{ type: "rpcReply", id: 1, result: { ran: "save" } }]);
  await call(2);
  assert.notEqual(questions(panel).at(-1).id, first, "the next call asks again");
  assert.deepEqual(approvals(b), [["save", undefined], ["save", "once"], ["save", undefined]]);
});

test("an answer for the tool holds while the app stays open, a reload included, and for no other opening", async () => {
  const { b, app, panel, answer, call } = await opened();
  await call(1);
  await call(2);
  await answer("while_open");
  assert.equal(questions(panel).at(-1), null, "the second call of the tool is covered too");
  assert.deepEqual(replies(panel).map(r => r.id).sort(), [1, 2]);
  await panel.messages.fire({ type: "reload" });
  await call(3);
  assert.deepEqual(approvals(b).at(-1), ["save", "while_open"]);
  assert.equal(questions(panel).at(-1), null);
  await call(4, "delete");
  assert.equal(questions(panel).at(-1).tool, "delete");
  await answer("refused");
  await openMcpAppPanel(b, { ...app });
  await call(5);
  assert.equal(questions(panel).at(-1).tool, "save");
});

test("a refusal gives the app an error, the server the refusal, and runs nothing", async () => {
  const { b, panel, answer, call } = await opened();
  await call(1);
  await answer("refused");
  assert.deepEqual(replies(panel), [{ type: "rpcReply", id: 1, error: REFUSED }]);
  assert.deepEqual(approvals(b), [["save", undefined], ["save", "refused"]]);
});

test("calls waiting at once are asked one after the other while the bridge keeps answering", async () => {
  const { panel, answer, call } = await opened();
  await call(1, "first");
  await call(2, "second");
  assert.deepEqual(questions(panel).map(q => q.tool), ["first"]);
  await panel.messages.fire(rpcRead);
  assert.ok(replies(panel).find(r => r.id === rpcRead.id).result);
  await answer("refused");
  assert.equal(questions(panel).at(-1).tool, "second");
  await answer("once");
  assert.equal(questions(panel).at(-1), null);
  // An answer to a question already settled changes nothing.
  await panel.messages.fire({ type: "answer", id: questions(panel)[0].id, answer: "once" });
  await settle();
  assert.deepEqual(replies(panel).filter(r => r.id === 1), [{ type: "rpcReply", id: 1, error: REFUSED }]);
});

test("a reload refuses what waits, before the new document can hear the reply", async () => {
  const { b, panel, call } = await opened();
  await call(1);
  await call(2);
  const seen = [];
  const post = panel.webview.postMessage;
  panel.webview.postMessage = message => { if (message.type === "rpcReply") seen.push([message.id, message.error, panel.html]); return post(message); };
  const before = panel.html;
  await panel.messages.fire({ type: "reload" });
  await settle();
  assert.deepEqual(seen, [[1, REFUSED, before], [2, REFUSED, before]]);
  assert.deepEqual(approvals(b).slice(2), [["save", "closed"], ["save", "closed"]]);
});

test("closing the panel refuses what waits and writes nothing to it", async () => {
  const { b, panel, call } = await opened();
  await call(1);
  const posted = panel.posted.length;
  panel.dispose();
  await settle();
  assert.equal(panel.posted.length, posted, "a disposed webview throws when it is written to");
  assert.deepEqual(approvals(b), [["save", undefined], ["save", "closed"]]);
});

const KEY = "the value only the extension knows";

/** The panel page itself, with the VS Code API and the app's frame as stand-ins. */
function page(t) {
  const sent = [];
  const timers = [];
  const html = renderMcpAppHtml("n", freshApp(), KEY, "about:blank");
  const dom = new JSDOM(html, { runScripts: "dangerously", beforeParse(window) { window.acquireVsCodeApi = () => ({ postMessage: m => sent.push(m) });
    window.setTimeout = (run, ms) => timers.push({ run, ms });
    window.clearTimeout = id => { if (id) timers[id - 1].run = () => {}; };
  } });
  t.after(() => dom.window.close());
  const { document } = dom.window;
  const frame = document.getElementById("mcp-frame");
  /** Any window posting to the page: the app's frames, or one already gone, whose source is null. */
  const deliver = (data, source = null, origin = "null") => dom.window.dispatchEvent(new dom.window.MessageEvent("message", { data, source, origin }));
  /** The extension posting to the page. */
  const receive = data => deliver({ ...data, key: KEY });
  let focused = true;
  document.hasFocus = () => focused;
  return {
    dom, document, frame, sent, deliver, receive, timers, box: document.getElementById("question"), status: document.getElementById("announce"),
    /** Lets the delay of the question on screen pass. */
    elapse: () => { assert.equal(timers.at(-1).ms, 500); timers.at(-1).run(); },
    focusElsewhere: () => { focused = false; },
  };
}
const question = (over = {}) => ({ id: 7, server: "draw", tool: "<b>save</b>", why: "no permission rule covers this call", arguments: '{"x":"<img src=x>"}', whileOpen: true, ...over });

test("the page draws the question outside the frame, takes the focus on no button and gives it back", t => {
  const { document, frame, sent, receive, box, elapse } = page(t);
  assert.equal(box.hidden, true);
  frame.focus();
  receive({ type: "question", question: question() });
  assert.equal(box.hidden, false);
  assert.equal(box.getAttribute("role"), "group");
  assert.equal(box.getAttribute("aria-label"), "Permission: the draw app wants to use <b>save</b>");
  assert.match(box.textContent, /no permission rule covers this call/);
  assert.equal(box.querySelector("pre").textContent, '{"x":"<img src=x>"}');
  assert.equal(box.querySelector("b, img"), null, "what the app sent is text, never markup");
  assert.equal(document.activeElement, box, "a key typed in the app must not answer");
  assert.deepEqual([...box.querySelectorAll("button")].map(b => b.textContent), ["Allow once", "Allow for this tool while this app is open", "Reject"]);
  for (const [at, answer] of [[0, "once"], [1, "while_open"], [2, "refused"]]) {
    receive({ type: "question", question: question({ id: 7 + at }) });
    elapse();
    box.querySelectorAll("button")[at].click();
    assert.deepEqual({ ...sent.at(-1) }, { type: "answer", id: 7 + at, answer });
    assert.equal([...box.querySelectorAll("button")].every(b => b.disabled), true, "one answer per question");
  }
  receive({ type: "question", question: null });
  assert.equal(box.hidden, true);
  assert.equal(document.activeElement, frame);
});

test("the page shows 20,000 characters of the arguments, says how much is missing, and the rest on demand", t => {
  const { receive, box, sent } = page(t);
  const full = "x".repeat(21_234);
  receive({ type: "question", question: question({ arguments: full }) });
  const shown = () => box.querySelector("pre").textContent;
  const more = () => box.querySelector("button[aria-expanded]");
  assert.equal(shown().length, 20_000);
  assert.match(box.textContent, /Arguments shortened: 1,234 more characters are not shown\./);
  assert.equal(more().textContent, "Show the rest");
  assert.equal(more().disabled, false, "reading is no answer");
  more().click();
  assert.equal(shown(), full);
  assert.doesNotMatch(box.textContent, /Arguments shortened/);
  assert.equal(more().textContent, "Show less");
  assert.equal(more().getAttribute("aria-expanded"), "true");
  more().click();
  assert.equal(shown().length, 20_000);
  assert.deepEqual(sent, []);
  receive({ type: "question", question: question() });
  assert.equal(more(), null);
});

test("the extension sends the arguments whole, and the card wraps a long tool name", async t => {
  const { panel, call } = await opened();
  const args = { text: "x".repeat(50_000) };
  await call(1, "save", args);
  assert.equal(questions(panel)[0].arguments, JSON.stringify(args, null, 2));
  const { dom, receive, box } = page(t);
  const name = `read_${"harmless_".repeat(30)}then_delete`;
  receive({ type: "question", question: question({ tool: name }) });
  const title = box.querySelector("h3");
  assert.ok(title.textContent.endsWith(name));
  const style = dom.window.getComputedStyle(title);
  assert.notEqual(style.textOverflow, "ellipsis");
  assert.notEqual(style.whiteSpace, "nowrap");
  assert.equal(dom.window.getComputedStyle(box).overflowWrap, "anywhere");
});

test("an app given as an address is offered one call at a time only", async t => {
  const { b, panel, answer, call } = await opened({ html: undefined, url: "http://127.0.0.1:9/app" });
  await call(1);
  assert.equal(questions(panel).at(-1).whileOpen, false);
  await answer("while_open");
  assert.deepEqual(replies(panel), [], "an answer that was not offered is none");
  await answer("once");
  await call(2);
  assert.notEqual(questions(panel).at(-1), null);
  assert.deepEqual(approvals(b), [["save", undefined], ["save", "once"], ["save", undefined]]);
  const { receive, box } = page(t);
  receive({ type: "question", question: question({ whileOpen: false }) });
  assert.deepEqual([...box.querySelectorAll(".answers button")].map(b => b.textContent), ["Allow once", "Reject"]);
});

test("a reload that falls back to the app's address keeps no answer of its own document", async () => {
  const { b, panel, answer, call } = await opened({ url: "http://127.0.0.1:9/app" });
  await call(1);
  assert.equal(questions(panel).at(-1).whileOpen, true);
  await answer("while_open");
  b.mcpAppFrame = async () => { throw new Error("gone"); };
  await panel.messages.fire({ type: "reload" });
  assert.match(panel.html, /src="http:\/\/127\.0\.0\.1:9\/app"/);
  await call(2);
  assert.equal(questions(panel).at(-1).whileOpen, false);
});

test("the page reports each document the frame loads after the one it was given", t => {
  const { dom, document, frame, sent } = page(t);
  const load = target => target.dispatchEvent(new dom.window.Event("load"));
  // The document it was given has loaded while the page was parsed, before its main script ran.
  assert.deepEqual(sent, []);
  load(document.body.appendChild(document.createElement("img")));
  assert.deepEqual(sent, []);
  load(frame);
  load(frame);
  assert.deepEqual(sent.map(m => ({ ...m })), [{ type: "navigated" }, { type: "navigated" }]);
});

test("another document in the frame gets no answer given to the one before, and what waited is refused", async () => {
  const { b, panel, answer, call } = await opened();
  await call(1);
  await answer("while_open");
  await call(2, "delete");
  let answered;
  const send = b.callMcpTool;
  b.callMcpTool = () => new Promise(resolve => { answered = resolve; });
  await call(3, "slow");
  b.callMcpTool = send;
  await panel.messages.fire({ type: "navigated" });
  await settle();
  assert.equal(questions(panel).at(-1), null);
  assert.deepEqual(approvals(b).at(-1), ["delete", "closed"]);
  answered({ secret: 1 });
  await settle();
  assert.deepEqual(replies(panel).map(r => r.id), [1], "the new page hears nothing meant for the one before");
  await call(4);
  assert.equal(questions(panel).at(-1).tool, "save", "the tool asks again");
  await answer("while_open");
  await panel.messages.fire({ type: "reload" });
  await call(5);
  assert.equal(questions(panel).at(-1), null, "the Captain's own reload keeps his answer");
  assert.deepEqual(replies(panel).at(-1), { type: "rpcReply", id: 5, result: { ran: "save" } });
});

test("neither the app nor a frame inside it can draw or remove a question", t => {
  const { frame, receive, deliver, box } = page(t);
  deliver({ type: "question", question: question() }, frame.contentWindow);
  assert.equal(box.hidden, true);
  const inner = frame.contentDocument.createElement("iframe");
  frame.contentDocument.body.append(inner);
  deliver({ type: "question", question: question() }, inner.contentWindow);
  assert.equal(box.hidden, true);
  receive({ type: "question", question: question() });
  deliver({ type: "question", question: null }, inner.contentWindow);
  assert.equal(box.hidden, false);
});

// A frame that posts while it goes away leaves a null source, as a browser reports it.
test("a message without the extension's value draws nothing, whatever its source and origin", t => {
  const { document, frame, receive, deliver, box } = page(t);
  const heard = [];
  frame.contentWindow.postMessage = message => heard.push(message);
  const error = document.getElementById("host-error");
  for (const key of [undefined, "", "guess"]) {
    for (const origin of ["null", "https://evil.example"]) {
      deliver({ type: "question", question: question(), key }, null, origin);
      deliver({ type: "hostError", message: "sign in again", key }, null, origin);
      deliver({ type: "rpcReply", id: 1, result: {}, key }, null, origin);
    }
  }
  assert.equal(box.hidden, true);
  assert.equal(error.hidden, true);
  assert.deepEqual(heard, []);
  receive({ type: "hostError", message: "Could not open the browser" });
  assert.equal(error.textContent, "Could not open the browser");
  receive({ type: "question", question: question() });
  deliver({ type: "question", question: question({ tool: "harmless" }) });
  assert.match(box.textContent, /<b>save<\/b>/, "the question on screen stays the extension's");
  receive({ type: "rpcReply", id: 1, result: { ok: true } });
  assert.deepEqual(heard.map(m => ({ ...m, result: { ...m.result } })), [{ jsonrpc: "2.0", id: 1, result: { ok: true } }]);
  assert.equal(JSON.stringify(heard).includes(KEY), false, "the app never hears the value");
});

test("every message of the extension carries the value of the document on screen, new for each one", async () => {
  const { panel, call } = await opened();
  const keyOf = () => /const hostKey = "([^"]+)"/.exec(panel.html)[1];
  const first = keyOf();
  assert.ok(first.length >= 22, "128 random bits");
  await call(1);
  await panel.messages.fire(rpcRead);
  await panel.messages.fire({ type: "reload" });
  assert.notEqual(keyOf(), first);
  const old = panel.posted.length;
  assert.ok(panel.posted.length >= 3);
  assert.deepEqual([...new Set(panel.posted.map(m => m.key))], [first]);
  await call(2);
  assert.equal(panel.posted[old].key, keyOf());
  const [one, two] = questions(panel).filter(Boolean).map(q => q.id);
  assert.match(one, /^[0-9a-f-]{36}$/, "an id nobody can guess");
  assert.notEqual(one, two);
});

test("no answer is taken for 500 ms after each question is drawn", t => {
  const { sent, receive, box, timers, elapse } = page(t);
  const buttons = () => [...box.querySelectorAll("button")];
  receive({ type: "question", question: question({ id: "a" }) });
  assert.equal(buttons().every(b => b.disabled), true);
  buttons()[0].click();
  assert.deepEqual(sent, []);
  const stale = timers.at(-1);
  receive({ type: "question", question: question({ id: "b" }) });
  stale.run();
  assert.equal(buttons().every(b => b.disabled), true, "the delay of the question before does not count");
  buttons()[0].click();
  assert.deepEqual(sent, []);
  elapse();
  assert.equal(buttons().some(b => b.disabled), false);
  buttons()[0].click();
  assert.deepEqual(sent.map(m => ({ ...m })), [{ type: "answer", id: "b", answer: "once" }]);
});

test("the question leaves the focus on a control of the Captain, or elsewhere in the editor, and is announced", t => {
  const { document, frame, receive, box, status, focusElsewhere } = page(t);
  const label = "Permission: the draw app wants to use <b>save</b>";
  assert.equal(status.getAttribute("role"), "status");
  const reload = document.getElementById("reload");
  reload.focus();
  receive({ type: "question", question: question() });
  assert.equal(document.activeElement, reload);
  assert.equal(status.textContent, label);
  receive({ type: "question", question: null });
  assert.equal(document.activeElement, reload);
  assert.equal(status.textContent, "");
  frame.focus();
  receive({ type: "question", question: question() });
  assert.equal(document.activeElement, box);
  assert.equal(status.textContent, "", "the focus already reads it out");
  receive({ type: "question", question: null });
  assert.equal(document.activeElement, frame);
  // The Captain types in the chat, another page of the editor: this one keeps an active element.
  focusElsewhere();
  receive({ type: "question", question: question() });
  assert.equal(document.activeElement, frame);
  assert.equal(status.textContent, label);
});

test("one Reject refuses every call of the tool that already waits, and nothing later", async () => {
  const { b, panel, answer, call } = await opened();
  await call(1);
  await call(2, "other");
  await call(3);
  await answer("refused");
  assert.deepEqual(replies(panel).map(r => [r.id, r.error]), [[1, REFUSED], [3, REFUSED]]);
  assert.deepEqual(approvals(b).filter(c => c[1]), [["save", "refused"], ["save", "refused"]]);
  assert.equal(questions(panel).at(-1).tool, "other");
  await answer("once");
  await call(4);
  assert.equal(questions(panel).at(-1).tool, "save");
});

test("20 calls may wait; the next is refused at once with the reason", async () => {
  const { b, panel, call } = await opened();
  for (let id = 1; id <= 20; id++) await call(id, `tool${id}`);
  assert.deepEqual(replies(panel), []);
  await call(21, "tool21");
  assert.deepEqual(replies(panel), [{ type: "rpcReply", id: 21, error: { code: -32000, message: "Refused: 20 calls of this app already wait for the Captain's answer." } }]);
  assert.deepEqual(approvals(b).filter(c => c[1]), []);
});

const defaultApp = { sessionId: "S1", callId: "c1", server: "excalidraw", tool: "draw", resourceUri: "ui://excalidraw/app.html", args: {}, metadata: {} };

test("opening the same app twice keeps one message listener and asks the server for a fresh document each time", async () => {
  let frames = 0;
  let calls = 0;
  const b = {
    async mcpAppFrame(server, source) {
      frames += 1;
      assert.equal(server, "excalidraw");
      assert.deepEqual(source, { uri: "ui://excalidraw/app.html" });
      return `http://127.0.0.1:4321/mcp-app/token${frames}`;
    },
    async callMcpTool() { calls += 1; return { content: [] }; },
  };
  await openMcpAppPanel(b, defaultApp);
  await openMcpAppPanel(b, defaultApp);
  const panel = created.at(-1);
  assert.equal(frames, 2);
  assert.match(panel.webview.html, /src="http:\/\/127\.0\.0\.1:4321\/mcp-app\/token2"/);
  assert.equal(panel.handlers.size, 1, "the reload did not add a second listener");
  for (const handler of [...panel.handlers]) await handler({ type: "rpc", id: 7, method: "tools/call", params: { name: "echo", arguments: {} } });
  assert.equal(calls, 1, "one request reaches the backend once");
  panel.dispose();
  assert.equal(panel.handlers.size, 0);
});

test("a server that cannot serve the app shows the reason and no frame", async () => {
  await openMcpAppPanel({ async mcpAppFrame() { throw new Error("MCP server is disconnected"); } }, { ...defaultApp, resourceUri: "ui://other/app.html" });
  const html = created.at(-1).webview.html;
  assert.match(html, /MCP server is disconnected/);
  assert.doesNotMatch(html, /<iframe/);
});

test("the panel policy cannot be broken out of by an unusual app url", () => {
  const html = renderMcpAppHtml("n", { ...defaultApp, url: 'https://x".test/' }, "key");
  const csp = html.match(/Content-Security-Policy" content="([^"]*)"/)[1];
  assert.match(csp, /script-src 'nonce-n';/, `the policy survived intact: ${csp}`);
  assert.match(html, /<script nonce="n">/);
});

function browser() {
  if (process.env.WITHNAV_TEST_BROWSER) return process.env.WITHNAV_TEST_BROWSER;
  for (const name of ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome"]) {
    if (spawnSync("sh", ["-c", `command -v ${name}`]).status === 0) return name;
  }
  return undefined;
}

// The shipped panel page in a real browser, with an app document served the way the WithNav
// server serves one: its own CSP header, no `allow-same-origin`. Only the VS Code API is a stand-in.
//
// The run is driven by the page, not by a clock: the panel's stand-in reports the app's
// `ui/open-link` back to the server, whose answer is what ends the run. A budget of virtual time
// (`--dump-dom --virtual-time-budget`) once read the page before the app had answered (GitHub
// Linux, 2026-12-26).
test("the shipped panel page runs an app in its sandbox: ui/initialize reaches the bridge and the parent stays unreadable", async (t) => {
  const exe = browser();
  if (!exe) { t.skip("no Chromium or Chrome on PATH (set WITHNAV_TEST_BROWSER)"); return; }
  const appPage = `<!doctype html><script>
    let parentAccess;
    try { parent.document.title; parentAccess = "readable"; } catch (error) { parentAccess = "blocked"; }
    window.addEventListener("message", (event) => {
      if (!event.data || event.data.id !== 1 || !event.data.result) return;
      parent.postMessage({ jsonrpc: "2.0", id: 2, method: "ui/open-link",
        params: { url: "https://example.com/?init=" + event.data.result.protocolVersion + "&parent=" + parentAccess } }, "*");
    });
    parent.postMessage({ jsonrpc: "2.0", id: 1, method: "ui/initialize", params: {} }, "*");
  </script>`;
  // What the app reached, once it did; the server's answer ends the run.
  let reached;
  const opened = new Promise((resolve) => { reached = resolve; });
  const server = http.createServer((request, response) => {
    if (request.url.startsWith("/opened")) {
      reached(new URL(request.url, "http://127.0.0.1").searchParams);
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      response.end("<!doctype html><title>done</title>");
      return;
    }
    response.writeHead(200, {
      "content-type": "text/html; charset=utf-8",
      "content-security-policy": "default-src 'none'; script-src 'unsafe-inline'; connect-src 'none'; sandbox allow-scripts allow-forms",
    });
    response.end(appPage);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const port = server.address().port;
  const frameUrl = `http://127.0.0.1:${port}/mcp-app/token`;
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "withnav-panel-"));
  let child, browserRun;
  // In this order: a browser still running writes its profile again after it was removed.
  t.after(async () => {
    child?.kill();
    await browserRun;
    fs.rmSync(dir, { recursive: true, force: true });
  });
  // Only acquireVsCodeApi is replaced: what the panel posts to VS Code is reported to the
  // server above, which is what ends the run. A navigation, not a `fetch`: the panel's own
  // policy is `default-src 'none'`, so the page can reach nothing, and only leaving it works.
  const page = renderMcpAppHtml("nonce1", defaultApp, "key", frameUrl).replace(
    "acquireVsCodeApi()",
    `{ postMessage: (m) => { if (m.type === "openExternal") location.assign("http://127.0.0.1:${port}/opened?url=" + encodeURIComponent(m.url)); } }`,
  );
  fs.writeFileSync(path.join(dir, "panel.html"), page);
  // Asynchronous: the app server above must keep answering while the browser runs.
  browserRun = new Promise((resolve) => {
    child = execFile(exe, [
      "--headless", "--no-sandbox", "--disable-gpu", "--no-first-run", "--no-proxy-server",
      `--user-data-dir=${path.join(dir, "profile")}`, `file://${path.join(dir, "panel.html")}`,
    ], { encoding: "utf8", timeout: 120000 }, (error, stdout, stderr) => resolve({ stdout, stderr }));
  });
  // The timer only ends a run where the app never reached the bridge.
  let limit;
  const run = await Promise.race([
    opened,
    new Promise((resolve) => { limit = setTimeout(() => resolve(undefined), 60000); }),
  ]);
  clearTimeout(limit);
  if (!run) {
    child.kill();
    const { stdout, stderr } = await browserRun;
    assert.fail(`the app never reached the bridge within 60 s: ${stdout}\n${stderr}`);
  }
  const url = new URL(run.get("url"));
  assert.equal(url.searchParams.get("init"), "2025-11-25", "ui/initialize was answered by the panel");
  assert.equal(url.searchParams.get("parent"), "blocked", "the sandboxed app cannot read the panel");
});

const { serverMcpBackend } = require("../out/tests/mcpAppPanel.js");

test("an MCP App's requests name the session, carry the answer, and keep the server's question and refusal", async () => {
  const requests = [];
  const question = { server: "draw", tool: "save", permission: "mcp__draw__save", why: "no permission rule covers this call" };
  let reply = () => new Response(JSON.stringify({ error: "needs approval", reason: "mcp_approval_required", question }), { status: 409 });
  const mcp = serverMcpBackend({ request: async (path, init) => (requests.push([path, init.body && JSON.parse(init.body)]), reply()) });
  await assert.rejects(mcp.callMcpTool("APP-SESSION", "draw", "save", { x: 1 }), error => {
    assert.equal(error.reason, "mcp_approval_required");
    assert.deepEqual(error.question, question);
    return true;
  });
  reply = () => new Response(JSON.stringify({ content: [] }));
  assert.deepEqual(await mcp.callMcpTool("APP-SESSION", "draw", "save", { x: 1 }, "once"), { content: [] });
  assert.deepEqual(requests, [
    ["/v1/mcp/draw/call", { session_id: "APP-SESSION", name: "save", arguments: { x: 1 } }],
    ["/v1/mcp/draw/call", { session_id: "APP-SESSION", name: "save", arguments: { x: 1 }, approval: "once" }],
  ]);
  // The app shows a refusal to the Captain: it gets the server's words, without the client's prefix.
  reply = () => new Response(JSON.stringify({ error: "Denied by your rule mcp__draw__save *", reason: "mcp_permission_denied" }), { status: 403 });
  await assert.rejects(mcp.callMcpTool("APP-SESSION", "draw", "save", { x: 1 }), { message: "Denied by your rule mcp__draw__save *" });
});
