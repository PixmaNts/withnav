import { ask, EngineError, type Method } from "./api"

// The administration contract (`crates/bosco-core/src/api/admin.rs`), read and written with the paired browser
// cookie only. No body here ever carries a secret: a connection reports where its credential comes from, and a key
// is sent once and never read back.

export type AdminCredential = "stored" | "environment" | "missing"

/** Where one capability value comes from: what the provider announced, models.dev, the owner, or nobody (unknown). */
export type CapabilitySource = "provider" | "models_dev" | "owner" | "unknown"
export const CAPABILITIES = ["context_window", "max_output_tokens", "supports_tools", "images", "thinking"] as const
export type CapabilityKey = (typeof CAPABILITIES)[number]
export type CapabilitySources = Partial<Record<CapabilityKey, CapabilitySource>>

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
  models: AdminDiscoveredModel[]
  /** When the listing was taken, ISO. */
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
  web_url: string | null
}

export type AdminAutoTaskSettings = { per_persona: number; total: number; per_hour: number }

export type AdminSettingsState = {
  revision: string
  telegram: AdminTelegramSettings | null
  auto_tasks: AdminAutoTaskSettings
  applies: string
}

/**
 * A connection as `models.json` states it. `headers` holds each stored name with `null`: a value is never read back,
 * a header written with `null` keeps it, and a name left out is dropped.
 */
export type Provider = {
  /** A display name, never sent anywhere. */
  label?: string
  base_url: string
  api_key_env?: string
  headers?: Record<string, string | null>
  connect_timeout_ms: number
  request_timeout_ms: number
  catalog_format?: "omniroute"
  /** A proxy (OmniRoute, LiteLLM): its ids are aliases; an `omniroute` catalogue format counts as one too. */
  proxy?: boolean
  enabled: boolean
}

/** One model, named `provider/model`. */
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
  /** `preserve` or `omit`. */
  reasoning_history?: string
  /** The effort variants this alias declares: the form shows their names and sends the bodies back unchanged. */
  variants?: Record<string, Record<string, unknown>>
  default_variant?: string
  enabled: boolean
  capability_sources?: CapabilitySources
}

export type Catalogue = { providers: Record<string, Provider>; models: ModelDraft[] }

/** A connection as the form edits it: its identifier is typed there. */
export type ProviderDraft = Provider & { id: string }

export type Assignment = { model: string; variant?: string }

export type Assignments = {
  default_agent: string
  agents: Record<string, Assignment>
  layers: Record<string, Assignment>
  /** The model new workflow versions decide with when their decide step names none; absent for the built-in one. */
  workflow_decision?: string
}

/** The two documents as a write sends them back, and what the service computes about them. */
export type AdminState = {
  revision: string
  catalogue: Catalogue
  assignments: Assignments
  /** Where each connection's key comes from. */
  credentials: Record<string, AdminCredential>
  /** Who names each alias: `agents.<role>`, `layers.<layer>`, `workflow_decision`, `persona <id>`, `workflow <id>`. */
  used_by: Record<string, string[]>
  /** The declared aliases their connection's last listing no longer announces. */
  gone: string[]
  workflow_decision_default: string
  /** When the files were last written. */
  changed_at?: string
}

/** An empty set of layers is not written. */
export const adminState = (state: AdminState): AdminState =>
  ({ ...state, assignments: { ...state.assignments, layers: state.assignments.layers ?? {} } })

const writeState = (path: string, body: unknown) =>
  ask<AdminState>("POST", path, body, { receipt: (state) => !!state.assignments }).then(adminState)

/** The whole administration state: providers, models, assignments, and whether the files still match. */
export const getAdmin = (signal?: AbortSignal) => ask<AdminState>("GET", "/api/v1/admin", undefined, { signal }).then(adminState)

/**
 * Replace the catalogue document at `revision`. `confirmRedirect` is the owner's explicit consent
 * when the write moves a connection whose key is stored to another base URL: without it the engine
 * refuses that edit, because a stored secret must never be redirected by an edit alone.
 */
export const writeCatalogue = (revision: string, catalogue: Catalogue, confirmRedirect = false) =>
  writeState("/api/v1/admin/catalogue", { revision, catalogue, confirm_redirect: confirmRedirect })

/** Replace the assignments at `revision`. */
export const writeAssignments = (revision: string, assignments: Assignments) => writeState("/api/v1/admin/assignments", { revision, assignments })

const connection = (provider: string) => `/api/v1/admin/providers/${encodeURIComponent(provider)}`
const model = (alias: string) => `/api/v1/admin/models/${encodeURIComponent(alias)}`

/**
 * Store one connection's key once. `api_key` is never read back. Replacing the key of the same
 * connection is a rotation and needs nothing else; moving a stored key to another address is
 * consented to when the catalogue is saved, not here.
 */
export const storeAdminKey = (provider: string, api_key: string) =>
  ask<{ credential: string; replaced: boolean }>("POST", `${connection(provider)}/key`, { api_key })

/** Forget one connection's stored key. */
export const clearAdminKey = (provider: string) => ask<void>("POST", `${connection(provider)}/key/clear`)

/** The models one connection announces: asks the provider, and the host keeps the list. */
export const discoverModels = (provider: string) => ask<AdminDiscovery>("GET", `${connection(provider)}/models`)

/** The provider presets the engine knows: a starting point for a new connection, never a new wire protocol. */
export const getPresets = () => ask<AdminPreset[]>("GET", "/api/v1/admin/presets")

/** What models.dev knows of one alias. Writes nothing: the owner accepts it through the catalogue save. */
export const suggestCapabilities = (alias: string) => ask<AdminCapabilitySuggestion>("POST", `${model(alias)}/capability-suggestion`)

/** One connectivity probe: the model list is requested, nothing is stored. */
export const testConnection = (provider: string) => ask<AdminConnectionTest>("POST", `${connection(provider)}/test`)

/** Why a decision test failed; the service never sends the provider's own words. */
export type DecisionTestReason =
  | "unknown_alias" | "not_decision_model" | "disabled" | "no_key" | "timeout" | "invalid_answer" | "wrong_answer" | "provider_unavailable"

export type AdminDecisionTest = { alias: string; ok: boolean; elapsed_ms: number; reason?: DecisionTestReason }

/** Ask one saved decision model the service's fixed test question. */
export const testDecisionModel = (alias: string) => ask<AdminDecisionTest>("POST", `${model(alias)}/decision-test`)

/** What would break if `alias` were removed. */
export const modelUsage = (alias: string) => ask<AdminModelUsage>("GET", "/api/v1/admin/models/usage?alias=" + encodeURIComponent(alias))

/** An approved workflow a replacement leaves as it is: `one_shot_past` (nothing left to run) or `proposal_refused` (no proposal could be made). */
export type ReplacementExclusion = { workflow: string; reason: string }

/** What replacing a model would change, read without writing anything. */
export type ReplacementPreview = AdminModelUsage & { not_changed: ReplacementExclusion[] }

/** A replacement as it was written: what changed, the workflow versions proposed, and the token that undoes it. */
export type ReplacementDone = { revision: string; changed: AdminModelUsage; proposals: string[]; not_changed: ReplacementExclusion[]; undo_token: string }

export type ReplacementUndone = { revision: string }

/** What replacing `alias` by `to` would change. Writes nothing. */
export const previewReplacement = (alias: string, to: string, variant: string | null) =>
  ask<ReplacementPreview>("POST", `${model(alias)}/replace-preview`, { to, variant })

/** Replaces `alias` by `to` in the roles, personas and workflows that name it; `revision` is the one the page read. */
export const applyReplacement = (alias: string, to: string, variant: string | null, revision: string) =>
  ask<ReplacementDone>("POST", `${model(alias)}/replace`, { to, variant, revision })

/** Restores what one replacement changed; the token is single-use and lives ten minutes. */
export const undoReplacement = (token: string) => ask<ReplacementUndone>("POST", `/api/v1/admin/models/replace/${encodeURIComponent(token)}/undo`)

/** The owner's named secrets and the vault state, never their values. */
export const listAdminSecrets = () => ask<AdminSecrets>("GET", "/api/v1/admin/secrets")

/** What a secret change could not put in service: the former connection stays for it. */
export type SecretApplied = {
  telegram_problem?: string
  not_in_service?: { persona: string; server: string | null; why: string; kept_former: boolean }[]
}

/** Store one named secret once; its value is never read back. */
export const storeAdminSecret = async (name: string, value: string) =>
  (await ask<SecretApplied | null>("PUT", `/api/v1/admin/secrets/${encodeURIComponent(name)}`, { value })) ?? {}

/** Forget one named secret. One in use answers `secret_in_use` until `confirmed`. */
export const deleteAdminSecret = (name: string, confirmed = false) =>
  ask<void>("DELETE", `/api/v1/admin/secrets/${encodeURIComponent(name)}${confirmed ? "?confirm=true" : ""}`)

/** The Telegram settings (when `telegram.json` exists), the automatic-task bounds and their revision. */
export const getAdminSettings = () => ask<AdminSettingsState>("GET", "/api/v1/admin/settings")

/** Replace both settings sections at the revision read. */
export const writeAdminSettings = (revision: string, telegram: AdminTelegramSettings | null, auto_tasks: AdminAutoTaskSettings) =>
  ask<AdminSettingsState>("PUT", "/api/v1/admin/settings", { revision, telegram, auto_tasks })

export type AdminZone = { name: string; offset_minutes: number }

/** The owner's zone, the zones he may choose and the enabled workflows whose schedule keeps another one. */
export type AdminTimeZone = {
  revision: string
  timezone: string
  zones: AdminZone[]
  differing: { id: string; timezone: string }[]
}

export const getAdminTimeZone = () => ask<AdminTimeZone>("GET", "/api/v1/admin/timezone")

/** Save the zone at the revision read; it applies at once. */
export const writeAdminTimeZone = (revision: string, timezone: string) => ask<AdminTimeZone>("PUT", "/api/v1/admin/timezone", { revision, timezone })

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

export const getPublicAccess = () => ask<AdminPublicAccess>("GET", "/api/v1/admin/public-access")

/** Save both at the revision read, for the next start; `null` and an empty list remove them. */
export const writePublicAccess = (revision: string, public_origin: string | null, trusted_proxies: string[]) =>
  ask<AdminPublicAccess>("PUT", "/api/v1/admin/public-access", { revision, public_origin, trusted_proxies })

/** How long the detail of finished runs is kept, the last purge, and the runs erased so far. */
export type AdminRetention = {
  revision: number
  enabled: boolean
  days: number
  last_purge: { at: string; runs: number } | null
  erased_runs: number
}

/** The saved setting, or the number of runs it would erase at once and that the owner has not agreed to yet. */
export type RetentionSaved = { saved: AdminRetention } | { unconfirmed: number }

export const getRetention = () => ask<AdminRetention>("GET", "/api/v1/admin/retention")

/** Save the setting at the revision read; `confirmedRuns` is the number of runs the owner agreed to erase at once. */
export async function writeRetention(revision: number, enabled: boolean, days: number, confirmedRuns: number): Promise<RetentionSaved> {
  try {
    return { saved: await ask<AdminRetention>("PUT", "/api/v1/admin/retention", { revision, enabled, days, confirmed_runs: confirmedRuns }) }
  } catch (error) {
    const runs = error instanceof EngineError && error.code === "retention_unconfirmed" ? Number(error.fields[0]?.message) : 0
    if (Number.isSafeInteger(runs) && runs > 0) return { unconfirmed: runs }
    throw error
  }
}

// Administration › Mises à jour (`crates/bosco/API.md`, /api/v1/admin/update). The page reads whether this host
// may update itself and the release offered, starts the install, and follows the helper's steps; the helper itself
// runs apart from the service, so the page keeps reading its status across the restart.

/** Why this host never updates itself. */
export type UpdateDisabledReason = "dev_build" | "nix_package" | "no_release_key" | "not_under_service"

export type UpdateChannel =
  | { state: "enabled" }
  | { state: "disabled"; reason: UpdateDisabledReason | string; detail: string }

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
  restored?: { pointer: boolean; previous_running: boolean }
  /** Where `bin/current` points once the helper stopped, as read from the disk. */
  pointer?: string
  /** An in-progress step whose helper no longer runs: it will never move, and the install is offered again. */
  stale?: boolean
  updated_at?: string
}

const objectValue = (value: unknown): Record<string, unknown> | undefined =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : undefined
const str = (value: unknown) => (typeof value === "string" ? value : undefined)
const num = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? value : undefined)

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
    restored: restored ? { pointer: restored.pointer === true, previous_running: restored.previous_running === true } : undefined,
  }
}

/** Whether this host may update itself and the release offered; `refresh` asks the releases API again. */
export async function getUpdate(refresh = false): Promise<UpdateView> {
  const view = updateView(await ask("GET", refresh ? "/api/v1/admin/update?refresh=1" : "/api/v1/admin/update"))
  if (view) return view
  throw new EngineError(200, "réponse illisible")
}

/** Start installing `version`, the release offered: the service answers with the first step. */
export async function installUpdate(version: string): Promise<UpdateStatus> {
  const status = updateStatus(await ask("POST", "/api/v1/admin/update/install", { version }))
  if (status) return status
  const unreadable = new EngineError(200, "réponse illisible")
  unreadable.unknown = true
  throw unreadable
}

/** Where the running update stands, `idle` when none was started. */
export async function getUpdateStatus(): Promise<UpdateStatus> {
  const status = updateStatus(await ask("GET", "/api/v1/admin/update/status"))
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

const telegram = <T = AdminTelegramState>(method: Method, path = "", body?: unknown) => ask<T>(method, `/api/v1/admin/telegram${path}`, body)

export const getAdminTelegram = () => telegram("GET")

export const writeAdminTelegram = (revision: string, channel: AdminTelegramChannel) => telegram("PUT", "", { revision, ...channel })

export const storeTelegramToken = (token: string, confirmed = false) =>
  telegram<TelegramTokenApplied>("PUT", `/token${confirmed ? "?confirm=true" : ""}`, { token })

export const removeTelegramToken = (confirmed = false) => telegram<TelegramTokenApplied>("DELETE", `/token${confirmed ? "?confirm=true" : ""}`)

/** The screen's state once a token changed, with the servers naming it that could not take it. */
export type TelegramTokenApplied = AdminTelegramState & Pick<SecretApplied, "not_in_service">

/** What a `secret_in_use` refusal says, one diagnostic each: its code says what names the secret. */
export function secretUsers(error: EngineError): string {
  const used = error.fields.filter((f) => f.code !== "unreadable").map(({ code, message: named }) =>
    (code === "server" ? `serveur MCP ${named}` : code === "app" ? `app « ${named} »` : code === "agent" ? `agent extérieur « ${named} »` : named))
  const unread = error.fields.filter((f) => f.code === "unreadable").map((f) => f.message)
  return [
    used.length ? `Il est utilisé par : ${used.join(", ")}. Ces connexions seront touchées.` : "",
    unread.length ? `Impossible de vérifier ce qui le nomme : ${unread.join(", ")}.` : "",
  ].filter(Boolean).join(" ")
}

/** `getMe`: nothing is sent to anyone. */
export const testTelegram = () => telegram<{ ok: boolean; bot?: string; reason?: TelegramProbeFailure }>("POST", "/test")

/** Who wrote to the bot; only while the channel is stopped. */
export const detectTelegram = (code: string) =>
  telegram<{ ok: boolean; reason?: TelegramProbeFailure; candidates: AdminTelegramCandidate[] }>("POST", "/detect", { code })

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

export const getConversationSettings = () => ask<ConversationSettingsState>("GET", "/api/v1/admin/conversations")

export const writeConversationSettings = (write: ConversationSettingsWrite) => ask<ConversationSettingsState>("PUT", "/api/v1/admin/conversations", write)

/** The one answer that holds the webhook source's token. */
export type WebhookCreated = { token: string; generation: number; workflow: string; path: string }

/** Create the webhook source, or (with `generation`) replace its token for another new workflow. */
export const createWebhookSource = (workflow: string, generation: number | null) =>
  ask<WebhookCreated>("POST", "/api/v1/sources/webhook", generation === null ? { workflow, replace: false } : { workflow, replace: true, generation })

export type NotIncluded = { kind: string; path: string }
export type AdminBackup = { not_included: NotIncluded[]; name: string; automatic: boolean; created_at: string | null; size_bytes: number; complete: boolean; other_version: boolean; restore_command: string }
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

export const listBackups = () => ask<AdminBackups>("GET", "/api/v1/admin/backups")

/** Save when the nightly backups are written and how many are kept, at the revision read. */
export const writeAutomaticBackups = ({ revision, enabled, at, keep }: AutomaticBackupsWrite) =>
  ask<void>("PUT", "/api/v1/admin/backups", { revision, enabled, at, keep })

export const createBackup = () => ask<void>("POST", "/api/v1/admin/backups")

export const deleteBackup = (name: string) => ask<void>("DELETE", `/api/v1/admin/backups/${encodeURIComponent(name)}`)

/** One paired browser; `name` is `null` when the service does not know it. */
export type AdminDevice = { id: string; name: string | null; paired_at: string; last_used_at: string | null; expires_at: string; current: boolean; opened_with?: string | null; opened_from?: string | null; last_from?: string | null }
export type AdminDevices = { devices: AdminDevice[]; pending_links: { id: string; expires_in_seconds: number }[] }
/** The one answer that holds a pairing link's code. */
export type PairingLink = { id: string; code: string; expires_in_seconds: number }

const DEVICES = "/api/v1/admin/devices"

export const listDevices = () => ask<AdminDevices>("GET", DEVICES)

/** The one answer that holds the link's code. */
export const createPairingLink = () => ask<PairingLink>("POST", `${DEVICES}/links`)

export const cancelPairingLink = (id: string) => ask<void>("DELETE", `${DEVICES}/links/${encodeURIComponent(id)}`)

export const disconnectDevice = (id: string) => ask<void>("DELETE", `${DEVICES}/${encodeURIComponent(id)}`)

/** Disconnects every browser but this one and cancels every pending link; returns how many browsers. */
export const disconnectOtherDevices = async () => (await ask<{ disconnected: number }>("POST", `${DEVICES}/disconnect-others`)).disconnected

/** The password as the owner's page may know it: never the e-mail. */
export type AdminPassword = { on: boolean; allowed_here: boolean; current_password_needed: boolean; replace_seconds_left: number | null }
/** The identity provider: never its secret, nor the identity linked. `problem` says why a linked one signs nobody in. */
export type AdminOidc = {
  configured: boolean; linked: boolean; issuer: string | null; client_id: string | null; name: string | null; problem: string | null; allowed_here: boolean; callback: string | null
}
export type AdminSignIn = { password: AdminPassword; oidc: AdminOidc }

const SIGN_IN = "/api/v1/admin/sign-in"

export const getSignIn = () => ask<AdminSignIn>("GET", SIGN_IN)

/** Turns the password on or changes it; returns how many other browsers were disconnected. */
export const setSignInPassword = async (account: { email?: string; password: string; current_password?: string }) =>
  (await ask<{ disconnected: number }>("PUT", `${SIGN_IN}/password`, account)).disconnected

export const turnPasswordOff = (current_password?: string) => ask<void>("POST", `${SIGN_IN}/password/off`, { current_password })

export const saveOidc = (settings: { issuer: string; client_id: string; client_secret?: string; name?: string; current_password?: string }) =>
  ask<void>("PUT", `${SIGN_IN}/oidc`, settings)

/** What is wrong with a provider's address, both `null` for nothing. */
export const checkOidc = (issuer: string) => ask<{ problem: string | null; detail: string | null }>("POST", `${SIGN_IN}/oidc/check`, { issuer })

/** Start linking the owner's identity; returns where the browser goes for that. */
export const linkOidc = async (proof: { current_password?: string }) => (await ask<{ location: string }>("POST", `${SIGN_IN}/oidc/link`, proof)).location

/** Forget the provider; returns whether its secret had to stay in the vault. */
export const turnOidcOff = async (proof: { current_password?: string }) => (await ask<{ secret_left: boolean }>("POST", `${SIGN_IN}/oidc/off`, proof)).secret_left
