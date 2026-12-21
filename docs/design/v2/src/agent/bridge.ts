import { createAgent, registerTools, type AgentAction } from "@ui-sdk/react/agent"

// One bridge for the page. Owner-only controls carry data-agent-confirm; the bridge waits for the person.
type Pending = { action: AgentAction; resolve: (ok: boolean) => void }
let pending: Pending | null = null
const listeners = new Set<() => void>()
const emit = () => listeners.forEach((l) => l())

export function subscribeConfirm(l: () => void) {
  listeners.add(l)
  return () => listeners.delete(l)
}
export const currentConfirm = () => pending

function askThePerson(action: AgentAction, signal: AbortSignal) {
  return new Promise<boolean>((resolve) => {
    pending = { action, resolve: (ok) => { pending = null; emit(); resolve(ok) } }
    signal.addEventListener("abort", () => pending?.resolve(false))
    emit()
  })
}

export const agent = createAgent({
  allow: (action, { signal }) => (action.confirm ? askThePerson(action, signal) : true),
})

// A browser agent (WebMCP) gets the same tools; the bridge above already asks, so this allow says yes.
registerTools(agent, { allow: () => true })
