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
export type Thread = { persona: string; id: string | null; message?: string }
/** The Conversation screen's route, with the workflow a « Change it » link names, if any. */
export type ConversationRoute = Thread & { workflow: string | null }

const KEY = "assistant.chat-thread"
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

function stored(): Thread {
  try {
    const v: unknown = history.state?.[KEY]
    if (v && typeof v === "object") {
      const { persona, id } = v as Record<string, unknown>
      if (typeof persona === "string" && PERSONA.test(persona) && (id === null || (typeof id === "string" && ID.test(id)))) return { persona, id }
    }
  } catch { /* unreadable: the default */ }
  return { persona: DEFAULT_PERSONA, id: null }
}

let thread: Thread | null = null
const listeners = new Set<() => void>()
function current(): Thread {
  if (thread) return thread
  const r = typeof location !== "undefined" ? parseConversation(location.hash) : null
  thread = r ? { persona: r.persona, id: r.id } : stored()
  return thread
}
function remember({ persona, id }: Thread) {
  try { history.replaceState({ ...history.state, [KEY]: { persona, id } }, "") } catch { /* kept for this page only */ }
}
function set(next: Thread) {
  const now = current()
  if (now.persona === next.persona && now.id === next.id && now.message === next.message) return
  thread = next
  listeners.forEach((l) => l())
}

// Explicit conversation links win. Other hash routes get a copy of the current selection because the browser may
// create a fresh history entry for the hash change (with no state to restore on reload).
export function useFollowConversation() {
  useEffect(() => {
    const follow = () => {
      const r = parseConversation(location.hash)
      if (r) set({ persona: r.persona, id: r.id })
      remember(current())
    }
    follow()
    window.addEventListener("hashchange", follow)
    return () => window.removeEventListener("hashchange", follow)
  }, [])
}

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
const subscribeHash = (l: () => void) => { window.addEventListener("hashchange", l); return () => window.removeEventListener("hashchange", l) }

/** The thread now: the hash's on the Conversation screen, the kept one in the dock. */
export function useThread(docked: boolean): ConversationRoute {
  const t = useSyncExternalStore(subscribe, current, current)
  const hash = useSyncExternalStore(subscribeHash, () => location.hash, () => "")
  if (docked) return { ...t, workflow: null }
  return parseConversation(hash) ?? { ...t, workflow: null }
}
export const useCurrentThread = () => useSyncExternalStore(subscribe, current, current)

/** The thread read at call time, for an answer that arrives late. */
export const threadNow = (docked: boolean): Thread => (docked ? current() : parseConversation(location.hash) ?? current())

/**
 * Opens `t`: on the Conversation screen through the hash (`replace` swaps the history entry, as a create's answer
 * does), in the dock in place, the screen beside left as it is.
 */
export function goThread(t: Thread, { docked, replace = false }: { docked: boolean; replace?: boolean }) {
  if (docked) { set(t); remember(t); return }
  const hash = threadHref(t)
  if (!replace) { location.hash = hash; return }
  history.replaceState(history.state, "", hash)
  window.dispatchEvent(new HashChangeEvent("hashchange"))
}

/**
 * The extension the owner asked to change with the Coordinator: the new conversation names it above its composer, and
 * his first message carries the mention. `thread` is the conversation that message opened, so that the line stays if
 * the sending failed after it was made.
 */
export type About = { id: string; title: string; thread: string | null }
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
  setAbout({ ...extension, thread: null })
}
