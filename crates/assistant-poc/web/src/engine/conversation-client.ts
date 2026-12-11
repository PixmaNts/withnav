import { HttpError, type SessionClient } from "@withnav/chat"

// The Conversation tab's transport: the owner's conversations with one persona on the engine host
// (crates/assistant/src/web/conversations.rs, under /api/v1/personas/{persona}/), read and changed with the paired cookie
// only. The page never holds a bearer token; every mutation carries the CSRF header the Owner routes require. What nav
// offers beyond text, skills, models and answers (agent switch, images, bypass, secrets, commands) is absent here: a
// conversation keeps its persona, and the persona's tools are the server's, shown read-only.

const PERSONAS = "/api/v1/personas"
const personaPath = (persona: string) => `${PERSONAS}/${encodeURIComponent(persona)}`

/** A persona the host serves. */
export type PersonaEntry = { id: string }

/** One tool a persona is granted, as its model names it; an MCP grant names its server and that server's state. */
export type GrantedTool = { name: string; kind: "native" | "mcp"; server?: string; tool?: string; server_state?: string }
/**
 * What one conversation's model is offered now, as the host reads it from the running session: `advertised` is `null`
 * when the conversation is stopped, `[]` when it runs and offers nothing. Informational: each call is still checked.
 */
export type ConversationOffer = { id: string; live: boolean; advertised: string[] | null }
/** `root`: the folder the persona's file tools work in. */
export type PersonaTools = { persona: string; root: string; tools: GrantedTool[]; conversation: ConversationOffer | null }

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

/** One request with the paired cookie; a 401 calls `onUnauthorized`, a refusal throws its problem's words. */
async function request<T>(onUnauthorized: () => void, method: string, path: string, body?: unknown): Promise<T> {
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

/**
 * The engine writes a permission card allows once only (`WRITES` in crates/assistant/src/engine_tools.rs): the server
 * answers a lasting decision on them `409 permission_once_only`, since an Always rule would let every later write pass
 * without the owner. Their cards therefore do not offer Always. A file write's card offers Always only when the server
 * sent it an Always label (a file in the persona's root), and is shown as it came.
 */
export const ONCE_ONLY_TOOLS: readonly string[] = ["task_create", "workflow_propose"]

/** One SSE line, with Always removed from the card of a once-only tool; any other line as it came. */
function withoutAlways(line: string): string {
  if (!line.startsWith("data:")) return line
  try {
    const event: unknown = JSON.parse(line.slice(5))
    if (!isObject(event) || event.kind !== "permission.requested" || !isObject(event.payload)) return line
    const payload = event.payload
    if (typeof payload.tool !== "string" || !ONCE_ONLY_TOOLS.includes(payload.tool) || !("always_label" in payload)) return line
    delete payload.always_label
    return `data: ${JSON.stringify(event)}`
  } catch { return line }
}

/** `response`'s event stream, line by line through `withoutAlways`; a refusal passes untouched. */
export function withoutLastingChoice(response: Response): Response {
  if (!response.ok || !response.body) return response
  const decoder = new TextDecoder()
  const encoder = new TextEncoder()
  let rest = ""
  const body = response.body.pipeThrough(new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, controller) {
      rest += decoder.decode(chunk, { stream: true })
      const lines = rest.split("\n")
      rest = lines.pop() ?? ""
      if (lines.length > 0) controller.enqueue(encoder.encode(lines.map(withoutAlways).join("\n") + "\n"))
    },
    flush(controller) {
      rest += decoder.decode()
      if (rest) controller.enqueue(encoder.encode(withoutAlways(rest)))
    },
  }))
  return new Response(body, { status: response.status, statusText: response.statusText, headers: response.headers })
}

/** The personas the host serves, in roster order. */
export const listPersonas = (onUnauthorized: () => void) =>
  request<{ personas?: PersonaEntry[] }>(onUnauthorized, "GET", PERSONAS).then((b) => b.personas ?? [])

/** What `persona` is granted and, for `conversation`, what it offers now; wakes no conversation. */
export const personaTools = (persona: string, onUnauthorized: () => void, conversation?: string | null) =>
  request<PersonaTools>(
    onUnauthorized,
    "GET",
    `${personaPath(persona)}/tools${conversation ? `?conversation=${encodeURIComponent(conversation)}` : ""}`,
  )

/** The transport of `persona`'s conversations: its own routes, and its own query keys through `scope`. */
export function assistantSessionClient(persona: string, onUnauthorized: () => void): SessionClient {
  const BASE = `${personaPath(persona)}/conversations`
  const one = (id: string) => `${BASE}/${encodeURIComponent(id)}`
  const call = <T,>(method: string, path: string, body?: unknown) => request<T>(onUnauthorized, method, path, body)

  return {
    scope: `assistant:${persona}`,
    list: () => call<{ sessions?: import("@withnav/chat").SessionListEntry[] }>("GET", BASE).then((b) => b.sessions ?? []),
    summary: (id) => call("GET", one(id)),
    // The agent is the persona's, the server's choice: the request names the model and variant only.
    create: ({ model, variant }) => call("POST", BASE, { ...(model ? { model } : {}), ...(variant !== undefined ? { variant } : {}) }),
    resume: (id) => call("POST", BASE, { resume: id }),
    remove: (id) => call("DELETE", one(id)),
    models: () => call("GET", `${personaPath(persona)}/models`),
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
      return fetch(`${one(id)}/events`, { credentials: "same-origin", headers, signal }).then(withoutLastingChoice)
    },
    onUnauthorized,
    // The personas' conversations have no bypass mode.
    bypass: false,
  }
}
