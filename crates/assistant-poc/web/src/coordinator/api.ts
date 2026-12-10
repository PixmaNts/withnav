import { call, post, type Failure, type Result } from "../api"
import { parseSnapshot, type PermissionOption, type Snapshot } from "./model"

const NO_ANSWER = "Pas de réponse du serveur (réseau coupé ou serveur arrêté). La requête a pu être traitée ou non."

/**
 * A POST answered with 204 and no body. Any 2xx counts as taken; a network error or a cut answer is "uncertain" (the
 * server may have acted), never a refusal.
 */
async function postEmpty(path: string, body?: unknown): Promise<Result<null>> {
  let res: Response
  try {
    res = await fetch(path, body === undefined
      ? { method: "POST", cache: "no-store" }
      : { method: "POST", cache: "no-store", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) })
  } catch { return { ok: false, uncertain: true, error: NO_ANSWER } }
  if (res.ok) return { ok: true, value: null }
  let text = ""
  try { text = await res.text() } catch { return { ok: false, uncertain: true, status: res.status, error: `Réponse du serveur interrompue (HTTP ${res.status}). La requête a pu être traitée ou non.` } }
  let json: unknown = null
  try { json = JSON.parse(text) } catch { /* plain text below */ }
  const obj = json !== null && typeof json === "object" && !Array.isArray(json) ? (json as Record<string, unknown>) : null
  const detail = obj && typeof obj.error === "string" ? obj.error : text.trim().slice(0, 300) || "aucun détail"
  return { ok: false, status: res.status, error: `${detail} (HTTP ${res.status})`, ...(obj ? { body: obj } : {}) }
}

/** A 409 that says a coordinator turn already runs: nothing was sent, the message stays with the owner. */
export const coordinatorBusy = (f: Failure) => f.status === 409 && f.body?.operation === "coordinator"

export const coordinatorApi = {
  async send(text: string): Promise<Result<{ turn_id: string }>> {
    const r = await post("/api/coordinator/messages", { text })
    if (!r.ok) return r
    const t = r.value.turn_id
    if ((typeof t !== "string" || !t) && typeof t !== "number") return { ok: false, uncertain: true, status: 200, error: "Réponse inattendue du serveur : pas d’identifiant de tour. Le message a pu être reçu ou non." }
    return { ok: true, value: { turn_id: String(t) } }
  },
  async history(): Promise<Result<Snapshot>> {
    const r = await call("/api/coordinator/history")
    if (!r.ok) return r
    const h = parseSnapshot(r.value)
    return h ? { ok: true, value: h } : { ok: false, error: "Réponse inattendue du serveur : pas de liste de messages." }
  },
  decide: (request_id: string, decision: PermissionOption) => postEmpty(`/api/coordinator/permissions/${encodeURIComponent(request_id)}`, { decision }),
  cancel: () => postEmpty("/api/coordinator/cancel"),
  /**
   * The existing approve/refuse routes, with the proposal id exactly as the stream sent it. A 2xx answers with the
   * state: the decision is recorded. Any other answer is returned as is for the caller to word.
   */
  async decideProposal(raw_id: number | string, approve: boolean): Promise<Result<null>> {
    const r = await post(approve ? "/api/approve" : "/api/refuse", { proposal_id: raw_id })
    return r.ok ? { ok: true, value: null } : r
  },
}

export const STREAM_URL = "/api/coordinator/events"
