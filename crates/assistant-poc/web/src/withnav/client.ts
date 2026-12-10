// The three session calls the Coordinator chat makes, with the bodies webui/src/api/client.ts sends
// (crates/withnav-client-api/src/protocol.rs: PostMessage, PermissionAnswer; src/server/routes.rs).
import { sessionPath, type Connection } from "./connection"
import type { ContentBlock } from "./types"

/**
 * A refused or failed call. status 0: no complete answer came back, so the server may or may not have acted; the
 * caller never treats it as refused. reason is the server's machine-readable `reason` (e.g. permission_stale).
 */
export class HttpError extends Error {
  constructor(readonly status: number, message: string, readonly reason?: string) { super(message) }
}

async function request<T>(c: Connection, rest: string, body: unknown): Promise<T> {
  const headers = new Headers(c.headers())
  headers.set("content-type", "application/json")
  let response: Response
  try {
    response = await fetch(sessionPath(c, rest), { method: "POST", headers, body: JSON.stringify(body) })
  } catch (e) {
    throw new HttpError(0, `Le serveur WithNav ne répond pas (${e instanceof Error ? e.message : String(e)}). La demande a pu être reçue ou non.`)
  }
  if (response.status === 204) return undefined as T
  let text: string
  try { text = await response.text() } catch {
    throw new HttpError(0, `Réponse du serveur WithNav interrompue (HTTP ${response.status}). La demande a pu être reçue ou non.`)
  }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let parsed: any
  try { parsed = text ? JSON.parse(text) : undefined } catch { parsed = undefined }
  if (!response.ok) {
    const detail = typeof parsed?.error === "string" ? parsed.error : typeof parsed?.reason === "string" ? parsed.reason : text.trim().slice(0, 300)
    throw new HttpError(response.status, `${detail || "aucun détail"} (HTTP ${response.status})`, typeof parsed?.reason === "string" ? parsed.reason : undefined)
  }
  return parsed as T
}

export type PermissionDecision = "allow_once" | "allow_always" | "reject"

export const withnav = {
  send: (c: Connection, text: string) =>
    request<{ command_id: string; accepted: boolean; actor_state: string; notice?: string }>(c, "/messages", {
      target_actor_id: "agent:main",
      mode: "next-turn",
      content: [{ type: "text", text }] satisfies ContentBlock[],
    }),
  stop: (c: Connection) => request<{ accepted: boolean; actor_state: string }>(c, "/stop", {}),
  /**
   * `call_digest` and `turn_id` bind the answer to the request it was given for: another call under the same id, or
   * another turn, is refused as `permission_stale` (409).
   */
  answerPermission: (c: Connection, requestId: string, decision: PermissionDecision, binding: { callDigest?: string; turnId?: string }, message?: string) =>
    request<{ accepted: boolean }>(c, `/permissions/${encodeURIComponent(requestId)}`, {
      decision,
      ...(message ? { message } : {}),
      ...(binding.callDigest ? { call_digest: binding.callDigest } : {}),
      ...(binding.turnId ? { turn_id: binding.turnId } : {}),
    }),
}

/** What a refused answer tells the owner, in the words of webui's permissionAnswerError. */
export function permissionAnswerError(error: unknown): string {
  if (!(error instanceof HttpError)) return error instanceof Error ? error.message : String(error)
  if (error.status === 409 && error.reason === "permission_stale") return "Cette demande n’attend plus de réponse : elle a été traitée, annulée ou a expiré. Rien n’a été autorisé par ce clic."
  if (error.status === 409 && error.reason === "permission_already_started") return "Déjà lancée par la métacognition : l’action a été exécutée une fois."
  return error.message
}
