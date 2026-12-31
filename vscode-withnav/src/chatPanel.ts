// The side panel: nav web's chat (webui/src/vscode). The host carries the page's requests to the session
// server, and keeps what needs the editor: the workspace, the saved tabs, the MCP App panels and the
// conversation on screen, which the language server is told of.

import * as vscode from "vscode";
import { buildEditorContext } from "./editorContext";
import { openMcpAppPanel, serverMcpBackend } from "./mcpAppPanel";
import { showImage } from "./imagePanel";
import { openFile } from "./reveal";
import type { ConversationBindingParams } from "./protocol";
import type { Server } from "./server";
import { affectsSettings, readSetting } from "./settings";

export const CHAT_VIEW_ID = "withnav.chat";
/** What the title bar and the palette ask of the page, by command. */
const PAGE_COMMANDS = {
  "withnav.newConversation": "newSession",
  "withnav.showSessions": "showSessions",
  "withnav.deleteConversation": "deleteConversation",
  "withnav.toggleBypassPermissions": "toggleBypass",
};
/** `workspaceState` key of the open conversations: `{ sessions: (id | null)[], active }`. */
const TABS_KEY = "withnav.openTabs";

/** `globalState` keys of the starred models and agents, shared by every project. */
const FAVORITE_KEYS = { models: "withnav.favoriteModels", agents: "withnav.favoriteAgents" };

/** The routes of a conversation. Nothing else the page asks for is carried. */
const ROUTES = /^\/v1\/(sessions|models|agents|commands|waiting)(\/|$)/;
/** Stands for "the server the page thinks it talks to": an address of anything else is refused. */
const PAGE_ORIGIN = "http://nav.invalid";
/** The chat's text size in pixels; 14 is the page as it is drawn. */
const fontSize = () => Math.min(22, Math.max(11, Number(readSetting<number>("chat.fontSize", 14, false)) || 14));
/** A selection being dragged changes many times a second. */
const EDITOR_DEBOUNCE_MS = 200;

export function registerChatPanel(
  context: vscode.ExtensionContext,
  server: Server,
  bind: (params: ConversationBindingParams) => void,
): { restarted(): void } {
  const mcp = serverMcpBackend(server);
  let view: vscode.WebviewView | undefined;
  let shown: string | undefined;
  const post = (message: unknown) => void view?.webview.postMessage(message);
  const report = (error: unknown) => void vscode.window.showErrorMessage(`WithNav: ${error instanceof Error ? error.message : String(error)}`);

  // What the editor shows, for the box above the composer and the message it goes with.
  const tellEditor = () => post({ type: "editor", block: buildEditorContext() });
  let editorTimer: ReturnType<typeof setTimeout> | undefined;
  const editorChanged = () => {
    clearTimeout(editorTimer);
    editorTimer = setTimeout(tellEditor, EDITOR_DEBOUNCE_MS);
  };

  const tellAppearance = () => post({ type: "appearance", fontSize: fontSize() });
  const favorites = (key: string) => context.globalState.get<string[]>(key, []);
  const tellFavorites = () => post({ type: "favorites", models: favorites(FAVORITE_KEYS.models), agents: favorites(FAVORITE_KEYS.agents) });
  const toggleFavorite = async (key: string, name: string) => {
    const names = favorites(key);
    await context.globalState.update(key, names.includes(name) ? names.filter((n) => n !== name) : [...names, name]);
    tellFavorites();
  };

  /** The page has said it is there; until then what it is asked to do waits. */
  let listening = false;
  const waiting: object[] = [];
  const ask = async (type: string) => {
    const opening = !view?.visible;
    await vscode.commands.executeCommand(`${CHAT_VIEW_ID}.focus`);
    const message = { type, ...(opening ? { opening } : {}) };
    if (listening) post(message);
    else waiting.push(message);
  };

  async function openImage(sessionId: string, attachmentId: string, name: string): Promise<void> {
    const response = await server.request(`/v1/sessions/${encodeURIComponent(sessionId)}/attachments/${encodeURIComponent(attachmentId)}`);
    if (!response.ok) return void vscode.window.showWarningMessage("WithNav: this image is no longer available.");
    const bytes = Buffer.from(await response.arrayBuffer()).toString("base64");
    showImage(name, `data:${response.headers.get("content-type")};base64,${bytes}`);
  }

  const show = (id: string | undefined, incarnation?: string) => {
    if (shown && shown !== id) bind({ sessionId: shown, focus: false });
    shown = id;
    if (id) bind({ sessionId: id, ...(incarnation ? { incarnation } : {}), focus: true });
  };

  async function carry(webview: vscode.Webview, message: any, signal: AbortSignal): Promise<void> {
    // A call the page gave up gets no answer: its number may be a new one's after a reload.
    const reply = (value: object) => { if (!signal.aborted) void webview.postMessage({ ...value, id: message.id }); };
    try {
      const url = new URL(message.url, PAGE_ORIGIN);
      if (url.origin !== PAGE_ORIGIN || !ROUTES.test(url.pathname)) throw new Error(`Not a chat route: ${message.url}`);
      const response = await server.request(url.pathname + url.search, { method: message.method, headers: message.headers, body: message.body }, signal);
      reply({ type: "head", status: response.status, headers: [...response.headers] });
      for await (const data of response.body ?? []) reply({ type: "chunk", data: new Uint8Array(data) });
      reply({ type: "end" });
    } catch (error) {
      reply({ type: "fail", message: error instanceof Error ? error.message : String(error) });
    }
  }

  const provider: vscode.WebviewViewProvider = {
    resolveWebviewView(resolved) {
      view = resolved;
      const webview = resolved.webview;
      const out = vscode.Uri.joinPath(context.extensionUri, "out", "web");
      webview.options = { enableScripts: true, localResourceRoots: [out] };
      const uri = (name: string) => String(webview.asWebviewUri(vscode.Uri.joinPath(out, name)));
      webview.html = panelHtml(crypto.randomUUID(), uri("main.js"), uri("main.css"), webview.cspSource);
      const calls = new Map<number, AbortController>();
      const abortAll = () => {
        for (const controller of calls.values()) controller.abort();
        calls.clear();
      };
      webview.onDidReceiveMessage((message) => {
        switch (message?.type) {
          case "ready":
            abortAll();
            post({ type: "init", workspace: vscode.workspace.workspaceFolders?.[0]?.uri.fsPath ?? null, tabs: context.workspaceState.get(TABS_KEY) });
            tellEditor();
            tellAppearance();
            tellFavorites();
            listening = true;
            waiting.splice(0).forEach(post);
            break;
          case "fetch": {
            const controller = new AbortController();
            calls.set(message.id, controller);
            void carry(webview, message, controller.signal).finally(() => {
              if (calls.get(message.id) === controller) calls.delete(message.id);
            });
            break;
          }
          case "abort":
            calls.get(message.id)?.abort();
            break;
          case "tabs":
            void context.workspaceState.update(TABS_KEY, message.tabs);
            break;
          case "toggleFavorite":
            if ((message.kind === "models" || message.kind === "agents") && typeof message.name === "string") {
              void toggleFavorite(FAVORITE_KEYS[message.kind as keyof typeof FAVORITE_KEYS], message.name).catch(report);
            }
            break;
          case "session":
            show(typeof message.id === "string" ? message.id : undefined, typeof message.incarnation === "string" ? message.incarnation : undefined);
            break;
          case "openFile":
            if (typeof message.path === "string") void openFile(message.path, typeof message.line === "number" ? message.line : undefined).catch(report);
            break;
          case "openImage":
            if (shown && typeof message.attachmentId === "string") void openImage(shown, message.attachmentId, String(message.name || "image")).catch(report);
            break;
          case "openApp":
            // The session is the one on screen: the page does not get to name another.
            if (shown && typeof message.app?.server === "string") {
              void openMcpAppPanel(mcp, { ...message.app, sessionId: shown }).catch(report);
            }
            break;
        }
      });
      resolved.onDidDispose(() => {
        view = undefined;
        listening = false;
        abortAll();
        show(undefined);
      });
    },
  };

  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider(CHAT_VIEW_ID, provider, { webviewOptions: { retainContextWhenHidden: true } }),
    vscode.window.onDidChangeActiveTextEditor(editorChanged),
    vscode.window.onDidChangeTextEditorSelection(editorChanged),
    vscode.window.onDidChangeVisibleTextEditors(editorChanged),
    vscode.window.tabGroups.onDidChangeTabs(editorChanged),
    ...Object.entries(PAGE_COMMANDS).map(([command, type]) => vscode.commands.registerCommand(command, () => ask(type))),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (affectsSettings(event)) tellAppearance();
    }),
  );
  return { restarted: () => post({ type: "restarted" }) };
}

/** Nothing leaves the page but through the host: it may load only its own script, styles and images. */
function panelHtml(nonce: string, script: string, style: string, csp: string): string {
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src ${csp} data: blob:; style-src ${csp} 'unsafe-inline'; script-src 'nonce-${nonce}'; object-src 'none'; base-uri 'none'; form-action 'none'">
  <link rel="stylesheet" href="${style}">
</head>
<body>
  <div id="root"></div>
  <script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}
