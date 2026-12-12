import { useEffect, useSyncExternalStore } from "react"
import { DEFAULT_PERSONA } from "./persona"

/**
 * The conversation the owner is in, apart from the screen shown. On the Conversation screen it is the hash
 * (`#conversation/<persona>[/<id>][?workflow=<id>]`); elsewhere the docked chat keeps showing it, and a thread picked
 * or created in the dock changes it here without touching the hash, so the screen beside never moves. Kept for this
 * tab (sessionStorage), so a reload finds it again.
 */
export type Thread = { persona: string; id: string | null }
/** The Conversation screen's route, with the workflow a « Change it » link names, if any. */
export type ConversationRoute = Thread & { workflow: string | null }

const KEY = "assistant.chat-thread"
const PERSONA = /^[A-Za-z0-9_-]{1,64}$/
const ID = /^[A-Za-z0-9_-]{1,128}$/

const decode = (s: string) => { try { return decodeURIComponent(s) } catch { return "" } }

/** The route a hash names, or null when it is not the Conversation screen's. */
export function parseConversation(hash: string): ConversationRoute | null {
  const raw = hash.replace(/^#/, "")
  const q = raw.indexOf("?")
  const path = q < 0 ? raw : raw.slice(0, q)
  const [head, persona = "", id = ""] = path.split("/")
  if (head !== "conversation") return null
  const workflow = q < 0 ? null : new URLSearchParams(raw.slice(q + 1)).get("workflow")
  return { persona: decode(persona) || DEFAULT_PERSONA, id: decode(id) || null, workflow: workflow && workflow.trim() ? workflow.slice(0, 200) : null }
}

export const threadHref = (t: Thread) => `#conversation/${encodeURIComponent(t.persona)}${t.id ? `/${encodeURIComponent(t.id)}` : ""}`

function stored(): Thread {
  try {
    const v: unknown = JSON.parse(sessionStorage.getItem(KEY) ?? "null")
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
function remember(next: Thread) {
  try { sessionStorage.setItem(KEY, JSON.stringify(next)) } catch { /* kept for this page only */ }
}
function set(next: Thread) {
  const now = current()
  if (now.persona === next.persona && now.id === next.id) return
  thread = next
  remember(next)
  listeners.forEach((l) => l())
}

// The Conversation screen's hash is the thread: following it keeps the dock on the same conversation afterwards.
export function useFollowConversation() {
  useEffect(() => {
    const follow = () => {
      const r = parseConversation(location.hash)
      if (r) {
        const next = { persona: r.persona, id: r.id }
        set(next)
        remember(next)
      }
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
  if (docked) { set(t); return }
  const hash = threadHref(t)
  if (!replace) { location.hash = hash; return }
  history.replaceState(history.state, "", hash)
  window.dispatchEvent(new HashChangeEvent("hashchange"))
}
