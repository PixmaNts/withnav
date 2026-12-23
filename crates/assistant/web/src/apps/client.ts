import { useSyncExternalStore } from "react"
import { EngineError, reasonOf } from "../engine/api"
import type { Look } from "./looks"
import type { Item } from "./model"

/**
 * The bar as the host keeps it, and its badges. Changes are sent one after the other, each on the revision the last one
 * gave; a change made on a bar another device moved is refused, said, and the bar read again, with those waiting behind
 * it: they were made on what is no longer there.
 */
export type Apps = { revision: string; items: Item[]; looks: Record<string, Look>; damaged?: boolean }
type State = { apps: Apps | null; badges: Record<string, number>; notice: string | null }

/** How often an open page reads the bar and its badges again: another device may have changed them. */
const EVERY_MS = 60_000

let state: State = { apps: null, badges: {}, notice: null }
const listeners = new Set<() => void>()
const emit = (next: Partial<State>) => { state = { ...state, ...next }; listeners.forEach((l) => l()) }

async function call(path: string, method = "GET", body?: object): Promise<unknown> {
  const response = await fetch(path, {
    method, credentials: "same-origin",
    ...(body && { headers: { "content-type": "application/json", "x-assistant-request": "1" }, body: JSON.stringify(body) }),
  })
  if (response.status === 204) return null
  const answer = await response.json().catch(() => null) as { code?: string } | null
  if (!response.ok || !answer) throw new EngineError(response.status, answer?.code ?? null)
  return answer
}

const isApps = (v: unknown): v is Apps => !!v && typeof v === "object" && Array.isArray((v as Apps).items) && typeof (v as Apps).revision === "string"

/** Counts reads and writes: an answer older than the last change is dropped. */
let asked = 0

async function read() {
  const mine = ++asked
  try {
    const apps = await call("/api/v1/apps")
    if (mine === asked && isApps(apps)) emit({ apps })
  } catch { /* the bar keeps what it had; the screens say when the host does not answer */ }
}

/** Pages opened since a given badge reading started: that reading still counts them. */
let opened = 0
const openedAt = new Map<string, number>()

async function readBadges() {
  const since = opened
  try {
    const { badges } = await call("/api/v1/apps/badges") as { badges?: Record<string, number> }
    if (badges) emit({ badges: Object.fromEntries(Object.entries(badges).map(([page, n]) => [page, (openedAt.get(page) ?? 0) > since ? 0 : n])) })
  } catch { /* no badge is better than an invented one; the last ones stay */ }
}

/** The owner saw these keys of `page`, as shown by this installation of its extension. */
export async function markSeen(page: string, keys: string[], install: string) {
  openedAt.set(page, ++opened)
  if (state.badges[page]) emit({ badges: { ...state.badges, [page]: 0 } })
  try { await call("/api/v1/apps/seen", "POST", { page, keys, install }) } catch { /* counted again at the next reading */ }
}

let queue: Promise<unknown> = Promise.resolve()
/** Counts the conflicts: a change asked before the last one was told is dropped. */
let conflicts = 0

/** Makes `change` on the bar as it is when its turn comes, and keeps it. */
export function changeApps(change: (apps: Apps) => Apps): Promise<void> {
  const asIt = conflicts
  const next = queue.then(async () => {
    const had = state.apps
    if (!had || asIt !== conflicts) return
    const { revision, items, looks } = change(had)
    asked++
    try {
      const kept = await call("/api/v1/apps", "PUT", { revision, items, looks })
      asked++
      if (isApps(kept)) emit({ apps: kept, notice: null })
    } catch (e) {
      await read()
      const conflict = e instanceof EngineError && e.status === 409
      if (conflict) conflicts++
      emit({
        notice: conflict
          ? "Vos applications ont changé sur un autre appareil : voici leur état. Vos derniers changements ne sont pas enregistrés ; recommencez-les."
          : `Ce changement n’est pas enregistré (${reasonOf(e)}).`,
      })
    }
  })
  queue = next
  return next
}

let timer: ReturnType<typeof setInterval> | undefined
const look = () => { if (document.visibilityState === "visible") { void read(); void readBadges() } }

function subscribe(listener: () => void) {
  listeners.add(listener)
  if (listeners.size === 1) {
    look()
    timer = setInterval(look, EVERY_MS)
    document.addEventListener("visibilitychange", look)
  }
  return () => {
    listeners.delete(listener)
    if (listeners.size) return
    clearInterval(timer)
    document.removeEventListener("visibilitychange", look)
  }
}

export const useApps = () => useSyncExternalStore(subscribe, () => state, () => state)
