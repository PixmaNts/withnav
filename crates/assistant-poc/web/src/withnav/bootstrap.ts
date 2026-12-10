import type { Connection } from "./connection"

/**
 * How the page reaches the Coordinator's WithNav session, per the pilot's discovery contract (2026-12-10):
 * 1. GET /api/coordinator/connect on the prototype's own origin answers {url, pairing_code}: the second loopback
 *    listener that serves WithNav's /v1 router, and a single-use code valid 60 seconds. 404: no coordinator, the page
 *    keeps its proposal chat.
 * 2. POST {code} to <url>/v1/pair/exchange, the same exchange `nav web` does (src/server/pairing.rs): 200
 *    {credential, expires_at} (12 hours), 403 for a used or expired code.
 * 3. Every /v1 request then carries `Authorization: Bearer <credential>`.
 * The credential lives in this tab's sessionStorage only, with the listener it belongs to; the pairing code is never
 * stored, logged or sent twice: a code that failed is dropped and a retry asks for a new one.
 */

export const DISCOVERY_PATH = "/api/coordinator/connect"
const KEY = "assistant-poc.coordinator.credential"

export type Endpoint = { base: string; headers: () => HeadersInit }
export type PairFailure = { kind: "absent" } | { kind: "error"; message: string; uncertain?: boolean }
export type PairResult = { kind: "ok"; endpoint: Endpoint } | PairFailure

const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]"])

/**
 * The listener's origin when the URL is plain http on a loopback host with an explicit port and nothing else (no user
 * info, query, fragment, or path beyond "/"); null otherwise. A remote or https address is refused rather than trusted
 * with the credential.
 */
export function loopbackBase(raw: unknown): string | null {
  if (typeof raw !== "string" || raw.length > 200) return null
  let u: URL
  try { u = new URL(raw) } catch { return null }
  if (u.protocol !== "http:" || !LOOPBACK.has(u.hostname) || !u.port) return null
  if (u.username || u.password || u.search || u.hash || (u.pathname !== "/" && u.pathname !== "")) return null
  return u.origin
}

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

/** Discovery, then the exchange unless this tab already holds a live credential for the same listener. */
export async function pair(): Promise<PairResult> {
  let res: Response
  try { res = await fetch(DISCOVERY_PATH, { cache: "no-store" }) } catch {
    return { kind: "error", message: "Le prototype ne répond pas : impossible de trouver le coordinateur." }
  }
  if (res.status === 404 || res.status === 405) return { kind: "absent" }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let body: any = null
  try { body = await res.json() } catch { /* reported below */ }
  if (!res.ok) return { kind: "error", message: `Le prototype n’a pas donné l’adresse du coordinateur (HTTP ${res.status}${typeof body?.error === "string" ? ` : ${body.error}` : ""}).` }
  const base = loopbackBase(body?.url)
  if (!base) return { kind: "error", message: "Adresse du coordinateur refusée : seule une adresse http locale (127.0.0.1, localhost, [::1]) avec un port est acceptée." }
  const held = readStored(base)
  if (held) return { kind: "ok", endpoint: endpoint(base, held) }
  const code = typeof body?.pairing_code === "string" ? body.pairing_code : ""
  if (!code) return { kind: "error", message: "Le prototype n’a pas donné de code d’appairage." }
  let ex: Response
  try {
    ex = await fetch(`${base}/v1/pair/exchange`, { method: "POST", cache: "no-store", headers: { "content-type": "application/json" }, body: JSON.stringify({ code }) })
  } catch {
    // Unreachable, or refused by the browser's origin policy. The code may have been used: it is not sent again.
    return { kind: "error", uncertain: true, message: "Le coordinateur ne répond pas, ou refuse cette page (politique d’origine). Le code d’appairage n’est pas renvoyé ; « Réessayer » en demande un nouveau." }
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
  writeStored({ base, credential: out.credential, expires_at: out.expires_at })
  return { kind: "ok", endpoint: endpoint(base, out.credential) }
}

/**
 * Which session the Coordinator chat opens on a paired listener (create, resume, or a fixed one). The pilot is still
 * settling it (2026-12-10): no selector is set in the shipped page, so pairing never runs there and the proposal chat
 * stays. Tests set one.
 */
export type SessionSelector = (endpoint: Endpoint) => Promise<{ ok: true; connection: Connection } | { ok: false; message: string }>
let selector: SessionSelector | null = null
export const setSessionSelector = (s: SessionSelector | null) => { selector = s }
export const getSessionSelector = () => selector
