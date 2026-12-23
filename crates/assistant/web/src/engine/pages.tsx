import { useState } from "react"
import { DotsThreeIcon, SquaresFourIcon, type Icon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover"
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { useExtensions } from "../extensions/client"

/** One page of the owner's own, after the screens of Bosco. `at` is the start of the addresses it answers to. */
export type OwnPage = { at: string; label: string; icon: Icon }

/** Every page the owner has beside Bosco's screens: the one list the navigation reads. */
export function useOwnPages(): OwnPage[] {
  const extensions = useExtensions() ?? []
  return extensions.filter((e) => e.state !== "proposed").flatMap((e) =>
    e.views.filter((v) => v.place === "bar").map((v) => ({ at: `page/${e.id}/${v.name}`, label: v.title, icon: SquaresFourIcon })))
}

/** Whether the address `head/arg` shows `page`, a touch on it included. */
export const isPage = (page: OwnPage, head: string, arg: string) => `${head}/${arg.split("?")[0]}` === page.at

const line = "flex items-center gap-2 rounded-md px-2 text-foreground no-underline hover:bg-muted"

/** The pages the top bar has no room for. */
export function MorePages({ pages, here }: { pages: OwnPage[]; here?: OwnPage }) {
  const [open, setOpen] = useState(false)
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger render={<button type="button" data-action="more-pages" className={cn("flex min-h-9 items-center gap-1.5 rounded-md px-2.5 text-muted-foreground hover:bg-muted hover:text-foreground", here && "bg-tint font-medium text-accent-text")} />}>
        <DotsThreeIcon aria-hidden weight="bold" className="size-4" />{here?.label ?? "Plus"}
      </PopoverTrigger>
      <PopoverContent align="end" className="flex w-56 flex-col gap-0.5 p-1">{pages.map((p) => <a key={p.at} href={`#${p.at}`} onClick={() => setOpen(false)} className={cn(line, "min-h-9")}><p.icon aria-hidden className="size-4 text-muted-foreground" />{p.label}</a>)}</PopoverContent>
    </Popover>
  )
}

/** On a phone, the last tab: a seventh would leave no room for the words of the others. */
export function MoreTab({ pages, on, className }: { pages: OwnPage[]; on: boolean; className: string }) {
  const [open, setOpen] = useState(false)
  return (
    <>
      <button type="button" aria-expanded={open} aria-current={on ? "page" : undefined} data-action="more-tab" onClick={() => setOpen(true)} className={cn("w-full", className)}><DotsThreeIcon aria-hidden weight="bold" className="size-5" /><span>Plus</span></button>
      <Sheet open={open} onOpenChange={setOpen}>
        <SheetContent side="bottom" showCloseButton={false} className="gap-0 rounded-t-2xl p-2 pb-[calc(env(safe-area-inset-bottom)+0.75rem)]">
          <SheetHeader className="px-3 pt-2 pb-1"><SheetTitle className="text-meta font-medium text-muted-foreground">Plus</SheetTitle></SheetHeader>
          {pages.map((p) => <a key={p.at} href={`#${p.at}`} onClick={() => setOpen(false)} className={cn(line, "min-h-12 text-body")}><p.icon aria-hidden className="size-5 text-muted-foreground" />{p.label}</a>)}
        </SheetContent>
      </Sheet>
    </>
  )
}
