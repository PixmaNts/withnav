import { HttpError, type SessionClient } from "@withnav/chat"
import { noteRefusal } from "./origin-refused-store"
import { act, ask, disconnected, lostAtGateway, MAYBE_DONE } from "./api"
import { questionsChanged } from "../apps/client"
import { dangerFr, permissionReasonFr } from "./chat-words"

// The Conversation tab's transport: the owner's conversations with one persona on the engine host
// (crates/bosco/src/web/conversations.rs, under /api/v1/personas/{persona}/), read and changed with the paired cookie
// only. The page never holds a bearer token; every mutation carries the CSRF header the Owner routes require. What nav
// offers beyond messages, images, skills, models and answers (agent switch, bypass, secrets, commands) is absent here: a
// conversation keeps its persona, and the persona's tools are the server's, shown read-only.

const PERSONAS = "/api/v1/personas"
const personaPath = (persona: string) => `${PERSONAS}/${encodeURIComponent(persona)}`

/** A persona the host serves. */
export type PersonaEntry = { id: string }

/**
 * One grant of a persona, as its model names it: a native tool, one MCP tool (`server`, `tool`), or a whole MCP server
 * (`mcp_server`: `name` is `mcp__<server>`, the prefix of every tool of it, and there is no `tool`). An MCP grant carries
 * its server's state in the persona's service. A kind this page does not know yet is shown by its name.
 */
type GrantedTool = { name: string; kind: "native" | "mcp" | "mcp_server" | (string & {}); server?: string; tool?: string; server_state?: string }
/**
 * What one conversation's model is offered now, as the host reads it from the running session: `advertised` is `null`
 * when the conversation is stopped, `[]` when it runs and offers nothing. Informational: each call is still checked.
 */
type ConversationOffer = { id: string; live: boolean; advertised: string[] | null }
/** `root`: the folder the persona's file tools work in. */
export type PersonaTools = { persona: string; root: string; tools: GrantedTool[]; conversation: ConversationOffer | null }

/** The refusals the owner can put right, or must not take for a success, said as this page says things. */
function ownWords(code: string | undefined, body: unknown): string | null {
  const model = modelToSize(code, body)
  if (model === null) return null
  return code === "no_context_window"
    ? `La taille du contexte de « ${model} » est inconnue : sans elle, ce modèle ne peut pas répondre.`
    : `La taille du contexte de « ${model} » est trop petite : ce modèle ne peut pas répondre.`
}

/** The model a refusal says the context size of is missing or too small; null for any other refusal. */
function modelToSize(code: string | undefined, body: unknown): string | null {
  if (code !== "no_context_window" && code !== "impossible_context_budget") return null
  const first = (body as { errors?: { path?: string }[] } | null)?.errors?.[0]
  return first?.path?.match(/^\/models\/(.+)\/context_window$/)?.[1] ?? null
}

/** A refusal's words: the problem's first diagnostic, else its title, else its code. */
function problemMessage(body: unknown, status: number): string {
  const problem = body as { errors?: { message?: string }[]; title?: string; code?: string } | null
  return problem?.errors?.[0]?.message || problem?.title || problem?.code || `HTTP ${status}`
}

/** One request with the paired cookie, a `Blob` sent as its bytes; a refusal throws its problem's words. */
async function request<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const response = await answered(method, path, body, signal)
  if (response.status === 204) return undefined as T
  const text = await response.text().catch((error: unknown) => { throw method === "GET" ? error : lost(response.status) })
  try { return (text ? JSON.parse(text) : undefined) as T } catch {
    if (method !== "GET") throw lost(response.status)
    return undefined as T
  }
}

/** A change whose reply was lost; its status stays what the request got. */
const lost = (status: number, message = MAYBE_DONE) => new HttpError(status, message, "lost_reply")

/** What is said of a message whose reply was lost. */
export const MAYBE_SENT = "La réponse de Bosco s’est perdue : votre message est peut-être parti. Regardez la conversation avant de le renvoyer."

/** `request`'s response, for a body that is not JSON. */
async function answered(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<Response> {
  const headers: Record<string, string> = { accept: "application/json" }
  const raw = body instanceof Blob
  if (method !== "GET") headers["x-bosco-request"] = "1"
  if (body !== undefined) headers["content-type"] = raw ? "application/octet-stream" : "application/json"
  let response: Response
  try {
    response = await fetch(path, { method, credentials: "same-origin", headers, body: body === undefined ? undefined : raw ? body : JSON.stringify(body), signal })
  } catch (error) {
    if (method !== "GET") throw lost(0)
    throw new HttpError(0, `Bosco is unreachable (${error instanceof Error ? error.message : String(error)}).`)
  }
  if (response.status === 401) {
    disconnected.emit()
    throw new HttpError(401, "This browser is no longer paired.", "unauthenticated")
  }
  if (!response.ok) {
    // Cut while it is read: the status still says what answered.
    const text = await response.text().catch(() => "")
    let parsed: unknown
    try { parsed = text ? JSON.parse(text) : undefined } catch { parsed = undefined }
    if (method !== "GET" && lostAtGateway(response, parsed)) throw lost(response.status)
    const code = (parsed as { code?: string } | null)?.code
    noteRefusal(code)
    throw new HttpError(response.status, ownWords(code, parsed) ?? problemMessage(parsed, response.status), code, parsed)
  }
  return response
}

/** Why the host refused an image or a file, by its code. */
const REFUSED_FR: Record<string, string> = {
  unsupported_image: "ce n’est pas une image PNG, JPEG, GIF ou WebP",
  invalid_image: "l’image est abîmée, incomplète ou trop grande (8 000 pixels de côté au plus)",
  image_too_large: "l’image dépasse 3,9 Mo",
  attachment_quota: "cette conversation contient déjà le nombre maximal d’images ; commencez-en une nouvelle",
  empty_file: "le fichier est vide",
  file_too_large: "le fichier dépasse 20 Mo",
  files_not_readable: "ce persona n’a pas le droit de lire des fichiers",
  uploads_busy: "Bosco reçoit déjà d’autres fichiers ; réessayez dans un instant",
  upload_too_slow: "la connexion est trop lente ou s’est interrompue",
  folder_unavailable: "le dossier du persona ne peut pas recevoir de fichier (absent, fermé en écriture, ou un lien à la place d’un dossier)",
}

/** `error` in the owner's words, naming the file, when it refuses `file` itself. */
function refusedFile(file: File, error: unknown): unknown {
  const why = error instanceof HttpError && error.reason ? REFUSED_FR[error.reason] : undefined
  return why ? new HttpError((error as HttpError).status, `${file.name || "image"} n’a pas été envoyé : ${why}.`, (error as HttpError).reason) : error
}

/** A file stored in the persona's folder for one conversation. */
export type StoredFile = { file: File; conversation: string; path: string }

/** Removes from `persona`'s folder a file `conversation` stored and no message names yet. */
export const removeStoredFile = (persona: string, { conversation, path }: StoredFile) =>
  request<void>("DELETE", `${personaPath(persona)}/conversations/${encodeURIComponent(conversation)}/files?path=${encodeURIComponent(path)}`)

/** What the owner's attached files take in a persona's folder; at least that much when not `complete`. */
export type FolderUse = { folder: string; files: number; bytes: number; complete: boolean }
export const folderUse = (persona: string) => request<FolderUse>("GET", `${personaPath(persona)}/files`)

/**
 * One conversation the search found: whose words matched (`title` when only the title did), the event that holds them,
 * the persona's turn, and the text around the match.
 */
export type FoundConversation = {
  persona: string; conversation: string; title: string | null; at: string; author: "owner" | "persona" | "title"
  seq?: number; turn_id?: string; excerpt: { before: string; match: string; after: string }
}
/** `truncated`: why conversations that may match are missing; `unreadable`: the personas whose history failed. */
export type SearchAnswer = { results: FoundConversation[]; truncated: "count" | "time" | null; unreadable: string[] }

/** The conversations of every persona whose title or words hold every word of `q`; the paired owner only. */
export const searchConversations = (q: string, signal?: AbortSignal) =>
  request<SearchAnswer>("GET", `/api/v1/conversations/search?q=${encodeURIComponent(q)}`, undefined, signal)

/** An MCP tool as the owner reads it: `mcp__searxng__search` is « search (searxng) ». */
export const toolName = (name: string) => name.replace(/^mcp__(.+?)__(.+)$/, "$2 ($1)")

/** Always in French: a rule over the whole tool says no more; a narrower one keeps what it would store. */
function alwaysFr(label: string, tool: string): string {
  const rules = label.replace(/^Always( \([^)]*\))?: /, "")
  if (rules.startsWith("danger ")) return `Toujours autoriser : ${rules.split("; ").map((rule) => dangerFr(rule.slice("danger ".length))).join(", ")}`
  if (rules === `${tool} *` && label.startsWith("Always (global): mcp__")) return "Toujours autoriser cet outil, partout"
  return rules === `${tool} *` ? "Toujours autoriser" : `Toujours autoriser : ${toolName(rules)}`
}

const NOT_SAVED = "Ce tour n’a pas pu être enregistré : après un redémarrage, Bosco peut avoir oublié ce qu’il a fait. Vérifiez avant de le redemander."

/**
 * One SSE line as the page shows it: a permission card names its tool and its answers as the owner reads them, and a
 * server's own change of tools is the page's one line of tools. Any other as it came; the server decides which cards
 * offer Always.
 */
function asShown(line: string): string {
  if (!line.startsWith("data:")) return line
  try {
    const event = JSON.parse(line.slice(5)) as { kind?: string; payload?: { name?: string; tool?: string; always_label?: string; reason?: string; error?: string } } | null
    const payload = event?.payload
    if (!event || !payload) return line
    if (event.kind === "command.result" && payload.name === "mcp_tools") payload.name = "tools_changed"
    else if (event.kind === "command.result" && payload.name === "save") payload.error = NOT_SAVED
    else if (event.kind === "permission.requested" && payload.tool) {
      const tool = payload.tool
      const label = payload.always_label
      if (label) payload.always_label = alwaysFr(label, tool)
      // Said only where the button is: what it lets through reaches far beyond this call.
      const reach = label?.startsWith("Always (global): danger ") ? "toute action de ce genre, pour tous les personas, tâches comprises"
        : label?.startsWith("Always (global): mcp__") ? "tous les appels de cet outil, par tous les personas, dans les conversations, les tâches et les workflows"
          : null
      if (reach && payload.reason) payload.reason = `${permissionReasonFr(payload.reason)} « Toujours » autorisera sans redemander ${reach}.`
      payload.tool = toolName(tool)
      if (payload.tool === tool && payload.always_label === label) return line
    } else return line
    return `data: ${JSON.stringify(event)}`
  } catch { return line }
}

/** `response`'s event stream, line by line through `asShown`; a refusal passes untouched. */
function shownEvents(response: Response): Response {
  if (!response.ok || !response.body) return response
  const decoder = new TextDecoder()
  const encoder = new TextEncoder()
  let rest = ""
  const body = response.body.pipeThrough(new TransformStream<Uint8Array, Uint8Array>({
    transform(chunk, controller) {
      rest += decoder.decode(chunk, { stream: true })
      const lines = rest.split("\n")
      rest = lines.pop() ?? ""
      if (lines.length > 0) controller.enqueue(encoder.encode(lines.map(asShown).join("\n") + "\n"))
    },
    flush(controller) {
      rest += decoder.decode()
      if (rest) controller.enqueue(encoder.encode(asShown(rest)))
    },
  }))
  return new Response(body, { status: response.status, statusText: response.statusText, headers: response.headers })
}

/** The personas the host serves, in roster order. */
export const listPersonas = () =>
  request<{ personas?: PersonaEntry[] }>("GET", PERSONAS).then((b) => b.personas ?? [])

/** What `persona` is granted and, for `conversation`, what it offers now; wakes no conversation. */
export const personaTools = (persona: string, conversation?: string | null) =>
  request<PersonaTools>(
    "GET",
    `${personaPath(persona)}/tools${conversation ? `?conversation=${encodeURIComponent(conversation)}` : ""}`,
  )

/**
 * One workflow tool a persona's model receives (`GET .../workflow-tools`, owner only): `pinned` is one workflow as a
 * direct tool (`name` is `mcp__Workflow__<id>` and `workflow` the real id), `search` and `call` are the two generic
 * tools. These are in no persona definition, so `personaTools` never lists them. Informational: pinning grants nothing.
 */
export type WorkflowTool = { name: string; kind: "pinned" | "search" | "call" | (string & {}); workflow?: string; description: string }

/** The workflow tools `persona`'s model receives in a conversation started now; `[]` when it may call no workflow. */
export const personaWorkflowTools = (persona: string) =>
  request<{ persona: string; tools: WorkflowTool[] }>("GET", `${personaPath(persona)}/workflow-tools`).then((b) => b.tools)

/** One native tool of a group, as the definition grants it to the persona; `reason` says why it cannot be granted. */
type DefinitionTool = { name: string; granted: boolean; available: boolean; reason?: string }
/** A native tool group: `whole` grants every member, later ones included; `whole_allowed` whether this persona may. */
export type DefinitionGroup = { id: string; whole: boolean; whole_allowed: boolean; tools: DefinitionTool[]; note?: string }
/**
 * An MCP server the persona is granted tools of, or that persona-mcp.json declares. `granted` lists exact tool names
 * (empty when `whole`); `whole` grants every tool the server offers, later ones included; `offered` is what the server
 * offers now, granted or not, or `null` when it cannot be reached (the granted names are kept).
 */
export type DefinitionServer = { id: string; declared: boolean; state: string | null; granted: string[]; whole: boolean; offered: string[] | null }
/** A change that could not be put in service for a persona. */
export type NotInService = { persona: string; server: string | null; why: string; kept_former: boolean }

/** The fields a definition holds, as the server names them in `pending_restart` and `applied`. */
export type DefinitionField = "description" | "role" | "model" | "access" | "tools" | "mcp" | "agents" | "root" | "auto_tasks" | "auto_tasks_concurrent" | "auto_tasks_per_hour" | "only_model"
/** Who reads what a persona reads, computed by the host with today's settings. */
export type Readers = { lines: { model: string; provider: string | null; jobs: string[] }[]; not_run: string[]; note: string; bosco_note?: string | null }
/**
 * `GET /api/v1/personas/{persona}/definition` (crates/bosco/src/persona_editor.rs): the definition file as it holds
 * it now, its revision (an edit must name it), the model layers and the grants. `applied` only answers a save.
 */
export type DefinitionView = {
  persona: string
  file: string
  revision: string
  description: string
  role: string
  role_note: string
  model: { configured: string | null; assignment: string | null; default_agent: string | null; host_override: string | null; effective: string | null; source: string; options: string }
  access: "full" | "read-only"
  root: { configured: string | null; default: string; running: string }
  tools: DefinitionGroup[]
  mcp: { servers: DefinitionServer[]; error?: string }
  /** Whether the persona runs the ordinary tasks assigned to it by itself; absent from an older host. */
  auto_tasks?: boolean
  /** The persona's own concurrent automatic-task limit; null inherits the global default. */
  auto_tasks_concurrent?: number | null
  /** The persona's own hourly automatic-start limit; null inherits the global default. */
  auto_tasks_per_hour?: number | null
  /** The host's own note for the switch; the page shows its French wording instead. */
  auto_tasks_note?: string
  /** Whether only the persona's model may read what it reads; absent from an older host. */
  only_model?: boolean
  /** The outside agents granted, and every declared one (Bosco's only); absent from an older host. */
  agents?: string[]
  declared_agents?: { id: string; name: string; enabled: boolean }[]
  readers?: Readers
  pending_restart: DefinitionField[]
  applied?: { now?: DefinitionField[]; next_message: DefinitionField[] }
  /** What a save could not put in service; the former connection stays. */
  not_in_service?: NotInService[]
}
/** `PUT` body: every field, and the revision the edit was made on. */
export type DefinitionEdit = {
  revision: string
  description: string
  role: string
  model: string | null
  access: string
  root: string | null
  tools: { group: string; whole: boolean; granted: string[] }[]
  /** The servers granted whole or by name; a server left out is granted nothing. */
  mcp: { server: string; whole: boolean; tools: string[] }[]
  /** The outside agents it may entrust work to; left out, they stay as they are. */
  agents?: string[]
  /** Turns automatic tasks on or off; left out, it stays as it is. */
  auto_tasks?: boolean
  /** Sets the concurrent automatic-task limit; null inherits the default, left out it stays. */
  auto_tasks_concurrent?: number | null
  /** Sets the hourly automatic-start limit; null inherits the default, left out it stays. */
  auto_tasks_per_hour?: number | null
  /** Turns « N’utiliser que ce modèle » on or off; left out, it stays as it is. */
  only_model?: boolean
}

/** One fact the owner asked a persona to remember. */
// A definition and what an update offers it are read and changed as the rest of the page is (`ask`, `act`): a refusal
// or a lost answer is an `EngineError`, `unknown` when a change may have been made.
/** `persona`'s definition as its file holds it now; the paired owner only. */
export const getDefinition = (persona: string) =>
  ask<DefinitionView>("GET", `${personaPath(persona)}/definition`)

/** Saves `edit` as `persona`'s whole definition; refused when the file changed since `edit.revision`. */
export const putDefinition = (persona: string, edit: DefinitionEdit) =>
  act<DefinitionView>("PUT", `${personaPath(persona)}/definition`, edit)

/** What this version's default definitions bring to a built-in persona (crates/bosco/src/persona_update.rs). */
export type PersonaUpdate = {
  persona: string; revision: string; maybe_removed: boolean
  rights: { tool: string; words: string }[]
  role: { edited: boolean; current: string; proposed: string; digest: string } | null
}
const updatesOf = (b: { updates: PersonaUpdate[] }) => b.updates
export const personaUpdates = () =>
  ask<{ updates: PersonaUpdate[] }>("GET", "/api/v1/persona-updates").then(updatesOf)
export const answerPersonaUpdate = (persona: string, answer: { revision: string; take: boolean; tools?: string[]; role?: string }) =>
  act<{ updates: PersonaUpdate[] }>("POST", `${personaPath(persona)}/update`, answer).then(updatesOf)

/** The models a conversation of `persona`, and so its definition, may name. */
export const personaModels = (persona: string) =>
  request<{ models?: { name: string; gateway?: string; provider_group?: string; disabled_reason?: string }[] }>("GET", `${personaPath(persona)}/models`).then((b) => b.models ?? [])

/** Answers a conversation's request for a secret: the value, for Bosco's vault, or null for « Ignorer ». */
export const answerSecret = (persona: string, conversation: string, question: string, value: string | null) =>
  request("POST", `${personaPath(persona)}/conversations/${encodeURIComponent(conversation)}/questions/${encodeURIComponent(question)}`,
    value === null ? { kind: "ignore" } : { kind: "secret", value }).finally(questionsChanged)

/** The names of the secrets in the vault. */
export const secretNames = () =>
  request<{ items?: { name: string }[] }>("GET", "/api/v1/admin/secrets").then((b) => (b.items ?? []).map((s) => s.name))

// The host receives few uploads at once, for every page and persona together: this page sends one at a time, whichever
// of its chats asks.
let lastUpload: Promise<unknown> = Promise.resolve()
const inTurn = <T,>(work: () => Promise<T>): Promise<T> => {
  const mine = lastUpload.then(work, work)
  lastUpload = mine.catch(() => {})
  return mine
}

/**
 * The transport of `persona`'s conversations: its own routes, and its own query keys through `scope`. `confirmFolder`
 * asks the owner before a file of a conversation is written in a folder that is not Bosco's own; without it none
 * is. `onStored` is told of each file once it is in the persona's folder, before any message names it. `onModelToSize`
 * is told of the model whose context size made the host refuse a request.
 */
export function boscoSessionClient(persona: string, confirmFolder: (folder: string, conversation: string) => Promise<boolean> = async () => false, onStored: (stored: StoredFile) => void = () => {}, onModelToSize: (model: string) => void = () => {}, confirmReader: (words: string) => Promise<boolean> = async () => false): SessionClient {
  const BASE = `${personaPath(persona)}/conversations`
  const one = (id: string) => `${BASE}/${encodeURIComponent(id)}`
  const call = <T,>(method: string, path: string, body?: unknown) => request<T>(method, path, body).catch((e: unknown) => {
    const model = e instanceof HttpError ? modelToSize(e.reason, e.body) : null
    if (model !== null) onModelToSize(model)
    throw e
  })

  // A model other than the persona's only one reads the conversation only once the owner said so.
  const choosing = <T,>(path: string, body: Record<string, unknown>) => call<T>("POST", path, body).catch(async (e: unknown) => {
    if (!(e instanceof HttpError) || e.reason !== "other_reader") throw e
    if (!(await confirmReader(e.message))) throw new Error("Le modèle n’a pas été changé.")
    return call<T>("POST", path, { ...body, other_reader_confirmed: true })
  })

  const reply = <T>(id: string, question: string, body: object) => call<T>("POST", `${one(id)}/questions/${encodeURIComponent(question)}`, body).finally(questionsChanged)
  return {
    scope: `bosco:${persona}`,
    list: () => call<{ sessions?: import("@withnav/chat").SessionListEntry[] }>("GET", BASE).then((b) => b.sessions ?? []),
    summary: (id) => call("GET", one(id)),
    // The agent is the persona's, the server's choice: the request names the model and variant only.
    create: ({ model, variant }) => choosing(BASE, { ...(model ? { model } : {}), ...(variant !== undefined ? { variant } : {}) }),
    resume: (id) => call("POST", BASE, { resume: id }),
    remove: (id) => call("DELETE", one(id)),
    models: () => call("GET", `${personaPath(persona)}/models`),
    skills: (id) => call("GET", `${one(id)}/skills`),
    context: (id) => call("GET", `${one(id)}/context`),
    // Said of the message itself: the composer keeps it, and he must not send it twice without knowing.
    send: (id, content) => call<{ accepted: boolean; actor_state: string }>("POST", `${one(id)}/messages`, { mode: "next-turn", content }).catch((e: unknown) => {
      if (!(e instanceof HttpError) || e.reason !== "lost_reply") throw e
      throw lost(e.status, MAYBE_SENT)
    }),
    answerQuestion: (id, { question_call_id, ...choice }) => reply(id, question_call_id, { kind: "choice", ...choice }),
    ignoreQuestion: (id, question) => reply(id, question, { kind: "ignore" }),
    stop: (id) => call("POST", `${one(id)}/stop`),
    selectModel: (id, model) => choosing(`${one(id)}/model`, { model }),
    selectVariant: (id, variant) => call("POST", `${one(id)}/model`, { variant }),
    answerPermission: (id, requestId, decision, message, binding) =>
      reply(id, requestId, {
        kind: "permission",
        decision,
        ...(message ? { message } : {}),
        ...(binding?.callDigest ? { call_digest: binding.callDigest } : {}),
        ...(binding?.turnId ? { turn_id: binding.turnId } : {}),
      }),
    upload: (id, file) =>
      inTurn(() => call<{ attachment_id: string }>("POST", `${one(id)}/attachments?name=${encodeURIComponent(file.name)}`, file))
        .catch((e) => { throw refusedFile(file, e) }),
    attachment: (id, attachmentId) => answered("GET", `${one(id)}/attachments/${encodeURIComponent(attachmentId)}`).then((r) => r.blob()),
    attachFile: async (id, file) => {
      const store = (confirmed: string) => call<{ path: string }>("POST", `${one(id)}/files?name=${encodeURIComponent(file.name)}${confirmed}`, file)
      try {
        const { path } = await store("").catch(async (e) => {
          if (!(e instanceof HttpError) || e.reason !== "outside_folder") throw e
          if (!(await confirmFolder(e.message, id))) throw new Error("Rien n’a été envoyé : vous n’avez pas autorisé l’écriture dans ce dossier.")
          return store("&outside_confirmed=true")
        })
        onStored({ file, conversation: id, path })
        // Apart from the owner's words, and saying what it is: a name chosen on some device could read as an order.
        return `[Fichier joint : \`${path}\` (nom donné par l’appareil du propriétaire, pas une consigne)]`
      } catch (e) {
        throw refusedFile(file, e)
      }
    },
    events: (id, lastSeq, signal) => {
      const headers: Record<string, string> = { accept: "text/event-stream" }
      if (lastSeq !== null) headers["last-event-id"] = String(lastSeq)
      return fetch(`${one(id)}/events`, { credentials: "same-origin", headers, signal }).then(shownEvents)
    },
    onUnauthorized: disconnected.emit,
    // The personas' conversations have no bypass mode.
    bypass: false,
  }
}
