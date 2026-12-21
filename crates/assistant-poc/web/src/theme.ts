import { useSyncExternalStore } from "react"

/**
 * The page's theme: one of the four WithNav palettes (styles/themes.css) and a mode, chosen apart. « Système » follows
 * the OS light or dark preference live; « Clair » and « Sombre » hold whatever the OS says. The choice is kept in this
 * browser; a missing, unreadable or invalid record falls back to Moss following the system. index.html applies the
 * same rule before the first paint (its inline script mirrors `resolve` below), so a reload never flashes Moss.
 */
export const FAMILIES = [
  { id: "moss", label: "Moss" },
  { id: "tide", label: "Tide" },
  { id: "ayu", label: "Ayu" },
  { id: "nord", label: "Nord" },
] as const
export const MODES = [
  { id: "system", label: "Système" },
  { id: "light", label: "Clair" },
  { id: "dark", label: "Sombre" },
] as const
export type Family = (typeof FAMILIES)[number]["id"]
export type Mode = (typeof MODES)[number]["id"]
export type ThemeChoice = { family: Family; mode: Mode }

/** The browser key the choice is kept under; index.html reads the same one. */
export const THEME_KEY = "assistant.theme"
export const DEFAULT_THEME: ThemeChoice = { family: "moss", mode: "system" }

const isFamily = (v: unknown): v is Family => FAMILIES.some((f) => f.id === v)
const isMode = (v: unknown): v is Mode => MODES.some((m) => m.id === v)

/** The kept choice, each part checked on its own; anything unreadable is the default's. */
export function readChoice(): ThemeChoice {
  try {
    const raw = localStorage.getItem(THEME_KEY)
    if (!raw) return DEFAULT_THEME
    const v: unknown = JSON.parse(raw)
    const o = v && typeof v === "object" ? (v as Record<string, unknown>) : {}
    return { family: isFamily(o.family) ? o.family : DEFAULT_THEME.family, mode: isMode(o.mode) ? o.mode : DEFAULT_THEME.mode }
  } catch { return DEFAULT_THEME }
}

const darkQuery = () => (typeof matchMedia === "function" ? matchMedia("(prefers-color-scheme: dark)") : null)

/** The `data-theme` of a choice now: the palette with the mode's light or dark side. */
export function resolve(choice: ThemeChoice, systemDark = darkQuery()?.matches ?? false): { theme: string; dark: boolean } {
  const dark = choice.mode === "dark" || (choice.mode === "system" && systemDark)
  return { theme: `${choice.family}-${dark ? "dark" : "light"}`, dark }
}

let current: ThemeChoice = DEFAULT_THEME
const listeners = new Set<() => void>()

/** Sets the page's theme, its color-scheme and the browser's theme color from the palette's panel. */
function apply() {
  const { theme, dark } = resolve(current)
  const root = document.documentElement
  root.dataset.theme = theme
  root.style.colorScheme = dark ? "dark" : "light"
  const panel = getComputedStyle(root).getPropertyValue("--wn-pn").trim()
  if (panel) for (const meta of document.querySelectorAll<HTMLMetaElement>('meta[name="theme-color"]')) meta.content = panel
}

/** Reads the kept choice, applies it, and follows the OS preference live while the mode is « Système ». */
export function initTheme() {
  current = readChoice()
  apply()
  darkQuery()?.addEventListener("change", () => { if (current.mode === "system") { apply(); listeners.forEach((l) => l()) } })
}

/** Changes the palette or the mode, keeps it in this browser when it can, and applies it at once. */
export function setTheme(next: Partial<ThemeChoice>) {
  current = { family: next.family && isFamily(next.family) ? next.family : current.family, mode: next.mode && isMode(next.mode) ? next.mode : current.mode }
  try { localStorage.setItem(THEME_KEY, JSON.stringify(current)) } catch { /* private mode or full: kept for this page only */ }
  apply()
  listeners.forEach((l) => l())
}

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
export const useTheme = () => useSyncExternalStore(subscribe, () => current, () => current)
