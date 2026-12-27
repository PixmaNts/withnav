import { useEffect, useSyncExternalStore } from "react"
import { EngineError, listFirings, listReminders, reasonOf, type EngineFiring, type EngineReminder } from "./api"

/**
 * The page's one read of the reminders: active reminders and unread firings, shared by Aujourd'hui, Travail and the
 * conversations. It is read apart from the tasks, so a failed read never hides a task or breaks a conversation: the
 * last good read stays, with the error beside it.
 *
 * A reminder fires on the server whether or not this page is open; the page only reads what fired. It reads again every
 * minute, a moment after the earliest next due time, when the tab becomes visible again, and after each change it
 * makes. Nothing reaches the owner while no page is open.
 */
export type Reminders = { reminders: EngineReminder[]; firings: EngineFiring[]; at: Date | null; error: string | null }

/** The longest wait between two reads. */
export const REMINDERS_POLL_MS = 60_000
/** How long after a reminder's due time the page reads again: the server fires it on its own clock. */
export const AFTER_DUE_MS = 2_000

let state: Reminders = { reminders: [], firings: [], at: null, error: null }
const listeners = new Set<() => void>()
const emit = (next: Reminders) => { state = next; listeners.forEach((l) => l()) }
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }

let signedOut: () => void = () => {}
let inflight: Promise<void> | null = null
let timer: ReturnType<typeof setTimeout> | null = null
let running = 0

/** One firing per reminder: the server already counts further firings in `occurrences`; a second one is not shown twice. */
export function onePerReminder(firings: EngineFiring[]): EngineFiring[] {
  const seen = new Set<string>()
  return firings.filter((n) => {
    const key = n.reminder_id || n.id
    return seen.has(key) ? false : (seen.add(key), true)
  })
}

/** Reads both lists again; concurrent calls share one read. */
export function refreshReminders(): Promise<void> {
  inflight ??= (async () => {
    try {
      const [reminders, firings] = await Promise.all([listReminders(), listFirings()])
      emit({ reminders, firings: onePerReminder(firings), at: new Date(), error: null })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { signedOut(); return }
      emit({ ...state, error: reasonOf(e) })
    } finally {
      inflight = null
      schedule()
    }
  })()
  return inflight
}

/** The wait before the next read: a moment after the earliest due reminder, at most a minute. */
export function nextDelay(reminders: EngineReminder[], now = Date.now()): number {
  const due = reminders.map((t) => (t.next_due_at ? Date.parse(t.next_due_at) : NaN)).filter((d) => !Number.isNaN(d))
  const soonest = due.length ? Math.min(...due) : Infinity
  return Math.max(1_000, Math.min(REMINDERS_POLL_MS, soonest - now + AFTER_DUE_MS))
}

function schedule() {
  if (timer) clearTimeout(timer)
  timer = null
  if (running === 0) return
  timer = setTimeout(() => void refreshReminders(), nextDelay(state.reminders))
}

const onVisible = () => { if (document.visibilityState === "visible") void refreshReminders() }

/** Keeps the shared read going while the engine's page is shown. */
export function useRemindersPolling(onSignedOut: () => void) {
  useEffect(() => {
    signedOut = onSignedOut
    running++
    void refreshReminders()
    document.addEventListener("visibilitychange", onVisible)
    return () => {
      running--
      document.removeEventListener("visibilitychange", onVisible)
      if (running === 0 && timer) { clearTimeout(timer); timer = null }
    }
  }, [onSignedOut])
}

export const useReminders = () => useSyncExternalStore(subscribe, () => state, () => state)

/** Forgets every read, for a new page load (tests). */
export function resetReminders() {
  state = { reminders: [], firings: [], at: null, error: null }
  if (timer) clearTimeout(timer)
  timer = null
  inflight = null
  running = 0
}
