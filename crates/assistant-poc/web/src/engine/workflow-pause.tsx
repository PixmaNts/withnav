import { useCallback, useEffect, useId, useRef, useState } from "react"
import { ArrowClockwiseIcon, PauseIcon, PlayIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Pill } from "../ui"
import { EngineError, type WorkflowItem } from "./api"
import { confirmable, confirmPause, getPausePreview, pauseEligibility, type PauseAction, type PausePreview } from "./workflow-pause-api"

type Read = { status: "loading" } | { status: "ready"; preview: PausePreview } | { status: "missing" } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** The state the workflow is in: the resume preview when paused, else the pause preview. */
async function readState(id: string): Promise<PausePreview | null> {
  const pause = await getPausePreview(id, "pause")
  if (!pause || !pause.control.paused) return pause
  return getPausePreview(id, "resume")
}

/** What each action does, said before the owner can confirm it, whatever the preview holds. */
const RISKS: Record<PauseAction, string[]> = {
  pause: [
    "La pause n’arrête pas les exécutions déjà démarrées : elles continuent et peuvent encore appeler des outils ou le modèle, et coûter.",
    "Les nouveaux webhooks sont gardés en file, au plus 100 exécutions non terminées (en file, retenues, en cours ou en attente). Au-delà, l’expéditeur reçoit un refus temporaire.",
    "La source webhook n’est ni arrêtée ni supprimée.",
  ],
  resume: [
    "Les exécutions en file vont démarrer : elles peuvent appeler des outils et le modèle, avec leurs coûts.",
    "Les droits, les outils et le modèle ont pu changer depuis l’arrivée des événements ; ils sont vérifiés au démarrage de chaque exécution.",
    "Les anciennes exécutions retenues sans version ne sont jamais libérées.",
    "Une source arrêtée reste arrêtée : la reprise ne la rouvre pas.",
    "Si un webhook arrive pendant votre lecture, cet aperçu devient périmé : il faudra le relire et confirmer à nouveau.",
  ],
}
const PARALLEL_RISK = "Mode parallèle : les exécutions ne partent pas forcément dans leur ordre d’arrivée."
const ACK_LABEL: Record<PauseAction, string> = {
  pause: "J’ai compris que la pause n’arrête pas les exécutions déjà démarrées.",
  resume: "J’ai compris que la reprise peut lancer des appels et des coûts.",
}

const WARNING: Record<string, (n: number | null) => string> = {
  started_may_continue: (n) => n === null ? "Des exécutions déjà démarrées continueront et pourront encore coûter."
    : n === 1 ? "1 exécution déjà démarrée continuera et pourra encore coûter." : `${n} exécutions déjà démarrées continueront et pourront encore coûter.`,
  legacy_held_not_delivered: (n) => n === null ? "D’anciennes exécutions retenues sans version ne seront jamais libérées."
    : n === 1 ? "1 ancienne exécution retenue sans version ne sera jamais libérée." : `${n} anciennes exécutions retenues sans version ne seront jamais libérées.`,
  queued_runs: (n) => n === null ? "Des exécutions en file démarreront à la reprise, chacune sur sa version enregistrée."
    : n === 1 ? "1 exécution en file démarrera à la reprise, sur sa version enregistrée." : `${n} exécutions en file démarreront à la reprise, chacune sur sa version enregistrée.`,
  cancel_requested: (n) => `${n === null ? "Des exécutions ont" : n === 1 ? "1 exécution a" : `${n} exécutions ont`} une annulation demandée ; l’étape en cours peut encore finir.`,
  source_stopped: () => "La source webhook est arrêtée et le restera : aucun nouvel événement n’arrivera.",
  source_not_bound: () => "La source webhook n’est pas liée à la version active de ce workflow : aucun nouvel événement ne lui arrivera.",
  persona_unavailable: () => "Le persona du workflow est en pause ou absent : rien ne démarrera tant qu’il l’est.",
  runtime_checks_apply: () => "Les droits, les outils et le modèle sont vérifiés au moment de l’exécution, pas maintenant.",
}
const BLOCKER: Record<string, (n: number | null, limit: number) => string> = {
  workflow_not_enabled: () => "Le workflow n’est pas actif.",
  no_active_version: () => "Le workflow n’a pas de version active.",
  not_webhook_only: () => "Le workflow n’est pas déclenché par la seule source webhook.",
  version_drift: () => "Des exécutions attendent sur une autre version que la version active.",
  mixed_origin: () => "Des exécutions non terminées ne viennent pas de la source webhook.",
  already_paused: () => "Le workflow est déjà en pause.",
  not_paused: () => "Le workflow n’est pas en pause.",
  persona_unavailable: () => "Le persona du workflow est en pause ou absent : remettez-le en route d’abord.",
  backlog_over_limit: (n, limit) => `${n === null ? "Trop d’exécutions" : `${n} exécutions`} non terminées, plus que la limite de ${limit} : l’action est refusée.`,
  revision_exhausted: () => "Ce contrôle ne peut plus changer d’état.",
}
const CLASS: Record<string, string> = { legacy_held: "Retenue sans version", queued: "En file", started: "Démarrée" }

/** The workflow's pause control, for a workflow woken by the webhook source alone; nothing for any other trigger. */
export function WorkflowPause({ workflow, onSignedOut }: { workflow: WorkflowItem; onSignedOut: () => void }) {
  const eligibility = pauseEligibility(workflow)
  if (eligibility === "none") return null
  if (eligibility === "mixed") return <section data-section="workflow-pause" data-pause-state="unavailable" aria-label="Pause des webhooks" className="wf-pause">
    <h2 className="wf-cap !p-0">Pause des webhooks</h2>
    <p className="m-0 text-muted-foreground">Indisponible : ce workflow a d’autres déclencheurs que la source webhook.</p>
  </section>
  return <PausePanel id={workflow.id} onSignedOut={onSignedOut} />
}

function PausePanel({ id, onSignedOut }: { id: string; onSignedOut: () => void }) {
  const [read, setRead] = useState<Read>({ status: "loading" })
  const [note, setNote] = useState<{ kind: string; text: string } | null>(null)
  const [dialog, setDialog] = useState<PauseAction | null>(null)
  const sequence = useRef(0)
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
    void reload()
    return () => { sequence.current += 1 }
  }, [reload])

  const preview = read.status === "ready" ? read.preview : undefined
  const readable = preview && preview.unknown.length === 0
  const state = read.status === "ready" ? (readable ? (preview.control.paused ? "paused" : "active") : "unreadable") : read.status
  const closed = async (outcome: { kind: "done"; paused: boolean; revision: string } | null) => {
    setDialog(null)
    if (!outcome) { void reload(true); return }
    const after = await reload(true)
    const words = outcome.paused ? "Pause enregistrée" : "Reprise enregistrée"
    setNote(after === undefined
      ? { kind: "unread", text: `${words} (révision ${outcome.revision}), mais l’état actuel n’a pas pu être relu. Relisez avant toute autre action.` }
      : { kind: "done", text: `${words} (révision ${outcome.revision}).` })
  }
  return (
    <section data-section="workflow-pause" data-pause-state={state} aria-label="Pause des webhooks" className="wf-pause">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="wf-cap !p-0">Pause des webhooks</h2>
        {state === "paused" && <Pill tone="warn" icon={<PauseIcon aria-hidden />}>En pause</Pill>}
        {state === "active" && <Pill tone="ok" icon={<PlayIcon aria-hidden />}>Réception active</Pill>}
      </div>
      {read.status === "loading" ? <p className="m-0 text-muted-foreground">Lecture de l’état de pause…</p>
        : read.status === "error" ? <p className="m-0 text-destructive">État de pause illisible : {read.error}. Aucune action n’est proposée.</p>
          : read.status === "missing" ? <p className="m-0 text-muted-foreground">Ce moteur ne connaît pas ce workflow : aucune pause possible.</p>
            : !readable ? <p data-pause-unreadable className="m-0 text-destructive">Le moteur signale une condition que cette page ne sait pas lire ({preview!.unknown.join(", ")}) : aucune action n’est proposée.</p>
              : <>
                <p className="m-0">{preview!.control.paused
                  ? "Les nouveaux webhooks sont gardés en file, au plus 100 exécutions non terminées ; au-delà, l’expéditeur reçoit un refus temporaire. Rien de ce qui attend ne démarre."
                  : "Les webhooks admis démarrent normalement. Une pause les garderait en file sans arrêter ce qui a déjà démarré."}</p>
                <PauseCounts preview={preview!} />
                {preview!.blockers.length > 0 && <Notices preview={preview!} only="blockers" />}
              </>}
      <div className="flex flex-wrap gap-2">
        {preview && readable && confirmable(preview) && <Button size="sm" variant="outline" data-action={preview.action === "pause" ? "pause-open" : "resume-open"}
          onClick={() => { setNote(null); setDialog(preview.action) }}>
          {preview.action === "pause" ? <><PauseIcon aria-hidden />Mettre en pause…</> : <><PlayIcon aria-hidden />Reprendre…</>}
        </Button>}
        <Button size="sm" variant="ghost" data-action="pause-reread" disabled={read.status === "loading"} onClick={() => { setNote(null); void reload() }}>
          <ArrowClockwiseIcon aria-hidden />Relire
        </Button>
      </div>
      <p role="status" data-pause-notice={note?.kind} className="m-0 text-muted-foreground empty:hidden">{note?.text}</p>
      {dialog && <PauseDialog id={id} action={dialog} onSignedOut={onSignedOut} onClose={(outcome) => void closed(outcome)} />}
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

type Notice = { kind: "stale" | "unknown" | "refused" | "unread"; text: string }

function PauseDialog({ id, action, onSignedOut, onClose }: {
  id: string; action: PauseAction; onSignedOut: () => void; onClose: (outcome: { kind: "done"; paused: boolean; revision: string } | null) => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const outcome = useRef<{ kind: "done"; paused: boolean; revision: string } | null>(null)
  const title = useId()
  const [read, setRead] = useState<Read>({ status: "loading" })
  const [acknowledged, setAcknowledged] = useState(false)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState<Notice | null>(null)
  const fresh = useRef(0)
  const reread = useCallback(async () => {
    const mine = ++fresh.current
    setAcknowledged(false)
    setRead({ status: "loading" })
    try {
      const preview = await getPausePreview(id, action)
      if (mine === fresh.current) setRead(preview ? { status: "ready", preview } : { status: "missing" })
      return true
    } catch (e) {
      if (mine !== fresh.current) return false
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return false }
      setRead({ status: "error", error: describe(e) })
      return false
    }
  }, [id, action, onSignedOut])
  useEffect(() => {
    if (!dialog.current?.open) dialog.current?.showModal()
    cancel.current?.focus()
    void reread()
    return () => { fresh.current += 1 }
  }, [reread])

  const preview = read.status === "ready" ? read.preview : undefined
  const ready = !!preview && confirmable(preview)
  const confirm = async () => {
    if (!preview || !ready || !acknowledged || busy) return
    setBusy(true); setNotice(null)
    try {
      const applied = await confirmPause(id, preview)
      outcome.current = { kind: "done", ...applied }
      dialog.current?.close()
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      const code = e instanceof EngineError ? e.code : null
      const status = e instanceof EngineError ? e.status : null
      // Nothing is sent again: the owner reads what the engine says now, then decides again.
      const reloaded = await reread()
      const unread = reloaded ? "" : " L’état n’a pas pu être relu : relisez avant toute autre action."
      setNotice(e instanceof EngineError && e.unknown
        ? { kind: "unknown", text: `Réponse perdue ou illisible : on ne sait pas si l’action a été appliquée. Rien n’a été renvoyé ; l’aperçu ci-dessous est l’état relu.${unread}` }
        : status === 409 ? { kind: "stale", text: `${code === "already_paused" ? "Le workflow est déjà en pause." : code === "not_paused" ? "Le workflow n’est plus en pause." : "L’état a changé depuis votre lecture (par exemple un nouveau webhook)."} Rien n’a été modifié. Lisez l’aperçu à jour et confirmez à nouveau si vous le souhaitez.${unread}` }
          : { kind: "refused", text: `${status === 403 ? "Action refusée : cette session n’a pas le droit de la faire." : status === 404 ? "Ce workflow n’existe plus." : `Action refusée (${code ?? status ?? "réseau"}).`} Rien n’a été modifié.${unread}` })
    } finally { setBusy(false) }
  }
  const verb = action === "pause" ? "Mettre en pause" : "Reprendre"
  return (
    <dialog ref={dialog} data-section="workflow-pause-dialog" data-pause-action={action} aria-labelledby={title} aria-busy={read.status === "loading" || busy}
      onClose={() => onClose(outcome.current)} className="wf-pause-dialog">
      <div className="flex min-w-0 flex-col gap-3.5">
        <h1 id={title} className="m-0 font-heading text-xl font-semibold tracking-tight [overflow-wrap:anywhere]">{verb} « {id} » ?</h1>
        <section aria-label="Ce qu’il faut savoir avant de confirmer">
          <ul data-pause-risks className="m-0 flex list-disc flex-col gap-1.5 pl-5 text-sm">
            {RISKS[action].map((risk) => <li key={risk}>{risk}</li>)}
            {action === "resume" && preview?.workflow.mode === "parallel" && <li>{PARALLEL_RISK}</li>}
          </ul>
        </section>
        {notice && <p role="alert" data-pause-notice={notice.kind} className="m-0 rounded-lg border border-warn/40 bg-warn/8 px-3 py-2 text-sm">{notice.text}</p>}
        {read.status === "loading" ? <p role="status" className="m-0 text-sm text-muted-foreground">Lecture de l’aperçu à jour…</p>
          : read.status === "error" ? <p className="m-0 text-sm text-destructive">Aperçu illisible : {read.error}. Aucune confirmation n’est possible.</p>
            : read.status === "missing" ? <p className="m-0 text-sm text-destructive">Ce workflow n’existe plus.</p>
              : <PreviewBody preview={preview!} />}
        {ready && <label className="flex items-start gap-2 text-sm font-medium">
          <input type="checkbox" data-action="pause-acknowledge" checked={acknowledged} disabled={busy} onChange={(e) => setAcknowledged(e.target.checked)} className="mt-0.5 size-4 shrink-0 accent-primary" />
          <span>{ACK_LABEL[action]}</span>
        </label>}
        <div className="flex flex-wrap justify-end gap-2 border-t pt-3">
          <Button ref={cancel} autoFocus type="button" variant="ghost" className="min-h-11 sm:min-h-8" data-action="pause-cancel" onClick={() => dialog.current?.close()}>
            {outcome.current ? "Fermer" : "Annuler"}
          </Button>
          {read.status !== "ready" || !ready ? <Button type="button" variant="outline" className="min-h-11 sm:min-h-8" data-action="pause-dialog-reread"
            disabled={read.status === "loading" || busy} onClick={() => { setNotice(null); void reread() }}><ArrowClockwiseIcon aria-hidden />Relire</Button>
            : <Button type="button" className="min-h-11 sm:min-h-8" data-action="pause-confirm" disabled={!acknowledged || busy} onClick={() => void confirm()}>
              {busy ? "Envoi…" : verb}
            </Button>}
        </div>
      </div>
    </dialog>
  )
}

function PreviewBody({ preview: p }: { preview: PausePreview }) {
  return <div className="flex min-w-0 flex-col gap-3 text-sm">
    {p.source && <p className="m-0 text-muted-foreground">Source webhook : {p.source.state === "active" ? "active" : "arrêtée (elle le restera)"}.</p>}
    <PauseCounts preview={p} />
    <Notices preview={p} />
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
