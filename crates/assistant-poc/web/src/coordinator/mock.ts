/**
 * A local stand-in for the Coordinator's Server-Sent Events stream, for tests and screenshots only: never imported by
 * the shipped page. Events use the exact shapes of the 2026-12 contract; every value is made up.
 */

type Listener = (e: MessageEvent) => void

export class MockEventSource {
  static readonly CONNECTING = 0
  static readonly OPEN = 1
  static readonly CLOSED = 2
  static instances: MockEventSource[] = []
  static get latest() { return MockEventSource.instances[MockEventSource.instances.length - 1] }
  static reset() { MockEventSource.instances = [] }

  readonly url: string
  readyState = MockEventSource.CONNECTING
  onopen: ((e: Event) => void) | null = null
  onmessage: Listener | null = null
  onerror: ((e: Event) => void) | null = null
  private named = new Map<string, Set<Listener>>()

  constructor(url: string | URL) {
    this.url = String(url)
    MockEventSource.instances.push(this)
  }
  addEventListener(type: string, fn: Listener) { (this.named.get(type) ?? this.named.set(type, new Set()).get(type)!).add(fn) }
  removeEventListener(type: string, fn: Listener) { this.named.get(type)?.delete(fn) }
  close() { this.readyState = MockEventSource.CLOSED }

  open() { if (this.readyState === MockEventSource.CLOSED) return; this.readyState = MockEventSource.OPEN; this.onopen?.(new Event("open")) }
  /** Sends one event as an unnamed "message" (the contract's form), or under its type name when named is set. */
  emit(ev: object | string, opts: { id?: string; named?: boolean } = {}) {
    if (this.readyState === MockEventSource.CLOSED) return
    const data = typeof ev === "string" ? ev : JSON.stringify(ev)
    const type = opts.named && typeof ev === "object" && "type" in ev ? String((ev as { type: unknown }).type) : "message"
    const e = new MessageEvent(type, { data, lastEventId: opts.id ?? "" })
    if (type === "message") this.onmessage?.(e)
    else this.named.get(type)?.forEach((fn) => fn(e))
  }
  emitAll(evs: object[]) { for (const ev of evs) this.emit(ev) }
  /** The connection drops; the browser will retry (readyState back to CONNECTING). */
  drop() { this.readyState = MockEventSource.CONNECTING; this.onerror?.(new Event("error")) }
  /** The browser gives up: a refused stream. */
  fail() { this.readyState = MockEventSource.CLOSED; this.onerror?.(new Event("error")) }
}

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
export const RESOLVED = { type: "permission.resolved", request_id: "perm-1", decision: "allow_once" }
export const TOOL_TASK = { type: "tool.start", turn_id: T, call_id: "call-3", name: "create_task", summary: "Payer Acme — 125,00 €", args: { title: "Payer Acme — 125,00 €" } }
export const TOOL_TASK_END = { type: "tool.end", turn_id: T, call_id: "call-3", ok: true, summary: "Tâche créée (simulée)", output_excerpt: "{\"id\":\"task-9\",\"status\":\"open\"}" }
export const PROPOSAL = { type: "proposal", turn_id: T, proposal_id: "12" }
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

/** A saved earlier exchange, as GET /api/coordinator/history could return it. */
export const HISTORY = {
  messages: [
    { id: "h1", role: "owner", text: "Bonjour ! Qu’est-ce que tu sais faire ?", at: "2026-12-10T08:58:00Z", turn_id: "turn-5", blocks: [] },
    {
      id: "h2", role: "assistant", at: "2026-12-10T08:58:04Z", turn_id: "turn-5", blocks: [],
      text: "Bonjour ! Je peux :\n\n1. répondre à vos questions sur vos **mails** et vos **tâches** ;\n2. agir pour vous, toujours après votre accord ;\n3. proposer des `workflows` que vous approuvez.",
    },
  ],
}
