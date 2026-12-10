/**
 * A stand-in for a WithNav session's event stream, for tests and screenshots only: never imported by the shipped page.
 * Envelopes have the exact shape of crates/withnav-client-api EventEnvelope and the payload fields of the recorded
 * streams in tests/fixtures/events (permission-denied.sse, write-file.sse); every value is made up.
 */
import type { Envelope } from "./types"

export const SESSION = "01MOCKSESS10N0000000000000"
export const TASK = "01MOCKTASK000000000000000A"
export const TURN = "01MOCKTURN000000000000000A"
export const TURN2 = "01MOCKTURN000000000000000B"
export const STEP = "01MOCKSTEP000000000000000A"
export const STEP2 = "01MOCKSTEP000000000000000B"
/** A stand-in name for the prototype's propose tool, which is not named yet: the card matches the result's shape. */
export const MOCK_PROPOSE_TOOL = "propose_workflow"

let at = Date.parse("2026-12-10T09:12:00.000Z")
export function envelope(seq: number, kind: string, payload: object): Envelope {
  at += 400
  return {
    schema_version: 1, event_id: `01MOCKEVT${String(seq).padStart(17, "0")}`, seq, session_id: SESSION, actor_id: "agent:main",
    kind, occurred_at: new Date(at).toISOString(), causation_id: null, correlation_id: null, payload,
  }
}
export const frame = (e: Envelope) => `id: ${e.seq}\ndata: ${JSON.stringify(e)}\n\n`

// Payloads, field for field as the server writes them.
export const sessionStart = () => ({ root_actor_id: "agent:main", workspace: "/home/owner/assistant" })
export const ownerMessage = (content: string) => ({ command_id: TASK, content, mode: "next-turn", source: "user:http", target: "agent:main" })
export const turnStart = (turn_id = TURN) => ({ actor_id: "agent:main", task_id: TASK, turn_id })
export const textDelta = (text: string, turn_id = TURN, step_id = STEP) => ({ delta: { delta_type: "text", text }, step_id, turn_id })
export const llmResponse = (text: string, turn_id = TURN, step_id = STEP) =>
  ({ finish_reason: "stop", message: { finish_reason: "stop", text, thinking: "", tool_calls: [] }, step_id, turn_id })
export const toolPre = (tool_call_id: string, name: string, args: object) => ({ actor_id: "agent:main", args, name, source: { kind: "builtin" }, tool_call_id })
export const toolPost = (tool_call_id: string, name: string, status: "ok" | "error" | "denied" | "interrupted", output: string, metadata: object = { duration_ms: 12 }) =>
  ({ metadata, name, output, status, tool_call_id })
export const permissionRequested = (request_id: string, tool: string, args: object, extra: object = {}) => ({
  agent: "build", arguments: JSON.stringify(args), reason: "Cette action modifie un fichier de votre dossier : votre accord est demandé.",
  request_id, scope: { kind: "folder", value: "/home/owner/assistant" }, tool, tool_call_id: `call-${request_id}`, ...extra,
})
export const permissionResolved = (request_id: string, resolution: string, extra: object = {}) => ({ request_id, resolution, tool_call_id: `call-${request_id}`, ...extra })
export const turnEnd = (outcome: "done" | "error" | "interrupted" | "yielded", turn_id = TURN, error?: { message: string }) =>
  ({ actor_id: "agent:main", duration_ms: 3742, outcome, turn_id, ...(error ? { error } : {}) })
export const agentState = (from: string, to: string) => ({ actor_id: "agent:main", from, to })

export const ASK = "Lis mes mails des 7 derniers jours et crée une tâche pour chaque facture à payer."
export const OPENING = "Je regarde vos mails des 7 derniers jours."
export const FINAL = "Voici ce que j’ai trouvé :\n\n- **2 factures** à payer : *Acme* (125,00 €) et *Bureau Plus* (48,90 €)\n- 1 reçu de paiement, déjà réglé\n\nJe vous propose aussi une règle pour les prochaines factures. Le détail est sur [le site du fournisseur](https://acme.example/factures/2026-12)."
export const WORKFLOW = {
  id: "invoice", name: "Tâche pour chaque facture", kind: "invoice", schema: { amount: "number", vendor: "string" },
  steps: [{ id: "task", when: null, tool: "create_task", args: { title: { n0: "fields.vendor" }, amount: { n0: "fields.amount" }, vendor: { n0: "fields.vendor" } } }],
}
export const PROPOSAL_OUTPUT = JSON.stringify({ explanation: "Chaque mail classé facture créera une tâche avec le fournisseur et le montant.", workflow: WORKFLOW, errors: [], proposal_id: 12 })
export const WRITE_ARGS = { path: "/home/owner/assistant/factures-2026-12.csv", content: "fournisseur;montant\nAcme;125,00\nBureau Plus;48,90" }

const chunks = (text: string, size: number) => Array.from({ length: Math.ceil(text.length / size) }, (_, i) => text.slice(i * size, i * size + size))

/** A whole session, seq from 0: every event kind the chat shows, a failed tool and a permission waiting for the owner. */
export function scenario(): Envelope[] {
  const list: [string, object][] = [
    ["session.start", sessionStart()],
    ["message.received", ownerMessage(ASK)],
    ["turn.start", turnStart()],
    ["agent.state", agentState("idle", "running")],
    ...chunks(OPENING, 8).map((t): [string, object] => ["llm.delta", textDelta(t)]),
    ["llm.response", llmResponse(OPENING)],
    ["tool.pre_call", toolPre("call-1", "mail.search", { days: 7, folder: "INBOX", limit: 50 })],
    ["tool.post_call", toolPost("call-1", "mail.search", "ok", "acme@example.com · Facture décembre · 125,00 €\nbureau-plus@example.com · Votre facture · 48,90 €\n… 10 autres")],
    ["tool.pre_call", toolPre("call-2", "mail.read_attachment", { mail_id: "m-0042", attachment: "facture.pdf" })],
    ["tool.post_call", toolPost("call-2", "mail.read_attachment", "error", "Pièce jointe illisible : PDF protégé par mot de passe")],
    ["tool.pre_call", toolPre("call-perm-1", "write", WRITE_ARGS)],
    ["permission.requested", permissionRequested("perm-1", "write", WRITE_ARGS, { always_label: "Toujours pour ce dossier", turn_id: TURN, call_digest: "sha256:mock" })],
    ["turn.end", turnEnd("yielded")],
    ["agent.state", agentState("running", "yielded")],
  ]
  return list.map(([k, p], i) => envelope(i, k, p))
}

/** What follows once the owner allowed the write: the tool runs, the text ends, a proposal comes back, the turn ends. */
export function afterPermission(from: number, resolution = "allow_once"): Envelope[] {
  const list: [string, object][] = [
    ["permission.resolved", permissionResolved("perm-1", resolution, { approved_by: "captain" })],
    ["turn.start", turnStart(TURN2)],
    ["tool.post_call", toolPost("call-perm-1", "write", "ok", "Fichier écrit (3 lignes).")],
    ...chunks(FINAL, 24).map((t): [string, object] => ["llm.delta", textDelta(t, TURN2, STEP2)]),
    ["llm.response", llmResponse(FINAL, TURN2, STEP2)],
    ["tool.pre_call", toolPre("call-3", MOCK_PROPOSE_TOOL, { message: "Quand un mail est une facture, crée une tâche" })],
    ["tool.post_call", toolPost("call-3", MOCK_PROPOSE_TOOL, "ok", PROPOSAL_OUTPUT)],
    ["turn.end", turnEnd("done", TURN2)],
    ["agent.state", agentState("running", "idle")],
  ]
  return list.map(([k, p], i) => envelope(from + i, k, p))
}

/** One fetch body per GET of the events route; a test (or dev scene) writes SSE text into the latest one. */
export class MockStream {
  requests: { lastEventId: string | null; accept: string | null; authorization: string | null }[] = []
  private controllers: ReadableStreamDefaultController<Uint8Array>[] = []
  private encoder = new TextEncoder()
  respond(init?: RequestInit, status = 200): Response {
    const h = new Headers(init?.headers)
    this.requests.push({ lastEventId: h.get("last-event-id"), accept: h.get("accept"), authorization: h.get("authorization") })
    if (status !== 200) return new Response(JSON.stringify({ error: "refusé" }), { status })
    let ctrl!: ReadableStreamDefaultController<Uint8Array>
    const body = new ReadableStream<Uint8Array>({ start: (c) => { ctrl = c } })
    this.controllers.push(ctrl)
    return new Response(body, { status: 200, headers: { "Content-Type": "text/event-stream" } })
  }
  get open() { return this.controllers.length > 0 }
  private get current() { return this.controllers[this.controllers.length - 1] }
  push(text: string) { try { this.current?.enqueue(this.encoder.encode(text)) } catch { /* closed */ } }
  pushBytes(bytes: Uint8Array) { try { this.current?.enqueue(bytes) } catch { /* closed */ } }
  send(...es: Envelope[]) { this.push(es.map(frame).join("")) }
  end() { try { this.current?.close() } catch { /* closed */ } }
  fail() { try { this.current?.error(new TypeError("network error")) } catch { /* closed */ } }
}
