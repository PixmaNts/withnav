import { ArrowLeftIcon, FolderIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Page, useHashArg } from "../app"
import type { OwnPage } from "../engine/pages"
import { Chip } from "./looks"
import { Organise } from "./organise"
import { Badge, useBar, type Bar } from "./use"

const TILE = "relative flex min-h-24 min-w-0 flex-col items-center gap-2 rounded-xl px-1 py-3 text-center text-foreground no-underline hover:bg-muted"

function Tile({ id, href, name, bar, fallback, pages }: { id: string; href: string; name: string; bar: Bar; fallback: OwnPage["icon"]; pages: OwnPage[] }) {
  return (
    <li data-app={id} className="min-w-0">
      <a href={href} className={TILE}>
        <Chip look={bar.lookOf(id)} fallback={fallback} size="lg" />
        <span className="line-clamp-2 w-full leading-tight [overflow-wrap:anywhere]">{name}</span>
        <Badge n={bar.badgeOf(pages)} className="absolute top-1 right-[calc(50%-2.6rem)]" />
      </a>
    </li>
  )
}

/** The « Apps » screen of a phone: tiles, folders included, and one folder at its own address. */
export function AppsGrid() {
  const inside = useHashArg().split("?")[0]
  const bar = useBar()
  const open = bar.entries.flatMap((e) => (e.folder && e.folder.folder === inside ? [e] : []))[0]
  const shown = open ? open.pages.map((page) => ({ page, folder: undefined })) : bar.entries
  return (
    <Page>
      {open && <a href="#apps" className="inline-flex min-h-11 items-center gap-1.5 self-start text-accent-text no-underline"><ArrowLeftIcon aria-hidden className="size-4" />Retour</a>}
      <div className={cn("flex items-center gap-2", open && "-mt-3")}>
        <h1 className="m-0 min-w-0 flex-1 truncate font-heading text-title font-semibold tracking-tight">{open ? open.folder.name : "Apps"}</h1>
        {bar.pages.length > 0 && <Organise bar={bar} />}
      </div>
      {bar.notice && <p role="status" className="m-0 rounded-md bg-warn/10 px-3 py-2">{bar.notice}</p>}
      {shown.length === 0 && <p className="m-0 text-muted-foreground">{open ? "Dossier vide : « Organiser » y met des applications." : "Aucune application pour le moment : demandez au Coordinateur d’en écrire une."}</p>}
      <ul data-section="apps-grid" className="m-0 grid list-none grid-cols-[repeat(auto-fill,minmax(6rem,1fr))] gap-1 p-0">
        {shown.map((e) => (e.folder
          ? <Tile key={e.folder.folder} id={e.folder.folder} href={`#apps/${encodeURIComponent(e.folder.folder)}`} name={e.folder.name} bar={bar} fallback={FolderIcon} pages={e.pages} />
          : <Tile key={e.page.id} id={e.page.id} href={e.page.href} name={e.page.label} bar={bar} fallback={e.page.icon} pages={[e.page]} />))}
      </ul>
    </Page>
  )
}
