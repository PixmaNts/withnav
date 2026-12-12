import { useSyncExternalStore } from "react"

/**
 * The shell's layout, after design v4 (docs/design/v4): where the nav sits (top by default, as VS Code lets it move
 * left, right or bottom) and whether the conversation stays docked beside the other screens. Kept in this browser; a
 * missing, unreadable or invalid record falls back to the defaults part by part. Phones ignore both: bottom tabs, no
 * dock.
 */
export const NAV_POSITIONS = [
  { id: "top", label: "Haut" },
  { id: "left", label: "Gauche" },
  { id: "right", label: "Droite" },
  { id: "bottom", label: "Bas" },
] as const
export type NavPos = (typeof NAV_POSITIONS)[number]["id"]
export type Layout = { nav: NavPos; dock: boolean }

export const LAYOUT_KEY = "assistant.layout"
/** From this width the dock is on by default and 680 px wide, with room for the thread list (design v4, ultrawide). */
export const WIDE_PX = 2200

const isNav = (v: unknown): v is NavPos => NAV_POSITIONS.some((p) => p.id === v)
const defaults = (): Layout => ({ nav: "top", dock: typeof window !== "undefined" && window.innerWidth >= WIDE_PX })

export function readLayout(): Layout {
  const d = defaults()
  try {
    const raw = localStorage.getItem(LAYOUT_KEY)
    if (!raw) return d
    const v: unknown = JSON.parse(raw)
    const o = v && typeof v === "object" ? (v as Record<string, unknown>) : {}
    return { nav: isNav(o.nav) ? o.nav : d.nav, dock: typeof o.dock === "boolean" ? o.dock : d.dock }
  } catch { return d }
}

let current: Layout | null = null
const listeners = new Set<() => void>()
const get = () => (current ??= readLayout())

/** Changes the nav position or the dock, keeps it in this browser when it can. */
export function setLayout(next: Partial<Layout>) {
  current = { nav: next.nav && isNav(next.nav) ? next.nav : get().nav, dock: typeof next.dock === "boolean" ? next.dock : get().dock }
  try { localStorage.setItem(LAYOUT_KEY, JSON.stringify(current)) } catch { /* private mode or full: kept for this page only */ }
  listeners.forEach((l) => l())
}

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
export const useLayout = () => useSyncExternalStore(subscribe, get, get)

/** Whether a media query matches now, followed live; true where the browser has no matchMedia (a test page). */
export function useMedia(query: string): boolean {
  const mq = () => (typeof matchMedia === "function" ? matchMedia(query) : null)
  return useSyncExternalStore(
    (l) => { const m = mq(); m?.addEventListener?.("change", l); return () => m?.removeEventListener?.("change", l) },
    () => mq()?.matches ?? true,
    () => true,
  )
}
