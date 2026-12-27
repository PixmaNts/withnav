/**
 * The host refused a change because of the address the page is open at (`403 origin`). Every screen writes through its
 * own client, so each refusal is noted here, by the code it carries, and said once for the whole page.
 */
let refused = false
const listeners = new Set<() => void>()
const set = (next: boolean) => {
  if (refused === next) return
  refused = next
  for (const cb of listeners) cb()
}

export const subscribe = (cb: () => void) => { listeners.add(cb); return () => { listeners.delete(cb) } }
export const originRefused = () => refused
export const noteRefusal = (code: string | null | undefined) => { if (code === "origin") set(true) }
export const clearOriginRefused = () => set(false)
