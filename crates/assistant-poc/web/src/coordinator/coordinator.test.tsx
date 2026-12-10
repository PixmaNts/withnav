// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { App } from "../app"
import { Markdown, safeHref } from "../lib/markdown"
import { apply, applyOnce, emptyChat, markGap, mergeHistory, parseEvent, parseHistory, type Chat, type CoordinatorEvent, type TurnItem } from "./model"
import {
  END_OK, FINAL, FULL_TURN, HISTORY, M, OPENING, PERMISSION, PROPOSAL, RESOLVED, T, TOOL_READ, TOOL_READ_END, TOOL_SEARCH, TOOL_SEARCH_END,
  MockEventSource, deltas,
} from "./mock"

// ── Fake server ─────────────────────────────────────────────────────────────────────────────────────────────────

type Call = { method: string; path: string; body: string | null }
type Reply = { status: number; body?: unknown; raw?: string } | "network"
let calls: Call[] = []
let routes: (c: Call) => Reply | undefined = () => undefined

const STATE = {
  workflows: [], outbox: [], tasks: [], trace: [], mails: [], model_configured: true,
  capabilities: ["conversation", "ask", "coordinator"],
}

function serve(extra?: (c: Call) => Reply | undefined, state: object = STATE) {
  calls = []
  routes = (c) => {
    const e = extra?.(c)
    if (e) return e
    if (c.path === "/api/state") return { status: 200, body: state }
    if (c.path === "/api/conversation") return { status: 200, body: { messages: [] } }
    if (c.path === "/api/coordinator/history") return { status: 200, body: { messages: [] } }
    if (c.path === "/api/coordinator/messages" && c.method === "POST") return { status: 200, body: { turn_id: T } }
    if (c.path.startsWith("/api/coordinator/permissions/") && c.method === "POST") return { status: 204 }
    if (c.path === "/api/coordinator/cancel" && c.method === "POST") return { status: 204 }
    return undefined
  }
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const r = routes(c) ?? { status: 404, raw: "" }
    if (r === "network") throw new TypeError("Failed to fetch")
    return new Response(r.status === 204 ? null : r.raw ?? (r.body === undefined ? "" : JSON.stringify(r.body)), { status: r.status })
  }))
}
const posts = (path?: string) => calls.filter((c) => c.method === "POST" && (path === undefined || c.path === path))
const historyReads = () => calls.filter((c) => c.path === "/api/coordinator/history").length

beforeEach(() => {
  location.hash = ""
  Element.prototype.scrollIntoView = () => {}
  MockEventSource.reset()
  vi.stubGlobal("EventSource", MockEventSource)
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const settle = () => act(async () => { await new Promise((r) => setTimeout(r, 0)) })
async function openChat() {
  location.hash = "conversation"
  render(<App />)
  await screen.findByRole("heading", { name: "Coordinateur" })
  await settle()
  const es = MockEventSource.latest
  await act(async () => es.open())
  return es
}
const emit = (es: MockEventSource, ...evs: object[]) => act(async () => { for (const e of evs) es.emit(e) })
const composer = () => screen.getByLabelText("Message au coordinateur") as HTMLTextAreaElement
const log = () => screen.getByRole("region", { name: "Conversation avec le coordinateur" })

// ── Model ───────────────────────────────────────────────────────────────────────────────────────────────────────

describe("coordinator events", () => {
  it("reads every event type in its exact contract shape", () => {
    const all = [
      { type: "turn.start", turn_id: "t" },
      { type: "text.delta", turn_id: "t", message_id: "m", delta: "Bon" },
      { type: "tool.start", turn_id: "t", call_id: "c", name: "mail.search", summary: "s", args: { days: 7 } },
      { type: "tool.end", turn_id: "t", call_id: "c", ok: false, summary: "boom", output_excerpt: "trace" },
      { type: "permission.request", turn_id: "t", request_id: "r", tool: "create_task", summary: "s", detail: "d", options: ["allow_once", "allow_always", "deny"] },
      { type: "permission.resolved", request_id: "r", decision: "deny" },
      { type: "proposal", turn_id: "t", proposal_id: "12" },
      { type: "turn.end", turn_id: "t", ok: false, error: "cancelled" },
    ]
    const parsed = all.map((e) => parseEvent(JSON.stringify(e)))
    expect(parsed.map((p) => p?.type)).toEqual(all.map((e) => e.type))
    expect(parsed[4]).toMatchObject({ request_id: "r", options: ["allow_once", "allow_always", "deny"] })
    expect(parsed[7]).toEqual({ type: "turn.end", turn_id: "t", ok: false, error: "cancelled" })
  })

  it("drops malformed events and unknown permission options instead of guessing", () => {
    expect(parseEvent("not json")).toBeNull()
    expect(parseEvent(JSON.stringify({ type: "text.delta", turn_id: "t", delta: "x" }))).toBeNull() // no message_id
    expect(parseEvent(JSON.stringify({ type: "tool.end", turn_id: "t", call_id: "c", ok: "yes" }))).toBeNull()
    expect(parseEvent(JSON.stringify({ type: "mystery", turn_id: "t" }))).toBeNull()
    const p = parseEvent(JSON.stringify({ ...PERMISSION, options: ["deny", "allow_forever", "allow_once"] }))
    expect(p).toMatchObject({ options: ["allow_once", "deny"] })
  })

  const run = (evs: object[], chat: Chat = emptyChat) => evs.reduce<Chat>((c, e) => apply(c, parseEvent(JSON.stringify(e)) as CoordinatorEvent), chat)
  const turn = (c: Chat) => c.items.find((x): x is TurnItem => x.kind === "assistant")!

  it("keeps interleaved text, tools, permission and proposal in arrival order", () => {
    const c = run(FULL_TURN)
    const t = turn(c)
    expect(t.blocks.map((b) => b.kind)).toEqual(["text", "tool", "tool", "permission", "tool", "text", "proposal"])
    expect(t.blocks[0]).toMatchObject({ kind: "text", text: OPENING })
    expect(t.blocks[5]).toMatchObject({ kind: "text", text: FINAL })
    expect(t.blocks[2]).toMatchObject({ kind: "tool", state: "error", result: "Pièce jointe illisible : PDF protégé par mot de passe" })
    expect(t.blocks[3]).toMatchObject({ kind: "permission", state: "resolved", decision: "allow_once" })
    expect(t.status).toBe("done")
    expect(c.running).toBeNull()
  })

  it("never adds a second card for a repeated event, but can't tell a repeated delta without an event id", () => {
    const once = run([{ type: "turn.start", turn_id: T }, TOOL_SEARCH, TOOL_SEARCH, PERMISSION, PERMISSION, PROPOSAL, PROPOSAL, { type: "turn.start", turn_id: T }])
    expect(once.items).toHaveLength(1)
    expect(turn(once).blocks.map((b) => b.kind)).toEqual(["tool", "permission", "proposal"])
    const d = { type: "text.delta", turn_id: T, message_id: M, delta: "ab" }
    const ev = parseEvent(JSON.stringify(d))!
    expect((turn(applyOnce(applyOnce(emptyChat, ev, ""), ev, "")).blocks[0] as { text: string }).text).toBe("abab")
    expect((turn(applyOnce(applyOnce(emptyChat, ev, "e1"), ev, "e1")).blocks[0] as { text: string }).text).toBe("ab")
  })

  it("closes a pending permission and an unfinished tool when the turn ends", () => {
    const c = run([{ type: "turn.start", turn_id: T }, TOOL_READ, PERMISSION, { type: "turn.end", turn_id: T, ok: false, error: "cancelled" }])
    const t = turn(c)
    expect(t).toMatchObject({ status: "failed", error: "cancelled" })
    expect(t.blocks.map((b) => (b as { state: string }).state)).toEqual(["unfinished", "closed"])
  })

  it("marks a turn first seen mid-way, and any running turn after a gap, as partial", () => {
    const mid = run(deltas(T, M, "suite"))
    expect(turn(mid).partial).toBe(true)
    const started = run([{ type: "turn.start", turn_id: T }])
    expect(turn(started).partial).toBe(false)
    const gap = markGap(started)
    expect(turn(gap).partial).toBe(true)
    expect(gap.running).toEqual({ turn_id: T, certain: false })
  })

  it("merges the history without losing a running turn or duplicating saved messages", () => {
    const h = parseHistory(HISTORY)!
    expect(h.unreadable).toBe(0)
    let c: Chat = { ...emptyChat, items: [{ kind: "owner", key: "local:1", text: "Bonjour ! Qu’est-ce que tu sais faire ?", at: null, turn_id: "turn-5", status: "sent", note: null }] }
    c = run([{ type: "turn.start", turn_id: T }, ...deltas(T, M, "en cours")], c)
    const merged = mergeHistory(c, h)
    expect(merged.items.map((x) => x.key)).toEqual(["h:h1", "h:h2", `turn:${T}`])
    expect(parseHistory({ messages: [{ role: "robot", text: "x" }, { role: "assistant", text: "ok", blocks: [{ type: "weird" }] }] })!.unreadable).toBe(2)
  })
})

// ── Markdown ────────────────────────────────────────────────────────────────────────────────────────────────────

describe("safe markdown", () => {
  it("renders the subset as elements and never as HTML", () => {
    const { container } = render(<Markdown text={"# Titre\n\n**gras** et *italique* et `code`\n\n- un\n- deux\n\n1. premier\n\n```\n<b>brut</b>\n```\n\n<script>alert(1)</script> <img src=x onerror=alert(1)>"} />)
    expect(container.querySelector("h3")?.textContent).toBe("Titre")
    expect(container.querySelector("strong")?.textContent).toBe("gras")
    expect(container.querySelector("em")?.textContent).toBe("italique")
    expect(container.querySelectorAll("li")).toHaveLength(3)
    expect(container.querySelector("pre code")?.textContent).toBe("<b>brut</b>")
    expect(container.querySelector("script, img, b")).toBeNull()
    expect(container.textContent).toContain("<script>alert(1)</script>")
  })

  it("opens only http, https and mailto links, in a new tab without referrer", () => {
    const { container } = render(<Markdown text={"[ok](https://acme.example/f) [js](javascript:alert(1)) [data](data:text/html,x) [rel](/api/state) https://b.example/x."} />)
    const links = [...container.querySelectorAll("a")]
    expect(links.map((a) => a.getAttribute("href"))).toEqual(["https://acme.example/f", "https://b.example/x"])
    expect(links[0].getAttribute("rel")).toBe("noopener noreferrer nofollow")
    expect(links[0].getAttribute("target")).toBe("_blank")
    expect(container.innerHTML).not.toContain("javascript:alert(1)\"")
    expect(safeHref("JAVASCRIPT:alert(1)")).toBeNull()
    expect(safeHref("mailto:a@b.example")).toBe("mailto:a@b.example")
  })

  it("shows an unfinished stream literally: an open fence as code, an open ** as text", () => {
    const { container } = render(<Markdown text={"Début **pas fini\n\n```\nconst a = 1"} />)
    expect(container.querySelector("strong")).toBeNull()
    expect(container.querySelector("pre")?.textContent).toBe("const a = 1")
  })
})

// ── Screen ──────────────────────────────────────────────────────────────────────────────────────────────────────

describe("Coordinator chat", () => {
  it("keeps the proposal chat and opens no stream when the server doesn't list coordinator", async () => {
    serve(undefined, { ...STATE, capabilities: ["conversation"] })
    location.hash = "conversation"
    render(<App />)
    await screen.findByRole("heading", { name: "Conversation" })
    await settle()
    expect(MockEventSource.instances).toHaveLength(0)
    expect(calls.some((c) => c.path.startsWith("/api/coordinator"))).toBe(false)
  })

  it("shows three examples on an empty chat; a click fills the composer and sends nothing", async () => {
    serve()
    const es = await openChat()
    expect(es.url).toBe("/api/coordinator/events")
    expect(screen.getByText("En direct")).toBeTruthy()
    const examples = within(log()).getAllByRole("button")
    expect(examples).toHaveLength(3)
    fireEvent.click(examples[1])
    expect(composer().value).toContain("mails")
    expect(posts()).toHaveLength(0)
  })

  it("sends on Enter only, then streams every event type into one turn", async () => {
    serve()
    const es = await openChat()
    fireEvent.change(composer(), { target: { value: "Ligne 1" } })
    fireEvent.keyDown(composer(), { key: "Enter", shiftKey: true })
    expect(posts()).toHaveLength(0)
    fireEvent.keyDown(composer(), { key: "Enter" })
    await settle()
    expect(posts("/api/coordinator/messages").map((c) => c.body)).toEqual([JSON.stringify({ text: "Ligne 1" })])
    expect(composer().value).toBe("")
    expect(screen.getByRole("button", { name: "Arrêter le tour en cours" })).toBeTruthy()
    expect(screen.queryByRole("button", { name: "Envoyer le message" })).toBeNull()

    await emit(es, { type: "turn.start", turn_id: T }, ...deltas(T, M, OPENING))
    expect(log().textContent).toContain(OPENING)
    // Streamed text is not a live region: one status line speaks for the turn instead of every token.
    expect(log().getAttribute("aria-live")).toBeNull()
    expect(document.body.textContent).toContain("Le coordinateur répond…")

    await emit(es, TOOL_SEARCH, TOOL_SEARCH_END, TOOL_READ, TOOL_READ_END)
    expect(log().textContent).toContain("mail.search")
    expect(log().textContent).toContain("12 mails trouvés")
    expect(log().textContent).toContain("Pièce jointe illisible : PDF protégé par mot de passe")
    expect(within(log()).getByText("Échec")).toBeTruthy()

    await emit(es, PERMISSION)
    expect(screen.getByRole("heading", { name: PERMISSION.summary })).toBeTruthy()
    expect(document.body.textContent).toContain(`Autorisation demandée : ${PERMISSION.summary}`)
    await emit(es, RESOLVED, ...deltas(T, M, FINAL, 12), PROPOSAL, END_OK)
    expect(log().querySelector("a[href='https://acme.example/factures/2026-12']")).toBeTruthy()
    expect(screen.getByText("Détails indisponibles")).toBeTruthy()
    expect(screen.queryByRole("button", { name: /Approuver/ })).toBeNull()
    expect(posts("/api/approve")).toHaveLength(0)
    expect(document.body.textContent).toContain("Réponse terminée")
    expect(screen.getByRole("button", { name: "Envoyer le message" })).toBeTruthy()
    // A turn seen from its start needs no history re-read at its end.
    expect(historyReads()).toBe(1)
  })

  it("sends one permission choice per click, waits for permission.resolved, and never decides alone", async () => {
    serve()
    const es = await openChat()
    await emit(es, { type: "turn.start", turn_id: T }, PERMISSION)
    expect(posts()).toHaveLength(0)
    const once = screen.getByRole("button", { name: `Autoriser une fois : ${PERMISSION.summary}` })
    fireEvent.click(once)
    fireEvent.click(once)
    expect(screen.getByRole("button", { name: `Refuser : ${PERMISSION.summary}` }).hasAttribute("disabled")).toBe(true)
    await settle()
    expect(posts().map((c) => [c.path, c.body])).toEqual([["/api/coordinator/permissions/perm-1", JSON.stringify({ decision: "allow_once" })]])
    // 204 is not the decision: the card waits for the server's event.
    expect(log().textContent).toContain("En attente de la confirmation du serveur")
    expect(log().textContent).not.toContain("Décision enregistrée")
    await emit(es, PERMISSION) // a repeat changes nothing
    expect(screen.queryByRole("button", { name: `Autoriser une fois : ${PERMISSION.summary}` })).toBeNull()
    await emit(es, RESOLVED)
    expect(log().textContent).toContain("Décision enregistrée : autorisé une fois.")
  })

  it("keeps a refused choice pending, closes a stale one, and never resends a lost one", async () => {
    let reply: Reply = { status: 500, body: { error: "panne" } }
    serve((c) => (c.path.startsWith("/api/coordinator/permissions/") ? reply : undefined))
    const es = await openChat()
    await emit(es, { type: "turn.start", turn_id: T }, PERMISSION)
    fireEvent.click(screen.getByRole("button", { name: `Toujours autoriser : ${PERMISSION.summary}` }))
    await settle()
    expect(screen.getByRole("alert").textContent).toContain("Choix non enregistré : panne (HTTP 500)")
    expect(screen.getByRole("button", { name: `Toujours autoriser : ${PERMISSION.summary}` }).hasAttribute("disabled")).toBe(false)

    reply = "network"
    fireEvent.click(screen.getByRole("button", { name: `Refuser : ${PERMISSION.summary}` }))
    await settle()
    expect(log().textContent).toContain("Choix « Refuser » : résultat inconnu.")
    expect(screen.queryByRole("button", { name: `Refuser : ${PERMISSION.summary}` })).toBeNull()
    expect(posts()).toHaveLength(2)

    await emit(es, { ...PERMISSION, request_id: "perm-2" })
    reply = { status: 409, body: { error: "déjà décidée" } }
    fireEvent.click(screen.getByRole("button", { name: `Autoriser une fois : ${PERMISSION.summary}` }))
    await settle()
    expect(log().textContent).toContain("Le serveur n’attend plus ce choix : déjà décidée (HTTP 409)")
  })

  it("stops a running turn: cancel on click, shown stopped only at turn.end", async () => {
    serve()
    const es = await openChat()
    await emit(es, { type: "turn.start", turn_id: T }, ...deltas(T, M, "Je cherche"))
    fireEvent.click(screen.getByRole("button", { name: "Arrêter le tour en cours" }))
    await settle()
    expect(posts("/api/coordinator/cancel")).toHaveLength(1)
    expect(log().textContent).toContain("Arrêt demandé, en attente du serveur")
    await emit(es, { type: "turn.end", turn_id: T, ok: false, error: "Arrêté à votre demande." })
    expect(log().textContent).toContain("Tour interrompu : Arrêté à votre demande.")
    expect(screen.queryByRole("button", { name: "Arrêter le tour en cours" })).toBeNull()
  })

  it("keeps the message on a busy 409 and offers to stop the turn running elsewhere", async () => {
    serve((c) => (c.path === "/api/coordinator/messages" ? { status: 409, body: { error: "Un tour est en cours.", operation: "coordinator" } } : undefined))
    await openChat()
    fireEvent.change(composer(), { target: { value: "Encore ?" } })
    fireEvent.click(screen.getByRole("button", { name: "Envoyer le message" }))
    await settle()
    expect(composer().value).toBe("Encore ?")
    expect(screen.getByRole("alert").textContent).toContain("un tour est déjà en cours")
    expect(log().textContent).not.toContain("Encore ?")
    expect(screen.getByRole("button", { name: "Arrêter le tour en cours" })).toBeTruthy()
  })

  it("says a lost send may have arrived, and doesn't resend it", async () => {
    serve((c) => (c.path === "/api/coordinator/messages" ? "network" : undefined))
    await openChat()
    fireEvent.change(composer(), { target: { value: "Bonjour" } })
    fireEvent.keyDown(composer(), { key: "Enter" })
    await settle()
    expect(log().textContent).toContain("Statut inconnu : ce message a pu être reçu ou non.")
    expect(posts("/api/coordinator/messages")).toHaveLength(1)
    expect(historyReads()).toBe(2)
  })

  it("shows a dropped stream, marks the turn partial, re-reads history on reconnect, and retries a closed stream", async () => {
    serve()
    const es = await openChat()
    await emit(es, { type: "turn.start", turn_id: T }, ...deltas(T, M, "Avant"))
    await act(async () => es.drop())
    expect(screen.getByText("Reconnexion…")).toBeTruthy()
    expect(log().textContent).toContain("Une partie de ce tour a pu manquer")
    // The turn may have ended during the gap: sending is offered again (the server answers 409 if not).
    expect(screen.getByRole("button", { name: "Envoyer le message" })).toBeTruthy()
    const before = historyReads()
    await act(async () => es.open())
    await settle()
    expect(historyReads()).toBe(before + 1)
    expect(screen.getByText("En direct")).toBeTruthy()
    await emit(es, END_OK)
    await settle()
    expect(historyReads()).toBe(before + 2) // a partial turn is re-read at its end

    await act(async () => es.fail())
    expect(screen.getByText("Flux coupé")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: "Reconnecter" }))
    await settle()
    expect(MockEventSource.instances).toHaveLength(2)
    expect(es.readyState).toBe(MockEventSource.CLOSED)
  })

  it("renders saved history and counts unreadable stream events without showing them", async () => {
    serve((c) => (c.path === "/api/coordinator/history" ? { status: 200, body: HISTORY } : undefined))
    const es = await openChat()
    expect(log().textContent).toContain("Bonjour ! Qu’est-ce que tu sais faire ?")
    expect(within(log()).getAllByRole("listitem").length).toBeGreaterThanOrEqual(3)
    await act(async () => { es.emit("{oops"); es.emit({ type: "text.delta", turn_id: T }) })
    expect(log().textContent).toContain("2 événements du flux illisibles, ignorés.")
  })

  it("accepts events sent under their type name as well", async () => {
    serve()
    const es = await openChat()
    await act(async () => { es.emit({ type: "turn.start", turn_id: T }, { named: true }); es.emit(deltas(T, M, "Nommé", 10)[0], { named: true }) })
    expect(log().textContent).toContain("Nommé")
  })
})
