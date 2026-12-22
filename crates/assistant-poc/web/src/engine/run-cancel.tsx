import { useEffect, useRef, useState } from "react"
import { XCircleIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { cancelRun, EngineError, getRunCancellation, type RunCancellation, type RunItem } from "./api"
import { dateFr } from "./task-words"

const BY_OWNER = "cancelled_by_owner"
/** A run the first start of a restored home stopped. */
const HOME_RESTORED = "home_restored"
const UNFINISHED = ["held", "queued", "running", "waiting"]
/** A run asked to stop is read again at this pace until it ends. */
const STOPPING_POLL_MS = 5_000

/** How a run ended, after its id: who cancelled it, or its recorded cause. */
export function RunEnd({ run }: { run: RunItem }) {
  const at = run.finished_at && dateFr(run.finished_at)
  if (run.state === "cancelled") {
    return <> · {run.failure_cause === BY_OWNER ? "annulée par vous" : "annulée sans demande de votre part (workflow retiré, ou exécution appelante arrêtée)"}{at && <> le {at}</>}</>
  }
  if (run.failure_cause === BY_OWNER) {
    return UNFINISHED.includes(run.state) ? null
      : <> · vous avez demandé son annulation, mais un appel externe a une issue inconnue : voyez l’incident dans Travail</>
  }
  if (run.failure_cause === HOME_RESTORED) return <> · arrêtée au premier démarrage après une restauration{at && <>, le {at}</>}</>
  return <>{at && <> · terminée le {at}</>}{run.failure_cause && <> · cause : {run.failure_cause}</>}</>
}

/**
 * The owner cancels an unfinished run: what it acts on is read and shown, then one request is sent. Nothing is offered
 * until the host has answered that reading, so a host without the route shows no button. `onChanged` reads the run,
 * the lists and the workflow again.
 */
export function RunCancel({ run, onChanged, onSignedOut }: { run: RunItem; onChanged: () => void; onSignedOut: () => void }) {
  const unfinished = UNFINISHED.includes(run.state)
  // Whether the host can act on it now; a run already asked to stop is offered again once nobody executes it.
  const [offered, setOffered] = useState<"no" | "yes" | "stopping">("no")
  const [read, setRead] = useState<RunCancellation | null>(null)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState("")
  useEffect(() => {
    if (!unfinished) return
    let current = true
    getRunCancellation(run.id).then((facts) => { if (current) setOffered(facts === null ? "no" : facts.cancel_requested ? "stopping" : "yes") }, () => {})
    return () => { current = false }
  }, [run, unfinished])
  const changed = useRef(onChanged)
  changed.current = onChanged
  useEffect(() => {
    if (!run.cancel_requested) return
    const timer = setInterval(() => changed.current(), STOPPING_POLL_MS)
    return () => clearInterval(timer)
  }, [run.cancel_requested])

  const failed = (e: unknown, words: string) => {
    if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
    setNotice(words)
  }
  const open = async () => {
    setBusy(true); setNotice("")
    try {
      const facts = await getRunCancellation(run.id)
      if (facts && !facts.refusal) setRead(facts)
      else { setNotice("Cette exécution est déjà terminée."); onChanged() }
    } catch (e) { failed(e, `Lecture échouée : ${e instanceof Error ? e.message : String(e)}. Rien n’a été modifié.`) }
    finally { setBusy(false) }
  }
  const confirm = async () => {
    setBusy(true); setNotice("")
    try { await cancelRun(run.id) }
    catch (e) {
      failed(e, e instanceof EngineError && e.unknown
        ? "Réponse perdue ou illisible : on ne sait pas si l’annulation a été prise en compte. Rien n’a été renvoyé ; l’exécution a été relue."
        : e instanceof EngineError && (e.code === "run_finished" || e.status === 404) ? "Cette exécution est déjà terminée. Rien n’a été modifié."
          : `Annulation refusée (${e instanceof EngineError ? e.code ?? "réseau" : String(e)}). Rien n’a été modifié.`)
    } finally { setBusy(false); setRead(null); onChanged() }
  }

  const offer = unfinished && offered === "yes"
  const stopping = unfinished && !!run.cancel_requested && !offer
  if (!stopping && !offer && !notice) return null
  return (
    <section data-section="run-cancel" aria-label="Annulation de l’exécution" aria-busy={busy} className="flex min-w-0 flex-col gap-2">
      {stopping && <p role="status" className="m-0 text-warn">L’arrêt est demandé : l’étape en cours se termine d’abord. Un appel déjà lancé va jusqu’à sa réponse ou son délai. Ce qu’un outil externe a déjà fait n’est pas annulé.</p>}
      {offer && (read ? <>
        <ul className="m-0 flex list-disc flex-col gap-1 pl-5 [overflow-wrap:anywhere]">
          {read.sentences.map((sentence) => <li key={sentence}>{sentence}</li>)}
        </ul>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="destructive" className="min-h-11 sm:min-h-8" data-action="run-cancel-confirm" disabled={busy} onClick={() => void confirm()}>Confirmer l’annulation</Button>
          <Button size="sm" variant="ghost" className="min-h-11 sm:min-h-8" data-action="run-cancel-close" disabled={busy} onClick={() => setRead(null)}>Ne pas annuler</Button>
        </div>
      </> : <Button size="sm" variant="outline" className="min-h-11 self-start sm:min-h-8" data-action="run-cancel-open" disabled={busy} onClick={() => void open()}><XCircleIcon aria-hidden />Annuler cette exécution…</Button>)}
      <p role="status" data-run-cancel-notice className="m-0 text-muted-foreground empty:hidden">{notice}</p>
    </section>
  )
}
