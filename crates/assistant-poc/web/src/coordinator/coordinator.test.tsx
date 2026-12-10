// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { App } from "../app"
import { Markdown, safeHref } from "../lib/markdown"
import { apply, emptyChat, fromSnapshot, parseEvent, parseSnapshot, patchPermission, type Chat, type CoordinatorEvent, type TurnItem } from "./model"
import { STREAM_TIMING } from "./sse"
import {
  ASK, END_OK, FILE_PERMISSION, FINAL, FULL_TURN, HISTORY, M, MockStream, OPENING, PERMISSION, PROPOSAL, RESOLVED, T, TOOL_READ, TOOL_READ_END,
  TOOL_SEARCH, TOOL_SEARCH_END, WORKFLOW, deltas, frame,
} from "./mock"

// ── Fake server ─────────────────────────────────────────────────────────────────────────────────────────────────

type Call = { method: string; path: string; body: string | null }
type Reply = { status: number; body?: unknown; raw?: string } | "network"
let calls: Call[] = []
let stream: MockStream
let streamStatus = 200
let historyBody: unknown

const STATE = {
  workflows: [], outbox: [], tasks: [], trace: [], mails: [], model_configured: true,
  capabilities: ["conversation", "ask", "coordinator"],
}
const EMPTY_HISTORY = { messages: [], active_turn: null, last_event_id: 40 }

function serve(extra?: (c: Call) => Reply | undefined, state: object = STATE) {
  calls = []
  stream = new MockStream()
  stream.setNextId(41)
  streamStatus = 200
  historyBody = EMPTY_HISTORY
  vi.stubGlobal("fetch", vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://127.0.0.1")
    const c: Call = { method: init?.method ?? "GET", path: url.pathname, body: typeof init?.body === "string" ? init.body : null }
    calls.push(c)
    const e = extra?.(c)
    const r: Reply | undefined = e ?? (
      c.path === "/api/state" ? { status: 200, body: state }
        : c.path === "/api/conversation" ? { status: 200, body: { messages: [] } }
          : c.path === "/api/coordinator/history" ? { status: 200, body: historyBody }
            : c.path === "/api/coordinator/messages" && c.method === "POST" ? { status: 200, body: { turn_id: T } }
              : c.path.startsWith("/api/coordinator/permissions/") && c.method === "POST" ? { status: 204 }
                : c.path === "/api/coordinator/cancel" && c.method === "POST" ? { status: 204 }
                  : (c.path === "/api/approve" || c.path === "/api/refuse") && c.method === "POST" ? { status: 200, body: state }
                    : undefined)
    if (!e && c.path === "/api/coordinator/events") return stream.respond(init, streamStatus)
    const reply = r ?? { status: 404, raw: "" }
    if (reply === "network") throw new TypeError("Failed to fetch")
    return new Response(reply.status === 204 ? null : reply.raw ?? (reply.body === undefined ? "" : JSON.stringify(reply.body)), { status: reply.status })
  }))
}
const posts = (path?: string) => calls.filter((c) => c.method === "POST" && (path === undefined || c.path === path))
const historyReads = () => calls.filter((c) => c.path === "/api/coordinator/history").length
const streamReads = () => calls.filter((c) => c.path === "/api/coordinator/events").length

beforeEach(() => {
  location.hash = ""
  Element.prototype.scrollIntoView = () => {}
  Object.assign(STREAM_TIMING, { baseMs: 5, maxMs: 20, maxFailures: 3 })
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const settle = () => act(async () => { for (let i = 0; i < 4; i++) await new Promise((r) => setTimeout(r, 0)) })
async function openChat() {
  location.hash = "conversation"
  render(<App />)
  await screen.findByRole("heading", { name: "Coordinateur" })
  await waitFor(() => expect(stream.open).toBe(true))
  await settle()
}
const send = async (...evs: object[]) => { await act(async () => { stream.sendAll(evs) }); await settle() }
const composer = () => screen.getByLabelText("Message au coordinateur") as HTMLTextAreaElement
const log = () => screen.getByRole("region", { name: "Conversation avec le coordinateur" })

// ── Model ───────────────────────────────────────────────────────────────────────────────────────────────────────

const run = (evs: object[], chat: Chat = emptyChat) => evs.reduce<Chat>((c, e) => apply(c, parseEvent(JSON.stringify(e)) as CoordinatorEvent), chat)
const turn = (c: Chat) => c.items.find((x): x is TurnItem => x.kind === "assistant")!

describe("coordinator events", () => {
  it("reads every event type in its exact contract shape", () => {
    const all = [
      { type: "turn.start", turn_id: "t" },
      { type: "text.delta", turn_id: "t", message_id: "m", delta: "Bon" },
      { type: "tool.start", turn_id: "t", call_id: "c", name: "mail.search", summary: "s", args: { days: 7 } },
      { type: "tool.end", turn_id: "t", call_id: "c", ok: false, summary: "boom", output_excerpt: "trace" },
      { type: "permission.request", turn_id: "t", request_id: "r", tool: "file.access", summary: "s", detail: { path: "/tmp/x", mode: "read" }, options: ["allow_once", "allow_always", "deny"] },
      { type: "permission.resolved", request_id: "r", decision: "deny" },
      { ...PROPOSAL, turn_id: "t" },
      { type: "turn.end", turn_id: "t", ok: false, error: "cancelled" },
      { type: "resync" },
    ]
    const parsed = all.map((e) => parseEvent(JSON.stringify(e)))
    expect(parsed.map((p) => p?.type)).toEqual(all.map((e) => e.type))
    expect(parsed[4]).toMatchObject({ request_id: "r", detail: { kind: "file", path: "/tmp/x", mode: "read" }, options: ["allow_once", "allow_always", "deny"] })
    expect(parsed[6]).toMatchObject({ proposal_id: "12", raw_id: 12, status: "pending", errors: [], workflow: { name: WORKFLOW.name } })
    expect(parsed[7]).toEqual({ type: "turn.end", turn_id: "t", ok: false, error: "cancelled" })
  })

  it("drops malformed events and unknown options, and never takes an odd status or workflow at face value", () => {
    expect(parseEvent("not json")).toBeNull()
    expect(parseEvent(JSON.stringify({ type: "text.delta", turn_id: "t", delta: "x" }))).toBeNull()
    expect(parseEvent(JSON.stringify({ type: "tool.end", turn_id: "t", call_id: "c", ok: "yes" }))).toBeNull()
    expect(parseEvent(JSON.stringify({ type: "mystery", turn_id: "t" }))).toBeNull()
    expect(parseEvent(JSON.stringify({ ...PERMISSION, options: ["deny", "allow_forever", "allow_once"] }))).toMatchObject({ options: ["allow_once", "deny"] })
    expect(parseEvent(JSON.stringify({ ...PROPOSAL, status: "maybe", workflow: { name: "x" } }))).toMatchObject({ status: "unknown", workflow: null })
    expect(parseEvent(JSON.stringify({ ...FILE_PERMISSION, detail: { path: "/x", mode: "exec" } }))).toMatchObject({ detail: { kind: "json" } })
  })

  it("keeps interleaved text, tools, permission and proposal in arrival order", () => {
    const t = turn(run(FULL_TURN))
    expect(t.blocks.map((b) => b.kind)).toEqual(["text", "tool", "tool", "permission", "tool", "text", "proposal"])
    expect(t.blocks[0]).toMatchObject({ text: OPENING })
    expect(t.blocks[5]).toMatchObject({ text: FINAL })
    expect(t.blocks[2]).toMatchObject({ state: "error", result: "Pièce jointe illisible : PDF protégé par mot de passe" })
    expect(t.blocks[3]).toMatchObject({ state: "resolved", decision: "allow_once" })
    expect(t.status).toBe("done")
  })

  it("never adds a second card for a repeat, and updates a proposal's status in place", () => {
    const c = run([{ type: "turn.start", turn_id: T }, TOOL_SEARCH, TOOL_SEARCH, PERMISSION, PERMISSION, PROPOSAL, { ...PROPOSAL, status: "superseded" }])
    expect(turn(c).blocks.map((b) => b.kind)).toEqual(["tool", "permission", "proposal"])
    expect(turn(c).blocks[2]).toMatchObject({ status: "superseded" })
  })

  it("at turn end closes an unanswered permission but keeps a sent choice as sent", () => {
    let c = run([{ type: "turn.start", turn_id: T }, TOOL_READ, PERMISSION, { ...FILE_PERMISSION }])
    c = patchPermission(c, "perm-2", (b) => ({ ...b, state: "submitted", chosen: "allow_once" }))
    c = run([{ type: "turn.end", turn_id: T, ok: false, error: "cancelled" }], c)
    expect(turn(c).blocks.map((b) => (b as { state: string }).state)).toEqual(["unfinished", "closed", "submitted"])
  })

  it("rebuilds a running turn from the snapshot, with the one live permission card", () => {
    const snap = parseSnapshot({
      messages: [ASK],
      active_turn: {
        turn_id: T, message_id: M, text_so_far: "Je regarde",
        blocks_so_far: [{ ...TOOL_SEARCH, type: "tool", ok: true, result_summary: "12 mails" }, { type: "permission", request_id: "perm-old", tool: "x", summary: "old" }],
        pending_permission: { request_id: "perm-2", tool: "file.access", summary: "Lire", detail: { path: "/a", mode: "read" }, options: ["allow_once", "deny"] },
      },
      last_event_id: "41",
    })!
    expect(snap.lastEventId).toBe(41)
    expect(snap.active!.blocks.map((b) => [b.kind, (b as { state?: string }).state])).toEqual([["tool", "ok"], ["permission", "closed"], ["text", undefined], ["permission", "pending"]])
    const c = fromSnapshot(emptyChat, snap)
    expect(c.running).toEqual({ turn_id: T, certain: true })
    // The next delta continues the snapshot's text when nothing came after it.
    const onlyText = fromSnapshot(emptyChat, parseSnapshot({ messages: [], active_turn: { turn_id: T, message_id: M, text_so_far: "Je regarde", blocks_so_far: [] }, last_event_id: 1 })!)
    expect(turn(run([{ type: "text.delta", turn_id: T, message_id: M, delta: " vos mails" }], onlyText)).blocks).toEqual([{ kind: "text", message_id: M, text: "Je regarde vos mails" }])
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

describe("Coordinator chat: stream and snapshot", () => {
  it("keeps the proposal chat and opens no stream when the server doesn't list coordinator", async () => {
    serve(undefined, { ...STATE, capabilities: ["conversation"] })
    location.hash = "conversation"
    render(<App />)
    await screen.findByRole("heading", { name: "Conversation" })
    await settle()
    expect(calls.some((c) => c.path.startsWith("/api/coordinator"))).toBe(false)
  })

  it("reads the snapshot first, then opens the stream after its last_event_id", async () => {
    serve()
    await openChat()
    const firstHistory = calls.findIndex((c) => c.path === "/api/coordinator/history")
    const firstStream = calls.findIndex((c) => c.path === "/api/coordinator/events")
    expect(firstHistory).toBeGreaterThanOrEqual(0)
    expect(firstStream).toBeGreaterThan(firstHistory)
    expect(stream.requests[0]).toEqual({ lastEventId: "40", accept: "text/event-stream" })
    expect(screen.getByText("En direct")).toBeTruthy()
    const examples = within(log()).getAllByRole("button")
    expect(examples).toHaveLength(3)
    fireEvent.click(examples[1])
    expect(composer().value).toContain("mails")
    expect(posts()).toHaveLength(0)
  })

  it("joins the snapshot and the stream at the boundary without losing or repeating text", async () => {
    serve()
    historyBody = { messages: [ASK], active_turn: { turn_id: T, message_id: M, text_so_far: "Je regarde", blocks_so_far: [] }, last_event_id: 41 }
    await openChat()
    expect(stream.requests[0].lastEventId).toBe("41")
    expect(log().textContent).toContain("Je regarde")
    expect(screen.getByRole("button", { name: "Arrêter le tour en cours" })).toBeTruthy()
    await act(async () => {
      stream.send({ type: "text.delta", turn_id: T, message_id: M, delta: " DOUBLON40" }, 40)
      stream.send({ type: "text.delta", turn_id: T, message_id: M, delta: " DOUBLON41" }, 41)
      stream.send({ type: "text.delta", turn_id: T, message_id: M, delta: " vos mails" }, 42)
    })
    await settle()
    expect(log().textContent).toContain("Je regarde vos mails")
    expect(log().textContent).not.toContain("DOUBLON")
  })

  it("parses a whole turn sent in arbitrary fragments, multibyte characters split included", async () => {
    serve()
    await openChat()
    const text = FULL_TURN.map((e, i) => frame(e, 41 + i)).join("").replace(/\n/g, "\r\n")
    const bytes = new TextEncoder().encode(text)
    await act(async () => { for (let i = 0; i < bytes.length; i += 7) stream.pushBytes(bytes.slice(i, i + 7)) })
    await settle()
    expect(log().textContent).toContain(OPENING)
    expect(log().textContent).toContain("Voici ce que j’ai trouvé")
    expect(log().textContent).toContain("125,00 €")
    expect(screen.getByText("Réponse terminée", { selector: "[role=status]" })).toBeTruthy()
  })

  it("reconnects after a drop from the last applied id, and drops the replayed events", async () => {
    serve()
    await openChat()
    await send({ type: "turn.start", turn_id: T }, { type: "text.delta", turn_id: T, message_id: M, delta: "Avant" })
    await act(async () => stream.fail())
    await waitFor(() => expect(stream.requests).toHaveLength(2))
    expect(stream.requests[1].lastEventId).toBe("42")
    await settle()
    expect(screen.getByText("En direct")).toBeTruthy()
    await act(async () => {
      stream.send({ type: "text.delta", turn_id: T, message_id: M, delta: "Avant" }, 42) // replayed
      stream.send({ type: "text.delta", turn_id: T, message_id: M, delta: " après" }, 43)
    })
    await settle()
    expect(log().textContent).toContain("Avant après")
    expect(log().textContent).not.toContain("AvantAvant")
    // A normal end of the response reconnects too, still from the last id.
    await act(async () => stream.end())
    await waitFor(() => expect(stream.requests).toHaveLength(3))
    expect(stream.requests[2].lastEventId).toBe("43")
    expect(historyReads()).toBe(1)
  })

  it("on resync reloads the history and resumes from its id, even one lower after a server restart", async () => {
    serve()
    await openChat()
    await send({ type: "turn.start", turn_id: T }, ...deltas(T, M, "Ancien texte"))
    historyBody = { messages: [ASK, { id: "a7", role: "assistant", text: "Réponse complète relue.", at: null, turn_id: T, blocks: [] }], active_turn: null, last_event_id: 3 }
    await act(async () => stream.send({ type: "resync" }, null))
    await waitFor(() => expect(historyReads()).toBe(2))
    await waitFor(() => expect(stream.requests).toHaveLength(2))
    expect(stream.requests[1].lastEventId).toBe("3")
    await settle()
    expect(log().textContent).toContain("Réponse complète relue.")
    expect(log().textContent).not.toContain("Ancien texte")
    await send({ type: "turn.start", turn_id: "turn-8" }, { type: "text.delta", turn_id: "turn-8", message_id: "m8", delta: "Nouveau processus" })
    expect(log().textContent).toContain("Nouveau processus")
    // The named form of the event resyncs as well.
    await act(async () => stream.push("event: resync\ndata: {}\n\n"))
    await waitFor(() => expect(historyReads()).toBe(3))
  })

  it("says when the stream is refused, and Reconnecter starts again from the snapshot", async () => {
    serve()
    streamStatus = 404
    location.hash = "conversation"
    render(<App />)
    await screen.findByText("Flux coupé")
    expect(streamReads()).toBe(1)
    streamStatus = 200
    fireEvent.click(screen.getByRole("button", { name: "Reconnecter" }))
    await waitFor(() => expect(stream.open).toBe(true))
    await settle()
    expect(historyReads()).toBe(2)
    expect(screen.getByText("En direct")).toBeTruthy()
  })

  it("renders saved history and counts unreadable stream events without showing them", async () => {
    serve()
    historyBody = HISTORY
    await openChat()
    expect(log().textContent).toContain("Bonjour ! Qu’est-ce que tu sais faire ?")
    await act(async () => { stream.push("data: {oops\n\n"); stream.send({ type: "text.delta", turn_id: T }) })
    await settle()
    expect(log().textContent).toContain("2 événements du flux illisibles, ignorés.")
  })
})

describe("Coordinator chat: turns", () => {
  it("sends on Enter only, then streams every event type into one turn", async () => {
    serve()
    await openChat()
    fireEvent.change(composer(), { target: { value: "Ligne 1" } })
    fireEvent.keyDown(composer(), { key: "Enter", shiftKey: true })
    expect(posts()).toHaveLength(0)
    fireEvent.keyDown(composer(), { key: "Enter" })
    await settle()
    expect(posts("/api/coordinator/messages").map((c) => c.body)).toEqual([JSON.stringify({ text: "Ligne 1" })])
    expect(composer().value).toBe("")
    expect(screen.getByRole("button", { name: "Arrêter le tour en cours" })).toBeTruthy()

    await send({ type: "turn.start", turn_id: T }, ...deltas(T, M, OPENING))
    expect(log().textContent).toContain(OPENING)
    // Streamed text is not a live region: one status line speaks for the turn instead of every token.
    expect(log().getAttribute("aria-live")).toBeNull()
    expect(document.body.textContent).toContain("Le coordinateur répond…")
    await send(TOOL_SEARCH, TOOL_SEARCH_END, TOOL_READ, TOOL_READ_END)
    expect(log().textContent).toContain("12 mails trouvés")
    expect(log().textContent).toContain("Pièce jointe illisible : PDF protégé par mot de passe")
    expect(within(log()).getByText("Échec")).toBeTruthy()
    await send(PERMISSION)
    expect(document.body.textContent).toContain(`Autorisation demandée : ${PERMISSION.summary}`)
    await send(RESOLVED, ...deltas(T, M, FINAL, 12), PROPOSAL, END_OK)
    expect(log().querySelector("a[href='https://acme.example/factures/2026-12']")).toBeTruthy()
    expect(screen.getByRole("heading", { name: WORKFLOW.name })).toBeTruthy()
    expect(document.body.textContent).toContain("Réponse terminée")
    expect(screen.getByRole("button", { name: "Envoyer le message" })).toBeTruthy()
    expect(historyReads()).toBe(1)
  })

  it("stops a running turn: cancel on click, shown stopped only at turn.end", async () => {
    serve()
    await openChat()
    await send({ type: "turn.start", turn_id: T }, ...deltas(T, M, "Je cherche"))
    fireEvent.click(screen.getByRole("button", { name: "Arrêter le tour en cours" }))
    await settle()
    expect(posts("/api/coordinator/cancel")).toHaveLength(1)
    expect(log().textContent).toContain("Arrêt demandé, en attente du serveur")
    await send({ type: "turn.end", turn_id: T, ok: false, error: "Arrêté à votre demande." })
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

  it("says a lost send may have arrived, doesn't resend it, and re-reads the history", async () => {
    serve((c) => (c.path === "/api/coordinator/messages" ? "network" : undefined))
    await openChat()
    fireEvent.change(composer(), { target: { value: "Bonjour" } })
    fireEvent.keyDown(composer(), { key: "Enter" })
    await settle()
    expect(log().textContent).toContain("Statut inconnu : ce message a pu être reçu ou non.")
    expect(posts("/api/coordinator/messages")).toHaveLength(1)
    await waitFor(() => expect(historyReads()).toBe(2))
  })
})

describe("Coordinator chat: permissions", () => {
  it("shows a file.access request with its path and mode, and sends only the clicked choice, once", async () => {
    serve()
    await openChat()
    await send({ type: "turn.start", turn_id: T }, FILE_PERMISSION)
    expect(log().textContent).toContain("/home/owner/Documents/factures/2026-12.csv")
    expect(within(log()).getByText("Écriture")).toBeTruthy()
    expect(posts()).toHaveLength(0)
    const once = screen.getByRole("button", { name: `Autoriser une fois : ${FILE_PERMISSION.summary}` })
    fireEvent.click(once)
    fireEvent.click(once)
    expect(screen.getByRole("button", { name: `Refuser : ${FILE_PERMISSION.summary}` }).hasAttribute("disabled")).toBe(true)
    await settle()
    expect(posts().map((c) => [c.path, c.body])).toEqual([["/api/coordinator/permissions/perm-2", JSON.stringify({ decision: "allow_once" })]])
    // 204 is not the decision: the card waits for the server's event.
    expect(log().textContent).toContain("En attente de la confirmation du serveur")
    await send(FILE_PERMISSION) // a repeat changes nothing
    expect(screen.queryByRole("button", { name: `Autoriser une fois : ${FILE_PERMISSION.summary}` })).toBeNull()
    await send({ type: "permission.resolved", request_id: "perm-2", decision: "allow_once" })
    expect(log().textContent).toContain("Décision enregistrée : autorisé une fois.")
  })

  it("offers the snapshot's pending permission, and a resync never repeats or forgets a sent choice", async () => {
    serve()
    const snapshot = { messages: [ASK], active_turn: { turn_id: T, message_id: M, text_so_far: "", blocks_so_far: [], pending_permission: { ...FILE_PERMISSION, detail: { path: "/srv/a.txt", mode: "read" } } }, last_event_id: 41 }
    historyBody = snapshot
    await openChat()
    expect(within(log()).getByText("Lecture")).toBeTruthy()
    fireEvent.click(screen.getByRole("button", { name: `Refuser : ${FILE_PERMISSION.summary}` }))
    await settle()
    expect(posts()).toHaveLength(1)
    await act(async () => stream.send({ type: "resync" }, null))
    await waitFor(() => expect(historyReads()).toBe(2))
    await settle()
    expect(log().textContent).toContain("Choix envoyé : « Refuser »")
    expect(screen.queryByRole("button", { name: `Refuser : ${FILE_PERMISSION.summary}` })).toBeNull()
    expect(posts()).toHaveLength(1)
  })

  it("keeps a refused choice pending, closes an inactive request, and never resends a lost one", async () => {
    let reply: Reply = { status: 500, body: { error: "panne" } }
    serve((c) => (c.path.startsWith("/api/coordinator/permissions/") ? reply : undefined))
    await openChat()
    await send({ type: "turn.start", turn_id: T }, PERMISSION)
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
    // The server can still confirm it: the event settles the unknown outcome.
    await send({ type: "permission.resolved", request_id: "perm-1", decision: "deny" })
    expect(log().textContent).toContain("Décision enregistrée : refusé.")

    await send({ ...PERMISSION, request_id: "perm-3", summary: "Autre action" })
    reply = { status: 409, body: { error: "demande inactive" } }
    fireEvent.click(screen.getByRole("button", { name: "Autoriser une fois : Autre action" }))
    await settle()
    expect(log().textContent).toContain("Le serveur n’attend plus ce choix : demande inactive (HTTP 409) Rien n’a été autorisé par ce clic.")
  })

  it("says when a turn ends after a sent choice that was never confirmed", async () => {
    serve()
    await openChat()
    await send({ type: "turn.start", turn_id: T }, PERMISSION)
    fireEvent.click(screen.getByRole("button", { name: `Autoriser une fois : ${PERMISSION.summary}` }))
    await settle()
    await send({ type: "turn.end", turn_id: T, ok: false, error: "délai dépassé" })
    expect(log().textContent).toContain("le tour s’est terminé sans confirmer la décision")
    expect(log().textContent).not.toContain("Décision enregistrée")
  })
})

describe("Coordinator chat: proposals", () => {
  it("approves a full pending proposal once, with its id as sent, and shows it approved", async () => {
    serve()
    await openChat()
    await send({ type: "turn.start", turn_id: T }, PROPOSAL)
    expect(log().textContent).toContain("Quand un mail lu est classé facture")
    const approve = screen.getByRole("button", { name: `Approuver : ${WORKFLOW.name}` })
    fireEvent.click(approve)
    fireEvent.click(approve)
    await settle()
    expect(posts("/api/approve").map((c) => c.body)).toEqual([JSON.stringify({ proposal_id: 12 })])
    expect(log().textContent).toContain("Approuvée : la règle est active.")
    expect(calls.filter((c) => c.path === "/api/state").length).toBeGreaterThanOrEqual(2)
  })

  it("offers only refuse on a proposal with errors or without a readable workflow, and nothing once decided elsewhere", async () => {
    serve()
    await openChat()
    await send({ type: "turn.start", turn_id: T }, { ...PROPOSAL, errors: ["outil inconnu"] }, { ...PROPOSAL, proposal_id: 13, workflow: null })
    const approves = screen.getAllByRole("button", { name: /^Approuver/ })
    expect(approves.every((b) => b.hasAttribute("disabled"))).toBe(true)
    expect(log().textContent).toContain("1 erreur : approbation impossible")
    expect(log().textContent).toContain("Le serveur n’a pas transmis de workflow lisible")
    await send({ ...PROPOSAL, errors: ["outil inconnu"], status: "superseded" })
    expect(log().textContent).toContain("Remplacée par une proposition plus récente")
    fireEvent.click(screen.getByRole("button", { name: "Refuser : Proposition sans workflow lisible" }))
    await settle()
    expect(posts("/api/refuse").map((c) => c.body)).toEqual([JSON.stringify({ proposal_id: 13 })])
    expect(posts("/api/approve")).toHaveLength(0)
  })

  it("never resends a lost approval and reads the status again; a 409 shows the server's status", async () => {
    let reply: Reply = "network"
    serve((c) => (c.path === "/api/approve" ? reply : undefined))
    await openChat()
    await send({ type: "turn.start", turn_id: T }, PROPOSAL, { ...PROPOSAL, proposal_id: 14 }, END_OK)
    // The saved turn, as the server keeps it: both proposals still pending.
    const saved = (p14: string) => ({ messages: [ASK, { id: "a", role: "assistant", text: "", turn_id: T, blocks: [PROPOSAL, { ...PROPOSAL, proposal_id: 14, status: p14 }] }], active_turn: null, last_event_id: 60 })
    historyBody = saved("pending")
    fireEvent.click(screen.getAllByRole("button", { name: `Approuver : ${WORKFLOW.name}` })[0])
    await settle()
    await waitFor(() => expect(historyReads()).toBe(2))
    await settle()
    // Still pending on the server, but the lost answer is never taken as a refusal: no button, no resend.
    expect(log().textContent).toContain("L’approbation a pu être enregistré ou non")
    expect(screen.getAllByRole("button", { name: `Approuver : ${WORKFLOW.name}` })).toHaveLength(1)
    expect(posts("/api/approve")).toHaveLength(1)

    reply = { status: 409, body: { error: "proposition remplacée" } }
    historyBody = saved("superseded")
    fireEvent.click(screen.getByRole("button", { name: `Approuver : ${WORKFLOW.name}` }))
    await settle()
    await waitFor(() => expect(historyReads()).toBe(3))
    await settle()
    expect(log().textContent).toContain("Remplacée par une proposition plus récente")
  })
})
