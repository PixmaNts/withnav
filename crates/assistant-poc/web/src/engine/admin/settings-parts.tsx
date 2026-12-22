import { useCallback, useEffect, useRef, type ReactNode, type RefObject } from "react"
import { useHashArg } from "../../app"

/** The parts of Réglages, from what the owner changes most to what is set once. */
export const PARTS = [
  { id: "fuseau", label: "Fuseau horaire" },
  { id: "notifications", label: "Notifications Telegram" },
  { id: "taches", label: "Tâches automatiques" },
  { id: "conversations", label: "Conversations" },
  { id: "conservation", label: "Conservation" },
  { id: "sauvegardes", label: "Sauvegardes" },
  { id: "adresse", label: "Adresse publique" },
  { id: "telegram", label: "Telegram" },
  { id: "webhook", label: "Webhook" },
] as const

export type PartId = (typeof PARTS)[number]["id"]

export const partHref = (id: PartId) => `#administration/reglages/${id}`

/** One part, under the name its address uses. */
export function Part({ id, children }: { id: PartId; children: ReactNode }) {
  return <div data-part={id} aria-label={PARTS.find((part) => part.id === id)!.label} role="group" className="flex min-w-0 scroll-mt-3 flex-col gap-4">{children}</div>
}

/**
 * Moves the focus to a part's heading and scrolls there. Parts read their own documents, so the heading may not exist
 * yet and those above may still grow: it follows until everything is read, unless the owner moved the focus meanwhile.
 */
function reach(root: HTMLElement, id: string): () => void {
  const part = root.querySelector<HTMLElement>(`[data-part="${CSS_ID.test(id) ? id : ""}"]`)
  if (!part) return () => {}
  let held: HTMLElement | null = null
  const observer = new MutationObserver(() => attempt())
  const attempt = () => {
    if (held && document.activeElement !== held) return observer.disconnect()
    const reading = root.querySelector('[data-part] [role="status"][aria-label]') !== null
    // A part that could not be read has no heading: the part itself takes the focus, named after it.
    const target = part.querySelector<HTMLElement>("h2") ?? (part.querySelector('[role="status"][aria-label]') ? null : part)
    if (target) {
      target.tabIndex = -1
      held = target
      target.focus({ preventScroll: true })
      part.scrollIntoView({ block: "start" })
    }
    if (target && !reading) observer.disconnect()
  }
  observer.observe(root, { childList: true, subtree: true })
  attempt()
  return () => observer.disconnect()
}

const CSS_ID = /^[a-z]+$/

/** « Sur cette page »: real links to each part; `root` holds the parts, once `ready`. */
export function PartNav({ root, ready }: { root: RefObject<HTMLDivElement | null>; ready: boolean }) {
  const arg = useHashArg()
  const id = arg.startsWith("reglages/") ? arg.slice("reglages/".length) : null
  const stop = useRef<() => void>(() => {})
  const go = useCallback((to: string) => {
    stop.current()
    if (root.current) stop.current = reach(root.current, to)
  }, [root])
  useEffect(() => {
    if (id && ready) go(id)
    return () => stop.current()
  }, [id, ready, go])
  return (
    <nav aria-label="Sur cette page" className="min-w-0">
      <p aria-hidden className="m-0 text-meta font-medium text-muted-foreground">Sur cette page</p>
      <ul className="m-0 flex list-none flex-wrap gap-x-4 p-0">
        {PARTS.map((part) => (
          <li key={part.id}>
            {/* The same address again changes nothing in the browser: the click moves there itself. */}
            <a href={partHref(part.id)} onClick={() => { if (location.hash === partHref(part.id)) go(part.id) }}
              className="inline-flex min-h-8 items-center text-info underline underline-offset-4 pointer-coarse:min-h-11">
              {part.label}
            </a>
          </li>
        ))}
      </ul>
    </nav>
  )
}
