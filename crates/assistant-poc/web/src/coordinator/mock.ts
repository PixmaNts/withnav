/**
 * A local stand-in for the Coordinator's event stream, for tests and screenshots only: never imported by the shipped
 * page. Each GET of the stream gets its own response body that the test (or the dev scene) writes SSE text into, in
 * any fragmentation. Events use the exact shapes of the contract confirmed on 2026-12-10; every value is made up.
 */

export type StreamRequest = { lastEventId: string | null; accept: string | null }

export class MockStream {
  requests: StreamRequest[] = []
  private controllers: ReadableStreamDefaultController<Uint8Array>[] = []
  private nextId = 1
  private encoder = new TextEncoder()

  /** The answer to one GET /api/coordinator/events; headers are read from the fetch init. */
  respond(init?: RequestInit, status = 200): Response {
    const h = new Headers(init?.headers)
    this.requests.push({ lastEventId: h.get("Last-Event-ID"), accept: h.get("Accept") })
    if (status !== 200) return new Response("", { status })
    let ctrl!: ReadableStreamDefaultController<Uint8Array>
    const body = new ReadableStream<Uint8Array>({ start: (c) => { ctrl = c } })
    this.controllers.push(ctrl)
    return new Response(body, { status: 200, headers: { "Content-Type": "text/event-stream" } })
  }
  get open() { return this.controllers.length > 0 }
  private get current() { return this.controllers[this.controllers.length - 1] }
  /** Raw SSE text on the latest connection, exactly as given (split it to test fragmentation). */
  push(text: string) { try { this.current?.enqueue(this.encoder.encode(text)) } catch { /* closed */ } }
  pushBytes(bytes: Uint8Array) { try { this.current?.enqueue(bytes) } catch { /* closed */ } }
  /** One event with the next id (or the given one); id null sends none. */
  send(ev: object, id: number | null = this.nextId) {
    if (id !== null) this.nextId = id + 1
    this.push(frame(ev, id))
  }
  sendAll(evs: object[]) { for (const e of evs) this.send(e) }
  setNextId(n: number) { this.nextId = n }
  /** The server ends the response normally; the page reconnects. */
  end() { try { this.current?.close() } catch { /* closed */ } }
  /** The connection breaks. */
  fail() { try { this.current?.error(new TypeError("network error")) } catch { /* closed */ } }
}

export const frame = (ev: object, id: number | null) => `${id !== null ? `id: ${id}\n` : ""}data: ${JSON.stringify(ev)}\n\n`

// ── Scenario: one turn with every event type, interleaved, including a tool error and a permission request ────────

export const T = "turn-7"
export const M = "msg-7a"

export const deltas = (turn_id: string, message_id: string, text: string, size = 6) =>
  Array.from({ length: Math.ceil(text.length / size) }, (_, i) => ({ type: "text.delta", turn_id, message_id, delta: text.slice(i * size, i * size + size) }))

export const OPENING = "Je regarde vos mails des 7 derniers jours."
export const FINAL = "Voici ce que j’ai trouvé :\n\n- **2 factures** à payer : *Acme* (125,00 €) et *Bureau Plus* (48,90 €)\n- 1 reçu de paiement, déjà réglé\n\nUne tâche est créée pour Acme. Le détail est sur [le site du fournisseur](https://acme.example/factures/2026-12)."

export const TOOL_SEARCH = { type: "tool.start", turn_id: T, call_id: "call-1", name: "mail.search", summary: "Mails reçus depuis le 3 déc.", args: { days: 7, folder: "INBOX", limit: 50 } }
export const TOOL_SEARCH_END = { type: "tool.end", turn_id: T, call_id: "call-1", ok: true, summary: "12 mails trouvés", output_excerpt: "acme@example.com · Facture décembre · 125,00 €\nbureau-plus@example.com · Votre facture · 48,90 €\n… 10 autres" }
export const TOOL_READ = { type: "tool.start", turn_id: T, call_id: "call-2", name: "mail.read_attachment", summary: "Pièce jointe de « Votre facture »", args: { mail_id: "m-0042", attachment: "facture.pdf" } }
export const TOOL_READ_END = { type: "tool.end", turn_id: T, call_id: "call-2", ok: false, summary: "Pièce jointe illisible : PDF protégé par mot de passe", output_excerpt: "error: encrypted PDF (no password)" }
export const PERMISSION = { type: "permission.request", turn_id: T, request_id: "perm-1", tool: "create_task", summary: "Créer la tâche « Payer Acme — 125,00 € »", detail: "title: Payer Acme — 125,00 €\ndue: 2026-12-20\nsource: mail m-0041", options: ["allow_once", "allow_always", "deny"] }
export const FILE_PERMISSION = { type: "permission.request", turn_id: T, request_id: "perm-2", tool: "file.access", summary: "Enregistrer le relevé des factures", detail: { path: "/home/owner/Documents/factures/2026-12.csv", mode: "write" }, options: ["allow_once", "allow_always", "deny"] }
export const RESOLVED = { type: "permission.resolved", request_id: "perm-1", decision: "allow_once" }
export const TOOL_TASK = { type: "tool.start", turn_id: T, call_id: "call-3", name: "create_task", summary: "Payer Acme — 125,00 €", args: { title: "Payer Acme — 125,00 €" } }
export const TOOL_TASK_END = { type: "tool.end", turn_id: T, call_id: "call-3", ok: true, summary: "Tâche créée (simulée)", output_excerpt: "{\"id\":\"task-9\",\"status\":\"open\"}" }
export const WORKFLOW = {
  id: "invoice", name: "Tâche pour chaque facture", kind: "invoice", schema: { amount: "number", vendor: "string" },
  steps: [{ id: "task", when: null, tool: "create_task", args: { title: { n0: "fields.vendor" }, amount: { n0: "fields.amount" }, vendor: { n0: "fields.vendor" } } }],
}
export const PROPOSAL = { type: "proposal", turn_id: T, proposal_id: 12, explanation: "Chaque mail classé facture créera une tâche avec le fournisseur et le montant.", workflow: WORKFLOW, errors: [], status: "pending" }
export const END_OK = { type: "turn.end", turn_id: T, ok: true }

/** The whole turn, in the order a server would send it. */
export const FULL_TURN: object[] = [
  { type: "turn.start", turn_id: T },
  ...deltas(T, M, OPENING),
  TOOL_SEARCH, TOOL_SEARCH_END,
  TOOL_READ, TOOL_READ_END,
  PERMISSION, RESOLVED,
  TOOL_TASK, TOOL_TASK_END,
  ...deltas(T, M, FINAL, 12),
  PROPOSAL,
  END_OK,
]

export const ASK = { id: "h3", role: "owner", text: "Lis mes mails des 7 derniers jours et crée une tâche pour chaque facture à payer.", at: "2026-12-10T09:12:00Z", turn_id: T, blocks: [] }

/** A saved earlier exchange, as GET /api/coordinator/history returns it with no turn running. */
export const HISTORY = {
  messages: [
    { id: "h1", role: "owner", text: "Bonjour ! Qu’est-ce que tu sais faire ?", at: "2026-12-10T08:58:00Z", turn_id: "turn-5", blocks: [] },
    {
      id: "h2", role: "assistant", at: "2026-12-10T08:58:04Z", turn_id: "turn-5", blocks: [],
      text: "Bonjour ! Je peux :\n\n1. répondre à vos questions sur vos **mails** et vos **tâches** ;\n2. agir pour vous, toujours après votre accord ;\n3. proposer des `workflows` que vous approuvez.",
    },
  ],
  active_turn: null,
  last_event_id: 40,
}
