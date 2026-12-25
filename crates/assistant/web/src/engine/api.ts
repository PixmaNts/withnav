import { answerOf, type Answer } from "../display/read"
import { displayOf, type DisplayData } from "../display/read"
import { setAuthenticationOff } from "./no-authentication"
import { setOwnerZone } from "./owner-zone"
import { noteRefusal } from "./origin-refused-store"

// The engine host's /api/v1 contract (crates/assistant-api/src/web.rs), read with the paired browser cookie only:
// the page never holds a bearer token. Every value is untrusted and rendered as text.

import { isNativeRight, textCall, textRight, type TextCall } from "./workflow-tool-text"

export type Party = { kind: string; id?: string }
export type Provenance = "owner" | "persona" | "workflow" | "external"
/** One task another task waits for: its id, title and current state. */
export type TaskDependency = { id: string; title: string; state: string }
export type EngineTask = {
  id: string
  title: string
  description: string
  kind: string
  category: string
  state: string
  wait_reason?: string
  waiting_pairs?: Record<string, string>
  assignee: Party
  creator: Party
  due_at?: string
  expires_at?: string
  parent_id?: string
  source_label?: string
  provenance: Provenance | string
  /** Who started the running turn (`board`, `owner`, `mission`, `coordinator`), present while it runs. */
  started_by?: string
  /** The task's creation asked for its result to be sent on Telegram when it ends done; absent unless set. */
  result_request?: boolean
  /** Earlier tasks this task waits for; absent when it names none. */
  after?: TaskDependency[]
  /** The outside agent the task was entrusted to; `mode` and `version` are what it said of itself. */
  agent?: { id: string; name: string; mode_wanted: string; mode?: string; version?: string }
  revision: number
}
/** One task with what only its detail shows (`GET /api/v1/tasks/{id}`). */
export type EngineTaskDetail = EngineTask & {
  required_rights: string[]
  evidence: string[]
  stoppable?: true
  /** Why an ordinary todo task assigned to a persona waits, or `queued` when eligible. */
  auto_hold?: string
  data?: unknown
  result?: unknown
  waiting_for?: unknown
  block_reason?: string
  wake_reason?: string
  /** How the latest persona attempt was cut short; absent when it never was or runs again. */
  interruption?: EngineInterruption
}

/**
 * A persona attempt that ended before its turn did: `stopped` when every outside call settled or only read,
 * `outcome_unknown` when a call able to act outside never settled, so its effect may already have happened.
 */
export type EngineInterruption = {
  attempt: number
  outcome: "stopped" | "outcome_unknown"
  uncertain_calls: { tool: string; call_id: string }[]
  /** The Coordinator's incident task, for an unknown outcome. */
  incident_id?: string
}

/**
 * A permission question of an outside agent, waiting for the owner. `parts`, the whole call, comes only when one
 * task's questions are read.
 */
export type AgentQuestion = {
  id: string; task_id: string; task_title: string; agent: string; parts?: { label: string; text: string }[]
  can_allow: boolean; why_not?: string; allow_name?: string; masked?: boolean; expires_at: string
}
export type AgentDecision = { task_id: string; what: string; allowed: boolean; by: string }
export type AgentAsks = { asks: AgentQuestion[]; decided: AgentDecision[] }

/** `GET /api/v1/auto-tasks`: automatic-start defaults, per-persona resolved limits and live counts. */
export type AutoTasksStatus = {
  per_persona: number
  total: number
  per_hour: number
  total_running: number
  personas: {
    persona: string
    served: boolean
    on: boolean
    paused: boolean
    running: number
    started_this_hour: number
    concurrent: number
    per_hour: number
  }[]
}
/** The structural change a change card binds, rendered by the server from the stored version an approval activates. */
export type CardChange = {
  /** The MCP tools its steps list that are known to only read; the others may act outside. */
  reading_tools?: string[]
  target_kind: string
  target_id: string
  version: number
  base_version?: number
  proposed_hash: string
  /** Absent when the card does not say it in the expected shape: the page then says the rights are unknown. */
  rights_delta?: { added: string[]; removed: string[] }
  /** The rights this change asks for that the owner had withdrawn, as they stood when the card was read. */
  withdrawn_rights?: WithdrawnRight[]
  /** The other workflows in service this change affects, as they stand now; null when they could not be read. */
  affected_readers: string[] | null
  sentence: string
  /** The two halves of the sentence: what the version does and when it starts. */
  does?: string
  starts?: string
  /** For a modification, the sentence of the active version. */
  base_sentence?: string
  /** Approving a version does not bring a retired workflow back. */
  retired?: boolean
  /** For a source change, its schedule in plain French; absent for a workflow. */
  schedule?: string
  definition: string
  /** For a modification, the active version's definition the change would replace. */
  base_definition?: string
  /** The last test-case run on exactly this definition; the server keeps it in memory only. */
  test_report?: TestReport
}
export type TestMismatch = { code: string; path: string; expected?: string; got?: string }
export type TestCaseResult = {
  index: number
  name?: string
  verdict: "pass" | "fail" | "partial"
  state?: string
  steps: string[]
  steps_truncated: boolean
  mismatches: TestMismatch[]
  /** Notes that do not fail the case, such as `unused_fixture`. */
  warnings: TestMismatch[]
  partial?: { step: string; reason: string }
}
export type TestReport = { ran_at: string; passed: number; failed: number; partial: number; cases: TestCaseResult[] }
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
  /** For an `ask` step, its context laid out by the engine: data of the run, never words of Bosco. */
  display?: DisplayData
}

/** One event's outcome in an offline preview of a pending workflow modification. */
export type PreviewOutcome =
  | { state: "completed" }
  | { state: "failed"; step?: string; code?: string }
  | { state: "would_ask"; step: string; options: string[] }
  | { state: "partial"; step: string; reason: string }

export type PreviewEvent = {
  admission_sequence: number
  occurred: string
  kind: string
  outcome: PreviewOutcome
  outputs: { name: string; value?: unknown }[]
  tasks: { id: string; action: string; state: string }[]
  seen: { set: string; mode: string; result: boolean }[]
  truncated: boolean
}

/** The offline report `POST /api/v1/cards/{id}/preview` answers for a pending workflow modification. */
export type CardPreview = {
  card_id: string
  binding: string
  workflow: string
  base_version: number
  base_hash: string
  proposed_version: number
  proposed_hash: string
  snapshot_at: string
  history_truncated: boolean
  partial: boolean
  truncated: boolean
  events: PreviewEvent[]
}

export type WebhookStatus = {
  status: "unprovisioned" | "stopped" | "awaiting_approval" | "listener_ineligible" | "accepting" | string
  configured: boolean
  listener_eligible: boolean
  accepting: boolean
  webhook?: { source: string; kind: string; generation: number; workflow: string; state: string; approved: boolean }
}

export async function getWebhookStatus(): Promise<WebhookStatus> {
  const body = await getOne("/api/v1/sources/webhook")
  if (!body || typeof body.status !== "string" || typeof body.configured !== "boolean"
    || typeof body.listener_eligible !== "boolean" || typeof body.accepting !== "boolean") throw new EngineError(200, "réponse illisible")
  const source = isObject(body.webhook) && typeof body.webhook.source === "string" && typeof body.webhook.kind === "string"
    && Number.isSafeInteger(body.webhook.generation) && typeof body.webhook.workflow === "string"
    && typeof body.webhook.state === "string" && typeof body.webhook.approved === "boolean"
    ? { source: body.webhook.source, kind: body.webhook.kind, generation: body.webhook.generation as number, workflow: body.webhook.workflow, state: body.webhook.state, approved: body.webhook.approved }
    : undefined
  return { status: body.status, configured: body.configured, listener_eligible: body.listener_eligible, accepting: body.accepting, webhook: source }
}

export async function stopWebhook(generation: number): Promise<void> {
  let response: Response
  try {
    response = await fetch("/api/v1/sources/webhook/stop", { method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify({ generation }) })
  } catch { const error = new EngineError(null, null); error.unknown = true; throw error }
  if (!response.ok) {
    const error = new EngineError(response.status, await problemCode(response))
    error.unknown = response.status >= 500
    throw error
  }
}
/** What retiring a workflow, or bringing a retired one back, would act on; `refusal` is the code it would get now. */
export type WorkflowRetirement = { state: string; active_version: number | null; sentences: string[]; refusal: string | null; reason?: string | null }

/** Starts a scheduled workflow before its hour; `already` when an earlier press stands for this one. */
export const startWorkflow = (id: string) => ownerPost(`/api/v1/workflows/${encodeURIComponent(id)}/run`, undefined,
  (v) => (isObject(v) && typeof v.run_id === "string" ? { runId: v.run_id, already: v.already === true } : null))

/** Why it was not started. */
export const startRefusal = (code: string | null) => ({ paused: "Il est en pause.", persona_paused: "Son persona est en pause.", runs_per_day_reached: "Son plafond d’exécutions par jour est atteint.", not_in_service: "Il n’est pas en service." } as Record<string, string>)[code ?? ""] ?? "Le lancement n’a pas pu être confirmé."

export async function getWorkflowRetirement(id: string): Promise<WorkflowRetirement> {
  const body = await getOne(`/api/v1/workflows/${encodeURIComponent(id)}/retirement`)
  if (!body || typeof body.state !== "string" || !Array.isArray(body.sentences)) throw new EngineError(200, "réponse illisible")
  return {
    state: body.state, active_version: typeof body.active_version === "number" ? body.active_version : null,
    sentences: body.sentences.filter((s): s is string => typeof s === "string"), refusal: str(body.refusal) ?? null, reason: str(body.reason) ?? null,
  }
}

/** Confirm with the state and version read; never sent again after an unclear answer. */
export async function confirmWorkflowRetirement(id: string, action: "retire" | "restore", read: WorkflowRetirement): Promise<void> {
  let response: Response
  try {
    response = await fetch(`/api/v1/workflows/${encodeURIComponent(id)}/${action}`, { method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ state: read.state, active_version: read.active_version }) })
  } catch { const error = new EngineError(null, null); error.unknown = true; throw error }
  if (!response.ok) {
    const error = new EngineError(response.status, await problemCode(response))
    error.unknown = response.status >= 500
    throw error
  }
}

export type EngineSource = {
  id: string
  active_version: number
  generation: number
  state: string
  health: string
  last_success?: string
  last_error?: string
  last_error_at?: string
}

/** The home's approved HTTP input sources, from `GET /api/v1/sources`. */
export async function listSources(): Promise<EngineSource[]> {
  const body = await getOne("/api/v1/sources")
  if (!body) throw new EngineError(404, "not_found")
  if (!Array.isArray(body.sources)) throw new EngineError(200, "réponse illisible")
  return body.sources.flatMap((raw) => {
    if (!isObject(raw) || typeof raw.id !== "string" || !Number.isSafeInteger(raw.active_version)
      || !Number.isSafeInteger(raw.generation) || typeof raw.state !== "string" || typeof raw.health !== "string") return []
    return [{
      id: raw.id, active_version: raw.active_version as number, generation: raw.generation as number,
      state: raw.state, health: raw.health, last_success: str(raw.last_success), last_error: str(raw.last_error),
      last_error_at: str(raw.last_error_at),
    }]
  })
}

/** The workflows whose last run met an outside service that did not answer, and the sources whose last three checks failed. */
export type EngineOutages = {
  workflows: { workflow_id: string; step?: string; since?: string }[]
  sources: { source_id: string; reason: string; since?: string }[]
  /** Why the owner's finished conversations cannot be read for what they teach, while it lasts. */
  learning?: { reason: string; since?: string }
}

/** What does not answer now, from `GET /api/v1/outages`. */
export async function listOutages(): Promise<EngineOutages> {
  const body = await getOne("/api/v1/outages")
  if (!body) throw new EngineError(404, "not_found")
  if (!Array.isArray(body.workflows) || !Array.isArray(body.sources)) throw new EngineError(200, "réponse illisible")
  return {
    workflows: body.workflows.flatMap((raw) => isObject(raw) && typeof raw.workflow_id === "string"
      ? [{ workflow_id: raw.workflow_id, step: str(raw.step), since: str(raw.since) }] : []),
    sources: body.sources.flatMap((raw) => isObject(raw) && typeof raw.source_id === "string" && typeof raw.reason === "string"
      ? [{ source_id: raw.source_id, reason: raw.reason, since: str(raw.since) }] : []),
    learning: isObject(body.learning) && typeof body.learning.reason === "string" ? { reason: body.learning.reason, since: str(body.learning.since) } : undefined,
  }
}

/** Stops HTTP input source `id` at `generation`; a moved generation is `409 generation_changed`. */
export async function stopSource(id: string, generation: number): Promise<void> {
  let response: Response
  try {
    response = await fetch(`/api/v1/sources/${encodeURIComponent(id)}/stop`, { method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify({ generation }) })
  } catch { const error = new EngineError(null, null); error.unknown = true; throw error }
  if (!response.ok) {
    const error = new EngineError(response.status, await problemCode(response))
    error.unknown = response.status >= 500
    throw error
  }
}

export type Page<T> = { items: T[]; next_cursor?: string; watermark: number }

/** What the server says of this browser; anything that is not its session answer is "unreachable". */
export type Backend =
  | { kind: "engine"; paired: true; expiresAt: string | null }
  | { kind: "engine"; paired: false }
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
  /** Why an approval changed nothing, in the words the server wrote for the owner. */
  told?: string
  /** For a try refused for now, the seconds the server asks to wait. */
  retryAfter?: number
  /** For a refused invoice, each field out of bounds. */
  fields: InvoiceProblem[] = []
  /** For a refused administration write at a moved revision: the fresh state to show instead. */
  state?: unknown
  constructor(readonly status: number | null, readonly code: string | null) {
    super(code ?? (status === null ? "réseau" : `HTTP ${status}`))
    noteRefusal(code)
  }
}

/** What a full disk means, where a sentence of the page takes a reason. */
export const DISK_FULL_FR = "le disque de Bosco est plein ; libérez de la place, puis réessayez"

/** Why a request failed, as the page's sentences take it: the refusal's code, or the few words that say it better. */
const UNREAD_FR = "la conversation n’a pas pu être lue, réessayez dans un instant"

export const reasonOf = (e: unknown): string =>
  e instanceof EngineError ? (e.code === "disk_full" ? DISK_FULL_FR : e.code === "conversation_unread" ? UNREAD_FR : e.code ?? e.message) : String(e)

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const objectValue = (v: unknown): Record<string, unknown> | undefined => isObject(v) ? v : undefined
const str = (v: unknown) => (typeof v === "string" ? v : undefined)

async function problemCode(response: Response): Promise<string | null> {
  if (!(response.headers.get("content-type") ?? "").startsWith("application/problem+json")) return null
  try {
    const body: unknown = await response.json()
    return isObject(body) && typeof body.code === "string" ? body.code : null
  } catch { return null }
}

/** How long each request the first screen waits for may take, before the page goes on without its answer. */
const FIRST_SCREEN_MS = 8000

async function withinFirstScreen<T>(ask: (signal: AbortSignal) => Promise<T>): Promise<T> {
  const limit = new AbortController()
  const timer = setTimeout(() => limit.abort(), FIRST_SCREEN_MS)
  try { return await ask(limit.signal) } finally { clearTimeout(timer) }
}

let sessionSilent = false
/** Whether the last `probe` gave up on the session: this browser may be signed in all the same. */
export const sessionUnanswered = () => sessionSilent

/** Which server this is, and whether this browser is paired with it. Never throws, never waits for ever. */
export const probe = (): Promise<Backend> => withinFirstScreen(askSession)

async function askSession(signal: AbortSignal): Promise<Backend> {
  sessionSilent = false
  let response: Response
  try {
    response = await fetch("/api/v1/session", { credentials: "same-origin", headers: { accept: "application/json" }, signal })
  } catch {
    // Not proof that the server is gone: the link and a new try are more use than an error.
    if (signal.aborted) { sessionSilent = true; return { kind: "engine", paired: false } }
    return { kind: "unreachable", reason: "le serveur ne répond pas" }
  }
  if (response.status === 401 && (await problemCode(response)) === "unauthenticated") {
    setAuthenticationOff(false)
    return { kind: "engine", paired: false }
  }
  if (response.ok) {
    const body: unknown = await response.json().catch(() => null)
    if (isObject(body) && typeof body.timezone === "string") setOwnerZone(body.timezone)
    if (isObject(body) && (body.via === "cookie" || body.via === "bearer" || body.via === "no_authentication")) {
      setAuthenticationOff(body.via === "no_authentication")
      return { kind: "engine", paired: true, expiresAt: str(body.expires_at) ?? null }
    }
    return { kind: "unreachable", reason: `réponse de session illisible (HTTP ${response.status})` }
  }
  const code = await problemCode(response)
  return { kind: "unreachable", reason: code === "disk_full" ? DISK_FULL_FR : code ?? `HTTP ${response.status}` }
}

/** Notices a server started again with authentication turned off or on while this page stays open. Never throws. */
export async function followAuthentication(): Promise<void> {
  try {
    const session = await withinFirstScreen((signal) => getOne("/api/v1/session", signal))
    if (typeof session?.via === "string") setAuthenticationOff(session.via === "no_authentication")
  } catch (error) {
    // Asked for a session: authentication is back. Any other failure says nothing.
    if (error instanceof EngineError && error.status === 401) setAuthenticationOff(false)
  }
}

/**
 * The pairing code of a link printed by `bosco pair` (`/#pair=<code>`), removed from the address bar and the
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
    response = await withinFirstScreen((signal) => fetch("/api/v1/pair/exchange", {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ code }),
      signal,
    }))
  } catch { throw new EngineError(null, null) }
  if (response.status !== 204) throw new EngineError(response.status, await problemCode(response))
}

/** One way to sign in, with the name the owner gave it when it has one. */
export type SignInWay = { kind: string; name?: string }

/** The ways a browser can sign in now; one this page does not know is the caller's to ignore. */
export async function signInWays(): Promise<SignInWay[]> {
  const body = await withinFirstScreen((signal) => getOne("/api/v1/sign-in", signal))
  if (!body || !Array.isArray(body.ways)) throw new EngineError(200, "réponse illisible")
  return body.ways.flatMap((way) => (isObject(way) && typeof way.kind === "string" ? [{ kind: way.kind, name: str(way.name) }] : []))
}

/** A `POST` of the sign-in screen; throws with the delay to respect unless it succeeded. */
async function postSignIn(path: string, body?: unknown): Promise<Response> {
  let response: Response
  try {
    response = await fetch(path, {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  } catch { throw new EngineError(null, null) }
  if (response.ok) return response
  const error = new EngineError(response.status, await problemCode(response))
  error.retryAfter = Number(response.headers.get("retry-after")) || undefined
  throw error
}

/** Trade the owner's e-mail and password for the session cookie. */
export async function signInWithPassword(email: string, password: string): Promise<void> {
  await postSignIn("/api/v1/sign-in/password", { email, password })
}

/** Start signing in at the identity provider; returns where the browser goes for that. */
export async function startOidc(): Promise<string> {
  const body: unknown = await (await postSignIn("/api/v1/sign-in/oidc")).json().catch(() => null)
  if (isObject(body) && typeof body.location === "string") return body.location
  throw new EngineError(200, "réponse illisible")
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

function waitingPairs(v: unknown): Record<string, string> | undefined {
  if (!isObject(v)) return undefined
  const entries = Object.entries(v)
  return entries.every(([, value]) => typeof value === "string") ? Object.fromEntries(entries) as Record<string, string> : undefined
}

function dependencies(v: unknown): TaskDependency[] | undefined {
  if (!Array.isArray(v)) return undefined
  const list = v.flatMap((o) => isObject(o) && typeof o.id === "string" && typeof o.title === "string" && typeof o.state === "string"
    ? [{ id: o.id, title: o.title, state: o.state }] : [])
  return list.length ? list : undefined
}

function task(v: unknown): EngineTask | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.title !== "string" || typeof v.state !== "string") return null
  return {
    id: v.id, title: v.title, description: str(v.description) ?? "", kind: str(v.kind) ?? "task", category: str(v.category) ?? "",
    state: v.state, assignee: party(v.assignee), creator: party(v.creator), due_at: str(v.due_at), expires_at: str(v.expires_at), parent_id: str(v.parent_id), source_label: str(v.source_label),
    wait_reason: str(v.wait_reason), waiting_pairs: waitingPairs(v.waiting_pairs), provenance: str(v.provenance) ?? "external", started_by: str(v.started_by), result_request: v.result_request === true ? true : undefined, after: dependencies(v.after), revision: typeof v.revision === "number" ? v.revision : 0,
    agent: isObject(v.agent) && typeof v.agent.id === "string" && typeof v.agent.name === "string"
      ? { id: v.agent.id, name: v.agent.name, mode_wanted: str(v.agent.mode_wanted) ?? "", mode: str(v.agent.mode), version: str(v.agent.version) } : undefined,
  }
}

const strings = (v: unknown) => (Array.isArray(v) ? v.filter((o): o is string => typeof o === "string") : [])

function testCase(v: unknown): TestCaseResult | null {
  if (!isObject(v) || typeof v.index !== "number" || (v.verdict !== "pass" && v.verdict !== "fail" && v.verdict !== "partial")) return null
  const mismatchesOf = (list: unknown): TestMismatch[] => Array.isArray(list) ? list.flatMap((m) => isObject(m) && typeof m.code === "string" && typeof m.path === "string"
    ? [{ code: m.code, path: m.path, expected: str(m.expected), got: str(m.got) }] : []) : []
  const mismatches = mismatchesOf(v.mismatches)
  const partial = isObject(v.partial) && typeof v.partial.step === "string" && typeof v.partial.reason === "string" ? { step: v.partial.step, reason: v.partial.reason } : undefined
  return { index: v.index, name: str(v.name), verdict: v.verdict, state: str(v.state), steps: strings(v.steps), steps_truncated: v.steps_truncated === true, mismatches, warnings: mismatchesOf(v.warnings), partial }
}

function testReport(v: unknown): TestReport | undefined {
  if (!isObject(v) || typeof v.passed !== "number" || typeof v.failed !== "number" || typeof v.partial !== "number" || !Array.isArray(v.cases)) return undefined
  return { ran_at: str(v.ran_at) ?? "", passed: v.passed, failed: v.failed, partial: v.partial, cases: v.cases.flatMap((c) => testCase(c) ?? []) }
}

/** A right the owner withdrew from a workflow and a pending card asks for again. */
export type WithdrawnRight = { kind: "tool" | "execute"; target: string; withdrawn_at: number }

/** An entry this page cannot read is left out, so the approval naming the rest is refused by the server. */
function withdrawnRights(v: unknown): WithdrawnRight[] | undefined {
  if (!Array.isArray(v)) return undefined
  return v.flatMap((raw) => isObject(raw) && (raw.kind === "tool" || raw.kind === "execute")
    && typeof raw.target === "string" && typeof raw.withdrawn_at === "number"
    ? [{ kind: raw.kind, target: raw.target, withdrawn_at: raw.withdrawn_at }] : [])
}

function change(v: unknown): CardChange | undefined {
  if (!isObject(v) || typeof v.target_id !== "string" || typeof v.version !== "number" || typeof v.definition !== "string") return undefined
  const delta = v.rights_delta
  const rights = isObject(delta) && Array.isArray(delta.added) && Array.isArray(delta.removed)
    && delta.added.every((x) => typeof x === "string") && delta.removed.every((x) => typeof x === "string")
    ? { added: strings(delta.added), removed: strings(delta.removed) } : undefined
  return {
    target_kind: str(v.target_kind) ?? "", target_id: v.target_id, version: v.version, base_version: typeof v.base_version === "number" ? v.base_version : undefined,
    proposed_hash: str(v.proposed_hash) ?? "", rights_delta: rights, withdrawn_rights: withdrawnRights(v.withdrawn_rights),
    affected_readers: Array.isArray(v.affected_readers) ? strings(v.affected_readers) : null, sentence: str(v.sentence) ?? "", does: str(v.does), starts: str(v.starts), base_sentence: str(v.base_sentence), retired: v.retired === true, schedule: str(v.schedule), definition: v.definition,
    base_definition: str(v.base_definition), test_report: testReport(v.test_report), reading_tools: Array.isArray(v.reading_tools) ? v.reading_tools.filter((tool): tool is string => typeof tool === "string") : undefined,
  }
}

function cardOf(v: unknown): EngineCard | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.state !== "string" || typeof v.expires_at !== "string") return null
  const subject = isObject(v.subject) && typeof v.subject.kind === "string" ? (v.subject as EngineCard["subject"]) : { kind: "inconnu" }
  return {
    id: v.id, state: v.state, subject, request: v.request, options: strings(v.options),
    urgent: v.urgent === true, binding: str(v.binding) ?? "", created_at: str(v.created_at) ?? "", expires_at: v.expires_at, change: change(v.change), display: displayOf(v.display),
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

/** The owner's answers to a card on the wire: a change card's `approve`, the reserved `refuse`, or
 * for a step card one of its options (an arbitrary string the card offers). */
export type CardChoice = string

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
      // An approval names the withdrawn rights this card showed: it gives back exactly those.
      body: JSON.stringify({ option: choice, binding: card.binding, restores: choice === "refuse" ? undefined : card.change?.withdrawn_rights }),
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
  const first: unknown = problem?.code === "change_rejected" && Array.isArray(problem.errors) ? problem.errors[0] : undefined
  if (isObject(first) && first.code === "extension_data") error.told = str(first.message)
  // A success the page cannot read, or a gateway's own error page, says nothing of whether the answer was recorded.
  error.unknown = response.ok || (problem === null && [502, 503, 504].includes(response.status))
  throw error
}

/** A summary of every question; with `task`, its whole questions and what was answered. */
export async function listAgentAsks(task?: string): Promise<AgentAsks> {
  const body = await getOne(task === undefined ? "/api/v1/agent-asks" : `/api/v1/agent-asks?task=${encodeURIComponent(task)}`)
  if (!body || !Array.isArray(body.asks) || !Array.isArray(body.decided)) throw new EngineError(200, "réponse illisible")
  return body as unknown as AgentAsks
}

/** Allows one question once, or refuses it. A refused answer carries what became of the question in `told`. */
export async function answerAgentAsk(ask: AgentQuestion, allow: boolean): Promise<void> {
  let response: Response
  try {
    response = await fetch(`/api/v1/agent-asks/${encodeURIComponent(ask.id)}/answer`, { method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify({ task_id: ask.task_id, allow }) })
  } catch { const lost = new EngineError(null, null); lost.unknown = true; throw lost }
  if (response.ok) return
  const body: unknown = await response.json().catch(() => null)
  const first: unknown = isObject(body) && Array.isArray(body.errors) ? body.errors[0] : undefined
  const error = new EngineError(response.status, isObject(body) && typeof body.code === "string" ? body.code : null)
  if (isObject(first)) error.told = str(first.message)
  error.unknown = response.status >= 500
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
/**
 * The clock instant of a definition subscribed to `clock.once@1`, as written: undefined when it has no such
 * subscription, null when it has one without a readable instant.
 */
export function clockAt(definition: string): string | null | undefined {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return undefined }
  const subscribe = isObject(parsed) && Array.isArray(parsed.subscribe) ? parsed.subscribe : []
  const clocks = subscribe.filter((s) => isObject(s) && s.event === CLOCK_KIND)
  if (!clocks.length) return undefined
  const at = isObject(clocks[0]) ? clocks[0].at : undefined
  return clocks.length === 1 && typeof at === "string" && at.trim() ? at : null
}

/**
 * The recurring schedule of a definition subscribed to `clock.cron@1`, as written: undefined when it has no such
 * subscription, null when it has one this page cannot read (not alone, or without an expression or a zone).
 * `catch_up` is the policy the definition names, `once` when it names none.
 */
export function cronSchedule(definition: string): { expression: string; timezone: string; catch_up: string } | null | undefined {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return undefined }
  const subscribe = isObject(parsed) && Array.isArray(parsed.subscribe) ? parsed.subscribe : []
  const found = subscribe.filter((s) => isObject(s) && s.event === CRON_KIND)
  if (!found.length) return undefined
  const one = found[0]
  if (found.length !== 1 || subscribe.length !== 1 || !isObject(one)) return null
  const { expression, timezone, catch_up } = one
  if (typeof expression !== "string" || !expression.trim() || typeof timezone !== "string" || !timezone.trim()) return null
  if (catch_up !== undefined && typeof catch_up !== "string") return null
  return { expression: expression.trim(), timezone, catch_up: catch_up ?? "once" }
}

/**
 * The task and revision of a definition subscribed to `kanban.owner_done@1`: undefined without such a subscription,
 * null when it has one the page cannot read (no exact task id, no whole revision, or more than one).
 */
export function ownerDoneBinding(definition: string): { task_id: string; revision: number } | null | undefined {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return undefined }
  const subscribe = isObject(parsed) && Array.isArray(parsed.subscribe) ? parsed.subscribe : []
  const found = subscribe.filter((s) => isObject(s) && s.event === OWNER_DONE_KIND)
  if (!found.length) return undefined
  const one = found[0]
  return found.length === 1 && isObject(one) && typeof one.task_id === "string" && one.task_id.trim() && Number.isSafeInteger(one.revision) && (one.revision as number) >= 0
    ? { task_id: one.task_id, revision: one.revision as number } : null
}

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

/** One MCP call a workflow's `tool` step makes: the exact server and tool, what it sends, the fields it keeps. */
export type McpCall = { step: string; server: string; name: string; arguments: [string, string][]; result: [string, string][]; access?: "read" | "write" }

/** The extension a step's `server` names, when it names one rather than an MCP server. */
export const extensionOf = (server: string) => /^extension:([a-z0-9_-]+)$/.exec(server)?.[1]

/** A server id never holds `/` (assistant-core definitions::rights), so the first `/` after `mcp:` ends it. */
const MCP_RIGHT = /^mcp:((?:extension:)?[a-z0-9_-]+)\/(.+)$/s
const SERVER_ID = /^[a-z0-9_-]+$/

/** One declared `tool` or `transform` result field, read from the JSON Schema subset the engine admits. */
type ResultShape =
  | { kind: "primitive"; type: string }
  | { kind: "array"; items: ResultShape }
  | { kind: "object"; properties: { name: string; shape: ResultShape; optional: boolean }[] }
const RESULT_PRIMITIVES = new Set(["boolean", "integer", "number", "string"])
const MAX_RESULT_CONTAINERS = 3

function readResultField(value: unknown, containers: number): ResultShape | null {
  if (!isObject(value) || typeof value.type !== "string") return null
  const type = value.type
  const keys = Object.keys(value)
  if (RESULT_PRIMITIVES.has(type)) return keys.length === 1 ? { kind: "primitive", type } : null
  if (type === "array") {
    if (containers >= MAX_RESULT_CONTAINERS || keys.length !== 2 || !keys.includes("items") || keys.some((key) => key !== "type" && key !== "items")) return null
    const items = readResultField(value.items, containers + 1)
    return items ? { kind: "array", items } : null
  }
  if (type === "object") {
    if (containers >= MAX_RESULT_CONTAINERS || !keys.includes("properties") || keys.some((key) => !["type", "properties", "required"].includes(key))) return null
    const properties = objectValue(value.properties)
    if (!properties) return null
    const rawRequired = value.required
    const required = rawRequired === undefined ? [] : Array.isArray(rawRequired) && rawRequired.every((name) => typeof name === "string") ? rawRequired as string[] : null
    if (!required || required.some((name) => !Object.prototype.hasOwnProperty.call(properties, name))) return null
    const fields: { name: string; shape: ResultShape; optional: boolean }[] = []
    for (const [name, child] of Object.entries(properties)) {
      const shape = readResultField(child, containers + 1)
      if (!shape) return null
      fields.push({ name, shape, optional: !required.includes(name) })
    }
    return { kind: "object", properties: fields }
  }
  return null
}

function formatResultProperties(properties: { name: string; shape: ResultShape; optional: boolean }[]): string {
  return properties.map(({ name, shape, optional }) => `${name} (${formatResultShape(shape)}${optional ? ", facultatif" : ""})`).join(", ")
}

function formatResultShape(shape: ResultShape): string {
  if (shape.kind === "primitive") return shape.type
  if (shape.kind === "object") return `objet : ${formatResultProperties(shape.properties)}`
  if (shape.items.kind === "object") return `liste de : ${formatResultProperties(shape.items.properties)}`
  return `liste de ${formatResultShape(shape.items)}`
}

/** The French text of one declared result field, or null when its shape is outside the engine's result schema. */
function resultFieldText(field: unknown): string | null {
  const shape = readResultField(field, 0)
  return shape && formatResultShape(shape)
}

/** One field of a callable contract's typed object input, as the engine validates it. */
export type CallableInputField = { name: string; type: string; optional: boolean }
/**
 * A workflow's optional callable contract: what a persona reads when searching the catalogue, the
 * typed object input, the personas allowed to execute it, and the separate subset pinned into
 * their context. `undefined` when the definition declares none, `null` when the declaration is
 * outside the shape the engine validates.
 */
export type CallableContract = {
  description: string
  input: CallableInputField[]
  allow: string[]
  pin: string[]
}
const CALLABLE_DESCRIPTION_MAX = 500
const CALLABLE_PERSONAS_MAX = 32

/** Read a workflow definition's `callable` contract; `undefined` when absent, `null` when malformed. */
export function callableContract(definition: string): CallableContract | null | undefined {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed)) return null
  if (!Object.prototype.hasOwnProperty.call(parsed, "callable")) return undefined
  const raw = parsed.callable
  if (!isObject(raw)) return null
  if (Object.keys(raw).some((key) => !["description", "input", "allow", "pin"].includes(key))) return null
  if (typeof raw.description !== "string" || !raw.description.trim() || [...raw.description].length > CALLABLE_DESCRIPTION_MAX) return null
  const shape = readResultField(raw.input, 0)
  if (!shape || shape.kind !== "object") return null
  const input = shape.properties.map(({ name, shape: field, optional }) => ({ name, type: formatResultShape(field), optional }))
  const readPersonas = (value: unknown, emptyAllowed: boolean): string[] | null => {
    if (!Array.isArray(value) || value.length > CALLABLE_PERSONAS_MAX) return null
    if (!emptyAllowed && value.length === 0) return null
    if (!value.every((item) => typeof item === "string" && item.length > 0)) return null
    if (new Set(value).size !== value.length) return null
    return value as string[]
  }
  const allow = readPersonas(raw.allow, false)
  if (!allow) return null
  let pin: string[] = []
  if (raw.pin !== undefined) {
    const parsedPin = readPersonas(raw.pin, true)
    if (!parsedPin || parsedPin.some((persona) => !allow.includes(persona))) return null
    pin = parsedPin
  }
  return { description: raw.description, input, allow, pin }
}

/** The right one callable persona asks for, as the card's `rights_delta` writes it. */
export const executeRight = (persona: string) => `execute:${persona}`
const isExecuteRight = (right: string) => right.startsWith("execute:") && right.length > "execute:".length

/** A `tool` step as the call it makes, or null when it is not in the shape the engine validates. */
export function toolCall(step: unknown): McpCall | null {
  if (!isObject(step) || typeof step.id !== "string") return null
  const tool = step.tool
  if (!isObject(tool) || typeof tool.server !== "string" || typeof tool.name !== "string" || !tool.name) return null
  // An extension's step says whether it reads or writes; an MCP one says nothing of it.
  const extension = extensionOf(tool.server) !== undefined
  if (extension ? tool.access !== "read" && tool.access !== "write" : tool.access !== undefined || !SERVER_ID.test(tool.server)) return null
  const args = tool.arguments ?? {}
  const result = tool.result
  if (!isObject(args) || !isObject(result) || Object.values(args).some((v) => typeof v !== "string")) return null
  const fields: [string, string][] = []
  for (const [name, field] of Object.entries(result)) {
    const text = resultFieldText(field)
    if (text === null) return null
    fields.push([name, text])
  }
  return { step: step.id, server: tool.server, name: tool.name, ...(extension ? { access: tool.access as "read" | "write" } : {}),
    arguments: Object.entries(args).map(([k, v]) => [k, v as string]),
    result: fields }
}

/**
 * The persona and calls of a workflow definition's `tool` steps, those keeping a text apart (`texts`), at any depth (condition branches included, and
 * any other branch, so a call the page would not list is never activated); null when the text is not a definition
 * object or a tool step is not in the shape the engine validates.
 */
export function mcpCalls(definition: string): { persona?: string; calls: McpCall[]; texts: TextCall[] } | null {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed)) return null
  const calls: McpCall[] = []
  const texts: TextCall[] = []
  let malformed = false
  const block = (steps: unknown) => {
    if (steps === undefined) return
    if (!Array.isArray(steps)) { malformed = true; return }
    for (const step of steps) {
      if (!isObject(step)) { malformed = true; continue }
      if ("tool" in step) {
        const call = toolCall(step)
        const text = textCall(step)
        if (call) calls.push(call)
        else if (text) texts.push(text)
        else { malformed = true; continue }
      }
      const decide = isObject(step.decide) ? step.decide : undefined
      const ask = isObject(step.ask) ? step.ask : undefined
      const find = isObject(step.find_tasks) ? step.find_tasks : undefined
      const loop = isObject(step.loop) ? step.loop : undefined
      for (const arm of [step.then, step.else, ...Object.values(isObject(decide?.answers) ? decide.answers : {}),
        ...Object.values(isObject(ask?.on_answer) ? ask.on_answer : {}), ask?.on_refused, loop?.do, find?.none, find?.one, find?.several]) block(arm)
    }
  }
  block(parsed.steps)
  return malformed ? null : { persona: str(parsed.persona), calls, texts }
}

/**
 * One `agent` step: the workflow's persona is run for at most `maxTurns` model requests, with exactly the listed
 * tools, and its answer is saved as `<step>.answer` (text) or, when `result` is declared, as `<step>.result.<field>`.
 * `arguments` are the only data sent beside the fixed goal; the limits are ceilings, not a total cost.
 */
export type AgentAsk = { step: string; goal: string; arguments: [string, string][]; tools: string[]; maxTurns: number; result: [string, string][] | null; maxOutputTokens: number; timeoutS: number }

const AGENT_NATIVE_TOOLS = new Set(["read", "grep", "glob", "fetch", "write", "edit", "bash"])
const AGENT_OUTSIDE_NATIVE_TOOLS = new Set(["fetch", "write", "edit", "bash"])
const AGENT_WORKFLOW_TOOL = /^workflow:[A-Za-z0-9_-]{1,200}$/
const AGENT_MCP_TOOL = /^mcp:([a-z0-9_-]+)\/(.+)$/s
const MAX_AGENT_TOOLS = 16
const MAX_AGENT_TURNS = 40

/**
 * Whether a listed agent tool can act outside the run: the native tools that write, run commands or reach the
 * network, and every workflow tool, whose own steps decide what it touches.
 */
export const agentToolActsOutside = (tool: string) => AGENT_OUTSIDE_NATIVE_TOOLS.has(tool) || tool.startsWith("workflow:") || AGENT_MCP_TOOL.test(tool)

/** A tool a step lists as the owner reads it: « tool (server) » for one of an MCP server. */
export const agentToolWords = (tool: string) => {
  const mcp = AGENT_MCP_TOOL.exec(tool)
  return mcp ? `${mcp[2]} (${mcp[1]})` : tool
}
export type DecisionSpec = { step: string; model: string; defaultModel: boolean; question: string; arguments: [string, string][]; branches: string[] }
export type TransformAsk = { step: string; program: string; arguments: [string, string][]; result: [string, string][]; limits: { cpu_ms: number; memory_bytes: number; output_bytes: number } }
const TRANSFORM_NAME = /^[a-z_][a-z0-9_]{0,31}$/
const TRANSFORM_DEFAULTS = { cpu_ms: 1000, memory_bytes: 67_108_864, output_bytes: 1_048_576 }
const TRANSFORM_BOUNDS = { cpu_ms: [1, 10_000], memory_bytes: [1, 268_435_456], output_bytes: [1, 8_388_608] } as const

export function transformAsk(step: unknown): TransformAsk | null {
  if (!isObject(step) || typeof step.id !== "string" || !step.id) return null
  const transform = objectValue(step.transform)
  if (!transform || typeof transform.program !== "string" || !transform.program.trim() || new TextEncoder().encode(transform.program).length > 65_536
    || !isObject(transform.arguments) || !isObject(transform.result) || Object.keys(transform.result).length === 0
    || Object.keys(transform).some((key) => !["program", "arguments", "result", "limits"].includes(key))) return null
  if (Object.entries(transform.arguments).some(([name, expression]) => !TRANSFORM_NAME.test(name) || typeof expression !== "string" || !expression.trim())) return null
  const result: [string, string][] = []
  for (const [name, field] of Object.entries(transform.result)) {
    const text = TRANSFORM_NAME.test(name) ? resultFieldText(field) : null
    if (text === null) return null
    result.push([name, text])
  }
  const rawLimits = transform.limits === undefined ? {} : objectValue(transform.limits)
  if (!rawLimits || Object.keys(rawLimits).some((key) => !(key in TRANSFORM_DEFAULTS))) return null
  const limits = { ...TRANSFORM_DEFAULTS }
  for (const key of Object.keys(TRANSFORM_DEFAULTS) as (keyof typeof TRANSFORM_DEFAULTS)[]) {
    const value = rawLimits[key], [min, max] = TRANSFORM_BOUNDS[key]
    if (value !== undefined && (!Number.isSafeInteger(value) || (value as number) < min || (value as number) > max)) return null
    if (value !== undefined) limits[key] = value as number
  }
  return { step: step.id, program: transform.program, arguments: Object.entries(transform.arguments).map(([name, expression]) => [name, expression as string]), result, limits }
}

export function transformAsks(definition: string): { asks: TransformAsk[] } | null {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed) || !Array.isArray(parsed.steps)) return null
  const asks: TransformAsk[] = []
  for (const step of allSteps(parsed.steps)) {
    if (!isObject(step) || !("transform" in step)) continue
    const ask = transformAsk(step)
    if (!ask) return null
    asks.push(ask)
  }
  return { asks }
}

/** A run's failure cause may say after its code what did not fit. */
export const causeCode = (cause: string | undefined) => cause?.split(": ")[0]
export const failureDetail = (code: string | undefined, cause: string | undefined) => (code && cause?.startsWith(`${code}: `) ? ` : ${cause.slice(code.length + 2)}` : "")

export function stepFailureWords(code: string | undefined) {
  if (code === "agent_turn_limit") return "Limite de tours atteinte sans réponse finale"
  if (code === "agent_output_limit") return "Limite de jetons de sortie atteinte"
  if (code === "agent_result_mismatch") return "Réponse non conforme au schéma déclaré"
  if (code === "effect_unknown") return "Effet de l’appel inconnu ; aucun nouvel essai automatique"
  const words: Record<string, string> = { tool_text_too_long: "Texte de l’outil plus long que la limite de l’étape", tool_text_missing: "L’outil a répondu sans texte", transform_time_limit: "Limite de temps de calcul dépassée", transform_memory_limit: "Limite de mémoire dépassée", transform_output_limit: "Limite de taille du résultat dépassée", transform_error: "Erreur du programme dans le bac à sable", transform_invalid_task: "Requête refusée par le worker", transform_worker_crashed: "Le worker N1 s’est arrêté sans réponse", transform_unavailable: "Worker N1 indisponible", transform_result_invalid: "Résultat non conforme au schéma déclaré", task_not_found: "Tâche introuvable", task_ambiguous: "Plusieurs tâches correspondent", task_transition_refused: "Transition refusée par le tableau", task_revision_changed: "La tâche a changé depuis sa lecture", choose_too_many: "La liste dépasse 20 éléments : rien n’a été demandé", choose_no_title: "Un élément de la liste n’a pas de titre : rien n’a été demandé", choose_too_large: "La liste est trop volumineuse : rien n’a été demandé", choose_unshowable: "Un élément de la liste ne peut pas être affiché en entier (texte trop long ou lien invalide) : rien n’a été demandé" }
  return code ? words[code] ?? code : "Échec de l’étape"
}
/** The historical name kept for the first callers of the failure vocabulary. */
export const transformFailureWords = stepFailureWords

/** An `agent` step as what it asks, or null when it is not in the shape the engine runs: known unique tools, 1 to 20 turns, a closed object result if any. */
export function agentAsk(step: unknown): AgentAsk | null {
  if (!isObject(step) || typeof step.id !== "string") return null
  const agent = step.agent
  if (!isObject(agent) || typeof agent.goal !== "string" || !agent.goal.trim() || !isObject(agent.arguments)
    || Object.values(agent.arguments).some((v) => typeof v !== "string") || !Array.isArray(agent.tools) || agent.tools.length > MAX_AGENT_TOOLS
    || !agent.tools.every((tool): tool is string => typeof tool === "string" && (AGENT_NATIVE_TOOLS.has(tool) || AGENT_WORKFLOW_TOOL.test(tool) || AGENT_MCP_TOOL.test(tool)))
    || new Set(agent.tools).size !== agent.tools.length
    || !Number.isSafeInteger(agent.max_turns) || (agent.max_turns as number) < 1 || (agent.max_turns as number) > MAX_AGENT_TURNS
    || !Number.isSafeInteger(agent.max_output_tokens) || (agent.max_output_tokens as number) < 1
    || !Number.isSafeInteger(agent.timeout_s) || (agent.timeout_s as number) < 1) return null
  let result: [string, string][] | null = null
  if (agent.result !== undefined) {
    const shape = readResultField(agent.result, 0)
    if (!shape || shape.kind !== "object") return null
    result = shape.properties.map(({ name, shape: field, optional }) => [name, `${formatResultShape(field)}${optional ? ", facultatif" : ""}`])
  }
  return { step: step.id, goal: agent.goal, arguments: Object.entries(agent.arguments).map(([k, v]) => [k, v as string]),
    tools: agent.tools as string[], maxTurns: agent.max_turns as number, result,
    maxOutputTokens: agent.max_output_tokens as number, timeoutS: agent.timeout_s as number }
}

/** Every step of a definition's blocks, at any depth, each before the steps its branches hold. */
export function allSteps(steps: unknown, found: unknown[] = []): unknown[] {
  for (const step of Array.isArray(steps) ? steps : []) {
    found.push(step)
    if (!isObject(step)) continue
    const decide = isObject(step.decide) ? step.decide : undefined
    const ask = isObject(step.ask) ? step.ask : undefined
    const find = isObject(step.find_tasks) ? step.find_tasks : undefined
    const loop = isObject(step.loop) ? step.loop : undefined
    for (const arm of [step.then, step.else, ...Object.values(isObject(decide?.answers) ? decide.answers : {}),
      ...Object.values(isObject(ask?.on_answer) ? ask.on_answer : {}), ask?.on_refused, loop?.do, find?.none, find?.one, find?.several]) allSteps(arm, found)
  }
  return found
}

/** One workflow `ask` step: the context expression shown to the owner and the options the card offers. */
/** One `seen` step: its workflow set, whether it checks or adds the key, and the key expression. */
export type SeenStepSpec = { step: string; set: string; mode: "check" | "add"; key: string }
const SEEN_SET = /^[a-z0-9_]{1,32}$/

/** A `seen` step as the engine validates it, or null when the step does not carry that shape. */
export function seenStep(step: unknown): SeenStepSpec | null {
  if (!isObject(step) || typeof step.id !== "string" || !step.id || !("seen" in step)) return null
  const seen = objectValue(step.seen)
  if (!seen || Object.keys(seen).some((key) => !["set", "key", "mode"].includes(key))) return null
  if (typeof seen.set !== "string" || !SEEN_SET.test(seen.set) || typeof seen.key !== "string" || !seen.key.trim()
    || (seen.mode !== "check" && seen.mode !== "add")) return null
  return { step: step.id, set: seen.set, mode: seen.mode, key: seen.key }
}

/** Every `seen` step of a definition at any depth; null when the text is not a definition or a seen step is malformed. */
export function seenSteps(definition: string): { steps: SeenStepSpec[] } | null {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed) || !Array.isArray(parsed.steps)) return null
  const steps: SeenStepSpec[] = []
  for (const step of allSteps(parsed.steps)) {
    if (!isObject(step) || !("seen" in step)) continue
    const spec = seenStep(step)
    if (!spec) return null
    steps.push(spec)
  }
  return { steps }
}

export type AskStepSpec = { step: string; context: string; options: string[]; /** The list he picks one item of, in place of options. */ from?: string; urgent: boolean }

/**
 * The workflow's `ask` steps at any depth; null when the text is not a definition or an ask step is not in the
 * shape the engine runs, so the page cannot say what it would ask the owner.
 */
export function askSteps(definition: string): { asks: AskStepSpec[] } | null {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed) || !Array.isArray(parsed.steps)) return null
  const asks: AskStepSpec[] = []
  for (const step of allSteps(parsed.steps)) {
    if (!isObject(step) || !("ask" in step)) continue
    const ask = step.ask
    if (isObject(ask) && "choose" in ask) {
      const choose = ask.choose
      if (typeof step.id !== "string" || !step.id || typeof ask.context !== "string" || "options" in ask
        || !isObject(choose) || typeof choose.from !== "string" || typeof choose.title !== "string"
        || !isObject(ask.on_answer) || !Array.isArray(ask.on_answer.chosen) || !Array.isArray(ask.on_refused)) return null
      asks.push({ step: step.id, context: ask.context, options: [], from: choose.from, urgent: ask.urgent === true })
      continue
    }
    if (!isObject(ask) || typeof step.id !== "string" || !step.id || typeof ask.context !== "string"
      || !Array.isArray(ask.options) || ask.options.length < 1 || ask.options.length > 4
      || !ask.options.every((option): option is string => typeof option === "string" && option.trim().length > 0)
      || new Set(ask.options).size !== ask.options.length || ask.options.includes("refuse")
      || !isObject(ask.on_answer) || !Array.isArray(ask.on_refused)) return null
    const options = ask.options as string[]
    if (options.some((option) => !(option in (ask.on_answer as Record<string, unknown>)))) return null
    asks.push({ step: step.id, context: ask.context, options, urgent: ask.urgent === true })
  }
  return { asks }
}

/**
 * The persona and `agent` steps of a definition, branches included; null when the text is not a definition or an agent
 * step is not in the shape the engine runs, so the page cannot say what it would ask.
 */
export function agentAsks(definition: string): { persona?: string; asks: AgentAsk[] } | null {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed)) return null
  const asks: AgentAsk[] = []
  for (const step of allSteps(parsed.steps)) {
    if (!isObject(step) || !("agent" in step)) continue
    const ask = agentAsk(step)
    if (!ask) return null
    asks.push(ask)
  }
  return { persona: str(parsed.persona), asks }
}

export type TaskWaitCreation = { step: string; creation: Record<string, unknown> }
export type TaskWaitFind = { step: string; find: Record<string, unknown>; findTasks: boolean }
export type TaskAutoStart = { step: string; persona: string }
export type TaskResultRequest = { step: string }
export type TaskWaits = { creations: TaskWaitCreation[]; finds: TaskWaitFind[]; autoStarts: TaskAutoStart[]; resultRequests: TaskResultRequest[] }

const TASK_FIND_CRITERIA = ["category", "assignee", "state", "waiting_for"] as const
const hasFindCriteria = (find: Record<string, unknown>) => TASK_FIND_CRITERIA.some((key) => key in find)

/**
 * The waiting task creations, automatic-start task creations, Telegram result requests and task searches of a
 * definition, branches included: a `task.create` carrying `waiting_for`, a `task.create` carrying `start: "auto"` with
 * its persona assignee, a `task.create` carrying `send_result: "telegram"`, and a `task.find` or `find_tasks` carrying
 * criteria, each with its step id. Null when the text is not a definition object with a steps list.
 */
export function taskWaits(definition: string): TaskWaits | null {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed) || !Array.isArray(parsed.steps)) return null
  const creations: TaskWaitCreation[] = []
  const finds: TaskWaitFind[] = []
  const autoStarts: TaskAutoStart[] = []
  const resultRequests: TaskResultRequest[] = []
  for (const step of allSteps(parsed.steps)) {
    if (!isObject(step) || typeof step.id !== "string" || !step.id) continue
    const task = isObject(step.task) ? step.task : undefined
    const creation = isObject(task?.create) ? task.create : undefined
    if (creation && isObject(creation.waiting_for) && Object.keys(creation.waiting_for).length > 0
      && Object.values(creation.waiting_for).every((expression) => typeof expression === "string")) {
      creations.push({ step: step.id, creation })
    }
    if (creation && creation.start === "auto" && typeof creation.assignee === "string" && creation.assignee.startsWith("persona:")) {
      const persona = creation.assignee.slice("persona:".length)
      if (persona) autoStarts.push({ step: step.id, persona })
    }
    if (creation && creation.send_result === "telegram") resultRequests.push({ step: step.id })
    const find = task && isObject(task.find) && hasFindCriteria(task.find) ? task.find : undefined
    if (find) finds.push({ step: step.id, find, findTasks: false })
    const findTasks = isObject(step.find_tasks) && hasFindCriteria(step.find_tasks) ? step.find_tasks : undefined
    if (findTasks) finds.push({ step: step.id, find: findTasks, findTasks: true })
  }
  return { creations, finds, autoStarts, resultRequests }
}

const DEFAULT_DECISION_MODEL = "omniroute/openrouter/typesafe/jev-1.14"
const DECISION_BRANCH = /^[a-z][a-z0-9_]*$/

/** All decision nodes, including nested branches; null means the approval cannot explain them safely. */
export function decisions(definition: string): DecisionSpec[] | null {
  let parsed: unknown
  try { parsed = JSON.parse(definition) } catch { return null }
  if (!isObject(parsed) || !Array.isArray(parsed.steps)) return null
  const fillDefaults = (block: unknown) => {
    if (!Array.isArray(block)) return
    for (const raw of block) {
      if (!isObject(raw)) continue
      const decide = objectValue(raw.decide)
      const arms = [raw.then, raw.else, ...Object.values(decide?.answers ?? {}), ...Object.values(objectValue(raw.ask)?.on_answer ?? {}), objectValue(raw.ask)?.on_refused,
        objectValue(raw.loop)?.do, objectValue(raw.find_tasks)?.none, objectValue(raw.find_tasks)?.one, objectValue(raw.find_tasks)?.several]
      for (const arm of arms) fillDefaults(arm)
    }
  }
  fillDefaults(parsed.steps)
  const found: DecisionSpec[] = []
  let malformed = false
  const visit = (block: unknown) => {
    if (!Array.isArray(block)) return
    for (const raw of block) {
      if (!isObject(raw)) { malformed = true; continue }
      const decide = isObject(raw.decide) ? raw.decide : undefined
      if ("decide" in raw) {
        const answers = decide && isObject(decide.answers) ? decide.answers : undefined
        const question = decide?.question
        const model = raw.model === undefined ? DEFAULT_DECISION_MODEL : raw.model
        const args = decide?.arguments
        const branches = answers ? Object.keys(answers) : []
        const validArguments = (args === undefined || isObject(args)) && Object.entries(objectValue(args) ?? {}).every(([name, expression]) => /^[a-z][a-z0-9_]{0,31}$/.test(name)
          && typeof expression === "string" && expression.trim().length > 0)
        if (!decide || typeof raw.id !== "string" || !raw.id || typeof question !== "string" || !question.trim()
          || typeof model !== "string" || !model.trim() || !answers || branches.length < 2
          || !branches.includes("unsure") || branches.some((name) => !DECISION_BRANCH.test(name)) || !validArguments) malformed = true
        else found.push({ step: raw.id, model, defaultModel: model === DEFAULT_DECISION_MODEL, question, arguments: Object.entries(objectValue(args) ?? {}).map(([name, expression]) => [name, expression as string]), branches })
      }
      const arms = [raw.then, raw.else, ...Object.values(decide?.answers ?? {}), ...Object.values(objectValue(raw.ask)?.on_answer ?? {}), objectValue(raw.ask)?.on_refused,
        objectValue(raw.loop)?.do, objectValue(raw.find_tasks)?.none, objectValue(raw.find_tasks)?.one, objectValue(raw.find_tasks)?.several]
      for (const arm of arms) if (arm !== undefined) visit(arm)
    }
  }
  visit(parsed.steps)
  return malformed ? null : found
}

/** One event payload field of a source definition, in the result-shape formatter's words. */
export type SourceField = { name: string; text: string; optional: boolean }

/** A source definition as a change card shows it, parsed from the definition JSON. */
export type SourceDefinition = {
  id: string
  description: string
  url: string
  schedule: string
  program: string
  eventKind: string
  idField: string
  fields: SourceField[]
}

/** The canonical origin of a source fetch URL, or null when it breaks the broker's URL rules. */
function sourceOrigin(raw: string): string | null {
  if (!raw || raw.length > 2048 || /[\s\u0000-\u001f\u007f]/.test(raw) || raw.includes("#")) return null
  let url: URL
  try { url = new URL(raw) } catch { return null }
  if (url.protocol !== "https:" || !url.hostname || url.username || url.password) return null
  return `https://${url.hostname}${url.port ? `:${url.port}` : ""}`
}

/** The source a change card would install, or null when its definition is outside the source shape. */
export function sourceCard(change: CardChange): SourceDefinition | null {
  if (change.target_kind !== "source") return null
  let parsed: unknown
  try { parsed = JSON.parse(change.definition) } catch { return null }
  if (!isObject(parsed) || parsed.kind !== "source" || typeof parsed.id !== "string" || !parsed.id.trim()) return null
  if (typeof parsed.description !== "string" || !parsed.description.trim()) return null
  const fetch = isObject(parsed.fetch) ? parsed.fetch : undefined
  const url = fetch && typeof fetch.url === "string" ? fetch.url : undefined
  if (!url || !sourceOrigin(url)) return null
  const schedule = isObject(parsed.schedule) ? parsed.schedule : undefined
  if (!schedule || typeof schedule.expression !== "string" || typeof schedule.timezone !== "string") return null
  if (typeof parsed.program !== "string" || !parsed.program.trim()) return null
  const event = isObject(parsed.event) ? parsed.event : undefined
  if (!event || typeof event.id_field !== "string" || !isObject(event.payload)) return null
  const shape = readResultField(event.payload, 0)
  if (!shape || shape.kind !== "object") return null
  const fields = shape.properties.map(({ name, shape: child, optional }) => ({ name, text: formatResultShape(child), optional }))
  const id = shape.properties.find((field) => field.name === event.id_field)
  if (!id || id.optional || id.shape.kind !== "primitive" || id.shape.type !== "string") return null
  return {
    id: parsed.id, description: parsed.description, url,
    schedule: change.schedule ?? `${schedule.expression} (${schedule.timezone})`,
    program: parsed.program, eventKind: `source.${parsed.id}@1`, idField: event.id_field, fields,
  }
}

/** Whether a source change card's rights ask for exactly the origin its fetch URL names (and drop the base's). */
export function sourceRightsCheck(c: EngineCard): { kind: "ok" } | { kind: "mismatch"; why: string } {
  const change = c.change
  const source = change ? sourceCard(change) : null
  if (!change || !source) return { kind: "mismatch", why: "la définition de la source est illisible" }
  const delta = change.rights_delta
  if (!delta) return { kind: "mismatch", why: "droits demandés inconnus" }
  const now = `net:${sourceOrigin(source.url)}`
  let before: string | undefined
  if (change.base_version !== undefined) {
    if (!change.base_definition) return { kind: "mismatch", why: "la version précédente n’est pas fournie" }
    let base: unknown
    try { base = JSON.parse(change.base_definition) } catch { return { kind: "mismatch", why: "la version précédente est illisible" } }
    if (!isObject(base) || !isObject(base.fetch) || typeof base.fetch.url !== "string") return { kind: "mismatch", why: "la version précédente est illisible" }
    const origin = sourceOrigin(base.fetch.url)
    if (!origin) return { kind: "mismatch", why: "l’URL de la version précédente est illisible" }
    before = `net:${origin}`
  }
  const expectedAdded = before === now ? [] : [now]
  const expectedRemoved = before !== undefined && before !== now ? [before] : []
  const same = (a: string[], b: string[]) => a.length === b.length && a.every((value, i) => value === b[i])
  if (!same(delta.added, expectedAdded) || !same(delta.removed, expectedRemoved)) {
    return { kind: "mismatch", why: `les droits (ajout ${delta.added.join(", ") || "aucun"}, retrait ${delta.removed.join(", ") || "aucun"}) ne correspondent pas à l’accès réseau de la source (${now})` }
  }
  const bound = isObject(c.request) && isObject(c.request.rights_delta) ? c.request.rights_delta : undefined
  if (!bound || JSON.stringify(bound.added) !== JSON.stringify(delta.added) || JSON.stringify(bound.removed) !== JSON.stringify(delta.removed)) {
    return { kind: "mismatch", why: "la demande liée à la carte ne porte pas les mêmes droits" }
  }
  return { kind: "ok" }
}

/** The right one MCP call asks for, as the card's `rights_delta` writes it. */
export const mcpRight = (call: Pick<McpCall, "server" | "name">) => `mcp:${call.server}/${call.name}`

/**
 * What the rights a change card asks for are, checked against the definition it shows: `none`, exactly the calls
 * of its tool steps (`tools`), or `mismatch` with the reason. Anything but these exact `mcp:<server>/<tool>` and `native:<tool>` rights,
 * in the engine's sorted and distinct form, the same in the bound request, is a mismatch the page cannot approve.
 */
export type RightsCheck = { kind: "none" } | { kind: "tools"; persona: string; calls: McpCall[]; texts: TextCall[]; removed: string[] } | { kind: "mismatch"; why: string }
const sortedRights = (read: { calls: McpCall[]; texts: TextCall[] }) => [...new Set([...read.calls.map(mcpRight), ...read.texts.map(textRight)])].sort()
const sameList = (a: string[], b: string[]) => a.length === b.length && a.every((value, i) => value === b[i])
const sortedExecute = (contract: CallableContract | undefined) => (contract?.allow ?? []).map(executeRight).sort()

export function rightsCheck(c: EngineCard): RightsCheck {
  const delta = c.change?.rights_delta
  if (!c.change || !delta) return { kind: "mismatch", why: "droits demandés inconnus" }
  const read = mcpCalls(c.change.definition)
  if (!read) return { kind: "mismatch", why: "la définition affichée est illisible ou un appel d’outil est mal formé" }
  const proposed = callableContract(c.change.definition)
  if (proposed === null) return { kind: "mismatch", why: "le contrat d’outil de la définition affichée est illisible" }
  const strange = [...delta.added, ...delta.removed].filter((right) => !MCP_RIGHT.test(right) && !isNativeRight(right) && !isExecuteRight(right))
  if (strange.length) return { kind: "mismatch", why: `droit non reconnu : ${strange.join(", ")}` }
  const after = sortedRights(read)
  let before: string[] = []
  let baseContract: CallableContract | undefined
  if (c.change.base_version !== undefined) {
    if (!c.change.base_definition) return { kind: "mismatch", why: "la version précédente n’est pas fournie : les droits retirés ne peuvent pas être vérifiés" }
    const previous = mcpCalls(c.change.base_definition)
    if (!previous) return { kind: "mismatch", why: "la version précédente est illisible ou un appel d’outil y est mal formé" }
    before = sortedRights(previous)
    const parsed = callableContract(c.change.base_definition)
    if (parsed === null) return { kind: "mismatch", why: "la version précédente est illisible ou son contrat d’outil est mal formé" }
    baseContract = parsed
  }
  const mcpAdded = after.filter((right) => !before.includes(right))
  const mcpRemoved = before.filter((right) => !after.includes(right))
  const afterExecute = sortedExecute(proposed)
  const beforeExecute = sortedExecute(baseContract)
  const executeAdded = afterExecute.filter((right) => !beforeExecute.includes(right))
  const executeRemoved = beforeExecute.filter((right) => !afterExecute.includes(right))
  const expectedAdded = [...mcpAdded, ...executeAdded].sort()
  const expectedRemoved = [...mcpRemoved, ...executeRemoved].sort()
  if (!sameList(delta.added, expectedAdded) || !sameList(delta.removed, expectedRemoved)) {
    return { kind: "mismatch", why: `les droits (ajout ${delta.added.join(", ") || "aucun"}, retrait ${delta.removed.join(", ") || "aucun"}) ne correspondent pas aux appels et aux personas autorisés de la définition (${[...after, ...afterExecute].sort().join(", ") || "aucun"}${c.change.base_version !== undefined ? ` ; version précédente ${[...before, ...beforeExecute].sort().join(", ") || "aucun"}` : ""})` }
  }
  if (!mcpAdded.length && !mcpRemoved.length) return { kind: "none" }
  // The binding hashes the request: it must ask for exactly what the card shows.
  const bound = isObject(c.request) && isObject(c.request.rights_delta) ? c.request.rights_delta : undefined
  if (!bound || JSON.stringify(bound.added) !== JSON.stringify(delta.added) || JSON.stringify(bound.removed) !== JSON.stringify(delta.removed)) {
    return { kind: "mismatch", why: "la demande liée à la carte ne porte pas les mêmes droits" }
  }
  if (!read.persona) return { kind: "mismatch", why: "le persona du workflow n’est pas indiqué" }
  return { kind: "tools", persona: read.persona, calls: read.calls, texts: read.texts, removed: mcpRemoved }
}

/** Whether a callable contract's execute rights on `c` match `allow` and its base version. */
export type CallableCheck = { kind: "ok" } | { kind: "mismatch"; why: string }
export function callableCheck(c: EngineCard): CallableCheck {
  const change = c.change
  if (!change || change.target_kind !== "workflow") return { kind: "ok" }
  const delta = change.rights_delta
  if (!delta) return { kind: "mismatch", why: "droits demandés inconnus" }
  const proposed = callableContract(change.definition)
  if (proposed === null) return { kind: "mismatch", why: "le contrat d’outil de la définition affichée est illisible" }
  let base: CallableContract | undefined
  if (change.base_version !== undefined) {
    if (!change.base_definition) return { kind: "mismatch", why: "la version précédente n’est pas fournie : les droits d’exécution retirés ne peuvent pas être vérifiés" }
    const parsed = callableContract(change.base_definition)
    if (parsed === null) return { kind: "mismatch", why: "la version précédente est illisible ou son contrat d’outil est mal formé" }
    base = parsed
  }
  const actualExecute = [...delta.added, ...delta.removed].filter(isExecuteRight)
  if (proposed === undefined && base === undefined && !actualExecute.length) return { kind: "ok" }
  const after = sortedExecute(proposed)
  const before = sortedExecute(base)
  const expectedAdded = after.filter((right) => !before.includes(right))
  const expectedRemoved = before.filter((right) => !after.includes(right))
  const actualAdded = delta.added.filter(isExecuteRight).sort()
  const actualRemoved = delta.removed.filter(isExecuteRight).sort()
  if (!sameList(actualAdded, expectedAdded) || !sameList(actualRemoved, expectedRemoved)) {
    return { kind: "mismatch", why: `les droits d’exécution (ajout ${actualAdded.join(", ") || "aucun"}, retrait ${actualRemoved.join(", ") || "aucun"}) ne correspondent pas aux personas autorisés (${after.join(", ") || "aucun"}${base ? ` ; version précédente ${before.join(", ") || "aucun"}` : ""})` }
  }
  const bound = isObject(c.request) && isObject(c.request.rights_delta) ? c.request.rights_delta : undefined
  if (!bound || JSON.stringify(bound.added) !== JSON.stringify(delta.added) || JSON.stringify(bound.removed) !== JSON.stringify(delta.removed)) {
    return { kind: "mismatch", why: "la demande liée à la carte ne porte pas les mêmes droits" }
  }
  return { kind: "ok" }
}

/**
 * Whether the page may offer Activer on `c`: a pending change card for a new workflow, with the server's rendering of
 * the exact version, a 64-digit binding, the approve option, either no rights asked or exactly the calls its
 * tool steps declare ([rightsCheck]), and every agent step readable so the card shows what it asks ([agentsReadable]).
 */
export const activatable = (c: EngineCard) => {
  if (c.state !== "pending" || c.subject.kind !== "change" || c.change === undefined || !c.options.includes("approve") || !/^[0-9a-f]{64}$/.test(c.binding)) return false
  if (c.change.target_kind === "source") return sourceCard(c.change) !== null && sourceRightsCheck(c).kind === "ok"
  return c.change.target_kind === "workflow"
    && ["none", "tools"].includes(rightsCheck(c).kind) && callableCheck(c).kind === "ok" && agentsReadable(c) && decisions(c.change.definition) !== null && transformAsks(c.change.definition) !== null && askSteps(c.change.definition) !== null && taskWaits(c.change.definition) !== null && seenSteps(c.change.definition) !== null && clockAt(c.change.definition) !== null && cronSchedule(c.change.definition) !== null && ownerDoneBinding(c.change.definition) !== null
}

/** Whether the page can show every `agent` step `c` would activate: each readable, under a named persona. */
export function agentsReadable(c: EngineCard) {
  const read = c.change && agentAsks(c.change.definition)
  return !!read && (read.asks.length === 0 || !!read.persona)
}

/** Whether the owner can finish `t` from this page: a task to do or blocked (the server refuses any other state). */
export const finishable = (t: EngineTask) => t.state === "todo" || t.state === "blocked"

/** A terminal task state: done, failure or cancelled. */
export const closed = (t: EngineTask) => t.state === "done" || t.state === "failure" || t.state === "cancelled"

export type KindRef = { kind: string; version: number }
export type WorkflowItem = {
  id: string
  state: string
  mode: string
  persona?: string
  active_version?: number
  subscriptions: KindRef[]
  sentence?: string
  failure_streak: number
  /** Its one clock instant, for a workflow subscribed to `clock.once@1`. */
  clock?: ClockWake
  /** Its recurring schedule, for a workflow subscribed to `clock.cron@1`. */
  cron?: CronWake
  /** Its one task, for a workflow subscribed to `kanban.owner_done@1`. */
  owner_done?: OwnerDoneWake
}
/**
 * The task whose completion by the owner starts a workflow once, at the revision it had before. `pending`: still an
 * ordinary task to do at that revision. `stale`: it changed without starting the workflow, which never will.
 * `started`: its one run exists.
 */
export type OwnerDoneWake = { task_id: string; revision: number; state: string; run_id?: string; run_state?: string }
export const OWNER_DONE_KIND = "kanban.owner_done@1"
/**
 * When a clock workflow runs and where that stands. `at` is the instant as the approved version writes it, offset
 * included. `due`: the instant has passed and no run exists yet (the host catches up, or the workflow or its persona
 * is paused or disabled and it waits). `started`: its one run exists.
 */
export type ClockWake = { at: string; state: string; run_id?: string; run_state?: string }
export const CLOCK_KIND = "clock.once@1"
/**
 * A recurring schedule and where it stands. `expression` is the five fields as the server reads them, `schedule` its
 * plain-French reading, `next` the next occurrence and `last` the last one admitted (UTC, to the second). `due`: some
 * occurrences wait (`waiting`) because the workflow is disabled or its persona paused; `scheduled`: none does.
 * `catch_up` is `once`, `all` or `skip`.
 */
export type CronWake = {
  expression: string; timezone: string; catch_up: string; schedule: string; next?: string; state: string; waiting: number
  last?: string; last_run_id?: string; last_run_state?: string
}
export const CRON_KIND = "clock.cron@1"
export type GraphNode = { id: string; kind: string; label: string }
export type GraphEdge = { from: string; to: string; label?: string }
/** One set of a workflow's cross-run memory: its key count and last key added. */
export type SeenSet = { set: string; count: number; last_key: string }
export type WorkflowDetail = WorkflowItem & {
  /** Why it cannot run as it is: an extension it calls no longer fits. */
  problem?: string
  definition_hash?: string
  graph?: { nodes: GraphNode[]; edges: GraphEdge[] }
  outputs: { name: string; type: string }[]
  seen?: SeenSet[]
}
export type WorkflowDefinition = { definition: Record<string, unknown>; persona: string; version: number }
export type RunItem = {
  id: string
  workflow_id: string
  definition_version?: number
  state: string
  event_kind?: string
  occurred_at?: string
  finished_at?: string
  /** `cancelled_by_owner` from the moment the owner asks to cancel the run. */
  failure_cause?: string
  /** The owner started it before its hour. */
  by_hand?: boolean
  /** Asked to stop and not ended yet. */
  cancel_requested?: boolean
  stalled?: boolean
  /** When the retention setting erased the detail of this run; its results are gone, not absent. */
  detail_erased_at?: string
}
export type RunDetail = RunItem & {
  /** The step this run was refused at because the owner had withdrawn the right it needed. */
  right_withdrawn?: string
  path: { node_id: string; iteration: number; duration_ms?: number; usage?: { input_tokens?: number; output_tokens?: number }; decision?: string; failure?: string; /** The list this question had to choose from was empty: it was never asked. */ nothing_found?: boolean }[]
  truncated: boolean
  outputs: { name: string; value: unknown; triggering_time: string; provenance: string }[]
  effects: { node_id: string; iteration: number; attempt: number; class: string; state: string
    /** The step kept only the beginning of the tool's text, as its definition says. */
    text_truncated?: boolean
    /** The `fetch` rule that would let a refused address be read. */
    needed_rule?: string }[]
}

/** One resource, or null for 404 not_found. */
async function getOne(path: string, signal?: AbortSignal): Promise<Record<string, unknown> | null> {
  let response: Response
  try {
    response = await fetch(path, { credentials: "same-origin", headers: { accept: "application/json" }, signal,
      ...(signal ? { cache: "no-store" as const } : {}) })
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
    id: v.id, state: v.state, mode: str(v.mode) ?? "", persona: str(v.persona), active_version: num(v.active_version),
    subscriptions: objects(v.subscriptions).map((s) => ({ kind: str(s.kind) ?? "", version: num(s.version) ?? 0 })),
    sentence: str(v.sentence), failure_streak: num(v.failure_streak) ?? 0,
    clock: isObject(v.clock) && typeof v.clock.at === "string" && typeof v.clock.state === "string"
      ? { at: v.clock.at, state: v.clock.state, run_id: str(v.clock.run_id), run_state: str(v.clock.run_state) } : undefined,
    cron: isObject(v.cron) && typeof v.cron.expression === "string" && typeof v.cron.timezone === "string" && typeof v.cron.schedule === "string" && typeof v.cron.state === "string"
      ? { expression: v.cron.expression, timezone: v.cron.timezone, catch_up: str(v.cron.catch_up) ?? "once", schedule: v.cron.schedule, next: str(v.cron.next), state: v.cron.state,
        waiting: num(v.cron.waiting) ?? 0, last: str(v.cron.last), last_run_id: str(v.cron.last_run_id), last_run_state: str(v.cron.last_run_state) } : undefined,
    owner_done: isObject(v.owner_done) && typeof v.owner_done.task_id === "string" && Number.isSafeInteger(v.owner_done.revision) && typeof v.owner_done.state === "string"
      ? { task_id: v.owner_done.task_id, revision: v.owner_done.revision as number, state: v.owner_done.state, run_id: str(v.owner_done.run_id), run_state: str(v.owner_done.run_state) } : undefined,
  }
}

function workflowDetail(v: Record<string, unknown>): WorkflowDetail | null {
  const item = workflowItem(v)
  if (!item) return null
  const graph = isObject(v.graph) ? {
    nodes: objects(v.graph.nodes).map((n) => ({ id: str(n.id) ?? "", kind: str(n.kind) ?? "", label: str(n.label) ?? "" })),
    edges: objects(v.graph.edges).map((e) => ({ from: str(e.from) ?? "", to: str(e.to) ?? "", label: str(e.label) })),
  } : undefined
  return { ...item, problem: str(v.problem), definition_hash: str(v.definition_hash), graph, outputs: objects(v.outputs).map((o) => ({ name: str(o.name) ?? "", type: str(o.type) ?? "" })),
    seen: objects(v.seen).map((s) => ({ set: str(s.set) ?? "", count: num(s.count) ?? 0, last_key: str(s.last_key) ?? "" })) }
}

function runItem(v: unknown): RunItem | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.state !== "string") return null
  return {
    id: v.id, workflow_id: str(v.workflow_id) ?? "", definition_version: num(v.definition_version), state: v.state,
    event_kind: str(v.event_kind), occurred_at: str(v.occurred_at), finished_at: str(v.finished_at), failure_cause: str(v.failure_cause), by_hand: v.by_hand === true || undefined,
    cancel_requested: v.cancel_requested === true || undefined, stalled: v.stalled === true ? true : undefined, detail_erased_at: str(v.detail_erased_at),
  }
}

function runDetail(v: Record<string, unknown>): RunDetail | null {
  const item = runItem(v)
  if (!item) return null
  return {
    ...item,
    path: objects(v.path).map((s) => ({ node_id: str(s.node_id) ?? "", iteration: num(s.iteration) ?? 0, duration_ms: num(s.duration_ms),
      usage: isObject(s.usage) ? {
        input_tokens: typeof s.usage.input_tokens === "number" && Number.isFinite(s.usage.input_tokens) ? s.usage.input_tokens : undefined,
        output_tokens: typeof s.usage.output_tokens === "number" && Number.isFinite(s.usage.output_tokens) ? s.usage.output_tokens : undefined,
      } : undefined,
      decision: str(s.decision), failure: str(s.failure), nothing_found: s.nothing_found === true || undefined })),
    truncated: v.truncated === true, right_withdrawn: str(v.right_withdrawn),
    outputs: objects(v.outputs).map((o) => ({ name: str(o.name) ?? "", value: o.value, triggering_time: str(o.triggering_time) ?? "", provenance: str(o.provenance) ?? "external" })),
    effects: objects(v.effects).map((e) => ({ node_id: str(e.node_id) ?? "", iteration: num(e.iteration) ?? 0, attempt: num(e.attempt) ?? 0, class: str(e.class) ?? "", state: str(e.state) ?? "", text_truncated: e.text_truncated === true || undefined, needed_rule: str(e.needed_rule) })),
  }
}

export const listWorkflows = async () => (await all("/api/v1/workflows")).map(workflowItem).filter((w): w is WorkflowItem => w !== null)
export async function getWorkflow(id: string): Promise<WorkflowDetail | null> {
  const body = await getOne(`/api/v1/workflows/${encodeURIComponent(id)}`)
  return body && workflowDetail(body)
}
export async function getWorkflowDefinition(id: string): Promise<WorkflowDefinition | null> {
  const body = await getOne(`/api/v1/workflows/${encodeURIComponent(id)}/definition`)
  if (!body) return null
  if (!isObject(body.definition) || typeof body.persona !== "string" || typeof body.version !== "number") {
    throw new EngineError(200, "réponse illisible")
  }
  return { definition: body.definition, persona: body.persona, version: body.version }
}
/** One stored version of a workflow as its history shows it: metadata only, never the definition. */
export type WorkflowVersion = {
  version: number
  hash: string
  base_version?: number
  active: boolean
  sentence?: string
  /** The state of the change card that proposed it: pending, approved, refused, expired or withdrawn. */
  state?: string
  card_id?: string
  created_at?: string
}
export type WorkflowVersions = { items: WorkflowVersion[]; active_version?: number }

function workflowVersion(v: unknown): WorkflowVersion | null {
  if (!isObject(v) || !Number.isSafeInteger(v.version) || typeof v.hash !== "string" || typeof v.active !== "boolean") return null
  return {
    version: v.version as number, hash: v.hash, base_version: num(v.base_version), active: v.active,
    sentence: str(v.sentence), state: str(v.state), card_id: str(v.card_id), created_at: str(v.created_at),
  }
}

/** Workflow `id`'s stored versions, newest first; null for 404 (no such workflow). */
export async function getWorkflowVersions(id: string): Promise<WorkflowVersions | null> {
  const body = await getOne(`/api/v1/workflows/${encodeURIComponent(id)}/versions`)
  if (!body) return null
  if (!Array.isArray(body.items)) throw new EngineError(200, "réponse illisible")
  const items = body.items.map(workflowVersion)
  if (items.some((item) => item === null)) throw new EngineError(200, "réponse illisible")
  return { items: items as WorkflowVersion[], active_version: num(body.active_version) }
}

/**
 * The owner proposes version `version` of workflow `id` again as a new version: the pending change card, which the
 * owner answers like any other. Nothing activates here. Refused with the problem's code (not_found, unknown_version,
 * already_active, invalid with each diagnostic in `fields`, malformed); a lost answer sets `unknown`.
 */
export async function proposeRollback(id: string, version: number): Promise<EngineCard> {
  let response: Response
  try {
    response = await fetch(`/api/v1/workflows/${encodeURIComponent(id)}/rollback`, {
      method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify({ version }),
    })
  } catch { const lost = new EngineError(null, null); lost.unknown = true; throw lost }
  const body: unknown = await response.json().catch(() => null)
  const card = response.ok ? cardOf(body) : null
  if (card) return card
  const problem = !response.ok && (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(body) ? body : null
  const error = new EngineError(response.status, problem && typeof problem.code === "string" ? problem.code : response.ok ? "réponse illisible" : null)
  if (problem && Array.isArray(problem.errors)) {
    error.fields = objects(problem.errors).map((e) => ({ path: str(e.path) ?? "", message: `${str(e.code) ?? "invalide"} : ${str(e.message) ?? ""}` }))
  }
  error.unknown = response.ok || (problem === null && [502, 503, 504].includes(response.status))
  throw error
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

/** What cancelling a run would act on; `refusal` is the code it would get now. */
export type RunCancellation = { state: string; cancel_requested: boolean; sentences: string[]; refusal: string | null }

/** Null when the run is unknown, or on a host that cannot cancel one. */
export async function getRunCancellation(id: string): Promise<RunCancellation | null> {
  const body = await getOne(`/api/v1/runs/${encodeURIComponent(id)}/cancellation`)
  if (!body) return null
  if (typeof body.state !== "string" || !Array.isArray(body.sentences)) throw new EngineError(200, "réponse illisible")
  return { state: body.state, cancel_requested: body.cancel_requested === true, sentences: strings(body.sentences), refusal: str(body.refusal) ?? null }
}

/** Sent once; after an unclear answer the run is read again, never asked again. */
export async function cancelRun(id: string): Promise<void> {
  let response: Response
  try {
    response = await fetch(`/api/v1/runs/${encodeURIComponent(id)}/cancel`, { method: "POST", credentials: "same-origin", headers: { "x-assistant-request": "1" } })
  } catch { const error = new EngineError(null, null); error.unknown = true; throw error }
  if (!response.ok) {
    const error = new EngineError(response.status, await problemCode(response))
    error.unknown = response.status >= 500
    throw error
  }
}

/** The interruption a task read carries; anything unreadable is ignored rather than guessed. */
function interruptionOf(v: unknown): EngineInterruption | undefined {
  if (!isObject(v) || !Number.isSafeInteger(v.attempt) || (v.outcome !== "stopped" && v.outcome !== "outcome_unknown")) return undefined
  return {
    attempt: v.attempt as number, outcome: v.outcome, incident_id: str(v.incident_id),
    uncertain_calls: objects(v.uncertain_calls).flatMap((c) => typeof c.tool === "string" && c.tool ? [{ tool: c.tool, call_id: str(c.call_id) ?? "" }] : []),
  }
}

function taskDetail(v: unknown, readStop = false): EngineTaskDetail | null {
  const t = task(v)
  if (!t || !isObject(v)) return null
  return {
    ...t, required_rights: strings(v.required_rights), evidence: strings(v.evidence), data: v.data, result: v.result,
    waiting_for: v.waiting_for, block_reason: str(v.block_reason), wake_reason: str(v.wake_reason), auto_hold: str(v.auto_hold), interruption: interruptionOf(v.interruption),
    ...(readStop && v.stoppable === true && Number.isSafeInteger(v.revision) && t.revision >= 0 ? { stoppable: true } : {}),
  }
}

/** `GET /api/v1/auto-tasks`, the host's automatic-start bounds and per-persona live counts. */
export async function getAutoTasks(signal?: AbortSignal): Promise<AutoTasksStatus> {
  const body = await getOne("/api/v1/auto-tasks", signal)
  if (!body) throw new EngineError(404, "not_found")
  const count = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= 0
  if (!count(body.per_persona) || !count(body.total) || !count(body.per_hour) || !count(body.total_running)
    || !Array.isArray(body.personas)) throw new EngineError(200, "réponse illisible")
  const personas = body.personas.map((raw) => {
    if (!isObject(raw) || typeof raw.persona !== "string" || typeof raw.served !== "boolean" || typeof raw.on !== "boolean"
      || typeof raw.paused !== "boolean" || !count(raw.running) || !count(raw.started_this_hour)
      || !count(raw.concurrent) || !count(raw.per_hour)) throw new EngineError(200, "réponse illisible")
    return {
      persona: raw.persona, served: raw.served, on: raw.on, paused: raw.paused, running: raw.running, started_this_hour: raw.started_this_hour,
      concurrent: raw.concurrent, per_hour: raw.per_hour,
    }
  })
  return { per_persona: body.per_persona, total: body.total, per_hour: body.per_hour, total_running: body.total_running, personas }
}

/** Task `id` with its detail, or null for 404. Its `revision` is the one an edit names (the ETag says the same). */
export async function getTask(id: string, signal?: AbortSignal): Promise<EngineTaskDetail | null> {
  const body = await getOne(`/api/v1/tasks/${encodeURIComponent(id)}`, signal)
  if (!body) return null
  const detail = taskDetail(body, true)
  if (!detail || detail.id !== id) throw new EngineError(200, "réponse illisible")
  return detail
}

/** A new ordinary task, created by the owner: `assignee` is `owner` or `persona:<id>`; `due_at` a date YYYY-MM-DD. */
export type NewTask = { title: string; category: string; description?: string; due_at?: string; assignee?: string; after?: string[] }
/** The fields an edit changes, and only those: `due_at: null` removes the due date; `after: []` removes every predecessor. */
export type TaskPatch = { title?: string; description?: string; category?: string; due_at?: string | null; assignee?: string; after?: string[] } & (
  { state?: "todo" | "done" | "cancelled"; waiting_for?: never } | { state: "waiting"; waiting_for: string }
)

/** A write's answer: the task, or the refusal with its code and each refused field (422 `invalid`). */
async function taskWrite(path: string, method: string, body: unknown, revision?: number, startedId?: string): Promise<EngineTaskDetail> {
  const headers: Record<string, string> = { "x-assistant-request": "1" }
  if (body !== undefined) headers["content-type"] = "application/json"
  if (revision !== undefined) headers["if-match"] = `"${revision}"`
  let response: Response
  try {
    response = await fetch(path, { method, credentials: "same-origin", headers, body: JSON.stringify(body),
      ...(startedId !== undefined ? { signal: AbortSignal.timeout(15_000), redirect: "error" as const } : {}) })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const parsed: unknown = await response.json().catch(() => null)
  if (response.ok) {
    const detail = taskDetail(parsed, startedId !== undefined)
    if (detail && (startedId === undefined || (response.status === 202 && detail.id === startedId && detail.state === "running"
      && detail.revision > (revision ?? -1) && response.headers.get("etag") === `"${detail.revision}"`))) return detail
    const unreadable = new EngineError(response.status, "réponse illisible")
    unreadable.unknown = true
    throw unreadable
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(parsed) ? parsed : null
  const error = new EngineError(response.status, problem && typeof problem.code === "string" ? problem.code : null)
  error.fields = problem && Array.isArray(problem.errors)
    ? problem.errors.filter(isObject).map((e) => ({ path: str(e.path) ?? "", message: str(e.message) ?? "" }))
    : []
  error.unknown = startedId !== undefined ? response.status >= 500 && error.code !== "conversations_unavailable"
    : problem === null && [502, 503, 504].includes(response.status)
  throw error
}

/** Creates `task` for the owner or a persona; 201 with the task. Refused 422 `invalid` with one entry per field. */
export const createTask = (task: NewTask) => taskWrite("/api/v1/tasks", "POST", task)

/**
 * Changes exactly the fields of `patch` on `task`, at the revision the page shows. 412 `task_changed` when it moved
 * since, 409 `transition_refused` for a running task, a suggestion, an incident or an edit of a waiting task outside
 * its allowed moves, 422 `invalid`.
 */
export const editTask = (task: { id: string; revision: number }, patch: TaskPatch) =>
  taskWrite(`/api/v1/tasks/${encodeURIComponent(task.id)}`, "PATCH", patch, task.revision)

const claimTask = (task: EngineTaskDetail, action: "start" | "relaunch") =>
  taskWrite(`/api/v1/tasks/${encodeURIComponent(task.id)}/${action}`, "POST", undefined, task.revision, task.id)

export const startTask = (task: EngineTaskDetail) => claimTask(task, "start")

/** Claims one failed persona task for a relaunch at its revision; 202 with the running task. */
export const relaunchTask = (task: EngineTaskDetail) => claimTask(task, "relaunch")

export const canStopTask = (task: EngineTaskDetail) => task.state === "running" && task.stoppable === true

/** The receipt is not a task outcome. Only a subsequent task read can settle it. */
export async function stopTask(task: EngineTaskDetail): Promise<void> {
  if (!canStopTask(task)) throw new EngineError(409, "transition_refused")
  let response: Response
  try {
    response = await fetch(`/api/v1/tasks/${encodeURIComponent(task.id)}/stop`, {
      method: "POST", credentials: "same-origin", redirect: "error", signal: AbortSignal.timeout(15_000),
      headers: { "x-assistant-request": "1", "if-match": `"${task.revision}"` },
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  if (response.status === 202) return
  const error = new EngineError(response.status, await problemCode(response))
  error.unknown = response.ok || response.status >= 500
  throw error
}

/** Whether the owner may edit `t` here: an ordinary task that is neither running nor waiting. */
export const editable = (t: EngineTask) => t.kind === "task" && t.state !== "running" && t.state !== "waiting"

/** A passive reminder: fires once or every `every_minutes`; each firing leaves a notice. Nothing runs, no model is called. */
export type EngineTimer = {
  id: string
  label: string
  kind: "once" | "every" | string
  every_minutes?: number
  next_due_at?: string
  state: string
  created_by: Party
  conversation?: string
  created_at: string
}
/** One unread firing of a timer; later firings while unread are counted in `occurrences`, not as new notices. */
export type EngineNotice = {
  id: string
  timer_id: string
  label: string
  due_at: string
  fired_at: string
  occurrences: number
  created_by: Party
  conversation?: string
  acknowledged_at?: string
  /** A message of an extension: `label` is its title, `text` its words. */
  extension?: { id: string; title: string }
  text?: string
}

function timerOf(v: unknown): EngineTimer | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.label !== "string") return null
  return {
    id: v.id, label: v.label, kind: str(v.kind) ?? "once", every_minutes: num(v.every_minutes), next_due_at: str(v.next_due_at),
    state: str(v.state) ?? "active", created_by: party(v.created_by), conversation: str(v.conversation), created_at: str(v.created_at) ?? "",
  }
}
function noticeOf(v: unknown): EngineNotice | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.timer_id !== "string" || typeof v.label !== "string") return null
  return {
    id: v.id, timer_id: v.timer_id, label: v.label, due_at: str(v.due_at) ?? "", fired_at: str(v.fired_at) ?? "",
    occurrences: Math.max(1, num(v.occurrences) ?? 1), created_by: party(v.created_by), conversation: str(v.conversation), acknowledged_at: str(v.acknowledged_at),
    extension: isObject(v.extension) ? { id: str(v.extension.id) ?? "", title: str(v.extension.title) ?? "" } : undefined,
    text: str(v.text),
  }
}

async function getList(path: string, key: string): Promise<unknown[]> {
  const body = await getOne(path)
  if (!body || !Array.isArray(body[key])) throw new EngineError(200, "réponse illisible")
  return body[key] as unknown[]
}

/** The active timers, newest first. */
export const listTimers = async () => (await getList("/api/v1/timers?state=active", "timers")).map(timerOf).filter((t): t is EngineTimer => t !== null)
/** The unread notices, newest first. */
export const listNotices = async () => (await getList("/api/v1/notices?state=unread", "notices")).map(noticeOf).filter((n): n is EngineNotice => n !== null)

/** A reminder the owner sets: once in `in_minutes` or at `at` (RFC 3339), or every `every_minutes`. */
export type NewTimer = { label: string; in_minutes?: number; at?: string; every_minutes?: number }

async function ownerPost<T>(path: string, body: unknown, read: (v: unknown) => T | null, method: "POST" | "DELETE" | "PATCH" = "POST"): Promise<T> {
  const headers: Record<string, string> = { "x-assistant-request": "1" }
  if (body !== undefined) headers["content-type"] = "application/json"
  let response: Response
  try {
    response = await fetch(path, { method, credentials: "same-origin", headers, body: body === undefined ? undefined : JSON.stringify(body) })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const parsed: unknown = await response.json().catch(() => null)
  if (response.ok) {
    const value = read(parsed)
    if (value) return value
    const unreadable = new EngineError(response.status, "réponse illisible")
    unreadable.unknown = true
    throw unreadable
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(parsed) ? parsed : null
  const error = new EngineError(response.status, problem && typeof problem.code === "string" ? problem.code : null)
  error.fields = problem && Array.isArray(problem.errors) ? problem.errors.filter(isObject).map((e) => ({ path: str(e.path) ?? "", message: str(e.message) ?? "" })) : []
  error.unknown = problem === null && [502, 503, 504].includes(response.status)
  throw error
}

const personaPath = (persona: string) => `/api/v1/personas/${encodeURIComponent(persona)}`

/** A folder deleting a persona erases, counted without following its links. */
export type PersonaFolder = { path: string; files: number; bytes: number; links: number }
/** Something left in place, and why (`code`, as in persona_erase.rs). */
export type KeptFolder = { path: string; code: string; detail: string }
/** What prevents a deletion now, with the tasks, workflows, missions or topics concerned. */
export type DeletionBlocker = { code: string; message: string; items: { id: string; title: string }[] }
/** `GET .../deletion`: what deleting the persona would erase, move and leave (persona_lifecycle.rs). */
export type PersonaDeletion = {
  persona: string; builtin: boolean; conversations: number; facts: number; folder: PersonaFolder | null; kept: KeptFolder[]; open_tasks: number; blockers: DeletionBlocker[]
}
/**
 * A persona the running host does not reflect yet, a deletion that failed, was not confirmed in this home (`unmatched`)
 * or left something in place, or a built-in one that can be restored.
 */
export type PersonaChange = { persona: string; builtin: boolean; state: "created" | "erasing" | "failed" | "unmatched" | "kept" | "deleted" | (string & {}); kept: KeptFolder[]; error?: string }

const keptOf = (v: unknown): KeptFolder[] => objects(v).map((k) => ({ path: str(k.path) ?? "", code: str(k.code) ?? "", detail: str(k.detail) ?? "" }))

const paused = (v: unknown) => isObject(v) && typeof v.paused === "boolean" ? { paused: v.paused, released: num(v.released_runs) ?? 0 } : null
/** Nothing new starts as the persona until it is resumed; at once, and across restarts. */
export const pausePersona = (persona: string) => ownerPost(`${personaPath(persona)}/pause`, undefined, paused)
export const resumePersona = (persona: string) => ownerPost(`${personaPath(persona)}/resume`, undefined, paused)

/** What deleting `persona` would do now; an answer it cannot read whole is refused, never shown in part. */
export async function personaDeletion(persona: string): Promise<PersonaDeletion> {
  const v = await getOne(`${personaPath(persona)}/deletion`)
  if (!v) throw new EngineError(404, "not_found")
  const folder = isObject(v.folder) ? v.folder : null
  const counts = [v.conversations, v.facts, v.open_tasks]
  if (!counts.every((n) => typeof n === "number") || !Array.isArray(v.blockers) || !Array.isArray(v.kept)
    || (v.folder !== null && (!folder || typeof folder.path !== "string" || typeof folder.files !== "number" || typeof folder.bytes !== "number"))) throw new EngineError(200, "réponse illisible")
  return {
    persona, builtin: v.builtin === true, conversations: num(v.conversations) ?? 0, facts: num(v.facts) ?? 0, open_tasks: num(v.open_tasks) ?? 0,
    folder: folder && { path: String(folder.path), files: num(folder.files) ?? 0, bytes: num(folder.bytes) ?? 0, links: num(folder.links) ?? 0 },
    kept: keptOf(v.kept),
    blockers: objects(v.blockers).map((b) => ({ code: str(b.code) ?? "", message: str(b.message) ?? "", items: objects(b.items).map((i) => ({ id: str(i.id) ?? "", title: str(i.title) ?? "" })) })),
  }
}
/** Deletes `persona`: `confirm` is its id as typed, `folder` the folder shown as erased. */
export const deletePersona = (persona: string, confirm: string, folder: string | null) =>
  ownerPost(`${personaPath(persona)}/deletion`, { confirm, folder }, (v) => (isObject(v) && (v.state === "deleted" || v.state === "failed") ? { tasks: num(v.tasks) ?? 0 } : null))
/** Keeps a persona whose deletion was not confirmed in this home, or marks a finished deletion's report as read. */
export const dismissDeletion = (persona: string) => ownerPost(`${personaPath(persona)}/deletion`, undefined, (v) => (isObject(v) ? true : null), "DELETE")
/** A deleted built-in persona is served again, with its default definition. */
export const restorePersona = (persona: string) => ownerPost(`${personaPath(persona)}/restore`, undefined, (v) => (isObject(v) ? true : null))
/** The deletions that failed or left something, and the built-in personas that can be restored; none from an older host. */
export async function personaChanges(): Promise<PersonaChange[]> {
  const body = await getOne("/api/v1/persona-changes")
  return objects(body?.changes).flatMap((c) => typeof c.persona === "string" && typeof c.state === "string"
    ? [{ persona: c.persona, builtin: c.builtin === true, state: c.state, kept: keptOf(c.kept), error: str(c.error) }] : [])
}

/** Sets a reminder for the owner; 201 with it, 422 `invalid` with each refused field. */
export const createTimer = (timer: NewTimer) => ownerPost("/api/v1/timers", timer, timerOf)
/** Stops an active timer; its unread notice stays. 409 `timer_not_active` once it fired or was stopped. */
export const cancelTimer = (id: string) => ownerPost(`/api/v1/timers/${encodeURIComponent(id)}/cancel`, undefined, timerOf)

function previewOutcome(v: unknown): PreviewOutcome | null {
  if (!isObject(v) || typeof v.state !== "string") return null
  if (v.state === "completed") return { state: "completed" }
  if (v.state === "failed") {
    if ((v.step !== undefined && typeof v.step !== "string") || (v.code !== undefined && typeof v.code !== "string")) return null
    return { state: "failed", step: str(v.step), code: str(v.code) }
  }
  if (v.state === "would_ask") {
    if (typeof v.step !== "string" || !Array.isArray(v.options)) return null
    return { state: "would_ask", step: v.step, options: strings(v.options) }
  }
  if (v.state === "partial") {
    if (typeof v.step !== "string" || typeof v.reason !== "string") return null
    return { state: "partial", step: v.step, reason: v.reason }
  }
  return null
}
function previewOutput(v: unknown): { name: string; value?: unknown } | null {
  if (!isObject(v) || typeof v.name !== "string") return null
  return "value" in v ? { name: v.name, value: v.value } : { name: v.name }
}
function previewTask(v: unknown): PreviewEvent["tasks"][number] | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.action !== "string" || typeof v.state !== "string") return null
  return { id: v.id, action: v.action, state: v.state }
}
function previewSeen(v: unknown): PreviewEvent["seen"][number] | null {
  if (!isObject(v) || typeof v.set !== "string" || typeof v.mode !== "string" || typeof v.result !== "boolean") return null
  return { set: v.set, mode: v.mode, result: v.result }
}
function previewEvent(v: unknown): PreviewEvent | null {
  if (!isObject(v) || typeof v.admission_sequence !== "number" || !Number.isSafeInteger(v.admission_sequence)
    || typeof v.occurred !== "string" || typeof v.kind !== "string" || typeof v.truncated !== "boolean"
    || !Array.isArray(v.outputs) || !Array.isArray(v.tasks) || !Array.isArray(v.seen)) return null
  const outcome = previewOutcome(v.outcome)
  const outputs = v.outputs.map(previewOutput)
  const tasks = v.tasks.map(previewTask)
  const seen = v.seen.map(previewSeen)
  if (!outcome || outputs.some((o) => o === null) || tasks.some((t) => t === null) || seen.some((s) => s === null)) return null
  return {
    admission_sequence: v.admission_sequence, occurred: v.occurred, kind: v.kind, outcome,
    outputs: outputs as PreviewEvent["outputs"], tasks: tasks as PreviewEvent["tasks"], seen: seen as PreviewEvent["seen"],
    truncated: v.truncated,
  }
}
function previewOf(v: unknown): CardPreview | null {
  if (!isObject(v) || typeof v.card_id !== "string" || typeof v.binding !== "string" || typeof v.workflow !== "string"
    || typeof v.base_version !== "number" || typeof v.base_hash !== "string" || typeof v.proposed_version !== "number"
    || typeof v.proposed_hash !== "string" || typeof v.snapshot_at !== "string" || typeof v.history_truncated !== "boolean"
    || typeof v.partial !== "boolean" || typeof v.truncated !== "boolean" || !Array.isArray(v.events)) return null
  const events = v.events.map(previewEvent)
  if (events.some((e) => e === null)) return null
  return {
    card_id: v.card_id, binding: v.binding, workflow: v.workflow, base_version: v.base_version, base_hash: v.base_hash,
    proposed_version: v.proposed_version, proposed_hash: v.proposed_hash, snapshot_at: v.snapshot_at,
    history_truncated: v.history_truncated, partial: v.partial, truncated: v.truncated, events: events as PreviewEvent[],
  }
}
/** Replays `card` on its most recent retained events offline; never activates or persists it. */
export const previewCard = (card: EngineCard, limit?: number) => ownerPost(
  `/api/v1/cards/${encodeURIComponent(card.id)}/preview`,
  limit === undefined ? { binding: card.binding } : { binding: card.binding, limit },
  previewOf,
)
/** Marks a notice read; the timer itself is untouched. */
/** Runs again the cases last run on a workflow proposal (the server kept them with the report). */
export const rerunTestCases = (card: EngineCard) => ownerPost(
  `/api/v1/cards/${encodeURIComponent(card.id)}/test-cases`,
  { rerun: true },
  (v) => testReport(v) ?? null,
)
export const ackNotice = (id: string) => ownerPost(`/api/v1/notices/${encodeURIComponent(id)}/ack`, undefined, noticeOf)

/**
 * A mission the owner scheduled (crates/assistant/src/web/missions.rs): at each deadline, while the host serves, one
 * unattended turn of `persona` on `goal`, recorded as a task. `state` is the schedule's (active, done once a one-shot
 * fired, stopped); how a firing went is its task's state in `last_task`.
 */
export type EngineMission = {
  /** The kept answer this mission asks again, instead of running a persona's turn. */
  display_id?: string
  id: string
  persona: string
  title: string
  goal: string
  kind: "once" | "every" | string
  every_minutes?: number
  next_due_at?: string
  state: "active" | "done" | "stopped" | string
  created_at: string
  last_fired_at?: string
  last_task?: { id: string; state: string }
}
function missionOf(v: unknown): EngineMission | null {
  if (!isObject(v) || typeof v.id !== "string" || typeof v.persona !== "string" || typeof v.goal !== "string") return null
  const last = isObject(v.last_task) && typeof v.last_task.id === "string" ? { id: v.last_task.id, state: str(v.last_task.state) ?? "" } : undefined
  return {
    id: v.id, persona: v.persona, title: str(v.title) ?? v.goal.split("\n")[0], goal: v.goal, kind: str(v.kind) ?? "once",
    every_minutes: num(v.every_minutes), next_due_at: str(v.next_due_at), state: str(v.state) ?? "active",
    created_at: str(v.created_at) ?? "", last_fired_at: str(v.last_fired_at), last_task: last, display_id: str(v.display_id),
  }
}
/** Every mission, active, done and stopped, newest first. A read: nothing is scheduled or stopped. */
export const listMissions = async () => (await getList("/api/v1/missions?state=all", "missions")).map(missionOf).filter((m): m is EngineMission => m !== null)

/** A drawn answer of a conversation: the call that drew it. */
export type AnswerRef = { persona: string; conversation: string; call: string }
export type KeepMode = "as_is" | "recomputed" | "asked"
export type KeepPlace = "today" | "page"
/** `day` from `sunday` to `saturday`, `at` as `HH:MM`, both on the owner's clock. */
export type Rhythm = { every: "hour" | "day" | "week"; at?: string; day?: string }
/** A drawn answer the owner keeps (crates/assistant/src/web/displays.rs). */
export type KeptDisplay = {
  id: string; name: string; place: KeepPlace; mode: KeepMode; answer: Answer; read_at: string; created_at: string; source: AnswerRef
  /** Its stored answer is damaged: it is named, shows nothing, and can be removed. */
  unreadable: boolean
  mission?: EngineMission; failure?: { at: string; reason: string }; refreshing: boolean
}
/** One way to keep an answer: the name it would get, and what is read again each time. */
type KeepWay = { possible: boolean; why?: string; name: string; reads: { tool: string; arguments: string; dated: boolean }[] }
/** How an answer can be kept, before the owner chooses; saying it reads nothing again. */
export type KeepOffer = {
  name: string; question: string; best: KeepMode; recomputed: KeepWay; asked: KeepWay; gone: string[]; preview?: Answer
  /** The most calls to the model one new answer takes. */
  model_calls: number
}

const modeOf = (v: unknown): KeepMode => (v === "recomputed" || v === "asked" ? v : "as_is")
function keptDisplayOf(v: unknown): KeptDisplay | null {
  if (!isObject(v) || typeof v.id !== "string") return null
  const answer = answerOf(v.answer)
  const source = objectValue(v.source) ?? {}, failure = objectValue(v.failure)
  return {
    id: v.id, name: str(v.name) ?? "", place: v.place === "page" ? "page" : "today", mode: modeOf(v.mode), read_at: str(v.read_at) ?? "", created_at: str(v.created_at) ?? "",
    unreadable: v.unreadable === true || !answer, answer: answer ?? { display: { title: "", summary: "", blocks: [] }, reads: [], author: "", model: "", at: "" },
    source: { persona: str(source.persona) ?? "", conversation: str(source.conversation) ?? "", call: str(source.call) ?? "" },
    mission: missionOf(v.mission) ?? undefined, refreshing: v.refreshing === true,
    failure: failure ? { at: str(failure.at) ?? "", reason: str(failure.reason) ?? "" } : undefined,
  }
}
/** Every kept answer, in the order they were kept. */
export const listKept = async () => (await getList("/api/v1/displays", "displays")).map(keptDisplayOf).filter((k): k is KeptDisplay => k !== null)

const wayOf = (v: unknown): KeepWay => {
  const way = objectValue(v) ?? {}
  const reads = Array.isArray(way.reads) ? way.reads.filter(isObject) : []
  return {
    possible: way.possible === true, why: str(way.why), name: str(way.name) ?? "",
    reads: reads.map((r) => ({ tool: str(r.tool) ?? "", arguments: str(r.arguments) ?? "", dated: r.dated === true })),
  }
}
export async function getKeepOffer(source: AnswerRef): Promise<KeepOffer | null> {
  const v = await getOne(`/api/v1/displays/offer?${new URLSearchParams(source)}`)
  if (!v) return null
  const list = (value: unknown) => (Array.isArray(value) ? value : [])
  return {
    name: str(v.name) ?? "", question: str(v.question) ?? "", best: modeOf(v.best), recomputed: wayOf(v.recomputed), asked: wayOf(v.asked),
    gone: list(v.gone).filter((line): line is string => typeof line === "string"), preview: answerOf(v.preview),
    model_calls: typeof v.model_calls === "number" ? v.model_calls : 5,
  }
}
/** Keeps an answer; 422 `invalid` names what is refused, 404 when its conversation is gone. */
export const keepAnswer = (keep: { source: AnswerRef; name: string; place: KeepPlace; mode: KeepMode; question?: string; rhythm?: Rhythm }) => ownerPost("/api/v1/displays", keep, keptDisplayOf)
const keptPath = (id: string) => `/api/v1/displays/${encodeURIComponent(id)}`
export const changeKept = (id: string, change: { name?: string; place?: KeepPlace }) => ownerPost(keptPath(id), change, keptDisplayOf, "PATCH")
/** Starts reading it again; the list then says what came of it. */
export const refreshKept = (id: string) => ownerPost(`${keptPath(id)}/refresh`, undefined, keptDisplayOf)
/** Removes it; its question is no longer asked. A 204 has no body. */
export const removeKept = (id: string) => ownerPost(keptPath(id), undefined, () => true as const, "DELETE")

/** What the owner schedules: a persona's turn on `goal`, timed as a reminder. */
export type NewMission = { persona: string; goal: string; title?: string; in_minutes?: number; at?: string; every_minutes?: number }
/** Schedules a mission; 201 with it, 422 `invalid` with each refused field (persona, goal, title, timing, too many active). */
export const createMission = (mission: NewMission) => ownerPost("/api/v1/missions", mission, missionOf)
/** Stops future firings; a task already running goes on. 409 `mission_not_active` once done or stopped. */
export const stopMission = (id: string) => ownerPost(`/api/v1/missions/${encodeURIComponent(id)}/stop`, undefined, missionOf)
