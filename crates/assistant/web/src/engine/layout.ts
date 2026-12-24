import { useSyncExternalStore } from "react"

/**
 * The shell's layout: where the nav sits (top by default, as VS Code lets it move
 * left, right or bottom), whether the conversation stays docked beside the other screens and how wide, and whether its
 * list of personas and conversations is shown, apart in the dock and on its own screen. Kept in this browser; a missing, unreadable or invalid record falls back to the defaults part by part. Phones ignore it all: bottom tabs, no dock.
 */
export const NAV_POSITIONS = [
  { id: "top", label: "Haut" },
  { id: "left", label: "Gauche" },
  { id: "right", label: "Droite" },
  { id: "bottom", label: "Bas" },
] as const
export type NavPos = (typeof NAV_POSITIONS)[number]["id"]
/** `dockW`, in px, is absent until the owner sets it: the dock then has the width the stylesheet gives. */
export type Layout = {
  nav: NavPos; dock: boolean; dockW?: number; hideDockList?: boolean; hideFullList?: boolean
  /** The bar of the owner's applications: a column on the left when absent, else a second bar at the top. */
  apps?: "top"; appsFolded?: boolean
}

export const LAYOUT_KEY = "assistant.layout"
/** From this width the dock is on by default and 680 px wide, with room for the thread list (an ultrawide screen). */
export const WIDE_PX = 2200

/** The narrowest dock, and what stays for the screen beside it (shell.css keeps the same two). */
export const DOCK_MIN_PX = 320
export const BESIDE_MIN_PX = 416
/** A width the dock may take in a frame of `room` px, the side nav apart. */
export const dockWidth = (px: number, room: number) => Math.round(Math.max(DOCK_MIN_PX, Math.min(px, room - BESIDE_MIN_PX)))

const isWidth = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v) && v >= DOCK_MIN_PX && v <= 10_000
const isNav = (v: unknown): v is NavPos => NAV_POSITIONS.some((p) => p.id === v)
const defaults = (): Layout => ({ nav: "top", dock: typeof window !== "undefined" && window.innerWidth >= WIDE_PX })

export function readLayout(): Layout {
  const d = defaults()
  try {
    const raw = localStorage.getItem(LAYOUT_KEY)
    if (!raw) return d
    const v: unknown = JSON.parse(raw)
    const o = v && typeof v === "object" ? (v as Record<string, unknown>) : {}
    return {
      nav: isNav(o.nav) ? o.nav : d.nav, dock: typeof o.dock === "boolean" ? o.dock : d.dock,
      ...(isWidth(o.dockW) && { dockW: o.dockW }), ...(o.hideDockList === true && { hideDockList: true }), ...(o.hideFullList === true && { hideFullList: true }),
      ...(o.apps === "top" && { apps: "top" as const }), ...(o.appsFolded === true && { appsFolded: true }),
    }
  } catch { return d }
}

let current: Layout | null = null
const listeners = new Set<() => void>()
const get = () => (current ??= readLayout())

/** Changes the parts named, keeps them in this browser when it can. `dockW: undefined` gives the dock its own width back. */
export function setLayout(next: Partial<Layout>) {
  current = { ...get(), ...next }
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
