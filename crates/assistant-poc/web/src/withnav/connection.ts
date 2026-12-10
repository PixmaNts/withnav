import { useSyncExternalStore } from "react"

/**
 * Where the Coordinator's WithNav session lives: the server's base URL (empty for the page's own origin), the session
 * id, and the headers each request carries (a Bearer credential when the server requires one).
 *
 * Deliberately unset in the shipped page. WithNav's /v1 routes need a Bearer token or a paired browser when the server
 * is configured for it, and how the prototype page gets its base URL, its credential, and which session it opens
 * (create, resume, or a fixed one) is not decided yet (2026-12-10). Until it is, nothing sets a connection, the
 * Coordinator chat stays hidden and the prototype's proposal chat is shown. Tests and the dev mock set one.
 */
export type Connection = { base: string; sessionId: string; headers: () => HeadersInit }

let current: Connection | null = null
const listeners = new Set<() => void>()

export function setConnection(c: Connection | null) {
  current = c
  for (const l of listeners) l()
}
export const getConnection = () => current
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
export const useConnection = () => useSyncExternalStore(subscribe, getConnection, () => null)

export const sessionPath = (c: Connection, rest = "") => `${c.base}/v1/sessions/${encodeURIComponent(c.sessionId)}${rest}`
