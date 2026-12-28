import { useSyncExternalStore } from "react"
import { WITHHELD } from "../display/display"
import { displayOf, fieldOf, type DisplayData, type Field, type With } from "../display/read"
import { runQuestionOf, EngineError, type AgentDecision, type AgentQuestion, type RunQuestion } from "../engine/api"
import { PROPOSAL_ANSWERED } from "../engine/proposal"
import { isObject, type Json } from "../json"

/** What the page knows of the owner's apps: read on its own clock, and again after each thing he does. */
export type ViewItem = { name: string; title: string; place: string; icon?: string; color?: string; held?: boolean; html?: boolean }
export type ToolItem = { name: string; label: string; description: string; fields: Field[] }
export type Trigger = { name: string; title: string; when: string; model?: string; paused: boolean; writes?: boolean; running: boolean; next_at?: string; last_at?: string; published_at?: string; trouble?: string }
export type AppItem = { id: string; title: string; state: string; version?: number; written?: number; reason?: string; proposal?: string; views: ViewItem[]; drops: ToolItem[]; triggers?: Trigger[] }
export type Ability = { about: string; text: string; warn: boolean }
export type Version = { version: number; hash: string; sentence: string; state: string; at: string; active: boolean }
export type Detail = { item: AppItem; abilities: Ability[]; tables: [string, number][]; versions: Version[]; copies: string[]; silenced?: boolean }
export type ViewShown = { version: number; display?: DisplayData; at?: string; error?: string; new?: string[]; data?: unknown }
export type Shown = { label: string; view: string; from: string; display: DisplayData }
/** What an answer does to the data, in Bosco’s sentences; `rows` are the owner’s own. */
export type DataEffect = { title: string; changes: { text: string; rows: string[]; warn: boolean }[] }
export type Evidence = { shows: Shown[]; tests: string[]; rehearsals: string[]; tried: boolean; made_up: boolean; withheld: string[]; missing_secrets: string[]; data?: DataEffect }
export type FileChange = { name: string; text?: string; old?: string }
export type Aside = { folder: string; id: string; title: string; at: string; size: number; version?: number; tables: [string, number][]; state: string; reason?: string; back?: number }
/** What an app's proposal shows. */
export type ShownApp = {
  id: string; title: string; version: number; base_version?: number; sentence: string; hash: string; removal: boolean
  abilities: Ability[]; added: string[]; dropped: string[]; evidence: Evidence; files: FileChange[]
}
/** What a button wants to send outside, in Bosco's words: nothing has left. */
export type SendAsk = { id: string; app: string; button: string; target: string; request?: { covers: string; secrets: { header: string; secret: string; before: string; after: string }[] }; fields: { name: string; value: string; data: boolean }[]; changed: boolean; over?: string }
export type Pressed = { sent?: string; said?: string; display?: DisplayData; warn?: string; question?: OwnerQuestion }
/** One thing that waits for the owner's answer, whichever work asks it (`GET /api/v1/questions`). */
export type OwnerQuestion = { id: string; from: string; text: string; href?: string; expires_at?: string } & (
  { kind: "run"; detail: RunQuestion } | { kind: "app"; detail: SendAsk } | { kind: "agent"; detail: AgentQuestion } | { kind: "conversation" })
export type Reply = { reply: "option"; option: string } | { reply: "allow"; always?: boolean } | { reply: "refuse" } | { reply: "ignore" }

const item = (o: AppItem): AppItem => ({
  ...o,
  views: o.views ?? [],
  triggers: o.triggers ?? [],
  drops: (o.drops ?? []).map((t) => ({ ...t, fields: t.fields.map(fieldOf) })),
})
const ability = (a: Ability): Ability => ({ ...a, warn: a.warn ?? false })

/** Why the server refused, in the words it wrote for the owner when it wrote some. */
async function read(response: Response): Promise<Json> {
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) { if (isObject(body)) return body; throw new EngineError(response.status, "réponse illisible") }
  const problem = isObject(body) ? body as { code?: string; errors?: { message?: string }[] } : {}
  const told = problem.errors?.find((e) => e.message)?.message
  if (told && problem.code === "app_refused") throw new Error(told)
  // A question settled elsewhere: what became of it is the answer to read.
  if (told && problem.code === "question_gone") return { warn: told }
  if (told && problem.code === "allow_refused") throw new Error(told)
  throw new EngineError(response.status, problem.code ?? null)
}

const get = (path: string) => fetch(path, { credentials: "same-origin" }).then(read)
const post = (path: string, body?: object) => fetch(path, { method: "POST", credentials: "same-origin", headers: { "content-type": "application/json", "x-bosco-request": "1" }, body: JSON.stringify(body ?? {}) })
const of = (id: string, what = "") => `/api/v1/apps/${encodeURIComponent(id)}${what}`

export async function openView(id: string, view: string, given: With, again = false): Promise<ViewShown> {
  const o = await post(of(id, "/view"), { view, with: given, again }).then(read) as unknown as ViewShown
  return { ...o, display: displayOf(o.display) }
}

/** An address that serves the app's own page once, to this browser. */
export const openPage = (id: string, view: string, version: number) => post(of(id, "/page"), { view, version }).then(read).then((o) => o.address as string)

/** A name for one press. `crypto.randomUUID` is missing where Bosco is reached without https, as at home. */
const callName = () => Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, "0")).join("")

/** Nobody knows what Bosco did with a press: its reply never came, or cannot be read. */
export class Unknown extends Error {}

/** Posts what may be sent twice: when the reply is lost it is sent again as it was, and Bosco does it once. */
async function once(path: string, body: object): Promise<Pressed> {
  const send = () => post(path, body)
  let lost = false
  let o: Json
  try {
    o = await send().catch(() => { lost = true; return send() }).then(read)
  } catch (e) {
    // A refusal in Bosco's own words is given after he looked at what this press had sent. Anything else leaves open
    // that a sending was done: a first one that was lost, or a reply that says nothing readable.
    const refused = e instanceof Error && e.constructor === Error
    const answered = e instanceof EngineError && e.status !== null && e.status >= 400 && e.status < 500
    if (!refused && (lost || !answered)) throw new Unknown("La réponse de Bosco s’est perdue : on ne sait pas si c’est fait. Regardez avant de recommencer.")
    throw e
  }
  const pressed = o as unknown as Pressed
  return { sent: pressed.sent, said: pressed.said, display: displayOf(pressed.display), warn: pressed.warn, question: pressed.question && questionOf(pressed.question) }
}

/** Calls a tool under a name of its own. `version` is that of the page it was pressed on: Bosco refuses it when
 * another one is in service. */
export const pressTool = (id: string, tool: string, given: With, version: number) => once(of(id, "/press"), { tool, with: given, version, call: callName() })

/** Has Aujourd'hui read again what waits for him, as after a proposal. */
export const questionsChanged = () => window.dispatchEvent(new Event(PROPOSAL_ANSWERED))

/** The owner's answer to a question, whichever work asked it. */
export const answerQuestion = (id: string, reply: Reply) => once(`/api/v1/questions/${encodeURIComponent(id)}`, reply).finally(questionsChanged)

/** What waits for the owner; with `task`, that task's agent questions and what it was answered. */
export async function listQuestions(task?: string): Promise<{ items: OwnerQuestion[]; decided: AgentDecision[] }> {
  const o = await get(`/api/v1/questions${task === undefined ? "" : `?task=${encodeURIComponent(task)}`}`)
  return { items: (o.items as unknown as OwnerQuestion[]).map(questionOf), decided: (o.decided as AgentDecision[] | undefined) ?? [] }
}

function questionOf(q: OwnerQuestion): OwnerQuestion {
  const of = { id: q.id, from: q.from, text: q.text, href: q.href, expires_at: q.expires_at }
  if (q.kind === "conversation" || q.kind === "agent") return { ...of, ...q }
  if (q.kind === "app") return { ...of, kind: "app", detail: sendAsk(q.detail) }
  return { ...of, kind: "run", detail: runQuestionOf(q.detail) }
}

const sendAsk = (o: SendAsk): SendAsk => ({
  ...o, changed: o.changed ?? false,
  fields: o.fields.map((f) => ({ ...f, data: f.data ?? false })),
})

export async function sendFile(file: File): Promise<string> {
  const o = await fetch(`/api/v1/app-files?name=${encodeURIComponent(file.name)}`, { method: "POST", credentials: "same-origin", headers: { "x-bosco-request": "1" }, body: file }).then(read)
  return o.token as string
}

export async function readAside(): Promise<Aside[]> {
  const o = await get("/api/v1/apps-aside")
  return o.items as Aside[]
}
const aside = (folder: string, what: string) => `/api/v1/apps-aside/${encodeURIComponent(folder)}${what}`
export const askRestore = (folder: string) => post(aside(folder, "/restore")).then(read).then((o) => o.proposal as string)
export async function eraseAside(folder: string): Promise<void> {
  const response = await post(aside(folder, "/erase"))
  if (!response.ok) await read(response)
}

export async function readDetail(id: string): Promise<Detail> {
  const o = await get(of(id)) as unknown as Detail
  return { ...o, item: item(o.item), abilities: o.abilities.map(ability) }
}

/** The `app` of a proposal, every list it may omit made empty. */
export function appOf(o: unknown): ShownApp | undefined {
  if (!isObject(o)) return undefined
  const a = o as unknown as ShownApp
  const e = a.evidence ?? ({} as Evidence)
  return {
    ...a, removal: a.removal ?? false, abilities: (a.abilities ?? []).map(ability), added: a.added ?? [], dropped: a.dropped ?? [], files: a.files ?? [],
    evidence: {
      ...e, shows: (e.shows ?? []).map((s) => ({ ...s, display: displayOf(s.display)! })), tests: e.tests ?? [],
      rehearsals: e.rehearsals ?? [], tried: e.tried ?? false, made_up: e.made_up ?? false, withheld: e.withheld ?? [], missing_secrets: e.missing_secrets ?? [],
      data: e.data && { ...e.data, changes: (e.data.changes ?? []).map((c) => ({ ...c, rows: c.rows ?? [], warn: c.warn ?? false })) },
    },
  }
}

/** Proposes to bring a version back or to take the app away: the owner answers it like any other. */
export const askBack = (id: string, version: number) => post(of(id, "/back"), { version }).then(read).then((o) => o.proposal as string)
export const askRemoval = (id: string) => post(of(id, "/removal")).then(read).then((o) => o.proposal as string)
/** Starts a trigger now, pauses or resumes it. A run goes on after the answer: the list says when it ends. */
export async function askTrigger(id: string, name: string, action: "run" | "pause" | "resume"): Promise<void> {
  const response = await post(of(id, "/trigger"), { name, action })
  if (!response.ok) await read(response)
}
export async function askSilence(id: string, silenced: boolean): Promise<void> {
  const response = await post(of(id, "/messages"), { silenced })
  if (!response.ok) await read(response)
}
export async function lookAgain(id: string): Promise<void> {
  const response = await post(of(id, "/retry"))
  if (!response.ok) await read(response)
}

const EVERY_MS = 15_000
let known: AppItem[] | null = null
let timer: ReturnType<typeof setTimeout> | undefined
const listeners = new Set<() => void>()

/** Reads the list again now; the last good one stays when Bosco does not answer, and the screen's own reading says so. */
export async function refreshApps(): Promise<void> {
  clearTimeout(timer)
  try {
    const body = await get("/api/v1/apps")
    const next = (body.items as AppItem[]).map(item)
    if (JSON.stringify(next) !== JSON.stringify(known)) { known = next; listeners.forEach((l) => l()) }
  } catch { /* said by what the owner opens */ }
  clearTimeout(timer)
  if (listeners.size) timer = setTimeout(() => void refreshApps(), EVERY_MS)
}
const subscribe = (listener: () => void) => {
  listeners.add(listener)
  if (listeners.size === 1) void refreshApps()
  return () => { listeners.delete(listener); if (!listeners.size) clearTimeout(timer) }
}
/** The apps, `null` until the first reading. */
export const useApps = () => useSyncExternalStore(subscribe, () => known, () => null)
/** Forgets the last reading, between two tests. */
export const forgetApps = () => { known = null }

/** The address each picture of `display` is served from, by the name it has there. */
export function picturesOf(display: DisplayData): Record<string, string> {
  const names = display.blocks.flatMap((b) => (b.type === "list" ? b.items.flatMap((i) => (i.image && i.image !== WITHHELD ? i.image : [])) : []))
  return Object.fromEntries(names.map((name) => [name, `/api/v1/app-media/${encodeURIComponent(name.replace(/^media:/, ""))}`]))
}
