// @vitest-environment jsdom
// The panel as the extension host drives it, over a fake nav.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const host = vi.hoisted(() => {
  const posted: any[] = [];
  (globalThis as any).acquireVsCodeApi = () => ({ postMessage: (message: unknown) => posted.push(message) });
  return { posted };
});

const { Panel } = await import("./Panel");

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

interface Session {
  stopped: boolean;
  readOnly?: boolean;
  incarnation: string;
  events: { seq: number; kind: string; payload: unknown }[];
  streams: Set<ReadableStreamDefaultController<Uint8Array>>;
}

const frame = (event: Session["events"][number]) => new TextEncoder().encode(`id: ${event.seq}\ndata: ${JSON.stringify(event)}\n\n`);

/** A nav that stores the durable events: `context.updated` takes a number and is not kept. */
function fakeNav() {
  const calls: { method: string; path: string; body?: any }[] = [];
  const sessions = new Map<string, Session>();
  let incarnations = 0;
  /** Summary reads still to answer with a 503. */
  const busy = { reads: 0 };
  const conversation = (id: string, said?: string, over: Partial<Session> = {}) => {
    const events = said ? [{ seq: 1, kind: "message.received", payload: { source: "user:http", content: said } }] : [];
    sessions.set(id, { stopped: true, incarnation: "none", events, streams: new Set(), ...over });
  };
  const emit = (id: string, kind: string, payload: unknown, seq?: number) => {
    const session = sessions.get(id)!;
    const event = { seq: seq ?? (session.events.at(-1)?.seq ?? 0) + 1, kind, payload };
    if (kind !== "context.updated") session.events.push(event);
    for (const stream of session.streams) stream.enqueue(frame(event));
  };
  const kill = () => {
    for (const session of sessions.values()) {
      for (const stream of session.streams) stream.error(new Error("socket hang up"));
      session.streams.clear();
      session.stopped = true;
    }
  };
  const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  const fetch = async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = new URL(String(input), "http://nav");
    const method = init.method ?? "GET";
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    calls.push({ method, path: url.pathname, ...(body ? { body } : {}) });
    const [, , , id, rest] = url.pathname.split("/");
    if (url.pathname === "/v1/sessions" && method === "POST") {
      const target = body.resume ?? "NEW";
      if (!body.resume) conversation("NEW");
      Object.assign(sessions.get(target)!, { stopped: false, incarnation: `I${++incarnations}` });
      return json({ session_id: target, actor_state: "idle" });
    }
    if (url.pathname === "/v1/sessions") return json({ sessions: [] });
    if (url.pathname === "/v1/models") return json({ models: [], default_agent: "build" });
    if (url.pathname === "/v1/agents") return json({ agents: [], default_agent: "build" });
    if (url.pathname === "/v1/commands") return json({ commands: [] });
    const session = sessions.get(id!);
    if (!session) return json({ error: "unknown session" }, 404);
    if (!rest && busy.reads > 0) {
      busy.reads--;
      return json({ error: "starting" }, 503);
    }
    if (rest === "events") {
      const after = Number(new Headers(init.headers).get("last-event-id") ?? -1);
      return new Response(new ReadableStream<Uint8Array>({
        start(stream) {
          for (const event of session.events) if (event.seq > after) stream.enqueue(frame(event));
          if (session.stopped) return stream.close();
          session.streams.add(stream);
          init.signal?.addEventListener("abort", () => session.streams.delete(stream));
        },
      }), { headers: { "content-type": "text/event-stream" } });
    }
    if (rest === "messages") {
      const said = body.content[0].text;
      emit(id!, "message.received", { source: "user:http", content: said });
      const turn = `T${session.events.length}`;
      emit(id!, "turn.start", { turn_id: turn, agent: "build" });
      emit(id!, "llm.response", { turn_id: turn, step_id: `${turn}-1`, message: { text: `Nav answers: ${said}` } });
      emit(id!, "turn.end", { turn_id: turn, outcome: "completed" });
      return json({ accepted: true, actor_state: "running" });
    }
    if (rest === "context") return json({ error: "no" }, 404);
    return json({ session_id: id, actor_state: session.stopped ? "stopped" : "idle", workspace: "/work", agent: "build", model: "m", incarnation: session.stopped ? null : session.incarnation, current_seq: 0, read_only: !!session.readOnly });
  };
  return { fetch, calls, conversation, emit, kill, sessions, busy };
}

let nav: ReturnType<typeof fakeNav>;
let root: Root | null = null;
let page: HTMLElement;

beforeEach(() => {
  nav = fakeNav();
  vi.stubGlobal("fetch", nav.fetch);
  host.posted.length = 0;
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

const settle = () => act(async () => { for (let i = 0; i < 6; i++) await new Promise((resolve) => setTimeout(resolve, 20)); });
const fromHost = async (data: unknown) => {
  act(() => void window.dispatchEvent(new MessageEvent("message", { data })));
  await settle();
};
async function open(tabs?: unknown, workspace: string | null = "/work") {
  page = document.body.appendChild(document.createElement("div"));
  root = createRoot(page);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  act(() => root!.render(<QueryClientProvider client={client}><Panel /></QueryClientProvider>));
  expect(host.posted).toEqual([{ type: "ready" }]);
  await fromHost({ type: "init", workspace, tabs });
}
async function write(text: string) {
  const area = page.querySelector("textarea")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, text);
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => [...page.querySelectorAll("button")].find((b) => b.textContent?.includes("Send"))!.click());
  await settle();
}
const creations = () => nav.calls.filter((c) => c.method === "POST" && c.path === "/v1/sessions").map((c) => c.body);
const posts = (type: string) => host.posted.filter((m) => m.type === type);
const times = (text: string) => page.querySelector(".transcript")!.textContent!.split(text).length - 1;
/** How many of the Captain's own messages say `text`. */
const said = (text: string) => [...page.querySelectorAll(".msg-captain")].filter((message) => message.textContent!.includes(text)).length;

it("shows the active saved conversation, resumed without `editor`, and tells the host which one it is", async () => {
  nav.conversation("A", "hello from before");
  await open({ sessions: ["B", "A"], active: 1 });
  expect(times("hello from before")).toBe(1);
  expect(creations()).toEqual([{ workspace: "/work", resume: "A" }]);
  expect(posts("session").at(-1)).toEqual({ type: "session", id: "A", incarnation: "I1" });
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: ["B", "A"], active: 1 });
});

it("creates a new conversation as an editor's one, does not resume it, and keeps it in the saved tabs", async () => {
  await open();
  await write("first words");
  expect(creations()).toEqual([{ workspace: "/work", editor: true }]);
  expect(said("first words")).toBe(1);
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: ["NEW"], active: 0 });
  expect(posts("session").at(-1)).toEqual({ type: "session", id: "NEW", incarnation: "I1" });
});

it("New Conversation empties the active tab only, and unbinds", async () => {
  nav.conversation("A", "old words");
  await open({ sessions: ["B", "A"], active: 1 });
  await fromHost({ type: "newSession" });
  expect(times("old words")).toBe(0);
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: ["B", null], active: 1 });
  expect(posts("session").at(-1)).toEqual({ type: "session", id: null });
});

it("takes the conversation up again after a restart, with nothing doubled and new messages shown", async () => {
  nav.conversation("A", "before the restart");
  await open({ sessions: ["A"], active: 0 });
  // Live-only events take numbers the restarted server gives again.
  await act(async () => nav.emit("A", "context.updated", {}, 40));
  await settle();
  nav.kill();
  await fromHost({ type: "restarted" });
  expect(creations()).toEqual([{ workspace: "/work", resume: "A" }, { workspace: "/work", resume: "A" }]);
  expect(posts("session").at(-1)).toEqual({ type: "session", id: "A", incarnation: "I2" });
  await write("after the restart");
  expect(said("before the restart")).toBe(1);
  expect(said("after the restart")).toBe(1);
});

it("does not resume a read-only conversation", async () => {
  nav.conversation("A", "archived", { readOnly: true });
  await open({ sessions: ["A"], active: 0 });
  expect(times("archived")).toBe(1);
  expect(creations()).toEqual([]);
});

it("leaves the keyboard where it is when a permission card arrives", async () => {
  nav.conversation("A", "run it");
  await open({ sessions: ["A"], active: 0 });
  await act(async () => nav.emit("A", "permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "build", reason: "why", scope: { kind: "command", value: "ls" } }));
  await settle();
  expect(page.textContent).toContain("Allow once");
  expect(document.activeElement).toBe(document.body);
});

it("turns no bypass on: the confirmation is not here yet", async () => {
  nav.conversation("A", "hi");
  await open({ sessions: ["A"], active: 0 });
  await write("/bypass on");
  expect(nav.calls.filter((c) => /bypass|commands/.test(c.path) && c.method === "POST")).toEqual([]);
  expect(page.textContent).toContain("Bypass cannot be turned on from this panel yet.");
});

it("says why when nav cannot be reached, and asks to open a folder without one", async () => {
  vi.stubGlobal("fetch", async () => { throw new Error("WithNav's language server is not running"); });
  await open();
  expect(page.querySelector('[role="status"].error')!.textContent).toContain("language server is not running");
  act(() => root!.unmount());
  document.body.innerHTML = "";
  host.posted.length = 0;
  await open(undefined, null);
  expect(page.querySelector("textarea")!.disabled || page.textContent!.includes("Open a folder")).toBe(true);
});

it("takes the conversation up again after a brief error following a restart, and nav answers", async () => {
  nav.conversation("A", "before the restart");
  await open({ sessions: ["A"], active: 0 });
  nav.kill();
  // The panel's own read and the one that reopens the conversation both fail.
  nav.busy.reads = 2;
  await fromHost({ type: "restarted" });
  await act(async () => new Promise((resolve) => setTimeout(resolve, 900)));
  await settle();
  expect(creations()).toEqual([{ workspace: "/work", resume: "A" }, { workspace: "/work", resume: "A" }]);
  await write("still there?");
  expect(times("Nav answers: still there?")).toBe(1);
  expect(said("before the restart")).toBe(1);
  expect(page.querySelector(".composer-error")?.textContent ?? "").toBe("");
});

it("starts a New Conversation with nothing of the previous one's draft or attachments", async () => {
  nav.conversation("A", "hi");
  await open({ sessions: ["A"], active: 0 });
  const area = () => page.querySelector("textarea")!;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area(), "half written");
    area().dispatchEvent(new Event("input", { bubbles: true }));
  });
  const input = page.querySelector<HTMLInputElement>('input[type="file"]')!;
  Object.defineProperty(input, "files", { value: [new File(["x"], "a.png", { type: "image/png" })], configurable: true });
  await act(async () => void input.dispatchEvent(new Event("change", { bubbles: true })));
  expect(page.querySelectorAll(".pending-images li")).toHaveLength(1);
  await fromHost({ type: "newSession" });
  expect(area().value).toBe("");
  expect(page.querySelectorAll(".pending-images li")).toHaveLength(0);
});

it("/new plan leaves the previous conversation's agent alone and gives the new one to plan", async () => {
  nav.conversation("A", "hi");
  await open({ sessions: ["A"], active: 0 });
  await write("/new plan");
  await write("go");
  expect(nav.calls.filter((c) => c.path.endsWith("/commands") && c.method === "POST")).toEqual([]);
  expect(creations().at(-1)).toEqual({ workspace: "/work", editor: true, agent: "plan" });
});

/** Holds the answer to every creation until the returned function is called. */
function holdCreations() {
  let release!: () => void;
  const held = new Promise<void>((resolve) => (release = resolve));
  vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const response = await nav.fetch(input, init);
    if (String(input) === "/v1/sessions" && init.method === "POST") await held;
    return response;
  });
  return async () => {
    await act(async () => release());
    await settle();
  };
}

it("a creation that answers after New Conversation does not take the screen back", async () => {
  const release = holdCreations();
  await open();
  await write("first words");
  await fromHost({ type: "newSession" });
  await release();
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: [null], active: 0 });
  expect(said("first words")).toBe(0);
});
