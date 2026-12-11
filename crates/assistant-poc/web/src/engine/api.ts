// The engine host's /api/v1 contract (crates/assistant-api/src/web.rs), read with the paired browser cookie only:
// the page never holds a bearer token. Every value is untrusted and rendered as text.

export type Party = { kind: string; id?: string }
export type Provenance = "owner" | "persona" | "workflow" | "external"
export type EngineTask = {
  id: string
  title: string
  description: string
  kind: string
  category: string
  state: string
  assignee: Party
  creator: Party
  due_at?: string
  source_label?: string
  provenance: Provenance | string
  revision: number
}
/** The structural change a change card binds, rendered by the server from the stored version an approval activates. */
export type CardChange = {
  target_kind: string
  target_id: string
  version: number
  base_version?: number
  proposed_hash: string
  /** Absent when the card does not say it in the expected shape: the page then says the rights are unknown. */
  rights_delta?: { added: string[]; removed: string[] }
  affected_readers: string[]
  sentence: string
  definition: string
}
export type EngineCard = {
  id: string
  state: string
  answer?: string
  surface?: string
  replaced_by?: string
  withdrawal?: string
  subject: { kind: string; change_id?: string; run_id?: string; node_id?: string; iteration?: number }
  request: unknown
  options: string[]
  urgent: boolean
  binding: string
  created_at: string
  expires_at: string
  change?: CardChange
}
export type Page<T> = { items: T[]; next_cursor?: string; watermark: number }

/**
 * Which server this page talks to. "prototype" only on positive evidence: no session route and a prototype state at
 * /api/state, which is kept so the prototype store does not read it twice. Anything else is "unreachable".
 */
export type Backend =
  | { kind: "engine"; paired: true; expiresAt: string | null }
  | { kind: "engine"; paired: false }
  | { kind: "prototype"; state: Record<string, unknown> }
  | { kind: "unreachable"; reason: string }

/** A refusal with the problem's stable code, or a request that got no usable answer. */
export class EngineError extends Error {
  /** For a refused card answer, the card as the server says it is now. */
  card?: EngineCard
  /**
   * The request may or may not have taken effect: no response, an unreadable success, or a gateway error (502, 503,
   * 504) without the host's problem body. The caller reads the record again; it never sends the request again.
   */
  unknown = false
  /** For a refused invoice, each field out of bounds. */
  fields: InvoiceProblem[] = []
  constructor(readonly status: number | null, readonly code: string | null) {
    super(code ?? (status === null ? "réseau" : `HTTP ${status}`))
  }
}

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const str = (v: unknown) => (typeof v === "string" ? v : undefined)

async function problemCode(response: Response): Promise<string | null> {
  if (!(response.headers.get("content-type") ?? "").startsWith("application/problem+json")) return null
  try {
    const body: unknown = await response.json()
    return isObject(body) && typeof body.code === "string" ? body.code : null
  } catch { return null }
}

/** Which server this is, and whether this browser is paired with it. Never throws. */
export async function probe(): Promise<Backend> {
  let response: Response
  try {
    response = await fetch("/api/v1/session", { credentials: "same-origin", headers: { accept: "application/json" } })
  } catch { return { kind: "unreachable", reason: "le serveur ne répond pas" } }
  if (response.status === 401 && (await problemCode(response)) === "unauthenticated") return { kind: "engine", paired: false }
  if (response.ok) {
    const body: unknown = await response.json().catch(() => null)
    if (isObject(body) && (body.via === "cookie" || body.via === "bearer")) return { kind: "engine", paired: true, expiresAt: str(body.expires_at) ?? null }
    return { kind: "unreachable", reason: `réponse de session illisible (HTTP ${response.status})` }
  }
  if (response.status !== 404) return { kind: "unreachable", reason: (await problemCode(response)) ?? `HTTP ${response.status}` }
  // No session route: the prototype server, if /api/state has its shape.
  try {
    const state = await fetch("/api/state", { headers: { accept: "application/json" } })
    const body: unknown = state.ok ? await state.json().catch(() => null) : null
    if (isObject(body) && Array.isArray(body.tasks) && Array.isArray(body.workflows)) return { kind: "prototype", state: body }
    return { kind: "unreachable", reason: `ni le moteur ni le prototype ne répondent (HTTP ${state.status})` }
  } catch { return { kind: "unreachable", reason: "le serveur ne répond pas" } }
}

/**
 * The pairing code of a link printed by `assistant pair` (`/#pair=<code>`), removed from the address bar and the
 * history at once so it is neither bookmarked nor shown again. null without one.
 */
export function takePairingCode(): string | null {
  if (!location.hash.startsWith("#pair=")) return null
  const code = location.hash.slice("#pair=".length)
  history.replaceState(history.state, "", location.pathname + location.search)
  return code === "" ? null : code
}

/** Trade a pairing code for the session cookie (set by the server, unreadable by the page). */
export async function exchange(code: string): Promise<void> {
  let response: Response
  try {
    response = await fetch("/api/v1/pair/exchange", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ code }),
    })
  } catch { throw new EngineError(null, null) }
  if (response.status !== 204) throw new EngineError(response.status, await problemCode(response))
}

export async function logout(): Promise<void> {
  let response: Response
  try {
    response = await fetch("/api/v1/logout", { method: "POST", credentials: "same-origin", headers: { "x-assistant-request": "1" } })
  } catch { throw new EngineError(null, null) }
  if (response.status !== 204) throw new EngineError(response.status, await problemCode(response))
}

async function getPage(path: string): Promise<Page<unknown>> {
  let response: Response
  try {
    response = await fetch(path, { credentials: "same-origin", headers: { accept: "application/json" } })
  } catch { throw new EngineError(null, null) }
  if (!response.ok) throw new EngineError(response.status, await problemCode(response))
  const body: unknown = await response.json().catch(() => null)
  if (!isObject(body) || !Array.isArray(body.items)) throw new EngineError(response.status, "réponse illisible")
  return { items: body.items, next_cursor: str(body.next_cursor), watermark: typeof body.watermark === "number" ? body.watermark : 0 }
}

/** Every page of a list, following next_cursor (a bounded number of pages). `path` may carry filters. */
async function all(path: string): Promise<unknown[]> {
  const items: unknown[] = []
  const first = `${path}${path.includes("?") ? "&" : "?"}limit=200`
  let cursor: string | undefined
  for (let i = 0; i < 20; i++) {
    const page = await getPage(cursor ? `${first}&cursor=${encodeURIComponent(cursor)}` : first)
    items.push(...page.items)
    cursor = page.next_cursor
    if (!cursor) break
  }
  return items
}

const party = (v: unknown): Party => (isObject(v) && typeof v.kind === "string" ? { kind: v.kind, id: str(v.id) } : { kind: "inconnu" })

function task(v: unknown): EngineTask | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.title !== "string" || typeof v.state !== "string") return null
  return {
    id: v.id, title: v.title, description: str(v.description) ?? "", kind: str(v.kind) ?? "task", category: str(v.category) ?? "",
    state: v.state, assignee: party(v.assignee), creator: party(v.creator), due_at: str(v.due_at), source_label: str(v.source_label),
    provenance: str(v.provenance) ?? "external", revision: typeof v.revision === "number" ? v.revision : 0,
  }
}

const strings = (v: unknown) => (Array.isArray(v) ? v.filter((o): o is string => typeof o === "string") : [])

function change(v: unknown): CardChange | undefined {
  if (!isObject(v) || typeof v.target_id !== "string" || typeof v.version !== "number" || typeof v.definition !== "string") return undefined
  const delta = v.rights_delta
  const rights = isObject(delta) && Array.isArray(delta.added) && Array.isArray(delta.removed)
    && delta.added.every((x) => typeof x === "string") && delta.removed.every((x) => typeof x === "string")
    ? { added: strings(delta.added), removed: strings(delta.removed) } : undefined
  return {
    target_kind: str(v.target_kind) ?? "", target_id: v.target_id, version: v.version, base_version: typeof v.base_version === "number" ? v.base_version : undefined,
    proposed_hash: str(v.proposed_hash) ?? "", rights_delta: rights,
    affected_readers: strings(v.affected_readers), sentence: str(v.sentence) ?? "", definition: v.definition,
  }
}

function cardOf(v: unknown): EngineCard | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.state !== "string" || typeof v.expires_at !== "string") return null
  const subject = isObject(v.subject) && typeof v.subject.kind === "string" ? (v.subject as EngineCard["subject"]) : { kind: "inconnu" }
  return {
    id: v.id, state: v.state, subject, request: v.request, options: strings(v.options),
    urgent: v.urgent === true, binding: str(v.binding) ?? "", created_at: str(v.created_at) ?? "", expires_at: v.expires_at, change: change(v.change),
    answer: str(v.answer), surface: str(v.surface), replaced_by: str(v.replaced_by), withdrawal: str(v.withdrawal),
  }
}

export const listTasks = async () => (await all("/api/v1/tasks")).map(task).filter((t): t is EngineTask => t !== null)
/** The cards waiting on the owner; answered and expired ones are history Today does not show. */
export const listPendingCards = async () => (await all("/api/v1/cards?state=pending"))
  .map(cardOf).filter((c): c is EngineCard => c !== null)

/**
 * The owner marks `task` done at the revision the page shows (If-Match), with the CSRF header; the browser adds the
 * Origin. A task that moved since is refused with 412 task_changed and left as it was.
 */
export async function finishTask(task: EngineTask): Promise<void> {
  let response: Response
  try {
    response = await fetch(`/api/v1/tasks/${encodeURIComponent(task.id)}/done`, {
      method: "POST",
      credentials: "same-origin",
      headers: { "x-assistant-request": "1", "if-match": `"${task.revision}"` },
    })
  } catch { throw new EngineError(null, null) }
  if (!response.ok) throw new EngineError(response.status, await problemCode(response))
}

/** The owner's answers to a change card on the wire: its one option, or the reserved refusal. */
export type CardChoice = "approve" | "refuse"

/**
 * The owner answers `card` with `choice`, naming the binding the page shows, with the CSRF header; the browser adds the
 * Origin. Refused with the problem's code (card_changed, card_withdrawn, card_not_pending, stale_base, change_invalid).
 */
export async function answerCard(card: EngineCard, choice: CardChoice): Promise<EngineCard> {
  let response: Response
  try {
    response = await fetch(`/api/v1/cards/${encodeURIComponent(card.id)}/answer`, {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ option: choice, binding: card.binding }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  const problem = !response.ok && (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(body) ? body : null
  const answered = response.ok ? cardOf(body) : null
  if (answered) return answered
  const error = new EngineError(response.status, problem && typeof problem.code === "string" ? problem.code : response.ok ? "réponse illisible" : null)
  error.card = (problem && cardOf(problem.card)) ?? undefined
  // A success the page cannot read, or a gateway's own error page, says nothing of whether the answer was recorded.
  error.unknown = response.ok || (problem === null && [502, 503, 504].includes(response.status))
  throw error
}

/** One synthetic sample invoice as the owner types it; the server sets everything else. */
export type DemoInvoice = { reference: string; supplier: string; amount_cents: number; issued_on: string }
export type InvoiceResult = { outcome: "admitted" | "duplicate"; runs_finished: number }
/** A refused invoice field, as the server names it. */
export type InvoiceProblem = { path: string; message: string }

/** The event kind sample invoices are admitted as; a workflow subscribed to it runs on each one. */
export const INVOICE_KIND = { kind: "demo.invoice", version: 1 }

/** Whether the definition text a card shows subscribes to the sample invoices, read from its `subscribe` list. */
export function subscribesToInvoices(definition: string): boolean {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return false }
  const subscribe = isObject(parsed) && Array.isArray(parsed.subscribe) ? parsed.subscribe : []
  return subscribe.some((s) => isObject(s) && s.event === `${INVOICE_KIND.kind}@${INVOICE_KIND.version}`)
}

/**
 * Send `invoice` to a demo home (with the CSRF header; the browser adds the Origin). Refused with the problem's code:
 * event_conflict (its reference was sent with other fields), invalid (`fields` says which), not_found (not a demo
 * home). Sending the same invoice again is a duplicate, never a second run.
 */
export async function submitDemoInvoice(invoice: DemoInvoice): Promise<InvoiceResult> {
  let response: Response
  try {
    response = await fetch("/api/v1/demo/invoices", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify(invoice),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok && isObject(body) && (body.outcome === "admitted" || body.outcome === "duplicate")
    && Number.isSafeInteger(body.runs_finished) && (body.runs_finished as number) >= 0) {
    return { outcome: body.outcome, runs_finished: body.runs_finished as number }
  }
  const problem = !response.ok && (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(body) ? body : null
  const error = new EngineError(response.status, problem && typeof problem.code === "string" ? problem.code : response.ok ? "réponse illisible" : null)
  error.fields = problem && Array.isArray(problem.errors)
    ? problem.errors.filter(isObject).map((e) => ({ path: str(e.path) ?? "", message: str(e.message) ?? "" }))
    : []
  error.unknown = response.ok || (problem === null && [502, 503, 504].includes(response.status))
  throw error
}

/** Card `id` read again, or null for 404. */
export async function getCard(id: string): Promise<EngineCard | null> {
  const body = await getOne(`/api/v1/cards/${encodeURIComponent(id)}`)
  return body && cardOf(body)
}

/**
 * Whether the page may offer Activer on `c`: a pending change card for a new workflow, with the server's rendering of
 * the exact version, a 64-digit binding, the approve option and no rights asked.
 */
export const activatable = (c: EngineCard) =>
  c.state === "pending" && c.subject.kind === "change" && c.change !== undefined && c.change.target_kind === "workflow"
  && c.change.base_version === undefined && c.options.includes("approve") && /^[0-9a-f]{64}$/.test(c.binding)
  && c.change.rights_delta !== undefined && c.change.rights_delta.added.length === 0 && c.change.rights_delta.removed.length === 0

/** Whether the owner can finish `t` from this page: a task to do or blocked (the server refuses any other state). */
export const finishable = (t: EngineTask) => t.state === "todo" || t.state === "blocked"

/** A terminal task state: done, failure or cancelled. */
export const closed = (t: EngineTask) => t.state === "done" || t.state === "failure" || t.state === "cancelled"

/** What a card shows: its request's "shown" sentence, else the request as JSON text. */
export function shown(c: EngineCard): string {
  if (isObject(c.request) && typeof c.request.shown === "string") return c.request.shown
  return JSON.stringify(c.request)
}

export type KindRef = { kind: string; version: number }
export type WorkflowItem = {
  id: string
  state: string
  mode: string
  active_version?: number
  subscriptions: KindRef[]
  sentence?: string
  failure_streak: number
}
export type GraphNode = { id: string; kind: string; label: string }
export type GraphEdge = { from: string; to: string; label?: string }
export type WorkflowDetail = WorkflowItem & {
  definition_hash?: string
  graph?: { nodes: GraphNode[]; edges: GraphEdge[] }
  outputs: { name: string; type: string }[]
}
export type RunItem = {
  id: string
  workflow_id: string
  definition_version?: number
  state: string
  event_kind?: string
  occurred_at?: string
  finished_at?: string
  failure_cause?: string
}
export type RunDetail = RunItem & {
  path: { node_id: string; iteration: number; duration_ms?: number }[]
  truncated: boolean
  outputs: { name: string; value: unknown; triggering_time: string; provenance: string }[]
  effects: { node_id: string; iteration: number; attempt: number; class: string; state: string }[]
}

/** One resource, or null for 404 not_found. */
async function getOne(path: string): Promise<Record<string, unknown> | null> {
  let response: Response
  try {
    response = await fetch(path, { credentials: "same-origin", headers: { accept: "application/json" } })
  } catch { throw new EngineError(null, null) }
  if (response.status === 404) return null
  if (!response.ok) throw new EngineError(response.status, await problemCode(response))
  const body: unknown = await response.json().catch(() => null)
  if (!isObject(body)) throw new EngineError(response.status, "réponse illisible")
  return body
}

const num = (v: unknown) => (typeof v === "number" ? v : undefined)
const objects = (v: unknown) => (Array.isArray(v) ? v.filter(isObject) : [])

function workflowItem(v: unknown): WorkflowItem | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.state !== "string") return null
  return {
    id: v.id, state: v.state, mode: str(v.mode) ?? "", active_version: num(v.active_version),
    subscriptions: objects(v.subscriptions).map((s) => ({ kind: str(s.kind) ?? "", version: num(s.version) ?? 0 })),
    sentence: str(v.sentence), failure_streak: num(v.failure_streak) ?? 0,
  }
}

function workflowDetail(v: Record<string, unknown>): WorkflowDetail | null {
  const item = workflowItem(v)
  if (!item) return null
  const graph = isObject(v.graph) ? {
    nodes: objects(v.graph.nodes).map((n) => ({ id: str(n.id) ?? "", kind: str(n.kind) ?? "", label: str(n.label) ?? "" })),
    edges: objects(v.graph.edges).map((e) => ({ from: str(e.from) ?? "", to: str(e.to) ?? "", label: str(e.label) })),
  } : undefined
  return { ...item, definition_hash: str(v.definition_hash), graph, outputs: objects(v.outputs).map((o) => ({ name: str(o.name) ?? "", type: str(o.type) ?? "" })) }
}

function runItem(v: unknown): RunItem | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.state !== "string") return null
  return {
    id: v.id, workflow_id: str(v.workflow_id) ?? "", definition_version: num(v.definition_version), state: v.state,
    event_kind: str(v.event_kind), occurred_at: str(v.occurred_at), finished_at: str(v.finished_at), failure_cause: str(v.failure_cause),
  }
}

function runDetail(v: Record<string, unknown>): RunDetail | null {
  const item = runItem(v)
  if (!item) return null
  return {
    ...item,
    path: objects(v.path).map((s) => ({ node_id: str(s.node_id) ?? "", iteration: num(s.iteration) ?? 0, duration_ms: num(s.duration_ms) })),
    truncated: v.truncated === true,
    outputs: objects(v.outputs).map((o) => ({ name: str(o.name) ?? "", value: o.value, triggering_time: str(o.triggering_time) ?? "", provenance: str(o.provenance) ?? "external" })),
    effects: objects(v.effects).map((e) => ({ node_id: str(e.node_id) ?? "", iteration: num(e.iteration) ?? 0, attempt: num(e.attempt) ?? 0, class: str(e.class) ?? "", state: str(e.state) ?? "" })),
  }
}

export const listWorkflows = async () => (await all("/api/v1/workflows")).map(workflowItem).filter((w): w is WorkflowItem => w !== null)
export async function getWorkflow(id: string): Promise<WorkflowDetail | null> {
  const body = await getOne(`/api/v1/workflows/${encodeURIComponent(id)}`)
  return body && workflowDetail(body)
}
/** The `limit` newest runs of `workflow`, one page; `more` when older runs exist. */
export async function recentRuns(workflow: string, limit: number): Promise<{ runs: RunItem[]; more: boolean }> {
  const page = await getPage(`/api/v1/runs?workflow=${encodeURIComponent(workflow)}&limit=${limit}`)
  return { runs: page.items.map(runItem).filter((r): r is RunItem => r !== null), more: page.next_cursor !== undefined }
}
export async function getRun(id: string): Promise<RunDetail | null> {
  const body = await getOne(`/api/v1/runs/${encodeURIComponent(id)}`)
  return body && runDetail(body)
}
