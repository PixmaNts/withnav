import { EngineError } from "./api"

// The administration contract (`crates/assistant-api/src/admin.rs`), read and written with the paired browser
// cookie only. No body here ever carries a secret: a connection reports where its credential comes from, and a key
// is sent once and never read back.

export type AdminCredential = "stored" | "environment" | "missing"

export type AdminProvider = {
  id: string
  label?: string
  base_url: string
  api_key_env?: string
  /** The header names this connection adds; never the values. */
  header_names: string[]
  connect_timeout_ms: number
  request_timeout_ms: number
  catalog_format?: string
  /** A connection to a proxy (OmniRoute, LiteLLM): its ids are aliases, so what they hide cannot be known. */
  proxy?: boolean
  enabled: boolean
  credential: AdminCredential | string
  models: number
}

/** Where one capability value comes from: what the provider announced, models.dev, the owner, or nobody (unknown). */
export type CapabilitySource = "provider" | "models_dev" | "owner" | "unknown"
export const CAPABILITIES = ["context_window", "max_output_tokens", "supports_tools", "images", "thinking"] as const
export type CapabilityKey = (typeof CAPABILITIES)[number]
export type CapabilitySources = Partial<Record<CapabilityKey, CapabilitySource>>

export type AdminModel = {
  alias: string
  provider: string
  model: string
  label?: string
  api: string
  context_window?: number
  max_input_tokens?: number
  max_message_tokens?: number
  max_output_tokens?: number
  supports_tools: boolean
  supports_parallel_tool_calls?: boolean
  images?: boolean
  thinking?: string
  /** `preserve` or `omit`; absent means the runtime's own default. */
  reasoning_history?: string
  /** The effort variants this alias declares, verbatim: the form shows their names and sends the bodies back unchanged. */
  variants: Record<string, Record<string, unknown>>
  default_variant?: string
  enabled: boolean
  provider_enabled: boolean
  used_by: string[]
  /** Absent when the engine predates provenance: every present value then counts as typed by the owner. */
  capability_sources?: CapabilitySources
}

/** A declared model its provider's last successful listing no longer announces. */
export type AdminGoneModel = { alias: string; provider: string; model: string; used_by: string[] }

export type AdminAssignment = { role: string; model: string; variant?: string }

export type AdminState = {
  revision: number
  providers: AdminProvider[]
  models: AdminModel[]
  agents: AdminAssignment[]
  layers: AdminAssignment[]
  default_agent: string
  /** The model new workflow versions decide with when their decide step names none; `null` means the built-in default. */
  workflow_decision: string | null
  /** What the built-in default is, so the screen can name it next to the empty choice. */
  workflow_decision_default: string
  /** Why the first import of existing files did not succeed, when it did not: a write that replaces them needs confirmation. */
  import_problem: string | null
  last_change?: { revision: number; at: string; actor: string }
  files_in_sync: boolean
  gone_models: AdminGoneModel[]
}

export type AdminDiscoveredModel = {
  id: string
  /** The group the engine sorts the id into: before the first `/`, else before the first `-`, else the whole id. */
  prefix: string
  context_window?: number
  /** What a proxy states instead: one alias may reach several models, so the owner confirms it. */
  proxy_context_window?: number
  max_output_tokens?: number
  supports_tools: boolean
  effort_tiers?: string[]
  declared: boolean
}

export type AdminDiscovery = {
  provider: string
  ok: boolean
  status?: number
  error?: string
  models: AdminDiscoveredModel[]
  /** When the snapshot was taken, ISO; absent on a failure. */
  fetched_at?: string
  /** Ids announced now and not in the previous snapshot; the first success reports every id. */
  new: string[]
  /** Ids of the previous snapshot no longer announced. */
  gone: string[]
}

/** A ready-made provider configuration. An empty `base_url` asks the owner for the address. */
export type AdminPreset = {
  id: string
  label: string
  protocol: string
  api: string
  base_url: string
  api_key_env?: string
  catalog_format?: string
  proxy: boolean
}

/** What models.dev offers for one alias; nothing of it is stored until the owner accepts it through the catalogue save. */
export type AdminCapabilitySuggestion = {
  context_window?: number
  max_output_tokens?: number
  supports_tools?: boolean
  images?: boolean
  thinking?: string
}

export type AdminConnectionTest = {
  provider: string
  ok: boolean
  status?: number
  models?: number
  /** The service's own English words, for whoever needs the detail. */
  error?: string
  reason?: "no_key" | "unusable" | "unreachable" | "timeout" | "status" | "not_a_list" | "too_large"
  elapsed_ms: number
}

export type AdminModelUsage = {
  alias: string
  roles: string[]
  personas: string[]
  workflows: string[]
  conversations: number
}

/** One named secret, never its value. */
export type AdminSecretItem = { name: string; set_at: string }

/** The named secrets and the vault state (`unlocked`, `locked:key_missing`, `locked:key_wrong`). */
export type AdminSecrets = { items: AdminSecretItem[]; state: string }

export type AdminTelegramSettings = {
  quiet_start: string
  quiet_end: string
  notify_enabled: boolean
  max_per_hour: number
  web_url: string | null
  digest_at: string | null
}

export type AdminAutoTaskSettings = { per_persona: number; total: number; per_hour: number }

export type AdminSettingsState = {
  revision: string
  telegram: AdminTelegramSettings | null
  auto_tasks: AdminAutoTaskSettings
  applies: string
}

/** One connection as the screen edits it: the document's own shape, plus what the runtime does not keep. */
export type ProviderDraft = {
  id: string
  label?: string
  base_url: string
  api_key_env?: string
  connect_timeout_ms: number
  request_timeout_ms: number
  catalog_format?: "omniroute"
  /** Sent only when `true`; the engine also counts an `omniroute` catalogue format as a proxy. */
  proxy?: boolean
  enabled: boolean
  /**
   * Extra headers. The state exposes only their names, never their values, so the form cannot send
   * them back: it holds new values only. Without `keep_headers` it means "keep the stored ones" when
   * `undefined` and clears them when `{}`.
   */
  headers?: Record<string, string>
  /** Stored headers to keep by name beside `headers`; in a draft, `undefined` means all of them. */
  keep_headers?: string[]
  /** The header names this connection already has, as the state reports them (read-only). */
  header_names?: string[]
}

/** One model as the screen edits it. */
export type ModelDraft = {
  provider: string
  model: string
  label?: string
  api: "chat" | "fim" | "systemone"
  context_window?: number
  max_input_tokens?: number
  max_message_tokens?: number
  max_output_tokens?: number
  /** Absent means unknown: it is never written as `false`, which would claim the model cannot call tools. */
  supports_tools?: boolean
  supports_parallel_tool_calls?: boolean
  images?: boolean
  thinking?: string
  reasoning_history?: string
  variants?: Record<string, Record<string, unknown>>
  default_variant?: string
  enabled: boolean
  capability_sources?: CapabilitySources
}

/** The catalogue document the screen sends: exactly what the engine validates. */
export type CatalogueDocument = {
  version: 1
  providers: Record<string, Omit<ProviderDraft, "id">>
  models: ModelDraft[]
}

export type AssignmentsDocument = {
  version: 1
  default_agent: string
  /** Omitted when the owner keeps the built-in default. */
  workflow_decision?: string
  agents: Record<string, { model: string; variant?: string }>
  layers: Record<string, { model: string; variant?: string }>
}

const objectValue = (value: unknown): Record<string, unknown> | undefined =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : undefined
const str = (value: unknown) => (typeof value === "string" ? value : undefined)
const num = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? value : undefined)
const strings = (value: unknown) => (Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [])

function provider(v: unknown): AdminProvider | null {
  const o = objectValue(v)
  if (!o || typeof o.id !== "string" || typeof o.base_url !== "string") return null
  return {
    id: o.id, label: str(o.label), base_url: o.base_url, api_key_env: str(o.api_key_env),
    header_names: strings(o.header_names), connect_timeout_ms: num(o.connect_timeout_ms) ?? 0,
    request_timeout_ms: num(o.request_timeout_ms) ?? 0, catalog_format: str(o.catalog_format), proxy: o.proxy === true,
    enabled: o.enabled === true, credential: str(o.credential) ?? "missing", models: num(o.models) ?? 0,
  }
}

const SOURCES: readonly string[] = ["provider", "models_dev", "owner", "unknown"]

function capabilitySources(v: unknown): CapabilitySources | undefined {
  const o = objectValue(v)
  if (!o) return undefined
  const sources: CapabilitySources = {}
  for (const key of CAPABILITIES) {
    const source = o[key]
    if (typeof source === "string" && SOURCES.includes(source)) sources[key] = source as CapabilitySource
  }
  return sources
}

function model(v: unknown): AdminModel | null {
  const o = objectValue(v)
  if (!o || typeof o.alias !== "string") return null
  return {
    alias: o.alias, provider: str(o.provider) ?? "", model: str(o.model) ?? "", label: str(o.label),
    api: str(o.api) ?? "chat", context_window: num(o.context_window), max_input_tokens: num(o.max_input_tokens),
    max_message_tokens: num(o.max_message_tokens),
    max_output_tokens: num(o.max_output_tokens), supports_tools: o.supports_tools === true,
    supports_parallel_tool_calls: typeof o.supports_parallel_tool_calls === "boolean" ? o.supports_parallel_tool_calls : undefined,
    images: typeof o.images === "boolean" ? o.images : undefined,
    thinking: str(o.thinking), reasoning_history: str(o.reasoning_history),
    variants: objectValue(o.variants) as Record<string, Record<string, unknown>> | undefined ?? {}, default_variant: str(o.default_variant), enabled: o.enabled === true,
    provider_enabled: o.provider_enabled === true, used_by: strings(o.used_by), capability_sources: capabilitySources(o.capability_sources),
  }
}

function goneModel(v: unknown): AdminGoneModel | null {
  const o = objectValue(v)
  if (!o || typeof o.alias !== "string") return null
  return { alias: o.alias, provider: str(o.provider) ?? "", model: str(o.model) ?? "", used_by: strings(o.used_by) }
}

function assignment(v: unknown): AdminAssignment | null {
  const o = objectValue(v)
  if (!o || typeof o.role !== "string" || typeof o.model !== "string") return null
  return { role: o.role, model: o.model, variant: str(o.variant) }
}

export function adminState(v: unknown): AdminState | null {
  const o = objectValue(v)
  if (!o || typeof o.revision !== "number") return null
  const change = objectValue(o.last_change)
  return {
    revision: o.revision,
    providers: (Array.isArray(o.providers) ? o.providers : []).map(provider).filter((p): p is AdminProvider => p !== null),
    models: (Array.isArray(o.models) ? o.models : []).map(model).filter((m): m is AdminModel => m !== null),
    agents: (Array.isArray(o.agents) ? o.agents : []).map(assignment).filter((a): a is AdminAssignment => a !== null),
    layers: (Array.isArray(o.layers) ? o.layers : []).map(assignment).filter((a): a is AdminAssignment => a !== null),
    default_agent: str(o.default_agent) ?? "assistant",
    workflow_decision: str(o.workflow_decision) || null,
    workflow_decision_default: str(o.workflow_decision_default) ?? "",
    import_problem: str(o.import_problem) || null,
    last_change: change && typeof change.revision === "number" ? { revision: change.revision, at: str(change.at) ?? "", actor: str(change.actor) ?? "" } : undefined,
    files_in_sync: o.files_in_sync !== false,
    gone_models: (Array.isArray(o.gone_models) ? o.gone_models : []).map(goneModel).filter((g): g is AdminGoneModel => g !== null),
  }
}

export function adminDiscovery(v: unknown): AdminDiscovery | null {
  const o = objectValue(v)
  if (!o || typeof o.provider !== "string") return null
  const models: AdminDiscoveredModel[] = []
  for (const entry of Array.isArray(o.models) ? o.models : []) {
    const m = objectValue(entry)
    if (!m || typeof m.id !== "string") continue
    models.push({
      id: m.id, prefix: str(m.prefix) ?? m.id, context_window: num(m.context_window), proxy_context_window: num(m.proxy_context_window), max_output_tokens: num(m.max_output_tokens),
      supports_tools: m.supports_tools === true, effort_tiers: strings(m.effort_tiers), declared: m.declared === true,
    })
  }
  return {
    provider: o.provider, ok: o.ok === true, status: num(o.status), error: str(o.error), models,
    fetched_at: str(o.fetched_at), new: strings(o.new), gone: strings(o.gone),
  }
}

export function adminPresets(v: unknown): AdminPreset[] | null {
  if (!Array.isArray(v)) return null
  const presets: AdminPreset[] = []
  for (const entry of v) {
    const o = objectValue(entry)
    if (!o || typeof o.id !== "string") continue
    presets.push({
      id: o.id, label: str(o.label) ?? o.id, protocol: str(o.protocol) ?? "openai", api: str(o.api) ?? "chat", base_url: str(o.base_url) ?? "",
      api_key_env: str(o.api_key_env), catalog_format: str(o.catalog_format), proxy: o.proxy === true,
    })
  }
  return presets
}

export function adminSuggestion(v: unknown): AdminCapabilitySuggestion | null {
  const o = objectValue(v)
  if (!o) return null
  const flag = (value: unknown) => (typeof value === "boolean" ? value : undefined)
  const suggestion: AdminCapabilitySuggestion = {
    context_window: num(o.context_window), max_output_tokens: num(o.max_output_tokens), supports_tools: flag(o.supports_tools),
    images: flag(o.images), thinking: str(o.thinking),
  }
  return suggestion
}

export function adminTest(v: unknown): AdminConnectionTest | null {
  const o = objectValue(v)
  if (!o || typeof o.provider !== "string") return null
  return { provider: o.provider, ok: o.ok === true, status: num(o.status), models: num(o.models), error: str(o.error), reason: str(o.reason) as AdminConnectionTest["reason"], elapsed_ms: num(o.elapsed_ms) ?? 0 }
}

export function adminUsage(v: unknown): AdminModelUsage | null {
  const o = objectValue(v)
  if (!o || typeof o.alias !== "string") return null
  return { alias: o.alias, roles: strings(o.roles), personas: strings(o.personas), workflows: strings(o.workflows), conversations: num(o.conversations) ?? 0 }
}

export function adminSecrets(v: unknown): AdminSecrets | null {
  const o = objectValue(v)
  if (!o || !Array.isArray(o.items) || typeof o.state !== "string") return null
  const items: AdminSecretItem[] = []
  for (const entry of o.items) {
    const item = objectValue(entry)
    if (!item || typeof item.name !== "string" || typeof item.set_at !== "string") return null
    items.push({ name: item.name, set_at: item.set_at })
  }
  return { items, state: o.state }
}

function telegramSettings(v: unknown): AdminTelegramSettings | null | undefined {
  if (v === null) return null
  const o = objectValue(v)
  if (!o || typeof o.quiet_start !== "string" || typeof o.quiet_end !== "string"
    || typeof o.notify_enabled !== "boolean" || typeof o.max_per_hour !== "number"
    || (o.web_url !== null && typeof o.web_url !== "string")
    || (o.digest_at !== null && typeof o.digest_at !== "string")) return undefined
  return {
    quiet_start: o.quiet_start,
    quiet_end: o.quiet_end,
    notify_enabled: o.notify_enabled,
    max_per_hour: o.max_per_hour,
    web_url: o.web_url as string | null,
    digest_at: o.digest_at as string | null,
  }
}

function autoTaskSettings(v: unknown): AdminAutoTaskSettings | null {
  const o = objectValue(v)
  if (!o) return null
  const per = num(o.per_persona)
  const total = num(o.total)
  const perHour = num(o.per_hour)
  if (per === undefined || total === undefined || perHour === undefined) return null
  return { per_persona: per, total, per_hour: perHour }
}

export function adminSettingsState(v: unknown): AdminSettingsState | null {
  const o = objectValue(v)
  if (!o || typeof o.revision !== "string") return null
  const telegram = telegramSettings(o.telegram)
  if (telegram === undefined) return null
  const auto_tasks = autoTaskSettings(o.auto_tasks)
  if (!auto_tasks) return null
  return { revision: o.revision, telegram, auto_tasks, applies: str(o.applies) ?? "now" }
}

/** A success whose body cannot be read: what was asked may have been done. */
function unreadable(status: number): EngineError {
  const error = new EngineError(status, "réponse illisible")
  error.unknown = true
  return error
}

/** A refused administration write: the problem's code and one message per diagnostic. */
function adminError(status: number, code: string | undefined, problem: Record<string, unknown> | undefined | null, body: unknown, ok: boolean): EngineError {
  const error = new EngineError(status, code ?? (ok ? "réponse illisible" : null))
  if (problem && Array.isArray(problem.errors)) {
    error.fields = problem.errors.map((entry) => {
      const e = objectValue(entry) ?? {}
      return { path: str(e.path) ?? "", message: `${str(e.code) ?? "invalide"} : ${str(e.message) ?? ""}` }
    })
  }
  // A fresh state comes back with a revision conflict, so the screen can show what changed.
  const state = adminState((objectValue(body) ?? {})["state"])
  if (state) error.state = state
  error.unknown = !ok && problem === null && [502, 503, 504].includes(status)
  return error
}

/** `acts`: the host does more than read for it, so it asks for the header another website cannot send. */
async function readAdmin(path: string, acts = false): Promise<unknown> {
  const response = await fetch(path, { credentials: "same-origin", headers: { accept: "application/json", ...(acts ? { "x-assistant-request": "1" } : {}) } })
  const body: unknown = await response.json().catch(() => null)
  if (!response.ok) {
    const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && objectValue(body) ? objectValue(body)! : null
    throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
  }
  return body
}

async function writeAdmin(path: string, payload: unknown): Promise<AdminState> {
  let response: Response
  try {
    response = await fetch(path, {
      method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(payload),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) {
    const state = adminState(body)
    if (state) return state
    throw unreadable(response.status)
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && objectValue(body) ? objectValue(body)! : null
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

/** The whole administration state: providers, models, assignments, and whether the files still match. */
export async function getAdmin(signal?: AbortSignal): Promise<AdminState> {
  const response = await fetch("/api/v1/admin", { credentials: "same-origin", headers: { accept: "application/json" }, signal })
  const body: unknown = await response.json().catch(() => null)
  const state = response.ok ? adminState(body) : null
  if (state) return state
  const problem = objectValue(body)
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, response.ok)
}

/**
 * Replace the catalogue document at `revision`. `confirmRedirect` is the owner's explicit consent
 * when the write moves a connection whose key is stored to another base URL: without it the engine
 * refuses that edit, because a stored secret must never be redirected by an edit alone.
 * `confirmImport` is the owner's consent to replace existing `models.json`/`config.json` files that
 * the first import could not read: without it the engine refuses, so those files are never lost silently.
 */
export async function writeCatalogue(
  revision: number, catalogue: CatalogueDocument, confirmRedirect = false, confirmImport = false,
): Promise<AdminState> {
  return writeAdmin("/api/v1/admin/catalogue", { revision, catalogue, confirm_redirect: confirmRedirect, confirm_import: confirmImport })
}

/** Replace the assignments document at `revision`. */
export async function writeAssignments(revision: number, assignments: AssignmentsDocument): Promise<AdminState> {
  return writeAdmin("/api/v1/admin/assignments", { revision, assignments })
}

/**
 * Store one connection's key once. `api_key` is never read back. Replacing the key of the same
 * connection is a rotation and needs nothing else; moving a stored key to another address is
 * consented to when the catalogue is saved, not here.
 */
export async function storeAdminKey(provider: string, api_key: string): Promise<{ credential: string; replaced: boolean }> {
  let response: Response
  try {
    response = await fetch(`/api/v1/admin/providers/${encodeURIComponent(provider)}/key`, {
      method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ api_key }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const answer: unknown = await response.json().catch(() => null)
  const stored = objectValue(answer)
  if (response.ok && stored && typeof stored.credential === "string") {
    return { credential: stored.credential, replaced: stored.replaced === true }
  }
  const problem = stored && (response.headers.get("content-type") ?? "").startsWith("application/problem+json") ? stored : null
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, answer, response.ok)
}

/** Forget one connection's stored key; with `only`, unless another key is stored (409 `key_changed`). */
export async function clearAdminKey(provider: string, only?: string): Promise<void> {
  const response = await fetch(`/api/v1/admin/providers/${encodeURIComponent(provider)}/key/clear`, {
    method: "POST", credentials: "same-origin",
    headers: { "x-assistant-request": "1", ...(only !== undefined && { "content-type": "application/json" }) },
    body: only === undefined ? undefined : JSON.stringify({ api_key: only }),
  })
  if (response.ok) return
  const body: unknown = await response.json().catch(() => null)
  const problem = objectValue(body)
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

/** The models one connection announces: asks the provider, and the host keeps the list. */
export async function discoverModels(provider: string): Promise<AdminDiscovery> {
  const discovery = adminDiscovery(await readAdmin(`/api/v1/admin/providers/${encodeURIComponent(provider)}/models`, true))
  if (discovery) return discovery
  throw new EngineError(200, "réponse illisible")
}

/** The provider presets the engine knows: a starting point for a new connection, never a new wire protocol. */
export async function getPresets(): Promise<AdminPreset[]> {
  const presets = adminPresets(await readAdmin("/api/v1/admin/presets"))
  if (presets) return presets
  throw new EngineError(200, "réponse illisible")
}

/** What models.dev knows of one alias. Writes nothing: the owner accepts it through the catalogue save. */
export async function suggestCapabilities(alias: string): Promise<AdminCapabilitySuggestion> {
  const suggestion = adminSuggestion(await writeRaw(`/api/v1/admin/models/${encodeURIComponent(alias)}/capability-suggestion`))
  if (suggestion) return suggestion
  throw new EngineError(200, "réponse illisible")
}

/** One connectivity probe: the model list is requested, nothing is stored. */
export async function testConnection(provider: string): Promise<AdminConnectionTest> {
  const body = await writeRaw(`/api/v1/admin/providers/${encodeURIComponent(provider)}/test`)
  const test = adminTest(body)
  if (test) return test
  throw new EngineError(200, "réponse illisible")
}

/** Why a decision test failed; the service never sends the provider's own words. */
export type DecisionTestReason =
  | "unknown_alias" | "not_decision_model" | "disabled" | "no_key" | "timeout" | "invalid_answer" | "wrong_answer" | "provider_unavailable"

export type AdminDecisionTest = { alias: string; ok: boolean; elapsed_ms: number; reason?: DecisionTestReason }

/** Ask one saved decision model the service's fixed test question. */
export async function testDecisionModel(alias: string): Promise<AdminDecisionTest> {
  const body = objectValue(await writeRaw(`/api/v1/admin/models/${encodeURIComponent(alias)}/decision-test`))
  if (body && typeof body.ok === "boolean") {
    return { alias, ok: body.ok, elapsed_ms: num(body.elapsed_ms) ?? 0, reason: str(body.reason) as DecisionTestReason | undefined }
  }
  throw new EngineError(200, "réponse illisible")
}

/** What would break if `alias` were removed. */
export async function modelUsage(alias: string): Promise<AdminModelUsage> {
  const usage = adminUsage(await readAdmin("/api/v1/admin/models/usage?alias=" + encodeURIComponent(alias)))
  if (usage) return usage
  throw new EngineError(200, "réponse illisible")
}

/** An approved workflow a replacement leaves as it is: `one_shot_past` (nothing left to run) or `proposal_refused` (no card could be made). */
export type ReplacementExclusion = { workflow: string; reason: string }

/** What replacing a model would change, read without writing anything. */
export type ReplacementPreview = AdminModelUsage & { not_changed: ReplacementExclusion[] }

/** A replacement as it was written: what changed, the approval cards proposed for workflows, and the token that undoes it. */
export type ReplacementDone = { revision: number; changed: AdminModelUsage; card_ids: string[]; not_changed: ReplacementExclusion[]; undo_token: string }

/** An undone replacement: the cards withdrawn, and those that could not be (still pending, the owner can refuse them). */
export type ReplacementUndone = { revision: number; withdrawn_card_ids: string[]; failed_card_ids: string[] }

const exclusions = (v: unknown): ReplacementExclusion[] => (Array.isArray(v) ? v : []).flatMap((entry) => {
  const e = objectValue(entry)
  return e && typeof e.workflow === "string" ? [{ workflow: e.workflow, reason: str(e.reason) ?? "" }] : []
})

function replacementPreview(v: unknown): ReplacementPreview | null {
  const usage = adminUsage(v)
  return usage ? { ...usage, not_changed: exclusions(objectValue(v)?.not_changed) } : null
}

function replacementDone(v: unknown): ReplacementDone | null {
  const o = objectValue(v)
  const changed = adminUsage(o?.changed)
  if (!o || !changed || typeof o.undo_token !== "string" || typeof o.revision !== "number") return null
  return { revision: o.revision, changed, card_ids: strings(o.card_ids), not_changed: exclusions(o.not_changed), undo_token: o.undo_token }
}

function replacementUndone(v: unknown): ReplacementUndone | null {
  const o = objectValue(v)
  if (!o || typeof o.revision !== "number") return null
  return { revision: o.revision, withdrawn_card_ids: strings(o.withdrawn_card_ids), failed_card_ids: strings(o.failed_card_ids) }
}

/** What replacing `alias` by `to` would change. Writes nothing. */
export async function previewReplacement(alias: string, to: string, variant: string | null): Promise<ReplacementPreview> {
  const preview = replacementPreview(await writeRaw(`/api/v1/admin/models/${encodeURIComponent(alias)}/replace-preview`, { to, variant }))
  if (preview) return preview
  throw new EngineError(200, "réponse illisible")
}

/** Replaces `alias` by `to` in the roles, personas and workflows that name it; `revision` is the one the page read. */
export async function applyReplacement(alias: string, to: string, variant: string | null, revision: number): Promise<ReplacementDone> {
  const done = replacementDone(await writeRaw(`/api/v1/admin/models/${encodeURIComponent(alias)}/replace`, { to, variant, revision }))
  if (done) return done
  // The write may have happened: the caller reads the state again rather than sending it twice.
  const unreadable = new EngineError(200, "réponse illisible")
  unreadable.unknown = true
  throw unreadable
}

/** Restores what one replacement changed; the token is single-use and lives ten minutes. */
export async function undoReplacement(token: string): Promise<ReplacementUndone> {
  const undone = replacementUndone(await writeRaw(`/api/v1/admin/models/replace/${encodeURIComponent(token)}/undo`))
  if (undone) return undone
  const unreadable = new EngineError(200, "réponse illisible")
  unreadable.unknown = true
  throw unreadable
}

/** The owner's named secrets and the vault state, never their values. */
export async function listAdminSecrets(): Promise<AdminSecrets> {
  const secrets = adminSecrets(await readAdmin("/api/v1/admin/secrets"))
  if (secrets) return secrets
  throw new EngineError(200, "réponse illisible")
}

/** What a secret change could not put in service: the former connection stays for it. */
export type SecretApplied = {
  telegram_problem?: string
  not_in_service?: { persona: string; server: string | null; why: string; kept_former: boolean }[]
}

/** Store one named secret once; its value is never read back. */
export async function storeAdminSecret(name: string, value: string): Promise<SecretApplied> {
  let response: Response
  try {
    response = await fetch(`/api/v1/admin/secrets/${encodeURIComponent(name)}`, {
      method: "PUT", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ value }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  if (response.ok) return response.status === 200 ? ((await response.json()) as SecretApplied) : {}
  const body: unknown = await response.json().catch(() => null)
  const problem = objectValue(body)
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

/** Forget one named secret. One in use answers `secret_in_use` until `confirmed`. */
export async function deleteAdminSecret(name: string, confirmed = false): Promise<void> {
  let response: Response
  try {
    response = await fetch(`/api/v1/admin/secrets/${encodeURIComponent(name)}${confirmed ? "?confirm=true" : ""}`, {
      method: "DELETE", credentials: "same-origin", headers: { "x-assistant-request": "1" },
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  if (response.ok) return
  const body: unknown = await response.json().catch(() => null)
  const problem = objectValue(body)
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

/** The Telegram settings (when `telegram.json` exists), the automatic-task bounds and their revision. */
export async function getAdminSettings(): Promise<AdminSettingsState> {
  const settings = adminSettingsState(await readAdmin("/api/v1/admin/settings"))
  if (settings) return settings
  throw new EngineError(200, "réponse illisible")
}

/** Replace both settings sections at the revision read. */
export async function writeAdminSettings(
  revision: string, telegram: AdminTelegramSettings | null, auto_tasks: AdminAutoTaskSettings,
): Promise<AdminSettingsState> {
  let response: Response
  try {
    response = await fetch("/api/v1/admin/settings", {
      method: "PUT", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ revision, telegram, auto_tasks }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) {
    const settings = adminSettingsState(body)
    if (settings) return settings
    throw unreadable(response.status)
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && objectValue(body) ? objectValue(body)! : null
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

export type AdminZone = { name: string; offset_minutes: number }

/** The owner's zone, the zones he may choose and the enabled workflows whose schedule keeps another one. */
export type AdminTimeZone = {
  revision: string
  timezone: string
  zones: AdminZone[]
  differing: { id: string; timezone: string }[]
}

function adminTimeZone(v: unknown): AdminTimeZone | null {
  const o = objectValue(v)
  if (!o || typeof o.revision !== "string" || typeof o.timezone !== "string" || !Array.isArray(o.zones) || !Array.isArray(o.differing)) return null
  return {
    revision: o.revision,
    timezone: o.timezone,
    zones: o.zones.flatMap((entry) => {
      const zone = objectValue(entry)
      return zone && typeof zone.name === "string" && typeof zone.offset_minutes === "number" ? [{ name: zone.name, offset_minutes: zone.offset_minutes }] : []
    }),
    differing: o.differing.flatMap((entry) => {
      const workflow = objectValue(entry)
      return workflow && typeof workflow.id === "string" && typeof workflow.timezone === "string" ? [{ id: workflow.id, timezone: workflow.timezone }] : []
    }),
  }
}

export async function getAdminTimeZone(): Promise<AdminTimeZone> {
  const state = adminTimeZone(await readAdmin("/api/v1/admin/timezone"))
  if (state) return state
  throw new EngineError(200, "réponse illisible")
}

/** Save the zone at the revision read; it applies at once. */
export async function writeAdminTimeZone(revision: string, timezone: string): Promise<AdminTimeZone> {
  let response: Response
  try {
    response = await fetch("/api/v1/admin/timezone", {
      method: "PUT", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ revision, timezone }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) {
    const state = adminTimeZone(body)
    if (state) return state
    throw new EngineError(response.status, "réponse illisible")
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && objectValue(body) ? objectValue(body)! : null
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

type AdminPublicAccessValues = { public_origin: string | null; trusted_proxies: string[] }

/** The public address and the trusted proxies: saved, and as the running host uses them. */
export type AdminPublicAccess = AdminPublicAccessValues & {
  revision: string
  /** Why the saved values cannot be used, after a hand edit. */
  problem: string | null
  running: AdminPublicAccessValues
  /** The settings the start command gives, which win over the saved ones. */
  from_command: string[]
  listen: string
  /** The origins the page may be open at without a public address. */
  direct_origins: string[]
  restart_needed: boolean
}

function publicAccessValues(v: unknown): AdminPublicAccessValues | null {
  const o = objectValue(v)
  return o && Array.isArray(o.trusted_proxies) ? { public_origin: str(o.public_origin) ?? null, trusted_proxies: o.trusted_proxies.filter((p) => typeof p === "string") } : null
}

function adminPublicAccess(v: unknown): AdminPublicAccess {
  const o = objectValue(v)
  const values = publicAccessValues(v)
  const running = publicAccessValues(o?.running)
  if (!o || !values || !running || typeof o.revision !== "string" || typeof o.listen !== "string" || !Array.isArray(o.from_command) || !Array.isArray(o.direct_origins)) {
    throw new EngineError(200, "réponse illisible")
  }
  return {
    ...values, running, revision: o.revision, listen: o.listen, problem: str(o.problem) ?? null, restart_needed: o.restart_needed === true,
    from_command: o.from_command.filter((name) => typeof name === "string"), direct_origins: o.direct_origins.filter((origin) => typeof origin === "string"),
  }
}

export const getPublicAccess = async () => adminPublicAccess(await readAdmin("/api/v1/admin/public-access"))

/** Save both at the revision read, for the next start; `null` and an empty list remove them. */
export async function writePublicAccess(revision: string, public_origin: string | null, trusted_proxies: string[]): Promise<AdminPublicAccess> {
  let response: Response
  try {
    response = await fetch("/api/v1/admin/public-access", {
      method: "PUT", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ revision, public_origin, trusted_proxies }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) return adminPublicAccess(body)
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && objectValue(body) ? objectValue(body)! : null
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

/** How long the detail of finished runs is kept, the last purge, and the runs erased so far. */
export type AdminRetention = {
  revision: number
  enabled: boolean
  days: number
  last_purge: { at: string; runs: number } | null
  erased_runs: number
  /** Set while nothing is erased because the machine's date cannot be believed; `clock_at` is that date now. */
  suspended: { since: string; trusted_at: string; clock_at: string } | null
}

/** The saved setting, or the number of runs it would erase at once and that the owner has not agreed to yet. */
export type RetentionSaved = { saved: AdminRetention } | { unconfirmed: number }

function adminRetention(v: unknown): AdminRetention | null {
  const o = objectValue(v)
  if (!o || typeof o.revision !== "number" || typeof o.enabled !== "boolean" || typeof o.days !== "number" || typeof o.erased_runs !== "number") return null
  const last = objectValue(o.last_purge)
  const suspended = objectValue(o.suspended)
  return {
    revision: o.revision, enabled: o.enabled, days: o.days, erased_runs: o.erased_runs,
    last_purge: last && typeof last.at === "string" && typeof last.runs === "number" ? { at: last.at, runs: last.runs } : null,
    suspended: suspended && typeof suspended.since === "string" && typeof suspended.trusted_at === "string" && typeof suspended.clock_at === "string"
      ? { since: suspended.since, trusted_at: suspended.trusted_at, clock_at: suspended.clock_at } : null,
  }
}

export async function getRetention(): Promise<AdminRetention> {
  const retention = adminRetention(await readAdmin("/api/v1/admin/retention"))
  if (retention) return retention
  throw new EngineError(200, "réponse illisible")
}

/** Save the setting at the revision read; `confirmedRuns` is the number of runs the owner agreed to erase at once. */
export async function writeRetention(revision: number, enabled: boolean, days: number, confirmedRuns: number): Promise<RetentionSaved> {
  let response: Response
  try {
    response = await fetch("/api/v1/admin/retention", {
      method: "PUT", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ revision, enabled, days, confirmed_runs: confirmedRuns }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) {
    const saved = adminRetention(body)
    if (saved) return { saved }
    throw unreadable(response.status)
  }
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") && objectValue(body) ? objectValue(body)! : null
  if (response.status === 409 && problem?.code === "retention_unconfirmed" && Array.isArray(problem.errors)) {
    const runs = Number(objectValue(problem.errors[0])?.message)
    if (Number.isSafeInteger(runs) && runs > 0) return { unconfirmed: runs }
  }
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

/** Confirm the machine's date the owner was shown: the purge resumes, or `clock_moved` when the clock has left it. */
export async function resumeRetention(clockAt: string): Promise<AdminRetention> {
  const retention = adminRetention(await writeRaw("/api/v1/admin/retention/resume", { clock_at: clockAt }))
  if (retention) return retention
  const unreadable = new EngineError(200, "réponse illisible")
  unreadable.unknown = true
  throw unreadable
}

async function writeRaw(path: string, payload?: unknown): Promise<unknown> {
  let response: Response
  try {
    response = await fetch(path, payload === undefined
      ? { method: "POST", credentials: "same-origin", headers: { "x-assistant-request": "1" } }
      : { method: "POST", credentials: "same-origin", headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(payload) })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) return body
  const problem = objectValue(body)
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

// Administration › Mises à jour (`crates/assistant/API.md`, /api/v1/admin/update). The page reads whether this host
// may update itself and the release offered, starts the install, and follows the helper's steps; the helper itself
// runs apart from the service, so the page keeps reading its status across the restart.

/** Why this host never updates itself. */
export type UpdateDisabledReason = "dev_build" | "nix_package" | "no_release_key" | "not_under_service" | "service_outdated"

export type UpdateChannel =
  | { state: "enabled" }
  | { state: "disabled"; reason: UpdateDisabledReason | string; detail: string; command?: string }

export type UpdateOffer = { version: string; notes: string; published_at: string | null; size: number }

export type UpdateView = {
  current: string
  channel: UpdateChannel
  latest: UpdateOffer | null
  available: boolean
  checked_at: string | null
  error: string | null
}

export type UpdateStep = "idle" | "download" | "signature" | "install" | "restart" | "health" | "done" | "failed"

export type UpdateStatus = {
  step: UpdateStep | string
  version?: string
  from?: string
  failed_step?: UpdateStep | string
  reason?: string
  restored?: { pointer: boolean; database: boolean; previous_running: boolean }
  /** Where `bin/current` points once the helper stopped, as read from the disk. */
  pointer?: string
  /** An in-progress step whose helper no longer runs: it will never move, and the install is offered again. */
  stale?: boolean
  updated_at?: string
}

export function updateView(v: unknown): UpdateView | null {
  const o = objectValue(v)
  const channel = objectValue(o?.channel)
  if (!o || typeof o.current !== "string" || !channel || typeof channel.state !== "string") return null
  const latest = objectValue(o.latest)
  return {
    current: o.current,
    channel: channel.state === "enabled"
      ? { state: "enabled" }
      : { state: "disabled", reason: str(channel.reason) ?? "", detail: str(channel.detail) ?? "", ...(typeof channel.command === "string" ? { command: channel.command } : {}) },
    latest: latest && typeof latest.version === "string"
      ? { version: latest.version, notes: str(latest.notes) ?? "", published_at: str(latest.published_at) ?? null, size: num(latest.size) ?? 0 }
      : null,
    available: o.available === true,
    checked_at: str(o.checked_at) ?? null,
    error: str(o.error) ?? null,
  }
}

export function updateStatus(v: unknown): UpdateStatus | null {
  const o = objectValue(v)
  if (!o || typeof o.step !== "string") return null
  const restored = objectValue(o.restored)
  return {
    step: o.step,
    version: str(o.version), from: str(o.from), failed_step: str(o.failed_step), reason: str(o.reason), updated_at: str(o.updated_at),
    pointer: str(o.pointer), stale: o.stale === true,
    restored: restored ? { pointer: restored.pointer === true, database: restored.database === true, previous_running: restored.previous_running === true } : undefined,
  }
}

/** Whether this host may update itself and the release offered; `refresh` asks the releases API again. */
export async function getUpdate(refresh = false): Promise<UpdateView> {
  const view = updateView(await readAdmin(refresh ? "/api/v1/admin/update?refresh=1" : "/api/v1/admin/update", true))
  if (view) return view
  throw new EngineError(200, "réponse illisible")
}

/** Start installing `version`, the release offered: the service answers with the first step. */
export async function installUpdate(version: string): Promise<UpdateStatus> {
  const status = updateStatus(await writeRaw("/api/v1/admin/update/install", { version }))
  if (status) return status
  const unreadable = new EngineError(200, "réponse illisible")
  unreadable.unknown = true
  throw unreadable
}

/** Where the running update stands, `idle` when none was started. */
export async function getUpdateStatus(): Promise<UpdateStatus> {
  const status = updateStatus(await readAdmin("/api/v1/admin/update/status"))
  if (status) return status
  throw new EngineError(200, "réponse illisible")
}

// The Telegram channel's setup (`/api/v1/admin/telegram`). The bot token is sent once and never read back.

export type TelegramTokenSource = "credential" | "environment" | "secret" | "none"
export type AdminTelegramTopic = { topic: number; persona: string }
export type AdminTelegramForum = { chat_id: number; topics: AdminTelegramTopic[] }
export type AdminTelegramState = {
  revision: string
  configured: boolean
  /** Why the file on disk is refused; the page then does not rewrite it. */
  problem: string | null
  enabled: boolean
  owner_user_id: number | null
  chat_id: number | null
  forum: AdminTelegramForum | null
  token: { source: TelegramTokenSource; editable: boolean; stored: boolean; vault: string; problem: string | null }
  channel_running: boolean
  /** Why the channel did not start, when it should have. */
  start_problem?: string | null
  personas: string[]
}
export type AdminTelegramChannel = {
  enabled: boolean
  owner_user_id: number
  chat_id: number | null
  forum: AdminTelegramForum | null
}
export type TelegramProbeFailure = "no_token" | "token_unreadable" | "unauthorized" | "conflict" | "rate_limited" | "unreachable" | "refused"
export type AdminTelegramCandidate = {
  user_id: number
  name: string
  username: string | null
  chat_id: number
  chat_type: string
  chat_title: string | null
  topic: number | null
  sent_code: boolean
}

function telegramState(v: unknown): AdminTelegramState {
  const o = objectValue(v)
  if (o && typeof o.revision === "string" && objectValue(o.token) && Array.isArray(o.personas)) return o as AdminTelegramState
  throw new EngineError(200, "réponse illisible")
}

async function sendTelegram(method: "PUT" | "DELETE" | "POST", path: string, payload?: unknown): Promise<unknown> {
  let response: Response
  try {
    response = await fetch(`/api/v1/admin/telegram${path}`, {
      method, credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: payload === undefined ? undefined : JSON.stringify(payload),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) return body
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") ? objectValue(body) : undefined
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

export async function getAdminTelegram(): Promise<AdminTelegramState> {
  return telegramState(await readAdmin("/api/v1/admin/telegram"))
}

export async function writeAdminTelegram(revision: string, channel: AdminTelegramChannel): Promise<AdminTelegramState> {
  return telegramState(await sendTelegram("PUT", "", { revision, ...channel }))
}

export async function storeTelegramToken(token: string, confirmed = false): Promise<TelegramTokenApplied> {
  return tokenApplied(await sendTelegram("PUT", `/token${confirmed ? "?confirm=true" : ""}`, { token }))
}

export async function removeTelegramToken(confirmed = false): Promise<TelegramTokenApplied> {
  return tokenApplied(await sendTelegram("DELETE", `/token${confirmed ? "?confirm=true" : ""}`))
}

/** The screen's state once a token changed, with the servers naming it that could not take it. */
export type TelegramTokenApplied = AdminTelegramState & Pick<SecretApplied, "not_in_service">

function tokenApplied(body: unknown): TelegramTokenApplied {
  return { ...telegramState(body), not_in_service: (objectValue(body) as SecretApplied | undefined)?.not_in_service }
}

/** What a `secret_in_use` refusal says, one diagnostic each reading « code : name ». */
export function secretUsers(error: EngineError): string {
  const found = error.fields.map((field) => {
    const [code, ...rest] = field.message.split(" : ")
    return { code, named: rest.join(" : ") }
  })
  const used = found.filter((f) => f.code !== "unreadable")
    .map((f) => (f.code === "server" ? `serveur MCP ${f.named}` : f.code === "extension" ? `extension « ${f.named} »` : f.code === "agent" ? `agent extérieur « ${f.named} »` : f.named))
  const unread = found.filter((f) => f.code === "unreadable").map((f) => f.named)
  return [
    used.length ? `Il est utilisé par : ${used.join(", ")}. Ces connexions seront touchées.` : "",
    unread.length ? `Impossible de vérifier ce qui le nomme : ${unread.join(", ")}.` : "",
  ].filter(Boolean).join(" ")
}

/** `getMe`: nothing is sent to anyone. */
export async function testTelegram(): Promise<{ ok: boolean; bot?: string; reason?: TelegramProbeFailure }> {
  const o = objectValue(await sendTelegram("POST", "/test"))
  if (o && typeof o.ok === "boolean") return o as { ok: boolean; bot?: string; reason?: TelegramProbeFailure }
  throw new EngineError(200, "réponse illisible")
}

/** Who wrote to the bot; only while the channel is stopped. */
export async function detectTelegram(code: string): Promise<{ ok: boolean; reason?: TelegramProbeFailure; candidates: AdminTelegramCandidate[] }> {
  const o = objectValue(await sendTelegram("POST", "/detect", { code }))
  if (o && typeof o.ok === "boolean" && Array.isArray(o.candidates)) {
    return o as { ok: boolean; reason?: TelegramProbeFailure; candidates: AdminTelegramCandidate[] }
  }
  throw new EngineError(200, "réponse illisible")
}

/** The `config.json` settings each conversation reads when it starts. */
export type ConversationValues = { review: string; compaction_writer: string; chunk_tokens: number }
export type ConversationSettingsState = ConversationValues & {
  revision: string
  defaults: ConversationValues
  chunk_tokens_min: number
  set: string[]
  problems: { path: string; message: string }[]
  metacognition_assigned: boolean
  applies: string
}
/** `null` removes the key: the setting returns to its default. */
export type ConversationSettingsWrite = {
  revision: string
  review: string | null
  compaction_writer: string | null
  chunk_tokens: number | null
  confirm_review: boolean
}

function conversationState(v: unknown): ConversationSettingsState {
  const o = objectValue(v)
  if (o && typeof o.revision === "string" && typeof o.review === "string" && typeof o.compaction_writer === "string"
    && typeof o.chunk_tokens === "number" && typeof o.chunk_tokens_min === "number" && objectValue(o.defaults) && Array.isArray(o.set) && Array.isArray(o.problems)) {
    return o as unknown as ConversationSettingsState
  }
  throw unreadable(200)
}

/** One call of an administration route: the parsed body, or the problem as an `EngineError`. */
async function callAdmin(method: "GET" | "POST" | "PUT" | "DELETE", path: string, payload?: unknown): Promise<unknown> {
  let response: Response
  try {
    response = await fetch(path, {
      method, credentials: "same-origin",
      headers: method === "GET" ? { accept: "application/json" } : { "content-type": "application/json", "x-assistant-request": "1" },
      body: payload === undefined ? undefined : JSON.stringify(payload),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) return body
  // `null`, not `undefined`: a gateway status without a problem body is a reply that was lost.
  const problem = (response.headers.get("content-type") ?? "").startsWith("application/problem+json") ? objectValue(body) ?? null : null
  throw adminError(response.status, problem ? str(problem.code) : undefined, problem, body, false)
}

export async function getConversationSettings(): Promise<ConversationSettingsState> {
  return conversationState(await callAdmin("GET", "/api/v1/admin/conversations"))
}

export async function writeConversationSettings(write: ConversationSettingsWrite): Promise<ConversationSettingsState> {
  return conversationState(await callAdmin("PUT", "/api/v1/admin/conversations", write))
}

/** The one answer that holds the webhook source's token. */
export type WebhookCreated = { token: string; generation: number; workflow: string; path: string }

/** Create the webhook source, or (with `generation`) replace its token for another new workflow. */
export async function createWebhookSource(workflow: string, generation: number | null): Promise<WebhookCreated> {
  const request = generation === null ? { workflow, replace: false } : { workflow, replace: true, generation }
  const o = objectValue(await callAdmin("POST", "/api/v1/sources/webhook", request))
  if (o && typeof o.token === "string" && typeof o.generation === "number" && typeof o.workflow === "string" && typeof o.path === "string") {
    return o as unknown as WebhookCreated
  }
  // The source was written and its token is gone with this reply: the outcome is not a refusal.
  const lost = new EngineError(201, "réponse illisible")
  lost.unknown = true
  throw lost
}

export type NotIncluded = { kind: string; path: string }
export type AdminBackup = { not_included: NotIncluded[]; name: string; automatic: boolean; created_at: string | null; size_bytes: number; complete: boolean; restore_command: string }
export type AdminBackups = {
  directory: string
  vault_key_file: string | null
  vault_key_credential: string | null
  not_included: NotIncluded[]
  backups: AdminBackup[]
  /** `null` while `bosco.json` cannot be read. */
  automatic: AutomaticBackups | null
}
export type AutomaticBackupsWrite = { revision: string; enabled: boolean; at: string; keep: number }
/** The nightly backups: their settings, `at` in the owner's zone, and what the last attempts came to. */
export type AutomaticBackups = AutomaticBackupsWrite & {
  running: boolean
  next: string | null
  last_success: string | null
  last_failure: { at: string; reason: string; message: string } | null
}

export async function listBackups(): Promise<AdminBackups> {
  const o = objectValue(await callAdmin("GET", "/api/v1/admin/backups"))
  if (o && typeof o.directory === "string" && Array.isArray(o.backups) && Array.isArray(o.not_included)) return o as unknown as AdminBackups
  throw new EngineError(200, "réponse illisible")
}

/** Save when the nightly backups are written and how many are kept, at the revision read. */
export async function writeAutomaticBackups({ revision, enabled, at, keep }: AutomaticBackupsWrite): Promise<void> {
  if (!objectValue(await callAdmin("PUT", "/api/v1/admin/backups", { revision, enabled, at, keep }))) throw unreadable(200)
}

export async function createBackup(): Promise<void> {
  await callAdmin("POST", "/api/v1/admin/backups")
}

export async function deleteBackup(name: string): Promise<void> {
  await callAdmin("DELETE", `/api/v1/admin/backups/${encodeURIComponent(name)}`)
}

/** One paired browser; `name` is `null` when the service does not know it. */
export type AdminDevice = { id: string; name: string | null; paired_at: string; last_used_at: string | null; expires_at: string; current: boolean; opened_with?: string | null; opened_from?: string | null; last_from?: string | null }
export type AdminDevices = { devices: AdminDevice[]; pending_links: { id: string; expires_in_seconds: number }[] }
/** The one answer that holds a pairing link's code. */
export type PairingLink = { id: string; code: string; expires_in_seconds: number }

const DEVICES = "/api/v1/admin/devices"

export async function listDevices(): Promise<AdminDevices> {
  const o = objectValue(await callAdmin("GET", DEVICES))
  if (o && Array.isArray(o.devices) && Array.isArray(o.pending_links)) return o as unknown as AdminDevices
  throw new EngineError(200, "réponse illisible")
}

export async function createPairingLink(): Promise<PairingLink> {
  const o = objectValue(await callAdmin("POST", `${DEVICES}/links`))
  if (o && typeof o.id === "string" && typeof o.code === "string" && typeof o.expires_in_seconds === "number") return o as unknown as PairingLink
  // The link exists and its code is gone with this reply: the outcome is not a refusal.
  const lost = new EngineError(201, "réponse illisible")
  lost.unknown = true
  throw lost
}

export async function cancelPairingLink(id: string): Promise<void> {
  await callAdmin("DELETE", `${DEVICES}/links/${encodeURIComponent(id)}`)
}

export async function disconnectDevice(id: string): Promise<void> {
  await callAdmin("DELETE", `${DEVICES}/${encodeURIComponent(id)}`)
}

/** Disconnects every browser but this one and cancels every pending link; returns how many browsers. */
export async function disconnectOtherDevices(): Promise<number> {
  const o = objectValue(await callAdmin("POST", `${DEVICES}/disconnect-others`))
  return typeof o?.disconnected === "number" ? o.disconnected : 0
}

/** The password as the owner's page may know it: never the e-mail. */
export type AdminPassword = { on: boolean; allowed_here: boolean; current_password_needed: boolean; replace_seconds_left: number | null }
/** The identity provider: never its secret, nor the identity linked. `problem` says why a linked one signs nobody in. */
export type AdminOidc = {
  configured: boolean; linked: boolean; issuer: string | null; client_id: string | null; name: string | null; problem: string | null; allowed_here: boolean; callback: string | null
}
export type AdminSignIn = { password: AdminPassword; oidc: AdminOidc }

const SIGN_IN = "/api/v1/admin/sign-in"

export async function getSignIn(): Promise<AdminSignIn> {
  const o = objectValue(await callAdmin("GET", SIGN_IN))
  const password = objectValue(o?.password)
  const oidc = objectValue(o?.oidc)
  if (oidc && typeof oidc.configured === "boolean" && password && [password.on, password.allowed_here, password.current_password_needed].every((v) => typeof v === "boolean")) return o as unknown as AdminSignIn
  throw new EngineError(200, "réponse illisible")
}

/** Turns the password on or changes it; returns how many other browsers were disconnected. */
export async function setSignInPassword(account: { email?: string; password: string; current_password?: string }): Promise<number> {
  const o = objectValue(await callAdmin("PUT", `${SIGN_IN}/password`, account))
  return typeof o?.disconnected === "number" ? o.disconnected : 0
}

export async function turnPasswordOff(current_password?: string): Promise<void> {
  await callAdmin("POST", `${SIGN_IN}/password/off`, { current_password })
}

export async function saveOidc(settings: { issuer: string; client_id: string; client_secret?: string; name?: string; current_password?: string }): Promise<void> {
  await callAdmin("PUT", `${SIGN_IN}/oidc`, settings)
}

/** What is wrong with a provider's address, both `null` for nothing. */
export async function checkOidc(issuer: string): Promise<{ problem: string | null; detail: string | null }> {
  const o = objectValue(await callAdmin("POST", `${SIGN_IN}/oidc/check`, { issuer }))
  if (o) return { problem: str(o.problem) ?? null, detail: str(o.detail) ?? null }
  throw new EngineError(200, "réponse illisible")
}

/** Start linking the owner's identity; returns where the browser goes for that. */
export async function linkOidc(proof: { current_password?: string }): Promise<string> {
  const o = objectValue(await callAdmin("POST", `${SIGN_IN}/oidc/link`, proof))
  if (typeof o?.location === "string") return o.location
  throw new EngineError(200, "réponse illisible")
}

/** Forget the provider; returns whether its secret had to stay in the vault. */
export async function turnOidcOff(proof: { current_password?: string }): Promise<boolean> {
  return objectValue(await callAdmin("POST", `${SIGN_IN}/oidc/off`, proof))?.secret_left === true
}
