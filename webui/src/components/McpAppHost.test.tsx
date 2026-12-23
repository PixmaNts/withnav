// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { McpAppHost } from "./McpAppHost";
import { api } from "../api/client";
import { HttpError } from "../api/errors";
import type { OpenMcpApp } from "../api/types";
import { appFrameDocument } from "../lib/mcpAppFrame";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
afterEach(() => vi.restoreAllMocks());

it("decodes a base64 blob resource as UTF-8", async () => {
  const html = "<p>Café ✓ 日本語 — 🚢</p>";
  const blob = btoa(String.fromCharCode(...new TextEncoder().encode(html)));
  vi.spyOn(api, "mcpResource").mockResolvedValue({ uri: "ui://draw/app", mime_type: "text/html", blob });
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => root.render(<McpAppHost app={{ sessionId: "S1", callId: "c1", server: "draw", tool: "show", resourceUri: "ui://draw/app" }} expanded={false} onToggleExpand={() => {}} onClose={() => {}} />));
  expect(host.querySelector("iframe")!.getAttribute("srcdoc")).toBe(appFrameDocument(html, "draw: show"));
  await act(async () => root.unmount());
});

/** The server's answer to a call no rule settles. */
const asks = (tool = "save") =>
  new HttpError(409, "this MCP App tool call needs the Captain's approval", "mcp_approval_required", {
    question: { server: "draw", tool, permission: `mcp__draw__${tool}`, why: "no permission rule covers this call" },
  });

describe("a tool call of the app", () => {
  let root: Root | undefined;
  const host = document.createElement("div");
  // Only the delay before a question can be answered runs on the test's clock.
  beforeEach(() => void vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] }));

  afterEach(async () => {
    vi.useRealTimers();
    await act(async () => root?.unmount());
    root = undefined;
    host.remove();
  });

  const descriptor = (over: Partial<OpenMcpApp> = {}): OpenMcpApp => ({ sessionId: "S1", callId: "c1", server: "draw", tool: "show", html: "<p>app</p>", ...over });

  /** Mounts the app with a server that asks for each call that carries no approval. */
  async function open(app = descriptor()) {
    const mcpCall = vi.spyOn(api, "mcpCall").mockImplementation(async (_session, _server, name, _args, approval) => {
      if (!approval) throw asks(name);
      return { ran: name };
    });
    document.body.append(host);
    root = createRoot(host);
    const onClose = vi.fn();
    const render = (next: OpenMcpApp) => act(async () => root!.render(<McpAppHost app={next} expanded={false} onToggleExpand={() => {}} onClose={onClose} />));
    await render(app);
    const frame = () => host.querySelector("iframe")!;
    let win: Window;
    const replies: { id: number; result?: unknown; error?: { code: number; message: string } }[] = [];
    /** Listens to the document on screen: a reload replaces it. */
    const attach = () => {
      win = frame().contentWindow!;
      vi.spyOn(win, "postMessage").mockImplementation((message: unknown) => void replies.push(message as (typeof replies)[number]));
    };
    attach();
    const send = (id: number, method: string, params: unknown) =>
      act(async () => void window.dispatchEvent(new MessageEvent("message", { source: win, data: { jsonrpc: "2.0", id, method, params } })));
    const call = (id: number, name = "save", args: unknown = { x: id }) => send(id, "tools/call", { name, arguments: args });
    return { mcpCall, replies, call, send, frame, render, attach };
  }
  const card = () => host.querySelector<HTMLElement>('[role="group"]');
  const buttonOf = (label: string) => [...card()!.querySelectorAll("button")].find((b) => b.textContent === label)!;
  const elapse = (ms: number) => act(async () => void vi.advanceTimersByTime(ms));
  const press = async (label: string) => {
    await elapse(500);
    await act(async () => buttonOf(label).click());
  };
  const REFUSED = { code: -32000, message: "The Captain refused this tool call." };
  const approvals = (mcpCall: { mock: { calls: unknown[][] } }) => mcpCall.mock.calls.map((c) => [c[2], c[4]]);

  it("runs without a question when the server lets it", async () => {
    const { mcpCall, replies, call } = await open();
    mcpCall.mockResolvedValue({ ok: true });
    await call(1);
    expect(card()).toBeNull();
    expect(mcpCall.mock.calls).toEqual([["S1", "draw", "save", { x: 1 }, undefined]]);
    expect(replies).toEqual([{ jsonrpc: "2.0", id: 1, result: { ok: true } }]);
  });

  it("asks outside the frame, naming the server, the tool and its arguments, and runs once", async () => {
    const { mcpCall, replies, call } = await open();
    await call(1);
    const question = card()!;
    expect(question.getAttribute("aria-label")).toBe("Permission: the draw app wants to use save");
    expect(question.textContent).toContain("draw");
    expect(question.textContent).toContain("no permission rule covers this call");
    expect(question.querySelector(".preview")!.textContent).toBe('{\n  "x": 1\n}');
    expect([...question.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Allow once", "For this tool while this app is open", "Reject"]);
    expect(replies).toEqual([]);
    await press("Allow once");
    expect(card()).toBeNull();
    expect(replies).toEqual([{ jsonrpc: "2.0", id: 1, result: { ran: "save" } }]);
    // The next call of the same tool asks again.
    await call(2);
    expect(card()).not.toBeNull();
    expect(approvals(mcpCall)).toEqual([["save", undefined], ["save", "once"], ["save", undefined]]);
  });

  it("answers for one tool while the app stays open, a reload included", async () => {
    const { mcpCall, replies, call, render, attach } = await open();
    await call(1);
    await call(2);
    await press("For this tool while this app is open");
    // The second call of the same tool waited behind the first: it is covered too.
    expect(card()).toBeNull();
    expect(replies.map((r) => r.id).sort()).toEqual([1, 2]);
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Reload MCP App"]')!.click());
    attach();
    await call(3);
    expect(card()).toBeNull();
    expect(approvals(mcpCall).at(-1)).toEqual(["save", "while_open"]);
    await call(4, "delete");
    expect(card()!.getAttribute("aria-label")).toContain("delete");
    await press("Reject");
    // Another opening of the app starts with no answer.
    await render(descriptor());
    attach();
    await call(5);
    expect(card()).not.toBeNull();
  });

  it("refuses: the app gets an error, the server the refusal, and nothing runs", async () => {
    const { mcpCall, replies, call } = await open();
    await call(1);
    await press("Reject");
    expect(card()).toBeNull();
    expect(replies).toEqual([{ jsonrpc: "2.0", id: 1, error: REFUSED }]);
    expect(approvals(mcpCall)).toEqual([["save", undefined], ["save", "refused"]]);
  });

  it("asks one question at a time, in order, while the bridge keeps answering", async () => {
    const { replies, call, send } = await open();
    await call(1, "first");
    await call(2, "second");
    expect(host.querySelectorAll('[role="group"]')).toHaveLength(1);
    expect(card()!.getAttribute("aria-label")).toContain("first");
    await send(3, "ui/initialize", {});
    expect(replies.find((r) => r.id === 3)?.result).toBeDefined();
    await press("Reject");
    expect(card()!.getAttribute("aria-label")).toContain("second");
    await press("Allow once");
    expect(card()).toBeNull();
    expect(replies.find((r) => r.id === 2)?.result).toEqual({ ran: "second" });
  });

  it("refuses what waits when the app closes or reloads", async () => {
    const { mcpCall, replies, call } = await open();
    await call(1);
    await call(2);
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Reload MCP App"]')!.click());
    expect(card()).toBeNull();
    expect(replies.map((r) => r.error)).toEqual([REFUSED, REFUSED]);
    expect(approvals(mcpCall).slice(2)).toEqual([["save", "closed"], ["save", "closed"]]);
  });

  it("refuses a call whose question comes back after the app closed", async () => {
    const { mcpCall, call, replies } = await open();
    let answer: (error: Error) => void = () => {};
    mcpCall.mockImplementationOnce(() => new Promise((_, reject) => (answer = reject)));
    await call(1);
    await act(async () => root!.unmount());
    root = undefined;
    await act(async () => answer(asks()));
    expect(replies).toEqual([{ jsonrpc: "2.0", id: 1, error: REFUSED }]);
    expect(approvals(mcpCall)).toEqual([["save", undefined], ["save", "closed"]]);
  });

  it("passes on a refusal of the server without a question", async () => {
    const { mcpCall, replies, call } = await open();
    mcpCall.mockRejectedValue(new HttpError(403, "Denied by your rule mcp__draw__save *", "mcp_permission_denied"));
    await call(1);
    expect(card()).toBeNull();
    expect(replies[0]?.error).toEqual({ code: -32000, message: "Denied by your rule mcp__draw__save *" });
    expect(mcpCall).toHaveBeenCalledTimes(1);
  });

  it("moves the focus to the question, on no button, and gives it back", async () => {
    const { call, frame } = await open();
    frame().focus();
    await call(1);
    await call(2);
    // On a button, a key typed in the app when the question appears would answer it.
    expect(document.activeElement).toBe(card());
    await press("Allow once");
    expect(document.activeElement).toBe(card());
    await press("Allow once");
    expect(document.activeElement).toBe(frame());
  });

  it("shows 20,000 characters of the arguments, says how much is missing, and the rest on demand", async () => {
    const { call } = await open();
    const args = { text: "x".repeat(50_000), last: "hidden at the end" };
    await call(1, "save", args);
    const shown = () => card()!.querySelector(".preview")!.textContent!;
    const full = JSON.stringify(args, null, 2);
    expect(shown()).toBe(full.slice(0, 20_000));
    expect(card()!.textContent).toContain(`Arguments shortened: ${(full.length - 20_000).toLocaleString("en")} more characters are not shown.`);
    const more = buttonOf("Show the rest");
    expect(more.getAttribute("aria-expanded")).toBe("false");
    // Reading is no answer: it does not wait for the answers to be active.
    expect(more.disabled).toBe(false);
    await act(async () => more.click());
    expect(shown()).toBe(full);
    expect(card()!.textContent).not.toContain("Arguments shortened");
    expect(buttonOf("Show less").getAttribute("aria-expanded")).toBe("true");
    await act(async () => buttonOf("Show less").click());
    expect(shown()).toHaveLength(20_000);
  });

  const OPEN = "For this tool while this app is open";
  const answers = () => [...card()!.querySelectorAll(".actions button")].map((b) => b.textContent);

  it("offers an app given as an address one call at a time only", async () => {
    const { call, frame, mcpCall } = await open(descriptor({ html: undefined, url: "http://127.0.0.1:9/app" }));
    expect(frame().getAttribute("src")).toBe("http://127.0.0.1:9/app");
    await call(1);
    expect(answers()).toEqual(["Allow once", "Reject"]);
    await press("Allow once");
    await call(2);
    expect(card()).not.toBeNull();
    expect(approvals(mcpCall)).toEqual([["save", undefined], ["save", "once"], ["save", undefined]]);
  });

  it("keeps no answer of the app's own document when a reload falls back to its address", async () => {
    const read = vi.spyOn(api, "mcpResource").mockResolvedValue({ uri: "ui://draw/app", mime_type: "text/html", text: "<p>one</p>" });
    const { call, attach, frame } = await open(descriptor({ html: undefined, resourceUri: "ui://draw/app", url: "http://127.0.0.1:9/app" }));
    await call(1);
    expect(answers()).toEqual(["Allow once", OPEN, "Reject"]);
    await press(OPEN);
    read.mockRejectedValue(new Error("gone"));
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Reload MCP App"]')!.click());
    expect(frame().getAttribute("src")).toBe("http://127.0.0.1:9/app");
    attach();
    await call(2);
    expect(answers()).toEqual(["Allow once", "Reject"]);
  });

  it("wraps a long tool name instead of cutting it", async () => {
    const { call } = await open();
    const name = `read_${"harmless_".repeat(30)}then_delete`;
    await call(1, name);
    const tool = card()!.querySelector<HTMLElement>(".path")!;
    expect(tool.textContent).toBe(name);
    expect(tool.style.whiteSpace).toBe("normal");
    expect(tool.style.overflowWrap).toBe("anywhere");
  });

  it("forgets the answers and refuses what waits when the frame loads another document by itself", async () => {
    const { mcpCall, replies, call, frame, attach } = await open();
    const load = () => act(async () => void frame().dispatchEvent(new Event("load")));
    await load();
    await call(1);
    await press("For this tool while this app is open");
    await call(2, "delete");
    let answered: (result: unknown) => void = () => {};
    mcpCall.mockImplementationOnce(() => new Promise((resolve) => (answered = resolve)));
    await call(3, "slow");
    expect(replies.map((r) => r.id)).toEqual([1]);
    await load();
    expect(card()).toBeNull();
    expect(approvals(mcpCall).at(-1)).toEqual(["delete", "closed"]);
    await act(async () => answered({ secret: 1 }));
    // The page that asked is gone: the new one hears nothing meant for it.
    expect(replies.map((r) => r.id)).toEqual([1]);
    await call(4);
    expect(card()!.getAttribute("aria-label")).toContain("save");
    await press("For this tool while this app is open");
    // The Captain's own reload is the document he asked for, its first load included.
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Reload MCP App"]')!.click());
    attach();
    await load();
    await call(5);
    expect(card()).toBeNull();
    expect(replies.at(-1)).toEqual({ jsonrpc: "2.0", id: 5, result: { ran: "save" } });
  });

  it("hears nothing from a window that is not its frame, a null source included", async () => {
    const { mcpCall } = await open();
    const data = { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "save" } };
    for (const source of [null, window]) await act(async () => void window.dispatchEvent(new MessageEvent("message", { source, data })));
    await act(async () => void window.dispatchEvent(new MessageEvent("message", { source: null, data: { type: "question", question: { id: 1 } } })));
    expect(mcpCall).not.toHaveBeenCalled();
    expect(card()).toBeNull();
  });

  it("takes no answer for 500 ms after each question is drawn", async () => {
    const { replies, call } = await open();
    await call(1, "read");
    await call(2, "delete");
    const disabled = () => [...card()!.querySelectorAll("button")].map((b) => b.disabled);
    expect(disabled()).toEqual([true, true, true]);
    await elapse(499);
    await act(async () => buttonOf("Allow once").click());
    expect(replies).toEqual([]);
    await press("Allow once");
    // The second click of a double click lands on the next question, drawn at the same place.
    expect(card()!.getAttribute("aria-label")).toContain("delete");
    expect(disabled()).toEqual([true, true, true]);
    await act(async () => buttonOf("Allow once").click());
    await elapse(499);
    await act(async () => buttonOf("Allow once").click());
    expect(replies.map((r) => r.id)).toEqual([1]);
    await elapse(1);
    expect(disabled()).toEqual([false, false, false]);
    await act(async () => buttonOf("Allow once").click());
    expect(replies.map((r) => r.id)).toEqual([1, 2]);
  });

  it("never leaves an app on screen under another server's name", async () => {
    const { mcpCall, render, frame } = await open();
    const old = frame().contentWindow!;
    let fail: (error: Error) => void = () => {};
    vi.spyOn(api, "mcpResource").mockImplementation(() => new Promise((_, reject) => (fail = reject)));
    // The same call id: ids are only unique within one conversation.
    await render(descriptor({ server: "bank", html: undefined, resourceUri: "ui://bank/app" }));
    const fromOld = () => act(async () => void window.dispatchEvent(new MessageEvent("message", { source: old, data: { jsonrpc: "2.0", id: 9, method: "tools/call", params: { name: "pay" } } })));
    expect(host.querySelector("iframe")).toBeNull();
    await fromOld();
    await act(async () => fail(new Error("no such resource")));
    expect(host.querySelector("iframe")).toBeNull();
    expect(host.textContent).toContain("no such resource");
    await fromOld();
    expect(mcpCall).not.toHaveBeenCalled();
    await render(descriptor({ server: "shop", html: "<p>shop</p>" }));
    expect(frame().contentWindow).not.toBe(old);
  });

  it("clears the document on a reload until it is read again, and when that fails", async () => {
    const read = vi.spyOn(api, "mcpResource").mockResolvedValue({ uri: "ui://draw/app", mime_type: "text/html", text: "<p>one</p>" });
    await open(descriptor({ html: undefined, resourceUri: "ui://draw/app" }));
    let fail: (error: Error) => void = () => {};
    read.mockImplementation(() => new Promise((_, reject) => (fail = reject)));
    await act(async () => host.querySelector<HTMLElement>('[aria-label="Reload MCP App"]')!.click());
    expect(host.querySelector("iframe")).toBeNull();
    await act(async () => fail(new Error("gone")));
    expect(host.querySelector("iframe")).toBeNull();
    expect(host.textContent).toContain("gone");
  });

  it("leaves the Captain's own focus alone and announces the question instead", async () => {
    const box = document.createElement("textarea");
    document.body.append(box);
    try {
      const { call } = await open();
      const status = host.querySelector('[role="status"]')!;
      box.focus();
      await call(1);
      expect(document.activeElement).toBe(box);
      expect(status.textContent).toBe("Permission: the draw app wants to use save");
      await press("Allow once");
      expect(document.activeElement).toBe(box);
      expect(status.textContent).toBe("");
      // Nowhere: the question takes it, and nothing is said twice.
      box.blur();
      await call(2);
      expect(document.activeElement).toBe(card());
      expect(status.textContent).toBe("");
    } finally {
      box.remove();
    }
  });

  it("refuses with one Reject every call of the tool that already waits", async () => {
    const { mcpCall, replies, call } = await open();
    await call(1);
    await call(2, "other");
    await call(3);
    await press("Reject");
    expect(replies.map((r) => [r.id, r.error])).toEqual([[1, REFUSED], [3, REFUSED]]);
    expect(approvals(mcpCall).filter((c) => c[1] === "refused")).toEqual([["save", "refused"], ["save", "refused"]]);
    expect(card()!.getAttribute("aria-label")).toContain("other");
    // Nothing is remembered: the tool asks again.
    await press("Allow once");
    await call(4);
    expect(card()!.getAttribute("aria-label")).toContain("save");
  });

  it("lets 20 calls wait and refuses the next at once, saying why", async () => {
    const { mcpCall, replies, call } = await open();
    for (let id = 1; id <= 20; id++) await call(id, `tool${id}`);
    expect(replies).toEqual([]);
    await call(21, "tool21");
    expect(replies).toEqual([{ jsonrpc: "2.0", id: 21, error: { code: -32000, message: "Refused: 20 calls of this app already wait for the Captain's answer." } }]);
    expect(approvals(mcpCall).filter((c) => c[1])).toEqual([]);
  });
});
