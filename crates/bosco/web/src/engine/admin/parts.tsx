import { useCallback, useEffect, useRef, useState, type ReactNode } from "react"
import { CaretRightIcon, ArrowClockwiseIcon, CheckCircleIcon, CheckIcon, InfoIcon, WarningIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { H1 } from "../../ui"
import { EngineError } from "../api"
import type { CapabilitySource } from "../admin-api"
import { SOURCE_LABEL, consumerOf, describe } from "./shared"

/** The class of every native select of the Administration: the same height and border as an input, 44 px on touch. */
export const SELECT = "h-9 w-full min-w-0 rounded-md border bg-background px-2 text-sm pointer-coarse:h-11 pointer-coarse:text-base"

export type ToastTone = "ok" | "warn" | "bad"
/**
 * A toast may carry one action (« Annuler ») and a lifetime of its own: a confirmation fades after six seconds unless
 * it says otherwise, because an undo that lasts ten minutes on the server must not vanish after six seconds on screen.
 */
export type ToastNote = { tone: ToastTone; text: string; action?: { label: string; run: () => void }; lifetime?: number }
/** Shows a toast, or clears the current one with `null`. */
export type Notify = (note: ToastNote | null) => void

/**
 * The toast of a save or a refusal. A confirmation fades after a few seconds; a refusal stays until the owner
 * closes it, because it says what was not written and why, and a message that vanishes mid-sentence is a message
 * the owner cannot act on.
 */
export function useToast() {
  const [toast, setToast] = useState<(ToastNote & { id: number }) | null>(null)
  const timer = useRef<number | undefined>(undefined)
  const counter = useRef(0)
  const notify = useCallback<Notify>((note) => {
    window.clearTimeout(timer.current)
    if (!note) {
      setToast(null)
      return
    }
    counter.current += 1
    setToast({ ...note, id: counter.current })
    if (note.lifetime !== undefined || note.tone !== "bad") timer.current = window.setTimeout(() => setToast(null), note.lifetime ?? 6000)
  }, [])
  useEffect(() => () => window.clearTimeout(timer.current), [])
  return { toast, notify }
}

const TOAST_ICON = {
  ok: <CheckCircleIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-ok" />,
  warn: <WarningIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-warn" />,
  bad: <WarningIcon aria-hidden weight="fill" className="mt-0.5 size-4 shrink-0 text-destructive" />,
}

/** A polite live region that is always mounted, so screen readers hear each toast; a refusal is announced as an alert. */
export function Toaster({ toast, onClose }: { toast: (ToastNote & { id: number }) | null; onClose: () => void }) {
  return (
    <div role="status" aria-live="polite" className="pointer-events-none fixed inset-x-0 bottom-20 z-50 flex justify-center px-4" data-section="admin-toast">
      {toast && (
        <div role={toast.tone === "bad" ? "alert" : undefined} data-toast={toast.tone}
          className="pointer-events-auto flex max-w-xl items-start gap-2 rounded-lg bg-foreground px-3.5 py-2.5 text-background shadow-lg">
          {TOAST_ICON[toast.tone]}
          <span className="min-w-0 [overflow-wrap:anywhere]">
            {toast.text}
            {toast.action && (
              <button type="button" data-action="toast-action" onClick={toast.action.run}
                className="ml-2 inline-flex min-h-6 cursor-pointer items-center border-0 bg-transparent p-0 font-medium text-background underline underline-offset-2 pointer-coarse:min-h-11">
                {toast.action.label}
              </button>
            )}
          </span>
          <button type="button" aria-label="Fermer le message" onClick={onClose}
            className="-my-1 -mr-1.5 grid size-7 shrink-0 cursor-pointer place-items-center rounded text-background/80 hover:text-background pointer-coarse:size-11">
            <XIcon aria-hidden className="size-4" />
          </button>
        </div>
      )}
    </div>
  )
}

/** A full-width notice with a title, one line of detail and its actions (the revision conflict, files out of sync). */
export function Banner({ tone, title, children, actions, ...rest }: { tone: "warn" | "bad" | "ok"; title: ReactNode; children?: ReactNode; actions?: ReactNode } & Record<string, unknown>) {
  return (
    <div role="alert" {...rest}
      className={cn("flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl border px-3.5 py-3", tone === "warn" && "border-warn/50 bg-warn/6", tone === "bad" && "border-destructive/50 bg-destructive/6", tone === "ok" && "border-ok/45 bg-ok/8")}>
      {tone === "ok" ? <CheckCircleIcon aria-hidden weight="fill" className="size-5 shrink-0 text-ok" /> : <WarningIcon aria-hidden className={cn("size-5 shrink-0", tone === "warn" ? "text-warn" : "text-destructive")} />}
      <div className="min-w-0 flex-[1_1_16rem]"><b className="font-medium">{title}</b>{children && <> <span className="text-muted-foreground">{children}</span></>}</div>
      {actions && <div className="flex flex-wrap gap-2">{actions}</div>}
    </div>
  )
}

/** The screen title with its one-line help and, at the right, the screen's main action. */
/** The line that folds a section: a caret and the look of a button, so it is never read as a plain title. */
export function FoldSummary({ children }: { children: ReactNode }) {
  return (
    <summary className="inline-flex min-h-8 cursor-pointer list-none items-center gap-1.5 rounded-md border bg-background px-2.5 text-sm font-medium hover:bg-muted pointer-coarse:min-h-11 [&::-webkit-details-marker]:hidden [[open]>&_svg]:rotate-90">
      <CaretRightIcon aria-hidden className="size-3.5 transition-transform motion-reduce:transition-none" />{children}
    </summary>
  )
}

export function PageHead({ title, sub, action }: { title: string; sub: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex flex-wrap items-end gap-3">
      <div className="min-w-0 flex-[1_1_20rem]"><H1 sub={sub}>{title}</H1></div>
      {action}
    </div>
  )
}

/** Nothing to show yet: what is missing, and the one thing to do about it. */
export function EmptyState({ icon, title, children, actions, ...rest }: { icon: ReactNode; title: string; children: ReactNode; actions?: ReactNode } & Record<string, unknown>) {
  return (
    <div {...rest} className="flex flex-col items-center gap-2.5 rounded-xl border border-dashed px-5 py-10 text-center">
      <span className="text-muted-foreground [&_svg]:size-7">{icon}</span>
      <p className="m-0 font-heading text-lead font-semibold">{title}</p>
      <p className="m-0 max-w-md text-muted-foreground">{children}</p>
      {actions && <div className="flex flex-wrap justify-center gap-2">{actions}</div>}
    </div>
  )
}

/** The message of a field the engine or the page refused, written where the owner is typing. */
export function FieldError({ id, children }: { id: string; children: ReactNode }) {
  return <p id={id} role="alert" className="m-0 text-meta font-medium text-destructive" data-problem>{children}</p>
}

/** The sticky bar of unsaved edits: says what is pending, offers to save it or to give it up. */
export function SaveBar({ children, saving, saveLabel, onSave, discardLabel, onDiscard, ...rest }: {
  children: ReactNode
  saving: boolean
  saveLabel: string
  onSave: () => void
  discardLabel?: string
  onDiscard?: () => void
} & Record<string, unknown>) {
  return (
    <div {...rest} className="sticky bottom-0 z-10 flex flex-wrap items-center gap-2 rounded-xl border border-primary/50 bg-card px-3.5 py-2.5 shadow-lg">
      <span className="min-w-0 flex-[1_1_14rem] [overflow-wrap:anywhere]">{children}</span>
      {onDiscard && <Button size="sm" variant="ghost" disabled={saving} aria-label={discardLabel} data-action="discard" onClick={onDiscard}>Annuler</Button>}
      <Button size="sm" disabled={saving} data-action="save" onClick={onSave}><CheckIcon aria-hidden />{saveLabel}</Button>
    </div>
  )
}

/** The first read: the shape of the screen to come, and what is being read. */
export function AdminSkeleton() {
  return (
    <div role="status" aria-busy="true" aria-label="Administration" className="flex flex-col gap-3.5 p-4 @3xl:p-6" data-section="admin-loading">
      <Skeleton className="h-7 w-56" />
      <Skeleton className="h-4 w-full max-w-md" />
      <div className="grid grid-cols-[minmax(0,1fr)] gap-3 @3xl:grid-cols-3">
        <Skeleton className="h-40 rounded-xl" /><Skeleton className="h-40 rounded-xl" /><Skeleton className="h-40 rounded-xl" />
      </div>
      <span className="text-muted-foreground">Lecture de la configuration…</span>
    </div>
  )
}

/** A read the service answered but could not serve: the reason, what is safe, and the retry. */
export function ReadError({ title = "Impossible de lire la configuration", detail, onRetry }: { title?: string; detail: string; onRetry: () => void }) {
  return (
    <EmptyState icon={<WarningIcon aria-hidden className="text-destructive" />} title={title} role="alert" data-section="admin-read-error"
      actions={<Button size="sm" onClick={onRetry}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>}>
      <>Le service n’a pas pu lire cet état. Rien n’a été modifié.<br /><code className="mt-2 inline-block rounded bg-muted px-2 py-1 font-mono text-meta text-destructive [overflow-wrap:anywhere]">{detail}</code></>
    </EmptyState>
  )
}

/** A quiet note under a form: what the screen does not do. */
export function Hint({ children, className }: { children: ReactNode; className?: string }) {
  return <p className={cn("m-0 flex gap-2 text-meta text-muted-foreground", className)}><InfoIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" /><span>{children}</span></p>
}

/** A titled group of rows: the card of Rôles, Réglages and Secrets. */
export function Group({ title, help, children, ...rest }: { title: string; help?: ReactNode; children: ReactNode } & Record<string, unknown>) {
  return (
    <section {...rest} className="overflow-hidden rounded-xl border bg-card">
      <header className="flex flex-wrap items-baseline gap-x-3 gap-y-0.5 border-b bg-muted/50 px-4 py-2.5">
        <h2 className="m-0 font-heading text-body font-semibold">{title}</h2>
        {help && <p className="m-0 text-meta text-muted-foreground">{help}</p>}
      </header>
      <div className="flex flex-col divide-y">{children}</div>
    </section>
  )
}

const SOURCE_TONE: Record<CapabilitySource, string> = {
  provider: "bg-muted text-muted-foreground",
  models_dev: "bg-muted text-muted-foreground",
  owner: "bg-tint text-info",
  unknown: "border border-dashed text-muted-foreground",
}

/** Where a capability value comes from, as a small badge. An unknown value is drawn dashed: nothing backs it. */
export function Source({ source }: { source: CapabilitySource }) {
  return <span data-source={source} className={cn("inline-flex min-h-5 shrink-0 items-center rounded-full px-2 text-meta whitespace-nowrap", SOURCE_TONE[source])}>{SOURCE_LABEL[source]}</span>
}

/** The roles, personas and workflows that name a model, each a link to where it is edited. */
export function ConsumerLinks({ entries, goRoles }: { entries: string[]; goRoles: () => void }) {
  return (
    <>
      {entries.map((entry, at) => {
        const consumer = consumerOf(entry)
        return (
          <span key={entry}>
            {at > 0 && ", "}
            {consumer.kind === "role"
              ? <button type="button" className="cursor-pointer border-0 bg-transparent p-0 text-info hover:underline" onClick={goRoles}>{consumer.label}</button>
              : <a className="text-info no-underline hover:underline" href={`#${consumer.kind === "persona" ? "personas" : "workflows"}/${encodeURIComponent(consumer.name)}`}>{consumer.label}</a>}
          </span>
        )
      })}
    </>
  )
}

/**
 * One saved setting: read, edited as a draft, then written against the revision read. `conflict` is a write the host
 * refused because the setting moved since; it stands until the next read. `fetch` and `draftOf` must not change
 * between renders, nor `adopted`, told of each state the screen takes as saved.
 */
export function useSetting<State, Draft>(
  fetch: () => Promise<State>, draftOf: (state: State) => Draft, onDirty: (dirty: boolean) => void, adopted: (state: State) => void,
) {
  const [state, setState] = useState<State | null>(null)
  const [draft, setDraft] = useState<Draft | null>(null)
  const [readError, setReadError] = useState<string | null>(null)
  const [conflict, setConflict] = useState(false)
  const [busy, setBusy] = useState(false)

  const show = useCallback((next: State) => {
    setState(next)
    setDraft(draftOf(next))
    setConflict(false)
    adopted(next)
  }, [draftOf, adopted])
  const read = useCallback(async () => {
    setReadError(null)
    try {
      show(await fetch())
    } catch (error) {
      setReadError(describe(error))
    }
  }, [fetch, show])
  useEffect(() => { void read() }, [read])

  const dirty = state !== null && draft !== null && JSON.stringify(draft) !== JSON.stringify(draftOf(state))
  useEffect(() => { onDirty(dirty) }, [dirty, onDirty])
  useEffect(() => () => onDirty(false), [onDirty])

  const write = async (action: () => Promise<void>, refused: (error: unknown, moved: boolean) => void) => {
    setBusy(true)
    try {
      await action()
    } catch (error) {
      const moved = error instanceof EngineError && error.code === "settings_changed"
      if (moved) setConflict(true)
      refused(error, moved)
    } finally {
      setBusy(false)
    }
  }
  return { state, draft, setState, setDraft, show, read, readError, conflict, setConflict, busy, dirty, write }
}
