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
/** The prototype's proposal tool, as named by the pilot. */
export const MOCK_PROPOSE_TOOL = "workflow_propose"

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
export const sessionStart = () => ({ root_actor_id: "agent:main", workspace: "/home/owner/.assistant" })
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
  request_id, scope: { kind: "folder", value: "/home/owner/.assistant" }, tool, tool_call_id: `call-${request_id}`, ...extra,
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
export const PROPOSAL_OUTPUT = JSON.stringify({ explanation: "Chaque mail classé facture créera une tâche avec le fournisseur et le montant.", workflow: WORKFLOW, errors: [], proposal_id: 12, status: "pending" })
export const WRITE_ARGS = { path: "/home/owner/.assistant/factures-2026-12.csv", content: "fournisseur;montant\nAcme;125,00\nBureau Plus;48,90" }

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
    ["tool.pre_call", toolPre("call-1", "mail_read", { days: 7, limit: 50 })],
    ["tool.post_call", toolPost("call-1", "mail_read", "ok", "acme@example.com · Facture décembre · 125,00 €\nbureau-plus@example.com · Votre facture · 48,90 €\n… 10 autres")],
    ["tool.pre_call", toolPre("call-2", "transform", { mail_id: "m-0042", attachment: "facture.pdf" })],
    ["tool.post_call", toolPost("call-2", "transform", "error", "Pièce jointe illisible : PDF protégé par mot de passe")],
    ["tool.pre_call", toolPre("call-perm-1", "write", WRITE_ARGS)],
    ["permission.requested", permissionRequested("perm-1", "write", WRITE_ARGS, { always_label: "Always (project): write /home/owner/.assistant/*", turn_id: TURN, call_digest: "sha256:mock" })],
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

/**
 * A long session for layout screenshots: a plain question and answer, a turn with prototype and Thunderbird tools, a
 * permission answered "always" (the server's English reason and rule as it writes them), one answered once, a refused
 * one, a workflow proposal, then a turn waiting on a pending permission.
 */
export function longScenario(): Envelope[] {
  const T1 = "01MOCKTURN0000000000000L01", T2 = "01MOCKTURN0000000000000L02", T3 = "01MOCKTURN0000000000000L03"
  const S1 = "01MOCKSTEP0000000000000L01", S2 = "01MOCKSTEP0000000000000L02", S3 = "01MOCKSTEP0000000000000L03", S4 = "01MOCKSTEP0000000000000L04"
  const answer = "Je peux :\n\n1. répondre à vos questions sur vos **mails**, vos **tâches** et vos **workflows** ;\n2. lire vos mails dans Thunderbird et les classer ;\n3. agir pour vous (créer ou clôturer une tâche, mettre un workflow en pause), toujours après votre accord ;\n4. proposer des règles que vous approuvez avant qu’elles ne s’activent.\n\nJe ne fais jamais rien d’irréversible sans vous le demander ici, et chaque action apparaît dans la conversation avec son résultat."
  const list: [string, object][] = [
    ["session.start", sessionStart()],
    ["message.received", ownerMessage("Bonjour ! Qu’est-ce que tu sais faire, et qu’est-ce que tu ne fais jamais sans me demander ?")],
    ["turn.start", turnStart(T1)],
    ["llm.response", llmResponse(answer, T1, S1)],
    ["turn.end", turnEnd("done", T1)],
    ["message.received", ownerMessage(ASK)],
    ["turn.start", turnStart(T2)],
    ["llm.response", llmResponse("Je commence par lister vos comptes et lire les mails de la semaine.", T2, S2)],
    ["tool.pre_call", toolPre("l1", "mcp__thunderbird__listAccounts", {})],
    ["permission.requested", permissionRequested("lp1", "mcp__thunderbird__listAccounts", {}, { reason: "no permission rule covers this call", always_label: "Always (global): mcp__thunderbird__listAccounts *", turn_id: T2 })],
    ["permission.resolved", permissionResolved("lp1", "allow_always", { approved_by: "captain" })],
    ["tool.post_call", toolPost("l1", "mcp__thunderbird__listAccounts", "ok", "2 comptes : perso, travail")],
    ["tool.pre_call", toolPre("l2", "mcp__thunderbird__searchMessages", { query: "facture", startDate: "2026-12-03T00:00:00Z", endDate: "2026-12-10T00:00:00Z", maxResults: 50 })],
    ["tool.post_call", toolPost("l2", "mcp__thunderbird__searchMessages", "ok", "12 mails")],
    ["tool.pre_call", toolPre("l3", "mcp__poc__mail_read", { days: 7, limit: 30 })],
    ["tool.post_call", toolPost("l3", "mcp__poc__mail_read", "ok", "12 mails lus, 2 factures")],
    ["tool.pre_call", toolPre("l4", "bash", { command: "ls -la ~/.assistant/exports" })],
    ["permission.requested", permissionRequested("lp2", "bash", { command: "ls -la ~/.assistant/exports" }, { reason: "no permission rule covers this call", turn_id: T2 })],
    ["permission.resolved", permissionResolved("lp2", "allow_once", { approved_by: "captain" })],
    ["tool.post_call", toolPost("l4", "bash", "ok", "total 0")],
    ["tool.pre_call", toolPre("l5", "fetch", { url: "https://acme.example/factures?token=sk-mock" })],
    ["permission.requested", permissionRequested("lp3", "fetch", { url: "https://acme.example/factures?token=sk-mock" }, { reason: "no permission rule covers this call", scope: { kind: "origin", value: "https://acme.example" }, turn_id: T2 })],
    ["permission.resolved", permissionResolved("lp3", "deny", { message: "the user denied this tool call" })],
    ["tool.post_call", toolPost("l5", "fetch", "denied", "")],
    ["llm.response", llmResponse(FINAL, T2, S3)],
    ["tool.pre_call", toolPre("l6", "mcp__poc__workflow_propose", { message: "Quand un mail est une facture, crée une tâche" })],
    ["tool.post_call", toolPost("l6", "mcp__poc__workflow_propose", "ok", PROPOSAL_OUTPUT)],
    ["turn.end", turnEnd("done", T2)],
    ["message.received", ownerMessage("Exporte les deux factures dans un fichier CSV dans mon dossier.")],
    ["turn.start", turnStart(T3)],
    ["agent.state", agentState("idle", "running")],
    ["llm.response", llmResponse("J’écris le fichier ; votre accord est nécessaire.", T3, S4)],
    ["tool.pre_call", toolPre("l7", "write", WRITE_ARGS)],
    ["permission.requested", permissionRequested("lp4", "write", WRITE_ARGS, { reason: "no permission rule covers this call", always_label: "Always (project): write /home/owner/.assistant/*", turn_id: T3, call_digest: "sha256:mock" })],
    ["turn.end", turnEnd("yielded", T3)],
    ["agent.state", agentState("running", "yielded")],
  ]
  return list.map(([k, p], i) => envelope(i, k, p))
}
