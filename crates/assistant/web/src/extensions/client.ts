import { useSyncExternalStore } from "react"
import { WITHHELD } from "../display/display"
import { displayOf, fieldOf, type DisplayData, type Field, type With } from "../display/read"
import { cardOf, EngineError, type AgentDecision, type AgentQuestion, type EngineCard } from "../engine/api"
import { PROPOSAL_ANSWERED } from "../engine/proposal"

/** What the page knows of the owner's extensions: read on its own clock, and again after each thing he does. */
export type ViewItem = { name: string; title: string; place: string; icon?: string; color?: string; held?: boolean; html?: boolean }
export type ToolItem = { name: string; label: string; description: string; fields: Field[] }
export type Meeting = { name: string; title: string; when: string; model?: string; paused: boolean; writes?: boolean; running: boolean; next_at?: string; last_at?: string; published_at?: string; trouble?: string; waiting: number }
export type ExtensionItem = { id: string; title: string; state: string; version?: number; written?: number; reason?: string; card_id?: string; views: ViewItem[]; drops: ToolItem[]; meetings?: Meeting[] }
export type Ability = { about: string; text: string; warn: boolean }
export type Version = { version: number; hash: string; sentence: string; state: string; at: string; active: boolean }
export type Detail = { item: ExtensionItem; abilities: Ability[]; tables: [string, number][]; versions: Version[]; copies: string[]; silenced?: boolean }
export type ViewShown = { version: number; display?: DisplayData; at?: string; error?: string; new?: string[]; data?: unknown }
export type Shown = { label: string; view: string; from: string; display: DisplayData }
/** What an answer does to the data, in Bosco’s sentences; `rows` are the owner’s own. */
export type DataEffect = { title: string; changes: { text: string; rows: string[]; warn: boolean }[] }
export type Evidence = { shows: Shown[]; tests: string[]; rehearsals: string[]; totals: string[]; tried: boolean; made_up: boolean; withheld: string[]; missing_secrets: string[]; unproven: string[]; data?: DataEffect }
export type FileChange = { name: string; text?: string; old?: string }
export type Aside = { folder: string; id: string; title: string; at: string; size: number; version?: number; tables: [string, number][]; state: string; reason?: string; back?: number }
export type ExtensionCard = {
  restores: boolean
  card_id: string; id: string; title: string; version: number; base_version?: number; sentence: string; removal: boolean
  abilities: Ability[]; added: string[]; dropped: string[]; evidence: Evidence; files: FileChange[]
}
/** What a button wants to send outside, in Bosco's words: nothing has left. */
export type SendAsk = { id: string; extension: string; button: string; target: string; request?: { covers: string; secrets: { header: string; secret: string; before: string; after: string }[] }; fields: { name: string; value: string; data: boolean }[]; changed: boolean; over?: string }
export type Pressed = { sent?: string; said?: string; display?: DisplayData; warn?: string; question?: OwnerQuestion }
/** One thing that waits for the owner's answer, whichever work asks it (`GET /api/v1/questions`). */
export type OwnerQuestion = { id: string; from: string; text: string; href?: string; expires_at?: string } & (
  { kind: "run"; detail: EngineCard } | { kind: "app"; detail: SendAsk } | { kind: "agent"; detail: AgentQuestion } | { kind: "conversation" })
export type Reply = { reply: "option"; option: string } | { reply: "allow"; always?: boolean } | { reply: "refuse" } | { reply: "ignore" }

type Json = Record<string, unknown>
const isObject = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v)
const str = (v: unknown) => (typeof v === "string" ? v : undefined)
const text = (v: unknown) => str(v) ?? ""
const num = (v: unknown) => (typeof v === "number" ? v : undefined)
const list = <T,>(v: unknown, read: (o: Json) => T): T[] => (Array.isArray(v) ? v.filter(isObject).map(read) : [])
const strings = (v: unknown) => (Array.isArray(v) ? v.filter((s): s is string => typeof s === "string") : [])

const item = (o: Json): ExtensionItem => ({
  id: text(o.id), title: text(o.title), state: text(o.state), version: num(o.version), written: num(o.written), reason: str(o.reason), card_id: str(o.card_id),
  views: list(o.views, (v) => ({ name: text(v.name), title: text(v.title), place: text(v.place), icon: str(v.icon), color: str(v.color), held: v.held === true, html: v.html === true })),
  meetings: list(o.meetings, (m) => ({ name: text(m.name), title: text(m.title), when: text(m.when), model: str(m.model), paused: m.paused === true, writes: m.writes === true, running: m.running === true, next_at: str(m.next_at), last_at: str(m.last_at), published_at: str(m.published_at), trouble: str(m.trouble), waiting: num(m.waiting) ?? 0 })),
  drops: list(o.drops, (t) => ({ name: text(t.name), label: text(t.label), description: text(t.description), fields: list(t.fields, fieldOf).filter((f) => f !== null) })),
})
const ability = (o: Json): Ability => ({ about: text(o.about), text: text(o.text), warn: o.warn === true })

/** Why the server refused, in the words it wrote for the owner when it wrote some. */
async function read(response: Response): Promise<Json> {
  const body: unknown = await response.json().catch(() => null)
  if (response.ok) { if (isObject(body)) return body; throw new EngineError(response.status, "réponse illisible") }
  const problem = isObject(body) ? body : {}
  const told = list(problem.errors, (e) => str(e.message)).find((m) => m)
  if (told && problem.code === "extension_refused") throw new Error(told)
  // A question settled elsewhere: what became of it is the answer to read.
  if (told && problem.code === "question_gone") return { warn: told }
  if (told && problem.code === "allow_refused") throw new Error(told)
  throw new EngineError(response.status, str(problem.code) ?? null)
}

const get = (path: string) => fetch(path, { credentials: "same-origin" }).then(read)
const post = (path: string, body?: object) => fetch(path, { method: "POST", credentials: "same-origin", headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(body ?? {}) })
const of = (id: string, what = "") => `/api/v1/extensions/${encodeURIComponent(id)}${what}`

export async function openView(id: string, view: string, given: With, again = false): Promise<ViewShown> {
  const o = await post(of(id, "/view"), { view, with: given, again }).then(read)
  return { version: num(o.version) ?? 0, display: displayOf(o.display), at: str(o.at), error: str(o.error), new: Array.isArray(o.new) ? strings(o.new) : undefined, data: o.data }
}

/** An address that serves the extension's own page once, to this browser. */
export const openPage = (id: string, view: string, version: number) => post(of(id, "/page"), { view, version }).then(read).then((o) => text(o.address))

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
    const answered = e instanceof EngineError && (e.code === "disk_full" || (e.status !== null && e.status >= 400 && e.status < 500))
    if (!refused && (lost || !answered)) throw new Unknown("La réponse de Bosco s’est perdue : on ne sait pas si c’est fait. Regardez avant de recommencer.")
    throw e
  }
  return { sent: str(o.sent), said: str(o.said), display: displayOf(o.display), warn: str(o.warn), question: questionOf(o.question) ?? undefined }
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
  if (!Array.isArray(o.items)) throw new EngineError(200, "réponse illisible")
  return { items: o.items.map(questionOf).filter((q) => q !== null), decided: Array.isArray(o.decided) ? o.decided as AgentDecision[] : [] }
}

function questionOf(o: unknown): OwnerQuestion | null {
  if (!isObject(o) || typeof o.id !== "string") return null
  const of = { id: o.id, from: text(o.from), text: text(o.text), href: str(o.href), expires_at: str(o.expires_at) }
  if (o.kind === "conversation") return { ...of, kind: o.kind }
  if (!isObject(o.detail)) return null
  if (o.kind === "app") return { ...of, kind: o.kind, detail: sendAsk(o.detail) }
  if (o.kind === "agent") return { ...of, kind: o.kind, detail: o.detail as unknown as AgentQuestion }
  const card = o.kind === "run" ? cardOf(o.detail) : null
  return card && { ...of, kind: "run", detail: card }
}

const sendAsk = (o: Json): SendAsk => ({
  id: text(o.id), extension: text(o.extension), button: text(o.button), target: text(o.target), changed: o.changed === true, over: str(o.over),
  request: isObject(o.request) ? { covers: text(o.request.covers), secrets: list(o.request.secrets, (s) => ({ header: text(s.header), secret: text(s.secret), before: text(s.before), after: text(s.after) })) } : undefined,
  fields: list(o.fields, (f) => ({ name: text(f.name), value: text(f.value), data: f.data === true })),
})

export async function sendFile(file: File): Promise<string> {
  const o = await fetch(`/api/v1/extension-files?name=${encodeURIComponent(file.name)}`, { method: "POST", credentials: "same-origin", headers: { "x-assistant-request": "1" }, body: file }).then(read)
  return text(o.token)
}

const counts = (v: unknown) => (Array.isArray(v) ? v.filter((t): t is [string, number] => Array.isArray(t) && typeof t[0] === "string" && typeof t[1] === "number") : [])

export async function readAside(): Promise<Aside[]> {
  const o = await get("/api/v1/extensions-aside")
  return list(o.items, (a) => ({ folder: text(a.folder), id: text(a.id), title: text(a.title), at: text(a.at), size: num(a.size) ?? 0, version: num(a.version), tables: counts(a.tables), state: text(a.state), reason: str(a.reason), back: num(a.back) }))
}
const aside = (folder: string, what: string) => `/api/v1/extensions-aside/${encodeURIComponent(folder)}${what}`
export const askRestore = (folder: string) => post(aside(folder, "/restore")).then(read).then((o) => text(o.card_id))
export async function eraseAside(folder: string): Promise<void> {
  const response = await post(aside(folder, "/erase"))
  if (!response.ok) await read(response)
}

export async function readDetail(id: string): Promise<Detail> {
  const o = await get(of(id))
  return {
    item: item(isObject(o.item) ? o.item : {}), abilities: list(o.abilities, ability), copies: strings(o.copies), silenced: typeof o.silenced === "boolean" ? o.silenced : undefined,
    tables: counts(o.tables),
    versions: list(o.versions, (v) => ({ version: num(v.version) ?? 0, hash: text(v.hash), sentence: text(v.sentence), state: text(v.state), at: text(v.at), active: v.active === true })),
  }
}

export async function readCard(cardId: string): Promise<ExtensionCard> {
  const o = await get(`/api/v1/cards/${encodeURIComponent(cardId)}/extension`)
  const e = isObject(o.evidence) ? o.evidence : {}
  return {
    card_id: text(o.card_id), id: text(o.id), title: text(o.title), version: num(o.version) ?? 0, base_version: num(o.base_version), sentence: text(o.sentence), removal: o.removal === true, restores: o.restores === true,
    abilities: list(o.abilities, ability), added: strings(o.added), dropped: strings(o.dropped),
    evidence: {
      shows: list(e.shows, (s) => ({ label: text(s.label), view: text(s.view), from: text(s.from), display: displayOf(s.display) })).filter((s): s is Shown => !!s.display),
      tests: strings(e.tests), rehearsals: strings(e.rehearsals), totals: strings(e.totals), tried: e.tried === true, made_up: e.made_up === true, withheld: strings(e.withheld), missing_secrets: strings(e.missing_secrets), unproven: strings(e.unproven),
      data: isObject(e.data) ? { title: text(e.data.title), changes: list(e.data.changes, (c) => ({ text: text(c.text), rows: strings(c.rows), warn: c.warn === true })) } : undefined,
    },
    files: list(o.files, (f) => ({ name: text(f.name), text: str(f.text), old: str(f.old) })),
  }
}

/** Asks for a card that brings a version back or takes the extension away: the owner answers it like any other. */
export const askBack = (id: string, version: number) => post(of(id, "/back"), { version }).then(read).then((o) => text(o.card_id))
export const askRemoval = (id: string) => post(of(id, "/removal")).then(read).then((o) => text(o.card_id))
/** Starts a rendez-vous now, pauses or resumes it. A run goes on after the answer: the list says when it ends. */
export async function askMeeting(id: string, name: string, action: "run" | "pause" | "resume"): Promise<void> {
  const response = await post(of(id, "/meeting"), { name, action })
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
let known: ExtensionItem[] | null = null
let timer: ReturnType<typeof setTimeout> | undefined
const listeners = new Set<() => void>()

/** Reads the list again now; the last good one stays when Bosco does not answer, and the screen's own reading says so. */
export async function refreshExtensions(): Promise<void> {
  clearTimeout(timer)
  try {
    const next = list((await get("/api/v1/extensions")).items, item)
    if (JSON.stringify(next) !== JSON.stringify(known)) { known = next; listeners.forEach((l) => l()) }
  } catch { /* said by what the owner opens */ }
  clearTimeout(timer)
  if (listeners.size) timer = setTimeout(() => void refreshExtensions(), EVERY_MS)
}
const subscribe = (listener: () => void) => {
  listeners.add(listener)
  if (listeners.size === 1) void refreshExtensions()
  return () => { listeners.delete(listener); if (!listeners.size) clearTimeout(timer) }
}
/** The extensions, `null` until the first reading. */
export const useExtensions = () => useSyncExternalStore(subscribe, () => known, () => null)
/** Forgets the last reading, between two tests. */
export const forgetExtensions = () => { known = null }

/** The address each picture of `display` is served from, by the name it has there. */
export function picturesOf(display: DisplayData): Record<string, string> {
  const names = display.blocks.flatMap((b) => (b.type === "list" ? b.items.flatMap((i) => (i.image && i.image !== WITHHELD ? i.image : [])) : []))
  return Object.fromEntries(names.map((name) => [name, `/api/v1/extension-media/${encodeURIComponent(name.replace(/^media:/, ""))}`]))
}
