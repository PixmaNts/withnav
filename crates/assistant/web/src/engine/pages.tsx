import { useState } from "react"
import { DotsThreeIcon, FrameCornersIcon, GearSixIcon, SquaresFourIcon, type Icon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover"
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { Page, useHashArg } from "../app"
import { Loading } from "../ui"
import { useExtensions } from "../extensions/client"
import { ExtensionScreen } from "../extensions/screen"
import { useKept } from "./kept"
import { KeptPage } from "./kept-views"

/**
 * The owner's own pages, the ones he added to Bosco's screens. Whatever adds one joins this list and nothing else: the
 * navigation only reads it, so it can move to a bar of its own without knowing what a page holds.
 */
export type OwnPage = { id: string; label: string; href: string; icon: Icon }
export const pageHref = (id: string) => `#page/${encodeURIComponent(id)}`

export function useOwnPages(): OwnPage[] {
  const kept = useKept().kept.filter((k) => k.place === "page").map((k) => ({ id: k.id, label: k.name, href: pageHref(k.id), icon: FrameCornersIcon }))
  const extensions = useExtensions() ?? []
  const views = extensions.filter((e) => e.state !== "proposed").flatMap((e) =>
    e.views.filter((v) => v.place === "bar").map((v) => {
      const id = `${e.id}/${v.name}`
      return { id, label: v.title, href: `#page/${id}`, icon: SquaresFourIcon }
    }))
  return [...kept, ...views]
}

/** The page the address names (`#page/<id>`). */
export function OwnPageScreen() {
  const id = useHashArg()
  const { kept, at, error } = useKept()
  if (id.includes("/")) return <ExtensionScreen />
  const found = kept.find((k) => k.id === id)
  if (found) return <KeptPage kept={found} />
  if (!at && !error) return <Page><Loading rows={2} label="Lecture de la page" /></Page>
  return (
    <Page>
      <p role="status" className="m-0">{error ? `Cette page n’a pas pu être lue (${error}).` : "Cette page n’existe plus."}</p>
      <a href="#aujourdhui" className="text-accent-text">Revenir à Aujourd’hui</a>
    </Page>
  )
}

/** How many pages the bar shows by name; the others are one press away. */
export const IN_BAR = 2

/** On a computer, the pages the bar has no room for. */
export function MorePages({ pages, at }: { pages: OwnPage[]; at: string }) {
  const [open, setOpen] = useState(false)
  const here = pages.find((p) => p.id === at)
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger render={<button type="button" data-action="more-pages" className={cn("flex min-h-9 max-w-48 items-center gap-1.5 rounded-md px-2.5 text-muted-foreground hover:bg-muted hover:text-foreground", here && "bg-tint font-medium text-accent-text")} />}>
        <DotsThreeIcon aria-hidden weight="bold" className="size-4 shrink-0" /><span className="truncate">{here?.label ?? "Plus"}</span>
      </PopoverTrigger>
      <PopoverContent align="end" className="flex w-60 flex-col gap-0.5 p-1">
        {pages.map((p) => <a key={p.id} href={p.href} aria-current={p.id === at ? "page" : undefined} onClick={() => setOpen(false)} className="flex min-h-9 items-center gap-2 rounded-md px-2 text-foreground no-underline hover:bg-muted"><p.icon aria-hidden className="size-4 shrink-0 text-muted-foreground" /><span className="min-w-0 truncate">{p.label}</span></a>)}
      </PopoverContent>
    </Popover>
  )
}

/** On a phone, the last tab: the pages, and Administration, whose place it takes since a seventh tab does not fit. */
export function MoreTab({ pages, on, className }: { pages: OwnPage[]; on: boolean; className?: string }) {
  const [open, setOpen] = useState(false)
  const lines: OwnPage[] = [...pages, { id: "administration", label: "Administration", href: "#administration", icon: GearSixIcon }]
  return (
    <>
      <button type="button" aria-expanded={open} aria-current={on ? "page" : undefined} data-action="more-tab" onClick={() => setOpen(true)}
        className={cn("flex min-h-14 w-full flex-col items-center justify-center gap-0.5 px-0.5 text-center text-meta leading-tight", on ? "font-medium text-accent-text" : "text-muted-foreground", className)}>
        <DotsThreeIcon aria-hidden weight="bold" className="size-5" /><span>Plus</span>
      </button>
      <Sheet open={open} onOpenChange={setOpen}>
        <SheetContent side="bottom" showCloseButton={false} className="gap-0 rounded-t-2xl p-2 pb-[calc(env(safe-area-inset-bottom)+0.75rem)]">
          <SheetHeader className="px-3 pt-2 pb-1"><SheetTitle className="text-meta font-medium text-muted-foreground">Plus</SheetTitle></SheetHeader>
          {lines.map((p) => <a key={p.id} href={p.href} onClick={() => setOpen(false)} className="flex min-h-12 items-center gap-3 rounded-lg px-3 text-foreground no-underline hover:bg-muted"><p.icon aria-hidden className="size-5 shrink-0 text-muted-foreground" /><span className="min-w-0 truncate">{p.label}</span></a>)}
        </SheetContent>
      </Sheet>
    </>
  )
}
