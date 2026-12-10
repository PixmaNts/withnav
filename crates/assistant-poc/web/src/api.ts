// The prototype server's JSON, as crates/assistant-poc/src/{main,mail,engine}.rs write it. This is a temporary
// format, not the production /api/v1 contract. Every value is untrusted: React renders it as text only.

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }

export type Step = { id: string; when: string | null; tool: string; args: Json }
/**
 * An approved workflow. enabled, last_run_at and run_count come from a newer server; absent from an older one, where
 * every approved workflow runs. A workflow with enabled false is skipped by mail reads and replays.
 */
export type Workflow = {
  id: string
  name: string
  kind: string
  schema: Json
  steps: Step[]
  enabled?: Json
  last_run_at?: Json
  run_count?: Json
}

/**
 * A task made by the simulated create_task tool; the mail fields are added when a mail triggered it. The server sends no
 * time today (its times live in the event log only the digest reads); created_at and closed_at are shown if it ever does.
 */
export type Task = {
  id: string
  title: string
  status: "open" | "done" | string
  amount?: number
  vendor?: string
  currency?: string | null
  subject?: string
  sender?: string
  created_at?: Json
  closed_at?: Json
  /** The id of the mail that created it, matched only exactly against Mail.id; null without one, absent on an older server. */
  source_mail_id?: Json
}

/** A notification made by the simulated notify tool. "delivered" is the fake tool's answer: nothing left the machine. */
export type Notice = { delivered: boolean; owner: Json; text: Json; sent_at?: Json }

export type Classification = {
  is_invoice: boolean
  is_payment_receipt: boolean
  amount: number | null
  currency: string | null
  vendor: string | null
  due_date: string | null
}
/**
 * One mail of the saved list. date is the reception time the mail itself carries, never a read time. first_read_at,
 * last_read_at and read_count say when the assistant read it; they are null for mail saved before reads were recorded
 * and absent from an older server. sent_to_model is a "not kept" sentence for mails restored after a restart.
 */
export type Mail = {
  /** A stable opaque id given by the server, the same one answers cite; absent from an older server. */
  id?: Json
  /** null for a mail saved before accounts were recorded; absent from an older server. */
  account_id?: string | null
  first_read_at?: Json
  last_read_at?: Json
  read_count?: Json
  sender: string
  subject: string
  date: string
  classification: Classification | null
  sent_to_model: string
  error: string | null
}

/** One entry of the latest run only (engine::run clears the trace first); saved, so it survives a restart. */
export type TraceEntry = {
  status: "condition" | "skipped" | "completed" | "error" | "final_state" | string
  step?: string | null
  tool?: string
  condition?: string | null
  condition_result?: boolean | null
  args?: Json
  output?: Json
  stage?: string
  message?: string
  kind?: string
  outbox?: Json
  tasks?: Json
}

export type AppState = {
  workflows: Workflow[]
  outbox: Notice[]
  tasks: Task[]
  trace: TraceEntry[]
  model_configured: boolean
  mails: Mail[]
  /**
   * The newer features the server says it has (task_actions, workflow_toggle, conversation, ask). An empty list means
   * none. null when the field is absent: the page then checks each route with OPTIONS instead. A present field that
   * isn't a list counts as empty.
   */
  capabilities: string[] | null
  /**
   * Which slow operations the server is running right now. GET /api/state and every route that answers the state send
   * busy: {read_mail, ask, digest, propose}, each a boolean, on a server whose capabilities list "busy_state". An
   * absent field means all false. Only a value that is exactly true counts, so a malformed field disables nothing.
   */
  busy: Busy | null
}

export const OPERATIONS = ["read_mail", "ask", "digest", "propose"] as const
export type Operation = (typeof OPERATIONS)[number]
export type Busy = Partial<Record<Operation, true>>

/** The busy field as described on AppState.busy; null when absent or not an object (all false). Never throws. */
export function busyOf(v: unknown): Busy | null {
  if (!isObject(v)) return null
  const out: Busy = {}
  for (const op of OPERATIONS) if (v[op] === true) out[op] = true
  return out
}

/**
 * A 409 that says the same slow operation is already running: {"error": "<French message>", "operation": "read_mail" |
 * "ask" | "digest" | "propose"}. The server refuses it before doing anything, so it is neither a success nor a change
 * of state: the caller keeps what it showed and says why. A 409 without a known operation is another refusal (a
 * superseded or stale proposal, a disabled workflow) and is handled as before.
 */
export function conflictOf(f: Failure): Operation | null {
  if (f.status !== 409 || !f.body) return null
  const op = f.body.operation
  return typeof op === "string" && (OPERATIONS as readonly string[]).includes(op) ? (op as Operation) : null
}

/** What POST /api/digest answered. sent_to_model is the exact request body the server posted to the model, if any. */
export type Digest = { summary: string; window: { start: string; end: string } | null; sent_to_model: Json | undefined }
/** A failed digest; a 502 still carries the request that was sent, so it can be inspected. */
export type DigestFailure = Failure & { sent_to_model?: Json }

/**
 * The completeness flag sits inside the user message the model received ("…:\n{json}"), not at the top of the answer.
 * "unknown" when that message can't be found or read: completeness is never assumed.
 */
export type History = { state: "complete" | "incomplete"; trackingSince: string | null } | { state: "unknown" }

/** The JSON object after the prefix of the user message, or null when it isn't there or isn't valid JSON. */
export function factsOf(sent: Json | undefined): Record<string, unknown> | null {
  if (!isObject(sent) || !Array.isArray(sent.messages)) return null
  const user = sent.messages.find((m) => isObject(m) && m.role === "user")
  const content = isObject(user) && typeof user.content === "string" ? user.content : ""
  const start = content.indexOf("{")
  if (start < 0) return null
  try {
    const facts: unknown = JSON.parse(content.slice(start))
    return isObject(facts) ? facts : null
  } catch { return null }
}

export function historyOf(sent: Json | undefined): History {
  const facts = factsOf(sent)
  if (!facts || typeof facts.history_complete !== "boolean") return { state: "unknown" }
  return { state: facts.history_complete ? "complete" : "incomplete", trackingSince: typeof facts.tracking_since === "string" ? facts.tracking_since : null }
}

export const windowOf = (v: unknown) => (isObject(v) && typeof v.start === "string" && typeof v.end === "string" ? { start: v.start, end: v.end } : null)

export type Proposal = { explanation: string; workflow: Workflow | null; errors: string[]; proposal_id: number }
export type ReplayCount = { id: string; kind: string; runs: number; errors: number }
export type ReplayResult = { app: AppState; runs: number; errors: number; workflows: ReplayCount[] | null }

/** One line of the saved transcript. It never carries a workflow nor the status of a proposal: only its number. */
export type ConversationLine = { role: "owner" | "assistant"; text: string; at: string | null; proposal_id: number | null }

/** What POST /api/ask answered: the answer, the mail ids it cites, and the exact request sent to the model. */
export type Answer = { answer: string; sources: string[]; sent_to_model: Json | undefined }
export type AskFailure = Failure & { sent_to_model?: Json }

/**
 * A failure. "uncertain": no complete HTTP answer came back (network error or a lost body), so the request may or
 * may not have been handled; the caller must not treat it as refused, nor retry it as if nothing happened.
 */
export type Failure = { ok: false; error: string; status?: number; uncertain?: boolean; unsupported?: boolean; body?: Record<string, unknown> }
export type Result<T> = { ok: true; value: T } | Failure

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const list = <T,>(v: unknown): T[] => (Array.isArray(v) ? (v as T[]) : [])

/** Missing arrays become empty ones, so a partial answer never breaks a screen. */
export function normalize(v: Record<string, unknown>): AppState {
  return {
    workflows: list<Workflow>(v.workflows),
    outbox: list<Notice>(v.outbox),
    tasks: list<Task>(v.tasks),
    trace: list<TraceEntry>(v.trace),
    model_configured: v.model_configured === true,
    mails: list<Mail>(v.mails),
    capabilities: v.capabilities === undefined ? null : list<unknown>(v.capabilities).filter((c): c is string => typeof c === "string"),
    busy: busyOf(v.busy),
  }
}

/**
 * Whether the server has a route, learnt without running it, for a state that has no capabilities field: axum 0.8
 * answers OPTIONS on a registered path with 405 and an Allow header listing its methods, and with 404 on an unknown
 * path (checked on the 2026-12 router). 405 or 2xx with the method in Allow: there. 404, or 405 without it: absent.
 * Anything else (no answer, a 5xx, a 2xx without the method) is "unknown", never taken as there nor as absent.
 */
export type Support = "yes" | "no" | "unknown"
export async function probe(path: string, method: "POST" | "GET" = "POST"): Promise<Support> {
  let res: Response
  try { res = await fetch(path, { method: "OPTIONS", cache: "no-store" }) } catch { return "unknown" }
  const allow = (res.headers.get("allow") ?? "").split(",").map((m) => m.trim().toUpperCase())
  if ((res.status === 405 || res.ok) && allow.includes(method)) return "yes"
  if (res.status === 404 || res.status === 405) return "no"
  return "unknown"
}

export async function call(path: string, init?: RequestInit): Promise<Result<Record<string, unknown>>> {
  let res: Response
  try {
    res = await fetch(path, { cache: "no-store", ...init })
  } catch {
    return { ok: false, uncertain: true, error: "Pas de réponse du serveur (réseau coupé ou serveur arrêté). La requête a pu être traitée ou non." }
  }
  let text: string
  try { text = await res.text() } catch {
    return { ok: false, uncertain: true, status: res.status, error: `Réponse du serveur interrompue (HTTP ${res.status}). La requête a pu être traitée ou non.` }
  }
  let json: unknown = null
  try { json = JSON.parse(text) } catch { /* a non-JSON body is reported as text below */ }
  if (res.ok && !isObject(json)) {
    return { ok: false, uncertain: true, status: res.status, error: `Réponse du serveur illisible (HTTP ${res.status}). La requête a pu être traitée ou non.` }
  }
  if (!res.ok || !isObject(json)) {
    // Server errors are {error: string}; otherwise the raw text, always shown as plain text.
    const detail = isObject(json) && typeof json.error === "string" ? json.error : text.trim().slice(0, 300) || "aucun détail"
    // A route this server doesn't have: 405, or a 404 without the {error} body every handler writes. A handler's own
    // 404 ("no such task") stays a normal error, so a missing item never hides a control.
    const unsupported = res.status === 405 || (res.status === 404 && !(isObject(json) && typeof json.error === "string"))
    return { ok: false, status: res.status, error: `${detail} (HTTP ${res.status})`, ...(unsupported ? { unsupported } : {}), ...(isObject(json) ? { body: json } : {}) }
  }
  return { ok: true, value: json }
}

export const post = (path: string, body?: unknown) =>
  call(path, body === undefined
    ? { method: "POST" }
    : { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) })

const asState = (r: Result<Record<string, unknown>>): Result<AppState> => (r.ok ? { ok: true, value: normalize(r.value) } : r)

/**
 * The answer of a route that returns the state, as {…state} or {app: state}. A 2xx without the task and workflow lists
 * leaves the outcome unknown: an empty screen is never shown as the result of a change.
 */
const stateOf = (r: Result<Record<string, unknown>>): Result<AppState> => {
  if (!r.ok) return r
  const v = isObject(r.value.app) ? r.value.app : r.value
  if (!Array.isArray(v.tasks) || !Array.isArray(v.workflows)) {
    return { ok: false, uncertain: true, status: 200, error: "Réponse inattendue du serveur : le changement a pu être fait ou non." }
  }
  return { ok: true, value: normalize(v) }
}
const seg = (id: string) => encodeURIComponent(id)

/** A count the server sent: a whole number of zero or more, or null. */
export const count = (v: unknown) => (typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : null)
/** enabled as the server sent it; an older server sends nothing and runs every approved workflow. */
export const isEnabled = (w: Workflow) => w.enabled !== false

function line(v: unknown): ConversationLine | null {
  if (!isObject(v) || (v.role !== "owner" && v.role !== "assistant") || typeof v.text !== "string") return null
  const id = typeof v.proposal_id === "number" ? v.proposal_id : typeof v.proposal_id === "string" && /^\d+$/.test(v.proposal_id) ? Number(v.proposal_id) : null
  return { role: v.role, text: v.text, at: typeof v.at === "string" ? v.at : null, proposal_id: id }
}

export const api = {
  state: async () => asState(await call("/api/state")),
  /** A hand-written event through the approved workflow of that kind; only simulated tools run. */
  run: async (kind: string, payload: { [key: string]: Json }) => asState(await post("/api/run", { kind, payload })),
  readMail: async (days: number, limit: number) => asState(await post("/api/read-mail", { days, limit })),
  approve: async (id: number) => asState(await post("/api/approve", { proposal_id: id })),
  refuse: async (id: number) => asState(await post("/api/refuse", { proposal_id: id })),
  async propose(message: string): Promise<Result<Proposal>> {
    const r = await post("/api/propose", { message })
    if (!r.ok) return r
    const v = r.value
    if (typeof v.proposal_id !== "number") return { ok: false, uncertain: true, error: "Réponse inattendue du serveur : pas d'identifiant de proposition." }
    return {
      ok: true,
      value: {
        explanation: typeof v.explanation === "string" ? v.explanation : "",
        workflow: isObject(v.workflow) ? (v.workflow as unknown as Workflow) : null,
        errors: list<unknown>(v.errors).map(String),
        proposal_id: v.proposal_id,
      },
    }
  },
  /** Sends the logged last 24 hours to the configured model; nothing is saved and the state does not change. */
  async digest(): Promise<{ ok: true; value: Digest } | DigestFailure> {
    const r = await post("/api/digest")
    if (!r.ok) return r.body && "sent_to_model" in r.body ? { ...r, sent_to_model: r.body.sent_to_model as Json } : r
    const v = r.value
    if (typeof v.summary !== "string") return { ok: false, error: "Réponse inattendue du serveur : pas de résumé.", sent_to_model: v.sent_to_model as Json | undefined }
    return { ok: true, value: { summary: v.summary, window: windowOf(v.window), sent_to_model: v.sent_to_model as Json | undefined } }
  },
  /** {}: every approved workflow that is not paused, on the mails already read; {workflow_id}: that one only. */
  async replay(workflowId?: string): Promise<Result<ReplayResult>> {
    const r = await post("/api/replay", workflowId === undefined ? {} : { workflow_id: workflowId })
    if (!r.ok) return r
    if (!isObject(r.value.app)) return { ok: false, uncertain: true, error: "Réponse inattendue du serveur : le rejeu a pu avoir lieu." }
    const per = Array.isArray(r.value.workflows)
      ? r.value.workflows.filter(isObject).map((w) => ({ id: String(w.id ?? ""), kind: String(w.kind ?? ""), runs: count(w.runs) ?? 0, errors: count(w.errors) ?? 0 }))
      : null
    return {
      ok: true,
      value: {
        app: normalize(r.value.app),
        runs: typeof r.value.runs === "number" ? r.value.runs : 0,
        errors: typeof r.value.errors === "number" ? r.value.errors : 0,
        workflows: per,
      },
    }
  },
  /** Idempotent: marking a done task done again changes nothing. */
  taskDone: async (id: string) => stateOf(await post(`/api/tasks/${seg(id)}/done`)),
  taskReopen: async (id: string) => stateOf(await post(`/api/tasks/${seg(id)}/reopen`)),
  workflowEnable: async (id: string) => stateOf(await post(`/api/workflows/${seg(id)}/enable`)),
  workflowDisable: async (id: string) => stateOf(await post(`/api/workflows/${seg(id)}/disable`)),
  /** The saved transcript; read-only, so it is the one route fetched on load to learn whether the server has it. */
  async conversation(): Promise<Result<ConversationLine[]>> {
    const r = await call("/api/conversation")
    if (!r.ok) return r
    if (!Array.isArray(r.value.messages)) return { ok: false, error: "Réponse inattendue du serveur : pas de liste de messages." }
    return { ok: true, value: r.value.messages.map(line).filter((m): m is ConversationLine => m !== null) }
  },
  /** Sends the saved mail metadata and the question to the model; called only from the owner's click. */
  async ask(question: string): Promise<{ ok: true; value: Answer } | AskFailure> {
    const r = await post("/api/ask", { question })
    if (!r.ok) return r.body && "sent_to_model" in r.body ? { ...r, sent_to_model: r.body.sent_to_model as Json } : r
    const v = r.value
    if (typeof v.answer !== "string") return { ok: false, uncertain: true, error: "Réponse inattendue du serveur : pas de réponse.", sent_to_model: v.sent_to_model as Json | undefined }
    return { ok: true, value: { answer: v.answer, sources: list<unknown>(v.sources).filter((x): x is string => typeof x === "string"), sent_to_model: v.sent_to_model as Json | undefined } }
  },
}
