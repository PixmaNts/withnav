import { useMemo, useSyncExternalStore } from "react"
import plex400 from "@fontsource/ibm-plex-sans/files/ibm-plex-sans-latin-400-normal.woff2?inline"
import plex600 from "@fontsource/ibm-plex-sans/files/ibm-plex-sans-latin-600-normal.woff2?inline"

/**
 * A drawing, shown as an image: the browser then runs nothing it holds and loads nothing it names. An image has
 * neither the page's variables nor its fonts, so both are written into its root, again at each change of theme. They
 * are read from the document's root, which also holds them for the conversation's shadow root.
 */
export function Drawing({ svg, alt }: { svg: string; alt: string }) {
  const theme = useThemeName()
  const src = useMemo(() => dressed(svg, theme), [svg, theme])
  if (!src) return <p className="m-0 text-muted-foreground">{alt}</p>
  return <img src={src} alt={alt} className="mx-auto block h-auto w-full" style={{ maxWidth: drawnWidth(svg) }} />
}

/** The colours a drawing may name (`COLOUR_NAMES` of `display/drawing.rs`), and the page's variable behind each. */
const COLOURS: Record<string, string> = {
  foreground: "foreground", "muted-foreground": "muted-foreground", background: "background", card: "card", muted: "muted", border: "border",
  "chart-1": "chart-1", "chart-2": "chart-2", "chart-3": "chart-3", "chart-4": "chart-4", "chart-5": "chart-5",
  ok: "wn-gr", warn: "wn-or", bad: "wn-rd", info: "wn-bl",
}
const FACES = [[400, plex400], [600, plex600]].map(([weight, source]) =>
  `@font-face{font-family:"IBM Plex Sans";font-weight:${weight};src:url(${source})}`).join("")

function dressed(svg: string, _theme: string): string | null {
  const document_ = new DOMParser().parseFromString(svg, "image/svg+xml")
  const root = document_.documentElement
  if (root.localName !== "svg" || document_.querySelector("parsererror")) return null
  const page = getComputedStyle(document.documentElement)
  const palette = Object.entries(COLOURS).map(([name, variable]) => `--${name}:${page.getPropertyValue(`--${variable}`).trim()}`).join(";")
  const style = document_.createElementNS("http://www.w3.org/2000/svg", "style")
  style.textContent = `${FACES}svg{${palette};color:var(--foreground);font-family:"IBM Plex Sans",system-ui,sans-serif}`
  root.prepend(style)
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(new XMLSerializer().serializeToString(document_))}`
}

/** How wide a drawing is shown at most: its own units, a little larger, so its text keeps the size of the page's. */
export function drawnWidth(svg: string): number {
  const units = Number(/viewBox\s*=\s*["']\s*[^\s,"']+[\s,]+[^\s,"']+[\s,]+([\d.]+)/.exec(svg)?.[1])
  return Math.min(720, Math.round((units > 0 ? units : 360) * 1.1))
}

const watch = (changed: () => void) => {
  const observer = new MutationObserver(changed)
  observer.observe(document.documentElement, { attributeFilter: ["data-theme"] })
  return () => observer.disconnect()
}
const useThemeName = () => useSyncExternalStore(watch, () => document.documentElement.dataset.theme ?? "")
