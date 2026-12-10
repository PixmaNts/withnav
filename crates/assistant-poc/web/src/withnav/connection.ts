import { useSyncExternalStore } from "react"

/**
 * Where the Coordinator's WithNav session lives: the server's base URL (empty for the page's own origin), the session
 * id, and the headers each request carries (a Bearer credential when the server requires one).
 *
 * Set directly by tests and the dev mock only. The shipped page builds its connection from the coordinator session the
 * prototype names in GET /api/coordinator/connect, after pairing on its own origin (withnav/bootstrap.ts).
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
