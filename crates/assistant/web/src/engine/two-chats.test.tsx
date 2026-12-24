// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * The Conversation screen while the chat is kept beside: the page's conversation on the left, the one beside on the
 * right, never the same one twice, and nothing of one reaching the other. A fake host serves synthetic data only.
 */
type Call = { method: string; path: string; body: string | null }
let calls: Call[] = []
let asking = new Set<string>()
let deleted = new Set<string>()
let running = new Set<string>()
let held: Promise<void> | null = null
let refused = false
let made = 0

const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-12T08:00:00Z", payload })}\n\n`
const events = (id: string) => [
  frame(0, "session.start", { agent: "coordinator", model: "mock/mock-model" }),
  frame(1, "message.received", { source: "user:http", content: `Bonjour marker-${id}` }),
  frame(2, "turn.start", { turn_id: "t1" }),
  ...(running.has(id) ? [] : asking.has(id) ? [frame(3, "permission.requested", { request_id: `p-${id}`, turn_id: "t1", call_id: "k1", tool: "bash", arguments: "{\"command\":\"ls\"}", agent: "coordinator" })] : [frame(3, "turn.end", { turn_id: "t1", outcome: "done" })]),
].join("")

function host() {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } })
    const p = url.pathname
    if (p === "/api/v1/session") return json(200, { via: "cookie" })
    if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
    if (p === "/api/v1/timers") return json(200, { timers: [] })
    if (p === "/api/v1/notices") return json(200, { notices: [] })
    if (p === "/api/v1/missions") return json(200, { missions: [] })
    if (p === "/api/v1/personas") return json(200, { personas: [{ id: "coordinator" }] })
    const m = p.match(/^\/api\/v1\/personas\/([^/]+)\/(.*)$/)
    if (!m) return json(404, { code: "not_found" })
    const [, persona, rest] = m
    if (rest === "conversations" && c.method === "GET") return json(200, { sessions: ["c1", "c2"].filter((id) => !deleted.has(id)).map((id) => ({ id, title: `Fil ${id}`, live: true, agent: persona, created_at: "2026-12-11T07:00:00Z", updated_at: "2026-12-11T07:01:00Z", message_count: 2, model: "mock/mock-model", variant: null, read_only: false, resume_disabled_reason: null })) })
    if (/^conversations\/\w+\/stop$/.test(rest)) return json(202, {})
    if (held && rest.endsWith("/messages")) await held
    if (rest === "conversations" && c.method === "POST") return refused ? json(503, { code: "inbox_full" }) : json(201, { session_id: `n${++made}`, actor_state: "idle" })
    const sent = rest.match(/^conversations\/(\w+)\/messages$/)
    if (sent) return json(202, { command_id: "m", actor_state: "running" })
    const stream = rest.match(/^conversations\/(\w+)\/events$/)
    if (stream) return new Response(events(stream[1]), { status: 200, headers: { "content-type": "text/event-stream" } })
    const one = rest.match(/^conversations\/(\w+)$/)
    if (one && c.method === "DELETE") { deleted.add(one[1]); return new Response(null, { status: 204 }) }
    if (one) return json(200, { session_id: one[1], actor_state: "idle", agent: persona, model: "mock/mock-model", current_seq: 3, read_only: false })
    if (rest.startsWith("tools")) return json(200, { persona, root: `/r/${persona}`, tools: [], conversation: null })
    if (rest === "models") return json(200, { models: [] })
    if (rest.startsWith("memory")) return json(200, { persona, enabled: false, facts: [] })
    return json(404, { code: "not_found" })
  }))
}

/** A screen `width` px wide: every `min-width` query is answered from it. */
let width = 1600
const followers = new Set<() => void>()
const resize = async (to: number) => { width = to; await act(async () => { followers.forEach((l) => l()) }); await settle() }
function media() {
  followers.clear()
  vi.stubGlobal("matchMedia", (query: string) => ({
    get matches() { const at = query.match(/min-width:\s*(\d+)px/); return at ? width >= Number(at[1]) : false },
    media: query, addEventListener: (_: string, l: () => void) => followers.add(l), removeEventListener: (_: string, l: () => void) => followers.delete(l),
  }))
}

const settle = () => act(async () => { for (let i = 0; i < 12; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  // The entry a reload finds: setting the address made a new one.
  if (kept) history.replaceState({ "assistant.chat-beside": { persona: "coordinator", id: kept } }, "")
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const go = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }

const panes = () => [...document.querySelectorAll<HTMLElement>("[data-chat-pane]")]
const shown = () => panes().filter((p) => !p.hasAttribute("data-away"))
const left = () => shown().find((p) => p.dataset.section === "chat-full")!
const right = () => shown().find((p) => p.dataset.section === "chat-dock")!
const root = (pane: HTMLElement) => pane.querySelector("[data-chat-host]")!.shadowRoot!
const text = (pane: HTMLElement) => root(pane).textContent ?? ""
const area = (pane: HTMLElement) => root(pane).querySelector("textarea")!
const type = (pane: HTMLElement, value: string) => act(async () => { fireEvent.change(area(pane), { target: { value } }) })
/** Picks a conversation in the side chat's own list, opened from its header when it has no column. */
async function pickRight(title: string, role: "link" | "button" = "link") {
  const pane = right()
  fireEvent.click(within(pane).getByRole("button", { name: "Conversations" }))
  // Found by its element: jsdom takes the sheet still sliding in for hidden.
  const list = await waitFor(() => { const el = document.querySelector<HTMLElement>(".cn-sheet-content"); expect(el).toBeTruthy(); return el! })
  fireEvent.click(within(list).getByRole(role, { name: new RegExp(title), hidden: true }))
  await settle()
}

let kept: string | null = null
const beside = (id: string) => { kept = id }

beforeEach(() => {
  location.hash = ""
  localStorage.clear()
  history.replaceState(null, "")
  localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true }))
  width = 1600
  kept = null
  asking = new Set()
  deleted = new Set()
  running = new Set()
  held = null
  refused = false
  made = 0
  Element.prototype.getAnimations ??= () => []
  Element.prototype.scrollIntoView ??= () => {}
  media()
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("two chats on the Conversation screen", () => {
  it("shows the page's conversation on the left and the one beside on the right, each with its own composer", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    expect(shown()).toHaveLength(2)
    await waitFor(() => expect([text(left()).includes("marker-c1"), text(right()).includes("marker-c2")]).toEqual([true, true]))
    expect([text(left()).includes("marker-c2"), text(right()).includes("marker-c1")]).toEqual([false, false])
    await type(left(), "à gauche")
    await type(right(), "à droite")
    expect([area(left()).value, area(right()).value]).toEqual(["à gauche", "à droite"])
    // Sent from the side, it reaches the side's conversation alone.
    await act(async () => { fireEvent.keyDown(area(right()), { key: "Enter" }) })
    await settle()
    expect(calls.filter((c) => c.method === "POST").map((c) => c.path)).toEqual(["/api/v1/personas/coordinator/conversations/c2/messages"])
    expect(area(left()).value).toBe("à gauche")
  })

  it("moves the side chat to the one last used when the left opens what is beside, losing nothing typed", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    await type(left(), "brouillon c1")
    await type(right(), "brouillon c2")
    await go("conversation/coordinator/c2")
    expect(location.hash).toBe("#conversation/coordinator/c2")
    await waitFor(() => expect([text(left()).includes("marker-c2"), text(right()).includes("marker-c1")]).toEqual([true, true]))
    expect([area(left()).value, area(right()).value]).toEqual(["brouillon c2", "brouillon c1"])
  })

  it("moves the left one when the side picks what is on the left, and the address follows the left", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    await type(left(), "brouillon c1")
    await type(right(), "brouillon c2")
    await pickRight("Fil c1")
    expect(location.hash).toBe("#conversation/coordinator/c2")
    await waitFor(() => expect([text(left()).includes("marker-c2"), text(right()).includes("marker-c1")]).toEqual([true, true]))
    expect([area(left()).value, area(right()).value]).toEqual(["brouillon c2", "brouillon c1"])
  })

  it("starts a new one beside when no other conversation was used, keeping what was typed with its conversation", async () => {
    host()
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: false }))
    await open("conversation/coordinator/c1")
    await type(left(), "brouillon")
    fireEvent.click(screen.getByRole("button", { name: /Chat à côté/ }))
    await settle()
    expect(shown()).toHaveLength(2)
    expect(area(left()).value).toBe("brouillon")
    expect(text(right())).toContain("Nouvelle conversation")
    expect(location.hash).toBe("#conversation/coordinator/c1")
  })

  it("keeps both drafts through another screen and back", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    await type(left(), "brouillon c1")
    await type(right(), "brouillon c2")
    await go("taches")
    expect(shown()).toHaveLength(1)
    expect([text(right()).includes("marker-c2"), area(right()).value]).toEqual([true, "brouillon c2"])
    // The nav leads back to the page's own conversation, the one beside staying beside.
    expect(within(screen.getByRole("navigation", { name: "Écrans" })).getByRole("link", { name: /Conversation/ }).getAttribute("href")).toBe("#conversation/coordinator/c1")
    await go("conversation/coordinator/c1")
    expect([area(left()).value, area(right()).value]).toEqual(["brouillon c1", "brouillon c2"])
  })

  it("keeps what was typed beside while the window is too narrow for a chat beside", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    await type(right(), "brouillon c2")
    await resize(390)
    expect(shown()).toHaveLength(1)
    await resize(1600)
    expect(area(right()).value).toBe("brouillon c2")
  })

  it("keeps the chat beside on the right with the nav on the right, its edge pulling that way", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1600)
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ width: 500 } as DOMRect)
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "right", dock: true }))
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    fireEvent.keyDown(within(right()).getByRole("separator", { name: "Largeur du chat" }), { key: "ArrowLeft" })
    expect(JSON.parse(localStorage.getItem("assistant.layout")!).dockW).toBe(524)
    vi.restoreAllMocks()
  })

  it("keeps both chats in the Tab order, which a grid item out of it would not", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    expect(shown().map((p) => p.getAttribute("tabindex"))).toEqual([null, null])
  })

  it("shows one alone where both would not stay readable, the other a press away", async () => {
    width = 1024
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "left", dock: true }))
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    expect(shown()).toHaveLength(1)
    await waitFor(() => expect(text(shown()[0])).toContain("marker-c1"))
    fireEvent.click(within(shown()[0]).getByRole("button", { name: "Chat à côté" }))
    await settle()
    expect(shown()).toHaveLength(1)
    await waitFor(() => expect(text(shown()[0])).toContain("marker-c2"))
    expect(location.hash).toBe("#conversation/coordinator/c1")
    fireEvent.click(within(shown()[0]).getByRole("button", { name: "Conversation de la page" }))
    await settle()
    expect(text(shown()[0])).toContain("marker-c1")
  })

  it("shows two at 1024 px with the nav on top, and one on a phone", async () => {
    width = 1024
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    expect(shown()).toHaveLength(2)
    cleanup()
    width = 390
    await open("conversation/coordinator/c1")
    expect(panes()).toHaveLength(1)
  })

  it("gives the place back when the side chat is closed, and remembers it", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    fireEvent.click(within(right()).getByRole("button", { name: "Masquer le chat" }))
    await settle()
    expect(panes()).toHaveLength(1)
    expect(JSON.parse(localStorage.getItem("assistant.layout")!).dock).toBe(false)
    expect(location.hash).toBe("#conversation/coordinator/c1")
    fireEvent.click(screen.getByRole("button", { name: /Chat à côté/ }))
    await settle()
    await waitFor(() => expect(text(right())).toContain("marker-c2"))
  })

  it("lets a card take the keyboard only in the chat he is in", async () => {
    beside("c2")
    asking = new Set(["c2"])
    host()
    await open("conversation/coordinator/c1")
    const allow = () => [...root(right()).querySelectorAll("button")].find((b) => b.textContent === "Autoriser une fois")
    await waitFor(() => expect(root(right()).querySelector(".perm .actions button")).toBeTruthy())
    expect(root(right()).activeElement).toBeNull()
    expect(allow()).not.toBe(document.activeElement)
  })

  it("gives the card of the page's chat the keyboard, as when it is alone", async () => {
    beside("c2")
    asking = new Set(["c1"])
    host()
    await open("conversation/coordinator/c1")
    await waitFor(() => expect(root(left()).activeElement?.closest(".perm")).toBeTruthy())
  })

  it("moves the side chat off a conversation deleted from the left", async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    fireEvent.click(within(left()).getAllByRole("button", { name: "Supprimer la conversation Fil c2" })[0])
    const confirm = await waitFor(() => within(root(left()).querySelector<HTMLElement>(".wn-chat")!).getByRole("button", { name: "Supprimer la conversation" }))
    await act(async () => { confirm.click() })
    await settle()
    expect(text(right())).not.toContain("marker-c2")
    expect(text(right())).toContain("Nouvelle conversation")
    expect(location.hash).toBe("#conversation/coordinator/c1")
  })

  it("stops the turn of the chat whose button was pressed, and no other", async () => {
    beside("c2")
    running = new Set(["c1", "c2"])
    host()
    await open("conversation/coordinator/c1")
    const stop = () => [...root(right()).querySelectorAll("button")].find((b) => /Stop|Arrêter/.test(b.getAttribute("aria-label") ?? b.textContent ?? ""))!
    await waitFor(() => expect(stop()).toBeTruthy())
    await act(async () => { stop().click() })
    await settle()
    expect(calls.filter((c) => c.method === "POST").map((c) => c.path)).toEqual(["/api/v1/personas/coordinator/conversations/c2/stop"])
  })

  it("counts what waits in each chat once in the badge", async () => {
    beside("c2")
    asking = new Set(["c1", "c2"])
    host()
    await open("conversation/coordinator/c1")
    const badge = () => within(screen.getByRole("navigation", { name: "Écrans" })).getByRole("link", { name: /Conversation/ }).textContent
    await waitFor(() => expect(badge()).toContain("2 pour vous"))
  })
})

/** What he types belongs to the conversation he types it in, wherever that one is shown. */
describe("a conversation's draft", () => {
  const two = async () => {
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    await type(left(), "one")
    await type(right(), "two")
  }
  const posted = () => calls.filter((c) => c.method === "POST").map((c) => [c.path.split("/")[6], JSON.parse(c.body!).content[0].text])

  it("is shown and sent with its own conversation on a narrowed window", async () => {
    await two()
    await resize(390)
    await go("conversation/coordinator/c2")
    expect(area(shown()[0]).value).toBe("two")
    await act(async () => { fireEvent.keyDown(area(shown()[0]), { key: "Enter" }) })
    await settle()
    expect(posted()).toEqual([["c2", "two"]])
    await resize(1600)
    expect([area(left()).value, area(right()).value]).toEqual(["", "one"])
  })

  it("stays in view when the one chat shown beside picks the page's conversation", async () => {
    width = 1024
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "left", dock: true }))
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    await type(shown()[0], "one")
    fireEvent.click(within(shown()[0]).getByRole("button", { name: "Chat à côté" }))
    await settle()
    await type(shown()[0], "two")
    await pickRight("Fil c1")
    expect([text(shown()[0]).includes("marker-c1"), area(shown()[0]).value]).toEqual([true, "one"])
    fireEvent.click(within(shown()[0]).getByRole("button", { name: "Conversation de la page" }))
    await settle()
    expect(area(shown()[0]).value).toBe("two")
  })

  it("is there again when the chat beside is closed and reopened", async () => {
    await two()
    fireEvent.click(within(right()).getByRole("button", { name: "Masquer le chat" }))
    await settle()
    fireEvent.click(screen.getByRole("button", { name: /Chat à côté/ }))
    await settle()
    expect([area(left()).value, area(right()).value]).toEqual(["one", "two"])
  })

  it("goes with its conversation when that one is deleted", async () => {
    await two()
    fireEvent.click(within(left()).getAllByRole("button", { name: "Supprimer la conversation Fil c2" })[0])
    const confirm = await waitFor(() => within(root(left()).querySelector<HTMLElement>(".wn-chat")!).getByRole("button", { name: "Supprimer la conversation" }))
    await act(async () => { confirm.click() })
    await settle()
    expect([text(right()).includes("Nouvelle conversation"), area(right()).value, area(left()).value]).toEqual([true, "", "one"])
  })

  it("does not follow him to another conversation with one chat only, and waits for him", async () => {
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: false }))
    host()
    await open("conversation/coordinator/c1")
    await type(left(), "one")
    await go("conversation/coordinator/c2")
    expect(area(left()).value).toBe("")
    await go("taches")
    await go("conversation/coordinator/c1")
    expect(area(left()).value).toBe("one")
  })

  it("is not sent twice by leaving the page while it is on its way", async () => {
    // One chat only: leaving the page takes its composer away.
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: false }))
    host()
    await open("conversation/coordinator/c1")
    await type(left(), "one")
    let release = () => {}
    held = new Promise((done) => { release = done })
    await act(async () => { fireEvent.keyDown(area(left()), { key: "Enter" }) })
    await settle()
    await go("taches")
    await go("conversation/coordinator/c1")
    await act(async () => { fireEvent.keyDown(area(left()), { key: "Enter" }) })
    await act(async () => { release() })
    await settle()
    expect(posted()).toEqual([["c1", "one"]])
    expect(area(left()).value).toBe("")
  })
})

describe("two new conversations at once", () => {
  const both = async () => {
    host()
    await open("conversation/coordinator")
  }
  const posted = () => calls.filter((c) => c.method === "POST" && c.path.endsWith("/messages")).map((c) => [c.path.split("/")[6], JSON.parse(c.body!).content[0].text])
  const enter = (pane: HTMLElement) => fireEvent.keyDown(area(pane), { key: "Enter" })

  it("separates new drafts", async () => {
    await both()
    await type(left(), "private")
    expect(area(right()).value).toBe("")
  })

  it("finds each its own draft again after a saved conversation in both", async () => {
    await both()
    await type(left(), "one")
    await type(right(), "two")
    await go("conversation/coordinator/c1")
    await pickRight("Fil c2")
    await pickRight("^Nouvelle conversation", "button")
    expect(area(right()).value).toBe("two")
    await go("conversation/coordinator")
    expect([area(left()).value, area(right()).value]).toEqual(["one", "two"])
  })

  it("sends each its own text when both are sent at the same moment", async () => {
    await both()
    await type(left(), "gauche")
    await type(right(), "droite")
    await act(async () => { enter(left()); enter(right()) })
    await settle()
    expect(posted().sort()).toEqual([["n1", "gauche"], ["n2", "droite"]])
    expect([area(left()).value, area(right()).value]).toEqual(["", ""])
  })

  it("keeps the text where it was typed when the creation is refused", async () => {
    refused = true
    await both()
    await type(left(), "gauche")
    await act(async () => { enter(left()) })
    await settle()
    expect([posted(), area(left()).value, area(right()).value]).toEqual([[], "gauche", ""])
  })

  it("follows an explicit side link", async () => {
    width = 1024
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "left", dock: true }))
    beside("c2")
    host()
    await open("conversation/coordinator/c1")
    fireEvent.click(left().querySelector("[data-action=chat-other]")!)
    await settle()
    await go("conversation/coordinator/c2")
    expect(text(shown()[0])).toContain("marker-c2")
  })
})
