import { HttpError, type SessionClient } from "@withnav/chat"

// The Conversation tab's transport: the owner's Coordinator conversations on the engine host
// (crates/assistant/src/web/conversations.rs), read and changed with the paired cookie only. The page never holds a
// bearer token; every mutation carries the CSRF header the Owner routes require. What nav offers beyond text, skills,
// models and answers (agents, images, bypass, secrets, commands) is absent here.

const BASE = "/api/v1/conversations"
const one = (id: string) => `${BASE}/${encodeURIComponent(id)}`

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)

/** A refusal's words: the problem's first diagnostic, else its title, else its code. */
function problemMessage(body: unknown, status: number): string {
  if (isObject(body)) {
    const first = Array.isArray(body.errors) ? body.errors.find(isObject) : undefined
    if (first && typeof first.message === "string" && first.message) return first.message
    if (typeof body.title === "string" && body.title) return body.title
    if (typeof body.code === "string") return body.code
  }
  return `HTTP ${status}`
}

export function assistantSessionClient(onUnauthorized: () => void): SessionClient {
  async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
    const headers: Record<string, string> = { accept: "application/json" }
    if (method !== "GET") headers["x-assistant-request"] = "1"
    if (body !== undefined) headers["content-type"] = "application/json"
    let response: Response
    try {
      response = await fetch(path, { method, credentials: "same-origin", headers, body: body === undefined ? undefined : JSON.stringify(body) })
    } catch (error) {
      throw new HttpError(0, `The assistant is unreachable (${error instanceof Error ? error.message : String(error)}).`)
    }
    if (response.status === 401) {
      onUnauthorized()
      throw new HttpError(401, "This browser is no longer paired.", "unauthenticated")
    }
    if (response.status === 204) return undefined as T
    const text = await response.text()
    let parsed: unknown
    try { parsed = text ? JSON.parse(text) : undefined } catch { parsed = undefined }
    if (!response.ok) {
      const code = isObject(parsed) && typeof parsed.code === "string" ? parsed.code : undefined
      throw new HttpError(response.status, problemMessage(parsed, response.status), code, parsed)
    }
    return parsed as T
  }

  return {
    scope: "assistant",
    list: () => call<{ sessions?: import("@withnav/chat").SessionListEntry[] }>("GET", BASE).then((b) => b.sessions ?? []),
    summary: (id) => call("GET", one(id)),
    // The Coordinator is the server's choice: the request names the model and variant only.
    create: ({ model, variant }) => call("POST", BASE, { ...(model ? { model } : {}), ...(variant !== undefined ? { variant } : {}) }),
    resume: (id) => call("POST", BASE, { resume: id }),
    remove: (id) => call("DELETE", one(id)),
    models: () => call("GET", "/api/v1/models"),
    skills: (id) => call("GET", `${one(id)}/skills`),
    context: (id) => call("GET", `${one(id)}/context`),
    send: (id, content) => call("POST", `${one(id)}/messages`, { mode: "next-turn", content }),
    answerQuestion: (id, answer) => call("POST", `${one(id)}/messages`, { mode: "next-turn", content: [], answer }),
    stop: (id) => call("POST", `${one(id)}/stop`),
    selectModel: (id, model) => call("POST", `${one(id)}/model`, { model }),
    selectVariant: (id, variant) => call("POST", `${one(id)}/model`, { variant }),
    answerPermission: (id, requestId, decision, message, binding) =>
      call("POST", `${one(id)}/permissions/${encodeURIComponent(requestId)}`, {
        decision,
        ...(message ? { message } : {}),
        ...(binding?.callDigest ? { call_digest: binding.callDigest } : {}),
        ...(binding?.turnId ? { turn_id: binding.turnId } : {}),
      }),
    events: (id, lastSeq, signal) => {
      const headers: Record<string, string> = { accept: "text/event-stream" }
      if (lastSeq !== null) headers["last-event-id"] = String(lastSeq)
      return fetch(`${one(id)}/events`, { credentials: "same-origin", headers, signal })
    },
    onUnauthorized,
    // The Coordinator's conversations have no bypass mode.
    bypass: false,
  }
}
