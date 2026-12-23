import { useCallback, useEffect, useState } from "react"
import { XIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import { conversationLessons, listPersonas, type KnownEntry } from "./conversation-client"
import { LessonList } from "./lessons"
import { MEMORY_HREF } from "./memory"

export type Learned = {
  lessons: KnownEntry[]
  open: boolean
  setOpen: (open: boolean) => void
  change: (id: string, now: KnownEntry | null) => void
  onUnauthorized: () => void
}

/**
 * What the open conversation taught Bosco, read again with each reading of the engine (`reread`): it is learned minutes
 * after the last message, without an event in the conversation. One that cannot be read says nothing: the line is a
 * courtesy, and the memory's page tells what fails.
 */
export function useLearned(persona: string, id: string | null, reread: unknown, onUnauthorized: () => void): Learned {
  const [read, setRead] = useState<{ of: string | null; lessons: KnownEntry[] }>({ of: null, lessons: [] })
  const [open, setOpen] = useState(false)
  useEffect(() => { setOpen(false) }, [persona, id])
  useEffect(() => {
    if (!id) return
    let live = true
    conversationLessons(persona, id, onUnauthorized).then((lessons) => { if (live) setRead({ of: id, lessons }) }, () => {})
    return () => { live = false }
  }, [persona, id, reread, onUnauthorized])
  const change = useCallback((entry: string, now: KnownEntry | null) => setRead((r) => ({
    ...r, lessons: now ? r.lessons.map((l) => (l.id === entry ? now : l)) : r.lessons.filter((l) => l.id !== entry),
  })), [])
  return { lessons: id !== null && read.of === id ? read.lessons : [], open, setOpen, change, onUnauthorized }
}

/** « Bosco a retenu 2 choses », under the thread: styled by conversation.css, since it lives in the chat's shadow root. */
export function LearnedLine({ learned }: { learned: Learned }) {
  const n = learned.lessons.length
  if (n === 0) return null
  return <div className="learned"><button type="button" aria-haspopup="dialog" onClick={() => learned.setOpen(true)}>Bosco a retenu {n} chose{n > 1 ? "s" : ""}</button></div>
}

/** The lessons of this conversation, each with « Oublier » and « Corriger ». */
export function LearnedSheet({ learned }: { learned: Learned }) {
  const { open, onUnauthorized } = learned
  const [personas, setPersonas] = useState<string[]>([])
  useEffect(() => {
    if (open) listPersonas(onUnauthorized).then((list) => setPersonas(list.map((p) => p.id)), () => {})
  }, [open, onUnauthorized])
  if (!open) return null
  return (
    <Sheet open onOpenChange={(next) => { if (!next) learned.setOpen(false) }}>
      <SheetContent side="right" showCloseButton={false} data-section="learned-sheet" className="w-[min(32rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[32rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold">Retenu de cette conversation</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <div className="flex flex-col gap-3 p-4">
          {learned.lessons.length === 0 ? <p role="status" className="m-0 text-muted-foreground">Plus rien : Bosco a tout oublié de cette conversation.</p>
            : <LessonList label="Retenu de cette conversation" lessons={learned.lessons} personas={personas} onChange={learned.change} onUnauthorized={onUnauthorized} />}
          <p className="m-0 text-meta text-muted-foreground">Vos prochaines conversations s’en serviront. <a href={MEMORY_HREF} className="text-info no-underline hover:underline" onClick={() => learned.setOpen(false)}>Tout ce que Bosco sait de vous</a></p>
        </div>
      </SheetContent>
    </Sheet>
  )
}
