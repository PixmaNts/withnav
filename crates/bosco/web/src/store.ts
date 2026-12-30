import { useSyncExternalStore } from "react"

/** A set of listeners, with the one way to wake them all. */
export function createChannel() {
  const listeners = new Set<() => void>()
  return {
    listeners,
    emit: () => listeners.forEach((l) => l()),
    subscribe: (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } },
  }
}

/** One value shared across the page, read through React's external store. */
export function createStore<T>(initial: T) {
  let state = initial
  const { listeners, emit, subscribe } = createChannel()
  const set = (next: T) => { state = next; emit() }
  return { listeners, get: () => state, set, subscribe, use: () => useSyncExternalStore(subscribe, () => state, () => state) }
}
