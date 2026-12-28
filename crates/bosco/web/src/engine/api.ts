import { answerOf, type Answer } from "../display/read"
import { isObject, objectValue } from "../json"
import { displayOf, type DisplayData } from "../display/read"
import { setAuthenticationOff } from "./no-authentication"
import { setOwnerZone } from "./owner-zone"
import { noteRefusal } from "./origin-refused-store"

// The engine host's /api/v1 contract (crates/bosco-core/src/api), read with the paired browser cookie only:
// the page never holds a bearer token. The server types every answer; rendered text is still escaped by React.

import { type Reading, type Definition } from "./definition"
import { appOf, type ShownApp } from "../apps/client"
import { armsOf } from "./workflow-graph"
import { textCall, type TextCall } from "./workflow-tool-text"

export type Party = { kind: string; id?: string }
export type Provenance = "owner" | "persona" | "workflow" | "external"
/** One task another task waits for: its id, title and current state. */
type TaskDependency = { id: string; title: string; state: string }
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
  /** Who started the running turn (`board`, `owner`, `scheduled task`, `bosco`), present while it runs. */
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
  trigger_reason?: string
  /** How the latest persona attempt was cut short; absent when it never was or runs again. */
  interruption?: EngineInterruption
}

/**
 * A persona attempt that ended before its turn did: `stopped` when every outside call settled or only read,
 * `outcome_unknown` when a call able to act outside never settled, so its effect may already have happened.
 */
type EngineInterruption = {
  attempt: number
  outcome: "stopped" | "outcome_unknown"
  uncertain_calls: { tool: string; call_id: string }[]
  /** Bosco's incident task, for an unknown outcome. */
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
/** A workflow, source or app version to accept, rendered by the server from the stored version accepting activates. */
export type ProposedChange = {
  /** The MCP tools its steps list that are known to only read; the others may act outside. */
  reading_tools?: string[]
  target_kind: string
  target_id: string
  version: number
  base_version?: number
  proposed_hash: string
  /** Absent when the question does not say it in the expected shape: the page then says the rights are unknown. */
  rights_delta?: { added: string[]; removed: string[] }
  /** The rights this change asks for that the owner had withdrawn, as they stood when the question was read. */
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
export type RunQuestion = {
  id: string
  state: string
  answer?: string
  client?: string
  withdrawal?: string
  subject: { kind: string; run_id?: string; node_id?: string; iteration?: number }
  request: unknown
  options: string[]
  binding: string
  created_at: string
  expires_at: string
  /** For an `ask` step, its context laid out by the engine: data of the run, never words of Bosco. */
  display?: DisplayData
}

/** One event's outcome in an offline preview of a pending workflow modification. */
type PreviewOutcome =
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

/** The offline report `POST /api/v1/proposals/{id}/preview` answers for a waiting workflow modification. */
export type ProposalPreview = {
  proposal: string
  workflow: string
  base_version: number
  proposed_version: number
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
  const body = await getOne<WebhookStatus>("/api/v1/sources/webhook")
  if (!body) throw new EngineError(200, "réponse illisible")
  return body
}

export const stopWebhook = (generation: number) => postWrite("/api/v1/sources/webhook/stop", { generation })
/** A workflow's pause: what the gesture offered now does, and the missed due times a resume catches up. */
export type WorkflowPauseState = { paused: boolean; sentences: string[]; catch_up: string[] }

const workflowPause = (v: unknown): WorkflowPauseState => {
  const p = v as Partial<WorkflowPauseState>
  return { paused: p.paused ?? false, sentences: p.sentences ?? [], catch_up: p.catch_up ?? [] }
}

export async function getWorkflowPause(id: string): Promise<WorkflowPauseState> {
  const read = await getOne<Partial<WorkflowPauseState>>(`/api/v1/workflows/${encodeURIComponent(id)}/pause`)
  if (!read || typeof read.paused !== "boolean") throw new EngineError(200, "réponse illisible")
  return workflowPause(read)
}
export const setWorkflowPaused = (id: string, paused: boolean) =>
  ownerPost(`/api/v1/workflows/${encodeURIComponent(id)}/${paused ? "pause" : "resume"}`, undefined, workflowPause)

/** What retiring a workflow, or bringing a retired one back, would act on; `refusal` is the code it would get now. */
export type WorkflowRetirement = { state: string; active_version: number | null; sentences: string[]; refusal: string | null; reason?: string | null }

/** Starts a scheduled workflow before its hour; `already` when an earlier press stands for this one. */
export const startWorkflow = (id: string) => ownerPost(`/api/v1/workflows/${encodeURIComponent(id)}/run`, undefined,
  (v) => { const r = v as { run_id: string; already?: boolean }; return { runId: r.run_id, already: r.already ?? false } })

/** Why it was not started. */
export const startRefusal = (code: string | null) => ({ paused: "Il est en pause.", persona_paused: "Son persona est en pause.", runs_per_day_reached: "Son plafond d’exécutions par jour est atteint.", not_in_service: "Il n’est pas en service." } as Record<string, string>)[code ?? ""] ?? "Le lancement n’a pas pu être confirmé."

export async function getWorkflowRetirement(id: string): Promise<WorkflowRetirement> {
  const body = await getOne<WorkflowRetirement>(`/api/v1/workflows/${encodeURIComponent(id)}/retirement`)
  if (!body) throw new EngineError(200, "réponse illisible")
  return body
}

/** Confirm with the state and version read; never sent again after an unclear answer. */
export const confirmWorkflowRetirement = (id: string, action: "retire" | "restore", read: WorkflowRetirement): Promise<void> =>
  postWrite(`/api/v1/workflows/${encodeURIComponent(id)}/${action}`, { state: read.state, active_version: read.active_version })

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
  const body = await getOne<{ sources?: EngineSource[] }>("/api/v1/sources")
  if (!body) throw new EngineError(404, "not_found")
  return body.sources ?? []
}

/** What does not work now: services and sources that do not answer, workflows at their runs of the day, a failed backup. */
export type EngineOutages = {
  workflows: { workflow_id: string; step?: string; since?: string }[]
  sources: { source_id: string; reason: string; since?: string }[]
  capped: { workflow_id: string; runs_per_day: number }[]
  backup?: { at: string; reason: string }
}

/** What does not work now, from `GET /api/v1/outages`. */
export async function listOutages(): Promise<EngineOutages> {
  const body = await getOne<Partial<EngineOutages>>("/api/v1/outages")
  if (!body) throw new EngineError(404, "not_found")
  return { ...body, workflows: body.workflows ?? [], sources: body.sources ?? [], capped: body.capped ?? [] }
}

/** Stops HTTP input source `id` at `generation`; a moved generation is `409 generation_changed`. */
export const stopSource = (id: string, generation: number) => postWrite(`/api/v1/sources/${encodeURIComponent(id)}/stop`, { generation })

export type Page<T> = { items: T[]; next_cursor?: string; watermark: number }

/** What the server says of this browser; anything that is not its session answer is "unreachable". */
export type Backend =
  | { kind: "engine"; paired: true; expiresAt: string | null }
  | { kind: "engine"; paired: false }
  | { kind: "unreachable"; reason: string }

/** A refusal with the problem's stable code, or a request that got no usable answer. */
export class EngineError extends Error {
  /**
   * The request may or may not have taken effect: no response, an unreadable success, or a gateway error (502, 503,
   * 504) without the host's problem body. The caller reads the record again; it never sends the request again.
   */
  unknown = false
  /** Why an answer changed nothing, in the words the server wrote for the owner. */
  told?: string
  /** For a try refused for now, the seconds the server asks to wait. */
  retryAfter?: number
  /** For a refused write, each field the server names. */
  fields: { path: string; message: string }[] = []
  /** For a refused administration write at a moved revision: the fresh state to show instead. */
  state?: unknown
  constructor(readonly status: number | null, readonly code: string | null) {
    super(code ?? (status === null ? "réseau" : `HTTP ${status}`))
    noteRefusal(code)
  }
}

/** Why a request failed, as the page's sentences take it: the refusal's code, or the few words that say it better. */
const UNREAD_FR = "la conversation n’a pas pu être lue, réessayez dans un instant"

export const reasonOf = (e: unknown): string =>
  e instanceof EngineError ? (e.code === "conversation_unread" ? UNREAD_FR : e.code ?? e.message) : String(e)

async function problemCode(response: Response): Promise<string | null> {
  if (!(response.headers.get("content-type") ?? "").startsWith("application/problem+json")) return null
  try {
    const body: unknown = await response.json()
    return isObject(body) && typeof body.code === "string" ? body.code : null
  } catch { return null }
}

/** A POST of the owner routes: its failure keeps the server's code, and `unknown` when the write may have taken effect. */
async function postWrite(path: string, body?: unknown, onFailure: (error: EngineError, status: number | null) => void = markServerError): Promise<void> {
  let response: Response
  try {
    response = await fetch(path, {
      method: "POST", credentials: "same-origin",
      headers: body === undefined ? { "x-bosco-request": "1" } : { "content-type": "application/json", "x-bosco-request": "1" },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  } catch {
    const error = new EngineError(null, null)
    onFailure(error, null)
    throw error
  }
  if (!response.ok) {
    const error = new EngineError(response.status, await problemCode(response))
    onFailure(error, response.status)
    throw error
  }
}

/** A network or server failure may have let the write take effect; a refusal from the host did not. */
function markServerError(error: EngineError, status: number | null) {
  error.unknown = status === null || status >= 500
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
    const body = await response.json().catch(() => null) as { timezone?: string; via?: string; expires_at?: string } | null
    if (body?.timezone) setOwnerZone(body.timezone)
    if (body?.via === "cookie" || body?.via === "bearer" || body?.via === "no_authentication") {
      setAuthenticationOff(body.via === "no_authentication")
      return { kind: "engine", paired: true, expiresAt: body.expires_at ?? null }
    }
    return { kind: "unreachable", reason: `réponse de session illisible (HTTP ${response.status})` }
  }
  const code = await problemCode(response)
  return { kind: "unreachable", reason: code ?? `HTTP ${response.status}` }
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
      headers: { "content-type": "application/json", "x-bosco-request": "1" },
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
  const body = await withinFirstScreen((signal) => getOne<{ ways: SignInWay[] }>("/api/v1/sign-in", signal))
  if (!body) throw new EngineError(200, "réponse illisible")
  return body.ways
}

/** A `POST` of the sign-in screen; throws with the delay to respect unless it succeeded. */
async function postSignIn(path: string, body?: unknown): Promise<Response> {
  let response: Response
  try {
    response = await fetch(path, {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json", "x-bosco-request": "1" },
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
    response = await fetch("/api/v1/logout", { method: "POST", credentials: "same-origin", headers: { "x-bosco-request": "1" } })
  } catch { throw new EngineError(null, null) }
  if (response.status !== 204) throw new EngineError(response.status, await problemCode(response))
}

async function getPage<T = unknown>(path: string): Promise<Page<T>> {
  let response: Response
  try {
    response = await fetch(path, { credentials: "same-origin", headers: { accept: "application/json" } })
  } catch { throw new EngineError(null, null) }
  if (!response.ok) throw new EngineError(response.status, await problemCode(response))
  const body: unknown = await response.json().catch(() => null)
  if (!isObject(body) || !Array.isArray(body.items)) throw new EngineError(response.status, "réponse illisible")
  return { items: body.items as T[], next_cursor: body.next_cursor as string | undefined, watermark: (body.watermark as number | undefined) ?? 0 }
}

/** Every page of a list, following next_cursor (a bounded number of pages). `path` may carry filters. */
async function all<T = unknown>(path: string): Promise<T[]> {
  const items: T[] = []
  const first = `${path}${path.includes("?") ? "&" : "?"}limit=200`
  let cursor: string | undefined
  for (let i = 0; i < 20; i++) {
    const page = await getPage<T>(cursor ? `${first}&cursor=${encodeURIComponent(cursor)}` : first)
    items.push(...page.items)
    cursor = page.next_cursor
    if (!cursor) break
  }
  return items
}

const party = (v: unknown): Party => (v as Party | undefined) ?? { kind: "inconnu" }

function task(v: unknown): EngineTask {
  const t = v as EngineTask
  return {
    ...t, description: t.description ?? "", kind: t.kind ?? "task", category: t.category ?? "",
    assignee: party(t.assignee), creator: party(t.creator), provenance: t.provenance ?? "external", revision: t.revision ?? 0,
  }
}

function testReport(v: unknown): TestReport | undefined {
  if (v === undefined || v === null) return undefined
  const r = v as TestReport
  return { ...r, cases: r.cases.map((c) => ({ ...c, warnings: c.warnings ?? [] })) }
}

/** A right the owner withdrew from a workflow and a pending question asks for again. */
type WithdrawnRight = { kind: "tool" | "execute"; target: string; withdrawn_at: number }

function proposedChange(v: unknown): ProposedChange | undefined {
  if (!v) return undefined
  const p = v as ProposedChange
  return {
    ...p, target_kind: p.target_kind ?? "", proposed_hash: p.proposed_hash ?? "", affected_readers: p.affected_readers ?? null,
    sentence: p.sentence ?? "", retired: p.retired ?? false, test_report: testReport(p.test_report),
  }
}

export function runQuestionOf(v: unknown): RunQuestion {
  const raw = (isObject(v) ? v : {}) as unknown as RunQuestion
  return { ...raw, display: displayOf(raw.display) }
}

export const listTasks = async () => (await all<EngineTask>("/api/v1/tasks")).map(task)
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
      headers: { "x-bosco-request": "1", "if-match": `"${task.revision}"` },
    })
  } catch { throw new EngineError(null, null) }
  if (!response.ok) throw new EngineError(response.status, await problemCode(response))
}

/** One of the options a question's question offers, or `refuse`. */
export type QuestionChoice = string

/** What Bosco prepared and the owner settles. */
export type ProposalItem = {
  id: string; kind: "persona" | "scheduled_task" | "setting" | "outside_agent" | "mcp_server" | "workflow" | "source" | "app"; target: string | null; state: "open" | "accepted" | "refused" | "replaced" | "withdrawn"
  summary: string; persona: string | null; conversation: string | null
}
/** One as it is now. `shown` names this version: an answer is given on it. */
export type ProposalView = ProposalItem & {
  lines: { label: string; value: string }[]; text: { title: string; markdown: string } | null; warnings: string[]
  choices: { id: string; label: string }[]; link: string | null; edit: unknown; blocked: string | null; shown: string
  /** For a workflow or a source, what accepting would activate. */
  definition?: ProposedChange
  /** For an app, what accepting would put in service or take away. */
  app?: ShownApp
}

/** The proposals waiting for the owner, oldest first. */
export async function listProposals(): Promise<ProposalItem[]> {
  const body = await getOne<{ proposals: ProposalItem[] }>("/api/v1/proposals")
  if (!body) throw new EngineError(200, "réponse illisible")
  return body.proposals
}

export async function getProposal(id: string): Promise<ProposalView | null> {
  const view = await getOne<ProposalView>(`/api/v1/proposals/${encodeURIComponent(id)}`)
  return view && { ...view, definition: proposedChange(view.definition), app: appOf(view.app) }
}

/** Answers the version `shown`: a choice of the proposal or `refuse`, with what was corrected. */
export const answerProposal = (id: string, shown: string, choice: string, edited?: unknown): Promise<void> =>
  writeProposal("POST", `${encodeURIComponent(id)}/answer`, { shown, choice, edited })

/** Sends a proposal's token to the vault; the proposal keeps its name. */
export const storeProposalSecret = (id: string, value: string): Promise<void> =>
  writeProposal("PUT", `${encodeURIComponent(id)}/secret`, { value })

/** A refusal carries the server's reason in `told`. */
async function writeProposal(method: "POST" | "PUT", path: string, sent: object): Promise<void> {
  let response: Response
  try {
    response = await fetch(`/api/v1/proposals/${path}`, { method, credentials: "same-origin",
      headers: { "content-type": "application/json", "x-bosco-request": "1" }, body: JSON.stringify(sent) })
  } catch { throw new EngineError(null, null) }
  if (response.ok) return
  const body = await response.json().catch(() => null) as { code?: string; errors?: { message?: string }[] } | null
  const error = new EngineError(response.status, body?.code ?? null)
  error.told = body?.errors?.[0]?.message
  throw error
}

/**
 * The clock instant of a definition subscribed to `clock.once@1`, as written: undefined when it has no such
 * subscription, null when it has one without a readable instant.
 */
export function clockAt(definition: Definition | null): string | null | undefined {
  const clocks = (definition?.starts ?? []).filter((s) => isObject(s) && s.event === CLOCK_KIND)
  if (!clocks.length) return undefined
  const at = isObject(clocks[0]) ? clocks[0].at : undefined
  return clocks.length === 1 && typeof at === "string" && at.trim() ? at : null
}

/**
 * The recurring schedule of a definition subscribed to `clock.cron@1`, as written: undefined when it has no such
 * subscription, null when it has one this page cannot read (not alone, or without an expression or a zone).
 * `catch_up` is the policy the definition names, `once` when it names none.
 */
export function cronSchedule(definition: Definition | null): { expression: string; timezone: string; catch_up: string } | null | undefined {
  const subscribe = definition?.starts ?? []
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
export function ownerDoneBinding(definition: Definition | null): { task_id: string; revision: number } | null | undefined {
  const found = (definition?.starts ?? []).filter((s) => isObject(s) && s.event === OWNER_DONE_KIND)
  if (!found.length) return undefined
  const one = found[0]
  return found.length === 1 && isObject(one) && typeof one.task_id === "string" && one.task_id.trim() && Number.isSafeInteger(one.revision) && (one.revision as number) >= 0
    ? { task_id: one.task_id, revision: one.revision as number } : null
}

/** One MCP call a workflow's `tool` step makes: the exact server and tool, what it sends, the fields it keeps. */
export type McpCall = { step: string; server: string; name: string; arguments: [string, string][]; result: [string, string][]; access?: "read" | "write" }

/** The app a step's `server` names, when it names one rather than an MCP server. */
export const appInServer = (server: string) => /^app:([a-z0-9_-]+)$/.exec(server)?.[1]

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
type CallableInputField = { name: string; type: string; optional: boolean }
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
export function callableContract(definition: Definition | null): CallableContract | null | undefined {
  if (!definition) return null
  const parsed = definition.root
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

/** A `tool` step as the call it makes, or null when it is not in the shape the engine validates. */
export function toolCall(step: unknown): McpCall | null {
  if (!isObject(step) || typeof step.id !== "string") return null
  const tool = step.tool
  if (!isObject(tool) || typeof tool.server !== "string" || typeof tool.name !== "string" || !tool.name) return null
  // An app's step says whether it reads or writes; an MCP one says nothing of it.
  const app = appInServer(tool.server) !== undefined
  if (app ? tool.access !== "read" && tool.access !== "write" : tool.access !== undefined || !SERVER_ID.test(tool.server)) return null
  const args = tool.arguments ?? {}
  const result = tool.result
  if (!isObject(args) || !isObject(result) || Object.values(args).some((v) => typeof v !== "string")) return null
  const fields: [string, string][] = []
  for (const [name, field] of Object.entries(result)) {
    const text = resultFieldText(field)
    if (text === null) return null
    fields.push([name, text])
  }
  return { step: step.id, server: tool.server, name: tool.name, ...(app ? { access: tool.access as "read" | "write" } : {}),
    arguments: Object.entries(args).map(([k, v]) => [k, v as string]),
    result: fields }
}

/**
 * The persona and calls of a workflow definition's `tool` steps, those keeping a text apart (`texts`), at any depth (condition branches included, and
 * any other branch, so a call the page would not list is never activated); null when the definition is unreadable
 * or a tool step is not in the shape the engine validates.
 */
export function mcpCalls(definition: Definition | null): { persona?: string; calls: McpCall[]; texts: TextCall[] } | null {
  if (!definition) return null
  // A block that is not a list, or a step that is not an object, holds what the page cannot list.
  const blocks = [definition.root.steps, ...definition.steps.flatMap((step) => isObject(step) ? armsOf(step).map(([, block]) => block) : [])]
  if (blocks.some((block) => block !== undefined && !Array.isArray(block))) return null
  const calls: McpCall[] = []
  const texts: TextCall[] = []
  for (const step of definition.steps) {
    if (!isObject(step)) return null
    if (!("tool" in step)) continue
    const call = toolCall(step)
    const text = textCall(step)
    if (call) calls.push(call)
    else if (text) texts.push(text)
    else return null
  }
  return { persona: definition.persona, calls, texts }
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
type DecisionSpec = { step: string; model: string; defaultModel: boolean; question: string; arguments: [string, string][]; branches: string[] }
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

export function transformAsks(definition: Definition | null): { asks: TransformAsk[] } | null {
  if (!definition || !Array.isArray(definition.root.steps)) return null
  const asks: TransformAsk[] = []
  for (const step of definition.steps) {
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

/** One workflow `ask` step: the context expression shown to the owner and the options the question offers. */
/** One `seen` step: its workflow set, whether it checks or adds the key, and the key expression. */
type SeenStepSpec = { step: string; set: string; mode: "check" | "add"; key: string }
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

/** Every `seen` step of a definition at any depth; null when it is unreadable, has no steps list or a seen step is malformed. */
export function seenSteps(definition: Definition | null): { steps: SeenStepSpec[] } | null {
  if (!definition || !Array.isArray(definition.root.steps)) return null
  const steps: SeenStepSpec[] = []
  for (const step of definition.steps) {
    if (!isObject(step) || !("seen" in step)) continue
    const spec = seenStep(step)
    if (!spec) return null
    steps.push(spec)
  }
  return { steps }
}

type AskStepSpec = { step: string; context: string; options: string[]; /** The list he picks one item of, in place of options. */ from?: string }

/**
 * The workflow's `ask` steps at any depth; null when the definition is unreadable, has no steps list or an ask step
 * is not in the shape the engine runs, so the page cannot say what it would ask the owner.
 */
export function askSteps(definition: Definition | null): { asks: AskStepSpec[] } | null {
  if (!definition || !Array.isArray(definition.root.steps)) return null
  const asks: AskStepSpec[] = []
  for (const step of definition.steps) {
    if (!isObject(step) || !("ask" in step)) continue
    const ask = step.ask
    if (isObject(ask) && "choose" in ask) {
      const choose = ask.choose
      if (typeof step.id !== "string" || !step.id || typeof ask.context !== "string" || "options" in ask
        || !isObject(choose) || typeof choose.from !== "string" || typeof choose.title !== "string"
        || !isObject(ask.on_answer) || !Array.isArray(ask.on_answer.chosen) || !Array.isArray(ask.on_refused)) return null
      asks.push({ step: step.id, context: ask.context, options: [], from: choose.from })
      continue
    }
    if (!isObject(ask) || typeof step.id !== "string" || !step.id || typeof ask.context !== "string"
      || !Array.isArray(ask.options) || ask.options.length < 1 || ask.options.length > 4
      || !ask.options.every((option): option is string => typeof option === "string" && option.trim().length > 0)
      || new Set(ask.options).size !== ask.options.length || ask.options.includes("refuse")
      || !isObject(ask.on_answer) || !Array.isArray(ask.on_refused)) return null
    const options = ask.options as string[]
    if (options.some((option) => !(option in (ask.on_answer as Record<string, unknown>)))) return null
    asks.push({ step: step.id, context: ask.context, options })
  }
  return { asks }
}

/**
 * The persona and `agent` steps of a definition, branches included; null when the definition is unreadable or an agent
 * step is not in the shape the engine runs, so the page cannot say what it would ask.
 */
export function agentAsks(definition: Definition | null): { persona?: string; asks: AgentAsk[] } | null {
  if (!definition) return null
  const asks: AgentAsk[] = []
  for (const step of definition.steps) {
    if (!isObject(step) || !("agent" in step)) continue
    const ask = agentAsk(step)
    if (!ask) return null
    asks.push(ask)
  }
  return { persona: definition.persona, asks }
}

type TaskWaitCreation = { step: string; creation: Record<string, unknown> }
type TaskWaitFind = { step: string; find: Record<string, unknown>; findTasks: boolean }
type TaskAutoStart = { step: string; persona: string }
type TaskResultRequest = { step: string }
type TaskWaits = { creations: TaskWaitCreation[]; finds: TaskWaitFind[]; autoStarts: TaskAutoStart[]; resultRequests: TaskResultRequest[] }

const TASK_FIND_CRITERIA = ["category", "assignee", "state", "waiting_for"] as const
const hasFindCriteria = (find: Record<string, unknown>) => TASK_FIND_CRITERIA.some((key) => key in find)

/**
 * The waiting task creations, automatic-start task creations, Telegram result requests and task searches of a
 * definition, branches included: a `task.create` carrying `waiting_for`, a `task.create` carrying `start: "auto"` with
 * its persona assignee, a `task.create` carrying `send_result: "telegram"`, and a `task.find` or `find_tasks` carrying
 * criteria, each with its step id. Null when the definition is unreadable or has no steps list.
 */
export function taskWaits(definition: Definition | null): TaskWaits | null {
  if (!definition || !Array.isArray(definition.root.steps)) return null
  const creations: TaskWaitCreation[] = []
  const finds: TaskWaitFind[] = []
  const autoStarts: TaskAutoStart[] = []
  const resultRequests: TaskResultRequest[] = []
  for (const step of definition.steps) {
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
export function decisions(definition: Definition | null): DecisionSpec[] | null {
  if (!definition || !Array.isArray(definition.root.steps)) return null
  const found: DecisionSpec[] = []
  for (const raw of definition.steps) {
    if (!isObject(raw)) return null
    if (!("decide" in raw)) continue
    const decide = isObject(raw.decide) ? raw.decide : undefined
    const answers = decide && isObject(decide.answers) ? decide.answers : undefined
    const question = decide?.question
    const model = raw.model === undefined ? DEFAULT_DECISION_MODEL : raw.model
    const args = decide?.arguments
    const branches = answers ? Object.keys(answers) : []
    const validArguments = (args === undefined || isObject(args)) && Object.entries(objectValue(args) ?? {}).every(([name, expression]) => /^[a-z][a-z0-9_]{0,31}$/.test(name)
      && typeof expression === "string" && expression.trim().length > 0)
    if (!decide || typeof raw.id !== "string" || !raw.id || typeof question !== "string" || !question.trim()
      || typeof model !== "string" || !model.trim() || !answers || branches.length < 2
      || !branches.includes("unsure") || branches.some((name) => !DECISION_BRANCH.test(name)) || !validArguments) return null
    found.push({ step: raw.id, model, defaultModel: model === DEFAULT_DECISION_MODEL, question, arguments: Object.entries(objectValue(args) ?? {}).map(([name, expression]) => [name, expression as string]), branches })
  }
  return found
}

/** One event payload field of a source definition, in the result-shape formatter's words. */
type SourceField = { name: string; text: string; optional: boolean }

/** A source definition as a change question shows it, parsed from the definition JSON. */
type SourceDefinition = {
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

/** The source a change question would install, or null when its definition is outside the source shape. */
export function proposedSource({ change, proposed }: Reading): SourceDefinition | null {
  if (change.target_kind !== "source") return null
  const parsed = proposed?.root
  if (!parsed || parsed.kind !== "source" || typeof parsed.id !== "string" || !parsed.id.trim()) return null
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

/** The right one MCP call asks for, as the question's `rights_delta` writes it. */
export const mcpRight = (call: Pick<McpCall, "server" | "name">) => `mcp:${call.server}/${call.name}`

/**
 * Whether the page may offer Activer: the rights and every step the version would activate readable, so the owner
 * sees what it asks. The rights themselves are Bosco's: it computes them from the definition it activates.
 */
export const activatable = (read: Reading) => {
  const definition = read.proposed
  if (!read.change.rights_delta) return false
  if (read.change.target_kind === "source") return proposedSource(read) !== null
  return read.change.target_kind === "workflow"
    && mcpCalls(definition) !== null && callableContract(definition) !== null && agentsReadable(definition) && decisions(definition) !== null && transformAsks(definition) !== null && askSteps(definition) !== null && taskWaits(definition) !== null && seenSteps(definition) !== null && clockAt(definition) !== null && cronSchedule(definition) !== null && ownerDoneBinding(definition) !== null
}

/** Whether the page can show every `agent` step the definition would activate: each readable, under a named persona. */
function agentsReadable(definition: Definition | null) {
  const read = agentAsks(definition)
  return !!read && (read.asks.length === 0 || !!read.persona)
}

/** Whether the owner can finish `t` from this page: a task to do or blocked (the server refuses any other state). */
export const finishable = (t: EngineTask) => t.state === "todo" || t.state === "blocked"

/** A terminal task state: done, failure or cancelled. */
export const closed = (t: EngineTask) => t.state === "done" || t.state === "failure" || t.state === "cancelled"

type KindRef = { kind: string; version: number }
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
  clock?: ClockTrigger
  /** Its recurring schedule, for a workflow subscribed to `clock.cron@1`. */
  cron?: CronTrigger
  /** Its one task, for a workflow subscribed to `kanban.owner_done@1`. */
  owner_done?: OwnerDoneTrigger
}
/**
 * The task whose completion by the owner starts a workflow once, at the revision it had before. `pending`: still an
 * ordinary task to do at that revision. `stale`: it changed without starting the workflow, which never will.
 * `started`: its one run exists.
 */
type OwnerDoneTrigger = { task_id: string; revision: number; state: string; run_id?: string; run_state?: string }
const OWNER_DONE_KIND = "kanban.owner_done@1"
/**
 * When a clock workflow runs and where that stands. `at` is the instant as the approved version writes it, offset
 * included. `due`: the instant has passed and no run exists yet (the host catches up, or the workflow or its persona
 * is paused or disabled and it waits). `started`: its one run exists.
 */
type ClockTrigger = { at: string; state: string; run_id?: string; run_state?: string }
const CLOCK_KIND = "clock.once@1"
/**
 * A recurring schedule and where it stands. `expression` is the five fields as the server reads them, `schedule` its
 * plain-French reading, `next` the next occurrence and `last` the last one admitted (UTC, to the second). `due`: some
 * occurrences wait (`waiting`) because the workflow is disabled or its persona paused; `scheduled`: none does.
 * `catch_up` is `once`, `all` or `skip`.
 */
type CronTrigger = {
  expression: string; timezone: string; catch_up: string; schedule: string; next?: string; state: string; waiting: number
  last?: string; last_run_id?: string; last_run_state?: string
}
const CRON_KIND = "clock.cron@1"
export type GraphNode = { id: string; kind: string; label: string }
export type GraphEdge = { from: string; to: string; label?: string }
/** One set of a workflow's cross-run memory: its key count and last key added. */
type SeenSet = { set: string; count: number; last_key: string }
export type WorkflowDetail = WorkflowItem & {
  /** Why it cannot run as it is: an app it calls no longer fits. */
  problem?: string
  definition_hash?: string
  graph?: { nodes: GraphNode[]; edges: GraphEdge[] }
  outputs: { name: string; type: string }[]
  seen?: SeenSet[]
}
type WorkflowDefinition = { definition: Record<string, unknown>; persona: string; version: number }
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
  path: { node_id: string; iteration: number; duration_ms?: number; usage?: { input_tokens?: number; output_tokens?: number }; decision?: string; failure?: string; /** The list this question had to choose from was empty: it was never asked. */ nothing_found?: boolean; unanswered?: boolean }[]
  truncated: boolean
  outputs: { name: string; value: unknown; triggering_time: string; provenance: string }[]
  effects: { node_id: string; iteration: number; attempt: number; class: string; state: string
    /** The step kept only the beginning of the tool's text, as its definition says. */
    text_truncated?: boolean
    /** The `fetch` rule that would let a refused address be read. */
    needed_rule?: string }[]
}

/** One resource, or null for 404 not_found. */
async function getOne<T = Record<string, unknown>>(path: string, signal?: AbortSignal): Promise<T | null> {
  let response: Response
  try {
    response = await fetch(path, { credentials: "same-origin", headers: { accept: "application/json" }, signal,
      ...(signal ? { cache: "no-store" as const } : {}) })
  } catch { throw new EngineError(null, null) }
  if (response.status === 404) return null
  if (!response.ok) throw new EngineError(response.status, await problemCode(response))
  const body: unknown = await response.json().catch(() => null)
  if (!isObject(body)) throw new EngineError(response.status, "réponse illisible")
  return body as unknown as T
}

function workflowItem(v: unknown): WorkflowItem {
  const w = v as WorkflowItem
  return {
    ...w, mode: w.mode ?? "", subscriptions: w.subscriptions ?? [], failure_streak: w.failure_streak ?? 0,
    cron: w.cron && { ...w.cron, catch_up: w.cron.catch_up ?? "once", waiting: w.cron.waiting ?? 0 },
  }
}

const workflowDetail = (v: unknown): WorkflowDetail => {
  const w = v as WorkflowDetail
  return { ...workflowItem(w), outputs: w.outputs ?? [], seen: w.seen ?? [] }
}

function runItem(v: unknown): RunItem {
  const r = v as RunItem
  return { ...r, workflow_id: r.workflow_id ?? "", state: r.state ?? "" }
}

function runDetail(v: unknown): RunDetail {
  const r = v as RunDetail
  return {
    ...runItem(r), truncated: r.truncated ?? false,
    path: (r.path ?? []).map((s) => ({ ...s, iteration: s.iteration ?? 0 })),
    outputs: (r.outputs ?? []).map((o) => ({ ...o, triggering_time: o.triggering_time ?? "", provenance: o.provenance ?? "external" })),
    effects: r.effects ?? [],
  }
}

export const listWorkflows = async () => (await all<WorkflowItem>("/api/v1/workflows")).map(workflowItem)
export async function getWorkflow(id: string): Promise<WorkflowDetail | null> {
  const body = await getOne<WorkflowDetail>(`/api/v1/workflows/${encodeURIComponent(id)}`)
  return body && workflowDetail(body)
}
export async function getWorkflowDefinition(id: string): Promise<WorkflowDefinition | null> {
  return await getOne<WorkflowDefinition>(`/api/v1/workflows/${encodeURIComponent(id)}/definition`)
}
/** One stored version of a workflow as its history shows it: metadata only, never the definition. */
export type WorkflowVersion = {
  version: number
  hash: string
  base_version?: number
  active: boolean
  sentence?: string
  /** The state of the proposal that offered it: open, accepted, refused or replaced. */
  state?: string
  created_at?: string
}
export type WorkflowVersions = { items: WorkflowVersion[]; active_version?: number }

/** Workflow `id`'s stored versions, newest first; null for 404 (no such workflow). */
export async function getWorkflowVersions(id: string): Promise<WorkflowVersions | null> {
  const body = await getOne<WorkflowVersions>(`/api/v1/workflows/${encodeURIComponent(id)}/versions`)
  if (body && !Array.isArray(body.items)) throw new EngineError(200, "réponse illisible")
  return body
}

/**
 * The owner proposes version `version` of workflow `id` again as a new version: the proposal the owner
 * answers like any other. Nothing activates here. Refused with the problem's code (not_found, unknown_version,
 * already_active, invalid with each diagnostic in `fields`, malformed); a lost answer sets `unknown`.
 */
export async function proposeRollback(id: string, version: number): Promise<{ proposal: string; version: number }> {
  let response: Response
  try {
    response = await fetch(`/api/v1/workflows/${encodeURIComponent(id)}/rollback`, {
      method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-bosco-request": "1" }, body: JSON.stringify({ version }),
    })
  } catch { const lost = new EngineError(null, null); lost.unknown = true; throw lost }
  const body = await response.json().catch(() => null) as { proposal?: string; version?: number; code?: string; errors?: { path?: string; code?: string; message?: string }[] } | null
  if (response.ok && typeof body?.proposal === "string" && typeof body.version === "number") return { proposal: body.proposal, version: body.version }
  const problem = !response.ok && (response.headers.get("content-type") ?? "").startsWith("application/problem+json") ? body : null
  const error = new EngineError(response.status, problem?.code ?? (response.ok ? "réponse illisible" : null))
  if (problem?.errors) {
    error.fields = problem.errors.map((e) => ({ path: e.path ?? "", message: `${e.code ?? "invalide"} : ${e.message ?? ""}` }))
  }
  error.unknown = response.ok || (problem === null && [502, 503, 504].includes(response.status))
  throw error
}
/** The `limit` newest runs of `workflow`, one page; `more` when older runs exist. */
export async function recentRuns(workflow: string, limit: number): Promise<{ runs: RunItem[]; more: boolean }> {
  const page = await getPage<RunItem>(`/api/v1/runs?workflow=${encodeURIComponent(workflow)}&limit=${limit}`)
  return { runs: page.items.map(runItem), more: page.next_cursor !== undefined }
}
export async function getRun(id: string): Promise<RunDetail | null> {
  const body = await getOne<RunDetail>(`/api/v1/runs/${encodeURIComponent(id)}`)
  return body && runDetail(body)
}

/** What cancelling a run would act on; `refusal` is the code it would get now. */
export type RunCancellation = { state: string; cancel_requested: boolean; sentences: string[]; refusal: string | null }

/** Null when the run is unknown, or on a host that cannot cancel one. */
export async function getRunCancellation(id: string): Promise<RunCancellation | null> {
  const body = await getOne<RunCancellation>(`/api/v1/runs/${encodeURIComponent(id)}/cancellation`)
  return body && { ...body, cancel_requested: body.cancel_requested ?? false, refusal: body.refusal ?? null }
}

/** Sent once; after an unclear answer the run is read again, never asked again. */
export const cancelRun = (id: string) => postWrite(`/api/v1/runs/${encodeURIComponent(id)}/cancel`)

function taskDetail(v: unknown): EngineTaskDetail {
  const t = v as EngineTaskDetail
  return { ...task(t), required_rights: t.required_rights ?? [], evidence: t.evidence ?? [] }
}

/** `GET /api/v1/auto-tasks`, the host's automatic-start bounds and per-persona live counts. */
export async function getAutoTasks(signal?: AbortSignal): Promise<AutoTasksStatus> {
  const body = await getOne<AutoTasksStatus>("/api/v1/auto-tasks", signal)
  if (!body) throw new EngineError(404, "not_found")
  return body
}

/** Task `id` with its detail, or null for 404. Its `revision` is the one an edit names (the ETag says the same). */
export async function getTask(id: string, signal?: AbortSignal): Promise<EngineTaskDetail | null> {
  const body = await getOne<EngineTaskDetail>(`/api/v1/tasks/${encodeURIComponent(id)}`, signal)
  return body && taskDetail(body)
}

/** A new ordinary task, created by the owner: `assignee` is `owner` or `persona:<id>`; `due_at` a date YYYY-MM-DD. */
type NewTask = { title: string; category: string; description?: string; due_at?: string; assignee?: string; after?: string[] }
/** The fields an edit changes, and only those: `due_at: null` removes the due date; `after: []` removes every predecessor. */
export type TaskPatch = { title?: string; description?: string; category?: string; due_at?: string | null; assignee?: string; after?: string[] } & (
  { state?: "todo" | "done" | "cancelled"; waiting_for?: never } | { state: "waiting"; waiting_for: string }
)

/** A write's answer: the task, or the refusal with its code and each refused field (422 `invalid`). */
async function taskWrite(path: string, method: string, body: unknown, revision?: number, startedId?: string): Promise<EngineTaskDetail> {
  const headers: Record<string, string> = { "x-bosco-request": "1" }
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
  const parsed = await response.json().catch(() => null)
  if (response.ok) {
    const detail = taskDetail(parsed)
    if (startedId === undefined || (response.status === 202 && detail.id === startedId && detail.state === "running"
      && detail.revision > (revision ?? -1) && response.headers.get("etag") === `"${detail.revision}"`)) return detail
    const unreadable = new EngineError(response.status, "réponse illisible")
    unreadable.unknown = true
    throw unreadable
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(parsed) ? parsed as { code?: string; errors?: { path?: string; message?: string }[] } : null
  const error = new EngineError(response.status, problem?.code ?? null)
  error.fields = problem?.errors?.map((e) => ({ path: e.path ?? "", message: e.message ?? "" })) ?? []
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
      headers: { "x-bosco-request": "1", "if-match": `"${task.revision}"` },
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

/** A passive reminder: fires once or every `every_minutes`; each firing leaves a firing. Nothing runs, no model is called. */
export type EngineReminder = {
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
/** One unread firing of a reminder; later firings while unread are counted in `occurrences`, not as new firings. */
export type EngineFiring = {
  id: string
  reminder_id: string
  label: string
  due_at: string
  fired_at: string
  occurrences: number
  created_by: Party
  conversation?: string
  acknowledged_at?: string
  /** A message of an app: `label` is its title, `text` its words. */
  app?: { id: string; title: string }
  text?: string
}

function reminderOf(v: unknown): EngineReminder {
  const r = v as EngineReminder
  return { ...r, kind: r.kind ?? "once", state: r.state ?? "active", created_by: party(r.created_by), created_at: r.created_at ?? "" }
}
function firingOf(v: unknown): EngineFiring {
  const f = v as EngineFiring
  return { ...f, due_at: f.due_at ?? "", fired_at: f.fired_at ?? "", occurrences: Math.max(1, f.occurrences ?? 1), created_by: party(f.created_by) }
}

async function getList<T = unknown>(path: string, key: string): Promise<T[]> {
  const body = await getOne<Record<string, unknown>>(path)
  if (!body || !Array.isArray(body[key])) throw new EngineError(200, "réponse illisible")
  return body[key] as T[]
}

/** The active reminders, newest first. */
export const listReminders = async () => (await getList<EngineReminder>("/api/v1/reminders?state=active", "reminders")).map(reminderOf)
/** The unread firings, newest first. */
export const listFirings = async () => (await getList<EngineFiring>("/api/v1/reminder-firings?state=unread", "firings")).map(firingOf)

/** A reminder the owner sets: once in `in_minutes` or at `at` (RFC 3339), or every `every_minutes`. */
export type NewReminder = { label: string; in_minutes?: number; at?: string; every_minutes?: number }

async function ownerPost<T>(path: string, body: unknown, read: (v: unknown) => T | null | undefined = (v) => v as T, method: "POST" | "DELETE" | "PATCH" = "POST"): Promise<T> {
  const headers: Record<string, string> = { "x-bosco-request": "1" }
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
    if (value !== null && value !== undefined) return value
    const unreadable = new EngineError(response.status, "réponse illisible")
    unreadable.unknown = true
    throw unreadable
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(parsed) ? parsed as { code?: string; errors?: { path?: string; message?: string }[] } : null
  const error = new EngineError(response.status, problem?.code ?? null)
  error.fields = problem?.errors?.map((e) => ({ path: e.path ?? "", message: e.message ?? "" })) ?? []
  error.unknown = problem === null && [502, 503, 504].includes(response.status)
  throw error
}

const personaPath = (persona: string) => `/api/v1/personas/${encodeURIComponent(persona)}`

/** A folder deleting a persona erases, counted without following its links. */
type PersonaFolder = { path: string; files: number; bytes: number; links: number }
/** Something left in place, and why (`code`, as in persona_lifecycle.rs). */
export type KeptFolder = { path: string; code: string; detail: string }
/** What prevents a deletion now, with the tasks, workflows, scheduled tasks or topics concerned. */
export type DeletionBlocker = { code: string; message: string; items: { id: string; title: string }[] }
/** `GET .../deletion`: what deleting the persona would erase, move and leave (persona_lifecycle.rs). */
export type PersonaDeletion = {
  persona: string; builtin: boolean; conversations: number; folder: PersonaFolder | null; kept: KeptFolder[]; open_tasks: number; blockers: DeletionBlocker[]
}
/** A persona the running host does not reflect yet, a deletion that is not finished, or a built-in one that can be restored. */
export type PersonaChange = { persona: string; builtin: boolean; state: "created" | "erasing" | "failed" | "deleted" | "available" | (string & {}); error?: string }

const keptOf = (v: unknown): KeptFolder[] =>
  (Array.isArray(v) ? v.filter(isObject) : []).map((k) => ({ path: typeof k.path === "string" ? k.path : "", code: typeof k.code === "string" ? k.code : "", detail: typeof k.detail === "string" ? k.detail : "" }))

const paused = (v: unknown) => {
  const p = v as { paused: boolean; released_runs?: number }
  return { paused: p.paused, released: p.released_runs ?? 0 }
}
/** Nothing new starts as the persona until it is resumed; at once, and across restarts. */
export const pausePersona = (persona: string) => ownerPost(`${personaPath(persona)}/pause`, undefined, paused)
export const resumePersona = (persona: string) => ownerPost(`${personaPath(persona)}/resume`, undefined, paused)

/** What deleting `persona` would do now; an answer it cannot read whole is refused, never shown in part. */
export async function personaDeletion(persona: string): Promise<PersonaDeletion> {
  const v = await getOne<Record<string, unknown>>(`${personaPath(persona)}/deletion`)
  if (!v) throw new EngineError(404, "not_found")
  const folder = isObject(v.folder) ? v.folder : null
  if (typeof v.conversations !== "number" || typeof v.open_tasks !== "number" || !Array.isArray(v.blockers) || !Array.isArray(v.kept)
    || (v.folder !== null && (!folder || typeof folder.path !== "string" || typeof folder.files !== "number" || typeof folder.bytes !== "number"))) {
    throw new EngineError(200, "réponse illisible")
  }
  return {
    persona, builtin: v.builtin === true, conversations: v.conversations, open_tasks: v.open_tasks,
    folder: folder && { path: folder.path as string, files: folder.files as number, bytes: folder.bytes as number, links: typeof folder.links === "number" ? folder.links : 0 },
    kept: keptOf(v.kept),
    blockers: (v.blockers as unknown[]).filter(isObject).map((b) => {
      const items = Array.isArray(b.items) ? b.items.filter(isObject) : []
      return {
        code: typeof b.code === "string" ? b.code : "", message: typeof b.message === "string" ? b.message : "",
        items: items.map((i) => ({ id: typeof i.id === "string" ? i.id : "", title: typeof i.title === "string" ? i.title : "" })),
      }
    }),
  }
}
/** Deletes `persona`: `confirm` is its id as typed, `folder` the folder shown as erased. */
export const deletePersona = (persona: string, confirm: string, folder: string | null) =>
  ownerPost(`${personaPath(persona)}/deletion`, { confirm, folder }, (v) => (isObject(v) && (v.state === "deleted" || v.state === "failed")
    ? { tasks: typeof v.tasks === "number" ? v.tasks : 0 } : null))
/** A deleted built-in persona is served again, with its default definition. */
export const restorePersona = (persona: string) => ownerPost(`${personaPath(persona)}/restore`, undefined, (v) => (isObject(v) ? true : null))
/** The deletions that are not finished, and the built-in personas that can be restored. */
export async function personaChanges(): Promise<PersonaChange[]> {
  const body = await getOne<{ changes?: PersonaChange[] }>("/api/v1/persona-changes")
  return (body?.changes ?? []).map((c) => ({ ...c, builtin: c.builtin ?? false }))
}

/** Sets a reminder for the owner; 201 with it, 422 `invalid` with each refused field. */
export const createReminder = (reminder: NewReminder) => ownerPost("/api/v1/reminders", reminder, reminderOf)
/** Stops an active reminder; its unread firing stays. 409 `reminder_not_active` once it fired or was stopped. */
export const cancelReminder = (id: string) => ownerPost(`/api/v1/reminders/${encodeURIComponent(id)}/cancel`, undefined, reminderOf)

const previewOf = (v: unknown) => v as ProposalPreview
/** Replays a proposal on its workflow's most recent retained events offline; never activates it. */
export const previewProposal = (id: string) => ownerPost(`/api/v1/proposals/${encodeURIComponent(id)}/preview`, {}, previewOf)
/** Marks a firing read; the reminder itself is untouched. */
/** Runs again the cases last run on a workflow proposal (the server kept them with the report). */
export const rerunTestCases = (id: string) => ownerPost(
  `/api/v1/proposals/${encodeURIComponent(id)}/test-cases`,
  { rerun: true },
  (v) => testReport(v),
)
export const ackFiring = (id: string) => ownerPost(`/api/v1/reminder-firings/${encodeURIComponent(id)}/ack`, undefined, firingOf)

/**
 * A scheduled task the owner scheduled (crates/bosco/src/web/scheduled tasks.rs): at each deadline, while the host serves, one
 * unattended turn of `persona` on `goal`, recorded as a task. `state` is the schedule's (active, done once a one-shot
 * fired, stopped); how a firing went is its task's state in `last_task`.
 */
export type EngineScheduledTask = {
  /** The kept answer this scheduled task asks again, instead of running a persona's turn. */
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
function scheduledTaskOf(v: unknown): EngineScheduledTask {
  const s = v as EngineScheduledTask
  return { ...s, title: s.title ?? s.goal.split("\n")[0], kind: s.kind ?? "once", state: s.state ?? "active", created_at: s.created_at ?? "" }
}
/** Every scheduled task, active, done and stopped, newest first. A read: nothing is scheduled or stopped. */
export const listScheduledTasks = async () => (await getList<EngineScheduledTask>("/api/v1/scheduled-tasks?state=all", "scheduled_tasks")).map(scheduledTaskOf)

/** A drawn answer of a conversation: the call that drew it. */
export type AnswerRef = { persona: string; conversation: string; call: string }
export type KeepMode = "as_is" | "recomputed" | "asked"
export type KeepPlace = "today" | "page"
/** `day` from `sunday` to `saturday`, `at` as `HH:MM`, both on the owner's clock. */
export type Rhythm = { every: "hour" | "day" | "week"; at?: string; day?: string }
/** A drawn answer the owner keeps (crates/bosco/src/web/displays.rs). */
export type KeptDisplay = {
  id: string; name: string; place: KeepPlace; mode: KeepMode; answer: Answer; read_at: string; created_at: string; source: AnswerRef
  /** Its stored answer is damaged: it is named, shows nothing, and can be removed. */
  unreadable: boolean
  scheduled_task?: EngineScheduledTask; failure?: { at: string; reason: string }; refreshing: boolean
}
/** One way to keep an answer: the name it would get, and what is read again each time. */
type KeepWay = { possible: boolean; why?: string; name: string; reads: { tool: string; arguments: string; dated: boolean }[] }
/** How an answer can be kept, before the owner chooses; saying it reads nothing again. */
export type KeepOffer = {
  name: string; question: string; best: KeepMode; recomputed: KeepWay; asked: KeepWay; gone: string[]; preview?: Answer
  /** The most calls to the model one new answer takes. */
  model_calls: number
}

const EMPTY_ANSWER: Answer = { display: { title: "", summary: "", blocks: [] }, reads: [], author: "", model: "", at: "" }
function keptDisplayOf(v: unknown): KeptDisplay {
  const k = v as KeptDisplay
  const answer = answerOf(k.answer)
  return {
    ...k, unreadable: k.unreadable || !answer, answer: answer ?? EMPTY_ANSWER,
    source: { persona: k.source?.persona ?? "", conversation: k.source?.conversation ?? "", call: k.source?.call ?? "" },
    scheduled_task: k.scheduled_task && scheduledTaskOf(k.scheduled_task), refreshing: k.refreshing ?? false,
  }
}
/** Every kept answer, in the order they were kept. */
export const listKept = async () => (await getList<KeptDisplay>("/api/v1/displays", "displays")).map(keptDisplayOf)

export async function getKeepOffer(source: AnswerRef): Promise<KeepOffer | null> {
  const v = await getOne<KeepOffer>("/api/v1/displays/offer?" + new URLSearchParams(source))
  if (!v) return null
  return { ...v, recomputed: { ...v.recomputed, reads: v.recomputed.reads ?? [] }, asked: { ...v.asked, reads: v.asked.reads ?? [] }, gone: v.gone ?? [], preview: answerOf(v.preview) }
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
export type NewScheduledTask = { persona: string; goal: string; title?: string; in_minutes?: number; at?: string; every_minutes?: number }
/** Schedules a scheduled task; 201 with it, 422 `invalid` with each refused field (persona, goal, title, timing, too many active). */
export const createScheduledTask = (scheduled_task: NewScheduledTask) => ownerPost("/api/v1/scheduled-tasks", scheduled_task, scheduledTaskOf)
/** Stops future firings; a task already running goes on. 409 `scheduled_task_not_active` once done or stopped. */
export const stopScheduledTask = (id: string) => ownerPost(`/api/v1/scheduled-tasks/${encodeURIComponent(id)}/stop`, undefined, scheduledTaskOf)
