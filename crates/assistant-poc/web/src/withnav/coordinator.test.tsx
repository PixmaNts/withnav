// @vitest-environment jsdom
/// <reference types="node" />
import { readFileSync } from "node:fs"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { App } from "../app"
import { CHAT_COLUMN } from "../screens/coordinator"
import { Markdown, safeHref } from "../lib/markdown"
import { setConnection } from "./connection"
import { DISCOVERY_PATH } from "./bootstrap"
import { BACKOFF } from "./sse"
import {
  ASK, FINAL, MOCK_PROPOSE_TOOL, MockStream, OPENING, PROPOSAL_OUTPUT, STEP, TURN, WRITE_ARGS, afterPermission, agentState, envelope, frame, ownerMessage, permissionRequested,
  permissionResolved, scenario, sessionStart, textDelta, toolPost, toolPre, turnEnd, turnStart,
} from "./mock"
import type { Envelope } from "./types"

// ── Fake prototype + WithNav servers ────────────────────────────────────────────────────────────────────────────

type Call = { method: string; origin: string; path: string; body: string | null; headers: Headers }
type Reply = { status: number; body?: unknown } | "network" | Response
let calls: Call[] = []
let stream: MockStream
let streamStatus = 200
const SID = "01MOCKSESS10N0000000000000"
const S = `/v1/sessions/${SID}`
const STATE = { workflows: [], outbox: [], tasks: [], trace: [], mails: [], model_configured: true, capabilities: ["conversation", "coordinator"] }

function serve(extra?: (c: Call) => Reply | undefined, state: object = STATE) {
  calls = []
  stream = new MockStream()
  streamStatus = 200
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1")
    const c: Call = { method: init?.method ?? "GET", origin: url.origin, path: url.pathname, body: typeof init?.body === "string" ? init.body : null, headers: new Headers(init?.headers) }
    calls.push(c)
    const e = extra?.(c)
    if (e === "network") throw new TypeError("Failed to fetch")
    if (e instanceof Response) return e
    if (e) return new Response(e.body === undefined ? null : JSON.stringify(e.body), { status: e.status })
    if (c.path === `${S}/events`) return stream.respond(init, streamStatus)
    const r = c.path === "/api/state" ? { status: 200, body: state }
      : c.path === S && c.method === "GET" ? { status: 200, body: { session_id: SID, actor_state: "idle", current_seq: 0, workspace: "/home/owner/.assistant" } }
      : c.path === "/api/conversation" ? { status: 200, body: { messages: [] } }
        : c.path === `${S}/messages` ? { status: 200, body: { command_id: "C", accepted: true, actor_state: "running" } }
          : c.path === `${S}/stop` ? { status: 200, body: { accepted: true, actor_state: "idle" } }
            : c.path.startsWith(`${S}/permissions/`) ? { status: 200, body: { accepted: true } }
              : (c.path === "/api/approve" || c.path === "/api/refuse") && c.method === "POST" ? { status: 200, body: state }
              : { status: 404, body: undefined }
    return new Response(r.body === undefined ? "" : JSON.stringify(r.body), { status: r.status })
  }))
}
const posts = (rest?: string) => calls.filter((c) => c.method === "POST" && (rest === undefined || c.path === `${S}${rest}` || c.path === rest))
// The recorded server streams at the repository root (the tests run from crates/assistant-poc/web).
const fixture = (name: string) => readFileSync(`${process.cwd()}/../../../tests/fixtures/events/${name}`, "utf8")

beforeEach(() => {
  location.hash = ""
  Element.prototype.scrollIntoView = () => {}
  // jsdom never runs animation frames; the stream hook batches envelopes per frame, so a frame is a timer here.
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => setTimeout(() => cb(performance.now()), 0) as unknown as number)
  vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id))
  BACKOFF.startMs = 5
  BACKOFF.maxMs = 20
  // The connection is injected, never guessed: here with a test credential to prove it is what the requests carry.
  setConnection({ base: "", sessionId: SID, headers: () => ({ authorization: "Bearer test-token" }) })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); setConnection(null) })

const settle = () => act(async () => { for (let i = 0; i < 6; i++) await new Promise((r) => setTimeout(r, 0)) })
async function openChat(initial: Envelope[] = [envelope(0, "session.start", sessionStart())]) {
  location.hash = "conversation"
  render(<App />)
  await screen.findByRole("heading", { name: "Coordinateur" })
  await waitFor(() => expect(stream.open).toBe(true))
  await push(...initial)
}
const push = async (...es: Envelope[]) => { await act(async () => { stream.send(...es) }); await settle() }
const composer = () => screen.getByLabelText("Message au coordinateur") as HTMLTextAreaElement
const log = () => screen.getByRole("region", { name: "Conversation avec le coordinateur" })
const body = (c: Call) => JSON.parse(c.body ?? "null")

// ── Gate ────────────────────────────────────────────────────────────────────────────────────────────────────────

describe("Coordinator chat: production entry", () => {
  const PAGE = "http://127.0.0.1"
  let codes = 0
  let discovery: (c: Call) => Reply
  let exchange: (c: Call) => Reply
  let summary: (c: Call) => Reply | undefined
  const pairing = (c: Call): Reply | undefined =>
    c.path === DISCOVERY_PATH ? discovery(c)
      : c.path === "/v1/pair/exchange" && c.method === "POST" ? exchange(c)
        : c.path === S && c.method === "GET" ? summary(c) : undefined
  beforeEach(() => {
    // The shipped page: no injected connection, everything comes from /api/coordinator/connect.
    setConnection(null)
    codes = 0
    discovery = () => ({ status: 200, body: { pairing_code: `code-${++codes}`, session_id: SID } })
    exchange = () => ({ status: 200, body: { credential: `cred-${codes}`, expires_at: new Date(Date.now() + 12 * 3600_000).toISOString() } })
    summary = () => undefined
  })
  afterEach(() => { sessionStorage.clear() })
  const exchanges = () => calls.filter((c) => c.path === "/v1/pair/exchange")
  const discoveries = () => calls.filter((c) => c.path === DISCOVERY_PATH)
  const openPage = async () => { location.hash = "conversation"; render(<App />); await settle(); await settle() }
  const oldChat = () => expect(screen.getByRole("heading", { name: "Conversation" })).toBeTruthy()

  it("opens the coordinator session named by connect: pairs, reads it, then streams and posts on its id, all relative, once each", async () => {
    serve(pairing)
    await openPage()
    await waitFor(() => expect(stream.open).toBe(true))
    expect(discoveries()).toHaveLength(1)
    expect(exchanges().map((c) => [c.origin, c.path, body(c)])).toEqual([[PAGE, "/v1/pair/exchange", { code: "code-1" }]])
    expect(exchanges()[0].headers.get("authorization")).toBeNull()
    const read = calls.filter((c) => c.path === S && c.method === "GET")
    expect(read).toHaveLength(1)
    expect(read[0].headers.get("authorization")).toBe("Bearer cred-1")
    expect(stream.requests).toHaveLength(1)
    expect(stream.requests[0].authorization).toBe("Bearer cred-1")
    await push(envelope(0, "session.start", sessionStart()), ...scenario().slice(1))
    expect(screen.getByRole("heading", { name: "Coordinateur" })).toBeTruthy()
    fireEvent.change(composer(), { target: { value: "Bonjour" } })
    fireEvent.keyDown(composer(), { key: "Enter" })
    fireEvent.click(screen.getByRole("button", { name: /^Autoriser une fois/ }))
    fireEvent.click(screen.getByRole("button", { name: "Arrêter le tour en cours" }))
    await settle()
    for (const rest of ["/messages", "/permissions/perm-1", "/stop"]) {
      const sent = posts(rest)
      expect(sent).toHaveLength(1)
      expect(sent[0].headers.get("authorization")).toBe("Bearer cred-1")
    }
    expect(calls.every((c) => c.origin === PAGE)).toBe(true)
    const kept = JSON.stringify({ ...sessionStorage })
    expect(kept).toContain("cred-1")
    expect(kept).not.toContain("code-1")
    expect(kept).not.toContain(SID)
    expect(JSON.stringify({ ...localStorage })).toBe("{}")
  })

  it("keeps the old chat and sends nothing to connect or /v1 without the coordinator capability", async () => {
    serve(pairing, { ...STATE, capabilities: ["conversation"] })
    await openPage()
    oldChat()
    expect(calls.some((c) => c.path.startsWith("/v1/") || c.path === DISCOVERY_PATH)).toBe(false)
  })

  it("keeps the old chat, quietly, on a 404 or an answer without session_id, spending no code", async () => {
    for (const reply of [{ status: 404 }, { status: 200, body: { pairing_code: "code-x" } }, { status: 200, body: { pairing_code: "code-x", session_id: null } }] as Reply[]) {
      discovery = () => reply
      serve(pairing)
      await openPage()
      oldChat()
      expect(screen.queryByRole("alert")).toBeNull()
      expect(calls.some((c) => c.path.startsWith("/v1/"))).toBe(false)
      cleanup()
    }
  })

  it("refuses a malformed session_id before spending the code, and never puts it in a path", async () => {
    for (const bad of ["../../state", "a/b", "", 42, "S", "01MOCK?x=1", { id: SID }]) {
      discovery = () => ({ status: 200, body: { pairing_code: "code-x", session_id: bad } })
      serve(pairing)
      await openPage()
      oldChat()
      expect(screen.getByRole("alert").textContent).toContain("identifiant de conversation illisible")
      expect(calls.some((c) => c.path.startsWith("/v1/"))).toBe(false)
      cleanup()
    }
  })

  it("ignores a malicious or extra url in the connect answer and never fetches it", async () => {
    const hostile = ["http://evil.example:8790", "http://127.0.0.1:9999", "//evil.example/v1", "javascript:alert(1)", "http://127.0.0.1@evil.example"]
    for (const url of hostile) {
      discovery = () => ({ status: 200, body: { pairing_code: `code-${++codes}`, session_id: SID, url, base: url, listener: url } })
      serve(pairing)
      const spy = vi.mocked(fetch)
      await openPage()
      await waitFor(() => expect(stream.open).toBe(true))
      const requested = spy.mock.calls.map(([input]) => String(input))
      expect(requested.some((r) => r.includes("evil") || r.includes(":9999") || r.startsWith("javascript:"))).toBe(false)
      expect(requested.every((r) => r.startsWith("/"))).toBe(true)
      expect(calls.every((c) => c.origin === PAGE)).toBe(true)
      cleanup()
      sessionStorage.clear()
    }
  })

  it("reuses this tab's live credential without exchanging, and exchanges once it has expired", async () => {
    serve(pairing)
    await openPage()
    await waitFor(() => expect(stream.open).toBe(true))
    cleanup()
    serve(pairing)
    await openPage()
    await waitFor(() => expect(stream.open).toBe(true))
    expect(exchanges()).toHaveLength(0)
    expect(stream.requests[0].authorization).toBe("Bearer cred-1")
    cleanup()
    sessionStorage.setItem("assistant-poc.coordinator.credential", JSON.stringify({ base: "", credential: "old", expires_at: new Date(Date.now() - 1000).toISOString() }))
    serve(pairing)
    await openPage()
    await waitFor(() => expect(stream.open).toBe(true))
    expect(exchanges()).toHaveLength(1)
  })

  it("re-pairs once with a new code when a kept credential is refused (a server restart), never in a loop", async () => {
    sessionStorage.setItem("assistant-poc.coordinator.credential", JSON.stringify({ base: "", credential: "stale", expires_at: new Date(Date.now() + 3600_000).toISOString() }))
    summary = (c) => (c.headers.get("authorization") === "Bearer stale" ? { status: 401, body: { error: "unauthorized" } } : undefined)
    serve(pairing)
    await openPage()
    await waitFor(() => expect(stream.open).toBe(true))
    expect(exchanges().map(body)).toEqual([{ code: "code-2" }])
    expect(stream.requests[0].authorization).toBe("Bearer cred-2")
    cleanup()
    sessionStorage.clear()
    summary = () => ({ status: 403, body: { error: "forbidden" } })
    serve(pairing)
    await openPage()
    await settle()
    expect(screen.getByRole("alert").textContent).toContain("Accès refusé par le serveur WithNav (HTTP 403).")
    expect(exchanges()).toHaveLength(1)
    expect(sessionStorage.length).toBe(0)
    oldChat()
  })

  it("says when the session can't be read, and keeps the old chat", async () => {
    summary = () => ({ status: 404, body: { error: "session not found" } })
    serve(pairing)
    await openPage()
    expect(screen.getByRole("alert").textContent).toContain("Conversation du coordinateur illisible (HTTP 404 : session not found)")
    expect(stream.requests).toHaveLength(0)
    oldChat()
  })

  it("never resends a refused or lost code; Réessayer asks for a new one", async () => {
    exchange = () => ({ status: 403, body: { error: "invalid or expired pairing code" } })
    serve(pairing)
    await openPage()
    expect(screen.getByRole("alert").textContent).toContain("Appairage refusé par le coordinateur (HTTP 403 : invalid or expired pairing code)")
    await settle()
    expect(exchanges().map(body)).toEqual([{ code: "code-1" }])
    exchange = () => "network"
    fireEvent.click(screen.getByRole("button", { name: "Réessayer" }))
    await settle(); await settle()
    expect(exchanges().map(body)).toEqual([{ code: "code-1" }, { code: "code-2" }])
    expect(screen.getByRole("alert").textContent).toContain("Le code d’appairage n’est pas renvoyé")
    await settle()
    expect(exchanges()).toHaveLength(2)
    expect(sessionStorage.length).toBe(0)
  })

  it("rejects an unreadable exchange answer without storing anything", async () => {
    exchange = () => ({ status: 200, body: { credential: "x" } })
    serve(pairing)
    await openPage()
    expect(screen.getByRole("alert").textContent).toContain("Réponse d’appairage illisible")
    expect(sessionStorage.length).toBe(0)
  })

  it("on a refused stream, Appairer de nouveau drops the credential and pairs with a new code", async () => {
    serve(pairing)
    streamStatus = 401
    await openPage()
    await screen.findByText("Flux refusé")
    streamStatus = 200
    fireEvent.click(screen.getByRole("button", { name: "Appairer de nouveau" }))
    await waitFor(() => expect(exchanges()).toHaveLength(2))
    expect(body(exchanges()[1])).toEqual({ code: "code-2" })
    await waitFor(() => expect(stream.requests.at(-1)?.authorization).toBe("Bearer cred-2"))
  })

  describe("Nouvelle conversation", () => {
    const NEW = "01MOCKSESS10N0000000000009"
    const WS = "/home/owner/.assistant"
    let created: (c: Call) => Reply
    let newStream: MockStream
    const withNew = (c: Call): Reply | undefined => {
      if (c.path === "/v1/sessions" && c.method === "POST") return created(c)
      if (c.path === `/v1/sessions/${NEW}/events`) return newStream.respond({ headers: c.headers })
      if (c.path === `/v1/sessions/${NEW}` && c.method === "GET") return { status: 200, body: { session_id: NEW, actor_state: "idle", workspace: WS } }
      return pairing(c)
    }
    beforeEach(() => {
      newStream = new MockStream()
      summary = () => ({ status: 200, body: { session_id: SID, actor_state: "idle", workspace: WS } })
      created = () => ({ status: 200, body: { session_id: NEW, root_actor_id: "agent:main", actor_state: "idle" } })
    })
    const button = () => screen.getByRole("button", { name: "Nouvelle conversation" })
    const creations = () => calls.filter((c) => c.path === "/v1/sessions" && c.method === "POST")
    const openIdle = async () => {
      serve(withNew)
      await openPage()
      await waitFor(() => expect(stream.open).toBe(true))
      await push(envelope(0, "session.start", sessionStart()), envelope(1, "message.received", ownerMessage(ASK)), envelope(2, "turn.start", turnStart()), envelope(3, "llm.response", { finish_reason: "stop", message: { text: "Ancienne réponse", thinking: "", tool_calls: [] }, step_id: "s", turn_id: TURN }), envelope(4, "turn.end", turnEnd("done")), envelope(5, "agent.state", agentState("running", "idle")))
    }

    it("creates a coordinator session with the session's own workspace, once, then streams the new id and closes the old stream", async () => {
      await openIdle()
      fireEvent.click(button())
      fireEvent.click(button())
      await settle()
      expect(creations()).toHaveLength(1)
      expect(body(creations()[0])).toEqual({ workspace: WS })
      expect(creations()[0].origin).toBe(PAGE)
      expect(creations()[0].headers.get("authorization")).toBe("Bearer cred-1")
      await waitFor(() => expect(newStream.requests).toHaveLength(1))
      expect(newStream.requests[0].authorization).toBe("Bearer cred-1")
      // The old stream was aborted: pushing into it changes nothing on screen.
      await push(envelope(6, "message.received", ownerMessage("VIEUX FLUX")))
      await act(async () => newStream.send(envelope(0, "session.start", sessionStart())))
      await settle()
      expect(log().textContent).not.toContain("Ancienne réponse")
      expect(log().textContent).not.toContain("VIEUX FLUX")
      expect(within(log()).getAllByRole("button")).toHaveLength(3) // the empty state's examples
      fireEvent.change(composer(), { target: { value: "Bonjour" } })
      fireEvent.keyDown(composer(), { key: "Enter" })
      await settle()
      expect(calls.filter((c) => c.method === "POST" && c.path === `/v1/sessions/${NEW}/messages`)).toHaveLength(1)
      expect(posts("/messages")).toHaveLength(0)
      expect(exchanges()).toHaveLength(1)
      expect(discoveries()).toHaveLength(1)
    })

    it("keeps the old conversation and says why when the server rejects the creation", async () => {
      created = () => ({ status: 403, body: { error: "workspace not allowed" } })
      await openIdle()
      fireEvent.click(button())
      await settle()
      expect(screen.getByRole("alert").textContent).toContain("Nouvelle conversation non créée : workspace not allowed (HTTP 403)")
      expect(log().textContent).toContain("Ancienne réponse")
      expect(button().getAttribute("aria-disabled")).toBeNull()
    })

    it("on a lost answer never creates again, keeps the old conversation, and offers to open the most recent", async () => {
      created = () => "network"
      await openIdle()
      fireEvent.click(button())
      await settle()
      expect(screen.getByRole("alert").textContent).toContain("Nouvelle conversation : résultat inconnu.")
      expect(log().textContent).toContain("Ancienne réponse")
      await settle()
      expect(creations()).toHaveLength(1)
      // Connect now names the conversation the server created, if it did.
      discovery = () => ({ status: 200, body: { pairing_code: `code-${++codes}`, session_id: NEW } })
      fireEvent.click(screen.getByRole("button", { name: "Ouvrir la plus récente" }))
      await waitFor(() => expect(newStream.requests).toHaveLength(1))
      expect(creations()).toHaveLength(1)
      expect(exchanges()).toHaveLength(1) // the kept credential is reused
    })

    it("treats an answer without a usable id as unknown, never as the new session", async () => {
      created = () => ({ status: 200, body: { session_id: "../x" } })
      await openIdle()
      fireEvent.click(button())
      await settle()
      expect(screen.getByRole("alert").textContent).toContain("résultat inconnu")
      expect(newStream.requests).toHaveLength(0)
    })

    it("does nothing while a turn runs or a permission waits, with its reason on focus or hover", async () => {
      serve(withNew)
      await openPage()
      await waitFor(() => expect(stream.open).toBe(true))
      await push(...scenario())
      const b = button()
      // Focusable but inactive, with its reason as the description, shown only on focus or hover: no permanent line.
      expect(b.hasAttribute("disabled")).toBe(false)
      expect(b.getAttribute("aria-disabled")).toBe("true")
      const tip = document.getElementById(b.getAttribute("aria-describedby")!)!
      expect(tip.getAttribute("role")).toBe("tooltip")
      expect(tip.textContent).toContain("aucune autorisation n’attend")
      expect(tip.hidden).toBe(true)
      fireEvent.focus(b)
      expect(tip.hidden).toBe(false)
      fireEvent.keyDown(b, { key: "Escape" })
      expect(tip.hidden).toBe(true)
      fireEvent.mouseEnter(b.parentElement!)
      expect(tip.hidden).toBe(false)
      fireEvent.mouseLeave(b.parentElement!)
      expect(tip.hidden).toBe(true)
      fireEvent.click(b)
      fireEvent.keyDown(b, { key: "Enter" })
      fireEvent.keyDown(b, { key: " " })
      await settle()
      expect(creations()).toHaveLength(0)
    })

    it("is not offered when the session read gives no workspace", async () => {
      summary = () => ({ status: 200, body: { session_id: SID, actor_state: "idle" } })
      serve(withNew)
      await openPage()
      await waitFor(() => expect(stream.open).toBe(true))
      expect(screen.queryByRole("button", { name: "Nouvelle conversation" })).toBeNull()
    })
  })

  it("shows a stopped conversation's history with a note", async () => {
    summary = () => ({ status: 200, body: { session_id: SID, actor_state: "stopped" } })
    serve(pairing)
    await openPage()
    await waitFor(() => expect(stream.open).toBe(true))
    await push(envelope(0, "session.start", sessionStart()), envelope(1, "message.received", ownerMessage(ASK)))
    expect(log().textContent).toContain(ASK)
    expect(document.body.textContent).toContain("Conversation arrêtée sur le serveur")
  })
})

// ── Wire ────────────────────────────────────────────────────────────────────────────────────────────────────────

describe("Coordinator chat: WithNav event stream", () => {
  it("follows the session's events with the connection's headers and renders a recorded server stream", async () => {
    serve()
    location.hash = "conversation"
    render(<App />)
    await waitFor(() => expect(stream.open).toBe(true))
    expect(stream.requests[0]).toEqual({ lastEventId: null, accept: "text/event-stream", authorization: "Bearer test-token" })
    await act(async () => stream.push(fixture("permission-denied.sse")))
    await settle()
    expect(log().textContent).toContain("Edit README.md")
    expect(log().textContent).toContain("Refusé.")
    expect(log().textContent).toContain("Partial: README.md now starts with # scratch workspace")
    expect(screen.queryByRole("button", { name: /^Autoriser une fois/ })).toBeNull()
  })

  it("parses a recorded stream sent in 5-byte pieces with CRLF line ends", async () => {
    serve()
    await openChat([])
    const bytes = new TextEncoder().encode(fixture("write-file.sse").replace(/\n/g, "\r\n"))
    await act(async () => { for (let i = 0; i < bytes.length; i += 5) stream.pushBytes(bytes.slice(i, i + 5)) })
    await settle()
    expect(within(log()).getAllByText("write").length).toBeGreaterThan(0)
    expect(screen.getByText("Réponse terminée", { selector: "[role=status]" })).toBeTruthy()
  })

  it("reconnects from the last seq after a drop and drops the replayed overlap", async () => {
    serve()
    const start = scenario().slice(0, 6)
    await openChat(start)
    const last = start[start.length - 1].seq
    await act(async () => stream.fail())
    await waitFor(() => expect(stream.requests).toHaveLength(2))
    expect(stream.requests[1].lastEventId).toBe(String(last))
    await settle()
    expect(screen.getByText("En direct")).toBeTruthy()
    await push(...start.slice(-2), envelope(last + 1, "llm.delta", textDelta(" suite")))
    expect(log().textContent).toContain(`${OPENING.slice(0, 16)} suite`)
    expect(log().textContent?.split(OPENING.slice(0, 8)).length).toBe(2)
  })

  it("on a resync frame drops the view and rebuilds it from the full replay, without duplicates", async () => {
    serve()
    const all = scenario()
    await openChat(all)
    await act(async () => { stream.push("event: resync\ndata: {}\n\n"); stream.end() })
    await waitFor(() => expect(stream.requests).toHaveLength(2))
    expect(stream.requests[1].lastEventId).toBeNull()
    await push(...all)
    expect(within(log()).getAllByText(ASK)).toHaveLength(1)
    expect(screen.getAllByRole("button", { name: /^Autoriser une fois/ })).toHaveLength(1)
  })

  it("says when the server refuses the stream and offers to reconnect", async () => {
    serve()
    streamStatus = 401
    location.hash = "conversation"
    render(<App />)
    await screen.findByText("Flux refusé")
    expect(screen.getByRole("alert").textContent).toContain("Accès refusé par le serveur WithNav (HTTP 401).")
    streamStatus = 200
    fireEvent.click(screen.getByRole("button", { name: "Reconnecter" }))
    await waitFor(() => expect(stream.requests).toHaveLength(2))
  })

  it("closes a waiting permission as cancelled when the session ends (recorded stream)", async () => {
    serve()
    await openChat([])
    await act(async () => stream.push(fixture("session-end-permission.sse")))
    await settle()
    expect(log().textContent).toContain("Annulée : le tour s’est arrêté avant une réponse. Rien n’a été autorisé.")
    expect(screen.getByText("Flux fermé")).toBeTruthy()
  })
})

// ── Conversation ────────────────────────────────────────────────────────────────────────────────────────────────

describe("Coordinator chat: conversation", () => {
  it("scrolls with the main panel: no scroll box of its own, one column for header, conversation and composer", async () => {
    serve()
    await openChat(scenario())
    const main = screen.getByRole("main")
    const header = main.querySelector("header")!
    const form = main.querySelector("form")!
    for (const el of [header, log(), form]) {
      expect(el.className).toContain(CHAT_COLUMN)
      expect(el.className).not.toMatch(/overflow-(y-)?auto|overflow-(y-)?scroll/)
    }
    expect(log().closest("main")).toBe(main)
    expect(main.className).toContain("overflow-auto")
    expect(CHAT_COLUMN).toContain("max-w-[calc(1200px+4rem)]")
    expect(CHAT_COLUMN).toContain("@lg:px-8")
  })

  it("shows three examples on an empty session; a click fills the composer and sends nothing", async () => {
    serve()
    await openChat()
    const examples = within(log()).getAllByRole("button")
    expect(examples).toHaveLength(3)
    fireEvent.click(examples[2])
    expect(composer().value).toContain("workflow".slice(0, 0) + "Quand un mail est une facture")
    expect(posts()).toHaveLength(0)
  })

  it("sends on Enter only, with the WithNav message body, and shows the message once the stream does", async () => {
    serve()
    await openChat()
    fireEvent.change(composer(), { target: { value: "Bonjour" } })
    fireEvent.keyDown(composer(), { key: "Enter", shiftKey: true })
    expect(posts()).toHaveLength(0)
    fireEvent.keyDown(composer(), { key: "Enter" })
    await settle()
    const sent = posts("/messages")
    expect(sent.map(body)).toEqual([{ target_actor_id: "agent:main", mode: "next-turn", content: [{ type: "text", text: "Bonjour" }] }])
    expect(sent[0].headers.get("authorization")).toBe("Bearer test-token")
    expect(composer().value).toBe("")
    expect(log().textContent).toContain("Envoi…")
    await push(envelope(1, "message.received", ownerMessage("Bonjour")))
    expect(within(log()).getAllByText("Bonjour")).toHaveLength(1)
    expect(log().textContent).not.toContain("Envoi…")
  })

  it("streams text, tools and a permission into one turn, without announcing every token", async () => {
    serve()
    await openChat(scenario())
    expect(log().textContent).toContain(OPENING)
    expect(log().getAttribute("aria-live")).toBeNull()
    expect(within(log()).getByText("Échec")).toBeTruthy()
    expect(log().textContent).toContain("Pièce jointe illisible : PDF protégé par mot de passe")
    expect(document.body.textContent).toContain("Autorisation demandée : write")
    expect(log().textContent).toContain(WRITE_ARGS.path)
    expect(screen.getByRole("button", { name: /^Toujours autoriser/ })).toBeTruthy()
    expect(log().textContent).toContain("Toujours autoriser « Écriture d’un fichier » pour « ~/.assistant/* » dans ce projet, sans redemander")
  })

  it("keeps the message when the server refuses it, and never resends a lost one", async () => {
    let reply: Reply = { status: 503, body: { error: "service indisponible" } }
    serve((c) => (c.path === `${S}/messages` ? reply : undefined))
    await openChat()
    fireEvent.change(composer(), { target: { value: "Encore" } })
    fireEvent.keyDown(composer(), { key: "Enter" })
    await settle()
    expect(composer().value).toBe("Encore")
    expect(screen.getByRole("alert").textContent).toContain("Message non envoyé : service indisponible (HTTP 503)")
    reply = "network"
    fireEvent.keyDown(composer(), { key: "Enter" })
    await settle()
    expect(log().textContent).toContain("Statut inconnu : ce message a pu être reçu ou non.")
    expect(posts("/messages")).toHaveLength(2)
    await push(envelope(1, "message.received", ownerMessage("Encore")))
    expect(log().textContent).not.toContain("Statut inconnu")
  })

  it("stops a running turn on click, and shows it stopped only when the turn ends", async () => {
    serve()
    await openChat([envelope(0, "session.start", sessionStart()), envelope(1, "message.received", ownerMessage(ASK)), envelope(2, "turn.start", turnStart()), envelope(3, "agent.state", agentState("idle", "running")), envelope(4, "llm.delta", textDelta("Je cherche"))])
    fireEvent.click(screen.getByRole("button", { name: "Arrêter le tour en cours" }))
    await settle()
    expect(posts("/stop")).toHaveLength(1)
    expect(log().textContent).not.toContain("Arrêté.")
    await push(envelope(5, "turn.end", turnEnd("interrupted")), envelope(6, "agent.state", agentState("running", "idle")))
    expect(log().textContent).toContain("Arrêté.")
    expect(screen.queryByRole("button", { name: "Arrêter le tour en cours" })).toBeNull()
  })
})

// ── Permissions ─────────────────────────────────────────────────────────────────────────────────────────────────

describe("Coordinator chat: permissions", () => {
  it("states one French sentence per card, names the folder only for WithNav's file and shell tools, and masks credentials", async () => {
    serve()
    const folder = { scope: { kind: "folder", value: "/home/owner/.assistant" } }
    await openChat([
      envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart()),
      envelope(2, "permission.requested", permissionRequested("a", "mcp__thunderbird__listFolders", {}, folder)),
      envelope(3, "permission.requested", permissionRequested("b", "mcp__thunderbird__searchMessages", { query: "facture", folderPath: "imap://owner@mail.example/INBOX" }, folder)),
      envelope(4, "permission.requested", permissionRequested("c", "bash", { command: "ls ~/.assistant" }, folder)),
      envelope(5, "permission.requested", permissionRequested("d", "mcp__crm__lookup", { customer: "Acme", api_token: "sk-live-123" }, folder)),
    ])
    const cards = screen.getAllByRole("article", { name: /^Autorisation/ })
    const heads = cards.map((c) => c.querySelector("h3")!.textContent)
    expect(heads).toEqual(["Lister les dossiers de ta messagerie (lecture seule)", "Chercher dans tes mails : « facture »", "Exécuter une commande", "Utiliser un outil de service connecté"])
    const visible = (c: Element) => [...c.children].filter((x) => !x.matches("details")).map((x) => x.textContent).join(" ")
    expect(visible(cards[0])).not.toContain("Dossier :")
    expect(visible(cards[1])).not.toContain("Dossier :")
    expect(visible(cards[1])).not.toContain("imap:")
    expect(visible(cards[2])).toContain("Dossier : /home/owner/.assistant")
    expect(visible(cards[2])).toContain("$ ls ~/.assistant")
    expect(visible(cards[3])).not.toContain("Dossier :")
    expect(visible(cards[3])).toContain("customerAcme")
    expect(visible(cards[3])).toContain("api_token•••• (masqué)")
    expect(visible(cards[3])).not.toContain("sk-live-123")
    for (const c of cards) expect(visible(c)).not.toMatch(/[{}]|mcp__/)
  })

  it("says the server's known English reason and the Always rule in French, keeps both raw under Détails techniques, and hides an empty {}", async () => {
    serve()
    await openChat([
      envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart()),
      envelope(2, "permission.requested", permissionRequested("p-tb", "mcp__thunderbird__listAccounts", {}, { reason: "no permission rule covers this call", always_label: "Always (global): mcp__thunderbird__listAccounts *" })),
    ])
    const card = screen.getByRole("article", { name: "Autorisation : Comptes de messagerie" })
    const visible = [...card.children].filter((c) => !c.matches("details")).map((c) => c.textContent).join(" ")
    expect(visible).toContain("Aucune règle ne couvre cette action")
    expect(visible).toContain("Toujours autoriser « Comptes de messagerie » (Thunderbird), sans redemander")
    expect(visible).not.toMatch(/no permission rule|Always \(|mcp__/)
    expect(visible).not.toContain("{}")
    expect(card.querySelector(".font-mono.text-meta.max-h-56, div.max-h-56")).toBeNull()
    const details = card.querySelector("details")!
    expect(details.textContent).toContain("Raison donnée par le serveur : no permission rule covers this call")
    expect(details.textContent).toContain("Règle « toujours » proposée : Always (global): mcp__thunderbird__listAccounts *")
    expect(details.textContent).toContain("Outil : mcp__thunderbird__listAccounts")
  })

  it("shows an unknown reason as the server wrote it, as text, and keeps meaningful arguments", async () => {
    serve()
    await openChat([
      envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart()),
      envelope(2, "permission.requested", permissionRequested("p-x", "mcp__other__frob", { nested: { a: [1, { b: "<b>x</b>" }] } }, { reason: "Sensitive <script>alert(1)</script> access" })),
    ])
    const card = screen.getByRole("article", { name: "Autorisation : Action" })
    expect(card.textContent).toContain("Sensitive <script>alert(1)</script> access")
    expect(card.querySelector("script, b")).toBeNull()
    // Primary view: a sentence and a short key: value list; the raw JSON only under Détails techniques.
    const visible = [...card.children].filter((c) => !c.matches("details")).map((c) => c.textContent).join(" ")
    expect(card.querySelector("h3")!.textContent).toBe("Utiliser un outil de service connecté")
    expect(visible).toContain("nested1 champ")
    expect(visible).not.toMatch(/[{}]|"b"/)
    expect(card.querySelector("details")!.textContent).toContain("\"b\": \"<b>x</b>\"")
    expect(card.textContent).not.toContain("Raison donnée par le serveur")
  })

  const resolvedRow = (name: RegExp) => screen.getByRole("group", { name })
  it("folds a resolved permission to one line, decision then action, with the details one click away and no action", async () => {
    serve()
    const req = (id: string, tool: string, args: object) => envelope(0, "permission.requested", permissionRequested(id, tool, args))
    let seq = 2
    const cases: [string, string, object, object, string][] = [
      ["bash", "allow_once", { command: "ls" }, {}, "Autorisé une fois · Exécuter une commande"],
      ["write", "deny", { path: "/home/owner/.assistant/a.csv", content: "x" }, {}, "Refusé · Écrire un fichier"],
      ["mcp__thunderbird__listAccounts", "allow_always", {}, { always_saved: false, always_error: "disque plein" }, "Exécuté une fois, règle non enregistrée · Comptes de messagerie"],
      ["bash", "<img src=x onerror=alert(1)>", { command: "ls" }, {}, "Terminée · Exécuter une commande"],
      ["bash", "cancelled", { command: "ls" }, {}, "Annulée, rien d’autorisé · Exécuter une commande"],
    ]
    await openChat([envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart())])
    const before = document.activeElement
    for (const [tool, resolution, args, extra, line] of cases) {
      const id = `r-${seq}`
      await push({ ...req(id, tool, args), seq: seq++ }, envelope(seq++, "permission.resolved", permissionResolved(id, resolution, extra)))
      const row = resolvedRow(new RegExp(`^Autorisation : ${line.replace(/[()]/g, "\\$&")}$`))
      expect(row.tagName).toBe("DETAILS")
      expect((row as HTMLDetailsElement).open).toBe(false)
      expect(row.querySelector(":scope > summary")!.textContent).toBe(line)
      expect(within(row).queryAllByRole("button")).toHaveLength(0)
    }
    expect(log().querySelector("img")).toBeNull()
    expect(log().textContent).toContain("Fin : « <img src=x onerror=alert(1)> ».")
    // A card replayed already resolved takes no focus.
    expect(document.activeElement).toBe(before)
  })

  it("keeps a pending permission large, then folds it and moves focus to its line when it resolves", async () => {
    serve()
    const all = scenario()
    await openChat(all)
    expect(screen.getByRole("article", { name: "Autorisation : Écrire un fichier" })).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: /^Autoriser une fois/ }))
    await settle()
    await push(envelope(all.length, "permission.resolved", permissionResolved("perm-1", "allow_once", { approved_by: "captain" })))
    expect(screen.queryByRole("article", { name: "Autorisation : Écrire un fichier" })).toBeNull()
    const row = resolvedRow(/^Autorisation : Autorisé une fois · Écrire un fichier$/)
    expect(document.activeElement).toBe(row.querySelector("summary"))
    expect(screen.queryByRole("button", { name: /^Autoriser une fois/ })).toBeNull()
  })

  it("answers once on an explicit click, bound to its call and turn, and says decided only on permission.resolved", async () => {
    serve()
    const all = scenario()
    await openChat(all)
    expect(posts()).toHaveLength(0)
    const once = screen.getByRole("button", { name: /^Autoriser une fois/ })
    fireEvent.click(once)
    fireEvent.click(once)
    await settle()
    expect(posts("/permissions/perm-1").map(body)).toEqual([{ decision: "allow_once", call_digest: "sha256:mock", turn_id: TURN }])
    expect(log().textContent).toContain("En attente de la confirmation du serveur")
    expect(log().textContent).not.toContain("Autorisé une fois.")
    await push(...afterPermission(all.length))
    expect(log().textContent).toContain("Autorisé une fois.")
    expect(log().textContent).toContain("Voici ce que j’ai trouvé")
  })

  it("sends a refusal with its message, and blocks a message over 2048 bytes", async () => {
    serve()
    await openChat(scenario())
    const input = screen.getByLabelText("Message avec le refus (facultatif)")
    fireEvent.change(input, { target: { value: "é".repeat(1025) } })
    expect(screen.getByRole("button", { name: /^Refuser/ }).hasAttribute("disabled")).toBe(true)
    fireEvent.change(input, { target: { value: "Pas ce dossier" } })
    fireEvent.click(screen.getByRole("button", { name: /^Refuser/ }))
    await settle()
    expect(posts("/permissions/perm-1").map(body)).toEqual([{ decision: "reject", message: "Pas ce dossier", call_digest: "sha256:mock", turn_id: TURN }])
  })

  it("closes a stale request on 409, and offers only an explicit resend after a lost answer", async () => {
    let reply: Reply = { status: 409, body: { error: "stale", reason: "permission_stale" } }
    serve((c) => (c.path.startsWith(`${S}/permissions/`) ? reply : undefined))
    const all = scenario()
    await openChat(all)
    fireEvent.click(screen.getByRole("button", { name: /^Toujours autoriser/ }))
    await settle()
    expect(log().textContent).toContain("Cette demande n’attend plus de réponse")
    expect(screen.queryByRole("button", { name: /^Autoriser une fois/ })).toBeNull()

    cleanup()
    reply = "network"
    serve((c) => (c.path.startsWith(`${S}/permissions/`) ? reply : undefined))
    await openChat(all)
    fireEvent.click(screen.getByRole("button", { name: /^Autoriser une fois/ }))
    await settle()
    expect(log().textContent).toContain("Choix « Autoriser une fois » : résultat inconnu.")
    await settle()
    expect(posts("/permissions/perm-1")).toHaveLength(1)
    reply = { status: 200, body: { accepted: true } }
    fireEvent.click(screen.getByRole("button", { name: "Renvoyer « Autoriser une fois »" }))
    await settle()
    expect(posts("/permissions/perm-1")).toHaveLength(2)
    await push(envelope(all.length, "permission.resolved", permissionResolved("perm-1", "allow_once", { approved_by: "captain" })))
    expect(log().textContent).toContain("Autorisé une fois.")
  })

  it("words every resolution the server sends", async () => {
    serve()
    const req = (id: string) => envelope(0, "permission.requested", permissionRequested(id, "bash", { command: "ls" }))
    const cases: [string, object, string][] = [
      ["allow_folder", {}, "Autorisé pour ce dossier."],
      ["allow_always", { always_saved: false, always_error: "disque plein" }, "Règle « toujours » non enregistrée : disque plein ; exécuté une fois."],
      ["expired", {}, "Expirée : la session a redémarré. Rien n’a été autorisé."],
      ["allow_once", { approved_by: "metacognition" }, "Autorisé une fois par la métacognition."],
    ]
    await openChat([envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart())])
    let seq = 2
    for (const [resolution, extra, text] of cases) {
      const id = `p-${resolution}-${seq}`
      await push({ ...req(id), seq: seq++ }, envelope(seq++, "permission.resolved", permissionResolved(id, resolution, extra)))
      expect(log().textContent).toContain(text)
    }
  })
})

// ── Proposal ────────────────────────────────────────────────────────────────────────────────────────────────────

describe("Coordinator chat: workflow proposal", () => {
  const proposalTurn = (output: object | string, name = MOCK_PROPOSE_TOOL, status: "ok" | "error" = "ok") => [
    envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart()),
    envelope(2, "tool.pre_call", toolPre("p1", name, { message: "x" })),
    envelope(3, "tool.post_call", toolPost("p1", name, status, typeof output === "string" ? output : JSON.stringify(output))),
    envelope(4, "turn.end", turnEnd("done")),
  ]
  const PROPOSAL = JSON.parse(PROPOSAL_OUTPUT)
  const approveButton = () => screen.getByRole("button", { name: "Approuver : Tâche pour chaque facture" })

  // Several proposals over several turns: each entry is [proposal fields, turn id]; ids are tool call ids p0, p1…
  const proposals = (...list: [object, string][]) => {
    let seq = 1
    const out = [envelope(0, "session.start", sessionStart())]
    list.forEach(([fields, turn], i) => {
      out.push(envelope(seq++, "turn.start", turnStart(turn)))
      out.push(envelope(seq++, "tool.pre_call", toolPre(`p${i}`, "mcp__poc__workflow_propose", { message: "x" })))
      out.push(envelope(seq++, "tool.post_call", toolPost(`p${i}`, "mcp__poc__workflow_propose", "ok", JSON.stringify({ ...PROPOSAL, ...fields }))))
      out.push(envelope(seq++, "turn.end", turnEnd("done", turn)))
    })
    return out
  }
  const named = (name: string) => ({ workflow: { ...PROPOSAL.workflow, name } })
  const collapsed = () => screen.queryAllByRole("group", { name: /^Proposition remplacée/ })
  const fullCards = () => screen.queryAllByRole("article", { name: /^Proposition de workflow/ })

  it("collapses the proposal a later one replaces to one line, with no action, and shows the new one in full", async () => {
    serve()
    await openChat(proposals([{ ...named("Première règle"), proposal_id: 12 }, "T1"], [{ ...named("Règle corrigée"), proposal_id: 13, replaces: 12 }, "T2"]))
    expect(collapsed().map((g) => g.getAttribute("aria-label"))).toEqual(["Proposition remplacée : Première règle"])
    const line = collapsed()[0] as HTMLDetailsElement
    expect(line.open).toBe(false)
    expect(line.querySelector(":scope > summary")!.textContent).toBe("Proposition remplacée · Première règle")
    expect(within(line).queryAllByRole("button")).toHaveLength(0)
    expect(fullCards().map((c) => c.getAttribute("aria-label"))).toEqual(["Proposition de workflow : Règle corrigée"])
    expect(screen.getByRole("button", { name: "Approuver : Règle corrigée" }).hasAttribute("disabled")).toBe(false)
    expect(screen.queryByRole("button", { name: "Approuver : Première règle" })).toBeNull()
    // The same turn works too, and ids stay out of the one-line view.
    expect(line.querySelector("summary")!.textContent).not.toMatch(/12|13/)
  })

  it("shows an invalid proposal's errors as text, offers no approval nor refusal, and lets a later valid one replace it", async () => {
    serve()
    await openChat(proposals(
      [{ ...named("Règle cassée"), proposal_id: 20, status: "invalid", errors: ["L’outil « <b>envoyer</b> » n’existe pas.", "Étape 2 : montant manquant."] }, "T1"],
    ))
    const card = screen.getByRole("article", { name: "Proposition de workflow : Règle cassée" })
    expect(card.textContent).toContain("2 erreurs : approbation impossible")
    expect(card.textContent).toContain("L’outil « <b>envoyer</b> » n’existe pas.")
    expect(card.querySelector("b")).toBeNull()
    expect(card.textContent).toContain("Proposition invalide : elle ne peut pas être approuvée.")
    expect(within(card).queryAllByRole("button", { name: /^(Approuver|Refuser) :/ })).toHaveLength(0)
    expect(within(card).getByText("Invalide")).toBeTruthy()
    cleanup()
    serve()
    await openChat(proposals(
      [{ ...named("Règle cassée"), proposal_id: 20, status: "invalid", errors: ["Étape 2 : montant manquant."] }, "T1"],
      [{ ...named("Règle réparée"), proposal_id: 21, replaces: 20 }, "T2"],
    ))
    expect(collapsed().map((g) => g.getAttribute("aria-label"))).toEqual(["Proposition remplacée : Règle cassée"])
    expect(screen.getByRole("button", { name: "Approuver : Règle réparée" })).toBeTruthy()
  })

  it("never collapses on an invalid, unknown-status or unreadable replacement, nor without a matching earlier proposal", async () => {
    serve()
    await openChat(proposals(
      [{ ...named("A"), proposal_id: 30 }, "T1"],
      [{ ...named("B"), proposal_id: 31, replaces: 30, status: "invalid", errors: ["x"] }, "T2"],
      [{ ...named("C"), proposal_id: 32, replaces: 30, status: "peut-être" }, "T3"],
      [{ ...named("D"), proposal_id: 33, replaces: "30" }, "T4"],
      [{ ...named("E"), proposal_id: 34, replaces: 999 }, "T5"],
      [{ ...named("F"), proposal_id: 35, replaces: 35 }, "T6"],
      [{ ...named("G"), proposal_id: 36 }, "T7"],
    ))
    expect(collapsed()).toHaveLength(0)
    expect(fullCards()).toHaveLength(7)
    // An unexpected status is never approvable.
    expect(screen.queryByRole("button", { name: "Approuver : C" })).toBeNull()
    expect(screen.getByRole("button", { name: "Approuver : A" })).toBeTruthy()
  })

  it("collapses only the nearest earlier card with that number, and a full replay or resync never revives it", async () => {
    serve()
    // The prototype's numbers restart with the server: an old card 40 from before a restart keeps its own state.
    const all = proposals(
      [{ ...named("Avant redémarrage"), proposal_id: 40, status: "refused" }, "T1"],
      [{ ...named("Après redémarrage"), proposal_id: 40 }, "T2"],
      [{ ...named("Correction"), proposal_id: 41, replaces: 40 }, "T3"],
    )
    await openChat(all)
    expect(collapsed().map((g) => g.getAttribute("aria-label"))).toEqual(["Proposition remplacée : Après redémarrage"])
    expect(fullCards().map((c) => c.getAttribute("aria-label"))).toEqual(["Proposition de workflow : Avant redémarrage", "Proposition de workflow : Correction"])
    await push(...all) // duplicates are dropped by seq
    await act(async () => { stream.push("event: resync\ndata: {}\n\n"); stream.end() })
    await waitFor(() => expect(stream.requests).toHaveLength(2))
    await push(...all, ...all.slice(-2))
    expect(collapsed()).toHaveLength(1)
    expect(fullCards()).toHaveLength(2)
  })

  it("keeps the full card of a proposal this tab approved, even if a later one names it", async () => {
    serve()
    await openChat(proposals([{ ...named("Tâche pour chaque facture"), proposal_id: 12 }, "T1"]))
    fireEvent.click(approveButton())
    await settle()
    expect(log().textContent).toContain("Approuvée : la règle est active.")
    await push(envelope(5, "turn.start", turnStart("T9")), envelope(6, "tool.pre_call", toolPre("px", "mcp__poc__workflow_propose", { message: "x" })),
      envelope(7, "tool.post_call", toolPost("px", "mcp__poc__workflow_propose", "ok", JSON.stringify({ ...PROPOSAL, ...named("Autre"), proposal_id: 13, replaces: 12 }))))
    expect(log().textContent).toContain("Approuvée : la règle est active.")
    expect(collapsed()).toHaveLength(0)
  })

  it("reads older results without status or replaces as before", async () => {
    serve()
    const { status: _s, ...old } = PROPOSAL
    await openChat(proposals([{ ...old, ...named("Ancienne forme"), status: undefined }, "T1"]))
    const card = screen.getByRole("article", { name: "Proposition de workflow : Ancienne forme" })
    expect(within(card).getByText("Statut inconnu")).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Approuver : Ancienne forme" })).toBeNull()
  })

  it("renders the workflow_propose result as a card and approves it once, with its id, on the prototype route", async () => {
    serve()
    const all = scenario()
    await openChat([...all, ...afterPermission(all.length)])
    expect(screen.getByRole("article", { name: "Proposition de workflow : Tâche pour chaque facture" })).toBeTruthy()
    expect(log().textContent).toContain("Quand un mail lu est classé facture")
    const before = calls.filter((c) => c.path === "/api/state").length
    fireEvent.click(approveButton())
    fireEvent.click(approveButton())
    await settle()
    expect(posts("/api/approve").map(body)).toEqual([{ proposal_id: 12 }])
    expect(posts("/api/approve")[0].headers.get("authorization")).toBeNull() // same-origin prototype route: no WithNav credential
    expect(log().textContent).toContain("Approuvée : la règle est active.")
    expect(calls.filter((c) => c.path === "/api/state").length).toBeGreaterThan(before)
    expect(screen.queryByRole("button", { name: /^Approuver/ })).toBeNull()
  })

  it("refuses on click; with errors or without a workflow only refuse is offered", async () => {
    serve()
    await openChat(proposalTurn({ ...PROPOSAL, errors: ["outil inconnu"] }))
    expect(approveButton().hasAttribute("disabled")).toBe(true)
    expect(log().textContent).toContain("1 erreur : approbation impossible")
    fireEvent.click(screen.getByRole("button", { name: "Refuser : Tâche pour chaque facture" }))
    await settle()
    expect(posts("/api/refuse").map(body)).toEqual([{ proposal_id: 12 }])
    expect(posts("/api/approve")).toHaveLength(0)
    expect(log().textContent).toContain("Refusée : rien n’a changé dans les règles actives.")
    cleanup()
    serve()
    await openChat(proposalTurn({ ...PROPOSAL, workflow: null }))
    expect(screen.getByRole("button", { name: "Approuver : Proposition sans workflow lisible" }).hasAttribute("disabled")).toBe(true)
  })

  it("offers nothing on a proposal already approved, refused or superseded", async () => {
    for (const [status, text] of [["approved", "Approuvée : la règle est active."], ["refused", "Refusée"], ["superseded", "Proposition remplacée"]]) {
      serve()
      await openChat(proposalTurn({ ...PROPOSAL, status }))
      expect(log().textContent).toContain(text)
      expect(screen.queryByRole("button", { name: /^(Approuver|Refuser) :/ })).toBeNull()
      cleanup()
    }
  })

  it("says the server no longer holds it on 409, and never resends a lost decision", async () => {
    let reply: Reply = { status: 409, body: { error: "proposition remplacée" } }
    serve((c) => (c.path === "/api/approve" ? reply : undefined))
    await openChat(proposalTurn(PROPOSAL))
    fireEvent.click(approveButton())
    await settle()
    expect(log().textContent).toContain("Le serveur ne garde plus cette proposition : proposition remplacée (HTTP 409)")
    expect(screen.queryByRole("button", { name: /^Approuver/ })).toBeNull()
    cleanup()
    reply = "network"
    serve((c) => (c.path === "/api/approve" ? reply : undefined))
    await openChat(proposalTurn(PROPOSAL))
    fireEvent.click(approveButton())
    await settle()
    await waitFor(() => expect(log().textContent).toContain("État relu : aucun workflow actif n’est identique à cette proposition."))
    expect(log().textContent).toContain("L’approbation a pu être enregistré ou non")
    expect(posts("/api/approve")).toHaveLength(1)
    expect(screen.queryByRole("button", { name: /^Approuver/ })).toBeNull()
  })

  it("keeps a refused decision pending with its reason on another error", async () => {
    serve((c) => (c.path === "/api/approve" ? { status: 500, body: { error: "panne" } } : undefined))
    await openChat(proposalTurn(PROPOSAL))
    fireEvent.click(approveButton())
    await settle()
    expect(screen.getByRole("alert").textContent).toContain("L’approbation n’a pas été enregistré : panne (HTTP 500)")
    expect(approveButton().hasAttribute("disabled")).toBe(false)
  })

  it("treats any other tool, the withdrawn name, a failed or unreadable result, or a non-integer id as an ordinary tool row", async () => {
    const cases = [
      proposalTurn(PROPOSAL, "workflow_list"),
      proposalTurn(PROPOSAL, "propose_workflow"), // the name given before the pilot's correction
      proposalTurn(PROPOSAL, MOCK_PROPOSE_TOOL, "error"),
      proposalTurn("pas du JSON"),
      proposalTurn({ ...PROPOSAL, proposal_id: "12" }),
      proposalTurn({ ...PROPOSAL, proposal_id: 12.5 }),
    ]
    for (const turn of cases) {
      serve()
      await openChat(turn)
      expect(screen.queryByRole("article", { name: /Proposition de workflow/ })).toBeNull()
      expect(within(log()).getAllByRole("group").length).toBeGreaterThan(0)
      cleanup()
    }
  })

  it("folds every tool row to a French label and summary; the raw name and arguments only when unfolded", async () => {
    serve()
    await openChat([
      envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart()),
      envelope(2, "tool.pre_call", toolPre("a", "mcp__poc__mail_read", { days: 7, limit: 20 })),
      envelope(3, "tool.post_call", toolPost("a", "mcp__poc__mail_read", "ok", "12 mails")),
      envelope(4, "tool.pre_call", toolPre("b", "mcp__thunderbird__getMessage", { messageId: "<SECRET-ID@example.com>", folderPath: "imap://owner@mail.example/INBOX" })),
      envelope(5, "tool.pre_call", toolPre("c", "mcp__other__frobnicate", { token: "sk-should-not-show" })),
    ])
    const rows = [...log().querySelectorAll("details:not(details details)")] as HTMLDetailsElement[]
    expect(rows).toHaveLength(3)
    const folded = rows.map((r) => r.querySelector(":scope > summary")!.textContent ?? "")
    expect(folded[0]).toContain("Lecture des mails")
    expect(folded[0]).toContain("7 derniers jours · 20 au plus")
    expect(folded[1]).toContain("Lecture d’un mail")
    expect(folded[2]).toContain("Action")
    for (const f of folded) expect(f).not.toMatch(/mcp__|mail_read|getMessage|frobnicate|SECRET-ID|imap:|sk-should/)
    // Unfolded: the exact name and the arguments, as text.
    rows[2].open = true
    expect(rows[2].textContent).toContain("mcp__other__frobnicate")
    expect(rows[2].textContent).toContain("sk-should-not-show")
    expect(rows[2].querySelector("code")?.textContent).toBe("mcp__other__frobnicate")
  })

  it("shows the prototype's task and workflow names for their ids, never the ids", async () => {
    serve(undefined, { ...STATE, tasks: [{ id: "task-77", title: "Payer Acme", status: "open" }], workflows: [{ id: "wf-9", name: "Factures", kind: "invoice", schema: null, steps: [] }] })
    await openChat([
      envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart()),
      envelope(2, "tool.pre_call", toolPre("a", "mcp__poc__task_done", { task_id: "task-77" })),
      envelope(3, "tool.pre_call", toolPre("b", "mcp__poc__workflow_disable", { workflow_id: "wf-9" })),
      envelope(4, "tool.pre_call", toolPre("c", "mcp__poc__task_reopen", { task_id: "task-unknown" })),
    ])
    const folded = [...log().querySelectorAll("details:not(details details) > summary")].map((x) => x.textContent ?? "")
    expect(folded[0]).toContain("Clôture d’une tâche« Payer Acme »")
    expect(folded[1]).toContain("Mise en pause d’un workflow« Factures »")
    expect(folded[2]).toContain("Réouverture d’une tâcheUne tâche")
    expect(folded.join(" ")).not.toMatch(/task-77|wf-9|task-unknown/)
  })

  it("renders the prototype's prefixed proposal tool as a card, not the same name from another server", async () => {
    const turn = (name: string) => [
      envelope(0, "session.start", sessionStart()), envelope(1, "turn.start", turnStart()),
      envelope(2, "tool.pre_call", toolPre("p", name, { message: "x" })), envelope(3, "tool.post_call", toolPost("p", name, "ok", PROPOSAL_OUTPUT)),
    ]
    serve()
    await openChat(turn("mcp__poc__workflow_propose"))
    expect(screen.getByRole("article", { name: "Proposition de workflow : Tâche pour chaque facture" })).toBeTruthy()
    cleanup()
    serve()
    await openChat(turn("mcp__other__workflow_propose"))
    expect(screen.queryByRole("article", { name: /Proposition de workflow/ })).toBeNull()
  })
})

// ── Markdown ────────────────────────────────────────────────────────────────────────────────────────────────────

describe("safe markdown", () => {
  it("renders the subset as elements and never as HTML", () => {
    const { container } = render(<Markdown text={"# Titre\n\n**gras** et *italique* et `code`\n\n- un\n- deux\n\n```\n<b>brut</b>\n```\n\n<script>alert(1)</script> <img src=x onerror=alert(1)>"} />)
    expect(container.querySelector("strong")?.textContent).toBe("gras")
    expect(container.querySelector("pre code")?.textContent).toBe("<b>brut</b>")
    expect(container.querySelector("script, img, b")).toBeNull()
    expect(container.textContent).toContain("<script>alert(1)</script>")
  })
  it("opens only http, https and mailto links, in a new tab without referrer", () => {
    const { container } = render(<Markdown text={"[ok](https://acme.example/f) [js](javascript:alert(1)) [rel](/api/state)"} />)
    expect([...container.querySelectorAll("a")].map((a) => a.getAttribute("href"))).toEqual(["https://acme.example/f"])
    expect(container.querySelector("a")?.getAttribute("rel")).toBe("noopener noreferrer nofollow")
    expect(safeHref("JAVASCRIPT:alert(1)")).toBeNull()
  })
})

void FINAL; void STEP; void frame
