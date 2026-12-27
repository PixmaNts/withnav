import { useCallback, useEffect, useState } from "react"
import { PauseIcon, PlayIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Pill } from "../ui"
import { EngineError, getWorkflowPause, reasonOf, setWorkflowPaused, type WorkflowPauseState } from "./api"
import { dateTimeFr } from "./owner-zone"

/**
 * The owner's pause of a workflow: what the gesture does is said before he presses. Pressing twice is the same as once,
 * so a lost answer is simply pressed again.
 */
export function WorkflowPause({ id, onSignedOut }: { id: string; onSignedOut: () => void }) {
  const [state, setState] = useState<WorkflowPauseState | null>(null)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState("")

  const ask = useCallback(async (request: () => Promise<WorkflowPauseState>, failed: string) => {
    setBusy(true); setNotice("")
    try { setState(await request()) }
    catch (e) {
      if (e instanceof EngineError && e.status === 401) onSignedOut()
      else setNotice(`${failed} : ${reasonOf(e)}.`)
    } finally { setBusy(false) }
  }, [onSignedOut])
  const read = useCallback(() => ask(() => getWorkflowPause(id), "Lecture de la pause échouée"), [ask, id])
  useEffect(() => { void read() }, [read])

  return (
    <section data-section="workflow-pause" aria-label="Pause du workflow" aria-busy={busy} className="wf-pause">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="wf-cap !p-0">Pause du workflow</h2>
        {state?.paused && <Pill tone="warn" icon={<PauseIcon aria-hidden />}>Workflow en pause</Pill>}
      </div>
      {state && <>
        <ul className="m-0 flex list-disc flex-col gap-1.5 pl-5 text-sm">
          {state.sentences.map((sentence) => <li key={sentence}>{sentence}</li>)}
        </ul>
        {state.catch_up.length > 0 && <p data-pause-catch-up className="m-0 text-sm">
          Échéances manquées, rattrapées à la reprise : {state.catch_up.map((at) => dateTimeFr(at)).join(", ")}.
        </p>}
        <Button size="sm" variant="outline" className="min-h-11 self-start sm:min-h-8" data-action={state.paused ? "resume" : "pause"} disabled={busy}
          onClick={() => void ask(() => setWorkflowPaused(id, !state.paused), "Réponse non reçue, appuyez à nouveau")}>
          {state.paused ? <><PlayIcon aria-hidden />Reprendre</> : <><PauseIcon aria-hidden />Mettre en pause</>}
        </Button>
      </>}
      {!state && !busy && <Button size="sm" variant="ghost" className="self-start" onClick={() => void read()}>Relire</Button>}
      <p role="status" data-pause-notice className="m-0 text-sm text-muted-foreground empty:hidden">{notice}</p>
    </section>
  )
}
