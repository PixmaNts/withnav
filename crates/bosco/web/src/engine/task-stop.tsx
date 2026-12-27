import { useEffect, useId, useRef } from "react"
import { Button } from "@/components/ui/button"

export function TaskStopDialog({ title, ready, onClose, onConfirm }: {
  title: string; ready: boolean; onClose: () => void; onConfirm: () => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const id = useId()
  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal()
    cancel.current?.focus()
  }, [])

  return (
    <dialog ref={dialog} data-section="task-stop-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-effect`}
      onClose={onClose}
      className="fixed inset-0 m-auto max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] max-w-md overflow-auto overscroll-contain rounded-xl border bg-card p-4 text-card-foreground shadow-xl backdrop:overflow-hidden backdrop:overscroll-contain backdrop:bg-black/50 sm:p-5">
      <div className="flex min-w-0 flex-col gap-3.5">
        <h1 id={`${id}-title`} className="m-0 font-heading text-xl font-semibold tracking-tight">Arrêter la tâche ?</h1>
        <p className="m-0 rounded-lg bg-muted px-3 py-2 text-sm font-medium [overflow-wrap:anywhere]">{title}</p>
        <p id={`${id}-effect`} className="m-0 text-sm text-muted-foreground">L’arrêt n’annulera pas les actions déjà effectuées.</p>
        {!ready && <p role="status" className="m-0 text-sm text-muted-foreground">Cette exécution a changé et ne peut plus être arrêtée depuis cette fenêtre.</p>}
        <div className="flex flex-wrap justify-end gap-2 border-t pt-3">
          <Button ref={cancel} autoFocus type="button" variant="ghost" className="min-h-11 sm:min-h-8" data-action="stop-cancel" onClick={() => dialog.current?.close()}>{ready ? "Continuer la tâche" : "Fermer"}</Button>
          <Button type="button" variant="destructive" disabled={!ready} className="min-h-11 sm:min-h-8" data-action="stop-confirm"
            onClick={() => { if (ready) { dialog.current?.close(); onConfirm() } }}>Arrêter la tâche</Button>
        </div>
      </div>
    </dialog>
  )
}
