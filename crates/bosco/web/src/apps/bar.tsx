import { useState, type ReactNode } from "react"
import { CaretDownIcon, CaretRightIcon, FolderIcon, SidebarSimpleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from "@/components/ui/popover"
import { setLayout } from "../engine/layout"
import type { OwnPage } from "../engine/pages"
import { dragProps } from "./drag"
import { Chip } from "./looks"
import type { Folder } from "./model"
import { Organise } from "./organise"
import { Badge, type Bar } from "./use"

const LINE = "flex min-h-9 min-w-0 items-center gap-2 rounded-md px-1.5 text-left text-foreground no-underline hover:bg-muted pointer-coarse:min-h-11"
const ON = "bg-tint font-medium text-accent-text hover:bg-tint"

/** One application, as a link: its name is written beside its chip, or said when only the chip shows. */
function PageLink({ page, bar, at, icon, onClick, className }: { page: OwnPage; bar: Bar; at: string; icon?: boolean; onClick?: () => void; className?: string }) {
  const n = bar.badgeOf([page])
  return (
    <a href={page.href} aria-current={page.id === at ? "page" : undefined} title={icon ? page.label : undefined} onClick={onClick}
      className={cn(LINE, icon && "relative min-h-11 items-end justify-center px-0 pb-1", page.id === at && ON, className)}>
      <Chip look={bar.lookOf(page.id)} fallback={page.icon} />
      <span className={cn("min-w-0 flex-1 truncate", icon && "sr-only")}>{page.label}</span>
      <Badge n={n} className={icon ? "absolute top-0 left-1/2 -translate-x-1/2" : undefined} />
    </a>
  )
}

/** A folder opened in a panel: in the second bar, and in the column folded to its icons. */
function FolderPanel({ folder, pages, bar, at, icon, side }: { folder: Folder; pages: OwnPage[]; bar: Bar; at: string; icon?: boolean; side: "bottom" | "right" }) {
  const [open, setOpen] = useState(false)
  const here = pages.some((p) => p.id === at)
  const n = bar.badgeOf(pages)
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger render={<button type="button" title={icon ? folder.name : undefined} className={cn(LINE, "w-full", icon ? "relative min-h-11 items-end justify-center px-0 pb-1" : "max-w-48", here && ON)} />}>
        <Chip look={bar.lookOf(folder.folder)} fallback={FolderIcon} />
        <span className={cn("min-w-0 truncate", icon && "sr-only")}>{folder.name}</span>
        <Badge n={n} className={icon ? "absolute top-0 left-1/2 -translate-x-1/2" : undefined} />
        {!icon && <CaretDownIcon aria-hidden className="size-3 shrink-0 text-muted-foreground" />}
      </PopoverTrigger>
      <PopoverContent side={side} align="start" className="flex max-h-[70dvh] w-60 flex-col gap-0.5 overflow-auto p-1">
        <PopoverTitle className="px-1.5 py-1 text-meta font-medium text-muted-foreground">{folder.name}</PopoverTitle>
        {pages.length ? pages.map((p) => <PageLink key={p.id} page={p} bar={bar} at={at} onClick={() => setOpen(false)} />)
          : <p className="m-0 px-1.5 pb-1 text-meta text-muted-foreground">Dossier vide.</p>}
      </PopoverContent>
    </Popover>
  )
}

function ColumnFolder({ folder, pages, bar, at }: { folder: Folder; pages: OwnPage[]; bar: Bar; at: string }) {
  const [open, setOpen] = useState(true)
  return (
    <>
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={cn(LINE, "w-full")}>
        <Chip look={bar.lookOf(folder.folder)} fallback={FolderIcon} />
        <span className="min-w-0 flex-1 truncate font-medium">{folder.name}</span>
        <Badge n={bar.badgeOf(pages)} />
        {open ? <CaretDownIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" /> : <CaretRightIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />}
      </button>
      {open && <ul className="m-0 ml-4 flex list-none flex-col gap-0.5 border-l pl-1.5">
        {pages.map((p) => <li key={p.id} data-app={p.id} {...dragProps(p.id, bar.pages.map((q) => q.id))}><PageLink page={p} bar={bar} at={at} /></li>)}
      </ul>}
    </>
  )
}

function Notice({ children }: { children: ReactNode }) {
  return <p role="status" className="m-0 rounded-md bg-warn/10 px-2 py-1.5 text-meta">{children}</p>
}

/** The owner's applications in a column on the left, or as a second bar at the top. `at` is the page open. */
export function AppsBar({ bar, place, folded, at }: { bar: Bar; place: "left" | "top"; folded: boolean; at: string }) {
  const ids = bar.pages.map((p) => p.id)
  if (place === "top") return (
    <nav aria-label="Vos applications" data-section="apps-top" className="wn-apps items-center gap-1 border-b bg-background px-3">
      <ul className="m-0 flex min-w-0 flex-1 list-none items-center gap-1 overflow-x-auto p-1 [scrollbar-width:thin]">
        {bar.entries.map((e) => (e.folder
          ? <li key={e.folder.folder} data-app={e.folder.folder} {...dragProps(e.folder.folder, ids)} className="shrink-0"><FolderPanel folder={e.folder} pages={e.pages} bar={bar} at={at} side="bottom" /></li>
          : <li key={e.page.id} data-app={e.page.id} {...dragProps(e.page.id, ids)} className="max-w-52 shrink-0"><PageLink page={e.page} bar={bar} at={at} /></li>))}
      </ul>
      {bar.notice && <span role="status" title={bar.notice} className="max-w-64 shrink-0 truncate text-meta text-warn">{bar.notice}</span>}
      <Organise bar={bar} compact />
    </nav>
  )
  return (
    <nav aria-label="Vos applications" data-section="apps-column" data-folded={folded ? "on" : "off"} className={cn("wn-apps flex-col gap-1 border-r bg-sidebar/60", folded ? "px-1.5 py-2" : "p-2")}>
      <div className={cn("flex items-center gap-1", folded ? "justify-center" : "pl-1.5")}>
        {!folded && <span className="min-w-0 flex-1 truncate text-meta font-medium text-muted-foreground">Applications</span>}
        <Button variant="ghost" size="icon-sm" aria-label={folded ? "Déplier la colonne" : "Replier la colonne"} title={folded ? "Déplier la colonne" : "Replier la colonne"} aria-expanded={!folded} data-action="apps-fold"
          onClick={() => setLayout({ appsFolded: folded ? undefined : true })}>
          <SidebarSimpleIcon aria-hidden />
        </Button>
      </div>
      {bar.notice && !folded && <Notice>{bar.notice}</Notice>}
      <ul className="m-0 flex min-h-0 flex-1 list-none flex-col gap-0.5 overflow-y-auto p-0.5">
        {bar.entries.map((e) => (e.folder
          ? <li key={e.folder.folder} data-app={e.folder.folder} {...dragProps(e.folder.folder, ids)}>
              {folded ? <FolderPanel folder={e.folder} pages={e.pages} bar={bar} at={at} icon side="right" /> : <ColumnFolder folder={e.folder} pages={e.pages} bar={bar} at={at} />}
            </li>
          : <li key={e.page.id} data-app={e.page.id} {...dragProps(e.page.id, ids)}><PageLink page={e.page} bar={bar} at={at} icon={folded} /></li>))}
      </ul>
      <Organise bar={bar} compact={folded} className={folded ? "self-center" : "justify-start"} />
    </nav>
  )
}
