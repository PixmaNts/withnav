"use strict";
// The side panel's host side: what the page asks of it, against a fake `vscode` and real HTTP servers.
const { test } = require("node:test");
const assert = require("node:assert/strict");
const http = require("node:http");
const Module = require("node:module");

const noop = () => ({ dispose() {} });
let provider;
const commands = new Map();
const panels = [];
const said = [];
const ran = [];
let fontSize;
const listeners = {};
const on = (name) => (fn) => ((listeners[name] = fn), noop());
const vscode = {
  Uri: { joinPath: (base, ...parts) => [base, ...parts].join("/") },
  ViewColumn: { Active: -1, Beside: -2 },
  workspace: { workspaceFolders: [{ uri: { fsPath: "/work" } }], asRelativePath: (uri) => uri.path.replace("/work/", ""), getWorkspaceFolder: () => undefined,
    onDidChangeConfiguration: on("config"),
    getConfiguration: (section) => {
      const value = section === "withnav" ? fontSize : undefined;
      return { inspect: () => ({ globalValue: value }), get: (_key, fallback) => value ?? fallback };
    } },
  commands: { registerCommand: (name, run) => (commands.set(name, run), noop()), executeCommand: async (name) => void ran.push(name) },
  window: {
    visibleTextEditors: [],
    showInformationMessage: async (text) => void said.push(text),
    tabGroups: { all: [], onDidChangeTabs: on("tabs") },
    onDidChangeActiveTextEditor: on("editor"),
    onDidChangeTextEditorSelection: on("selection"),
    onDidChangeVisibleTextEditors: on("visible"),
    registerWebviewViewProvider: (_id, value) => ((provider = value), noop()),
    createWebviewPanel: () => {
      const panel = { webview: { postMessage: async () => true, onDidReceiveMessage: (fn) => ((panel.receive = fn), noop()) }, reveal() {}, onDidDispose: noop };
      panels.push(panel);
      return panel;
    },
  },
};
const load = Module._load;
Module._load = function (id, ...args) { return id === "vscode" ? vscode : load.call(this, id, ...args); };
const { registerChatPanel } = require("../out/tests/chatPanel.js");
const { Server } = require("../out/tests/server.js");
Module._load = load;

/** A nav server: records what reaches it and lets `handle` answer. */
async function nav(t, handle = (_request, response) => response.end("{}")) {
  const seen = [];
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      seen.push({ method: request.method, url: request.url, headers: request.headers, body: Buffer.concat(chunks) });
      handle(request, response, Buffer.concat(chunks));
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  return { port: server.address().port, token: `token-${server.address().port}`, seen };
}

/** The panel as VS Code opens it: `page.send` is a message of the page, `page.got` what the host posted back. */
function open(server, { tabs, asked = [], global = new Map() } = {}) {
  const state = new Map(tabs ? [["withnav.openTabs", tabs]] : []);
  const bindings = [];
  const chat = registerChatPanel(
    { extensionUri: "/ext", subscriptions: [], workspaceState: { get: (key) => state.get(key), update: async (key, value) => void state.set(key, value) },
      globalState: { get: (key, fallback) => global.get(key) ?? fallback, update: async (key, value) => void global.set(key, value) } },
    server,
    (params) => bindings.push(params),
  );
  const got = [];
  const waiting = [];
  let receive;
  const webview = {
    cspSource: "csp:",
    asWebviewUri: (value) => value,
    onDidReceiveMessage: (fn) => ((receive = fn), noop()),
    postMessage: async (message) => {
      got.push(message);
      for (const check of [...waiting]) check();
      return true;
    },
  };
  // Asked from the palette before the view exists.
  const early = asked.map((name) => commands.get(`withnav.${name}`)());
  provider.resolveWebviewView({ webview, onDidDispose: noop, visible: true });
  const until = (find) => new Promise((resolve) => {
    const check = () => {
      const found = find(got);
      if (!found) return;
      waiting.splice(waiting.indexOf(check), 1);
      resolve(found);
    };
    waiting.push(check);
    check();
  });
  const call = (id, url, init = {}) => {
    receive({ type: "fetch", id, url, method: "GET", headers: [], ...init });
    return until((all) => all.find((m) => m.id === id && (m.type === "end" || m.type === "fail")));
  };
  const body = (id) => Buffer.concat(got.filter((m) => m.id === id && m.type === "chunk").map((m) => Buffer.from(m.data)));
  return { early, chat, webview, state, bindings, got, send: (m) => receive(m), until, call, body };
}

const served = async (t, handle) => {
  const info = await nav(t, handle);
  const server = new Server();
  server.setServerInfo(info);
  return { info, server };
};

test("a ready page is given the workspace and the saved tabs, and what it sends back is saved as it is", async (t) => {
  const { server } = await served(t);
  const page = open(server, { tabs: { sessions: ["A", null, "B"], active: 2 } });
  page.send({ type: "ready" });
  assert.deepEqual(page.got.find((m) => m.type === "init"), { type: "init", workspace: "/work", tabs: { sessions: ["A", null, "B"], active: 2 } });
  page.send({ type: "tabs", tabs: { sessions: ["A", null, "C"], active: 2 } });
  assert.deepEqual(page.state.get("withnav.openTabs"), { sessions: ["A", null, "C"], active: 2 });
});

test("the host adds the token, and no message or markup given to the page holds it", async (t) => {
  const { info, server } = await served(t, (_request, response) => response.writeHead(200, { "content-type": "application/json" }).end('{"sessions":[]}'));
  const page = open(server);
  page.send({ type: "ready" });
  const end = await page.call(1, "/v1/sessions?workspace=%2Fwork", { headers: [["authorization", "Bearer from-the-page"]] });
  assert.equal(end.type, "end");
  assert.equal(info.seen[0].headers.authorization, `Bearer ${info.token}`);
  assert.equal(info.seen[0].url, "/v1/sessions?workspace=%2Fwork");
  assert.equal(page.body(1).toString(), '{"sessions":[]}');
  assert.doesNotMatch(JSON.stringify(page.got) + page.webview.html, new RegExp(info.token));
  assert.match(page.webview.html, /default-src 'none';/);
});

test("the list's read of what waits for the Captain is carried", async (t) => {
  const { info, server } = await served(t);
  const page = open(server);
  assert.equal((await page.call(1, "/v1/waiting")).type, "end");
  assert.equal(info.seen.at(-1).url, "/v1/waiting");
});

test("an address outside nav or a route off the list is refused without a request", async (t) => {
  const { info, server } = await served(t);
  const page = open(server);
  const refused = [
    "http://example.org/v1/sessions", "//example.org/v1/sessions", "/v1/settings", "/v1/sessionsx",
    "/v1/sessions/../settings", "/v1/sessions/%2e%2e/settings", "/mcp-app/x", "//v1/sessions",
  ];
  for (const [index, url] of refused.entries()) assert.equal((await page.call(index, url)).type, "fail", url);
  assert.deepEqual(info.seen, []);
});

test("a stream, an image upload and its reading back pass byte for byte", async (t) => {
  const image = Buffer.from(Array.from({ length: 70_000 }, (_, i) => i % 256));
  const { info, server } = await served(t, (request, response, body) => {
    if (request.method === "POST") return response.end(String(body.length));
    if (request.url.endsWith("/events")) {
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.write("id: 1\ndata: é");
      setTimeout(() => response.end("tat\n\n"), 20);
      return;
    }
    response.writeHead(200, { "content-type": "image/png" }).end(image);
  });
  const page = open(server);
  await page.call(1, "/v1/sessions/A/events", { headers: [["last-event-id", "0"]] });
  assert.equal(page.body(1).toString(), "id: 1\ndata: état\n\n");
  assert.equal(info.seen[0].headers["last-event-id"], "0");
  await page.call(2, "/v1/sessions/A/attachments?name=a.png", { method: "POST", headers: [["content-type", "image/png"]], body: new Uint8Array(image) });
  assert.ok(info.seen[1].body.equals(image), "the upload reaches the server unchanged");
  await page.call(3, "/v1/sessions/A/attachments/x");
  assert.ok(page.body(3).equals(image), "the reading comes back unchanged");
  assert.ok(page.got.find((m) => m.id === 3 && m.type === "head").headers.some(([name, value]) => name === "content-type" && value === "image/png"));
});

test("a stream the page abandons closes its connection to the server", async (t) => {
  let closed;
  const gone = new Promise((resolve) => (closed = resolve));
  const { server } = await served(t, (_request, response) => {
    response.on("close", closed);
    response.writeHead(200, { "content-type": "text/event-stream" });
    response.write(": open\n\n");
  });
  const page = open(server);
  page.send({ type: "fetch", id: 1, url: "/v1/sessions/A/events", method: "GET", headers: [] });
  await page.until((all) => all.find((m) => m.type === "chunk"));
  page.send({ type: "abort", id: 1 });
  await gone;
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(page.got.filter((m) => m.type === "end" || m.type === "fail"), []);
});

test("a request made before nav announced its server waits for it, and says so after 30 s", async (t) => {
  const info = await nav(t);
  const server = new Server();
  const page = open(server);
  const answered = page.call(1, "/v1/models");
  server.setServerInfo(info);
  assert.equal((await answered).type, "end");

  t.mock.timers.enable({ apis: ["setTimeout"] });
  const never = open(new Server()).call(2, "/v1/models");
  t.mock.timers.tick(30_000);
  assert.match((await never).message, /language server is not running/);
});

test("after a restart the page is told, and its next request goes to the new server with the new token", async (t) => {
  const first = await nav(t);
  const second = await nav(t);
  const server = new Server();
  assert.equal(server.setServerInfo(first), false);
  const page = open(server);
  assert.equal(server.setServerInfo({ port: first.port, token: first.token }), false, "the same server announced again");
  assert.equal(server.setServerInfo(second), true);
  page.chat.restarted();
  assert.deepEqual(page.got.at(-1), { type: "restarted" });
  await page.call(1, "/v1/models");
  assert.equal(first.seen.length, 0);
  assert.equal(second.seen[0].headers.authorization, `Bearer ${second.token}`);
});

test("an answer from a server nav has since replaced is an error that says so", async (t) => {
  let answer;
  let asked;
  const arrived = new Promise((resolve) => (asked = resolve));
  const { server } = await served(t, (_request, response) => ((answer = () => response.end("{}")), asked()));
  const page = open(server);
  const call = page.call(1, "/v1/models");
  await arrived;
  server.setServerInfo(await nav(t));
  answer();
  assert.match((await call).message, /WithNav restarted/);
});

test("the conversation on screen is bound, and the one it replaces or an empty one unbinds it", async (t) => {
  const { server } = await served(t);
  const page = open(server);
  page.send({ type: "session", id: "A", incarnation: "I1" });
  page.send({ type: "session", id: "A", incarnation: "I2" });
  page.send({ type: "session", id: "B" });
  page.send({ type: "session", id: null });
  assert.deepEqual(page.bindings, [
    { sessionId: "A", incarnation: "I1", focus: true },
    { sessionId: "A", incarnation: "I2", focus: true },
    { sessionId: "A", focus: false },
    { sessionId: "B", focus: true },
    { sessionId: "B", focus: false },
  ]);
});

test("an MCP App opens for the conversation on screen, whatever session the page names", async (t) => {
  const { info, server } = await served(t, (request, response) => response.end(request.url.endsWith("/app") ? '{"path":"/mcp-app/x"}' : '{"content":[]}'));
  const page = open(server);
  page.send({ type: "session", id: "SHOWN" });
  page.send({ type: "openApp", app: { sessionId: "other", callId: "c", server: "draw", tool: "show", html: "<p>" } });
  const panel = await new Promise((resolve) => {
    const poll = () => (panels[0]?.webview.html ? resolve(panels[0]) : setImmediate(poll));
    poll();
  });
  assert.match(panel.webview.html, new RegExp(`src="http://127\\.0\\.0\\.1:${info.port}/mcp-app/x"`));
  // Another tab on screen does not move the application to its conversation.
  page.send({ type: "session", id: "OTHER" });
  await panel.receive({ type: "rpc", id: 1, method: "tools/call", params: { name: "save", arguments: {} } });
  assert.equal(JSON.parse(info.seen.at(-1).body).session_id, "SHOWN");
});

test("the title bar's and the palette's commands reach the page, and package.json declares no other of the panel", async (t) => {
  const { server } = await served(t);
  const page = open(server);
  page.send({ type: "ready" });
  const sent = { newConversation: "newSession", showSessions: "showSessions", deleteConversation: "deleteConversation", toggleBypassPermissions: "toggleBypass" };
  for (const name of Object.keys(sent)) await commands.get(`withnav.${name}`)();
  assert.deepEqual(page.got.slice(-4), Object.values(sent).map((type) => ({ type })));
  // A right click deletes nothing: the list has its bin and its Delete key.
  const { contributes } = require("../package.json");
  assert.equal(JSON.stringify(contributes).includes("deleteSession"), false);
});

test("a command given while the panel is closed opens it, then reaches the page once it is there", async (t) => {
  const { server } = await served(t);
  ran.length = 0;
  const page = open(server, { asked: ["toggleBypassPermissions"] });
  await Promise.all(page.early);
  assert.deepEqual(ran, ["withnav.chat.focus"]);
  assert.deepEqual(page.got, [], "the page is not there yet");
  page.send({ type: "ready" });
  assert.equal(page.got[0].type, "init");
  assert.deepEqual(page.got.at(-1), { type: "toggleBypass", opening: true });
});

test("the text size follows withnav.chat.fontSize, within its bounds", async (t) => {
  const { server } = await served(t);
  t.after(() => (fontSize = undefined));
  const page = open(server);
  page.send({ type: "ready" });
  const sizes = () => page.got.filter((m) => m.type === "appearance").map((m) => m.fontSize);
  assert.deepEqual(sizes(), [14]);
  for (const value of [18, 40]) {
    fontSize = value;
    listeners.config({ affectsConfiguration: (section) => "withnav.chat.fontSize".startsWith(section) });
  }
  assert.deepEqual(sizes(), [14, 18, 22]);
});

test("an image of the conversation on screen opens large beside it", async (t) => {
  const { server } = await served(t, (_request, response) => response.writeHead(200, { "content-type": "image/png" }).end("png"));
  const page = open(server);
  page.send({ type: "session", id: "A" });
  panels.length = 0;
  page.send({ type: "openImage", attachmentId: "att", name: "shot.png" });
  const panel = await new Promise((resolve) => {
    const poll = () => (panels[0]?.webview.html ? resolve(panels[0]) : setImmediate(poll));
    poll();
  });
  assert.equal(panel.title, "shot.png");
  assert.match(panel.webview.html, /src="data:image\/png;base64,cG5n"/);
});

test("the page is told what the editor shows, when it is ready and when that changes", async (t) => {
  const { server } = await served(t);
  const page = open(server);
  page.send({ type: "ready" });
  assert.deepEqual(page.got.find((m) => m.type === "editor"), { type: "editor", block: undefined });
  const position = { line: 8, character: 0 };
  vscode.window.activeTextEditor = {
    document: { uri: { scheme: "file", path: "/work/src/a.py", toString: () => "a" }, languageId: "python", isDirty: false, getText: () => "x = 1\n" },
    selection: { isEmpty: false, active: position, start: position, end: { line: 14, character: 0 } },
  };
  t.after(() => (vscode.window.activeTextEditor = undefined));
  t.mock.timers.enable({ apis: ["setTimeout"] });
  listeners.selection();
  t.mock.timers.tick(200);
  assert.match(page.got.at(-1).block, /^<editor-context>\nfocused: src\/a\.py .*\nselection: lines 9-14\n/);
});

test("a path the page asks to open outside the folder is said so, and nothing opens", async (t) => {
  const { server } = await served(t);
  const page = open(server);
  page.send({ type: "openFile", path: "../secret.txt", line: 2 });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(said, ["WithNav: file missing or outside the workspace: ../secret.txt"]);
});

test("the favorites of an earlier version are given to the page, and a toggle is kept for every project", async (t) => {
  const { server } = await served(t);
  const global = new Map([["withnav.favoriteModels", ["gw/a"]]]);
  const page = open(server, { global });
  const told = () => page.got.filter((m) => m.type === "favorites").at(-1);
  page.send({ type: "ready" });
  assert.deepEqual(told(), { type: "favorites", models: ["gw/a"], agents: [] });
  page.send({ type: "toggleFavorite", kind: "agents", name: "plan" });
  page.send({ type: "toggleFavorite", kind: "models", name: "gw/a" });
  page.send({ type: "toggleFavorite", kind: "secrets", name: "x" });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(told(), { type: "favorites", models: [], agents: ["plan"] });
  assert.deepEqual([...global], [["withnav.favoriteModels", []], ["withnav.favoriteAgents", ["plan"]]]);
});
