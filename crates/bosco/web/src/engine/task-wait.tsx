import { useEffect, useId, useRef, useState } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field"
import { Textarea } from "@/components/ui/textarea"
import { editTask, EngineError, getTask, type EngineTask, type EngineTaskDetail } from "./api"
import { canStartWait, manualWait, stateFr } from "./task-words"

type Props = {
  task: EngineTask
  onClose: (latest: EngineTaskDetail | null | undefined, stale: boolean) => void
  onSaved: (task: EngineTaskDetail) => void
  onSignedOut: () => void
}

/** Both entry points keep the reason draft and the exact revision it was written against. */
export function TaskWaitDialog({ task, onClose, onSaved, onSignedOut }: Props) {
  const editing = manualWait(task)
  const dialog = useRef<HTMLDialogElement>(null)
  const field = useRef<HTMLTextAreaElement>(null)
  const inFlight = useRef(false)
  const id = useId()
  const [latest, setLatest] = useState<EngineTaskDetail | null>()
  const [draft, setDraft] = useState(editing ? task.wait_reason ?? "" : "")
  const [busy, setBusy] = useState(false)
  const [stale, setStale] = useState(false)
  const [error, setError] = useState("")
  const [invalid, setInvalid] = useState(false)
  const saved = useRef(false)
  const checked = latest !== undefined
  const current = latest === undefined ? task : latest
  const allowed = current && (editing ? manualWait(current) : canStartWait(current))
  const title = editing ? "Modifier le motif" : "Mettre en attente"

  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal()
    field.current?.focus()
  }, [])

  const run = async (work: () => Promise<void>) => {
    if (inFlight.current) return
    inFlight.current = true
    setBusy(true)
    try { await work() } finally { inFlight.current = false; setBusy(false) }
  }
  const reload = () => run(async () => {
    try {
      setLatest(await getTask(task.id))
      setStale(false)
      setError("")
      field.current?.focus()
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) onSignedOut()
      else setError("Impossible de relire la tâche. Votre motif est conservé ; réessayez de relire.")
    }
  })
  const submit = () => {
    if (!current || !allowed || stale || inFlight.current) return
    const reason = draft.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "")
    if (!reason || [...reason].length > 200 || /[\p{Cc}\u2028\u2029]/u.test(draft)) {
      setInvalid(true)
      setError("Saisissez un motif de 1 à 200 caractères sur une seule ligne, sans caractère de contrôle.")
      field.current?.focus()
      return
    }
    void run(async () => {
      setInvalid(false)
      setError("")
      try {
        const updated = await editTask(current, { state: "waiting", waiting_for: reason })
        saved.current = true
        dialog.current?.close()
        onSaved(updated)
      } catch (e) {
        if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
        if (e instanceof EngineError && (e.status === 412 || e.code === "task_changed" || e.status === 404 || e.unknown)) {
          setStale(true)
          setError(e.unknown
            ? "Résultat inconnu. Votre motif est conservé ; relisez la tâche avant de réessayer."
            : "La tâche a changé depuis sa lecture. Rien n’a été écrit. Votre motif est conservé ; relisez la tâche avant de réessayer.")
        } else if (e instanceof EngineError && e.code === "invalid") {
          setInvalid(true)
          setError("Motif refusé. Saisissez de 1 à 200 caractères sur une seule ligne.")
          field.current?.focus()
        } else setError("Impossible d’enregistrer le motif. Votre texte est conservé.")
      }
    })
  }

  return (
    <dialog ref={dialog} data-section="task-wait-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-task`}
      onCancel={(e) => { if (inFlight.current) e.preventDefault() }} onClose={() => { if (!saved.current) onClose(latest, stale) }}
      className="fixed inset-0 m-auto max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] max-w-md overflow-auto overscroll-contain rounded-xl border bg-card p-4 text-card-foreground shadow-xl backdrop:overflow-hidden backdrop:overscroll-contain backdrop:bg-black/50 sm:p-5">
      <form aria-labelledby={`${id}-title`} className="flex min-w-0 flex-col gap-3.5" onSubmit={(e) => { e.preventDefault(); submit() }} noValidate>
        <header className="flex min-w-0 flex-col gap-1">
          <h1 id={`${id}-title`} className="m-0 font-heading text-xl font-semibold tracking-tight">{title}</h1>
          <p id={`${id}-task`} className="m-0 text-sm text-muted-foreground [overflow-wrap:anywhere]">{checked && current ? current.title : task.title}</p>
        </header>
        <Field data-invalid={invalid || undefined}>
          <FieldLabel htmlFor={`${id}-reason`}>Motif de l’attente</FieldLabel>
          <Textarea ref={field} id={`${id}-reason`} name="waiting_for" rows={2} required autoFocus readOnly={busy}
            className="field-sizing-fixed min-h-12 text-base md:text-base" value={draft} aria-invalid={invalid || undefined}
            aria-describedby={`${id}-hint${invalid ? ` ${id}-error` : ""}`}
            onChange={(e) => { setDraft(e.currentTarget.value); if (invalid) { setInvalid(false); setError("") } }} />
          <FieldDescription id={`${id}-hint`}>1 à 200 caractères sur une seule ligne. Vous décidez quand reprendre la tâche.</FieldDescription>
          {invalid && <FieldError id={`${id}-error`}>{error}</FieldError>}
        </Field>
        {!invalid && error && <p role="alert" className="m-0 text-sm text-destructive">{error}</p>}
        {checked && !stale && <p role="status" className="m-0 text-sm text-muted-foreground [overflow-wrap:anywhere]">
          {!current ? "Cette tâche n’existe plus. Votre motif reste disponible à copier."
            : !allowed ? `État actuel : ${stateFr(current.state)}. Cette action n’est plus possible. Votre motif reste disponible à copier.`
            : editing ? `Motif actuel : ${current.wait_reason}. Vérifiez votre texte avant d’enregistrer.`
            : "La tâche est toujours à faire. Vérifiez votre motif avant de réessayer."}
        </p>}
        {busy && <p role="status" className="m-0 text-sm text-muted-foreground">{stale ? "Lecture de la tâche…" : "Enregistrement…"}</p>}
        <footer className="flex flex-wrap justify-end gap-2 border-t pt-3">
          <Button type="button" variant="ghost" className="min-h-12 sm:min-h-8" disabled={busy} data-action="wait-cancel" onClick={() => { if (!inFlight.current) dialog.current?.close() }}>Annuler</Button>
          {stale ? <Button type="button" className="min-h-12 sm:min-h-8" disabled={busy} data-action="wait-reload" onClick={() => void reload()}>Relire la tâche</Button>
            : <Button type="submit" className="min-h-12 sm:min-h-8" disabled={busy || !allowed} data-action="wait-save">{editing ? "Enregistrer" : "Mettre en attente"}</Button>}
        </footer>
      </form>
    </dialog>
  )
}
