// The owner's pause and resume of a workflow (crates/assistant/src/web/pause.rs). A preview is read with GET and
// confirmed once with POST; a confirmation whose answer is lost or unclear is never sent again: the page reads the
// preview again and the owner decides again.
import { EngineError } from "./api"

export type PauseAction = "pause" | "resume"
/** The acknowledgement each confirmation must carry, as the server names it. */
export const ACKNOWLEDGE: Record<PauseAction, string> = {
  pause: "pause_does_not_stop_started_runs",
  resume: "resume_may_start_calls_and_costs",
}
export const BLOCKERS = [
  "workflow_not_enabled", "no_active_version", "version_drift", "already_paused",
  "not_paused", "persona_unavailable", "backlog_over_limit", "revision_exhausted",
] as const
export const WARNINGS = [
  "started_may_continue", "legacy_held_not_delivered", "queued_runs", "cancel_requested", "source_stopped",
  "source_not_bound", "persona_unavailable", "runtime_checks_apply",
] as const

export type PauseNotice = { code: string; runs: number | null }
export type PauseRun = { id: string; sequence: string; version: string | null; class: "legacy_held" | "queued" | "started"; cancel_requested: boolean; claim_generation: string }
export type PauseCounts = { total: number; legacy_held: number; queued: number; started: number; cancel_requested: number }
export type PausePreview = {
  action: PauseAction
  workflow: { id: string; state: string; mode: string; active_version: string | null }
  persona: { id: string; exists: boolean; state: string | null } | null
  source: { state: "active" | "stopped"; generation: string; target_matches: boolean; approved: boolean } | null
  control: { paused: boolean; revision: string; watermark: string }
  counts: PauseCounts
  limit: number
  complete: boolean
  runs: PauseRun[]
  /** One French sentence per trigger of this workflow, saying what pausing it does; empty on resume. */
  sentences: string[]
  /** Resume only: the overdue one-shot clock instant, as the approved version wrote it; null when none. */
  clock_once: string | null
  /** Resume only: the cron occurrence instants the next scan would admit, oldest first, UTC RFC 3339. */
  cron_occurrences: string[]
  blockers: PauseNotice[]
  warnings: PauseNotice[]
  acknowledge: string
  /** Held in memory only, to confirm exactly this preview: never rendered, stored or logged. */
  preview_token: string | null
  /** Codes this page does not know: their risk cannot be told, so nothing can be confirmed. */
  unknown: string[]
}

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const count = (v: unknown) => typeof v === "number" && Number.isSafeInteger(v) && v >= 0
const TOKEN = /^[0-9a-f]{64}$/
const DECIMAL = /^\d+$/
const INTEGER = /^-?\d+$/
const strings = (v: unknown): string[] | null => Array.isArray(v) && v.every((x) => typeof x === "string") ? v as string[] : null

const notices = (v: unknown): PauseNotice[] | null => {
  if (!Array.isArray(v)) return null
  const out: PauseNotice[] = []
  for (const n of v) {
    if (!isObject(n) || typeof n.code !== "string" || !(n.runs === null || count(n.runs))) return null
    out.push({ code: n.code, runs: n.runs as number | null })
  }
  return out
}

/** A preview in the exact shape the server sends, or null: a part this page cannot read hides a risk. */
export function parsePausePreview(body: unknown, action: PauseAction, id: string): PausePreview | null {
  if (!isObject(body) || body.action !== action) return null
  const { workflow: w, persona: p, source: s, control: c, counts: n } = body
  if (!isObject(w) || w.id !== id || typeof w.state !== "string" || typeof w.mode !== "string"
    || !(w.active_version === null || typeof w.active_version === "string")) return null
  if (!(p === null || (isObject(p) && typeof p.id === "string" && typeof p.exists === "boolean" && (p.state === null || typeof p.state === "string")))) return null
  if (!(s === null || (isObject(s) && (s.state === "active" || s.state === "stopped") && typeof s.generation === "string"
    && typeof s.target_matches === "boolean" && typeof s.approved === "boolean"))) return null
  if (!isObject(c) || typeof c.paused !== "boolean" || typeof c.revision !== "string" || !DECIMAL.test(c.revision)
    || typeof c.watermark !== "string" || !DECIMAL.test(c.watermark)) return null
  if (!isObject(n) || !["total", "legacy_held", "queued", "started", "cancel_requested"].every((k) => count(n[k]))) return null
  const counts = n as unknown as PauseCounts
  if (counts.legacy_held + counts.queued + counts.started !== counts.total || counts.cancel_requested > counts.total) return null
  if (!count(body.limit) || typeof body.complete !== "boolean" || !Array.isArray(body.runs)) return null
  const limit = body.limit as number
  const runs: PauseRun[] = []
  // The server's 64-bit integers arrive as decimal text and stay text: never through Number, which rounds above 2^53.
  // A legacy held run has no version (held before any pause); a queued or started one runs on its pinned version.
  // Either the other way round is a snapshot this page cannot explain, whatever the counts say.
  const listed = { legacy_held: 0, queued: 0, started: 0, cancel_requested: 0 }
  const ids = new Set<string>()
  for (const r of body.runs) {
    if (!isObject(r) || typeof r.id !== "string" || r.id === "" || typeof r.sequence !== "string" || !INTEGER.test(r.sequence)
      || !(r.version === null || (typeof r.version === "string" && INTEGER.test(r.version)))
      || !(r.class === "legacy_held" || r.class === "queued" || r.class === "started") || typeof r.cancel_requested !== "boolean"
      || typeof r.claim_generation !== "string" || !INTEGER.test(r.claim_generation)) return null
    if ((r.class === "legacy_held") !== (r.version === null)) return null
    if (ids.has(r.id)) return null
    ids.add(r.id)
    listed[r.class] += 1
    if (r.cancel_requested) listed.cancel_requested += 1
    runs.push({ id: r.id, sequence: r.sequence, version: r.version, class: r.class, cancel_requested: r.cancel_requested, claim_generation: r.claim_generation })
  }
  // A complete list names every run the counts count, once, in the same classes ("started" is running or waiting);
  // an incomplete one, above the limit only, names none.
  if (body.complete) {
    if (runs.length !== counts.total || counts.total > limit || listed.legacy_held !== counts.legacy_held || listed.queued !== counts.queued
      || listed.started !== counts.started || listed.cancel_requested !== counts.cancel_requested) return null
  } else if (runs.length !== 0 || counts.total <= limit) return null
  const blockers = notices(body.blockers)
  const warnings = notices(body.warnings)
  if (!blockers || !warnings || body.acknowledge !== ACKNOWLEDGE[action]) return null
  const token = body.preview_token
  if (!(token === null || (typeof token === "string" && TOKEN.test(token)))) return null
  // A token beside a blocker, or no token without one, is a preview this page cannot trust.
  if ((token === null) !== (blockers.length > 0)) return null
  if (!body.complete && token !== null) return null
  const sentences = strings(body.sentences)
  const cron_occurrences = strings(body.cron_occurrences)
  if (!sentences || !cron_occurrences || !(body.clock_once === null || typeof body.clock_once === "string")) return null
  const unknown = [
    ...blockers.filter((b) => !(BLOCKERS as readonly string[]).includes(b.code)),
    ...warnings.filter((x) => !(WARNINGS as readonly string[]).includes(x.code)),
  ].map((x) => x.code)
  return {
    action, workflow: { id: w.id, state: w.state, mode: w.mode, active_version: w.active_version },
    persona: p === null ? null : { id: p.id as string, exists: p.exists as boolean, state: p.state as string | null },
    source: s === null ? null : { state: s.state as "active" | "stopped", generation: s.generation as string, target_matches: s.target_matches as boolean, approved: s.approved as boolean },
    control: { paused: c.paused, revision: c.revision, watermark: c.watermark },
    counts: { total: counts.total, legacy_held: counts.legacy_held, queued: counts.queued, started: counts.started, cancel_requested: counts.cancel_requested },
    limit, complete: body.complete, runs, sentences, clock_once: body.clock_once, cron_occurrences, blockers, warnings, acknowledge: body.acknowledge as string,
    preview_token: token as string | null, unknown,
  }
}

/** Whether this preview can be confirmed as shown: complete, readable, known, with its token. */
export const confirmable = (p: PausePreview) => p.preview_token !== null && p.complete && p.blockers.length === 0 && p.unknown.length === 0

async function problemCode(response: Response): Promise<string | null> {
  if (!(response.headers.get("content-type") ?? "").startsWith("application/problem+json")) return null
  try {
    const body: unknown = await response.json()
    return isObject(body) && typeof body.code === "string" ? body.code : null
  } catch { return null }
}

/** What `action` would do now on workflow `id`; null for 404. */
export async function getPausePreview(id: string, action: PauseAction): Promise<PausePreview | null> {
  let response: Response
  try {
    response = await fetch(`/api/v1/workflows/${encodeURIComponent(id)}/pause?action=${action}`, {
      credentials: "same-origin", cache: "no-store", headers: { accept: "application/json" },
    })
  } catch { throw new EngineError(null, null) }
  if (response.status === 404) return null
  if (!response.ok) throw new EngineError(response.status, await problemCode(response))
  const preview = parsePausePreview(await response.json().catch(() => null), action, id)
  if (!preview) throw new EngineError(200, "réponse illisible")
  return preview
}

/**
 * Confirms `preview` once, with the CSRF header; the browser adds the Origin. Throws an EngineError with `unknown` when
 * the answer says nothing of whether the transition was written: the caller reads the preview again, never re-sends.
 */
export async function confirmPause(id: string, preview: PausePreview): Promise<{ revision: string; paused: boolean }> {
  if (!preview.preview_token) throw new EngineError(null, "no_token")
  let response: Response
  try {
    response = await fetch(`/api/v1/workflows/${encodeURIComponent(id)}/${preview.action}`, {
      method: "POST", credentials: "same-origin",
      headers: { "content-type": "application/json", "x-assistant-request": "1" },
      body: JSON.stringify({ preview_token: preview.preview_token, acknowledge: ACKNOWLEDGE[preview.action] }),
    })
  } catch {
    const lost = new EngineError(null, null)
    lost.unknown = true
    throw lost
  }
  if (!response.ok) {
    const error = new EngineError(response.status, await problemCode(response))
    error.unknown = response.status >= 500
    throw error
  }
  const body: unknown = await response.json().catch(() => null)
  if (!isObject(body) || typeof body.revision !== "string" || !DECIMAL.test(body.revision) || typeof body.paused !== "boolean"
    || body.paused !== (preview.action === "pause")) {
    const unclear = new EngineError(200, "réponse illisible")
    unclear.unknown = true
    throw unclear
  }
  return { revision: body.revision, paused: body.paused }
}
