import type { Connection } from "./connection"

/**
 * How the page reaches the Coordinator's WithNav session, per the pilot's same-origin contract (2026-12-10):
 * 1. GET /api/coordinator/connect answers {pairing_code, session_id}. session_id is the coordinator conversation the
 *    prototype server owns (its most recent coordinator session, created on first use, kept across restarts); the code
 *    is single-use and valid 60 seconds. A 404, or an answer without session_id: no coordinator, the page keeps its
 *    proposal chat. Any other field (an address, say) is ignored and never fetched.
 * 2. POST {code} to the relative /v1/pair/exchange, the same exchange `nav web` does (src/server/pairing.rs): 200
 *    {credential, expires_at} (12 hours, Cache-Control no-store), 403 for a used or expired code.
 * 3. GET /v1/sessions/{session_id}, WithNav's session read route, checks the credential and the session; the event
 *    stream then replays its history. Every relative /v1 request carries `Authorization: Bearer <credential>`.
 * Only the credential is kept, in this tab's sessionStorage; the pairing code is never stored, logged or sent twice: a
 * code that failed is dropped and a retry asks for a new one. Not yet confirmed against the real server (2026-12-10).
 */

export const DISCOVERY_PATH = "/api/coordinator/connect"
const KEY = "assistant-poc.coordinator.credential"
/** Same origin: every WithNav path is relative to this page, so the endpoint's base is empty. */
const BASE = ""
const EXCHANGE_PATH = "/v1/pair/exchange"

export type Endpoint = { base: string; headers: () => HeadersInit }
export type PairFailure = { kind: "absent" } | { kind: "error"; message: string; uncertain?: boolean }
export type PairResult = { kind: "ok"; endpoint: Endpoint; sessionId: string; fresh: boolean } | PairFailure

/** A session id as WithNav writes it (a ULID); anything else is not used in a path. */
const SESSION_ID = /^[0-9A-Za-z]{10,64}$/

type Stored = { base: string; credential: string; expires_at: string }

function readStored(base: string): string | null {
  try {
    const v = JSON.parse(sessionStorage.getItem(KEY) ?? "null") as Stored | null
    if (!v || v.base !== base || typeof v.credential !== "string" || !v.credential) return null
    const exp = Date.parse(v.expires_at)
    // A minute's margin, so a credential is not used in its last seconds.
    if (!Number.isFinite(exp) || exp - 60_000 <= Date.now()) return null
    return v.credential
  } catch { return null }
}
function writeStored(v: Stored) { try { sessionStorage.setItem(KEY, JSON.stringify(v)) } catch { /* storage refused: pair again next time */ } }
/** Drops the stored credential (the server refused it, or the owner asked to pair again). */
export function forgetCredential() { try { sessionStorage.removeItem(KEY) } catch { /* nothing stored */ } }

const endpoint = (base: string, credential: string): Endpoint => ({ base, headers: () => ({ authorization: `Bearer ${credential}` }) })
const errText = (body: string) => { try { const v = JSON.parse(body); return typeof v?.error === "string" ? v.error : "" } catch { return body.trim().slice(0, 200) } }

/** Discovery, then the exchange unless this tab already holds a live credential. */
export async function pair(): Promise<PairResult> {
  let res: Response
  try { res = await fetch(DISCOVERY_PATH, { cache: "no-store" }) } catch {
    return { kind: "error", message: "Le prototype ne répond pas : impossible d’ouvrir l’accès au coordinateur." }
  }
  if (res.status === 404 || res.status === 405) return { kind: "absent" }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let body: any = null
  try { body = await res.json() } catch { /* reported below */ }
  if (!res.ok) return { kind: "error", message: `Le prototype n’a pas ouvert l’accès au coordinateur (HTTP ${res.status}${typeof body?.error === "string" ? ` : ${body.error}` : ""}).` }
  // Only pairing_code and session_id are read from the answer; any other field is ignored and never fetched.
  // The session is checked before the code is used, so a code is never spent for a coordinator that isn't there.
  if (body?.session_id === undefined || body?.session_id === null) return { kind: "absent" }
  const sessionId = typeof body.session_id === "string" && SESSION_ID.test(body.session_id) ? body.session_id : null
  if (!sessionId) return { kind: "error", message: "Le prototype a donné un identifiant de conversation illisible : le coordinateur n’est pas ouvert." }
  const held = readStored(BASE)
  if (held) return { kind: "ok", endpoint: endpoint(BASE, held), sessionId, fresh: false }
  const code = typeof body?.pairing_code === "string" ? body.pairing_code : ""
  if (!code) return { kind: "error", message: "Le prototype n’a pas donné de code d’appairage." }
  let ex: Response
  try {
    ex = await fetch(EXCHANGE_PATH, { method: "POST", cache: "no-store", headers: { "content-type": "application/json" }, body: JSON.stringify({ code }) })
  } catch {
    // No complete answer: the code may have been used. It is not sent again.
    return { kind: "error", uncertain: true, message: "Le serveur n’a pas répondu à l’appairage. Le code d’appairage n’est pas renvoyé ; « Réessayer » en demande un nouveau." }
  }
  if (!ex.ok) {
    const detail = errText(await ex.text().catch(() => ""))
    return { kind: "error", message: `Appairage refusé par le coordinateur (HTTP ${ex.status}${detail ? ` : ${detail}` : ""}). « Réessayer » demande un nouveau code.` }
  }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let out: any = null
  try { out = await ex.json() } catch { /* reported below */ }
  if (typeof out?.credential !== "string" || !out.credential || typeof out.expires_at !== "string") {
    return { kind: "error", uncertain: true, message: "Réponse d’appairage illisible. « Réessayer » demande un nouveau code." }
  }
  writeStored({ base: BASE, credential: out.credential, expires_at: out.expires_at })
  return { kind: "ok", endpoint: endpoint(BASE, out.credential), sessionId, fresh: true }
}

/**
 * workspace: the session's own workspace as the server reports it, the one a new coordinator conversation must name
 * (the server refuses another with 403). null when the server sent none: no new conversation is offered then.
 */
export type OpenResult = { kind: "ok"; connection: Connection; stopped: boolean; workspace: string | null } | PairFailure | { kind: "refused"; message: string }

/** Reads the session through WithNav's session read route; 401/403 means the credential was not accepted. */
async function readSession(ep: Endpoint, sessionId: string): Promise<OpenResult> {
  const connection: Connection = { base: ep.base, sessionId, headers: ep.headers }
  let res: Response
  try { res = await fetch(`/v1/sessions/${encodeURIComponent(sessionId)}`, { cache: "no-store", headers: ep.headers() }) } catch {
    return { kind: "error", message: "Le serveur n’a pas répondu à la lecture de la conversation du coordinateur." }
  }
  if (res.status === 401 || res.status === 403) return { kind: "refused", message: `Accès refusé par le serveur WithNav (HTTP ${res.status}).` }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let body: any = null
  try { body = await res.json() } catch { /* reported below */ }
  if (!res.ok) return { kind: "error", message: `Conversation du coordinateur illisible (HTTP ${res.status}${typeof body?.error === "string" ? ` : ${body.error}` : ""}).` }
  if (typeof body?.session_id === "string" && body.session_id !== sessionId) return { kind: "error", message: "Le serveur a répondu pour une autre conversation que celle du coordinateur." }
  const workspace = typeof body?.workspace === "string" && body.workspace.startsWith("/") ? body.workspace : null
  return { kind: "ok", connection, stopped: body?.actor_state === "stopped", workspace }
}

/**
 * Pairing, then the session read. A credential kept from earlier that the server refuses (it lost its credentials on a
 * restart, say) is dropped and pairing runs once more with a new code; a freshly exchanged one that is refused is
 * reported, never retried in a loop.
 */
async function openOnce(): Promise<OpenResult> {
  const first = await pair()
  if (first.kind !== "ok") return first
  const r = await readSession(first.endpoint, first.sessionId)
  if (r.kind !== "refused") return r
  forgetCredential()
  if (first.fresh) return { kind: "error", message: `${r.message} « Réessayer » demande un nouveau code.` }
  const second = await pair()
  if (second.kind !== "ok") return second
  const again = await readSession(second.endpoint, second.sessionId)
  if (again.kind === "refused") { forgetCredential(); return { kind: "error", message: `${again.message} « Réessayer » demande un nouveau code.` } }
  return again
}

// One opening at a time: a second caller while one runs (a remount, React's development double effects) shares it.
let inflight: Promise<OpenResult> | null = null
export function openCoordinator(): Promise<OpenResult> {
  inflight ??= openOnce().finally(() => { inflight = null })
  return inflight
}

/**
 * "Nouvelle conversation": POST /v1/sessions through the prototype's proxy with the current session's workspace and no
 * agent, which the backend confirmed (2026-12-10) creates a coordinator conversation (its persona, its workspace); the
 * next connect names it as the most recent, so a reload continues it. Answer {session_id, root_actor_id, actor_state}.
 * "unknown": no complete answer, so a conversation may or may not exist; it is never created again on its own.
 */
export type NewResult = { kind: "ok"; connection: Connection } | { kind: "rejected"; message: string; status: number } | { kind: "unknown"; message: string }
export async function createSession(from: Connection, workspace: string): Promise<NewResult> {
  const headers = new Headers(from.headers())
  headers.set("content-type", "application/json")
  let res: Response
  try { res = await fetch("/v1/sessions", { method: "POST", cache: "no-store", headers, body: JSON.stringify({ workspace }) }) } catch {
    return { kind: "unknown", message: "Le serveur n’a pas répondu : une nouvelle conversation a pu être créée ou non." }
  }
  let text = ""
  try { text = await res.text() } catch {
    return { kind: "unknown", message: `Réponse interrompue (HTTP ${res.status}) : une nouvelle conversation a pu être créée ou non.` }
  }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let body: any = null
  try { body = text ? JSON.parse(text) : null } catch { /* reported below */ }
  if (!res.ok) return { kind: "rejected", status: res.status, message: `${typeof body?.error === "string" ? body.error : text.trim().slice(0, 200) || "aucun détail"} (HTTP ${res.status})` }
  const id = typeof body?.session_id === "string" && SESSION_ID.test(body.session_id) ? body.session_id : null
  if (!id) return { kind: "unknown", message: "Réponse illisible : une nouvelle conversation a pu être créée, sans identifiant utilisable." }
  return { kind: "ok", connection: { base: from.base, sessionId: id, headers: from.headers } }
}
