import { useSyncExternalStore } from "react"

/**
 * Where the Coordinator's WithNav session lives: the server's base URL (empty for the page's own origin), the session
 * id, and the headers each request carries (a Bearer credential when the server requires one).
 *
 * Deliberately unset in the shipped page. The pilot's design (2026-12-10): the chat talks to WithNav's /v1 session
 * router on a second loopback listener, authenticated with the existing pairing and browser credential, as `nav web`
 * does. How the page discovers that listener's address, how the pairing exchange is bootstrapped, and which session it
 * opens are not specified yet; a second port is another origin, so nothing here assumes it accepts this page's
 * requests, and the owner's own token is never used. Until then nothing sets a connection, the Coordinator chat stays
 * hidden and the prototype's proposal chat is shown. Tests and the dev mock set one.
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
