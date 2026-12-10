import type { Connection } from "./connection"

/**
 * How the page reaches the Coordinator's WithNav session, per the pilot's same-origin contract (2026-12-10, replacing
 * the second-listener design of earlier that day):
 * 1. GET /api/coordinator/connect answers {pairing_code}: a single-use code valid 60 seconds. 404: no coordinator, the
 *    page keeps its proposal chat. Any other field (an address) is ignored: everything stays on this page's origin.
 * 2. POST {code} to the relative /v1/pair/exchange, the same exchange `nav web` does (src/server/pairing.rs): 200
 *    {credential, expires_at} (12 hours, Cache-Control no-store), 403 for a used or expired code.
 * 3. Every relative /v1 request then carries `Authorization: Bearer <credential>`.
 * The credential lives in this tab's sessionStorage only; the pairing code is never stored, logged or sent twice: a code
 * that failed is dropped and a retry asks for a new one. Not yet confirmed against the real server (2026-12-10).
 */

export const DISCOVERY_PATH = "/api/coordinator/connect"
const KEY = "assistant-poc.coordinator.credential"
/** Same origin: every WithNav path is relative to this page, so the endpoint's base is empty. */
const BASE = ""
const EXCHANGE_PATH = "/v1/pair/exchange"

export type Endpoint = { base: string; headers: () => HeadersInit }
export type PairFailure = { kind: "absent" } | { kind: "error"; message: string; uncertain?: boolean }
export type PairResult = { kind: "ok"; endpoint: Endpoint } | PairFailure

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
    return { kind: "error", message: "Le prototype ne répond pas : impossible d’ouvrir l’accès au coordinateur." }
  }
  if (res.status === 404 || res.status === 405) return { kind: "absent" }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let body: any = null
  try { body = await res.json() } catch { /* reported below */ }
  if (!res.ok) return { kind: "error", message: `Le prototype n’a pas ouvert l’accès au coordinateur (HTTP ${res.status}${typeof body?.error === "string" ? ` : ${body.error}` : ""}).` }
  // Only pairing_code is read from the answer; any other field (an address, say) is ignored and never fetched.
  const held = readStored(BASE)
  if (held) return { kind: "ok", endpoint: endpoint(BASE, held) }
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
  return { kind: "ok", endpoint: endpoint(BASE, out.credential) }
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
