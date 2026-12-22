import { useState } from "react"
import { ArchiveIcon, ArrowCounterClockwiseIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { confirmWorkflowRetirement, EngineError, getWorkflowRetirement, type WorkflowRetirement } from "./api"

const REFUSAL: Record<string, string> = {
  already_retired: "Ce workflow est déjà retiré.",
  not_retired: "Ce workflow n’est pas retiré.",
  workflow_changed: "Le workflow a changé depuis votre lecture.",
  persona_missing: "Le persona de ce workflow n’existe plus : il ne peut pas être remis en service.",
  assignee_missing: "Une étape assigne une tâche à un persona qui n’existe plus.",
  capability_missing: "Un modèle ou un outil nécessaire à la version active n’est plus disponible.",
  paused_with_waiting_runs: "Ce workflow est en pause avec des exécutions non terminées : reprenez-le d’abord, sinon elles ne finiraient jamais.",
}

/**
 * The owner retires the workflow, or brings a retired one back: what it acts on is read and shown first, then one
 * confirmation is sent. `onChanged` reads the page and the list again.
 */
export function WorkflowRetire({ id, retired, onChanged, onSignedOut }: { id: string; retired: boolean; onChanged: () => void; onSignedOut: () => void }) {
  const [read, setRead] = useState<WorkflowRetirement | null>(null)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState("")
  const action = retired ? "restore" : "retire"

  const failed = (e: unknown, words: string) => {
    if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
    setNotice(words)
  }
  const open = async () => {
    setBusy(true); setNotice("")
    try { setRead(await getWorkflowRetirement(id)) }
    catch (e) { failed(e, `Lecture échouée : ${e instanceof Error ? e.message : String(e)}. Rien n’a été modifié.`) }
    finally { setBusy(false) }
  }
  const confirm = async (seen: WorkflowRetirement) => {
    setBusy(true); setNotice("")
    try {
      await confirmWorkflowRetirement(id, action, seen)
      setNotice(retired ? "Workflow remis en service." : "Workflow retiré.")
    } catch (e) {
      const code = e instanceof EngineError ? e.code : null
      failed(e, e instanceof EngineError && e.unknown
        ? "Réponse perdue ou illisible : on ne sait pas si l’action a été appliquée. Rien n’a été renvoyé ; l’état a été relu."
        : `${REFUSAL[code ?? ""] ?? `Action refusée (${code ?? "réseau"}).`} Rien n’a été modifié.`)
    } finally {
      setBusy(false); setRead(null); onChanged()
    }
  }

  return (
    <section data-section="workflow-retire" aria-label={retired ? "Remise en service du workflow" : "Retrait du workflow"} aria-busy={busy} className="flex min-w-0 flex-col gap-2 rounded-xl border bg-card p-3.5">
      <h2 className="wf-cap !p-0">{retired ? "Workflow retiré" : "Retrait du workflow"}</h2>
      {read ? <>
        <ul className="m-0 flex list-disc flex-col gap-1.5 pl-5 text-sm [overflow-wrap:anywhere]">
          {read.sentences.map((sentence) => <li key={sentence}>{sentence}</li>)}
        </ul>
        {read.refusal && <p role="alert" className="m-0 text-sm text-destructive">{read.reason ?? REFUSAL[read.refusal] ?? `Action refusée (${read.refusal}).`}</p>}
        <div className="flex flex-wrap gap-2">
          {!read.refusal && <Button size="sm" variant={retired ? "default" : "destructive"} className="min-h-11 sm:min-h-8" data-action={`${action}-confirm`} disabled={busy} onClick={() => void confirm(read)}>
            {retired ? "Remettre en service" : "Confirmer le retrait"}
          </Button>}
          <Button size="sm" variant="ghost" className="min-h-11 sm:min-h-8" data-action={`${action}-cancel`} disabled={busy} onClick={() => setRead(null)}>Annuler</Button>
        </div>
      </> : <Button size="sm" variant="outline" className="min-h-11 self-start sm:min-h-8" data-action={`${action}-open`} disabled={busy} onClick={() => void open()}>
        {retired ? <><ArrowCounterClockwiseIcon aria-hidden />Remettre en service…</> : <><ArchiveIcon aria-hidden />Retirer ce workflow…</>}
      </Button>}
      <p role="status" data-retire-notice className="m-0 text-sm text-muted-foreground empty:hidden">{notice}</p>
    </section>
  )
}
