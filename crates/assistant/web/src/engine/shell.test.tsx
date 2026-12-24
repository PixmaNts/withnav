// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"

/**
 * The engine page's shell: the nav on top by default and movable, the setting kept in the browser,
 * the conversation docked beside the other screens on the thread the owner is in,
 * and a workflow's « Change it » link preparing, never sending, a message. A fake host serves synthetic data only.
 */
type Call = { method: string; path: string; body: string | null }
let calls: Call[] = []

const frame = (seq: number, kind: string, payload: unknown) => `id: ${seq}\ndata: ${JSON.stringify({ seq, kind, ts: "2026-12-12T08:00:00Z", payload })}\n\n`
const EVENTS = (marker: string) => [
  frame(0, "session.start", { agent: "coordinator", model: "mock/mock-model" }),
  frame(1, "message.received", { source: "user:http", content: `Bonjour ${marker}` }),
  frame(2, "turn.start", { turn_id: "t1" }),
  frame(3, "turn.end", { turn_id: "t1", outcome: "done" }),
].join("")
const SESSIONS: Record<string, { id: string; title: string }[]> = {
  coordinator: [{ id: "c1", title: "Bonjour" }, { id: "c2", title: "Hier" }],
  budget: [{ id: "b1", title: "Factures" }],
}

function host() {
  calls = []
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1:8711")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname + url.search, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } })
    const p = url.pathname
    if (p === "/api/v1/session") return json(200, { via: "cookie" })
    if (p === "/api/v1/tasks" || p === "/api/v1/cards") return json(200, { items: [], watermark: 0 })
    if (p === "/api/v1/timers") return json(200, { timers: [] })
    if (p === "/api/v1/notices") return json(200, { notices: [] })
    if (p === "/api/v1/missions") return json(200, { missions: [] })
    if (p === "/api/v1/personas") return json(200, { personas: [{ id: "coordinator" }, { id: "budget" }] })
    const m = p.match(/^\/api\/v1\/personas\/([^/]+)\/(.*)$/)
    if (!m) return json(404, { code: "not_found" })
    const [, persona, rest] = m
    if (rest === "conversations" && c.method === "POST") return json(201, { session_id: "c3", actor_state: "idle" })
    if (rest === "conversations/c3/messages" && c.method === "POST") return json(202, { command_id: "mock-command", actor_state: "running" })
    if (rest === "conversations" && c.method === "GET") return json(200, { sessions: (SESSIONS[persona] ?? []).map((s) => ({ ...s, live: false, agent: persona, created_at: "2026-12-11T07:00:00Z", updated_at: "2026-12-11T07:01:00Z", message_count: 2, model: "mock/mock-model", variant: null, read_only: false, resume_disabled_reason: null })) })
    const events = rest.match(/^conversations\/(\w+)\/events$/)
    if (events) return new Response(EVENTS(`marker-${events[1]}`), { status: 200, headers: { "content-type": "text/event-stream" } })
    const one = rest.match(/^conversations\/(\w+)$/)
    if (one) return json(200, { session_id: one[1], actor_state: "stopped", agent: persona, model: "mock/mock-model", current_seq: 3, read_only: false })
    if (rest.startsWith("tools")) return json(200, { persona, root: `/r/${persona}`, tools: [], conversation: null })
    if (rest === "models") return json(200, { models: [] })
    if (rest.startsWith("memory")) return json(200, { persona, enabled: false, facts: [] })
    return json(404, { code: "not_found" })
  }))
}

/** A wide screen unless `narrow`: the dock is available from 1024 px. */
function media(narrow = false) {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("min-width") ? !narrow : false, media: query,
    addEventListener: () => {}, removeEventListener: () => {},
  }))
}

const settle = () => act(async () => { for (let i = 0; i < 10; i++) await new Promise((r) => setTimeout(r, 0)) })
async function open(hash: string) {
  location.hash = hash
  vi.resetModules()
  const { App } = await import("../app")
  render(<App />)
  await settle()
}
const go = async (hash: string) => { await act(async () => { location.hash = hash; window.dispatchEvent(new HashChangeEvent("hashchange")) }); await settle() }
const shell = () => document.querySelector<HTMLElement>('[data-section="shell"]')!
const dock = () => document.querySelector<HTMLElement>('[data-section="chat-dock"]')
const hosts = () => document.querySelectorAll("[data-chat-host]")
const chatText = (root: ParentNode = document) => [...root.querySelectorAll("[data-chat-host]")].map((h) => h.shadowRoot?.textContent ?? "").join("|")
const writes = () => calls.filter((c) => c.method !== "GET")

beforeEach(() => {
  location.hash = ""
  localStorage.clear()
  history.replaceState(null, "")
  Element.prototype.getAnimations ??= () => []
  media()
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

describe("the v4 shell", () => {
  it("puts the nav on top by default, with the six screens, and keeps a moved nav for the next load without mail status UI or polling", async () => {
    host()
    await open("taches")
    expect(shell().getAttribute("data-nav")).toBe("top")
    const nav = screen.getByRole("navigation", { name: "Écrans" })
    expect(nav.getAttribute("data-section")).toBe("nav-bar")
    expect(within(nav).getAllByRole("link").map((a) => a.querySelector("span")?.textContent)).toEqual(["Aujourd’hui", "Travail", "Workflows", "Conversation", "Personas", "Administration"])
    expect(within(nav).getByRole("link", { name: /Travail/ }).getAttribute("aria-current")).toBe("page")
    expect(document.querySelector('[data-section="sources-summary"]')).toBeNull()
    expect(calls.filter((c) => c.path === "/api/v1/mail/intake")).toEqual([])
    fireEvent.click(within(nav).getByRole("button", { name: /^Thème/ }))
    const left = await waitFor(() => { const r = [...document.querySelectorAll<HTMLElement>('[data-section="layout-nav"] [role="radio"]')].find((x) => x.tagName !== "INPUT" && x.textContent === "Gauche"); expect(r).toBeTruthy(); return r! })
    fireEvent.click(left)
    expect(shell().getAttribute("data-nav")).toBe("left")
    expect(screen.getByRole("navigation", { name: "Écrans" }).getAttribute("data-section")).toBe("nav-side")
    expect(document.querySelector('[data-section="sources-summary"]')).toBeNull()
    expect(calls.filter((c) => c.path === "/api/v1/mail/intake")).toEqual([])
    expect(JSON.parse(localStorage.getItem("assistant.layout")!)).toEqual({ nav: "left", dock: false })
    cleanup()
    await open("taches")
    expect(shell().getAttribute("data-nav")).toBe("left")
    expect(writes()).toEqual([])
  })

  it("falls back to the defaults for an unreadable or invalid kept layout", async () => {
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "diagonal", dock: "yes" }))
    host()
    await open("taches")
    expect([shell().getAttribute("data-nav"), shell().getAttribute("data-dock")]).toEqual(["top", "off"])
  })

  it("widens the docked chat by its edge, keeps the width, and gives the usual one back", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1600)
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({ width: 400 } as DOMRect)
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true }))
    host()
    await open("taches")
    const edge = () => screen.getByRole("separator", { name: "Largeur du chat" })
    const width = () => shell().style.getPropertyValue("--dock-w")
    const kept = () => JSON.parse(localStorage.getItem("assistant.layout")!)
    expect(width()).toBe("")
    // jsdom has no PointerEvent with coordinates: a mouse event under the pointer's name carries them.
    const point = (type: string, clientX: number) => fireEvent(edge(), new MouseEvent(type, { bubbles: true, cancelable: true, clientX, button: 0 }))
    point("pointerdown", 1200)
    point("pointermove", 1000)
    expect(width()).toBe("600px")
    expect(kept().dockW).toBeUndefined()
    point("pointermove", 100)
    // The screen beside keeps its 416 px.
    expect(width()).toBe("1184px")
    point("pointerup", 900)
    expect([width(), kept().dockW]).toEqual(["700px", 700])
    // A gesture taken away by the browser changes nothing.
    point("pointerdown", 900); point("pointermove", 700); point("pointercancel", 700)
    expect([width(), kept().dockW]).toEqual(["700px", 700])
    // Nor does one that ends without a word, or a second finger.
    point("pointerdown", 900); point("pointermove", 700); point("lostpointercapture", 700)
    expect([width(), kept().dockW]).toEqual(["700px", 700])
    point("pointerdown", 900)
    fireEvent(edge(), Object.assign(new MouseEvent("pointermove", { bubbles: true, clientX: 500 }), { pointerId: 7 }))
    expect(width()).toBe("700px")
    point("pointercancel", 900)
    fireEvent.keyDown(edge(), { key: "ArrowLeft" })
    expect(kept().dockW).toBe(424)
    fireEvent.keyDown(edge(), { key: "Home" })
    expect(kept().dockW).toBe(320)
    cleanup()
    await open("taches")
    expect(width()).toBe("320px")
    fireEvent.doubleClick(edge())
    expect([width(), kept().dockW]).toEqual(["", undefined])
    // With the nav on the right the chat is on the left: its edge pulls the other way.
    cleanup()
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "right", dock: true }))
    await open("taches")
    fireEvent.keyDown(edge(), { key: "ArrowRight" })
    expect(kept().dockW).toBe(424)
    vi.restoreAllMocks()
  })

  it("reads a kept width, and ignores one that is no width", async () => {
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true, dockW: 512, hideDockList: true }))
    host()
    await open("taches")
    expect([shell().style.getPropertyValue("--dock-w"), within(dock()!).queryByRole("navigation", { name: "Conversations" })]).toEqual(["512px", null])
    cleanup()
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true, dockW: "calc(1px)", hideDockList: "yes" }))
    host()
    await open("taches")
    expect(shell().style.getPropertyValue("--dock-w")).toBe("")
    expect(within(dock()!).getByRole("navigation", { name: "Conversations" })).toBeTruthy()
  })

  it("hides and gives back the personas and conversations, in the dock and on the full screen apart", async () => {
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true }))
    host()
    await open("taches")
    const toggle = () => screen.getByRole("button", { name: "Personas et conversations" })
    const list = () => screen.queryByRole("navigation", { name: "Conversations" })
    expect([toggle().getAttribute("aria-expanded"), !!list()]).toEqual(["true", true])
    fireEvent.click(toggle())
    expect([toggle().getAttribute("aria-expanded"), !!list()]).toEqual(["false", false])
    cleanup()
    await open("taches")
    expect(list()).toBeNull()
    // On the Conversation screen the list is the page's, shown; the chat beside has none of its own.
    await go("conversation/coordinator/c1")
    expect(list()).toBeTruthy()
    await go("taches")
    fireEvent.click(toggle())
    expect(list()).toBeTruthy()
  })

  it("docks the conversation the owner was in beside another screen, never twice, and picks threads there in place", async () => {
    host()
    await open("conversation/coordinator/c1")
    await waitFor(() => expect(chatText()).toContain("Bonjour marker-c1"))
    const original = hosts()[0]
    // On the Conversation screen the chat beside takes another conversation, here a new one.
    fireEvent.click(screen.getAllByRole("button", { name: /Chat à côté/ })[0])
    await settle()
    expect(chatText(dock()!)).toContain("Nouvelle conversation")
    expect(hosts()).toHaveLength(2)
    await go("taches")
    expect(shell().getAttribute("data-dock")).toBe("on")
    const d = dock()!
    expect(d.getAttribute("aria-label")).toBe("Conversation à côté")
    expect(d.textContent).toContain("à côté de Travail")
    await waitFor(() => expect(chatText(d)).toContain("Bonjour marker-c1"))
    expect(hosts()).toHaveLength(1)
    expect(hosts()[0]).toBe(original)
    // The Conversation link leads back to the same thread.
    expect(within(screen.getByRole("navigation", { name: "Écrans" })).getByRole("link", { name: /Conversation/ }).getAttribute("href")).toBe("#conversation/coordinator/c1")
    // A thread picked or a persona switched in the dock never moves the screen beside.
    const row = await waitFor(() => within(d).getAllByRole("link", { name: /Hier/ })[0])
    fireEvent.click(row)
    await settle()
    expect(location.hash).toBe("#taches")
    // The page keeps its own conversation, the one the Conversation link leads back to.
    expect(within(screen.getByRole("navigation", { name: "Écrans" })).getByRole("link", { name: /Conversation/ }).getAttribute("href")).toBe("#conversation/coordinator/c1")
    await waitFor(() => expect(chatText(d)).toContain("Bonjour marker-c2"))
    const draft = hosts()[0].shadowRoot!.querySelector("textarea")!
    fireEvent.change(draft, { target: { value: "Un message en cours" } })
    // Full screen opens the Conversation screen on that thread and hides the dock.
    fireEvent.click(within(d).getByRole("button", { name: "Plein écran" }))
    await settle()
    expect(location.hash).toBe("#conversation/coordinator/c2")
    expect(dock()).toBeNull()
    expect(hosts()[0]).toBe(original)
    expect(draft.value).toBe("Un message en cours")
    expect(JSON.parse(localStorage.getItem("assistant.layout")!).dock).toBe(false)
    history.back()
    await waitFor(() => expect(location.hash).toBe("#taches"))
    expect(dock()).toBeNull()
    expect(within(screen.getByRole("navigation", { name: "Écrans" })).getByRole("link", { name: "Conversation" }).getAttribute("href")).toBe("#conversation/coordinator/c2")
    expect(writes()).toEqual([])
  })

  it("creates a thread only on explicit send, without leaving the adjacent screen", async () => {
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "right", dock: true }))
    host()
    await open("taches")
    const input = await waitFor(() => {
      const textarea = dock()?.querySelector("[data-chat-host]")?.shadowRoot?.querySelector("textarea")
      expect(textarea).toBeTruthy()
      return textarea!
    })
    expect(writes()).toEqual([])
    fireEvent.change(input, { target: { value: "Bonjour depuis le dock" } })
    await act(async () => { fireEvent.keyDown(input, { key: "Enter" }) })
    await waitFor(() => expect(writes().map((c) => c.path)).toEqual([
      "/api/v1/personas/coordinator/conversations", "/api/v1/personas/coordinator/conversations/c3/messages",
    ]))
    expect(location.hash).toBe("#taches")
    await settle()
    expect(history.state["assistant.chat-beside"]).toEqual({ persona: "coordinator", id: "c3" })
    expect(within(screen.getByRole("navigation", { name: "Écrans" })).getByRole("link", { name: "Conversation" }).getAttribute("href")).toBe("#conversation/coordinator")
  })

  it("keeps only the dock thread in history across navigation and reload, and honors explicit links", async () => {
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true }))
    host()
    await open("conversation/coordinator/c1")
    await go("taches")
    const row = await waitFor(() => within(dock()!).getAllByRole("link", { name: /Hier/ })[0])
    history.replaceState({ existing: true }, "")
    fireEvent.click(row)
    expect(location.hash).toBe("#taches")
    expect(history.state).toEqual({ existing: true, "assistant.chat-thread": { persona: "coordinator", id: "c1" }, "assistant.chat-beside": { persona: "coordinator", id: "c2" } })

    // A new screen creates a history entry; a fresh app mount on that same URL simulates reload.
    await go("aujourdhui")
    cleanup()
    await open("aujourdhui")
    await waitFor(() => expect(chatText(dock()!)).toContain("Bonjour marker-c2"))

    // Another conversation on the page leaves the one beside where it is.
    await go("conversation/budget/b1")
    await go("taches")
    expect(history.state["assistant.chat-thread"]).toEqual({ persona: "budget", id: "b1" })
    await waitFor(() => expect(chatText(dock()!)).toContain("Bonjour marker-c2"))
    expect(writes()).toEqual([])
  })

  it("hides the dock with its close button, and never mounts it on a phone", async () => {
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true }))
    host()
    await open("taches")
    expect(dock()).toBeTruthy()
    fireEvent.click(within(dock()!).getByRole("button", { name: "Masquer le chat" }))
    expect(dock()).toBeNull()
    cleanup()
    media(true)
    localStorage.setItem("assistant.layout", JSON.stringify({ nav: "top", dock: true }))
    await open("taches")
    expect(dock()).toBeNull()
    expect(hosts()).toHaveLength(0)
    expect(screen.getByRole("navigation", { name: "Onglets" })).toBeTruthy()
  })
})

describe("a workflow's « Change it » link", () => {
  const textarea = () => document.querySelector("[data-chat-host]")!.shadowRoot!.querySelector("textarea")!

  it("opens the Coordinator with the message prepared, naming the workflow, and sends nothing", async () => {
    host()
    await open(`conversation/coordinator?workflow=${encodeURIComponent("factures/cantine")}`)
    const prompt = await waitFor(() => { const el = document.querySelector<HTMLElement>('[data-section="workflow-prompt"]'); expect(el).toBeTruthy(); return el! })
    expect(prompt.textContent).toContain("factures/cantine")
    await waitFor(() => expect(textarea().value).toBe("Je voudrais modifier le workflow « factures/cantine » : "))
    expect(writes()).toEqual([])
  })

  it("keeps what the owner already typed, and adds the reference only on request", async () => {
    host()
    await open("conversation/coordinator")
    await waitFor(() => expect(textarea()).toBeTruthy())
    fireEvent.change(textarea(), { target: { value: "Mon brouillon" } })
    await go("conversation/coordinator?workflow=matin")
    const prompt = await waitFor(() => { const el = document.querySelector<HTMLElement>('[data-section="workflow-prompt"]'); expect(el?.textContent).toContain("Votre texte en cours est gardé tel quel."); return el! })
    expect(textarea().value).toBe("Mon brouillon")
    fireEvent.click(within(prompt).getByRole("button", { name: "Ajouter la référence" }))
    await waitFor(() => expect(textarea().value).toBe("Mon brouillon Je voudrais modifier le workflow « matin » : "))
    expect(writes()).toEqual([])
  })
})
