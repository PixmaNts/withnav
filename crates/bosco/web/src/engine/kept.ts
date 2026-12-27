import { useSyncExternalStore } from "react"
import { listKept, reasonOf, type KeptDisplay } from "./api"

/**
 * The page's one read of the answers the owner keeps, shared by Aujourd'hui, their own pages, the navigation and the
 * conversations they come from. It follows the page's reading of the engine, and each change made here. A failed read
 * keeps the last good one, with the error beside.
 */
export type KeptList = { kept: KeptDisplay[]; at: Date | null; error: string | null }

/** While one is being read again, so that what comes of it shows as soon as it is there. */
const REFRESHING_MS = 1_500

const EMPTY: KeptList = { kept: [], at: null, error: null }
let state = EMPTY
const listeners = new Set<() => void>()
const emit = (next: KeptList) => { state = next; listeners.forEach((l) => l()) }
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }

let timer: ReturnType<typeof setTimeout> | null = null
/** Counts the reads asked: an answer older than the last one asked is dropped, since it may predate a change. */
let asked = 0

export async function refreshKeptList(): Promise<void> {
  const mine = ++asked
  try {
    const kept = await listKept()
    if (mine === asked) emit({ kept, at: new Date(), error: null })
  } catch (e) {
    if (mine !== asked) return
    emit({ ...state, error: reasonOf(e) })
  }
  if (timer) clearTimeout(timer)
  timer = state.kept.some((k) => k.refreshing) ? setTimeout(() => void refreshKeptList(), REFRESHING_MS) : null
}

export const useKept = () => useSyncExternalStore(subscribe, () => state, () => state)

/** Forgets every read, for a new page load (tests). */
export function resetKept() {
  if (timer) clearTimeout(timer)
  timer = null
  asked++
  state = EMPTY
}
