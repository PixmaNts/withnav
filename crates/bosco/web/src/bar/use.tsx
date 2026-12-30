import { cn } from "cn"
import { useOwnPages, type OwnPage } from "../engine/pages"
import { useBarState } from "./client"
import type { Look } from "./looks"
import { isFolder, settle, type Folder } from "./model"

/** A line of the bar as it is drawn: a page that is there, or a folder with those of its pages that are. */
export type Entry = { page: OwnPage; folder?: undefined } | { folder: Folder; pages: OwnPage[] }

/** The owner's pages as he arranged them, with how each looks and what is new in them. */
export function useBar() {
  const pages = useOwnPages()
  const { bar: kept, badges, notice } = useBarState()
  const byId = new Map(pages.map((p) => [p.id, p]))
  const items = settle({ items: kept?.items ?? [] }, pages.map((p) => p.id)).items
  const entries: Entry[] = items.flatMap((i): Entry[] => {
    if (isFolder(i)) return [{ folder: i, pages: i.pages.flatMap((id) => byId.get(id) ?? []) }]
    const page = byId.get(i.page)
    return page ? [{ page }] : []
  })
  /** The owner's choice, else what the program proposes. */
  const lookOf = (id: string): Look => ({ ...byId.get(id)?.proposed, ...kept?.looks[id] })
  const badgeOf = (list: OwnPage[]) => list.reduce((n, p) => n + (badges[p.id] ?? 0), 0)
  const note = notice ?? (kept?.damaged ? "Le classement gardé est illisible : voici la barre par défaut. Votre prochain changement le remplacera." : null)
  return { pages, kept, entries, lookOf, badgeOf, total: badgeOf(pages), notice: note }
}
export type Bar = ReturnType<typeof useBar>

/** How many things are new. Nothing at all when nothing is. */
export function Badge({ n, className }: { n: number; className?: string }) {
  if (n <= 0) return null
  return (
    <span data-badge className={cn("num inline-block min-w-4 shrink-0 rounded-full bg-primary px-1 text-center text-[10.5px] leading-4 text-primary-foreground", className)}>
      <span aria-hidden>{n > 99 ? "99+" : n}</span><span className="sr-only">, {n} {n === 1 ? "nouveauté" : "nouveautés"}</span>
    </span>
  )
}
