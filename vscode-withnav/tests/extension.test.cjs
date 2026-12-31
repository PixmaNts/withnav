"use strict";
// The extension's start, against a `vscode` that accepts anything, a fake `nav` and a fake language client.
const { test } = require("node:test");
const assert = require("node:assert/strict");
const Module = require("node:module");

const anything = (over = {}) => new Proxy(function () {}, {
  get: (_target, key) => (key in over ? over[key] : key === "then" ? undefined : (over[key] = anything())),
  set: (_target, key, value) => ((over[key] = value), true),
  apply: () => anything(),
  construct: () => anything(),
});

/** Activates the extension beside a running server of `build`, with a `nav` of 0.17.0. */
async function activate(build) {
  const warnings = [];
  const started = [];
  const settings = { inspect: () => undefined, get: (_key, fallback) => fallback };
  // Plain objects: the bundle copies a module's own keys.
  const named = (names, over) => ({ ...Object.fromEntries(names.map((name) => [name, anything()])), ...over });
  const vscode = named(["commands", "languages", "Disposable", "EventEmitter", "Position", "Range", "StatusBarAlignment", "ThemeColor", "Uri", "ViewColumn"], {
    workspace: anything({ getConfiguration: () => settings, workspaceFolders: [] }),
    window: anything({ showWarningMessage: async (text) => void warnings.push(text), visibleTextEditors: [] }),
  });
  const execFile = (_nav, args, _options, done) => done(null, { stdout: args[0] === "--version" ? "nav 0.17.0\n" : `WithNav server running: pid 4, build ${build}, started at now\n` });
  class LanguageClient {
    outputChannel = { appendLine() {} };
    onNotification() {}
    onRequest() {}
    sendNotification = async () => {};
    async start() { started.push(build); }
  }
  const client = named(["State", "TransportKind", "NotificationType", "RequestType", "DidChangeConfigurationNotification"], { LanguageClient });
  const fakes = { vscode, child_process: { execFile }, "vscode-languageclient": client, "vscode-languageclient/node": client };
  const load = Module._load;
  Module._load = function (id, ...args) { return fakes[id] ?? load.call(this, id, ...args); };
  delete require.cache[require.resolve("../out/tests/extension.js")];
  try {
    require("../out/tests/extension.js").activate({ subscriptions: [], extensionPath: "/ext", extensionUri: "/ext", globalState: anything(), workspaceState: anything() });
    await new Promise((resolve) => setTimeout(resolve, 20));
  } finally {
    Module._load = load;
  }
  return { warnings, started };
}

test("a server left running is told once, and no client is started against it", async () => {
  const { warnings, started } = await activate("0.17.0-dev");
  assert.equal(warnings.length, 1);
  assert.deepEqual(started, []);
});

test("the client starts beside a server of the same build", async () => {
  assert.deepEqual((await activate("0.17.0")).started, ["0.17.0"]);
});
