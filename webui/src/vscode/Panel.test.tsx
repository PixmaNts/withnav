// @vitest-environment jsdom
// The panel as the extension host drives it, over a fake nav.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const host = vi.hoisted(() => {
  const posted: any[] = [];
  const kept: { state?: unknown } = {};
  (globalThis as any).acquireVsCodeApi = () => ({
    postMessage: (message: unknown) => posted.push(message),
    getState: () => kept.state,
    setState: (state: unknown) => (kept.state = state),
  });
  return { posted, kept };
});

const { Panel } = await import("./Panel");

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

interface Session {
  stopped: boolean;
  readOnly?: boolean;
  incarnation: string;
  events: { seq: number; kind: string; payload: unknown }[];
  streams: Set<ReadableStreamDefaultController<Uint8Array>>;
  /** What only the list tells. */
  row: Record<string, unknown>;
  bypass?: boolean;
  /** What only the summary tells. */
  summary?: Record<string, unknown>;
}

const frame = (event: Session["events"][number]) => new TextEncoder().encode(`id: ${event.seq}\ndata: ${JSON.stringify(event)}\n\n`);

/** A nav that stores the durable events: `context.updated` takes a number and is not kept. */
function fakeNav() {
  const calls: { method: string; path: string; body?: any }[] = [];
  const sessions = new Map<string, Session>();
  let incarnations = 0;
  /** Summary reads still to answer with a 503. */
  const busy = { reads: 0 };
  const refusals: { remove?: string; bypass?: string } = {};
  /** What the catalogues list, and how a server command is answered. */
  const catalog: { agents: unknown[]; models: unknown[]; context?: unknown; stale?: boolean; command: (id: string, name: string, args: string) => Response | Promise<Response> } = {
    agents: [], models: [], command: () => json({ operation_id: "op", ok: true }),
  };
  const conversation = (id: string, said?: string, over: Partial<Session> = {}) => {
    const events = said ? [{ seq: 1, kind: "message.received", payload: { source: "user:http", content: said } }] : [];
    sessions.set(id, { stopped: true, incarnation: "none", events, streams: new Set(), row: {}, ...over });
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
      // As nav: a resumed conversation starts with bypass off, and says so in its history.
      if (body.resume) {
        sessions.get(target)!.bypass = false;
        emit(target, "session.bypass", { enabled: false, by: "system:resume" });
      }
      return json({ session_id: target, actor_state: "idle" });
    }
    if (url.pathname === "/v1/sessions") return json({ sessions: [...sessions].map(([id, session], at) => ({
      id, title: `Title ${id}`, created_at: "2026-12-30T10:00:00Z", updated_at: `2026-12-30T10:0${at}:00Z`, message_count: 2,
      agent: "build", model: "gateway/vendor/m-one", variant: null, live: !session.stopped, read_only: !!session.readOnly,
      resume_disabled_reason: null, ...session.row,
    })) });
    // As nav: the permission requests the sessions wait on, whatever client looks at them.
    if (url.pathname === "/v1/waiting") {
      return json({ waiting: [...sessions].flatMap(([id, session]) => {
        const open = session.events.filter((e) => e.kind === "permission.requested" && !session.events.some((r) => r.kind === "permission.resolved" && (r.payload as any).request_id === (e.payload as any).request_id));
        return open.map((e) => ({ session_id: id, workspace: "/work", turn_id: "T", request_id: (e.payload as any).request_id, tool: "bash", summary: "ls" }));
      }) });
    }
    if (url.pathname === "/v1/models") return json({ models: catalog.models, default_agent: "build" });
    if (url.pathname === "/v1/agents") return json({ agents: catalog.agents, default_agent: "build" });
    if (url.pathname === "/v1/commands") return json({ commands: [] });
    const session = sessions.get(id!);
    if (!session) return json({ error: "unknown session" }, 404);
    if (!rest && busy.reads > 0) {
      busy.reads--;
      return json({ error: "starting" }, 503);
    }
    if (!rest && method === "DELETE") {
      if (refusals.remove) return json({ error: refusals.remove }, 409);
      sessions.delete(id!);
      return new Response(null, { status: 204 });
    }
    if (rest === "commands") return catalog.command(id!, body.name, body.arguments);
    if (rest === "secrets") return method === "DELETE" ? new Response(null, { status: 204 }) : json({ secrets: [{ name: "KEY", last4: "beef", scope: "session", expires_at: null, use_count: 1 }] });
    if (rest === "permissions") return catalog.stale ? json({ error: "gone", reason: "permission_stale" }, 409) : json({ accepted: true });
    if (rest === "children" || rest === "stop") return json({ accepted: true, actor_state: "idle" });
    if (rest === "bypass") {
      if (refusals.bypass) return json({ error: refusals.bypass }, 409);
      session.bypass = body.enabled;
      emit(id!, "session.bypass", { enabled: body.enabled, by: "user:http" });
      return json({ enabled: body.enabled, changed: true, bypass_seq: session.events.at(-1)!.seq });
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
    // As nav: the bytes decide, whatever the name says.
    if (rest === "attachments") return json({ error: "not an image" }, 415);
    if (rest === "messages") {
      const said = body.content[0].text;
      emit(id!, "message.received", { source: "user:http", content: said });
      const turn = `T${session.events.length}`;
      emit(id!, "turn.start", { turn_id: turn, agent: "build" });
      emit(id!, "llm.response", { turn_id: turn, step_id: `${turn}-1`, message: { text: `Nav answers: ${said}` } });
      emit(id!, "turn.end", { turn_id: turn, outcome: "completed" });
      return json({ accepted: true, actor_state: "running" });
    }
    if (rest === "context") return catalog.context ? json(catalog.context) : json({ error: "no" }, 404);
    return json({ session_id: id, actor_state: session.stopped ? "stopped" : "idle", workspace: "/work", agent: "build", model: "m", incarnation: session.stopped ? null : session.incarnation, current_seq: 0, read_only: !!session.readOnly, bypass: !!session.bypass, bypass_seq: session.events.findLast((e) => e.kind === "session.bypass")?.seq ?? 0, ...session.summary });
  };
  return { fetch, calls, conversation, emit, kill, sessions, busy, refusals, catalog, json };
}

let nav: ReturnType<typeof fakeNav>;
let root: Root | null = null;
let page: HTMLElement;

const width = (wide: boolean) => vi.stubGlobal("matchMedia", () => ({ matches: wide, addEventListener() {}, removeEventListener() {} }));

beforeEach(() => {
  nav = fakeNav();
  vi.stubGlobal("fetch", nav.fetch);
  host.posted.length = 0;
  host.kept.state = undefined;
  // The side bar is narrow; jsdom says it is 1024 px wide.
  width(false);
  Element.prototype.scrollIntoView = () => {};
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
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
/** `asked`: what the palette asked of the panel before it was there, sent right behind `init`. */
async function open(tabs?: unknown, workspace: string | null = "/work", asked: unknown[] = []) {
  page = document.body.appendChild(document.createElement("div"));
  root = createRoot(page);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  act(() => root!.render(<QueryClientProvider client={client}><Panel /></QueryClientProvider>));
  expect(host.posted).toEqual([{ type: "ready" }]);
  act(() => {
    for (const data of [{ type: "init", workspace, tabs }, ...asked]) window.dispatchEvent(new MessageEvent("message", { data }));
  });
  await settle();
}
/** The conversation on screen, among those kept mounted. */
const shown = () => page.querySelector<HTMLElement>(".vsc-tab[data-shown]")!;
const prompt = () => shown().querySelector("textarea")!;
function type(area: HTMLInputElement | HTMLTextAreaElement, text: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(area), "value")!.set!.call(area, text);
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const click = async (element: Element | null | undefined) => {
  await act(async () => void (element as HTMLElement).click());
  await settle();
};
const button = (name: string, within: Element = page) =>
  [...within.querySelectorAll("button")].find((b) => b.getAttribute("aria-label") === name || b.textContent === name);
async function write(text: string) {
  const area = prompt();
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, text);
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => [...shown().querySelectorAll("button")].find((b) => b.textContent?.includes("Send"))!.click());
  await settle();
}
const creations = () => nav.calls.filter((c) => c.method === "POST" && c.path === "/v1/sessions").map((c) => c.body);
const posts = (type: string) => host.posted.filter((m) => m.type === type);
const times = (text: string) => shown().querySelector(".transcript")!.textContent!.split(text).length - 1;
/** How many of the Captain's own messages say `text`. */
const said = (text: string) => [...shown().querySelectorAll(".msg-captain")].filter((message) => message.textContent!.includes(text)).length;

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

it("says why when nav cannot be reached, and asks to open a folder without one", async () => {
  vi.stubGlobal("fetch", async () => { throw new Error("WithNav's language server is not running"); });
  await open();
  expect(page.querySelector('[role="status"].error')!.textContent).toContain("language server is not running");
  act(() => root!.unmount());
  document.body.innerHTML = "";
  host.posted.length = 0;
  await open(undefined, null);
  expect(prompt().disabled || page.textContent!.includes("Open a folder")).toBe(true);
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
  expect(shown().querySelector(".composer-error")?.textContent ?? "").toBe("");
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
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: ["NEW", null], active: 1 });
  expect(said("first words")).toBe(0);
  // Another tab on screen gives nothing up: the message went out.
  expect(sent()).toHaveLength(1);
});

const sent = () => nav.calls.filter((c) => c.path.endsWith("/messages"));

it("does not send the first message of a tab closed while its conversation is created", async () => {
  const release = holdCreations();
  await open();
  await write("first words");
  await click(button("Close New session"));
  await release();
  expect(sent()).toEqual([]);
});

it("does not send the first message of a tab started anew while its conversation is created", async () => {
  const release = holdCreations();
  await open();
  await write("first words");
  // The Send button waits for the message on its way; Enter still takes a command of the screen's own:
  // once to complete it, once to run it.
  type(prompt(), "/new");
  for (let i = 0; i < 2; i++) await act(async () => void prompt().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })));
  await release();
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: [null], active: 0 });
  expect(sent()).toEqual([]);
});

/** The tabs of the strip, by their titles. */
const strip = () => [...page.querySelectorAll(".vsc-tabs [data-tab]")];
const titles = () => strip().map((tab) => tab.textContent);
const tab = (title: string) => strip().find((t) => t.textContent === title)!;
async function attach(name: string, kind = "image/png") {
  const input = shown().querySelector<HTMLInputElement>('input[type="file"]')!;
  Object.defineProperty(input, "files", { value: [new File(["x"], name, { type: kind })], configurable: true });
  await act(async () => void input.dispatchEvent(new Event("change", { bubbles: true })));
}
const images = () => shown().querySelectorAll(".pending-images li").length;

it("keeps each tab's draft and attachment, gives the one on screen the cursor, and only it is announced", async () => {
  nav.conversation("A", "words of A");
  nav.conversation("B", "words of B");
  await open({ sessions: ["A", "B"], active: 0 });
  expect(titles()).toEqual(["Title A", "Title B"]);
  // Both are live, only the one on screen is the editor's.
  expect(creations()).toEqual([{ workspace: "/work", resume: "A" }, { workspace: "/work", resume: "B" }]);
  expect(posts("session").map((m) => m.id)).toEqual(expect.arrayContaining(["A"]));
  expect(posts("session").map((m) => m.id)).not.toContain("B");
  type(prompt(), "half written");
  await attach("a.png");
  await click(tab("Title B"));
  expect([prompt().value, images(), times("words of B")]).toEqual(["", 0, 1]);
  expect(document.activeElement).toBe(prompt());
  expect(posts("session").at(-1)).toMatchObject({ id: "B" });
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: ["A", "B"], active: 1 });
  await click(tab("Title A"));
  expect([prompt().value, images()]).toEqual(["half written", 1]);
});

it("+ opens an empty tab and unbinds, /new starts the same tab anew", async () => {
  nav.conversation("A", "old words");
  await open({ sessions: ["A"], active: 0 });
  type(prompt(), "half written");
  await attach("a.png");
  await fromHost({ type: "newSession" });
  expect([prompt().value, images(), times("old words")]).toEqual(["", 0, 0]);
  expect(titles()).toEqual(["Title A", "New session"]);
  expect(posts("session").at(-1)).toEqual({ type: "session", id: null });
  await click(tab("Title A"));
  expect(prompt().value).toBe("half written");
  // A command goes without files.
  await click(shown().querySelector(".chip-x"));
  await write("/new");
  expect([prompt().value, times("old words")]).toEqual(["", 0]);
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: [null, null], active: 0 });
});

it("closes a tab by its cross, a middle click and Delete, and leaves one empty tab", async () => {
  for (const id of ["A", "B", "C"]) nav.conversation(id, id);
  await open({ sessions: ["A", "B", "C"], active: 1 });
  await click(button("Close Title B"));
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: ["A", "C"], active: 1 });
  await act(async () => void tab("Title A").dispatchEvent(new MouseEvent("auxclick", { bubbles: true, button: 1 })));
  await settle();
  expect(titles()).toEqual(["Title C"]);
  await act(async () => void tab("Title C").dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Delete" })));
  await settle();
  expect(titles()).toEqual(["New session"]);
  expect(posts("tabs").at(-1).tabs).toEqual({ sessions: [null], active: 0 });
  expect(posts("session").at(-1)).toEqual({ type: "session", id: null });
});

it("shows how many messages the conversation on screen has", async () => {
  nav.conversation("A", "hi", { row: { message_count: 12 } });
  await open({ sessions: ["A"], active: 0 });
  expect(page.querySelector(".vsc-strip")!.textContent).toContain("12 msgs");
});

const count = (path: string) => nav.calls.filter((c) => c.method === "GET" && c.path === path).length;
/** What the page asks for whatever the number of tabs. The commands are not among them: each stream that goes live reads them, for the MCP prompts. */
const PAGE_READS = ["/v1/models", "/v1/sessions"];

it("after a restart takes each tab up once and asks the page's reads again once", async () => {
  for (const id of ["A", "B", "C"]) nav.conversation(id, `words of ${id}`);
  await open({ sessions: ["A", "B", "C"], active: 0 });
  const before = PAGE_READS.map(count);
  nav.kill();
  await fromHost({ type: "restarted" });
  expect(creations().map((c) => c.resume)).toEqual(["A", "B", "C", "A", "B", "C"]);
  expect(PAGE_READS.map(count)).toEqual(before.map((n) => n + 1));
  for (const id of ["A", "B", "C"]) {
    await click(tab(`Title ${id}`));
    await write(`again in ${id}`);
    expect([times(`words of ${id}`), times(`Nav answers: again in ${id}`)]).toEqual([1, 1]);
  }
});

it("after two restarts close together every tab can still be written in, with nothing doubled", async () => {
  for (const id of ["A", "B"]) nav.conversation(id, `words of ${id}`);
  await open({ sessions: ["A", "B"], active: 0 });
  for (let i = 0; i < 2; i++) {
    nav.kill();
    act(() => void window.dispatchEvent(new MessageEvent("message", { data: { type: "restarted" } })));
    await act(async () => new Promise((resolve) => setTimeout(resolve, 5)));
  }
  await settle();
  expect(titles()).toEqual(["Title A", "Title B"]);
  for (const id of ["A", "B"]) {
    await click(tab(`Title ${id}`));
    await write(`again in ${id}`);
    expect([times(`words of ${id}`), times(`Nav answers: again in ${id}`)]).toEqual([1, 1]);
    expect(shown().querySelector(".composer-error")?.textContent ?? "").toBe("");
  }
});

/** The mark of a hidden tab, in words. */
const mark = (title: string) => tab(title).querySelector('[role="img"]')?.getAttribute("aria-label") ?? "none";
const emit = async (kind: string, payload: unknown) => {
  await act(async () => nav.emit("B", kind, payload));
  await settle();
};
async function hiddenTab() {
  nav.conversation("A", "a");
  nav.conversation("B", "b");
  await open({ sessions: ["A", "B"], active: 0 });
  expect(mark("Title B")).toBe("Done");
  await emit("turn.start", { turn_id: "T", agent: "build" });
}

it("marks a hidden tab running, then done", async () => {
  await hiddenTab();
  expect(mark("Title B")).toBe("Running");
  await emit("turn.end", { turn_id: "T", outcome: "completed" });
  expect(mark("Title B")).toBe("Done");
});

it("marks a hidden tab in error until the next turn", async () => {
  await hiddenTab();
  await emit("turn.end", { turn_id: "T", outcome: "error", error: { message: "no model" } });
  expect(mark("Title B")).toBe("Error");
  await emit("message.received", { source: "user:http", content: "again" });
  await emit("turn.start", { turn_id: "U", agent: "build" });
  expect(mark("Title B")).toBe("Running");
});

it("does not mark a tab in error for a file it or nav refuses", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await attach("notes.pdf", "application/pdf");
  await settle();
  expect(shown().querySelector(".composer-error")!.textContent).toContain("notes.pdf");
  expect(mark("Title A")).toBe("Done");
  await attach("fake.png");
  await write("look");
  expect(shown().querySelector(".composer-error")!.textContent).toBe("fake.png: not an image");
  expect(mark("Title A")).toBe("Done");
});

it("marks a hidden tab waiting for an authorisation, though the turn counts as running", async () => {
  await hiddenTab();
  await emit("permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "build", reason: "why", scope: { kind: "command", value: "ls" } });
  expect(mark("Title B")).toBe("Waiting for you");
  await emit("permission.resolved", { request_id: "R", resolution: "allow_once", approved_by: "captain" });
  expect(mark("Title B")).toBe("Running");
});

it("marks a hidden tab waiting for an answer to a question", async () => {
  await hiddenTab();
  await emit("agent.yield", { turn_id: "T", question: "Which one?", question_call_id: "q", choices: { multiple: false, options: [{ id: "a", label: "A" }] } });
  await emit("turn.end", { turn_id: "T", outcome: "yielded" });
  expect(mark("Title B")).toBe("Waiting for you");
  await emit("message.received", { source: "user:http", content: "A" });
  await emit("turn.start", { turn_id: "U", agent: "build" });
  await emit("turn.end", { turn_id: "U", outcome: "completed" });
  expect(mark("Title B")).toBe("Done");
});

it("marks a hidden tab waiting for a secret", async () => {
  await hiddenTab();
  await emit("agent.yield", { turn_id: "T", question: "A key?", question_call_id: "s", kind: "secret", details: { name: "KEY", label: "Key", reason: "to call" } });
  await emit("turn.end", { turn_id: "T", outcome: "yielded" });
  expect(mark("Title B")).toBe("Waiting for you");
});

it("marks a hidden tab waiting on a paused turn", async () => {
  await hiddenTab();
  await emit("agent.yield", { turn_id: "T", question: "step budget exhausted", kind: "budget", details: { limit: 3 } });
  await emit("turn.end", { turn_id: "T", outcome: "yielded" });
  expect(mark("Title B")).toBe("Waiting for you");
  await emit("turn.start", { turn_id: "U", agent: "build" });
  expect(mark("Title B")).toBe("Running");
});

const list = () => page.querySelector<HTMLElement>(".vsc-list")!;
const rows = () => [...list().querySelectorAll<HTMLButtonElement>(".sess:not(.child)")];
const rowTitles = () => rows().map((row) => row.querySelector(".title")!.textContent);
const search = () => list().querySelector("input")!;
const key = async (element: Element, name: string) => {
  await act(async () => void element.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key: name })));
  await settle();
};
const toggleList = () => fromHost({ type: "showSessions" });
/** Three conversations: only the first is in a tab; the last one, the newest, has a failed subagent. */
async function listed() {
  nav.conversation("A", "words of A");
  nav.conversation("B", "words of B");
  nav.conversation("C", "words of C", { row: { title: "Fix the basket" } });
  nav.conversation("K", undefined, { row: { parent_session_id: "C", child_status: "failed" } });
  await open({ sessions: ["A"], active: 0 });
  await toggleList();
}

it("lists the conversations with their agent and model, and searches them by title or id", async () => {
  await listed();
  expect(document.activeElement).toBe(search());
  expect(rowTitles()).toEqual(["Fix the basket", "Title B", "Title A"]);
  expect(rows()[1]!.textContent).toContain("2 msgs · build · m-one");
  type(search(), "basket");
  expect(rowTitles()).toEqual(["Fix the basket"]);
  type(search(), "b");
  expect(rowTitles()).toEqual(["Fix the basket", "Title B"]);
  type(search(), "title a");
  expect(rowTitles()).toEqual(["Title A"]);
});

it("is walked with the arrows and opened with Enter, a conversation already in a tab showing its tab", async () => {
  await listed();
  await key(search(), "ArrowDown");
  expect(document.activeElement).toBe(rows()[0]);
  await key(rows()[0]!, "ArrowDown");
  expect(document.activeElement).toBe(rows()[1]);
  await key(rows()[1]!, "ArrowUp");
  await key(rows()[0]!, "ArrowUp");
  expect(document.activeElement).toBe(search());
  await key(search(), "Enter");
  expect([list(), titles(), times("words of C")]).toEqual([null, ["Title A", "Fix the basket"], 1]);
  await toggleList();
  await click(rows().find((row) => row.textContent!.includes("Title A")));
  expect(titles()).toEqual(["Title A", "Fix the basket"]);
  expect(times("words of A")).toBe(1);
});

it("filters the list and puts the conversations waiting for the Captain first", async () => {
  await listed();
  await key(search(), "Enter");
  await act(async () => nav.emit("C", "permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "build", reason: "why", scope: { kind: "command", value: "ls" } }));
  await click(tab("Title A"));
  await toggleList();
  const filters = () => [...list().querySelectorAll("[aria-pressed]")].map((chip) => chip.textContent);
  const pick = (label: string) => click([...list().querySelectorAll("[aria-pressed]")].find((chip) => chip.textContent!.startsWith(label)));
  // A is open and idle, B is not live, C is in a tab and waits.
  expect(filters()).toEqual(["All 3", "Active 0", "Waiting for you 1", "Errors 1"]);
  expect(rowTitles()).toEqual(["Fix the basket", "Title B", "Title A"]);
  nav.sessions.get("B")!.row.live = true;
  await toggleList();
  await toggleList();
  expect(filters()[1]).toBe("Active 1");
  await pick("Active");
  expect(rowTitles()).toEqual(["Title B"]);
  await pick("Waiting");
  expect(rowTitles()).toEqual(["Fix the basket"]);
  expect(rows()[0]!.querySelector('[role="img"]')!.getAttribute("aria-label")).toBe("Waiting for you");
  await pick("Errors");
  expect(rowTitles()).toEqual(["Fix the basket"]);
});

it("is a column in a wide panel, hidden and brought back by ☰, and keeps that choice", async () => {
  width(true);
  nav.conversation("A", "hi");
  await open({ sessions: ["A"], active: 0 });
  expect(rowTitles()).toEqual(["Title A"]);
  // Shown by a load, it takes no keyboard.
  expect(document.activeElement).toBe(document.body);
  await toggleList();
  expect(list()).toBeNull();
  act(() => root!.unmount());
  document.body.innerHTML = "";
  host.posted.length = 0;
  await open({ sessions: ["A"], active: 0 });
  expect(list()).toBeNull();
  await toggleList();
  expect(rowTitles()).toEqual(["Title A"]);
});

it("asks before deleting, says how many subagents go, and closes the conversation's tab once accepted", async () => {
  await listed();
  await key(search(), "Enter");
  await toggleList();
  const dialog = () => page.querySelector('[role="alertdialog"]')!;
  const remove = () => click(list().querySelector('[aria-label="Delete session Fix the basket"]'));
  nav.refusals.remove = "busy";
  await remove();
  expect(dialog().textContent).toContain("and its 1 subagent session?");
  await click(button("Delete session", dialog()));
  expect(dialog().textContent).toContain("The server refused");
  expect(titles()).toEqual(["Title A", "Fix the basket"]);
  await click(button("Cancel", dialog()));
  expect(nav.calls.filter((c) => c.method === "DELETE")).toHaveLength(1);
  nav.refusals.remove = undefined;
  await remove();
  await click(button("Delete session", dialog()));
  expect(dialog()).toBeNull();
  expect(titles()).toEqual(["Title A"]);
  expect(rowTitles()).toEqual(["Title B", "Title A"]);
});

it("deletes from the palette the conversation the Captain picks", async () => {
  nav.conversation("A", "a");
  nav.conversation("B", "b");
  await open({ sessions: ["A"], active: 0 });
  await fromHost({ type: "deleteConversation" });
  await click([...page.querySelectorAll('.palette [role="option"]')].find((o) => o.textContent!.includes("Title A")));
  expect(document.activeElement?.textContent).toBe("Cancel");
  await click(button("Delete session", page.querySelector('[role="alertdialog"]')!));
  expect(nav.calls.filter((c) => c.method === "DELETE").map((c) => c.path)).toEqual(["/v1/sessions/A"]);
  expect(titles()).toEqual(["New session"]);
});

const strips = () => page.querySelector(".vsc-strip")!;
const shield = () => button("Safe mode", strips()) ?? button("Bypass active", strips());
const asking = () => shown().querySelector('[role="alertdialog"]');
const answer = (name: string) => click(button(name, asking()!));
const bypasses = () => nav.calls.filter((c) => c.method === "POST" && c.path.endsWith("/bypass")).map((c) => `${c.path.split("/")[3]} ${c.body.enabled}`);

it("asks before the first bypass of a run, wherever it comes from, and changes the tab on screen only", async () => {
  nav.conversation("A", "a");
  nav.conversation("B", "b");
  await open({ sessions: ["A", "B"], active: 0 });
  for (const ask of [() => click(shield()), () => fromHost({ type: "toggleBypass" }), () => write("/bypass on")]) {
    await ask();
    expect(asking()!.textContent).toContain("Bypass ordinary permission prompts; protected requests still ask");
    expect(document.activeElement?.textContent).toBe("Cancel");
    await answer("Cancel");
    expect(asking()).toBeNull();
  }
  expect(bypasses()).toEqual([]);
  await click(shield());
  await answer("Enable bypass");
  expect(bypasses()).toEqual(["A true"]);
  expect(shield()!.getAttribute("aria-label")).toBe("Bypass active");
  await click(tab("Title B"));
  expect(shield()!.getAttribute("aria-label")).toBe("Safe mode");
  // Turning off asks nothing, nor does turning it on again in the same run.
  await click(tab("Title A"));
  await write("/bypass off");
  await write("/bypass on");
  expect(asking()).toBeNull();
  expect(bypasses()).toEqual(["A true", "A false", "A true"]);
});

it("asks again for the bypass once nav has restarted", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await click(shield());
  await answer("Enable bypass");
  nav.kill();
  await fromHost({ type: "restarted" });
  expect(shield()!.getAttribute("aria-label")).toBe("Safe mode");
  await fromHost({ type: "toggleBypass" });
  expect(asking()).not.toBeNull();
});

it("says in the strip that the conversation on screen is in YOLO or lacks its permission rules", async () => {
  nav.conversation("A", "a", { summary: { yolo: true } });
  nav.conversation("B", "b", { summary: { permissions_unavailable: "database open error" } });
  await open({ sessions: ["A", "B"], active: 0 });
  expect(strips().textContent).toContain("YOLO");
  expect(strips().textContent).not.toContain("Permission rules unavailable");
  await click(tab("Title B"));
  expect(strips().textContent).not.toContain("YOLO");
  expect(strips().textContent).toContain("Permission rules unavailable");
});

it("marks a hidden tab done once its question is withdrawn with the cancelled turn", async () => {
  for (const [question_call_id, extra] of [["q", { choices: { multiple: false, options: [{ id: "a", label: "A" }] } }], ["s", { kind: "secret", details: { name: "KEY", label: "Key", reason: "to call" } }]] as const) {
    await hiddenTab();
    await emit("agent.yield", { turn_id: "T", question: "Which one?", question_call_id, ...extra });
    await emit("turn.end", { turn_id: "T", outcome: "yielded" });
    expect(mark("Title B")).toBe("Waiting for you");
    // As nav ends a cancelled turn that waited: no answer, no resolution, only this.
    await emit("agent.state", { actor_id: "agent:main", from: "yielded", to: "idle", reason: "cancelled" });
    expect(mark("Title B")).toBe("Done");
    act(() => root!.unmount());
    document.body.innerHTML = "";
    host.posted.length = 0;
  }
});

it("no longer asks for an answer on the card of a question or a secret withdrawn with the cancelled turn", async () => {
  await hiddenTab();
  await emit("agent.yield", { turn_id: "T", question: "Which one?", question_call_id: "q", choices: { multiple: false, allow_custom: true, options: [{ label: "A" }] } });
  await emit("agent.yield", { turn_id: "T", question: "A key?", question_call_id: "s", kind: "secret", details: { name: "KEY", label: "Key", reason: "to call" } });
  await emit("turn.end", { turn_id: "T", outcome: "yielded" });
  await emit("agent.state", { actor_id: "agent:main", from: "yielded", to: "idle", reason: "cancelled" });
  await click(tab("Title B"));
  expect(shown().querySelector<HTMLButtonElement>(".question-option")!.disabled).toBe(true);
  expect(shown().querySelector(".question-custom")).toBeNull();
  expect(shown().querySelector('input[type="password"]')).toBeNull();
  expect(button("Provide anyway", shown())).toBeUndefined();
  expect(times("Cancelled: the turn stopped before an answer.")).toBe(2);
  // What the Captain writes next answers nothing that was withdrawn.
  await write("never mind");
  expect(times("Cancelled: the turn stopped before an answer.")).toBe(2);
  expect(button("Provide anyway", shown())).toBeUndefined();
});

it("keeps a conversation waiting for an authorisation in that filter once its tab is closed", async () => {
  await listed();
  await key(search(), "Enter");
  await act(async () => nav.emit("C", "permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "build", reason: "why", scope: { kind: "command", value: "ls" } }));
  await click(button("Close Fix the basket"));
  await toggleList();
  await click([...list().querySelectorAll("[aria-pressed]")].find((chip) => chip.textContent!.startsWith("Waiting")));
  expect(rowTitles()).toEqual(["Fix the basket"]);
});

it("names the model of a subagent's row", async () => {
  await listed();
  expect(list().querySelector(".sess.child")!.textContent).toContain("m-one");
});

it("keeps the tab on screen in view when the strip narrows", async () => {
  let narrowed = () => {};
  vi.stubGlobal("ResizeObserver", class {
    constructor(private run: () => void) {}
    observe(box: Element) { if (box.classList.contains("vsc-tabs")) narrowed = this.run; }
    disconnect() {}
  });
  const seen: string[] = [];
  Element.prototype.scrollIntoView = function (this: Element) {
    if (this.classList.contains("vsc-tabitem")) seen.push(this.textContent!);
  };
  for (const id of ["A", "B"]) nav.conversation(id, id);
  await open({ sessions: ["A", "B"], active: 1 });
  seen.length = 0;
  act(() => narrowed());
  expect(seen).toEqual(["Title B"]);
});

it("brings the tab on screen into the strip's view", async () => {
  const seen: string[] = [];
  Element.prototype.scrollIntoView = function (this: Element) {
    if (this.classList.contains("vsc-tabitem")) seen.push(this.textContent!);
  };
  for (const id of ["A", "B"]) nav.conversation(id, id);
  await open({ sessions: ["A", "B"], active: 1 });
  expect(seen.at(-1)).toBe("Title B");
  await click(tab("Title A"));
  expect(seen.at(-1)).toBe("Title A");
  await fromHost({ type: "newSession" });
  expect(seen.at(-1)).toBe("New session");
});

const BLOCK = "<editor-context>\nfocused: src/a.py (python) line 9, column 1\nselection: lines 9-14\n```python\nx = 1\n```\nopen files (2): src/a.py, src/main.py\n</editor-context>";
/** The text of each message that reached nav. */
const texts = () => sent().map((c) => c.body.content[0].text);
const attachBox = () => shown().querySelector<HTMLInputElement>(".vsc-context input");

it("sends what the editor shows with a message while the box is ticked, and remembers the box", async () => {
  await open();
  await fromHost({ type: "editor", block: BLOCK });
  expect(shown().querySelector(".vsc-context")!.textContent).toBe("src/a.py:9-14 selected");
  await write("explain this");
  expect(texts()).toEqual([`explain this\n\n${BLOCK}`]);
  expect(shown().querySelector(".msg-captain")!.textContent).toContain("src/a.py:9-14 selected");
  expect(shown().textContent).not.toContain("editor-context");

  await click(attachBox());
  await write("without it");
  expect(texts().at(-1)).toBe("without it");

  act(() => root!.unmount());
  document.body.innerHTML = "";
  host.posted.length = 0;
  await open({ sessions: ["NEW"], active: 0 });
  await fromHost({ type: "editor", block: BLOCK });
  expect(attachBox()!.checked).toBe(false);
});

it("shows no box when no editor is open, and attaches nothing", async () => {
  await open();
  await fromHost({ type: "editor" });
  expect(attachBox()).toBeNull();
  await write("hello");
  expect(texts()).toEqual(["hello"]);
});

it("opens a file from the text, code, a link, a tool line and a wake", async () => {
  nav.conversation("A", "see `src/a.py:6`, ./src/b.py#L3 and [notes](docs/notes.md:2); not https://example.com/x/y.html, e.g. v0.7.1\n\n```\nsrc/fenced.py:2\n```");
  await open({ sessions: ["A"], active: 0 });
  await act(async () => {
    nav.emit("A", "turn.start", { turn_id: "T" });
    nav.emit("A", "tool.pre_call", { tool_call_id: "c", name: "read", args: { path: "src/read.py", offset: 7 } });
    nav.emit("A", "message.received", { source: "nav", content: "Navigator noticed: unused name (0.9) in src/w.py:4" });
  });
  await settle();
  host.posted.length = 0;
  const links = [...shown().querySelectorAll<HTMLButtonElement>(".file-link")];
  expect(links.map((link) => link.title)).toEqual(["Open src/a.py:6", "Open ./src/b.py:3", "Open docs/notes.md:2", "Open src/read.py:7", "Open src/w.py:4"]);
  for (const link of links) await click(link);
  expect(posts("openFile")).toEqual([
    { type: "openFile", path: "src/a.py", line: 6 },
    { type: "openFile", path: "./src/b.py", line: 3 },
    { type: "openFile", path: "docs/notes.md", line: 2 },
    { type: "openFile", path: "src/read.py", line: 7 },
    { type: "openFile", path: "src/w.py", line: 4 },
  ]);
  expect(shown().querySelector("pre button")).toBeNull();
});

it("toggles the bypass asked of a closed panel once its conversation is taken up again", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 }, "/work", [{ type: "toggleBypass", opening: true }]);
  expect(shown().textContent).toContain("Enable bypass");
  expect(shown().querySelector(".composer-error")?.textContent ?? "").toBe("");
});

it("keeps the list shown when a closed wide panel is asked to show it", async () => {
  width(true);
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 }, "/work", [{ type: "showSessions", opening: true }]);
  expect(page.querySelector(".vsc-list")).not.toBeNull();
});

it("sets the text size the setting asks for, and asks the host to open a picture beside", async () => {
  nav.conversation("A", "", { events: [{ seq: 1, kind: "message.received", payload: { source: "user:http", content: "look", images: [{ attachment_id: "att", name: "shot.png" }] } }] });
  await open({ sessions: ["A"], active: 0 });
  await fromHost({ type: "appearance", fontSize: 21 });
  expect(document.documentElement.style.getPropertyValue("--zoom")).toBe("1.5");
  await click(shown().querySelector(".thumb"));
  expect(posts("openImage")).toEqual([{ type: "openImage", attachmentId: "att", name: "shot.png" }]);
});

it("links a root file with its line, nests no button, and survives a link nothing can decode", async () => {
  nav.conversation("A", "[main](main.py:6), [`src/a.py`](src/a.py#L2) and [odd](a%FF.md)");
  await open({ sessions: ["A"], active: 0 });
  expect([...shown().querySelectorAll<HTMLButtonElement>(".file-link")].map((link) => link.title)).toEqual(["Open main.py:6", "Open src/a.py:2", "Open a%FF.md"]);
  expect(shown().querySelector("button button")).toBeNull();
});

const commandsRun = () => nav.calls.filter((c) => c.path.endsWith("/commands") && c.method === "POST").map((c) => `${c.body.name} ${c.body.arguments}`.trim());
const composerError = () => shown().querySelector(".composer-error")?.textContent ?? null;
const palette = () => [...page.querySelectorAll('.palette [role="option"]')];
const press = async (key: string, on: Element = prompt(), more: KeyboardEventInit = {}) => {
  await act(async () => void on.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more })));
  await settle();
};
const agent = (id: string) => ({ id, description: `does ${id}`, mode: "primary", effective: { model: "gw/m-one", variant: null, source: "config" } });
const model = (name: string, variants: string[] = []) => ({ name, gateway: "gw", provider_group: "gw", upstream_id: name, api: "chat", variants, default_variant: null, context_window: 1000 });

it("keeps a refused command in the composer with its reason: syntax, HTTP error, refusal", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await write("/skill");
  expect([prompt().value, composerError()]).toEqual(["/skill", expect.stringContaining("/skill")]);
  nav.catalog.command = () => nav.json({ error: "a tool call is waiting" }, 409);
  await write("/goal ship it");
  expect([prompt().value, composerError()]).toEqual(["/goal ship it", expect.stringContaining("a tool call is waiting")]);
  nav.catalog.command = () => nav.json({ operation_id: "op", ok: false, error: "no such goal" });
  await write("/goal pause");
  expect([prompt().value, composerError()]).toEqual(["/goal pause", "no such goal"]);
  nav.catalog.command = () => nav.json({ operation_id: "op", ok: true });
  await write("/goal resume");
  expect([prompt().value, composerError()]).toEqual(["", null]);
});

it("gives back the text of a skill refused after it was accepted, unless another was written", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  const refuse = async () => {
    await act(async () => nav.emit("A", "command.result", { operation_id: "op", name: "skill", ok: false, error: "no such skill" }));
    await settle();
  };
  await write("/skill gone do it");
  expect(prompt().value).toBe("");
  await refuse();
  expect(prompt().value).toBe("/skill gone do it");
  await write("/skill gone again");
  type(prompt(), "something else");
  await refuse();
  expect(prompt().value).toBe("something else");
});

it("sets the conversation to come before its first message: agent, model, variant and help", async () => {
  Object.assign(nav.catalog, { agents: [agent("build"), agent("plan")], models: [model("gw/m-one"), model("gw/m-two", ["low", "high"])] });
  await open();
  await write("/agent plan");
  await write("/model gw/m-two");
  await write("/variant high");
  expect([prompt().value, composerError()]).toEqual(["", null]);
  await write("/model gw/nope");
  expect([prompt().value, composerError()]).toEqual(["/model gw/nope", expect.stringContaining("gw/nope")]);
  await write("/help");
  expect(palette().map((o) => o.textContent)).toEqual(expect.arrayContaining([expect.stringContaining("/model")]));
  await press("Escape", page.querySelector(".palette input")!);
  await write("go");
  expect(creations()).toEqual([{ workspace: "/work", editor: true, agent: "plan", model: "gw/m-two", variant: "high" }]);
});

it("creates the conversation for a bypass asked before the first message, once confirmed", async () => {
  await open();
  await write("/bypass on");
  await answer("Cancel");
  expect([creations(), prompt().value]).toEqual([[], "/bypass on"]);
  await click(shield());
  await answer("Enable bypass");
  expect(creations()).toEqual([{ workspace: "/work", editor: true }]);
  expect(bypasses()).toEqual(["NEW true"]);
  expect(shield()!.getAttribute("aria-label")).toBe("Bypass active");
});

it("offers the variants the server gives for this conversation, then off and inherit", async () => {
  nav.conversation("A", "a");
  nav.catalog.models = [model("m", ["from-catalogue"])];
  nav.catalog.command = (_id, _name, args) => nav.json({ operation_id: "op", ok: true, data: args ? {} : { variant: null, offered: ["low", "high"] } });
  await open({ sessions: ["A"], active: 0 });
  await write("/variant");
  expect(palette().map((o) => o.querySelector(".lbl")!.textContent)).toEqual(["low", "high", "off", "inherit"]);
  await click(palette().find((o) => o.textContent!.includes("inherit")));
  expect(commandsRun()).toEqual(["variant", "variant inherit"]);
});

it("chooses a variant before the first message without pinning the model or the agent", async () => {
  Object.assign(nav.catalog, { agents: [agent("build")], models: [model("gw/m-one", ["low"])] });
  await open();
  await write("/variant");
  expect(palette().map((o) => o.querySelector(".lbl")!.textContent)).toEqual(["low", "off", "inherit"]);
  await click(palette()[0]);
  await write("go");
  expect(creations()).toEqual([{ workspace: "/work", editor: true, variant: "low" }]);
});

it("sends no variant once inherit is chosen", async () => {
  Object.assign(nav.catalog, { agents: [agent("build")], models: [model("gw/m-one", ["low"])] });
  await open();
  await write("/variant off");
  await write("/variant inherit");
  await write("go");
  expect(creations()).toEqual([{ workspace: "/work", editor: true }]);
});

it("says it is compacting while a message can still be sent, until the result", async () => {
  nav.conversation("A", "a");
  let done!: (response: Response) => void;
  nav.catalog.command = () => new Promise<Response>((resolve) => (done = resolve));
  await open({ sessions: ["A"], active: 0 });
  await write("/compact");
  expect(shown().textContent).toContain("Compacting");
  await write("meanwhile");
  expect(texts()).toEqual(["meanwhile"]);
  await act(async () => done(nav.json({ operation_id: "op", ok: true, data: {} })));
  await settle();
  expect(shown().textContent).not.toContain("Compacting");
});

it("keeps the line of a compaction asked during a turn until its final result, and says a failure", async () => {
  nav.conversation("A", "a");
  nav.catalog.command = (id) => {
    const data = { accepted: true, applies: "after_turn" };
    nav.emit(id, "command.result", { operation_id: "op", name: "compact", ok: true, data });
    return nav.json({ operation_id: "op", ok: true, data });
  };
  await open({ sessions: ["A"], active: 0 });
  await write("/compact");
  expect(shown().textContent).toContain("Compacting");
  await act(async () => nav.emit("A", "turn.end", { turn_id: "T", outcome: "completed" }));
  await settle();
  expect(shown().textContent).toContain("Compacting");
  await act(async () => nav.emit("A", "command.result", { operation_id: "op", name: "compact", ok: false, error: "nothing to compact" }));
  await settle();
  expect(shown().textContent).not.toContain("Compacting");
  expect(shown().textContent).toContain("nothing to compact");
});

it("asks before sending while an authorisation waits, and keeps the text when cancelled", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await act(async () => nav.emit("A", "permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "build", reason: "why", scope: { kind: "command", value: "ls" } }));
  await settle();
  await write("and then this");
  // nav settles the request unrun when a message arrives: the question says so before.
  expect(asking()!.textContent).toContain("Sending cancels the pending authorisation request: its call does not run.");
  await answer("Cancel");
  expect([prompt().value, texts()]).toEqual(["and then this", []]);
  await click(button("Send", shown()) ?? [...shown().querySelectorAll("button")].find((b) => b.textContent!.includes("Send")));
  await answer("Send anyway");
  expect([prompt().value, texts()]).toEqual(["", ["and then this"]]);
});

it("keeps the line breaks of a message, as the screen before did", async () => {
  const sheet = document.body.appendChild(document.createElement("style"));
  sheet.textContent = readFileSync(join(__dirname, "vscode.css"), "utf8");
  await open();
  await write("first line\nsecond line");
  const words = shown().querySelector(".msg-captain .md p")!;
  expect(words.textContent).toBe("first line\nsecond line");
  expect(getComputedStyle(words).whiteSpace).toBe("pre-wrap");
});

it("says on the strip that another conversation waits, and goes to it", async () => {
  nav.conversation("A", "a");
  nav.conversation("B", "b");
  await open({ sessions: ["A", "B"], active: 0 });
  const flag = () => button("1 conversation waiting for you", strips());
  expect(flag()).toBeUndefined();
  await act(async () => nav.emit("B", "permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "build", reason: "why", scope: { kind: "command", value: "ls" } }));
  await settle();
  await click(flag());
  expect(tab("Title B").getAttribute("aria-current")).toBe("page");
  // On screen, its card says it.
  expect(flag()).toBeUndefined();
});

it("says a subagent's waiting authorisation is not answered by a message", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await act(async () => nav.emit("A", "permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "mousse", reason: "why", scope: { kind: "command", value: "ls" }, child_session_id: "K" }));
  await settle();
  await write("meanwhile");
  expect(asking()!.textContent).toContain("A subagent's authorisation still waits for your answer. Sending does not answer it.");
  expect(asking()!.textContent).not.toContain("cancels");
});

it("completes a command from the slash list without running it", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  type(prompt(), "/ne");
  for (const complete of [() => press("Tab"), () => press("Enter"), () => click(shown().querySelector(".slash [role=option]"))]) {
    type(prompt(), "/ne");
    await complete();
    expect(prompt().value).toBe("/new ");
  }
  expect(titles()).toEqual(["Title A"]);
  await press("Enter");
  expect(titles()).toEqual(["New session"]);
});

const paused = async (kind: string, details: unknown) => {
  await act(async () => {
    nav.emit("A", "turn.start", { turn_id: "T", agent: "build" });
    nav.emit("A", "agent.yield", { turn_id: "T", question: "step budget exhausted", kind, details });
    nav.emit("A", "turn.end", { turn_id: "T", outcome: "yielded" });
  });
  await settle();
};
const posted = (end: string) => nav.calls.filter((c) => c.method === "POST" && c.path.endsWith(end)).map((c) => [c.path, c.body]);

it("continues or stops a paused turn", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await paused("budget", { limit: 3 });
  await click(button("Continue", shown()));
  expect(posted("/continue")).toEqual([["/v1/sessions/A/children/A/continue", { pause_token: null }]]);
  const token = { incarnation: "I1", hold_id: "H" };
  await paused("watchdog", { pause_token: token });
  await click(button("Continue", shown()));
  expect(posted("/continue").at(-1)![1]).toEqual({ pause_token: token });
  // Without its token a watchdog pause cannot be continued, only stopped.
  await paused("watchdog", {});
  expect(button("Continue", shown())).toBeUndefined();
  await click(button("Stop", shown().querySelector(".pause-actions")!));
  expect(posted("/stop")).toEqual([["/v1/sessions/A/stop", undefined]]);
});

it("closes the card of an authorisation already settled elsewhere and waits no more", async () => {
  nav.conversation("A", "a");
  nav.catalog.stale = true;
  await open({ sessions: ["A"], active: 0 });
  await act(async () => nav.emit("A", "permission.requested", { request_id: "R", tool_call_id: "c", tool: "bash", agent: "build", reason: "why", scope: { kind: "command", value: "ls" } }));
  await settle();
  expect(mark("Title A")).toBe("Waiting for you");
  await click([...shown().querySelectorAll("button")].find((b) => b.textContent!.startsWith("Allow once")));
  expect([...shown().querySelectorAll("button")].filter((b) => b.textContent!.startsWith("Allow once"))).toEqual([]);
  expect(shown().querySelector(".transcript")!.textContent).toContain("expired");
  expect(mark("Title A")).not.toBe("Waiting for you");
});

const gauge = () => shown().querySelector<HTMLElement>(".ctx-meter")!;
const snapshot = (revision: number, input_budget: number) => ({
  model: "m", window: 200000, window_source: "catalog", estimate_total: 12000, input_budget, percent: 6, revision, incarnation: "I1",
  output_reserve: 8000, margin: 2000, breakdown: { system: 3000, rules: 500, skills_catalog: 400, tools: 2100, messages: 6000 },
  last_usage: { prompt_tokens: 11000, completion_tokens: 700, step: "s" },
});

it("reads the context again each time the stream reconnects, and details it on hover", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await act(async () => nav.emit("A", "context.updated", snapshot(1, 190000)));
  await settle();
  expect(gauge().title).toContain("190k");
  for (const line of ["System: 3k", "Messages: 6k", "Output reserve: 8k", "Safety margin: 2k", "11k prompt + 700 completion"]) expect(gauge().title).toContain(line);
  nav.catalog.context = snapshot(2, 150000);
  await act(async () => {
    const session = nav.sessions.get("A")!;
    for (const stream of session.streams) stream.error(new Error("socket hang up"));
    session.streams.clear();
  });
  await act(async () => new Promise((resolve) => setTimeout(resolve, 1500)));
  await settle();
  expect(gauge().title).toContain("150k");
});

const labels = () => palette().map((o) => o.querySelector(".lbl")!.firstChild!.textContent);
const paletteSearch = () => page.querySelector<HTMLInputElement>(".palette input")!;
const agentChip = () => shown().querySelector<HTMLButtonElement>(".composer-row .chip:has(.crew)")!;

it("opens a menu of the primary agents from the chip and from /agent, stars first", async () => {
  Object.assign(nav.catalog, { agents: [agent("build"), agent("plan"), agent("review"), { ...agent("lux"), mode: "subagent" }] });
  await open();
  await fromHost({ type: "favorites", models: [], agents: ["review"] });
  await click(agentChip());
  expect(labels()).toEqual(["review", "build", "plan"]);
  expect(palette()[1]!.textContent).toContain("does build");
  expect(palette()[1]!.textContent).toContain("current");
  await press("ArrowDown", paletteSearch());
  await press("f", paletteSearch(), { code: "KeyF", ctrlKey: true, altKey: true });
  expect(posts("toggleFavorite")).toEqual([{ type: "toggleFavorite", kind: "agents", name: "build" }]);
  await press("Escape", paletteSearch());
  expect(page.querySelector(".palette")).toBeNull();
  await write("/agent");
  type(paletteSearch(), "pla");
  await settle();
  await press("Enter", paletteSearch());
  await write("go");
  expect(creations()).toEqual([{ workspace: "/work", editor: true, agent: "plan" }]);
});

const modelRows = () => [...page.querySelectorAll('.picker [role="option"]')].map((o) => o.getAttribute("aria-label"));

it("puts a starred model first, asks the host to keep the star, and folds with Ctrl+Alt+A", async () => {
  nav.catalog.models = [model("gw/a"), model("gw/b")];
  await open();
  await click(shown().querySelector(".chip.model"));
  expect(modelRows()).toEqual(["gw/a", "gw/b"]);
  const box = () => page.querySelector<HTMLInputElement>(".picker input")!;
  await press("ArrowDown", box());
  await press("f", box(), { code: "KeyF", ctrlKey: true, altKey: true });
  expect(posts("toggleFavorite")).toEqual([{ type: "toggleFavorite", kind: "models", name: "gw/b" }]);
  await fromHost({ type: "favorites", models: ["gw/b"], agents: [] });
  expect(modelRows()).toEqual(["gw/b", "gw/a", "gw/b"]);
  expect(page.querySelector(".picker-list")!.textContent).toContain("Favorites");
  await press("a", box(), { code: "KeyA", ctrlKey: true, altKey: true });
  expect(modelRows()).toEqual(["gw/b"]);
});

it("lists the conversation's secrets from the strip and revokes one", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await click(button("Secrets of this session", strips()));
  expect(page.querySelector(".secrets-pop")!.textContent).toContain("$KEY ••••beef");
  await click(button("Revoke KEY"));
  expect(nav.calls.filter((c) => c.method === "DELETE").map((c) => c.path)).toEqual(["/v1/sessions/A/secrets/KEY"]);
});

const spawned = async () => {
  nav.conversation("K", "look into it", { stopped: false, row: { parent_session_id: "A", agent: "mousse" } });
  await act(async () => {
    nav.emit("K", "message.received", { source: "parent:agent:main", content: "find the cause" });
    nav.emit("K", "turn.start", { turn_id: "k", agent: "mousse" });
    nav.emit("K", "llm.response", { turn_id: "k", step_id: "k-1", message: { text: "First paragraph of the report." } });
    nav.emit("K", "llm.response", { turn_id: "k", step_id: "k-2", message: { text: "Second paragraph of the report." } });
  });
  await act(async () => {
    nav.emit("A", "turn.start", { turn_id: "T", agent: "build" });
    nav.emit("A", "tool.pre_call", { tool_call_id: "c", name: "task", args: { agent: "mousse" } });
    nav.emit("A", "subagent.spawned", { child_session_id: "K", agent: "mousse", tool_call_id: "c", goal: "look into it" });
  });
  await settle();
};
const sub = () => shown().querySelector<HTMLElement>(".vsc-sub")!;

it("shows the whole transcript of a subagent in place of the conversation, from its line and from the list", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await spawned();
  await click(shown().querySelector(".tool.spawn"));
  for (const text of ["find the cause", "First paragraph of the report.", "Second paragraph of the report."]) expect(sub().textContent).toContain(text);
  // What the child was asked is not a result it returned.
  expect(sub().textContent).toContain("Task from the parent conversation");
  expect(sub().textContent).not.toContain("subagent.done");
  expect(shown().querySelector("main")!.hasAttribute("inert")).toBe(true);
  expect(document.activeElement?.textContent).toContain("Back");
  await click([...sub().querySelectorAll("button")][0]);
  expect(sub()).toBeNull();
  await fromHost({ type: "showSessions" });
  await click(page.querySelector(".vsc-list .sess.child"));
  expect(sub().textContent).toContain("Second paragraph of the report.");
  expect(titles()).toEqual(["Title A"]);
});

it("confirms before stopping or continuing a subagent, and does nothing when cancelled", async () => {
  nav.conversation("A", "a");
  await open({ sessions: ["A"], active: 0 });
  await spawned();
  await click(shown().querySelector(".tool.spawn"));
  await click(button("Stop", sub()));
  await answer("Cancel");
  expect(posted("/stop")).toEqual([]);
  await click(button("Stop", sub()));
  await answer("Stop subagent");
  expect(posted("/stop")).toEqual([["/v1/sessions/K/stop", undefined]]);
  await act(async () => nav.emit("K", "agent.yield", { turn_id: "k", question: "step budget exhausted", kind: "budget", details: { limit: 3 } }));
  await settle();
  await click(button("Continue", sub()));
  expect(posted("/continue")).toEqual([]);
  await answer("Continue subagent");
  expect(posted("/continue")).toEqual([["/v1/sessions/A/children/K/continue", { pause_token: null }]]);
});

it("keeps a bypass asked of a closed panel with the conversation it was asked for", async () => {
  nav.conversation("A", "a");
  nav.conversation("B", "b");
  let release!: () => void;
  const held = new Promise<void>((resolve) => (release = resolve));
  vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
    if (String(input) === "/v1/sessions" && String(init.body).includes('"resume":"A"')) await held;
    return nav.fetch(input, init);
  });
  await open({ sessions: ["A", "B"], active: 0 }, "/work", [{ type: "toggleBypass", opening: true }]);
  await click(tab("Title B"));
  await act(async () => release());
  await settle();
  expect(asking()).toBeNull();
  await click(tab("Title A"));
  expect(asking()!.textContent).toContain("Enable bypass");
  await answer("Enable bypass");
  expect(bypasses()).toEqual(["A true"]);
});

it("keeps a bypass nav refuses in the composer, with its reason", async () => {
  nav.conversation("A", "a");
  nav.refusals.bypass = "a turn is running";
  await open({ sessions: ["A"], active: 0 });
  await write("/bypass on");
  await answer("Enable bypass");
  expect([prompt().value, composerError()]).toEqual(["/bypass on", expect.stringContaining("a turn is running")]);
});

it("keeps the line of a skill refused before nav answers the message", async () => {
  nav.conversation("A", "a");
  let release!: () => void;
  const held = new Promise<void>((resolve) => (release = resolve));
  vi.stubGlobal("fetch", async (input: RequestInfo | URL, init: RequestInit = {}) => {
    if (String(input).endsWith("/messages")) await held;
    return nav.fetch(input, init);
  });
  await open({ sessions: ["A"], active: 0 });
  await write("/skill gone do it");
  await act(async () => nav.emit("A", "command.result", { operation_id: "op", name: "skill", ok: false, error: "no such skill" }));
  await settle();
  await act(async () => release());
  await settle();
  expect(prompt().value).toBe("/skill gone do it");
});
