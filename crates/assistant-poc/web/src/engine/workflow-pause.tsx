import { useCallback, useEffect, useId, useRef, useState } from "react"
import { ArrowClockwiseIcon, PauseIcon, PlayIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Pill } from "../ui"
import { EngineError, type WorkflowItem } from "./api"
import { confirmable, confirmPause, getPausePreview, type PauseAction, type PausePreview } from "./workflow-pause-api"

type Read = { status: "loading" } | { status: "ready"; preview: PausePreview } | { status: "missing" } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** The state the workflow is in: the resume preview when paused, else the pause preview. */
async function readState(id: string): Promise<PausePreview | null> {
  const pause = await getPausePreview(id, "pause")
  if (!pause || !pause.control.paused) return pause
  return getPausePreview(id, "resume")
}

/** What each action does, said before the owner can confirm it, whatever the preview holds. */
const PAUSE_RISKS = [
  "La pause n’arrête pas les exécutions déjà démarrées : elles peuvent continuer ou être récupérées, appeler des outils ou un modèle, et entraîner des coûts.",
]
const WEBHOOK_PAUSE_RISKS = [
  "La source webhook n’est ni arrêtée ni supprimée.",
]
const RESUME_RISKS = [
  "Les exécutions en file peuvent démarrer : elles peuvent appeler des outils ou un modèle, et entraîner des coûts.",
  "Les contrôles de droits existants restent appliqués aux actions concernées. Les droits, les outils et les modèles peuvent changer ; leur disponibilité et le coût ne sont pas garantis.",
  "Des événements reçus il y a longtemps peuvent déclencher des actions qui ne sont plus appropriées aujourd’hui : relisez la liste avant de reprendre.",
  "Les anciennes exécutions retenues sans version ne sont jamais libérées.",
]
const WEBHOOK_RESUME_RISKS = [
  "Une source arrêtée reste arrêtée : la reprise ne la rouvre pas.",
  "Si un webhook arrive pendant votre lecture, cet aperçu devient périmé : il faudra le relire et confirmer à nouveau.",
]
const RESUME_STALE_RISK = "Si un nouvel événement arrive pendant votre lecture, cet aperçu devient périmé : il faudra le relire et confirmer à nouveau."

/** The time part of an instant as written, `11:00` or `09:05`; the date stays on the title. */
function hourOf(iso: string): string {
  const match = /T(\d{2}:\d{2})/.exec(iso)
  return match ? match[1] : iso
}
const PARALLEL_RISK = "Mode parallèle : les exécutions ne partent pas forcément dans leur ordre d’arrivée."
const ACK_LABEL: Record<PauseAction, string> = {
  pause: "J’ai compris que la pause n’arrête pas les exécutions déjà démarrées.",
  resume: "J’ai compris que la reprise peut lancer des appels et des coûts.",
}

const WARNING: Record<string, (n: number | null) => string> = {
  started_may_continue: (n) => n === null ? "Des exécutions déjà démarrées peuvent continuer ou être récupérées, et entraîner des coûts."
    : n === 1 ? "1 exécution déjà démarrée peut continuer ou être récupérée, et entraîner des coûts." : `${n} exécutions déjà démarrées peuvent continuer ou être récupérées, et entraîner des coûts.`,
  legacy_held_not_delivered: (n) => n === null ? "D’anciennes exécutions retenues sans version ne seront jamais libérées."
    : n === 1 ? "1 ancienne exécution retenue sans version ne sera jamais libérée." : `${n} anciennes exécutions retenues sans version ne seront jamais libérées.`,
  queued_runs: (n) => n === null ? "Des exécutions en file peuvent démarrer à la reprise, chacune sur sa version enregistrée."
    : n === 1 ? "1 exécution en file peut démarrer à la reprise, sur sa version enregistrée." : `${n} exécutions en file peuvent démarrer à la reprise, chacune sur sa version enregistrée.`,
  cancel_requested: (n) => `${n === null ? "Des exécutions ont" : n === 1 ? "1 exécution a" : `${n} exécutions ont`} une annulation demandée ; l’étape en cours peut encore finir.`,
  source_stopped: () => "La source webhook est arrêtée et le restera : aucun nouvel événement n’arrivera.",
  source_not_bound: () => "La source webhook n’est pas liée à la version active de ce workflow : aucun nouvel événement ne lui arrivera.",
  persona_unavailable: () => "Le persona du workflow est en pause ou absent : rien ne démarrera tant qu’il l’est.",
  runtime_checks_apply: () => "Les contrôles existants restent appliqués aux actions concernées. Les ressources et les droits peuvent changer.",
}
const BLOCKER: Record<string, (n: number | null, limit: number) => string> = {
  workflow_not_enabled: () => "Le workflow n’est pas actif.",
  no_active_version: () => "Le workflow n’a pas de version active.",
  version_drift: () => "Des exécutions attendent sur une autre version que la version active.",
  already_paused: () => "Le workflow est déjà en pause.",
  not_paused: () => "Le workflow n’est pas en pause.",
  persona_unavailable: () => "Le persona du workflow est en pause ou absent : remettez-le en route d’abord.",
  backlog_over_limit: (n, limit) => `${n === null ? "Trop d’exécutions" : `${n} exécutions`} non terminées, plus que la limite de ${limit} : l’action est refusée.`,
  revision_exhausted: () => "Ce contrôle ne peut plus changer d’état.",
}
const CLASS: Record<string, string> = { legacy_held: "Retenue sans version", queued: "En file", started: "Démarrée" }

/**
 * The workflow's pause control, for every workflow.
 * `sourceKey` changes when the page reads a different webhook source state (for example after the owner stops it):
 * the panel then reads its preview again instead of keeping a stale snapshot. No polling.
 */
export function WorkflowPause({ workflow, onSignedOut, sourceKey }: { workflow: WorkflowItem; onSignedOut: () => void; sourceKey?: string }) {
  const webhook = workflow.subscriptions.some((subscription) => subscription.kind === "webhook.wake" && subscription.version === 1)
  return <PausePanel id={workflow.id} webhook={webhook} onSignedOut={onSignedOut} sourceKey={sourceKey} />
}

type Notice = { kind: "stale" | "unknown" | "refused"; text: string }
type Applied = { paused: boolean; revision: string }

/** What a refused or unclear confirmation means to the owner: nothing is ever sent again. */
function noticeFor(e: unknown): Notice {
  const code = e instanceof EngineError ? e.code : null
  const status = e instanceof EngineError ? e.status : null
  if (e instanceof EngineError && e.unknown) return { kind: "unknown", text: "Réponse perdue ou illisible : on ne sait pas si l’action a été appliquée. Rien n’a été renvoyé ; relisez l’état avant de décider à nouveau." }
  if (status === 409) return { kind: "stale", text: `${code === "already_paused" ? "Le workflow est déjà en pause." : code === "not_paused" ? "Le workflow n’est plus en pause." : "L’état a changé depuis votre lecture (par exemple un nouvel événement)."} Rien n’a été modifié. Lisez l’aperçu à jour et confirmez à nouveau si vous le souhaitez.` }
  return { kind: "refused", text: `${status === 403 ? "Action refusée : cette session n’a pas le droit de la faire." : status === 404 ? "Ce workflow n’existe plus." : `Action refusée (${code ?? status ?? "réseau"}).`} Rien n’a été modifié.` }
}

/** Where the webhook source stands for this workflow, apart from the workflow's own pause. */
function sourceState(p: PausePreview): { key: string; text: string } {
  if (!p.source) return { key: "none", text: "Aucune source webhook n’est préparée : aucun événement n’arrive." }
  if (p.source.state === "stopped") return { key: "stopped", text: "Source webhook arrêtée : aucun nouvel événement n’est admis. Reprendre le workflow ne la rouvre pas." }
  if (!p.source.target_matches || !p.source.approved || p.warnings.some((w) => w.code === "source_not_bound"))
    return { key: "not_bound", text: "Source webhook non liée à la version active de ce workflow : aucun nouvel événement ne lui arrive." }
  // Configured active and bound does not prove events get in: the listener may be ineligible or the host down.
  return { key: "active", text: "Source webhook configurée active pour ce workflow. La réception effective dépend du service et de son état courant (voir « Source webhook »)." }
}

function PausePanel({ id, webhook, onSignedOut, sourceKey }: { id: string; webhook: boolean; onSignedOut: () => void; sourceKey?: string }) {
  const [read, setRead] = useState<Read>({ status: "loading" })
  const [note, setNote] = useState<{ kind: string; text: string } | null>(null)
  const [dialog, setDialog] = useState<PauseAction | null>(null)
  const [dialogNotice, setDialogNotice] = useState<Notice | null>(null)
  // One confirmation at a time for this workflow, whatever happens to the dialog: the lock lives in the panel and is
  // taken synchronously, so a second click, a reopened dialog or a forced close never sends a second POST.
  const sending = useRef(false)
  const [busy, setBusy] = useState(false)
  const dialogOpen = useRef(false)
  const alive = useRef(true)
  const reread = useRef<HTMLButtonElement>(null)
  const sequence = useRef(0)
  // Each owner gesture or confirmation outcome takes the next turn; a note is written only by the latest turn, so an
  // older success arriving late can never replace a newer warning (an unknown outcome above all).
  const noteTurn = useRef(0)
  const claimNote = () => ++noteTurn.current
  const reload = useCallback(async (quiet = false): Promise<PausePreview | null | undefined> => {
    const mine = ++sequence.current
    if (!quiet) setRead({ status: "loading" })
    try {
      const preview = await readState(id)
      if (mine === sequence.current) setRead(preview ? { status: "ready", preview } : { status: "missing" })
      return preview
    } catch (e) {
      if (mine !== sequence.current) return undefined
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return undefined }
      setRead({ status: "error", error: describe(e) })
      return undefined
    }
  }, [id, onSignedOut])
  useEffect(() => {
    alive.current = true
    void reload()
    return () => { sequence.current += 1; alive.current = false }
  }, [reload])
  const seenSource = useRef(sourceKey)
  useEffect(() => {
    const before = seenSource.current
    seenSource.current = sourceKey
    if (before === sourceKey || sending.current) return
    // Not quiet: until the new preview arrives the source state is unknown, never the old one presumed.
    void reload()
  }, [sourceKey, reload])

  const openDialog = (action: PauseAction) => {
    if (sending.current) return
    claimNote(); setNote(null); setDialogNotice(null)
    dialogOpen.current = true
    setDialog(action)
  }
  const closeDialog = () => {
    dialogOpen.current = false
    setDialog(null)
    setDialogNotice(null)
    if (!sending.current) void reload(true)
  }
  const submit = async (preview: PausePreview) => {
    if (sending.current) return
    sending.current = true
    claimNote()
    setBusy(true); setDialogNotice(null); setNote(null)
    let applied: Applied | null = null
    let failure: unknown = null
    try { applied = await confirmPause(id, preview) } catch (e) { failure = e }
    sending.current = false
    if (!alive.current) return
    setBusy(false)
    if (failure instanceof EngineError && failure.status === 401) { onSignedOut(); return }
    if (applied) {
      dialogOpen.current = false
      setDialog(null)
      const turn = claimNote()
      const after = await reload(true)
      if (!alive.current || turn !== noteTurn.current) return
      const words = applied.paused ? "Pause enregistrée" : "Reprise enregistrée"
      setNote(after === undefined
        ? { kind: "unread", text: `${words} (révision ${applied.revision}), mais l’état actuel n’a pas pu être relu. Relisez avant toute autre action.` }
        : { kind: "done", text: `${words} (révision ${applied.revision}).` })
      reread.current?.focus()
      return
    }
    const notice = noticeFor(failure)
    // The dialog, when still open, reads its preview again; otherwise the panel does and keeps the notice.
    // The panel keeps the notice whatever the dialog does next: a native close may come after this answer and would
    // otherwise take the only copy with it.
    claimNote()
    setNote(notice)
    if (dialogOpen.current) setDialogNotice(notice)
    else void reload(true)
  }

  const preview = read.status === "ready" ? read.preview : undefined
  const readable = preview && preview.unknown.length === 0
  const state = read.status === "ready" ? (readable ? (preview.control.paused ? "paused" : "active") : "unreadable") : read.status
  const source = preview && readable && webhook ? sourceState(preview) : undefined
  return (
    <section data-section="workflow-pause" data-pause-state={state} aria-label="Pause du workflow" aria-busy={busy} className="wf-pause">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="wf-cap !p-0">Pause du workflow</h2>
        {state === "paused" && <Pill tone="warn" icon={<PauseIcon aria-hidden />}>Workflow en pause</Pill>}
        {state === "active" && <Pill icon={<PlayIcon aria-hidden />}>Workflow pas en pause</Pill>}
      </div>
      {read.status === "loading" ? <p className="m-0 text-muted-foreground">Lecture de l’état de pause…</p>
        : read.status === "error" ? <>
          <p className="m-0 text-destructive">État de pause illisible : {read.error}. Aucune action n’est proposée.</p>
          {webhook && <p data-pause-source="unknown" className="m-0 text-warn">Source webhook : état inconnu tant que l’aperçu n’a pas pu être relu.</p>}
        </>
          : read.status === "missing" ? <p className="m-0 text-muted-foreground">Ce moteur ne connaît pas ce workflow : aucune pause possible.</p>
            : !readable ? <p data-pause-unreadable className="m-0 text-destructive">Le moteur signale une condition que cette page ne sait pas lire ({preview!.unknown.join(", ")}) : aucune action n’est proposée.</p>
              : <>
                <p className="m-0">{preview!.control.paused
                  ? (webhook
                    ? "Rien de ce qui attend ne démarre. Les webhooks admis pendant la pause sont gardés en file, au plus 100 exécutions non terminées ; au-delà, l’expéditeur reçoit un refus temporaire."
                    : "Rien de ce qui attend ne démarre. Les déclencheurs sont retenus pendant la pause.")
                  : "Les exécutions admises peuvent démarrer. Une pause garderait les nouvelles en file, sans arrêter ce qui a déjà démarré."}</p>
                {webhook && <p data-pause-source={source!.key} className={source!.key === "active" ? "m-0 text-muted-foreground" : "m-0 text-warn"}>{source!.text}</p>}
                <PauseCounts preview={preview!} />
                {preview!.blockers.length > 0 && <Notices preview={preview!} only="blockers" />}
              </>}
      <div className="flex flex-wrap gap-2">
        {preview && readable && confirmable(preview) && <Button size="sm" variant="outline" data-action={preview.action === "pause" ? "pause-open" : "resume-open"}
          disabled={busy} onClick={() => openDialog(preview.action)}>
          {preview.action === "pause" ? <><PauseIcon aria-hidden />Mettre en pause…</> : <><PlayIcon aria-hidden />Reprendre…</>}
        </Button>}
        <Button ref={reread} size="sm" variant="ghost" data-action="pause-reread" disabled={read.status === "loading" || busy} onClick={() => { claimNote(); setNote(null); void reload() }}>
          <ArrowClockwiseIcon aria-hidden />Relire
        </Button>
      </div>
      {busy && !dialog && <p data-pause-sending className="m-0 text-muted-foreground">Confirmation envoyée, réponse attendue…</p>}
      <p role="status" data-pause-notice={note?.kind} className="m-0 text-muted-foreground empty:hidden">{note?.text}</p>
      {dialog && <PauseDialog id={id} action={dialog} webhook={webhook} busy={busy} notice={dialogNotice} onSignedOut={onSignedOut} onConfirm={(p) => void submit(p)} onClose={closeDialog} />}
    </section>
  )
}

function PauseCounts({ preview: p }: { preview: PausePreview }) {
  const rows: [string, string, number][] = [
    ["total", "Non terminées", p.counts.total], ["queued", "En file", p.counts.queued], ["started", "Démarrées", p.counts.started],
    ["legacy_held", "Retenues sans version", p.counts.legacy_held], ["cancel_requested", "Annulation demandée", p.counts.cancel_requested],
  ]
  return <dl className="wf-pause-counts">
    {rows.map(([key, label, n]) => <div key={key} data-pause-count={key}><dt>{label}</dt><dd className="num">{String(n)}</dd></div>)}
  </dl>
}

function Notices({ preview: p, only }: { preview: PausePreview; only?: "blockers" }) {
  return <ul className="m-0 flex list-none flex-col gap-1.5 p-0">
    {p.blockers.map((b, i) => <li key={`b${i}`} data-pause-blocker={b.code} className="text-destructive">{BLOCKER[b.code]?.(b.runs, p.limit) ?? `Refus non reconnu (${b.code}) : aucune action possible.`}</li>)}
    {only !== "blockers" && p.warnings.map((w, i) => <li key={`w${i}`} data-pause-warning={w.code}>{WARNING[w.code]?.(w.runs) ?? `Avertissement non reconnu (${w.code}) : son risque ne peut pas être décrit, aucune confirmation possible.`}</li>)}
  </ul>
}

function PauseDialog({ id, action, webhook, busy, notice, onSignedOut, onConfirm, onClose }: {
  id: string; action: PauseAction; webhook: boolean; busy: boolean; notice: Notice | null; onSignedOut: () => void; onConfirm: (preview: PausePreview) => void; onClose: () => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const title = useId()
  const [read, setRead] = useState<Read>({ status: "loading" })
  const [acknowledged, setAcknowledged] = useState(false)
  const fresh = useRef(0)
  const reread = useCallback(async () => {
    const mine = ++fresh.current
    setAcknowledged(false)
    setRead({ status: "loading" })
    try {
      const preview = await getPausePreview(id, action)
      if (mine === fresh.current) setRead(preview ? { status: "ready", preview } : { status: "missing" })
    } catch (e) {
      if (mine !== fresh.current) return
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setRead({ status: "error", error: describe(e) })
    }
  }, [id, action, onSignedOut])
  const latest = useRef(reread)
  latest.current = reread
  // Read on open, and again after every refused or unclear confirmation; never while one is being sent.
  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal()
    cancel.current?.focus()
    void latest.current()
    return () => { fresh.current += 1 }
  }, [])
  useEffect(() => { if (notice) void latest.current() }, [notice])

  const preview = read.status === "ready" ? read.preview : undefined
  const ready = !!preview && confirmable(preview)
  const verb = action === "pause" ? "Mettre en pause" : "Reprendre"
  return (
    <dialog ref={dialog} data-section="workflow-pause-dialog" data-pause-action={action} aria-labelledby={title} aria-busy={read.status === "loading" || busy}
      onCancel={(e) => { if (busy) e.preventDefault() }} onClose={onClose} className="wf-pause-dialog">
      <div className="flex min-w-0 flex-col gap-3.5">
        <h1 id={title} className="m-0 font-heading text-xl font-semibold tracking-tight [overflow-wrap:anywhere]">{verb} « {id} » ?</h1>
        <section aria-label="Ce qu’il faut savoir avant de confirmer">
          <ul data-pause-risks className="m-0 flex list-disc flex-col gap-1.5 pl-5 text-sm">
            {action === "pause" ? <>
              {PAUSE_RISKS.map((risk) => <li key={risk}>{risk}</li>)}
              {preview?.sentences.map((sentence) => <li key={sentence} data-pause-sentence>{sentence}</li>)}
              {webhook && WEBHOOK_PAUSE_RISKS.map((risk) => <li key={risk}>{risk}</li>)}
            </> : <>
              {RESUME_RISKS.map((risk) => <li key={risk}>{risk}</li>)}
              {webhook ? WEBHOOK_RESUME_RISKS.map((risk) => <li key={risk}>{risk}</li>) : <li>{RESUME_STALE_RISK}</li>}
              {preview?.workflow.mode === "parallel" && <li>{PARALLEL_RISK}</li>}
            </>}
          </ul>
        </section>
        {notice && <p role="alert" data-pause-notice={notice.kind} className="m-0 rounded-lg border border-warn/40 bg-warn/8 px-3 py-2 text-sm">{notice.text}</p>}
        {busy && <p role="status" data-pause-sending className="m-0 text-sm text-muted-foreground">Confirmation envoyée, réponse attendue. Cette fenêtre reste ouverte jusqu’à la réponse.</p>}
        {read.status === "loading" ? <p role="status" className="m-0 text-sm text-muted-foreground">Lecture de l’aperçu à jour…</p>
          : read.status === "error" ? <p className="m-0 text-sm text-destructive">Aperçu illisible : {read.error}. L’état n’a pas pu être relu ; aucune confirmation n’est possible.</p>
            : read.status === "missing" ? <p className="m-0 text-sm text-destructive">Ce workflow n’existe plus.</p>
              : <PreviewBody preview={preview!} />}
        {ready && <label className="flex items-start gap-2 text-sm font-medium">
          <input type="checkbox" data-action="pause-acknowledge" checked={acknowledged} disabled={busy} onChange={(e) => setAcknowledged(e.target.checked)} className="mt-0.5 size-4 shrink-0 accent-primary" />
          <span>{ACK_LABEL[action]}</span>
        </label>}
        <div className="flex flex-wrap justify-end gap-2 border-t pt-3">
          <Button ref={cancel} autoFocus type="button" variant="ghost" className="min-h-11 sm:min-h-8" data-action="pause-cancel" disabled={busy} onClick={() => { if (!busy) dialog.current?.close() }}>
            Annuler
          </Button>
          {read.status !== "ready" || !ready ? <Button type="button" variant="outline" className="min-h-11 sm:min-h-8" data-action="pause-dialog-reread"
            disabled={read.status === "loading" || busy} onClick={() => void reread()}><ArrowClockwiseIcon aria-hidden />Relire</Button>
            : <Button type="button" className="min-h-11 sm:min-h-8" data-action="pause-confirm" disabled={!acknowledged || busy}
              onClick={() => { if (acknowledged && !busy) onConfirm(preview!) }}>
              {busy ? "Envoi…" : verb}
            </Button>}
        </div>
      </div>
    </dialog>
  )
}

function PreviewBody({ preview: p }: { preview: PausePreview }) {
  const queued = p.runs.filter((run) => run.class === "queued")
  return <div className="flex min-w-0 flex-col gap-3 text-sm">
    {p.source && <p className="m-0 text-muted-foreground">Source webhook : {p.source.state === "active" ? "active" : "arrêtée (elle le restera)"}.</p>}
    <PauseCounts preview={p} />
    <Notices preview={p} />
    {p.action === "resume" && (queued.length > 0 || p.clock_once !== null || p.cron_occurrences.length > 0) && <section data-pause-starting aria-label="Ce qui va démarrer à la reprise">
      <p className="m-0 mb-1 font-semibold">Ce qui va démarrer</p>
      <ul className="m-0 flex list-none flex-col gap-1 p-0">
        {queued.map((run) => <li key={`queued-${run.id}`} data-pause-start-queued={run.id}>exécution en file : <code className="font-mono">{run.id}</code></li>)}
        {p.clock_once !== null && <li data-pause-clock-once><time dateTime={p.clock_once} title={p.clock_once}>échéance ponctuelle de {hourOf(p.clock_once)}</time></li>}
        {p.cron_occurrences.length > 0 && <li data-pause-cron-occurrences>{`${p.cron_occurrences.length} ${p.cron_occurrences.length === 1 ? "échéance" : "échéances"} du cron : `}{p.cron_occurrences.map((iso, i) => <span key={iso}>{i > 0 && ", "}<time dateTime={iso} title={iso}>{hourOf(iso)}</time></span>)}</li>}
      </ul>
    </section>}
    {p.complete ? p.runs.length > 0 && <div>
      <p className="m-0 mb-1 font-semibold">Exécutions non terminées ({String(p.runs.length)}, liste complète)</p>
      <ol data-pause-runs className="wf-pause-runs">
        {p.runs.map((r) => <li key={r.id} data-pause-run-id={r.id} data-pause-run-class={r.class}>
          <code className="font-mono">{r.id}</code>
          <span>{CLASS[r.class]}</span>
          <span>{r.version === null ? "sans version" : <>version <span className="font-mono">{r.version}</span></>}</span>
          {r.cancel_requested && <span className="text-warn">annulation demandée</span>}
        </li>)}
      </ol>
    </div> : <p data-pause-incomplete className="m-0 rounded-lg bg-muted px-3 py-2">
      {String(p.counts.total)} exécutions non terminées, plus que la limite de {String(p.limit)} : la liste n’est pas affichée et aucune confirmation n’est possible.
    </p>}
  </div>
}
