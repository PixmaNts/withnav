// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { McpAppHost } from "./McpAppHost";
import { api } from "../api/client";
import { HttpError } from "../api/errors";
import type { OpenMcpApp } from "../api/types";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
afterEach(() => vi.restoreAllMocks());

it("decodes a base64 blob resource as UTF-8", async () => {
  const html = "<p>Café ✓ 日本語 — 🚢</p>";
  const blob = btoa(String.fromCharCode(...new TextEncoder().encode(html)));
  vi.spyOn(api, "mcpResource").mockResolvedValue({ uri: "ui://draw/app", mime_type: "text/html", blob });
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => root.render(<McpAppHost app={{ sessionId: "S1", callId: "c1", server: "draw", tool: "show", resourceUri: "ui://draw/app" }} expanded={false} onToggleExpand={() => {}} onClose={() => {}} />));
  expect(host.querySelector("iframe")!.getAttribute("srcdoc")).toBe(html);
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

  afterEach(async () => {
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
  const press = (label: string) => {
    const button = [...card()!.querySelectorAll("button")].find((b) => b.textContent === label);
    return act(async () => button!.click());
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
    expect(question.getAttribute("aria-label")).toBe("Permission: the app of draw wants to use save");
    expect(question.textContent).toContain("draw");
    expect(question.textContent).toContain("no permission rule covers this call");
    expect(question.querySelector(".preview")!.textContent).toBe('{\n  "x": 1\n}');
    expect([...question.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Once", "For this tool while this app is open", "Reject"]);
    expect(replies).toEqual([]);
    await press("Once");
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
    await press("Once");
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
    expect(approvals(mcpCall).slice(2)).toEqual([["save", "refused"], ["save", "refused"]]);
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
    expect(approvals(mcpCall)).toEqual([["save", undefined], ["save", "refused"]]);
  });

  it("passes on a refusal of the server without a question", async () => {
    const { mcpCall, replies, call } = await open();
    mcpCall.mockRejectedValue(new HttpError(403, "denied by the permission rule mcp__draw__save *", "mcp_permission_denied"));
    await call(1);
    expect(card()).toBeNull();
    expect(replies[0]?.error).toEqual({ code: -32000, message: "denied by the permission rule mcp__draw__save *" });
    expect(mcpCall).toHaveBeenCalledTimes(1);
  });

  it("moves the focus to the question, on no button, and gives it back", async () => {
    const { call, frame } = await open();
    frame().focus();
    await call(1);
    await call(2);
    // On a button, a key typed in the app when the question appears would answer it.
    expect(document.activeElement).toBe(card());
    await press("Once");
    expect(document.activeElement).toBe(card());
    await press("Once");
    expect(document.activeElement).toBe(frame());
  });

  it("bounds the arguments it draws and says how much is missing", async () => {
    const { call } = await open();
    await call(1, "save", { text: "x".repeat(50_000) });
    expect(card()!.querySelector(".preview")!.textContent!.length).toBe(20_000);
    expect(card()!.textContent).toMatch(/Arguments shortened: [\d,.\s]+ more characters are not shown/);
  });
});
