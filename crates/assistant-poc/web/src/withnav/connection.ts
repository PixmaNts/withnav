/**
 * Where a WithNav session lives: the server's base URL (empty for the page's own origin), the session id, and the
 * headers each request carries.
 */
export type Connection = { base: string; sessionId: string; headers: () => HeadersInit }

export const sessionPath = (c: Connection, rest = "") => `${c.base}/v1/sessions/${encodeURIComponent(c.sessionId)}${rest}`
