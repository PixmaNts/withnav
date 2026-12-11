// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * The page on the engine host: pairing from the CLI link, then Today and Tasks read from /api/v1 with the cookie only.
 * Each request is recorded with its method, path, headers and body, to prove what the page sends.
 */
type Call = { method: string; path: string; headers: Record<string, string>; body: string | null }
type Reply = { status: number; body?: unknown; raw?: string; problem?: string; card?: unknown; errors?: unknown[]; sse?: string }
let calls: Call[] = []
/** The abort signal of each event stream the page opened, by path. */
let streams: { path: string; signal: AbortSignal | null | undefined }[] = []
/** Sends more frames down the last held stream, as the host does while a conversation runs. */
let pushHeld: ((frames: string) => void) | null = null

function serve(handler: (c: Call) => Reply | undefined | Promise<Reply | undefined>) {
  calls = []
  streams = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const headers: Record<string, string> = {}
    new Headers(init?.headers).forEach((v, k) => { headers[k] = v })
    const c: Call = { method: init?.method ?? "GET", path: url.pathname + url.search, headers, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    if (c.path.endsWith("/events")) streams.push({ path: c.path, signal: init?.signal })
    const r = (await handler(c)) ?? { status: 404 }
    if (r.problem) return new Response(JSON.stringify({ status: r.status, title: "x", code: r.problem, ...(r.card ? { card: r.card } : {}), ...(r.errors ? { errors: r.errors } : {}) }), { status: r.status, headers: { "content-type": "application/problem+json" } })
    if (r.status === 204) return new Response(null, { status: 204 })
    if (r.sse === "hold") {
      // The replay, then an open stream that ends only when the page aborts it.
      const signal = init?.signal
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          controller.enqueue(new TextEncoder().encode(EVENTS.join("")))
          pushHeld = (frames) => controller.enqueue(new TextEncoder().encode(frames))
          signal?.addEventListener("abort", () => controller.error(new DOMException("aborted", "AbortError")))
        },
      })
      return new Response(body, { status: r.status, headers: { "content-type": "text/event-stream" } })
    }
    if (r.sse !== undefined) return new Response(r.sse, { status: r.status, headers: { "content-type": "text/event-stream" } })
    if (r.raw !== undefined) return new Response(r.raw, { status: r.status, headers: { "content-type": "text/html" } })
    return new Response(r.body === undefined ? "" : JSON.stringify(r.body), { status: r.status, headers: { "content-type": "application/json" } })
  }))
}

const TASKS = [
  { id: "demo-task-parcel", title: "Suivre le colis de la commande Fnac", description: "", kind: "task", category: "achats", state: "todo", assignee: { kind: "persona", id: "shopper" }, creator: { kind: "persona", id: "shopper" }, source_label: "démo", provenance: "persona", revision: 0 },
  { id: "demo-task-edf", title: "Payer la facture EDF de décembre (82,00 €)", description: "Facture reçue par mail.", kind: "task", category: "factures", state: "todo", assignee: { kind: "owner" }, creator: { kind: "workflow", id: "budget" }, due_at: "2026-12-12T09:00:00Z", source_label: "démo", provenance: "workflow", revision: 0 },
  { id: "old", title: "Classer les relevés", description: "", kind: "task", category: "maison", state: "done", assignee: { kind: "owner" }, creator: { kind: "owner" }, provenance: "owner", revision: 2 },
]
const SENTENCE = "Quand un événement demo.reading@1 arrive : écrit morning = dates.hour(now) < 12."
const BINDING = "416ded6f" + "a".repeat(56)
const CARDS = [{
  id: "card-1", state: "pending", subject: { kind: "change", change_id: "change-1" },
  request: { target: { kind: "workflow", id: "matin" }, base_hash: null, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] } },
  options: ["approve"], urgent: false, binding: BINDING,
  created_at: "2026-12-09T09:00:00Z", expires_at: "2099-12-09T10:00:00Z",
  change: {
    target_kind: "workflow", target_id: "matin", version: 2, proposed_hash: "b".repeat(64), rights_delta: { added: [], removed: [] },
    affected_readers: [], sentence: SENTENCE, definition: '{\n  "id": "matin",\n  "kind": "workflow"\n}',
  },
}]

const WORKFLOWS = [
  { id: "demo-releve-weekend", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [{ kind: "demo.reading", version: 1 }], sentence: "Quand un événement demo.reading@1 arrive : écrit weekend = dates.weekday(now) >= 5.", failure_streak: 0 },
  { id: "demo-releve-matin", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [{ kind: "demo.reading", version: 1 }], sentence: "Quand un événement demo.reading@1 arrive : écrit morning = dates.hour(now) < 12.", failure_streak: 0 },
]
const graph = (step: string, label: string) => ({
  nodes: [{ id: "event", kind: "trigger", label: "demo.reading@1" }, { id: step, kind: "output", label }],
  edges: [{ from: "event", to: step }],
})
const DETAILS: Record<string, unknown> = {
  "demo-releve-weekend": { ...WORKFLOWS[0], definition_hash: "a".repeat(64), outputs: [{ name: "weekend", type: "boolean" }], graph: graph("weekend_check", "weekend = dates.weekday(now) >= 5") },
  "demo-releve-matin": { ...WORKFLOWS[1], definition_hash: "b".repeat(64), outputs: [{ name: "morning", type: "boolean" }], graph: graph("morning_check", "morning = dates.hour(now) < 12") },
}
const run = (workflow: string, step: string, output: string, value: boolean) => ({
  id: `event:1:${workflow}`, workflow_id: workflow, definition_version: 1, state: "succeeded", event_kind: "demo.reading@1",
  occurred_at: "2026-12-07T08:30:00Z", finished_at: "2026-12-09T09:00:00Z",
  path: [{ node_id: step, iteration: 0, duration_ms: 1 }], truncated: false,
  outputs: [{ name: output, value, triggering_time: "2026-12-07T08:30:00Z", provenance: "external" }], effects: [],
})
const RUNS: Record<string, ReturnType<typeof run>> = {
  "demo-releve-weekend": run("demo-releve-weekend", "weekend_check", "weekend", false),
  "demo-releve-matin": run("demo-releve-matin", "morning_check", "morning", true),
}

/** The engine host with one browser: `paired` flips when the exchange or the logout succeeds. */
function engineHost(opts: { paired?: boolean; codes?: string[] } = {}) {
  let paired = opts.paired ?? false
  const codes = new Set(opts.codes ?? [])
  return (c: Call): Reply | undefined => {
    if (c.path === "/api/v1/pair/exchange" && c.method === "POST") {
      const code = JSON.parse(c.body ?? "{}").code
      if (!codes.delete(code)) return { status: 401, problem: "unauthenticated" }
      paired = true
      return { status: 204 }
    }
    if (c.path === "/api/v1/logout" && c.method === "POST") { paired = false; return { status: 204 } }
    if (!paired && c.path.startsWith("/api/v1/")) return { status: 401, problem: "unauthenticated" }
    if (c.path === "/api/v1/session") return { status: 200, body: { via: "cookie", expires_at: "2027-01-08T09:00:00Z" } }
    if (c.path.startsWith("/api/v1/tasks?")) return { status: 200, body: { items: TASKS, watermark: 0 } }
    if (c.path.startsWith("/api/v1/cards?")) return { status: 200, body: { items: CARDS, watermark: 0 } }
    if (c.path.startsWith("/api/v1/workflows?")) return { status: 200, body: { items: WORKFLOWS, watermark: 0 } }
    const workflow = c.path.match(/^\/api\/v1\/workflows\/([^/?]+)$/)
    if (workflow) return DETAILS[decodeURIComponent(workflow[1])] ? { status: 200, body: DETAILS[decodeURIComponent(workflow[1])] } : { status: 404, problem: "not_found" }
    const runs = c.path.match(/^\/api\/v1\/runs\?workflow=([^&]+)/)
    if (runs) {
      const { path: _, outputs: __, effects: ___, truncated: ____, ...item } = RUNS[decodeURIComponent(runs[1])]
      return { status: 200, body: { items: [item], watermark: 0 } }
    }
    const one = c.path.match(/^\/api\/v1\/runs\/([^/?]+)$/)
    if (one) {
      const found = Object.values(RUNS).find((r) => r.id === decodeURIComponent(one[1]))
      return found ? { status: 200, body: found } : { status: 404, problem: "not_found" }
    }
    return undefined
  }
}

/** The Coordinator's conversations: c1 live with one exchange, c2 stopped. */
const CONVERSATIONS = [
  { id: "c1", title: "Bonjour", created_at: "2026-12-11T08:00:00Z", updated_at: "2026-12-11T08:01:00Z", message_count: 2, agent: "coordinator", model: "mock/mock-model", variant: null, live: true, read_only: false, resume_disabled_reason: null },
  { id: "c2", title: "Hier", created_at: "2026-12-10T08:00:00Z", updated_at: "2026-12-10T08:01:00Z", message_count: 2, agent: "coordinator", model: "mock/mock-model", variant: null, live: false, read_only: false, resume_disabled_reason: null },
]
const summaryOf = (id: string, state: string) => ({ session_id: id, actor_state: state, workspace: "/a/workspace", agent: "coordinator", model: "mock/mock-model", variant: null, source: null, variant_source: null, gateway: "mock", upstream_id: "mock-model", current_seq: 4, read_only: false, resume_disabled_reason: null })
const MODELS = { default_agent: "coordinator", models: [
  { name: "mock/mock-model", gateway: "mock", provider_group: "mock", upstream_id: "mock-model", api: "chat", supports_tools: true, supports_parallel_tool_calls: null, context_window: 128000, variants: ["low", "high"] },
  { name: "mock/other-model", gateway: "mock", provider_group: "mock", upstream_id: "other-model", api: "chat", supports_tools: true, supports_parallel_tool_calls: null, context_window: 64000 },
] }
const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-11T08:00:00Z", payload })}\n\n`
const EVENTS = [
  frame(0, "session.start", { agent: "coordinator", model: "mock/mock-model" }),
  frame(1, "message.received", { source: "user:http", content: "Bonjour marker-c1" }),
  frame(2, "turn.start", { turn_id: "t1" }),
  frame(3, "llm.response", { turn_id: "t1", step_id: "s1", message: { text: "Réponse du **coordinateur**" } }),
  frame(4, "turn.end", { turn_id: "t1", outcome: "done" }),
]

/** The Shopper's one conversation, stopped. */
const SHOPPER_CONVERSATIONS = [
  { id: "s1", title: "Lampe", created_at: "2026-12-11T07:00:00Z", updated_at: "2026-12-11T07:01:00Z", message_count: 2, agent: "shopper", model: "mock/mock-model", variant: null, live: false, read_only: false, resume_disabled_reason: null },
]
const TOOLS: Record<string, { persona: string; root: string; tools: unknown[] }> = {
  coordinator: { persona: "coordinator", root: "/home/o/.assistant/coordinator", tools: [{ name: "skill", kind: "native" }, { name: "task_create", kind: "native" }] },
  shopper: { persona: "shopper", root: "/home/o/.assistant/shopper", tools: [{ name: "mcp__searxng__searxng_web_search", kind: "mcp", server: "searxng", tool: "searxng_web_search", server_state: "ready" }] },
}
/** What each conversation's model is offered now, as the host serves it: `null` for a stopped one. */
const OFFERS: Record<string, string[] | null> = { c1: ["skill"], c2: null, s1: null, s3: [] }

/**
 * The engine host serving the Coordinator's and the Shopper's conversations under their persona; a stream replays the
 * events after its Last-Event-ID. `hold` keeps the Coordinator's c1 stream open after its replay, as a live one.
 */
function conversationHost(host = engineHost({ paired: true }), opts: { hold?: boolean } = {}) {
  const lists: Record<string, unknown[]> = { coordinator: CONVERSATIONS, shopper: SHOPPER_CONVERSATIONS }
  return (c: Call): Reply | undefined => {
    if (c.path === "/api/v1/personas") return { status: 200, body: { personas: [{ id: "coordinator" }, { id: "shopper" }] } }
    const scoped = c.path.match(/^\/api\/v1\/personas\/([^/]+)(\/.*)$/)
    if (!scoped || !lists[scoped[1]]) return host(c)
    const [, persona, rest] = scoped
    const tools = rest.match(/^\/tools(?:\?conversation=(\w+))?$/)
    if (tools) {
      const id = tools[1]
      if (!id) return { status: 200, body: { ...TOOLS[persona], conversation: null } }
      if (!(id in OFFERS) || !lists[persona].some((r) => (r as { id: string }).id === id) && !/^[cs]3$/.test(id)) return { status: 404, problem: "not_found" }
      return { status: 200, body: { ...TOOLS[persona], conversation: { id, live: OFFERS[id] !== null, advertised: OFFERS[id] } } }
    }
    if (rest === "/models") return { status: 200, body: MODELS }
    if (rest === "/conversations" && c.method === "GET") return { status: 200, body: { sessions: lists[persona] } }
    if (rest === "/conversations" && c.method === "POST") return { status: 200, body: { session_id: persona === "shopper" ? "s3" : "c3", actor_state: "idle" } }
    const own = (id: string) => lists[persona].some((r) => (r as { id: string }).id === id) || /^[cs]3$/.test(id)
    const events = rest.match(/^\/conversations\/(\w+)\/events$/)
    if (events) {
      if (!own(events[1])) return { status: 404, problem: "not_found" }
      const after = c.headers["last-event-id"] === undefined ? -1 : Number(c.headers["last-event-id"])
      if (events[1] === "c1" && opts.hold) return { status: 200, sse: "hold" }
      return { status: 200, sse: events[1] === "c1" ? EVENTS.filter((_, seq) => seq > after).join("") : "" }
    }
    const sub = rest.match(/^\/conversations\/(\w+)\/(skills|context|messages)$/)
    if (sub && !own(sub[1])) return { status: 404, problem: "not_found" }
    if (sub?.[2] === "skills") return { status: 200, body: { skills: [{ name: "demo", description: "A demonstration skill." }] } }
    if (sub?.[2] === "context") return { status: 404, problem: "not_found" }
    if (sub?.[2] === "messages") return { status: 200, body: { command_id: "x", accepted: true, actor_state: "running" } }
    const one = rest.match(/^\/conversations\/(\w+)$/)
    if (one && !own(one[1])) return { status: 404, problem: "not_found" }
    if (one && c.method === "GET") return { status: 200, body: { ...summaryOf(one[1], one[1] === "c1" ? "idle" : "stopped"), agent: persona } }
    if (one && c.method === "DELETE") return { status: 204 }
    return { status: 404, problem: "not_found" }
  }
}

/** The Conversation tab renders nav's chat in its own shadow root, apart from this page's styles. */
const chat = () => {
  const root = document.querySelector("[data-chat-host]")?.shadowRoot?.querySelector<HTMLElement>(".wn-chat")
  if (!root) throw new Error("the conversation is not shown")
  return within(root)
}

const settle = () => act(async () => { for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0)) })

/** A fresh module per test: the pairing link is read once per page load. */
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}

beforeEach(() => { location.hash = "" })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("engine host", () => {
  it("shows how to pair an unpaired browser and asks for nothing else", async () => {
    serve(engineHost())
    await open("")
    expect(await screen.findByRole("heading", { name: "Appairer ce navigateur" })).toBeTruthy()
    expect(screen.getByText(/assistant pair --url http:\/\/localhost/)).toBeTruthy()
    expect(calls.map((c) => `${c.method} ${c.path}`)).toEqual(["GET /api/v1/session"])
  })

  it("exchanges the link's code once, strips it, and shows the engine's tasks and pending card", async () => {
    serve(engineHost({ codes: ["abc123"] }))
    await open("pair=abc123")
    expect(await screen.findByText(SENTENCE, { selector: "article p" })).toBeTruthy()
    expect(location.hash).toBe("")
    expect(screen.getByRole("heading", { name: "3 choses vous attendent." })).toBeTruthy()
    expect(screen.getByText("Payer la facture EDF de décembre (82,00 €)")).toBeTruthy()
    expect(screen.queryByText("Classer les relevés")).toBeNull()
    const exchanges = calls.filter((c) => c.path === "/api/v1/pair/exchange")
    expect(exchanges).toHaveLength(1)
    expect(JSON.parse(exchanges[0].body!)).toEqual({ code: "abc123" })
    expect(exchanges[0].headers["content-type"]).toBe("application/json")
    // Cookie only: no request carries a bearer, and nothing reads the prototype's routes.
    expect(calls.every((c) => !("authorization" in c.headers))).toBe(true)
    expect(calls.some((c) => c.path.startsWith("/api/state"))).toBe(false)
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(1)
  })

  it("pairs when the link is opened in a tab already showing the prompt (same-document navigation)", async () => {
    serve(engineHost({ codes: ["later"] }))
    await open("")
    expect(await screen.findByRole("heading", { name: "Appairer ce navigateur" })).toBeTruthy()
    await act(async () => { location.hash = "pair=later"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    expect(await screen.findByText(SENTENCE, { selector: "article p" })).toBeTruthy()
    expect(location.hash).toBe("")
    expect(calls.filter((c) => c.path === "/api/v1/pair/exchange")).toHaveLength(1)
  })

  it("says a used or expired link is refused and still shows how to pair", async () => {
    serve(engineHost({ codes: [] }))
    await open("pair=spent")
    expect(await screen.findByText(/expiré ou a déjà servi/)).toBeTruthy()
    expect(location.hash).toBe("")
    expect(screen.getByRole("heading", { name: "Appairer ce navigateur" })).toBeTruthy()
  })

  it("lists every task on the board and marks demonstration data", async () => {
    serve(engineHost({ paired: true }))
    await open("taches")
    expect(await screen.findByRole("heading", { name: /Ouvertes/ })).toBeTruthy()
    expect(screen.getByText("Classer les relevés")).toBeTruthy()
    expect(screen.getAllByText("démo")).toHaveLength(2)
    expect(screen.getByText("Terminée")).toBeTruthy()
  })

  it("says who created each task and reads the board again when Tasks opens", async () => {
    serve(engineHost({ paired: true }))
    await open("taches")
    expect(await screen.findByText(/créée par shopper/)).toBeTruthy()
    expect(screen.getByText(/créée par un workflow \(budget\)/)).toBeTruthy()
    const reads = () => calls.filter((c) => c.path.startsWith("/api/v1/tasks?")).length
    const before = reads()
    await act(async () => { location.hash = "aujourdhui"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await act(async () => { location.hash = "taches"; window.dispatchEvent(new HashChangeEvent("hashchange")) })
    await settle()
    expect(reads()).toBeGreaterThanOrEqual(before + 2)
  })

  it("marks an open task done at its revision with the CSRF header, then reads the board again", async () => {
    const host = engineHost({ paired: true })
    serve((c) => (c.method === "POST" && c.path === "/api/v1/tasks/demo-task-edf/done" ? { status: 200, body: { ...TASKS[1], state: "done", revision: 1 } } : host(c)))
    await open("taches")
    const reads = () => calls.filter((c) => c.path.startsWith("/api/v1/tasks?")).length
    // A closed task offers no button.
    expect(screen.queryByRole("button", { name: "Terminer « Classer les relevés »" })).toBeNull()
    const before = reads()
    fireEvent.click(await screen.findByRole("button", { name: "Terminer « Payer la facture EDF de décembre (82,00 €) »" }))
    expect(await screen.findByText("« Payer la facture EDF de décembre (82,00 €) » est terminée.")).toBeTruthy()
    const posts = calls.filter((c) => c.method === "POST")
    expect(posts.map((c) => c.path)).toEqual(["/api/v1/tasks/demo-task-edf/done"])
    expect(posts[0].headers["x-assistant-request"]).toBe("1")
    expect(posts[0].headers["if-match"]).toBe('"0"')
    expect(posts[0].body).toBeNull()
    expect("authorization" in posts[0].headers).toBe(false)
    await waitFor(() => expect(reads()).toBeGreaterThan(before))
  })

  it("offers Terminer only on a task to do or blocked", async () => {
    const host = engineHost({ paired: true })
    const board = [
      { ...TASKS[0], id: "t-todo", title: "À faire" },
      { ...TASKS[0], id: "t-blocked", title: "Bloquée là", state: "blocked" },
      { ...TASKS[0], id: "t-waiting", title: "En attente là", state: "waiting" },
      { ...TASKS[0], id: "t-running", title: "En cours là", state: "running" },
    ]
    serve((c) => (c.path.startsWith("/api/v1/tasks?") ? { status: 200, body: { items: board, watermark: 0 } } : host(c)))
    await open("taches")
    expect(await screen.findByRole("button", { name: "Terminer « À faire »" })).toBeTruthy()
    expect(screen.getByRole("button", { name: "Terminer « Bloquée là »" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Terminer « En attente là »" })).toBeNull()
    expect(screen.queryByRole("button", { name: "Terminer « En cours là »" })).toBeNull()
  })

  it("says a task that moved since the last read was not finished, and reads the board again", async () => {
    const host = engineHost({ paired: true })
    serve((c) => (c.method === "POST" && c.path.endsWith("/done") ? { status: 412, problem: "task_changed" } : host(c)))
    await open("taches")
    const reads = () => calls.filter((c) => c.path.startsWith("/api/v1/tasks?")).length
    const before = reads()
    fireEvent.click(await screen.findByRole("button", { name: "Terminer « Suivre le colis de la commande Fnac »" }))
    expect(await screen.findByText(/a changé depuis la dernière lecture/)).toBeTruthy()
    await waitFor(() => expect(reads()).toBeGreaterThan(before))
  })

  it("offers the engine's five screens in French, no Mails tab, and no permanent technical banner", async () => {
    serve(engineHost({ paired: true }))
    await open("mails")
    // The prototype's Mails route is not the engine's: the page opens Today instead of an empty screen.
    expect(await screen.findByRole("heading", { name: "3 choses vous attendent." })).toBeTruthy()
    const sidebar = screen.getByRole("navigation", { name: "Écrans" })
    expect(within(sidebar).getAllByRole("link").map((a) => a.querySelector("span")?.textContent)).toEqual(["Aujourd’hui", "Travail", "Workflows", "Conversation", "Personas"])
    expect(screen.queryByText(/Mails/)).toBeNull()
    expect(screen.queryByText(/engine\.db/)).toBeNull()
    expect(screen.queryByText("Pas encore branché sur le moteur")).toBeNull()
  })

  it("shows the Coordinator's conversation as nav's chat, with the cookie only", async () => {
    serve(conversationHost())
    await open("conversation/coordinator/c1")
    expect(await chat().findByText("Bonjour marker-c1")).toBeTruthy()
    expect((await chat().findByText("coordinateur")).tagName).toBe("STRONG")
    // The list, newest first, with the open one marked, beside the thread rather than inside nav's chat.
    const list = await screen.findByRole("list", { name: "Conversations avec Coordinateur" })
    const rows = within(list).getAllByRole("link")
    expect(rows.map((a) => [a.querySelector("span")?.textContent, a.getAttribute("aria-current")])).toEqual([["Bonjour", "page"], ["Hier", null]])
    // The thread is the persona's: its face and name head it.
    expect(screen.getByRole("heading", { level: 1, name: "Coordinateur" })).toBeTruthy()
    // Only what the Coordinator's server offers: no image, agent, delegate, bypass or command palette.
    expect(chat().queryByRole("button", { name: "Attach images" })).toBeNull()
    expect(chat().queryByRole("button", { name: "Delegate" })).toBeNull()
    expect(chat().queryByRole("button", { name: /Safe mode|Bypass/ })).toBeNull()
    expect(chat().queryByRole("button", { name: /command palette/i })).toBeNull()
    expect(chat().getByRole("button", { name: /mock\/mock-model/ })).toBeTruthy()
    // One main landmark: the page's, around the tab.
    const shadow = document.querySelector("[data-chat-host]")!.shadowRoot!
    expect(document.querySelectorAll("main").length + shadow.querySelectorAll("main").length).toBe(1)
    // The assistant's words for its agent and conversations, never nav's.
    expect((chat().getByRole("textbox") as HTMLTextAreaElement).placeholder).toBe("Votre message au coordinateur…  /skill pour une compétence")
    expect(screen.getByRole("button", { name: "Supprimer la conversation Bonjour" })).toBeTruthy()
    expect(chat().queryByText(/Untitled session|Delete session|\/command/)).toBeNull()
    // Every request is the page's own /api/v1, cookie only; the stream is the conversation's.
    expect(calls.every((c) => c.path.startsWith("/api/v1/") && !("authorization" in c.headers))).toBe(true)
    expect(calls.some((c) => c.path === "/api/v1/personas/coordinator/conversations/c1/events")).toBe(true)
    expect(screen.queryByText("Pas encore branché sur le moteur")).toBeNull()
  })

  it("sends a message with a selected skill, CSRF and no target", async () => {
    serve(conversationHost())
    await open("conversation/coordinator/c1")
    await chat().findByText("Bonjour marker-c1")
    const prompt = chat().getByRole("textbox") as HTMLTextAreaElement
    fireEvent.change(prompt, { target: { value: "/skill demo do it" } })
    await act(async () => { fireEvent.keyDown(prompt, { key: "Enter" }) })
    await settle()
    const sent = calls.filter((c) => c.method === "POST" && c.path === "/api/v1/personas/coordinator/conversations/c1/messages")
    expect(sent).toHaveLength(1)
    expect(JSON.parse(sent[0].body!)).toEqual({ mode: "next-turn", content: [{ type: "text", text: "do it" }, { type: "skill", name: "demo" }] })
    expect(sent[0].headers["x-assistant-request"]).toBe("1")
  })

  it("starts a new conversation with the model chosen in the draft only", async () => {
    // jsdom has no layout: the model picker scrolls its highlighted row into view.
    Element.prototype.scrollIntoView ??= () => {}
    serve(conversationHost())
    await open("conversation")
    await waitFor(() => expect(chat().getAllByText("Nouvelle conversation").length).toBeGreaterThan(0))
    fireEvent.click(chat().getByRole("button", { name: /no model|mock\/mock-model/ }))
    fireEvent.click(await chat().findByText("other-model"))
    await settle()
    const prompt = chat().getByRole("textbox") as HTMLTextAreaElement
    fireEvent.change(prompt, { target: { value: "Premier message" } })
    await act(async () => { fireEvent.keyDown(prompt, { key: "Enter" }) })
    await settle()
    const created = calls.filter((c) => c.method === "POST" && c.path === "/api/v1/personas/coordinator/conversations")
    expect(created.map((c) => JSON.parse(c.body!))).toEqual([{ model: "mock/other-model" }])
    expect(location.hash).toBe("#conversation/coordinator/c3")
    expect(calls.filter((c) => c.path === "/api/v1/personas/coordinator/conversations/c3/messages")).toHaveLength(1)
  })

  it("lists skills only for a live conversation and never wakes a stopped one by browsing", async () => {
    serve(conversationHost())
    await open("conversation/coordinator/c2")
    await settle()
    const prompt = chat().getByRole("textbox") as HTMLTextAreaElement
    fireEvent.change(prompt, { target: { value: "/skills" } })
    await act(async () => { fireEvent.keyDown(prompt, { key: "Enter" }) })
    expect(await chat().findByText(/envoyez un message pour la reprendre/)).toBeTruthy()
    expect(calls.some((c) => c.path.endsWith("/skills") || (c.method === "POST" && c.path === "/api/v1/personas/coordinator/conversations"))).toBe(false)
  })

  it("returns to pairing when the cookie is refused", async () => {
    let paired = true
    const host = conversationHost()
    serve((c) => (paired ? host(c) : { status: 401, problem: "unauthenticated" }))
    await open("conversation/coordinator/c1")
    await chat().findByText("Bonjour marker-c1")
    paired = false
    const prompt = chat().getByRole("textbox") as HTMLTextAreaElement
    fireEvent.change(prompt, { target: { value: "encore" } })
    await act(async () => { fireEvent.keyDown(prompt, { key: "Enter" }) })
    await settle()
    expect(await screen.findByRole("heading", { name: "Appairer ce navigateur" })).toBeTruthy()
    expect(document.querySelector("[data-chat-host]")).toBeNull()
  })

  it("talks to the Coordinator by default and to the Shopper's own list once the Shopper is picked", async () => {
    serve(conversationHost())
    await open("conversation")
    const picker = await screen.findByRole("group", { name: "Persona" })
    const pressed = () => within(picker).getAllByRole("button").map((b) => [b.lastElementChild?.textContent, b.getAttribute("aria-pressed")])
    await waitFor(() => expect(pressed()).toEqual([["Coordinateur", "true"], ["Shopper", "false"]]))
    expect((await screen.findAllByRole("link", { name: /Bonjour|Hier/ })).length).toBeGreaterThan(0)
    fireEvent.click(within(picker).getByRole("button", { name: "Shopper" }))
    await settle()
    expect(location.hash).toBe("#conversation/shopper")
    const shopperPicker = await screen.findByRole("group", { name: "Persona" })
    await waitFor(() => expect(within(shopperPicker).getByRole("button", { name: "Shopper" }).getAttribute("aria-pressed")).toBe("true"))
    await waitFor(() => expect(screen.getAllByRole("link", { name: /Lampe/ }).length).toBeGreaterThan(0))
    expect(screen.queryByRole("link", { name: /Bonjour|Hier/ })).toBeNull()
    expect((chat().getByRole("textbox") as HTMLTextAreaElement).placeholder).toBe("Votre message à Shopper…  /skill pour une compétence")
    // A new Shopper conversation is created on the Shopper's route, naming no agent.
    const prompt = chat().getByRole("textbox") as HTMLTextAreaElement
    fireEvent.change(prompt, { target: { value: "Une lampe ?" } })
    await act(async () => { fireEvent.keyDown(prompt, { key: "Enter" }) })
    await settle()
    const created = calls.filter((c) => c.method === "POST" && c.path.endsWith("/conversations"))
    expect(created.map((c) => [c.path, JSON.parse(c.body!)])).toEqual([["/api/v1/personas/shopper/conversations", {}]])
    expect(location.hash).toBe("#conversation/shopper/s3")
    expect(calls.filter((c) => c.path === "/api/v1/personas/shopper/conversations/s3/messages")).toHaveLength(1)
    expect(calls.every((c) => !c.path.startsWith("/api/v1/conversations"))).toBe(true)
  })

  it("leaves an open conversation alone when another persona is picked, its stream closed", async () => {
    serve(conversationHost(engineHost({ paired: true }), { hold: true }))
    await open("conversation/coordinator/c1")
    expect(await chat().findByText("Bonjour marker-c1")).toBeTruthy()
    const before = calls.length
    const live = streams.find((s) => s.path === "/api/v1/personas/coordinator/conversations/c1/events")!
    expect(live.signal?.aborted).toBe(false)
    fireEvent.click(within(await screen.findByRole("group", { name: "Persona" })).getByRole("button", { name: "Shopper" }))
    await settle()
    expect(location.hash).toBe("#conversation/shopper")
    expect(live.signal?.aborted).toBe(true)
    // Nothing was sent to the Coordinator's conversation: picking a persona never switches an existing transcript's agent.
    expect(calls.slice(before).filter((c) => c.method !== "GET")).toEqual([])
    expect(calls.slice(before).some((c) => c.path.startsWith("/api/v1/personas/coordinator/conversations/c1"))).toBe(false)
    expect(chat().queryByText("Bonjour marker-c1")).toBeNull()
  })

  it("stays on the persona picked while a new conversation of the previous one was still being created", async () => {
    let release!: () => void
    const created = new Promise<void>((resolve) => { release = resolve })
    const host = conversationHost()
    serve(async (c) => {
      if (c.method === "POST" && c.path === "/api/v1/personas/coordinator/conversations") await created
      return host(c)
    })
    await open("conversation/coordinator")
    const prompt = chat().getByRole("textbox") as HTMLTextAreaElement
    fireEvent.change(prompt, { target: { value: "Premier message" } })
    await act(async () => { fireEvent.keyDown(prompt, { key: "Enter" }) })
    await settle()
    expect(calls.filter((c) => c.method === "POST" && c.path === "/api/v1/personas/coordinator/conversations")).toHaveLength(1)
    fireEvent.click(within(await screen.findByRole("group", { name: "Persona" })).getByRole("button", { name: "Shopper" }))
    await settle()
    expect(location.hash).toBe("#conversation/shopper")
    await act(async () => { release() })
    await settle()
    // The late answer neither takes the owner back to the Coordinator nor opens its conversation under the Shopper.
    expect(location.hash).toBe("#conversation/shopper")
    await waitFor(() => expect(within(screen.getByRole("group", { name: "Persona" })).getByRole("button", { name: "Shopper" }).getAttribute("aria-pressed")).toBe("true"))
    expect(calls.some((c) => c.path.startsWith("/api/v1/personas/shopper/conversations/c3"))).toBe(false)
  })

  it.each([
    ["a stopped", "conversation/shopper/s1", "/api/v1/personas/shopper/tools?conversation=s1", "Conversation arrêtée : son modèle ne se voit offrir aucun outil tant qu’elle ne reprend pas."],
    ["no", "conversation/shopper", "/api/v1/personas/shopper/tools", "Aucune conversation ouverte : ouvrez-en une pour voir les outils offerts à son modèle."],
  ])("shows a persona's granted tools read-only with %s conversation, and no live offer, with no session call", async (_, hash, path, note) => {
    serve(conversationHost())
    await open(hash)
    await settle()
    // The context beside the thread shows them without a click.
    const panel = await screen.findByRole("region", { name: "Outils de Shopper" })
    expect(await within(panel).findByText("mcp__searxng__searxng_web_search")).toBeTruthy()
    expect(within(panel).getByText("searxng · searxng_web_search · prêt")).toBeTruthy()
    expect(within(panel).queryAllByRole("button")).toEqual([])
    expect(within(panel).getByRole("link", { name: "Voir Shopper dans Personas" }).getAttribute("href")).toBe("#personas/shopper")
    expect(within(panel).getByRole("heading", { name: "Outils accordés à Shopper" })).toBeTruthy()
    expect(within(panel).getByText("Dossier de travail")).toBeTruthy()
    expect(within(panel).getByText("/home/o/.assistant/shopper")).toBeTruthy()
    expect(within(panel).getByRole("heading", { name: "Offerts par cette conversation" })).toBeTruthy()
    expect(await within(panel).findByText(note)).toBeTruthy()
    expect(within(panel).queryByText(/pas encore disponible/)).toBeNull()
    // Reading them is a GET of the persona's tools: nothing is resumed or changed.
    expect(calls.some((c) => c.method === "GET" && c.path === path)).toBe(true)
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("refreshes an open Tools panel when the conversation's tools change and when it stops", async () => {
    serve(conversationHost(engineHost({ paired: true }), { hold: true }))
    await open("conversation/coordinator/c1")
    expect(await chat().findByText("Bonjour marker-c1")).toBeTruthy()
    const panel = await screen.findByRole("region", { name: "Outils de Coordinateur" })
    const offered = await within(panel).findByRole("list", { name: "Offerts par cette conversation" })
    expect(within(offered).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["skill"])
    const tools = () => calls.filter((c) => c.path === "/api/v1/personas/coordinator/tools?conversation=c1").length
    const read = tools()
    try {
      OFFERS.c1 = []
      await act(async () => { pushHeld!(frame(5, "command.result", { operation_id: "o1", name: "mcp_tools", ok: true, data: { removed: ["skill"] } })) })
      expect(await within(panel).findByText("Cette conversation n’offre aucun outil à son modèle.")).toBeTruthy()
      OFFERS.c1 = null
      await act(async () => { pushHeld!(frame(6, "session.end", { reason: "stopped" })) })
      expect(await within(panel).findByText("Conversation arrêtée : son modèle ne se voit offrir aucun outil tant qu’elle ne reprend pas.")).toBeTruthy()
    } finally {
      OFFERS.c1 = ["skill"]
    }
    expect(tools()).toBeGreaterThanOrEqual(read + 2)
    // The panel stayed open, and only reads were made.
    expect(screen.getByRole("region", { name: "Outils de Coordinateur" })).toBeTruthy()
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("shows what a live conversation offers its model, apart from the grants", async () => {
    serve(conversationHost())
    await open("conversation/coordinator/c1")
    await settle()
    const panel = await screen.findByRole("region", { name: "Outils de Coordinateur" })
    const offered = await within(panel).findByRole("list", { name: "Offerts par cette conversation" })
    expect(within(offered).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["skill"])
    const granted = within(panel).getByRole("list", { name: "Outils accordés à Coordinateur" })
    expect(within(granted).getAllByRole("listitem").map((li) => li.querySelector("code")?.textContent)).toEqual(["skill", "task_create"])
    expect(calls.some((c) => c.path === "/api/v1/personas/coordinator/tools?conversation=c1")).toBe(true)
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("links the work a conversation created through its own tool results, with its state read from the engine", async () => {
    const created = { id: "demo-task-edf", title: "Payer la facture EDF", state: "todo" }
    const host = conversationHost(engineHost({ paired: true }))
    serve((c) => {
      if (c.path === "/api/v1/personas/coordinator/conversations/c1/events") return { status: 200, sse: [
        ...EVENTS,
        frame(5, "turn.start", { turn_id: "t2" }),
        frame(6, "tool.pre_call", { turn_id: "t2", tool_call_id: "k1", name: "task_create", args: { title: "Payer la facture EDF" } }),
        frame(7, "tool.post_call", { turn_id: "t2", tool_call_id: "k1", name: "task_create", status: "ok", output: JSON.stringify({ today: "2026-12-11", result: { created: true, task: created } }) }),
        // A task only read here is not this conversation's work.
        frame(8, "tool.pre_call", { turn_id: "t2", tool_call_id: "k2", name: "tasks_read", args: {} }),
        frame(9, "tool.post_call", { turn_id: "t2", tool_call_id: "k2", name: "tasks_read", status: "ok", output: JSON.stringify({ result: { items: [TASKS[0]] } }) }),
        frame(10, "permission.requested", { request_id: "p1", tool_call_id: "k3", tool: "workflow_propose", reason: "Proposer le workflow du matin" }),
      ].join("") }
      return host(c)
    })
    await open("conversation/coordinator/c1")
    const context = await screen.findByRole("complementary", { name: "Contexte de la conversation" })
    const work = await within(context).findByRole("list", { name: "Travail créé dans cette conversation" })
    // Its title and state are the engine's, not the tool call's words.
    expect(within(work).getAllByRole("link").map((a) => a.textContent)).toEqual(["Payer la facture EDF de décembre (82,00 €)Tâche · à faire"])
    expect(within(work).getByRole("link").getAttribute("href")).toBe("#taches")
    expect(within(context).queryByText("Suivre le colis de la commande Fnac")).toBeNull()
    // The permission it still waits on is counted and named.
    expect(within(context).getByRole("heading", { name: /En attente de vous/ }).textContent).toBe("En attente de vous1")
    expect(within(context).getByText("Proposer le workflow du matin")).toBeTruthy()
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
  })

  it("says a conversation that created nothing has no linked work", async () => {
    serve(conversationHost())
    await open("conversation/coordinator/c1")
    const context = await screen.findByRole("complementary", { name: "Contexte de la conversation" })
    expect(await within(context).findByText("Aucune tâche ni proposition créée dans cette conversation.")).toBeTruthy()
    expect(within(context).getByText("Rien à répondre dans cette conversation.")).toBeTruthy()
    expect(within(context).queryByText("Payer la facture EDF de décembre (82,00 €)")).toBeNull()
  })

  it("lists the personas read-only with their tools, folder and conversations, each opening its own thread", async () => {
    serve(conversationHost())
    await open("personas/shopper")
    const roster = await screen.findByRole("navigation", { name: "Personas" })
    expect(within(roster).getAllByRole("link").map((a) => [a.textContent, a.getAttribute("aria-current")])).toEqual([["CCoordinateur", null], ["SShopper", "page"]])
    expect(await screen.findByRole("heading", { level: 1, name: "Shopper" })).toBeTruthy()
    const mcp = await screen.findByRole("list", { name: "Serveur MCP searxng" })
    expect(within(mcp).getByText("searxng_web_search")).toBeTruthy()
    expect(screen.getByText("/home/o/.assistant/shopper")).toBeTruthy()
    expect(screen.getByText("mock/mock-model")).toBeTruthy()
    const talks = screen.getByRole("list", { name: "Conversations avec Shopper" })
    expect(within(talks).getByRole("link", { name: "Lampe" }).getAttribute("href")).toBe("#conversation/shopper/s1")
    // Read-only: only reads were made, and no editor control is offered.
    expect(calls.filter((c) => c.method !== "GET")).toEqual([])
    expect(screen.queryByRole("button", { name: /Enregistrer/ })).toBeNull()
    fireEvent.click(screen.getByRole("button", { name: "Nouvelle conversation" }))
    expect(location.hash).toBe("#conversation/shopper")
  })

  describe("a workflow subscribed to the sample invoices", () => {
    const INVOICES = { id: "tache-par-facture", state: "enabled", mode: "parallel", active_version: 1, subscriptions: [{ kind: "demo.invoice", version: 1 }], sentence: "Quand un événement demo.invoice@1 arrive : vous crée une tâche « event.payload.subject » (factures).", failure_streak: 0 }
    const detail = { ...INVOICES, definition_hash: "c".repeat(64), outputs: [], graph: { nodes: [{ id: "event", kind: "trigger", label: "demo.invoice@1" }, { id: "invoice_task", kind: "task", label: "tâche « event.payload.subject » (factures)" }], edges: [{ from: "event", to: "invoice_task" }] } }
    const invoiceHost = (reply: (c: Call) => Reply) => {
      const host = engineHost({ paired: true })
      return (c: Call) => {
        if (c.method === "POST" && c.path === "/api/v1/demo/invoices") return reply(c)
        if (c.path.startsWith("/api/v1/workflows?")) return { status: 200, body: { items: [INVOICES, ...WORKFLOWS], watermark: 0 } }
        if (c.path === "/api/v1/workflows/tache-par-facture") return { status: 200, body: detail }
        return host(c)
      }
    }
    const fill = async () => {
      const card = await screen.findByRole("article", { name: "tache-par-facture" })
      const form = within(card).getByRole("form", { name: "Facture d’exemple pour tache-par-facture" })
      fireEvent.change(within(form).getByLabelText("Référence"), { target: { value: "F-2026-001" } })
      fireEvent.change(within(form).getByLabelText("Fournisseur"), { target: { value: "EDF" } })
      fireEvent.change(within(form).getByLabelText("Montant (€)"), { target: { value: "82,5" } })
      fireEvent.change(within(form).getByLabelText("Date d’émission"), { target: { value: "2026-12-01" } })
      fireEvent.click(within(form).getByRole("button", { name: "Envoyer une facture d’exemple (synthétique)" }))
      return card
    }

    it("sends the four fields with the CSRF header, says the run finished, and reads the workflows again", async () => {
      serve(invoiceHost(() => ({ status: 201, body: { outcome: "admitted", admission_id: 3, runs_finished: 1 } })))
      await open("workflows")
      const reads = () => calls.filter((c) => c.path === "/api/v1/workflows/tache-par-facture").length
      await screen.findByRole("article", { name: "tache-par-facture" })
      const before = reads()
      const card = await fill()
      expect(await within(card).findByText("Facture admise : 1 exécution terminée. Sa tâche est dans Tâches.")).toBeTruthy()
      const post = calls.find((c) => c.method === "POST")!
      expect(JSON.parse(post.body!)).toEqual({ reference: "F-2026-001", supplier: "EDF", amount_cents: 8250, issued_on: "2026-12-01" })
      expect(post.headers["x-assistant-request"]).toBe("1")
      await waitFor(() => expect(reads()).toBeGreaterThan(before))
      await settle()
      // Reading the workflows again keeps the card, its form and what the form said.
      const after = screen.getByRole("article", { name: "tache-par-facture" })
      expect(within(after).getByText("Facture admise : 1 exécution terminée. Sa tâche est dans Tâches.")).toBeTruthy()
      expect(within(after).getByText("Activé : il tourne à chaque facture d’exemple envoyée ci-dessous.")).toBeTruthy()
      expect(screen.getByRole("article", { name: "demo-releve-matin" }).querySelector("form")).toBeNull()
    })

    it.each([
      ["admitted", 2, "Facture admise : 2 exécutions terminées. Leurs tâches sont dans Tâches."],
      ["admitted", 0, "Facture admise, mais son exécution n’a pas pu tourner : renvoyez la même facture pour la relancer."],
      ["duplicate", 0, "Cette facture a déjà été envoyée : rien de nouveau."],
      ["duplicate", 1, "Cette facture a déjà été envoyée ; 1 exécution restée en attente est maintenant terminée. Les tâches créées sont dans Tâches."],
    ])("says what a %s invoice with %i finished run(s) did", async (outcome, runs, text) => {
      serve(invoiceHost(() => ({ status: outcome === "admitted" ? 201 : 200, body: { outcome, admission_id: 3, runs_finished: runs } })))
      await open("workflows")
      const card = await fill()
      expect(await within(card).findByText(text)).toBeTruthy()
    })

    it("does not read an answer without its count of finished runs", async () => {
      serve(invoiceHost(() => ({ status: 201, body: { outcome: "admitted", admission_id: 3 } })))
      await open("workflows")
      const card = await fill()
      expect(await within(card).findByText(/résultat inconnu/)).toBeTruthy()
    })

    it("names each field the server refused", async () => {
      serve(invoiceHost(() => ({ status: 422, problem: "invalid", errors: [{ code: "invalid_invoice", path: "amount_cents", message: "between 1 and 100000000 cents" }] })))
      await open("workflows")
      const card = await fill()
      expect(await within(card).findByText(/un champ est hors limites \(Montant : between 1 and 100000000 cents\)/)).toBeTruthy()
    })

    it("says a lost answer is unknown and that sending it again does not count it twice", async () => {
      serve(invoiceHost(() => ({ status: 504, raw: "" })))
      await open("workflows")
      const card = await fill()
      expect(await within(card).findByText(/résultat inconnu ; renvoyer la même facture ne la compte pas deux fois/)).toBeTruthy()
      expect(calls.filter((c) => c.method === "POST").length).toBe(1)
    })

    it("says a resubmission adds nothing and a changed one is refused", async () => {
      let first = true
      serve(invoiceHost(() => {
        const reply: Reply = first ? { status: 200, body: { outcome: "duplicate", admission_id: 3, runs_finished: 0 } } : { status: 409, problem: "event_conflict" }
        first = false
        return reply
      }))
      await open("workflows")
      const card = await fill()
      expect(await within(card).findByText("Cette facture a déjà été envoyée : rien de nouveau.")).toBeTruthy()
      fireEvent.click(within(card).getByRole("button", { name: "Envoyer une facture d’exemple (synthétique)" }))
      expect(await within(card).findByText(/cette référence a déjà été envoyée avec d’autres valeurs/)).toBeTruthy()
    })
  })

  it("shows each workflow's sentence and graph, each opening its own history", async () => {
    serve(engineHost({ paired: true }))
    await open("workflows")
    const matin = await screen.findByRole("article", { name: "demo-releve-matin" })
    expect(within(matin).getByText("Quand un événement demo.reading@1 arrive : écrit morning = dates.hour(now) < 12.")).toBeTruthy()
    expect(within(matin).getByText("Activé, aucune exécution automatique pour l’instant.")).toBeTruthy()
    const graph = within(matin).getByRole("list", { name: "Graphe de demo-releve-matin" })
    expect(within(graph).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "Déclencheurdemo.reading@1", "↓ outputmorning_checkmorning = dates.hour(now) < 12",
    ])
    const weekend = screen.getByRole("article", { name: "demo-releve-weekend" })
    expect(within(weekend).getByText(/weekend = dates.weekday\(now\) >= 5/, { selector: "p" })).toBeTruthy()
    expect(screen.queryByText("Pas encore branché sur le moteur")).toBeNull()

    fireEvent.click(within(matin).getByRole("button", { name: "Historique de demo-releve-matin" }))
    const history = await screen.findByRole("region", { name: "Historique de demo-releve-matin" })
    const entry = await within(history).findByRole("article", { name: "Exécution event:1:demo-releve-matin" })
    expect(within(entry).getByText("Réussie")).toBeTruthy()
    expect(within(entry).getByText("morning_check")).toBeTruthy()
    expect(within(entry).getByText("morning")).toBeTruthy()
    expect(within(entry).getByText("true")).toBeTruthy()
    expect(within(entry).getByText("Aucun effet : rien n’est sorti de l’assistant.")).toBeTruthy()
    expect(within(history).queryByText(/envoy/i)).toBeNull()
    expect(within(history).queryByText("weekend_check")).toBeNull()

    fireEvent.click(within(weekend).getByRole("button", { name: "Historique de demo-releve-weekend" }))
    const other = await screen.findByRole("region", { name: "Historique de demo-releve-weekend" })
    expect(await within(other).findByText("weekend_check")).toBeTruthy()
    expect(within(other).getByText("false")).toBeTruthy()
    expect(within(other).queryByText("morning_check")).toBeNull()
    expect(screen.queryByRole("region", { name: "Historique de demo-releve-matin" })).toBeNull()
    // Read with the cookie only, the run id escaped in its path.
    expect(calls.every((c) => c.method === "GET" || c.path === "/api/v1/pair/exchange")).toBe(true)
    expect(calls.every((c) => !("authorization" in c.headers))).toBe(true)
    expect(calls.some((c) => c.path === "/api/v1/runs/event%3A1%3Ademo-releve-matin")).toBe(true)
    // One page of the 20 newest runs, and no note when there are no more.
    expect(calls.filter((c) => c.path.startsWith("/api/v1/runs?")).map((c) => c.path)).toEqual([
      "/api/v1/runs?workflow=demo-releve-matin&limit=20", "/api/v1/runs?workflow=demo-releve-weekend&limit=20",
    ])
    expect(screen.queryByText(/d’autres existent/)).toBeNull()
  })

  it("opens only the 20 newest runs of a history and says when older ones exist", async () => {
    const host = engineHost({ paired: true })
    serve((c) => {
      const r = host(c)
      if (c.path.startsWith("/api/v1/runs?workflow=")) return { ...r!, body: { ...(r!.body as object), next_cursor: "7" } }
      return r
    })
    await open("workflows")
    const matin = await screen.findByRole("article", { name: "demo-releve-matin" })
    fireEvent.click(within(matin).getByRole("button", { name: "Historique de demo-releve-matin" }))
    const history = await screen.findByRole("region", { name: "Historique de demo-releve-matin" })
    expect(await within(history).findByText("Les 20 dernières exécutions, d’autres existent.")).toBeTruthy()
    expect(calls.filter((c) => c.path.startsWith("/api/v1/runs?")).map((c) => c.path)).toEqual(["/api/v1/runs?workflow=demo-releve-matin&limit=20"])
  })

  it("says an active version's definition is unreadable rather than that there is none", async () => {
    const host = engineHost({ paired: true })
    serve((c) => {
      const r = host(c)
      const strip = (w: Record<string, unknown>) => { const { sentence: _, graph: __, ...rest } = w; return rest }
      if (c.path.startsWith("/api/v1/workflows?")) return { status: 200, body: { items: WORKFLOWS.map(strip), watermark: 0 } }
      if (c.path.startsWith("/api/v1/workflows/")) return { ...r!, body: strip(r!.body as Record<string, unknown>) }
      return r
    })
    await open("workflows")
    const matin = await screen.findByRole("article", { name: "demo-releve-matin" })
    expect(within(matin).getByText("La définition de la version active est illisible : rien à montrer.")).toBeTruthy()
    expect(screen.queryByText(/Aucune version active/)).toBeNull()
    expect(within(matin).queryByRole("list", { name: "Graphe de demo-releve-matin" })).toBeNull()
  })

  it("shows a proposal card whole: sentence, definition as additions, no rights, eight binding digits", async () => {
    serve(engineHost({ paired: true }))
    await open("aujourdhui")
    const card = await screen.findByRole("article", { name: "Carte à décider" })
    expect(within(card).getByText(SENTENCE)).toBeTruthy()
    expect(within(card).getByText("nouveau workflow matin · version 2")).toBeTruthy()
    const lines = within(card).getByLabelText("Définition proposée (ajouts)").textContent
    expect(lines).toBe('+ {+   "id": "matin",+   "kind": "workflow"+ }')
    expect(within(card).getByText("Droits demandés : aucun")).toBeTruthy()
    expect(within(card).getByText("416ded6f")).toBeTruthy()
    expect(within(card).getByRole("button", { name: "Activer matin version 2" })).toBeTruthy()
    expect(within(card).getByRole("button", { name: "Refuser matin version 2" })).toBeTruthy()
    expect(within(card).queryByText(/pas encore branché/)).toBeNull()
  })

  for (const [button, option, notice] of [
    ["Activer", "approve", "« matin » version 2 est activé, aucune exécution automatique pour l’instant."],
    ["Refuser", "refuse", "« matin » version 2 est refusé : rien n’a été activé."],
  ] as const) {
    it(`answers ${option} with the binding shown and the CSRF header, then reads the cards again`, async () => {
      const host = engineHost({ paired: true })
      serve((c) => (c.method === "POST" && c.path === "/api/v1/cards/card-1/answer" ? { status: 200, body: { ...CARDS[0], state: option === "approve" ? "approved" : "refused" } } : host(c)))
      await open("aujourdhui")
      const reads = () => calls.filter((c) => c.path.startsWith("/api/v1/cards?")).length
      const before = reads()
      fireEvent.click(await screen.findByRole("button", { name: `${button} matin version 2` }))
      expect(await screen.findByText(notice)).toBeTruthy()
      const posts = calls.filter((c) => c.method === "POST")
      expect(posts.map((c) => c.path)).toEqual(["/api/v1/cards/card-1/answer"])
      expect(JSON.parse(posts[0].body!)).toEqual({ option, binding: BINDING })
      expect(posts[0].headers["x-assistant-request"]).toBe("1")
      expect(posts[0].headers["content-type"]).toBe("application/json")
      expect("authorization" in posts[0].headers).toBe(false)
      await waitFor(() => expect(reads()).toBeGreaterThan(before))
    })
  }

  it("says an activated workflow runs on sample invoices only when it subscribes to them", async () => {
    const host = engineHost({ paired: true })
    const definition = (subscribe: unknown, title: string) => JSON.stringify({ id: "matin", kind: "workflow", subscribe, steps: [{ id: "t", task: { create: { title, category: "demo.invoice@1" } } }] }, null, 2)
    for (const [subscribe, title, expected] of [
      [[{ event: "demo.invoice@1" }], "event.payload.subject", /il tournera à chaque facture d’exemple/],
      [[{ event: "demo.reading@1" }], "'x'", /aucune exécution automatique/],
    ] as const) {
      const card = { ...CARDS[0], change: { ...CARDS[0].change, definition: definition(subscribe, title) } }
      serve((c) => (c.method === "POST" && c.path.endsWith("/answer") ? { status: 200, body: { ...card, state: "approved" } }
        : c.path.startsWith("/api/v1/cards?") ? { status: 200, body: { items: [card], watermark: 0 } } : host(c)))
      await open("aujourdhui")
      fireEvent.click(await screen.findByRole("button", { name: "Activer matin version 2" }))
      expect(await screen.findByText(expected)).toBeTruthy()
      cleanup()
    }
  })

  it("says why an answer was refused and reads the cards again", async () => {
    const host = engineHost({ paired: true })
    serve((c) => (c.method === "POST" && c.path.endsWith("/answer") ? { status: 409, problem: "stale_base" } : host(c)))
    await open("aujourdhui")
    fireEvent.click(await screen.findByRole("button", { name: "Activer matin version 2" }))
    expect(await screen.findByText(/le workflow a changé depuis la proposition ; la carte est retirée et rien n’a été activé/)).toBeTruthy()
  })

  it("says a lost answer's result is unknown, then shows the card's actual state read again by its id", async () => {
    const host = engineHost({ paired: true })
    let committed = false
    serve((c) => {
      if (c.method === "POST" && c.path === "/api/v1/cards/card-1/answer") { committed = true; throw new TypeError("network down") }
      if (c.path === "/api/v1/cards/card-1") return { status: 200, body: { ...CARDS[0], state: committed ? "approved" : "pending", answer: "approve", surface: "web", answered_at: "2026-12-09T09:10:00Z" } }
      return host(c)
    })
    await open("aujourdhui")
    fireEvent.click(await screen.findByRole("button", { name: "Activer matin version 2" }))
    expect(await screen.findByText(/réponse envoyée sans retour du serveur.*relue : approuvée \(approve, depuis le web\)/)).toBeTruthy()
    expect(screen.queryByText(/refusé/)).toBeNull()
    expect(calls.some((c) => c.method === "GET" && c.path === "/api/v1/cards/card-1")).toBe(true)
  })

  for (const [what, reply] of [
    ["a committed answer whose body arrives truncated", { status: 200, raw: '{"id":"card-1","state":"appro' }],
    ["a gateway error that may hide a committed answer", { status: 502, raw: "<html>Bad Gateway</html>" }],
    ["a gateway timeout", { status: 504, raw: "" }],
  ] as const) {
    it(`treats ${what} as unknown: reads the card again by its id and never posts again`, async () => {
      const host = engineHost({ paired: true })
      let committed = false
      serve((c) => {
        if (c.method === "POST" && c.path === "/api/v1/cards/card-1/answer") { committed = true; return { ...reply } }
        if (c.path === "/api/v1/cards/card-1") return { status: 200, body: { ...CARDS[0], state: committed ? "approved" : "pending", answer: "approve", surface: "web", answered_at: "2026-12-09T09:10:00Z" } }
        return host(c)
      })
      await open("aujourdhui")
      fireEvent.click(await screen.findByRole("button", { name: "Activer matin version 2" }))
      expect(await screen.findByText(/Résultat inconnu pour.*relue : approuvée \(approve, depuis le web\)/)).toBeTruthy()
      expect(screen.queryByText(/non prise en compte/)).toBeNull()
      expect(calls.filter((c) => c.method === "POST").length).toBe(1)
    })
  }

  it("shows the card a 409 returns as it is now: who answered first, and how", async () => {
    const host = engineHost({ paired: true })
    serve((c) => (c.method === "POST" && c.path.endsWith("/answer")
      ? { status: 409, problem: "card_not_pending", card: { ...CARDS[0], state: "refused", surface: "telegram", answered_at: "2026-12-09T09:10:00Z" } }
      : host(c)))
    await open("aujourdhui")
    fireEvent.click(await screen.findByRole("button", { name: "Activer matin version 2" }))
    expect(await screen.findByText(/elle a déjà reçu une réponse ou son échéance est passée.*refusée \(depuis Telegram\)/)).toBeTruthy()
  })

  it("says the rights are unknown when the card does not say them, and offers no Activer", async () => {
    const host = engineHost({ paired: true })
    const unknown = { ...CARDS[0], change: { ...CARDS[0].change, rights_delta: undefined } }
    serve((c) => (c.path.startsWith("/api/v1/cards?") ? { status: 200, body: { items: [unknown], watermark: 0 } } : host(c)))
    await open("aujourdhui")
    expect(await screen.findByText("Droits demandés : inconnus")).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
  })

  it("reads only the pending cards for Today", async () => {
    serve(engineHost({ paired: true }))
    await open("aujourdhui")
    await screen.findByRole("article", { name: "Carte à décider" })
    const reads = calls.filter((c) => c.path.startsWith("/api/v1/cards?")).map((c) => c.path)
    expect(reads.length).toBeGreaterThan(0)
    expect(reads.every((p) => p.includes("state=pending"))).toBe(true)
  })

  it("offers no Activer on a card the page cannot settle: a step, a change without its rendering, or rights asked", async () => {
    const host = engineHost({ paired: true })
    const step = { ...CARDS[0], id: "s", subject: { kind: "step", run_id: "r", node_id: "n", iteration: 0 }, request: { shown: "Payer ?" }, options: ["pay"], change: undefined }
    const bare = { ...CARDS[0], id: "b", change: undefined }
    const rights = { ...CARDS[0], id: "r", change: { ...CARDS[0].change, target_id: "lecteur", rights_delta: { added: ["mail"], removed: [] } } }
    serve((c) => (c.path.startsWith("/api/v1/cards?") ? { status: 200, body: { items: [step, bare, rights], watermark: 0 } } : host(c)))
    await open("aujourdhui")
    expect(await screen.findByText("Payer ?")).toBeTruthy()
    expect(screen.getByText("Droits demandés : ajoute mail")).toBeTruthy()
    expect(screen.queryByRole("button", { name: /^Activer/ })).toBeNull()
    expect(screen.getAllByText("Cette carte ne se règle pas encore depuis cette page.")).toHaveLength(3)
  })

  it("signs this browser out with the CSRF header, then shows how to pair", async () => {
    serve(engineHost({ paired: true }))
    await open("")
    const sidebar = await screen.findByRole("navigation", { name: "Écrans" })
    fireEvent.click(within(sidebar).getByRole("button", { name: "Déconnecter ce navigateur" }))
    await waitFor(() => expect(screen.getByRole("heading", { name: "Appairer ce navigateur" })).toBeTruthy())
    const logout = calls.find((c) => c.path === "/api/v1/logout")!
    expect(logout.method).toBe("POST")
    expect(logout.headers["x-assistant-request"]).toBe("1")
  })

  it("offers sign-out in the narrow-screen header too, where the sidebar is hidden", async () => {
    serve(engineHost({ paired: true }))
    await open("")
    const header = await screen.findByRole("banner", { name: "En-tête de l’écran étroit" })
    fireEvent.click(within(header).getByRole("button", { name: "Déconnecter ce navigateur" }))
    await waitFor(() => expect(screen.getByRole("heading", { name: "Appairer ce navigateur" })).toBeTruthy())
    expect(calls.filter((c) => c.path === "/api/v1/logout")).toHaveLength(1)
  })
})

describe("engine outage", () => {
  it.each([
    ["a network failure", "network"],
    ["a 500 problem", 500],
    ["an unreadable session body", "garbage"],
  ] as const)("shows a retryable engine error on %s, never the prototype, and retry re-probes the engine", async (_, failure) => {
    let down = true
    calls = []
    const host = engineHost({ paired: true })
    vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://127.0.0.1:8711")
      calls.push({ method: init?.method ?? "GET", path: url.pathname + url.search, headers: {}, body: null })
      if (down && url.pathname === "/api/v1/session") {
        if (failure === "network") throw new TypeError("Failed to fetch")
        if (failure === 500) return new Response(JSON.stringify({ status: 500, title: "x", code: "internal" }), { status: 500, headers: { "content-type": "application/problem+json" } })
        return new Response("<html>proxy</html>", { status: 200, headers: { "content-type": "text/html" } })
      }
      if (down && url.pathname === "/api/state") return new Response("", { status: 404 })
      const r = host({ method: init?.method ?? "GET", path: url.pathname + url.search, headers: {}, body: null }) ?? { status: 404 }
      return new Response(r.body === undefined ? "" : JSON.stringify(r.body), { status: r.status, headers: { "content-type": "application/json" } })
    }))
    await open("")
    expect(await screen.findByRole("heading", { name: "Moteur injoignable" })).toBeTruthy()
    expect(screen.queryByLabelText("Avertissement prototype")).toBeNull()
    expect(screen.queryByRole("heading", { name: "Appairer ce navigateur" })).toBeNull()
    down = false
    fireEvent.click(screen.getByRole("button", { name: "Réessayer" }))
    expect(await screen.findByText(SENTENCE, { selector: "article p" })).toBeTruthy()
    expect(calls.filter((c) => c.path === "/api/v1/session")).toHaveLength(2)
  })
})

describe("prototype server", () => {
  it("keeps the prototype screens when the engine's session route does not exist", async () => {
    serve((c) => (c.path === "/api/state" ? { status: 200, body: { workflows: [], outbox: [], tasks: [], trace: [], model_configured: true, mails: [], capabilities: [] } } : undefined))
    await open("")
    expect(await screen.findByLabelText("Avertissement prototype")).toBeTruthy()
    // Positive evidence only: the session route is absent and /api/state has the prototype's shape, read once.
    expect(calls.map((c) => `${c.method} ${c.path}`)).toEqual(["GET /api/v1/session", "GET /api/state"])
  })

  it("does not take a 404 session with a foreign /api/state for the prototype", async () => {
    serve((c) => (c.path === "/api/state" ? { status: 200, body: { hello: "world" } } : undefined))
    await open("")
    expect(await screen.findByRole("heading", { name: "Moteur injoignable" })).toBeTruthy()
    expect(screen.queryByLabelText("Avertissement prototype")).toBeNull()
  })
})
