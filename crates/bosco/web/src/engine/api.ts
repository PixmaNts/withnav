import { answerOf, type Answer } from "../display/read"
import { isObject } from "../json"
import { displayOf, type DisplayData } from "../display/read"
import { setAuthenticationOff } from "./no-authentication"
import { setOwnerZone } from "./owner-zone"
import { noteRefusal } from "./origin-refused-store"
import { createChannel } from "../store"

// The engine host's /api/v1 contract (crates/bosco-core/src/api), read with the paired browser cookie only:
// the page never holds a bearer token. The server types every answer; rendered text is still escaped by React.

import { appOf, type ShownApp } from "../apps/client"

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
  evidence: string[]
  stoppable?: true
  /** Why an ordinary todo task assigned to a persona waits, or `queued` when eligible. */
  auto_hold?: string
  data?: unknown
  result?: unknown
  waiting_for?: unknown
  block_reason?: string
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
  rights_delta: { added: string[]; removed: string[] }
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

/** A workflow's pause: what the gesture offered now does, and the missed due times a resume catches up. */
export type WorkflowPauseState = { paused: boolean; sentences: string[]; catch_up: string[] }

export const getWorkflowPause = (id: string) => ask<WorkflowPauseState>("GET", `/api/v1/workflows/${encodeURIComponent(id)}/pause`)
export const setWorkflowPaused = (id: string, paused: boolean) =>
  ask<WorkflowPauseState>("POST", `/api/v1/workflows/${encodeURIComponent(id)}/${paused ? "pause" : "resume"}`)

/** What retiring a workflow, or bringing a retired one back, would act on; `refusal` is the code it would get now. */
export type WorkflowRetirement = { state: string; active_version: number | null; sentences: string[]; refusal: string | null; reason?: string | null }

/** Starts a scheduled workflow before its hour; `already` when an earlier press stands for this one. */
export const startWorkflow = (id: string) => ask<{ run_id: string; already?: boolean }>("POST", `/api/v1/workflows/${encodeURIComponent(id)}/run`)
  .then((r) => ({ runId: r.run_id, already: r.already ?? false }))

/** Why it was not started. */
export const startRefusal = (code: string | null) => ({ paused: "Il est en pause.", persona_paused: "Son persona est en pause.", runs_per_day_reached: "Son plafond d’exécutions par jour est atteint.", not_in_service: "Il n’est pas en service." } as Record<string, string>)[code ?? ""] ?? "Le lancement n’a pas pu être confirmé."

export const getWorkflowRetirement = (id: string) => ask<WorkflowRetirement>("GET", `/api/v1/workflows/${encodeURIComponent(id)}/retirement`)

/** Confirm with the state and version read; never sent again after an unclear answer. */
export const confirmWorkflowRetirement = (id: string, action: "retire" | "restore", read: WorkflowRetirement) =>
  act("POST", `/api/v1/workflows/${encodeURIComponent(id)}/${action}`, { state: read.state, active_version: read.active_version })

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
export const listSources = async () => (await ask<{ sources?: EngineSource[] }>("GET", "/api/v1/sources")).sources ?? []

/** What does not work now: services and sources that do not answer, workflows at their runs of the day, a failed backup. */
export type EngineOutages = {
  workflows: { workflow_id: string; step?: string; since?: string }[]
  sources: { source_id: string; reason: string; since?: string }[]
  capped: { workflow_id: string; runs_per_day: number }[]
  backup?: { at: string; reason: string }
}

/** What does not work now, from `GET /api/v1/outages`. */
export async function listOutages(): Promise<EngineOutages> {
  const body = await ask<Partial<EngineOutages>>("GET", "/api/v1/outages")
  return { ...body, workflows: body.workflows ?? [], sources: body.sources ?? [], capped: body.capped ?? [] }
}

/** Stops HTTP input source `id` at `generation`; a moved generation is `409 generation_changed`. */
export const stopSource = (id: string, generation: number) => act("POST", `/api/v1/sources/${encodeURIComponent(id)}/stop`, { generation })

export type Page<T> = { items: T[]; next_cursor?: string; watermark: number }

/** What the server says of this browser; anything that is not its session answer is "unreachable". */
export type Backend =
  | { kind: "engine"; paired: true; expiresAt: string | null }
  | { kind: "engine"; paired: false }
  | { kind: "unreachable"; reason: string }

/**
 * Told of every 401: this browser is no longer connected. Only the signed-in page listens, so a refused pairing
 * link or password, which answer 401 too, keep their own form's words.
 */
export const disconnected = createChannel()

/** One thing a refusal names: where, its own code and its words. */
export type Diagnostic = { path: string; code: string; message: string }

/** A diagnostic as the administration screens write it. */
export const coded = (field: Diagnostic) => `${field.code} : ${field.message}`

/** A refusal with the problem's stable code, or a request that got no usable answer. */
export class EngineError extends Error {
  /**
   * A change may or may not have been made: no response, an unreadable success, or a gateway error (502, 503,
   * 504) without the host's problem body. The caller reads the record again; it never sends the request again.
   */
  unknown = false
  /** For a try refused for now, the seconds the server asks to wait. */
  retryAfter?: number
  /** For a refused write, each field the server names. */
  fields: Diagnostic[] = []
  constructor(readonly status: number | null, readonly code: string | null) {
    super(code ?? (status === null ? "réseau" : `HTTP ${status}`))
    noteRefusal(code)
  }
}

export type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
type Asking<T> = {
  headers?: Record<string, string>
  signal?: AbortSignal
  /** Whether a success's body says what was asked for: a change it does not prove may or may not have been made. */
  receipt?: (answer: T) => boolean
  /** A 401 is the caller's to read: the signed-in page stays as it is. */
  keepsPage?: boolean
}

/**
 * One call of the host with the paired cookie: what it answered, `null` for no content. A `Blob` is sent as its bytes,
 * anything else as JSON. A success that is not an object, or that `receipt` refuses, is unreadable. Throws an `EngineError`.
 */
export async function ask<T = unknown>(method: Method, path: string, body?: unknown, { headers, signal, receipt, keepsPage }: Asking<T> = {}): Promise<T> {
  const changes = method !== "GET"
  const bytes = body instanceof Blob
  /** No answer to read: what a change did is not known. */
  const lost = (error: EngineError) => Object.assign(error, { unknown: changes })
  let response: Response
  try {
    response = await fetch(path, {
      method, credentials: "same-origin", signal,
      // The header no other website can send: the host asks for it on every change and on the reads that act.
      headers: { "x-bosco-request": "1", ...(body !== undefined && !bytes ? { "content-type": "application/json" } : {}), ...headers },
      body: body === undefined || bytes ? body as Blob | undefined : JSON.stringify(body),
    })
  } catch {
    throw lost(new EngineError(null, null))
  }
  if (response.status === 204 && !receipt) return null as T
  const answer: unknown = await response.json().catch(() => undefined)
  if (response.ok) {
    if (typeof answer !== "object" || answer === null || (receipt && !receipt(answer as T))) throw lost(new EngineError(response.status, "réponse illisible"))
    return answer as T
  }
  const problem = hostProblem(response, answer)
  const error = new EngineError(response.status, problem?.code ?? null)
  error.fields = problem?.errors?.map((e) => ({ path: e.path ?? "", code: e.code ?? "invalide", message: e.message ?? "" })) ?? []
  error.retryAfter = Number(response.headers.get("retry-after")) || undefined
  error.unknown = changes && lostAtGateway(response, answer)
  if (response.status === 401 && !keepsPage) disconnected.emit()
  throw error
}

/** The host's own problem, its refusal: a proxy in between may answer JSON with a code of its own. */
const hostProblem = (response: Response, answer: unknown) =>
  (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && isObject(answer) && typeof answer.code === "string"
    ? answer as { code: string; errors?: Partial<Diagnostic>[] } : null

/** A gateway's error in place of the host's answer: what a change did is not known. */
export const lostAtGateway = (response: Response, answer: unknown) => !hostProblem(response, answer) && [502, 503, 504].includes(response.status)

/** A change after which any failure of the server leaves open that it was made: the record is read again. */
export const act = <T = void>(...call: Parameters<typeof ask<T>>) => ask<T>(...call).catch((error: EngineError) => {
  if ((error.status ?? 0) >= 500 && error.code !== "conversations_unavailable") error.unknown = true
  throw error
})

/** A read of one resource, `null` for 404. */
const found = <T>(path: string, signal?: AbortSignal) => ask<T>("GET", path, undefined, { signal }).catch((error: EngineError) => {
  if (error.status === 404) return null
  throw error
})

/** Why a request failed, as the page's sentences take it: the refusal's code, or the few words that say it better. */
const UNREAD_FR = "la conversation n’a pas pu être lue, réessayez dans un instant"

export const reasonOf = (e: unknown): string =>
  e instanceof EngineError ? (e.code === "conversation_unread" ? UNREAD_FR : e.code ?? e.message) : String(e)

/** What the page says of a change whose reply was lost: it may have been made, so nothing may say that it was not. */
export const MAYBE_DONE = "La réponse de Bosco s’est perdue : c’est peut-être déjà fait. Regardez avant de recommencer."

/** `refusal`, which says a change was not made, unless its reply was lost. */
export const orMaybeDone = (e: unknown, refusal: string) => (e instanceof EngineError && e.unknown ? MAYBE_DONE : refusal)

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
  try {
    const session = await ask<{ timezone?: string; via?: string; expires_at?: string }>("GET", "/api/v1/session", undefined, { signal })
    if (session.timezone) setOwnerZone(session.timezone)
    setAuthenticationOff(session.via === "no_authentication")
    return { kind: "engine", paired: true, expiresAt: session.expires_at ?? null }
  } catch (error) {
    const { status, code, message } = error as EngineError
    if (status === null) {
      // Not proof that the server is gone: the link and a new try are more use than an error.
      if (signal.aborted) { sessionSilent = true; return { kind: "engine", paired: false } }
      return { kind: "unreachable", reason: "le serveur ne répond pas" }
    }
    if (status === 401 && code === "unauthenticated") {
      setAuthenticationOff(false)
      return { kind: "engine", paired: false }
    }
    return { kind: "unreachable", reason: message }
  }
}

/** Notices a server started again with authentication turned off or on while this page stays open. Never throws. */
export async function followAuthentication(): Promise<void> {
  try {
    const session = await withinFirstScreen((signal) => ask<{ via?: string }>("GET", "/api/v1/session", undefined, { signal, keepsPage: true }))
    if (session.via !== undefined) setAuthenticationOff(session.via === "no_authentication")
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
export const exchange = (code: string) =>
  withinFirstScreen((signal) => ask<void>("POST", "/api/v1/pair/exchange", { code }, { signal }))

/** One way to sign in, with the name the owner gave it when it has one. */
export type SignInWay = { kind: string; name?: string }

/** The ways a browser can sign in now; one this page does not know is the caller's to ignore. */
export const signInWays = async () =>
  (await withinFirstScreen((signal) => ask<{ ways: SignInWay[] }>("GET", "/api/v1/sign-in", undefined, { signal }))).ways

/** Trade the owner's e-mail and password for the session cookie. */
export const signInWithPassword = (email: string, password: string) => ask<void>("POST", "/api/v1/sign-in/password", { email, password })

/** Start signing in at the identity provider; returns where the browser goes for that. */
export const startOidc = async () => (await ask<{ location: string }>("POST", "/api/v1/sign-in/oidc")).location

export const logout = () => ask<void>("POST", "/api/v1/logout")

const getPage = <T>(path: string) => ask<Page<T>>("GET", path)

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
 * The owner marks `task` done at the revision the page shows. A task that moved since is refused with 412
 * task_changed and left as it was.
 */
export const finishTask = (task: EngineTask) => ask<void>("POST", `/api/v1/tasks/${encodeURIComponent(task.id)}/done`, undefined, atRevision(task.revision))
const atRevision = (revision: number) => ({ headers: { "if-match": `"${revision}"` } })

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
export const listProposals = async () => (await ask<{ proposals: ProposalItem[] }>("GET", "/api/v1/proposals")).proposals

export async function getProposal(id: string): Promise<ProposalView | null> {
  const view = await found<ProposalView>(`/api/v1/proposals/${encodeURIComponent(id)}`)
  return view && { ...view, definition: proposedChange(view.definition), app: appOf(view.app) }
}

/** Answers the version `shown`: a choice of the proposal or `refuse`, with what was corrected. */
export const answerProposal = (id: string, shown: string, choice: string, edited?: unknown) =>
  ask<void>("POST", `/api/v1/proposals/${encodeURIComponent(id)}/answer`, { shown, choice, edited })

/** Sends a proposal's token to the vault; the proposal keeps its name. */
export const storeProposalSecret = (id: string, value: string) =>
  ask<void>("PUT", `/api/v1/proposals/${encodeURIComponent(id)}/secret`, { value })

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

/** Whether the owner can finish `t` from this page: a task to do or blocked (the server refuses any other state). */
export const finishable = (t: EngineTask) => t.state === "todo" || t.state === "blocked"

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
/**
 * When a clock workflow runs and where that stands. `at` is the instant as the approved version writes it, offset
 * included. `due`: the instant has passed and no run exists yet (the host catches up, or the workflow or its persona
 * is paused or disabled and it waits). `started`: its one run exists.
 */
type ClockTrigger = { at: string; state: string; run_id?: string; run_state?: string }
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
  const body = await found<WorkflowDetail>(`/api/v1/workflows/${encodeURIComponent(id)}`)
  return body && workflowDetail(body)
}
export const getWorkflowDefinition = (id: string) => found<WorkflowDefinition>(`/api/v1/workflows/${encodeURIComponent(id)}/definition`)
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
export const getWorkflowVersions = (id: string) => found<WorkflowVersions>(`/api/v1/workflows/${encodeURIComponent(id)}/versions`)

/**
 * The owner proposes version `version` of workflow `id` again as a new version: the proposal the owner
 * answers like any other. Nothing activates here. Refused with the problem's code (not_found, unknown_version,
 * already_active, invalid with each diagnostic in `fields`, malformed); a lost answer sets `unknown`.
 */
export const proposeRollback = (id: string, version: number) =>
  ask<{ proposal: string; version: number }>("POST", `/api/v1/workflows/${encodeURIComponent(id)}/rollback`, { version })

/** The `limit` newest runs of `workflow`, one page; `more` when older runs exist. */
export async function recentRuns(workflow: string, limit: number): Promise<{ runs: RunItem[]; more: boolean }> {
  const page = await getPage<RunItem>(`/api/v1/runs?workflow=${encodeURIComponent(workflow)}&limit=${limit}`)
  return { runs: page.items.map(runItem), more: page.next_cursor !== undefined }
}
export async function getRun(id: string): Promise<RunDetail | null> {
  const body = await found<RunDetail>(`/api/v1/runs/${encodeURIComponent(id)}`)
  return body && runDetail(body)
}

/** What cancelling a run would act on; `refusal` is the code it would get now. */
export type RunCancellation = { state: string; cancel_requested: boolean; sentences: string[]; refusal: string | null }

/** Null when the run is unknown, or on a host that cannot cancel one. */
export async function getRunCancellation(id: string): Promise<RunCancellation | null> {
  const body = await found<RunCancellation>(`/api/v1/runs/${encodeURIComponent(id)}/cancellation`)
  return body && { ...body, cancel_requested: body.cancel_requested ?? false, refusal: body.refusal ?? null }
}

/** Sent once; after an unclear answer the run is read again, never asked again. */
export const cancelRun = (id: string) => act("POST", `/api/v1/runs/${encodeURIComponent(id)}/cancel`)

function taskDetail(v: unknown): EngineTaskDetail {
  const t = v as EngineTaskDetail
  return { ...task(t), evidence: t.evidence ?? [] }
}

/** `GET /api/v1/auto-tasks`, the host's automatic-start bounds and per-persona live counts. */
export const getAutoTasks = (signal?: AbortSignal) => ask<AutoTasksStatus>("GET", "/api/v1/auto-tasks", undefined, { signal })

/** Task `id` with its detail, or null for 404. Its `revision` is the one an edit names (the ETag says the same). */
export async function getTask(id: string, signal?: AbortSignal): Promise<EngineTaskDetail | null> {
  const body = await found<EngineTaskDetail>(`/api/v1/tasks/${encodeURIComponent(id)}`, signal)
  return body && taskDetail(body)
}

/** A new ordinary task, created by the owner: `assignee` is `owner` or `persona:<id>`; `due_at` a date YYYY-MM-DD. */
type NewTask = { title: string; category: string; description?: string; due_at?: string; assignee?: string; after?: string[] }
/** The fields an edit changes, and only those: `due_at: null` removes the due date; `after: []` removes every predecessor. */
export type TaskPatch = { title?: string; description?: string; category?: string; due_at?: string | null; assignee?: string; after?: string[] } & (
  { state?: "todo" | "done" | "cancelled"; waiting_for?: never } | { state: "waiting"; waiting_for: string }
)

/** Creates `task` for the owner or a persona; 201 with the task. Refused 422 `invalid` with one entry per field. */
export const createTask = (task: NewTask) => ask<EngineTaskDetail>("POST", "/api/v1/tasks", task).then(taskDetail)

/**
 * Changes exactly the fields of `patch` on `task`, at the revision the page shows. 412 `task_changed` when it moved
 * since, 409 `transition_refused` for a running task, an incident or an edit of a waiting task outside
 * its allowed moves, 422 `invalid`.
 */
export const editTask = (task: { id: string; revision: number }, patch: TaskPatch) =>
  ask<EngineTaskDetail>("PATCH", `/api/v1/tasks/${encodeURIComponent(task.id)}`, patch, atRevision(task.revision)).then(taskDetail)

/** Starts or stops a persona's run of `task`: a slow answer is given up, and read again like a lost one. */
const run = (task: EngineTaskDetail, action: "start" | "relaunch" | "stop") =>
  act<EngineTaskDetail>("POST", `/api/v1/tasks/${encodeURIComponent(task.id)}/${action}`, undefined, {
    ...atRevision(task.revision), signal: AbortSignal.timeout(15_000),
    receipt: (claimed) => claimed.id === task.id && (action === "stop" || claimed.state === "running"),
  })

export const startTask = (task: EngineTaskDetail) => run(task, "start").then(taskDetail)

/** Claims one failed persona task for a relaunch at its revision; 202 with the running task. */
export const relaunchTask = (task: EngineTaskDetail) => run(task, "relaunch").then(taskDetail)

export const canStopTask = (task: EngineTaskDetail) => task.state === "running" && task.stoppable === true

/** The receipt is not a task outcome. Only a subsequent task read can settle it. */
export async function stopTask(task: EngineTaskDetail): Promise<void> {
  if (!canStopTask(task)) throw new EngineError(409, "transition_refused")
  await run(task, "stop")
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

const getList = async <T>(path: string, key: string) => (await ask<Record<string, T[]>>("GET", path))[key]

/** The active reminders, newest first. */
export const listReminders = async () => (await getList<EngineReminder>("/api/v1/reminders?state=active", "reminders")).map(reminderOf)
/** The unread firings, newest first. */
export const listFirings = async () => (await getList<EngineFiring>("/api/v1/reminder-firings?state=unread", "firings")).map(firingOf)

/** A reminder the owner sets: once in `in_minutes` or at `at` (RFC 3339), or every `every_minutes`. */
export type NewReminder = { label: string; in_minutes?: number; at?: string; every_minutes?: number }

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
export const pausePersona = (persona: string) => ask("POST", `${personaPath(persona)}/pause`).then(paused)
export const resumePersona = (persona: string) => ask("POST", `${personaPath(persona)}/resume`).then(paused)

/** What deleting `persona` would do now; an answer it cannot read whole is refused, never shown in part. */
export async function personaDeletion(persona: string): Promise<PersonaDeletion> {
  const v = await ask<Record<string, unknown>>("GET", `${personaPath(persona)}/deletion`)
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
export async function deletePersona(persona: string, confirm: string, folder: string | null): Promise<{ tasks: number }> {
  // Never said done on an answer that does not say so.
  const done = await ask<{ state: string; tasks?: number }>("POST", `${personaPath(persona)}/deletion`, { confirm, folder },
    { receipt: ({ state }) => state === "deleted" || state === "failed" })
  return { tasks: done.tasks ?? 0 }
}
/** A deleted built-in persona is served again, with its default definition. */
export const restorePersona = (persona: string) => act("POST", `${personaPath(persona)}/restore`)
/** The deletions that are not finished, and the built-in personas that can be restored. */
export async function personaChanges(): Promise<PersonaChange[]> {
  const body = await ask<{ changes?: PersonaChange[] }>("GET", "/api/v1/persona-changes")
  return (body.changes ?? []).map((c) => ({ ...c, builtin: c.builtin ?? false }))
}

/** Sets a reminder for the owner; 201 with it, 422 `invalid` with each refused field. */
export const createReminder = (reminder: NewReminder) => ask("POST", "/api/v1/reminders", reminder).then(reminderOf)
/** Stops an active reminder; its unread firing stays. 409 `reminder_not_active` once it fired or was stopped. */
export const cancelReminder = (id: string) => ask("POST", `/api/v1/reminders/${encodeURIComponent(id)}/cancel`).then(reminderOf)

/** Marks a firing read; the reminder itself is untouched. */
export const ackFiring = (id: string) => ask("POST", `/api/v1/reminder-firings/${encodeURIComponent(id)}/ack`).then(firingOf)

/**
 * A scheduled task the owner scheduled (crates/bosco/src/web/scheduled_tasks.rs): at each deadline, while the host serves, one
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
  const v = await found<KeepOffer>("/api/v1/displays/offer?" + new URLSearchParams(source))
  if (!v) return null
  return { ...v, recomputed: { ...v.recomputed, reads: v.recomputed.reads ?? [] }, asked: { ...v.asked, reads: v.asked.reads ?? [] }, gone: v.gone ?? [], preview: answerOf(v.preview) }
}
/** Keeps an answer; 422 `invalid` names what is refused, 404 when its conversation is gone. */
export const keepAnswer = (keep: { source: AnswerRef; name: string; place: KeepPlace; mode: KeepMode; question?: string; rhythm?: Rhythm }) => ask("POST", "/api/v1/displays", keep).then(keptDisplayOf)
const keptPath = (id: string) => `/api/v1/displays/${encodeURIComponent(id)}`
export const changeKept = (id: string, change: { name?: string; place?: KeepPlace }) => ask("PATCH", keptPath(id), change).then(keptDisplayOf)
/** Starts reading it again; the list then says what came of it. */
export const refreshKept = (id: string) => ask("POST", `${keptPath(id)}/refresh`).then(keptDisplayOf)
/** Removes it; its question is no longer asked. */
export const removeKept = (id: string) => ask<void>("DELETE", keptPath(id))

/** What the owner schedules: a persona's turn on `goal`, timed as a reminder. */
export type NewScheduledTask = { persona: string; goal: string; title?: string; in_minutes?: number; at?: string; every_minutes?: number }
/** Schedules a scheduled task; 201 with it, 422 `invalid` with each refused field (persona, goal, title, timing, too many active). */
export const createScheduledTask = (scheduled_task: NewScheduledTask) => ask("POST", "/api/v1/scheduled-tasks", scheduled_task).then(scheduledTaskOf)
/** Stops future firings; a task already running goes on. 409 `scheduled_task_not_active` once done or stopped. */
export const stopScheduledTask = (id: string) => ask("POST", `/api/v1/scheduled-tasks/${encodeURIComponent(id)}/stop`).then(scheduledTaskOf)
