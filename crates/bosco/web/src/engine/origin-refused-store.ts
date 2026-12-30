/**
 * The host refused a change because of the address the page is open at (`403 origin`). Every screen writes through its
 * own client, so each refusal is noted here, by the code it carries, and said once for the whole page.
 */
import { createChannel } from "../store"

let refused = false
const channel = createChannel()
const set = (next: boolean) => {
  if (refused === next) return
  refused = next
  channel.emit()
}

export const subscribe = channel.subscribe
export const originRefused = () => refused
export const noteRefusal = (code: string | null | undefined) => { if (code === "origin") set(true) }
export const clearOriginRefused = () => set(false)
