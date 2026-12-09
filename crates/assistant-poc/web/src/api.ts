// The prototype server's JSON, as crates/assistant-poc/src/{main,mail,engine}.rs write it. This is a temporary
// format, not the production /api/v1 contract. Every value is untrusted: React renders it as text only.

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }

export type Step = { id: string; when: string | null; tool: string; args: Json }
export type Workflow = { id: string; name: string; kind: string; schema: Json; steps: Step[] }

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
export type ReplayResult = { app: AppState; runs: number; errors: number }

/**
 * A failure. "uncertain": no complete HTTP answer came back (network error or a lost body), so the request may or
 * may not have been handled; the caller must not treat it as refused, nor retry it as if nothing happened.
 */
export type Failure = { ok: false; error: string; status?: number; uncertain?: boolean; body?: Record<string, unknown> }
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
  }
}

async function call(path: string, init?: RequestInit): Promise<Result<Record<string, unknown>>> {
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
    return { ok: false, status: res.status, error: `${detail} (HTTP ${res.status})`, ...(isObject(json) ? { body: json } : {}) }
  }
  return { ok: true, value: json }
}

const post = (path: string, body?: unknown) =>
  call(path, body === undefined
    ? { method: "POST" }
    : { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) })

const asState = (r: Result<Record<string, unknown>>): Result<AppState> => (r.ok ? { ok: true, value: normalize(r.value) } : r)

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
  /** No body: the server replays only the most recently approved workflow on the mails already read. */
  async replay(): Promise<Result<ReplayResult>> {
    const r = await post("/api/replay")
    if (!r.ok) return r
    if (!isObject(r.value.app)) return { ok: false, uncertain: true, error: "Réponse inattendue du serveur : le rejeu a pu avoir lieu." }
    return {
      ok: true,
      value: {
        app: normalize(r.value.app),
        runs: typeof r.value.runs === "number" ? r.value.runs : 0,
        errors: typeof r.value.errors === "number" ? r.value.errors : 0,
      },
    }
  },
}
