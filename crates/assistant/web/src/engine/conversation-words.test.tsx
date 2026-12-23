// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react"

/**
 * The Conversation tab reuses nav's chat, whose own words are English. Here the composer, its slash list, the model
 * picker, tool rows and the delete confirmation are rendered and every visible or spoken string must be French.
 */
const reply = (status: number, body?: unknown) => new Response(JSON.stringify(body ?? {}), { status, headers: { "content-type": "application/json" } })
const event = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, occurred_at: "2026-12-11T08:00:00Z", payload })}\n\n`
const EVENTS = [
  event(1, "message.received", { source: "user:http", content: "Lis la note" }),
  event(2, "turn.start", { turn_id: "t1", task_id: "k" }),
  event(3, "tool.pre_call", { tool_call_id: "c1", name: "read", args: { path: "note.txt" } }),
  event(4, "tool.post_call", { tool_call_id: "c1", name: "read", status: "ok", output: "un\ndeux" }),
  event(5, "model.changed", { new: { model: "mock/sees" }, reason: "model" }),
  event(6, "context.compacted", { estimate_before: 2000, estimate_after: 1000 }),
].join("")

function host(stream: () => string = () => EVENTS) {
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    if (url.pathname === "/api/v1/session") return reply(200, { via: "cookie", expires_at: "2027-01-08T09:00:00Z" })
    if (url.pathname === "/api/v1/personas") return reply(200, { personas: [{ id: "coordinator" }] })
    const at = url.pathname.match(/^\/api\/v1\/personas\/(\w+)\/(.+)$/)
    if (!at) return reply(200, { items: [], watermark: 0 })
    const [, persona, rest] = at
    const row = { id: "c1", title: "Note", created_at: "2026-12-11T08:00:00Z", updated_at: "2026-12-11T08:01:00Z", message_count: 1, agent: persona, model: "mock/sees", variant: null, live: true, read_only: false, resume_disabled_reason: null }
    if (rest === "tools") return reply(200, { persona, root: "/home/o/Documents", tools: [{ name: "read", kind: "native" }], conversation: null })
    if (rest === "definition") return reply(200, { access: "full", model: { effective: "mock/sees" }, mcp: { servers: [] } })
    if (rest === "models") return reply(200, { default_agent: persona, models: [{ name: "mock/sees", gateway: "mock", provider_group: "mock", upstream_id: "sees", api: "chat", supports_tools: true, supports_parallel_tool_calls: true, context_window: 128000 }] })
    if (rest === "conversations") return reply(200, { sessions: [row] })
    if (rest === "conversations/c1/events") return new Response(stream(), { status: 200, headers: { "content-type": "text/event-stream" } })
    if (/^conversations\/\w+$/.test(rest)) return reply(200, { session_id: "c1", actor_state: "running", agent: persona, model: "mock/sees", variant: null, current_seq: 6, read_only: false, resume_disabled_reason: null })
    return reply(404, {})
  }))
}

const settle = () => act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)) })
const shadow = () => document.querySelector("[data-chat-host]")!.shadowRoot!.querySelector<HTMLElement>(".wn-chat")!

/** Everything the owner reads or hears: the text, and each label, hint and placeholder. */
const words = () => {
  const root = shadow()
  const text: string[] = []
  const walk = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) text.push(node.textContent ?? "")
    if (node instanceof Element) for (const name of ["aria-label", "title", "placeholder"]) if (node.hasAttribute(name)) text.push(node.getAttribute(name)!)
    node.childNodes.forEach(walk)
  }
  walk(root)
  return text.join(" | ")
}
const ENGLISH = /\b(Send|Stop|Message cognition|Model for this session|Model and variant|Search models|Chat models|models|Variant|No variant|none offered|unassigned|Active|from the server|no variants|variants|tools|parallel|lines?|running|done|Commands|Choose|Start a new|Load a skill|Browse|this session|Cancel|Context compacted|Model:)\b/

beforeEach(() => {
  location.hash = "conversation/coordinator/c1"
  Element.prototype.getAnimations ??= () => []
  Element.prototype.scrollIntoView ??= () => {}
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

it("words the composer, the slash list, the model picker, tool rows and confirmations in French", async () => {
  host()
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
  const chat = within(shadow())
  const box = chat.getByRole<HTMLTextAreaElement>("textbox")
  await waitFor(() => expect(chat.getByRole("button", { name: "Arrêter" })).toBeTruthy())
  expect(shadow().querySelector(".tool .meta")!.textContent).toBe("2 lignes")
  // The page hides the badge and writes the persona's name itself: the product's name must stay inside the badge.
  const byline = shadow().querySelector(".msg-cog > .byline")!
  expect([...byline.childNodes].map((node) => (node as Element).className)).toEqual(["crew"])
  expect(words()).not.toMatch(ENGLISH)

  fireEvent.change(box, { target: { value: "bonjour" } })
  expect(chat.getByRole("button", { name: "Envoyer" })).toBeTruthy()
  fireEvent.change(box, { target: { value: "/" } })
  expect(chat.getByRole("listbox", { name: "Commandes" })).toBeTruthy()
  expect(words()).not.toMatch(ENGLISH)
  fireEvent.change(box, { target: { value: "" } })

  await act(async () => { shadow().querySelector<HTMLButtonElement>(".chip.model")!.click() })
  await settle()
  expect(chat.getByRole("dialog", { name: "Modèle de cette conversation" })).toBeTruthy()
  expect(chat.getByRole("combobox", { name: "Chercher un modèle" })).toBeTruthy()
  expect(words()).not.toMatch(ENGLISH)
})

it("keeps what was received of a reply the service's end cut, says so, and takes the next message", async () => {
  const start = [event(1, "message.received", { source: "user:http", content: "Raconte" }), event(2, "turn.start", { turn_id: "t1", task_id: "k" })].join("")
  const delta = event(3, "llm.delta", { turn_id: "t1", step_id: "s1", delta: { delta_type: "text", text: "Il était une fois" } })
  const end = [
    event(3, "llm.response", { turn_id: "t1", step_id: "s1", message: { text: "Il était une fois" } }),
    event(4, "turn.end", { turn_id: "t1", outcome: "interrupted", duration_ms: 0 }),
    event(5, "session.end", { reason: "the server stopped", final_seq: 5 }),
  ].join("")
  // The page had read further than what the killed service stored: it is told to read everything again.
  const streams = [start + delta + event(9, "context.updated", {}), "event: resync\ndata: cursor out of range\n\n"]
  host(() => streams.shift() ?? start + end)
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
  const chat = within(shadow())
  await waitFor(() => expect(chat.getByText("Réponse interrompue avant la fin.")).toBeTruthy(), { timeout: 3000 })
  expect(chat.getAllByText("Il était une fois")).toHaveLength(1)
  expect(chat.queryByRole("button", { name: "Arrêter" })).toBeNull()
  expect(chat.getByRole("button", { name: "Envoyer" })).toBeTruthy()
})

it("says in French that the conversation no longer fits the model", async () => {
  host(() => [
    event(1, "message.received", { source: "user:http", content: "Bonjour" }), event(2, "turn.start", { turn_id: "t1", task_id: "k" }),
    event(3, "turn.end", { turn_id: "t1", outcome: "error", error: { code: "compaction", message: "the conversation outgrew the model's context window: /compact cannot help either" } }),
  ].join(""))
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
  await waitFor(() => expect(within(shadow()).getByText(/^La conversation ne tient plus dans le contexte du modèle\./)).toBeTruthy())
})
