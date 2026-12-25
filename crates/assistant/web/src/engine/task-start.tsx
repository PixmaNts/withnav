import { useEffect, useEffectEvent, useId, useRef, useState } from "react"
import { PlayIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { EngineError, getTask, relaunchTask, startTask, type EngineTask, type EngineTaskDetail } from "./api"
import { canLaunch, canRelaunch, interruptionWords, partyFr, stateFr } from "./task-words"

type Props = {
  task: EngineTask
  detail?: EngineTaskDetail
  personas: string[]
  onClose: (latest: EngineTaskDetail | null | undefined, verify: boolean) => void
  onStarted: (task: EngineTaskDetail) => void
  onSignedOut: () => void
}

export function TaskStartDialog({ task, detail, personas, onClose, onStarted, onSignedOut }: Props) {
  const dialog = useRef<HTMLDialogElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const submitted = useRef(false)
  const inFlight = useRef(false)
  const accepted = useRef(false)
  const id = useId()
  const [latest, setLatest] = useState<EngineTaskDetail | null | undefined>(detail)
  const [reading, setReading] = useState(!detail)
  const [starting, setStarting] = useState(false)
  const [verify, setVerify] = useState(false)
  const [error, setError] = useState("")
  const current = latest ?? task
  // A relaunch after an unknown outcome may repeat an operation that already happened outside.
  const doubt = latest && latest.state === "failure" ? interruptionWords(latest) : null
  const ready = latest && (canLaunch(latest, personas) || canRelaunch(latest, personas)) && !submitted.current

  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal()
    cancel.current?.focus()
  }, [])

  // Rights are only available on the task detail; never dispatch from a list snapshot alone.
  const check = useEffectEvent(async (signal: AbortSignal) => {
    try {
      const fresh = await getTask(task.id, AbortSignal.any([signal, AbortSignal.timeout(10_000)]))
      if (signal.aborted) return
      if (fresh && (fresh.id !== task.id || fresh.revision < task.revision)) { setError("Impossible de vérifier cette version. Fermez cette fenêtre et relisez la tâche."); return }
      setLatest(fresh)
      if (!fresh) setError("Cette tâche n’existe plus.")
      else if (fresh.required_rights.length) setError("Cette tâche exige des droits et ne peut pas être lancée en arrière-plan.")
      else if (!canLaunch(fresh, personas) && !canRelaunch(fresh, personas)) setError(`Cette tâche ne peut plus être lancée. État actuel : ${stateFr(fresh.state)}.`)
    } catch (e) {
      if (signal.aborted) return
      if (e instanceof EngineError && e.status === 401) onSignedOut()
      else setError("Impossible de vérifier la tâche. Aucun lancement n’a été demandé.")
    } finally { if (!signal.aborted) setReading(false) }
  })
  useEffect(() => {
    if (detail) return
    const controller = new AbortController()
    void check(controller.signal)
    return () => controller.abort()
  }, [detail])

  const launch = async () => {
    if (!latest || !(canLaunch(latest, personas) || canRelaunch(latest, personas)) || reading || submitted.current) return
    const relaunch = latest.state === "failure"
    submitted.current = true
    inFlight.current = true
    setStarting(true)
    try {
      const running = relaunch ? await relaunchTask(latest) : await startTask(latest)
      accepted.current = true
      dialog.current?.close()
      onStarted(running)
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      if (!(e instanceof EngineError) || e.unknown) {
        setVerify(true)
        setError("Résultat inconnu : le persona a peut-être démarré. Relisez la tâche avant toute nouvelle action.")
      } else if (e.status === 412 || e.status === 404 || e.code === "task_changed") {
        setVerify(true)
        setError("La tâche a changé ou n’existe plus. Aucun tour n’a été lancé par cette demande. Relisez la tâche.")
      } else if (e.code === "persona_unavailable") setError("Ce persona n’est pas disponible. Aucun tour n’a été lancé.")
      else if (e.code === "conversations_unavailable") setError("Les conversations sont indisponibles. Aucun tour n’a été lancé.")
      else if (e.code === "transition_refused") {
        setVerify(true)
        setError("La tâche n’est plus éligible ou le persona est en pause. Aucun tour n’a été lancé.")
      } else setError("Lancement refusé. Aucun tour n’a été lancé.")
    } finally { inFlight.current = false; setStarting(false) }
  }

  return (
    <dialog ref={dialog} data-section="task-start-dialog" aria-labelledby={`${id}-title`} aria-describedby={doubt?.unknown ? `${id}-effect ${id}-doubt` : `${id}-effect`}
      onCancel={(e) => { if (inFlight.current) e.preventDefault() }}
      onClose={() => { if (!accepted.current) onClose(detail === latest ? undefined : latest, verify) }}
      className="fixed inset-0 m-auto max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] max-w-md overflow-auto overscroll-contain rounded-xl border bg-card p-4 text-card-foreground shadow-xl backdrop:overflow-hidden backdrop:overscroll-contain backdrop:bg-black/50 sm:p-5">
      <div className="flex min-w-0 flex-col gap-3.5">
        <h1 id={`${id}-title`} className="m-0 font-heading text-xl font-semibold tracking-tight">Lancer avec {partyFr(current.assignee)}</h1>
        <div className="flex min-w-0 flex-col gap-1 rounded-lg bg-muted px-3 py-2 [overflow-wrap:anywhere]">
          <p className="m-0 text-sm font-medium">{current.title}</p>
          {current.description && <p className="m-0 max-h-36 overflow-auto text-sm whitespace-pre-wrap text-muted-foreground">{current.description}</p>}
        </div>
        <p id={`${id}-effect`} className="m-0 text-sm text-muted-foreground">Un tour utilisera le modèle de ce persona en arrière-plan, dans sa propre conversation. Vous retrouverez le résultat sur cette tâche.</p>
        {doubt?.unknown && (
          <p id={`${id}-doubt`} role="note" data-section="relaunch-warning" className="m-0 rounded-lg border border-warn/40 bg-warn/6 px-3 py-2 text-sm text-warn [overflow-wrap:anywhere]">
            {doubt.uncertain_calls.length > 0
              ? <>{doubt.uncertain_calls.length > 1 ? "Les opérations" : "L’opération"} {doubt.uncertain_calls.map((c, i) => <span key={`${c.call_id}-${i}`}>{i > 0 && ", "}<code className="font-mono">{c.tool}</code></span>)} {doubt.uncertain_calls.length > 1 ? "ont" : "a"} peut-être déjà eu lieu à l’extérieur</>
              : <>L’opération interrompue a peut-être déjà eu lieu à l’extérieur</>}
            {" "}(résultat inconnu). Vérifiez avant de relancer : un nouveau tour pourrait la refaire.
          </p>
        )}
        {error && <p role="alert" className="m-0 text-sm text-destructive">{error}</p>}
        {(reading || starting) && <p role="status" className="m-0 text-sm text-muted-foreground">{reading ? "Vérification de la tâche…" : "Lancement en cours…"}</p>}
        <div className="flex flex-wrap justify-end gap-2 border-t pt-3">
          <Button ref={cancel} type="button" variant="ghost" autoFocus disabled={starting} className="min-h-11 sm:min-h-8" data-action="start-cancel" onClick={() => { if (!inFlight.current) dialog.current?.close() }}>{error ? "Fermer" : "Annuler"}</Button>
          <Button type="button" disabled={!ready || reading || starting} className="min-h-11 sm:min-h-8" data-action="start-confirm" onClick={() => void launch()}><PlayIcon aria-hidden />Lancer</Button>
        </div>
      </div>
    </dialog>
  )
}

/**
 * Follow a visible running task for the host's turn budget, with time for opening and recording it. An outside
 * agent's work has no such bound, its waits for the owner not counting: it is followed until it ends.
 */
export function TaskTurnWatch({ task, onRead, onSignedOut, watchStoppable }: {
  task: EngineTask & Pick<EngineTaskDetail, "stoppable">; onRead: (task: EngineTaskDetail | null) => void; onSignedOut: () => void
  watchStoppable?: boolean
}) {
  const publish = useEffectEvent((fresh: EngineTaskDetail | null) => {
    // The live stop handle can disappear without a persisted task revision change.
    if (!fresh || fresh.revision > task.revision
      || (watchStoppable && fresh.revision === task.revision && fresh.stoppable !== task.stoppable)) onRead(fresh)
  })
  const signOut = useEffectEvent(onSignedOut)
  const { id, revision } = task
  const unbounded = !!task.agent
  useEffect(() => {
    const controller = new AbortController()
    const deadline = unbounded ? Infinity : performance.now() + 12 * 60_000
    let timer: ReturnType<typeof setTimeout>
    const poll = async () => {
      try {
        const fresh = await getTask(id, AbortSignal.any([controller.signal, AbortSignal.timeout(10_000)]))
        if (controller.signal.aborted) return
        publish(fresh)
        if (!fresh || (fresh.revision > revision && fresh.state !== "running")) return
      } catch (e) {
        if (e instanceof EngineError && e.status === 401 && !controller.signal.aborted) { signOut(); return }
      }
      if (!controller.signal.aborted && performance.now() < deadline) timer = setTimeout(poll, 4_000)
    }
    timer = setTimeout(poll, 1_000)
    return () => { controller.abort(); clearTimeout(timer) }
  }, [id, revision, unbounded])
  return null
}
