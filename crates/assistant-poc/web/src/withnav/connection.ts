import { useSyncExternalStore } from "react"

/**
 * Where the Coordinator's WithNav session lives: the server's base URL (empty for the page's own origin), the session
 * id, and the headers each request carries (a Bearer credential when the server requires one).
 *
 * Set only when a session has been chosen. The page reaches WithNav's /v1 router on its own origin, paired as
 * `nav web` is (withnav/bootstrap.ts); which session it opens (create, resume, or a fixed one) is not settled yet
 * (2026-12-10). Until it is, nothing sets a connection in the shipped page and the prototype's proposal chat is shown.
 * Tests and the dev mock set one.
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
