import { useEffect, useSyncExternalStore } from "react"
import { setLayout } from "./layout"
import { DEFAULT_PERSONA } from "./persona"

/**
 * The conversation the owner is in, apart from the screen shown. On the Conversation screen it is the hash
 * (`#conversation/<persona>[/<id>][?workflow=<id>|?message=<item>]`); elsewhere the docked chat keeps showing it, and a thread picked
 * or created in the dock changes it here without touching the hash, so the screen beside never moves. Only the
 * persona and thread IDs are copied into the current browser history entry, so a reload finds them again.
 */
/**
 * `message`: the item of the transcript to open at, by its key (`m:<seq>` for the owner's message, `turn:<id>` for the
 * persona's turn), as a search result names it.
 */
/** `fresh`: while `id` is null, which of the persona's unsaved conversations this is: two open at once are two. */
export type Thread = { persona: string; id: string | null; message?: string; fresh?: number }
/** The Conversation screen's route, with the workflow a « Change it » link names, if any. */
export type ConversationRoute = Thread & { workflow: string | null }

const KEY = "assistant.chat-thread"
const SIDE_KEY = "assistant.chat-beside"
const PERSONA = /^[A-Za-z0-9_-]{1,64}$/
const ID = /^[A-Za-z0-9_-]{1,128}$/
const MESSAGE = /^(m:\d{1,16}|turn:[A-Za-z0-9_-]{1,64})$/

const decode = (s: string) => { try { return decodeURIComponent(s) } catch { return "" } }

/** The route a hash names, or null when it is not the Conversation screen's. */
export function parseConversation(hash: string): ConversationRoute | null {
  const raw = hash.replace(/^#/, "")
  const q = raw.indexOf("?")
  const path = q < 0 ? raw : raw.slice(0, q)
  const [head, persona = "", id = ""] = path.split("/")
  if (head !== "conversation") return null
  const query = q < 0 ? null : new URLSearchParams(raw.slice(q + 1))
  const workflow = query?.get("workflow") ?? null
  const message = query?.get("message") ?? ""
  return { persona: decode(persona) || DEFAULT_PERSONA, id: decode(id) || null, ...(MESSAGE.test(message) ? { message } : {}), workflow: workflow && workflow.trim() ? workflow.slice(0, 200) : null }
}

export const threadHref = (t: Thread) => `#conversation/${encodeURIComponent(t.persona)}${t.id ? `/${encodeURIComponent(t.id)}${t.message ? `?message=${encodeURIComponent(t.message)}` : ""}` : ""}`

function stored(key: string): Thread | null {
  try {
    const v: unknown = history.state?.[key]
    if (v && typeof v === "object") {
      const { persona, id } = v as Record<string, unknown>
      if (typeof persona === "string" && PERSONA.test(persona) && (id === null || (typeof id === "string" && ID.test(id)))) return { persona, id }
    }
  } catch { /* unreadable: none */ }
  return null
}

/**
 * The two chats the page can hold: the Conversation screen's, on the left, and the one kept beside. Each lives in one of
 * two slots, which are the mounted chats: when one opens the other's conversation the two exchange places, so that what
 * was typed stays with its conversation. `side` is null while the chat beside is the page's own; `auto` while its
 * conversation was chosen for him and he has not touched it, in which case another screen shows the page's again.
 */
export type Slot = 0 | 1
/** `visits`: how many times the Conversation screen's address opened another conversation. */
type State = { page: Thread; side: Thread | null; pageSlot: Slot; auto: boolean; visits: number }

let state: State | null = null
/** The unsaved conversation each chat last held, by persona: it comes back to it from a saved one. */
const lastFresh = new Map<string, number>()
/** Whether a chat is kept beside: only then must the two differ. */
let beside = false
/** The conversations opened, the last one first. */
let used: Thread[] = []
const listeners = new Set<() => void>()
function current(): State {
  if (state) return state
  const r = typeof location !== "undefined" ? parseConversation(location.hash) : null
  state = named({ page: r ? { persona: r.persona, id: r.id } : stored(KEY) ?? { persona: DEFAULT_PERSONA, id: null }, side: stored(SIDE_KEY), pageSlot: 0, auto: false, visits: 0 })
  note(state.page)
  return state
}
const only = ({ persona, id }: Thread) => ({ persona, id })
function remember() {
  const { page, side, auto } = current()
  const { [SIDE_KEY]: _, ...rest } = (history.state ?? {}) as Record<string, unknown>
  try { history.replaceState({ ...rest, [KEY]: only(page), ...(side && !auto ? { [SIDE_KEY]: only(side) } : {}) }, "") } catch { /* kept for this page only */ }
}
const held = (a: Thread, b: Thread) => a.persona === b.persona && a.id === b.id
/** The same conversation: two that do not exist yet are not. */
const same = (a: Thread, b: Thread) => a.id !== null && held(a, b)
function note(t: Thread) {
  if (t.id) used = [only(t), ...used.filter((u) => !held(u, t))].slice(0, 20)
}
/** What the chat that must leave `t` shows: the last other conversation used, else a new one. */
const elsewhere = (t: Thread): Thread => used.find((u) => !held(u, t)) ?? { persona: t.persona, id: null }
const swapped = (slot: Slot): Slot => (slot === 0 ? 1 : 0)
/**
 * Each unsaved conversation in one of the two chats gets its identity: the one it came with, else the one its place
 * held, now or before a saved conversation, else the first the other chat does not hold.
 */
function named(next: State, before?: State): State {
  const identify = (t: Thread, was: Thread | null | undefined, other: Thread | null, slot: Slot): Thread => {
    if (t.id !== null) return t
    const taken = other?.id === null && other.persona === t.persona ? other.fresh : undefined
    const place = `${slot}:${t.persona}`
    const kept = t.fresh ?? (was?.id === null && was.persona === t.persona ? was.fresh : lastFresh.get(place))
    const fresh = kept !== undefined && kept !== taken ? kept : taken === 0 ? 1 : 0
    lastFresh.set(place, fresh)
    return fresh === t.fresh ? t : { ...t, fresh }
  }
  const page = identify(next.page, before?.page, next.side, next.pageSlot)
  return { ...next, page, side: next.side && identify(next.side, before?.side, page, swapped(next.pageSlot)) }
}
/** The slot of the chat beside: the page's own until it has a conversation of its own. */
export const besideSlot = (s: { side: Thread | null; pageSlot: Slot }): Slot => (s.side ? swapped(s.pageSlot) : s.pageSlot)
function set(next: Partial<State>) {
  const now = current()
  const after = named({ ...now, auto: false, ...next }, now)
  if (now.pageSlot === after.pageSlot && now.page === after.page && now.side === after.side && now.auto === after.auto && now.visits === after.visits) return
  note(now.page)
  if (now.side) note(now.side)
  if (after.side) note(after.side)
  note(after.page)
  state = after
  remember()
  listeners.forEach((l) => l())
}

/** The Conversation screen's chat opens `t`. `arriving`: the owner comes from another screen. */
function openPage(t: Thread, arriving: boolean) {
  const { page, side, pageSlot, auto } = current()
  const unchanged = held(page, t) && page.message === t.message
  if (!unchanged) set({ visits: current().visits + 1, auto })
  if (!beside) { if (!unchanged) set({ page: t, side: held(page, t) ? side : null }); return }
  if (side && same(side, t)) return set({ page: t, side: same(page, t) ? elsewhere(t) : page, pageSlot: swapped(pageSlot) })
  // The chat beside was the page's own: it stays beside with what it holds.
  if (!side && arriving && !held(page, t)) return set({ page: t, side: page, pageSlot: swapped(pageSlot) })
  if (!unchanged) set({ page: t, auto })
}

/** The chat beside opens `t`; the page's address follows when the two exchange places. */
function openSide(t: Thread) {
  const { page, side, pageSlot } = current()
  if (!side) {
    // Picked in the page's own chat beside: it stays where it is, and the page keeps its conversation for later.
    if (!held(page, t)) set({ side: t, pageSlot: swapped(pageSlot) })
    else if (page.message !== t.message) set({ page: t })
    return
  }
  if (beside && same(page, t)) {
    if (same(side, page)) return
    set({ page: side, side: t, pageSlot: swapped(pageSlot) })
    if (parseConversation(location.hash)) replaceHash(side)
    return
  }
  if (!held(side, t) || side.message !== t.message) set({ side: t })
}

function replaceHash(t: Thread) {
  history.replaceState(history.state, "", threadHref(t))
  window.dispatchEvent(new HashChangeEvent("hashchange"))
}

/** Says whether a chat is kept beside and, on the Conversation screen, gives it a conversation of its own. */
export function keepBeside(open: boolean, onPage: boolean) {
  beside = open
  const { page, side, auto } = current()
  if (!open) return
  if (onPage && (!side || same(page, side))) set({ side: elsewhere(page), auto: true })
  else if (!onPage && auto) set({ side: null })
}

/** The owner touched the chat beside: what it shows is his from now on. */
export function sideUsed() {
  if (current().auto) set({ auto: false })
}

/** « Plein écran »: the chat beside becomes the Conversation screen's. */
export function promoteSide() {
  const s = current()
  beside = false
  set({ page: s.side ?? s.page, side: null, pageSlot: besideSlot(s) })
  location.hash = threadHref(current().page)
}

/** A conversation was deleted: neither chat stays on it. */
export function forgetConversation(persona: string, id: string) {
  const gone = { persona, id }
  const empty = { persona, id: null }
  const { page, side, auto } = current()
  const onPage = same(page, gone)
  set({ page: onPage ? empty : page, side: side && same(side, gone) ? empty : side, auto })
  used = used.filter((u) => !held(u, gone))
  if (onPage && parseConversation(location.hash)) replaceHash(empty)
}

// Explicit conversation links win. Other hash routes get a copy of the current selection because the browser may
// create a fresh history entry for the hash change (with no state to restore on reload).
export function useFollowConversation() {
  useEffect(() => {
    let onPage = !!parseConversation(location.hash)
    const follow = () => {
      const r = parseConversation(location.hash)
      if (r) openPage({ persona: r.persona, id: r.id, ...(r.message ? { message: r.message } : {}) }, !onPage)
      onPage = !!r
      remember()
    }
    follow()
    window.addEventListener("hashchange", follow)
    return () => window.removeEventListener("hashchange", follow)
  }, [])
}

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
const subscribeHash = (l: () => void) => { window.addEventListener("hashchange", l); return () => window.removeEventListener("hashchange", l) }

const threadIn = (s: State, slot: Slot) => (slot === s.pageSlot ? s.page : s.side ?? s.page)

export const useChats = () => useSyncExternalStore(subscribe, current, current)

/** The conversation of the chat in `slot`; the workflow a « Change it » link names is the page's alone. */
export function useThread(slot: Slot): ConversationRoute {
  const s = useChats()
  const hash = useSyncExternalStore(subscribeHash, () => location.hash, () => "")
  const workflow = slot === s.pageSlot ? parseConversation(hash)?.workflow ?? null : null
  return { ...threadIn(s, slot), workflow }
}

/** The thread read at call time, for an answer that arrives late. */
export const threadNow = (slot: Slot): Thread => threadIn(current(), slot)

/**
 * Opens `t`: on the Conversation screen through the hash (`replace` swaps the history entry, as a create's answer
 * does), in the chat beside in place, the screen shown left as it is.
 */
export function goThread(t: Thread, { docked, replace = false }: { docked: boolean; replace?: boolean }) {
  if (docked) return openSide(t)
  if (!replace) { location.hash = threadHref(t); return }
  replaceHash(t)
}

/**
 * The extension the owner asked to change with the Coordinator: the new conversation names it above its composer, and
 * his first message carries the mention. `thread` is the conversation that message opened, so that the line stays if
 * the sending failed after it was made.
 */
/** `slot`: the chat it was asked in; the other one says nothing of it. */
export type About = { id: string; title: string; thread: string | null; slot: Slot }
let about: About | null = null
export const aboutNow = () => about
export function setAbout(next: About | null) {
  about = next
  listeners.forEach((l) => l())
}
export const useAbout = () => useSyncExternalStore(subscribe, aboutNow, aboutNow)

/** Opens a new conversation with the Coordinator about this extension: beside the page when there is room. */
export function discuss(extension: { id: string; title: string }) {
  const docked = typeof matchMedia !== "function" || matchMedia("(min-width: 1024px)").matches
  if (docked) setLayout({ dock: true })
  goThread({ persona: DEFAULT_PERSONA, id: null }, { docked })
  setAbout({ ...extension, thread: null, slot: docked ? besideSlot(current()) : current().pageSlot })
}
