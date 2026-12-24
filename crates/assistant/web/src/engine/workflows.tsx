import { ownerZone } from "./owner-zone"
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react"
import { ArrowClockwiseIcon, ArrowRightIcon, CaretRightIcon, ChatCircleIcon, CheckSquareIcon, ClockIcon, CloudSlashIcon, FlowArrowIcon, LightningIcon, MinusIcon, PlusIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { useHashArg } from "../app"
import { Facts, Loading, Observed, Pill } from "../ui"
import { EngineError, INVOICE_KIND, extensionOf, getRun, getWorkflow, getWorkflowDefinition, getWebhookStatus, stopWebhook, listWorkflows, listSources, stopSource, recentRuns, submitDemoInvoice, toolCall, agentAsk, transformAsk, seenStep, stepFailureWords, failureDetail, reasonOf, type EngineCard, type EngineSource, type GraphNode, type InvoiceResult, type RunDetail, type RunItem, type WebhookStatus, type WorkflowDefinition, type WorkflowDetail, type WorkflowItem } from "./api"
import { kindOf, nodeDescription, neededRule, nodeRunStatus, nodeTitle, PersonaMark, TOOL_EFFECT, WorkflowCanvas } from "./workflow-canvas"
import { textCall } from "./workflow-tool-text"
import { RunNow } from "./run-now"
import { AgentAskFacts, CLOCK_LIMITS, CRON_CATCH_UP, CRON_LIMITS, McpCallFacts, OWNER_DONE_LIMITS, FETCH_LIMITS, FETCH_RULES, NATIVE_LIMITS, OwnerDoneTask, EXTENSION_LIMITS, TOOL_LIMITS, TextCallFacts, TRANSFORM_LIMITS, TransformAskFacts, agentLimits } from "./cards"
import { loopLimits } from "./loop-words"
import { CreationFacts, FIND_TASKS_ROUTES, FindFacts, SettingJson } from "./task-step-facts"
import { RunCancel, RunEnd } from "./run-cancel"
import { ErasedNotice, ErasedPill } from "./runs"
import { branchWords, definitionPlaces, definitionSteps, layoutGraph, objectValue, branchInto, portsOf, runTrace, takenBranch, recordedDecision, decisionUsageWords, type ObjectValue, type Place, type Point, type RunTrace, type WorkflowGraph } from "./workflow-graph"
import { usePersonaIds } from "./persona-names"
import { positionKey, readPositions, writePositions } from "./workflow-positions"
import { WorkflowPause } from "./workflow-pause"
import { WorkflowRetire } from "./workflow-retire"
import { FoldSummary } from "./admin/parts"
import { WorkflowVersions } from "./workflow-versions"
import "./workflows.css"

type Load<T> = { status: "loading" } | { status: "ready"; data: T } | { status: "error"; error: string }

const describe = (e: unknown) => reasonOf(e)

/** A workflow's history opens this many newest runs, read as one page. */
const HISTORY_RUNS = 20

/** Read `load` once, and again on `read`; a 401 means this browser is no longer paired. */
function useRead<T>(load: () => Promise<T>, onSignedOut: () => void) {
  const [state, setState] = useState<Load<T>>({ status: "loading" })
  const request = useRef(0)
  // `quiet` keeps what is shown until the new read arrives.
  const read = useCallback(async (quiet = false) => {
    const sequence = ++request.current
    if (!quiet) setState({ status: "loading" })
    try {
      const data = await load()
      if (sequence === request.current) setState({ status: "ready", data })
    } catch (e) {
      if (sequence !== request.current) return
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setState({ status: "error", error: describe(e) })
    }
  }, [load, onSignedOut])
  useEffect(() => {
    void read()
    return () => { request.current += 1 }
  }, [read])
  return [state, read] as const
}

function Failed({ error, retry }: { error: string; retry: () => void }) {
  return (
    <div role="alert" className="flex flex-col items-start gap-3 rounded-xl border border-destructive/50 bg-destructive/6 p-5">
      <CloudSlashIcon aria-hidden className="size-6 text-destructive" />
      <p className="m-0 [overflow-wrap:anywhere]">Lecture du moteur échouée : {error}. Rien n’est affiché plutôt que des données inventées.</p>
      <Button onClick={retry}><ArrowClockwiseIcon aria-hidden />Réessayer</Button>
    </div>
  )
}

export function EngineWorkflows({ onSignedOut, cards }: { onSignedOut: () => void; cards: EngineCard[] }) {
  const id = useHashArg()
  const [load, retry] = useRead(listWorkflows, onSignedOut)
  usePersonaIds(onSignedOut) // the personas' displayed names
  const [webhook, readWebhook] = useRead(getWebhookStatus, onSignedOut)
  const [sources, readSources] = useRead(listSources, onSignedOut)
  const all = load.status === "ready" ? load.data : []
  const selected = id || (all.find((w) => w.state === "enabled") ?? all.find((w) => w.state !== "disabled") ?? all[0])?.id
  // Bumped once the owner's stop of the source has answered, whatever the status re-read then says (it may fail): the
  // pause panel reads its own preview again rather than keep showing the source as it was. No polling.
  const [sourceTurn, setSourceTurn] = useState(0)
  const sourceKey = String(sourceTurn)
  const container = useRef<HTMLDivElement>(null)
  const [wide, setWide] = useState(true)
  useLayoutEffect(() => {
    const el = container.current
    if (!el) return
    const resize = () => setWide(getComputedStyle(el).getPropertyValue("--wf-wide").trim() === "1")
    resize()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(resize)
    observer.observe(el)
    return () => observer.disconnect()
  }, [])
  return (
    <div className="wf-shell" data-screen="workflows">
      <div ref={container} className="wf-layout">
        <div className="wf-rail">
          <WebhookSourceStatus load={webhook} retry={() => void readWebhook()} onSignedOut={onSignedOut} onStopAnswered={() => setSourceTurn((n) => n + 1)} />
          <HttpSources load={sources} retry={() => void readSources()} onSignedOut={onSignedOut} onStopAnswered={() => setSourceTurn((n) => n + 1)} />
          {wide ? <WorkflowList load={load} retry={retry} cards={cards} selected={selected} /> : <details className="wf-roster-narrow" open={!selected}>
            <summary>Workflows{all.length > 0 && <span className="ml-2 num text-muted-foreground">{all.length}</span>}</summary>
            <WorkflowList load={load} retry={retry} cards={cards} selected={selected} onNavigate={(e) => { e.currentTarget.closest("details")?.removeAttribute("open") }} />
          </details>}
        </div>
        {selected ? <WorkflowPage key={selected} id={selected} wide={wide} onSignedOut={onSignedOut} sourceKey={sourceKey}
          onChanged={() => { void retry(true); void readWebhook(true); setSourceTurn((n) => n + 1) }} /> : (
          <section className="wf-empty">
            <h1 className="font-heading text-title font-semibold">Workflows</h1>
            {load.status === "loading" ? <Loading rows={2} label="Lecture des workflows" />
              : load.status === "error" ? <Failed error={load.error} retry={() => void retry()} />
                : <Empty className="border bg-card">
                  <EmptyHeader><EmptyMedia variant="icon"><FlowArrowIcon /></EmptyMedia><EmptyTitle>Aucun workflow</EmptyTitle>
                    <EmptyDescription>Demandez-en un au Coordinateur : il vous le proposera comme une carte à approuver.</EmptyDescription>
                  </EmptyHeader>
                </Empty>}
          </section>
        )}
      </div>
    </div>
  )
}

const WEBHOOK_STATE: Record<string, string> = {
  unprovisioned: "Aucune source préparée. Les événements webhook ne sont pas reçus.",
  stopped: "Source arrêtée. Aucun nouvel événement ne sera admis.",
  awaiting_approval: "Source préparée ; le workflow associé n’a pas encore été approuvé.",
  listener_ineligible: "Workflow approuvé, mais l’adresse d’écoute ne permet pas de recevoir ces événements.",
  accepting: "La source accepte les événements.",
  workflow_retired: "Le workflow associé est retiré : les événements sont refusés, comme pour une source arrêtée.",
}

/** `retry` reads the status afresh, not quietly: after a stop answers, the old status is void until the new one arrives. */
function WebhookSourceStatus({ load, retry, onSignedOut, onStopAnswered }: { load: Load<WebhookStatus>; retry: () => void; onSignedOut: () => void; onStopAnswered: () => void }) {
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState("")
  const source = load.status === "ready" ? load.data.webhook : undefined
  const stop = async () => {
    if (!source || !window.confirm("Arrêter cette source webhook ? Les exécutions déjà admises pourront se terminer.")) return
    setBusy(true); setNote("")
    try { await stopWebhook(source.generation); setNote("Source arrêtée."); retry(); onStopAnswered() }
    catch (error) {
      if (error instanceof EngineError && error.status === 401) { onSignedOut(); return }
      setNote(`Arrêt non confirmé : ${describe(error)}. Relisez le statut avant de réessayer.`)
      retry(); onStopAnswered()
    } finally { setBusy(false) }
  }
  return <section data-section="webhook-source" aria-label="Source webhook" className="mx-2 mb-3 flex flex-col gap-2 rounded-xl border bg-card p-3">
    <h2 className="m-0 text-meta font-semibold">Source webhook</h2>
    {load.status === "loading" ? <p className="m-0 text-meta text-muted-foreground">Lecture du statut…</p>
      : load.status === "error" ? <p className="m-0 text-meta text-destructive">Statut indisponible : {load.error}.</p>
        : <>
          <p data-webhook-status={load.data.status} className="m-0 text-meta">{WEBHOOK_STATE[load.data.status] ?? "État de la source inconnu."}</p>
          {source && <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">Source <code className="font-mono">{source.source}</code> · génération <code className="font-mono">{source.generation}</code> · workflow <code className="font-mono">{source.workflow}</code>.</p>}
          {load.data.status === "listener_ineligible" && <p className="m-0 text-meta text-muted-foreground">Le serveur doit écouter en boucle locale, sans origine publique.</p>}
        </>}
    {source && load.status === "ready" && <Button size="sm" variant="outline" data-action="webhook-stop" disabled={!load.data.accepting || busy} onClick={() => void stop()}>{busy ? "Arrêt…" : "Arrêter la source"}</Button>}
    <p role="status" className="m-0 text-meta text-muted-foreground">{note}</p>
  </section>
}

const SOURCE_STATE_FR: Record<string, string> = { active: "Active", stopped: "Arrêtée" }

function whenFr(iso: string): string {
  const date = new Date(iso)
  return Number.isNaN(date.getTime()) ? iso : date.toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "short", timeStyle: "short" })
}

/** One health line: what the last run proved, with the fixed reason and the last success time. */
function sourceHealth(source: EngineSource) {
  const success = source.last_success ? <> · dernière réussite <time data-source-last-success dateTime={source.last_success}>{whenFr(source.last_success)}</time></> : null
  const failure = source.last_error_at ? <> · dernier échec : <time data-source-last-error-at dateTime={source.last_error_at}>{whenFr(source.last_error_at)}</time></> : null
  if (source.health === "checked") return <>Vérifiée{success}</>
  if (source.health === "could_not_check") return <>Vérification impossible{source.last_error ? ` : ${source.last_error}` : ""}{failure}{success}</>
  return <>Inconnue{success}</>
}

/** The approved HTTP input sources: state, health with its time and reason, and the owner's stop. */
function HttpSources({ load, retry, onSignedOut, onStopAnswered }: { load: Load<EngineSource[]>; retry: () => void; onSignedOut: () => void; onStopAnswered: () => void }) {
  const [busy, setBusy] = useState<string | null>(null)
  const [note, setNote] = useState("")
  const stop = async (source: EngineSource) => {
    if (!window.confirm(`Arrêter la source ${source.id} ? Les occurrences à venir ne seront plus interrogées. Les exécutions déjà admises peuvent se terminer.`)) return
    setBusy(source.id); setNote("")
    try { await stopSource(source.id, source.generation); setNote(`Source ${source.id} arrêtée.`); retry(); onStopAnswered() }
    catch (error) {
      if (error instanceof EngineError && error.status === 401) { onSignedOut(); return }
      if (error instanceof EngineError && error.code === "generation_changed") {
        setNote(`La source ${source.id} a changé de génération depuis la lecture : liste rechargée, vérifiez avant de réessayer.`)
      } else {
        setNote(`Arrêt non confirmé : ${describe(error)}. Liste relue avant de réessayer.`)
      }
      retry(); onStopAnswered()
    } finally { setBusy(null) }
  }
  return <section data-section="http-sources" aria-label="Sources HTTP" className="mx-2 mb-3 flex flex-col gap-2 rounded-xl border bg-card p-3">
    <h2 className="m-0 text-meta font-semibold">Sources HTTP</h2>
    {load.status === "loading" ? <p className="m-0 text-meta text-muted-foreground">Lecture des sources…</p>
      : load.status === "error" ? <p data-sources-error className="m-0 text-meta text-destructive">Sources indisponibles : {load.error}.</p>
        : load.data.length === 0 ? <p className="m-0 text-meta text-muted-foreground">Aucune source HTTP approuvée.</p>
          : <ul className="m-0 flex list-none flex-col gap-2 p-0">{load.data.map((source) => (
            <li key={source.id} data-source-id={source.id} className="flex flex-col gap-1 border-t pt-2 first:border-t-0 first:pt-0">
              <p className="m-0 text-meta"><code className="font-mono [overflow-wrap:anywhere]">{source.id}</code> · {SOURCE_STATE_FR[source.state] ?? source.state} · génération <code className="font-mono">{source.generation}</code></p>
              <p data-source-health={source.health} className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">{sourceHealth(source)}</p>
              {source.state === "active" && <Button size="sm" variant="outline" data-action="source-stop" data-source-generation={source.generation} disabled={busy !== null} onClick={() => void stop(source)}>{busy === source.id ? "Arrêt…" : "Arrêter"}</Button>}
            </li>
          ))}</ul>}
    <p role="status" data-sources-note className="m-0 text-meta text-muted-foreground">{note}</p>
  </section>
}

const WORKFLOW_STATE: Record<string, string> = { enabled: "Actif", disabled: "Retiré", invalid: "Invalide" }
const STATE_TONE = (s: string) => (s === "enabled" ? "ok" : s === "invalid" ? "bad" : "warn")
const GROUPS: [string, string][] = [["invalid", "À vérifier"], ["enabled", "Actifs"]]
const workflowHref = (id: string) => `#workflows/${encodeURIComponent(id)}`
const coordinatorHref = (id: string) => `#conversation/coordinator?workflow=${encodeURIComponent(id)}`

/** What starts a workflow, from its subscriptions. */
const triggerFr = (w: WorkflowItem) => w.clock ? `Une fois, à ${w.clock.at}`
  : w.cron ? `${w.cron.schedule.charAt(0).toUpperCase()}${w.cron.schedule.slice(1)} (${w.cron.timezone})`
  : w.owner_done ? `Une fois, quand vous terminez la tâche ${w.owner_done.task_id} (révision ${w.owner_done.revision})` : w.subscriptions.length === 0 ? "Aucun événement abonné"
  : w.subscriptions.map((s) => `${s.kind}@${s.version}`).join(" · ")

const takesInvoices = (w: WorkflowItem) =>
  w.state === "enabled" && w.subscriptions.some((s) => s.kind === INVOICE_KIND.kind && s.version === INVOICE_KIND.version)

function WorkflowList({ load, retry, cards, selected, onNavigate }: {
  load: Load<WorkflowItem[]>; retry: () => Promise<void>; cards: EngineCard[]; selected?: string
  onNavigate?: React.MouseEventHandler<HTMLAnchorElement>
}) {
  const proposals = cards.filter((c) => c.state === "pending" && c.change?.target_kind === "workflow")
  const listed = load.status === "ready" ? load.data.filter((w) => w.state !== "disabled") : []
  const retired = load.status === "ready" ? load.data.filter((w) => w.state === "disabled") : []
  const row = (w: WorkflowItem) => <li key={w.id}>
    <a href={workflowHref(w.id)} data-workflow-id={w.id} aria-current={w.id === selected ? "page" : undefined} onClick={onNavigate} className="wf-row">
      <span className="truncate font-mono text-[10.5px] text-muted-foreground" title={triggerFr(w)}>{triggerFr(w)}</span>
      <span className="flex min-w-0 items-center gap-1.5">
        <span aria-hidden className={cn("size-1.5 shrink-0 rounded-full", w.state === "enabled" ? "bg-ok" : w.state === "invalid" ? "bg-destructive" : "bg-muted-foreground/50")} />
        <span className="min-w-0 flex-1 truncate font-medium" title={w.id}>{w.id}</span>
        {w.persona && <PersonaMark persona={w.persona} dotOnly />}
      </span>
    </a>
  </li>
  return (
    <nav className="wf-roster" aria-label="Liste des workflows">
      <a className="wf-new" href="#conversation/coordinator"><PlusIcon aria-hidden className="size-3.5" />Nouveau workflow</a>
      {load.status === "loading" && <p className="wf-cap">Lecture des workflows…</p>}
      {load.status === "error" && selected && <Failed error={load.error} retry={() => void retry()} />}
      {load.status === "ready" && [...GROUPS, ...[...new Set(listed.map((w) => w.state))]
        .filter((s) => !GROUPS.some(([g]) => g === s)).map((s): [string, string] => [s, s])].map(([state, label]) => {
          const rows = listed.filter((w) => w.state === state)
          if (rows.length === 0) return null
          return (
            <section key={state}>
              <h2 className="wf-cap">{label}<span className="ml-auto num">{rows.length}</span></h2>
              <ul aria-label={`Workflows ${label.toLowerCase()}`} className="m-0 list-none p-0">{rows.map(row)}</ul>
            </section>
          )
        })}
      {proposals.length > 0 && <section>
        <h2 className="wf-cap">À approuver<span className="ml-auto num">{proposals.length}</span></h2>
        <ul className="m-0 list-none p-0">{proposals.map((c) => <li key={c.id}>
          <a href="#aujourdhui" data-card-id={c.id} className="wf-row">
            <span className="truncate font-medium" title={c.change!.target_id}>{c.change!.target_id}</span>
            <span className="line-clamp-2 text-muted-foreground">{c.change!.sentence}</span><span className="text-xs text-info">Décider dans Aujourd’hui</span>
          </a>
        </li>)}</ul>
      </section>}
      {retired.length > 0 && <details data-section="workflows-retired" className="mt-2 px-2" open={retired.some((w) => w.id === selected) || undefined}>
        <FoldSummary>Retirés <span className="num text-muted-foreground">{retired.length}</span></FoldSummary>
        <ul aria-label="Workflows retirés" className="m-0 mt-1 list-none p-0">{retired.map(row)}</ul>
      </details>}
    </nav>
  )
}

const RUN_STATE: Record<string, string> = {
  held: "Retenue", queued: "En file", running: "En cours", waiting: "En attente", succeeded: "Réussie", failed: "Échouée",
  timed_out: "Délai dépassé", stopped: "Arrêtée", cancelled: "Annulée",
}
/** A clock workflow is read again at the page's usual pace until its one run has ended (app.tsx POLL_MS). */
const CLOCK_POLL_MS = 30_000
const UNFINISHED = ["held", "queued", "running", "waiting"]

/** Where a clock workflow's one start stands, with its run when it exists. */
export function ClockStatus({ workflow: w, show }: { workflow: WorkflowItem; show: (run: string) => void }) {
  const clock = w.clock!
  const at = <time data-clock-at dateTime={clock.at} className="font-mono">{clock.at}</time>
  return (
    <p data-clock-state={clock.state} className="m-0 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-meta [overflow-wrap:anywhere]">
      <ClockIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
      {clock.state === "scheduled" ? <span>Prévu une fois, à {at}.{w.state !== "enabled" && " Tant que le workflow est désactivé, l’instant attend sa réactivation, sans être annulé."}</span>
        : clock.state === "due" ? <span>Instant passé ({at}), pas encore parti : il partira une seule fois dès que Bosco tourne, que le workflow est actif et que son persona n’est pas en pause.</span>
          : clock.state === "started" ? <>
            <span>Parti une fois, pour l’instant {at}</span>
            {clock.run_state && <Pill tone={runTone(clock.run_state)}>{RUN_STATE[clock.run_state] ?? clock.run_state}</Pill>}
            {clock.run_id && <button type="button" data-action="clock-run" data-run-id={clock.run_id} className="text-info underline underline-offset-2" onClick={() => show(clock.run_id!)}>Afficher l’exécution</button>}
          </> : clock.state === "skipped" ? <span>Instant passé ({at}) : il ne partira pas.</span>
          : <span>{clock.state} · {at}</span>}
    </p>
  )
}

/** An instant (UTC, to the second) as a person reads it in `timezone`, or as written when the zone is unknown here. */
export function inZone(instant: string, timezone: string) {
  const at = new Date(instant)
  if (Number.isNaN(at.getTime())) return instant
  try {
    return new Intl.DateTimeFormat("fr-FR", { timeZone: timezone, dateStyle: "full", timeStyle: "short" }).format(at)
  } catch { return instant }
}

/** Where a recurring workflow stands: its schedule, zone, next occurrence, catch-up policy and last run. */
export function CronStatus({ workflow: w, show }: { workflow: WorkflowItem; show: (run: string) => void }) {
  const cron = w.cron!
  const when = (instant: string) => <time dateTime={instant} title={instant} className="font-mono">{inZone(instant, cron.timezone)}</time>
  return (
    <div data-cron-state={cron.state} className="flex flex-col gap-1 text-meta [overflow-wrap:anywhere]">
      <p className="m-0 flex flex-wrap items-center gap-x-1.5 gap-y-1">
        <ClockIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
        <span data-cron-schedule>{cron.schedule}</span>
        <span className="text-muted-foreground">·</span>
        <span data-cron-timezone>{cron.timezone}</span>
      </p>
      <p data-cron-next className="m-0">{cron.next ? <>Prochaine occurrence : {when(cron.next)}</> : "Aucune occurrence à venir."}</p>
      <p data-cron-catch-up={cron.catch_up} className="m-0 text-muted-foreground">
        {cron.state === "due"
          ? `${cron.waiting > 24 ? "Plus de 24" : cron.waiting} occurrence(s) en attente : elles partiront selon la règle de rattrapage dès que Bosco tourne, que le workflow est actif et que son persona n’est pas en pause. `
          : "Rien en attente. "}
        {CRON_CATCH_UP[cron.catch_up] ?? cron.catch_up}
      </p>
      {cron.last && <p data-cron-last className="m-0 flex flex-wrap items-center gap-x-1.5 gap-y-1">
        <span>Dernière occurrence prise : {when(cron.last)}</span>
        {cron.last_run_state && <Pill tone={runTone(cron.last_run_state)}>{RUN_STATE[cron.last_run_state] ?? cron.last_run_state}</Pill>}
        {cron.last_run_id && <button type="button" data-action="cron-run" data-run-id={cron.last_run_id} className="text-info underline underline-offset-2" onClick={() => show(cron.last_run_id!)}>Afficher l’exécution</button>}
      </p>}
    </div>
  )
}

/** Where a workflow waiting for the owner to finish one task stands, with its run when it exists. */
export function OwnerDoneStatus({ workflow: w, show }: { workflow: WorkflowItem; show: (run: string) => void }) {
  const done = w.owner_done!
  const task = <OwnerDoneTask task={done.task_id} revision={done.revision} />
  return (
    <p data-owner-done-state={done.state} className="m-0 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-meta [overflow-wrap:anywhere]">
      <CheckSquareIcon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
      {done.state === "pending" ? <span>En attente : partira une fois quand vous terminerez {task}.{w.state !== "enabled" && " Le workflow est désactivé : si vous la terminez maintenant, l’occasion sera perdue."}</span>
        : done.state === "stale" ? <span>Caduc : {task} a changé sans lancer ce workflow. Il ne partira plus, même si vous la rouvrez.</span>
          : done.state === "started" ? <>
            <span>Parti une fois, quand vous avez terminé {task}</span>
            {done.run_state && <Pill tone={runTone(done.run_state)}>{RUN_STATE[done.run_state] ?? done.run_state}</Pill>}
            {done.run_id && <button type="button" data-action="owner-done-run" data-run-id={done.run_id} className="text-info underline underline-offset-2" onClick={() => show(done.run_id!)}>Afficher l’exécution</button>}
          </> : <span>{done.state} · {task}</span>}
    </p>
  )
}

const runTone = (s: string) => (s === "succeeded" ? "ok" : s === "failed" || s === "timed_out" ? "bad" : "muted")

const dateFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { timeZone: ownerZone(), dateStyle: "medium", timeStyle: "short" })
}

type Tab = "canvas" | "steps" | "runs" | "versions" | "file"
const INITIAL_ZOOM = 0.85
const runLabel = (run: RunItem) => `${RUN_STATE[run.state] ?? run.state}${run.occurred_at ? ` · ${dateFr(run.occurred_at)}` : ` · ${run.id}`}`
const unavailable = (w: WorkflowDetail) => w.active_version === undefined ? "Aucune version active : rien à lire." : "La définition de la version active est illisible : rien à montrer."

/** A workflow's last seen key as its page shows it: at most 80 characters, then an ellipsis. */
export function clipSeenKey(key: string): string {
  const characters = Array.from(key)
  return characters.length <= 80 ? key : `${characters.slice(0, 80).join("")}…`
}

function WorkflowPage({ id, wide, onSignedOut, sourceKey, onChanged }: { id: string; wide: boolean; onSignedOut: () => void; sourceKey?: string; onChanged: () => void }) {
  const loadOne = useCallback(() => getWorkflow(id), [id])
  const [load, read] = useRead(loadOne, onSignedOut)
  useEffect(() => { document.getElementById("contenu")?.scrollTo?.({ top: 0 }) }, [id])
  if (load.status === "loading") return <section className="wf-empty"><Loading rows={3} label="Lecture du workflow" /></section>
  if (load.status === "error") return <section className="wf-empty"><Failed error={load.error} retry={() => void read()} /></section>
  if (!load.data) return <section className="wf-empty"><p role="alert" className="m-0">Le moteur n’a pas de workflow « {id} ».</p></section>
  const layoutKey = positionKey(id, load.data.active_version, load.data.definition_hash)
  return <WorkflowStudio key={layoutKey ?? id} workflow={load.data} layoutKey={layoutKey} wide={wide} onSignedOut={onSignedOut} sourceKey={sourceKey} refresh={() => void read(true)} onChanged={() => { void read(true); onChanged() }} />
}

function WorkflowStudio({ workflow: w, layoutKey, wide, onSignedOut, sourceKey, refresh, onChanged }: { workflow: WorkflowDetail; layoutKey: string | null; wide: boolean; onSignedOut: () => void; sourceKey?: string; refresh: () => void; onChanged: () => void }) {
  const [view, setView] = useState<Tab>()
  const tab = view ?? (wide ? "canvas" : "steps")
  const [zoom, setZoom] = useState(INITIAL_ZOOM)
  const [selected, setSelected] = useState<string | null>(null)
  const [runId, setRunId] = useState("")
  const [positions, setPositions] = useState(() => readPositions(layoutKey))
  const canvas = useRef<HTMLDivElement>(null)
  const inspector = useRef<HTMLElement>(null)
  const lastStepFocus = useRef<HTMLElement>(null)
  const loadRuns = useCallback(() => recentRuns(w.id, HISTORY_RUNS), [w.id])
  const loadRun = useCallback(() => runId ? getRun(runId) : Promise.resolve(null), [runId])
  const loadDefinition = useCallback(() => w.active_version === undefined ? Promise.resolve(null) : getWorkflowDefinition(w.id), [w.id, w.active_version])
  const [history, readHistory] = useRead(loadRuns, onSignedOut)
  const [detail, readRun] = useRead(loadRun, onSignedOut)
  const [definitionLoad, readDefinition] = useRead(loadDefinition, onSignedOut)
  const run = detail.status === "ready" && detail.data?.id === runId ? detail.data : undefined
  const trace = runTrace(w.graph, w, run)
  const definitionInfo = definitionLoad.status === "ready" && definitionLoad.data?.version === w.active_version ? definitionLoad.data : null
  const definition = definitionInfo?.definition
  const steps = useMemo(() => definitionSteps(definition), [definition])
  const places = useMemo(() => definitionPlaces(definition), [definition])
  const layout = useMemo(() => w.graph ? layoutGraph(w.graph, steps, positions) : undefined, [w.graph, steps, positions])
  const move = (id: string, point: Point) => {
    const next = new Map(positions).set(id, point)
    setPositions(next)
    writePositions(layoutKey, next)
  }
  const resetPositions = () => {
    const next = new Map<string, Point>()
    setPositions(next)
    writePositions(layoutKey, next)
    canvas.current?.scrollTo?.({ top: 0, left: 0 })
  }
  const persona = w.persona ?? definitionInfo?.persona
  const latestRun = history.status === "ready" ? history.data.runs[0] : undefined
  const clearSelection = () => {
    setSelected(null)
    if (!wide) lastStepFocus.current?.focus()
  }
  const selectNode = (id: string, toggle = true) => {
    setSelected((current) => toggle && id === current ? null : id)
    if (toggle && !wide) {
      if (document.activeElement instanceof HTMLElement) lastStepFocus.current = document.activeElement
      inspector.current?.focus()
    }
    else if (!toggle && tab === "canvas") {
      const card = [...(canvas.current?.querySelectorAll<HTMLButtonElement>("[data-node-id]") ?? [])].find((element) => element.dataset.nodeId === id)
      card?.scrollIntoView?.({ block: "nearest", inline: "nearest" })
    }
  }
  const changeZoom = (delta: number) => setZoom((n) => Math.round(Math.max(.05, Math.min(1.5, n + delta)) * 100) / 100)
  const fit = () => {
    if (!layout || !canvas.current || canvas.current.clientWidth <= 4 || canvas.current.clientHeight <= 4) return
    const { width, height } = layout
    setZoom(Math.min(1, (canvas.current.clientWidth - 4) / width, (canvas.current.clientHeight - 4) / height))
    canvas.current.scrollTo?.({ top: 0, left: 0 })
  }
  const invoices = takesInvoices(w)
  const retired = w.state === "disabled"
  const showRun = (id: string) => { setRunId(id); setView("canvas") }
  // A clock workflow changes on its own: read it, its runs and the shown run again until its one run has ended.
  // A workflow waiting for the owner to finish a task changes the same way, until it is stale or its run has ended.
  const wake = w.clock ?? (w.owner_done?.state === "stale" ? undefined : w.owner_done)
  const live = !retired && !!w.cron || !retired && !!wake && (wake.state !== "started" || !wake.run_state || UNFINISHED.includes(wake.run_state))
  // The tick reads the latest callbacks through a ref: the parent re-renders this page with new closures on its own
  // 30 s poll, and an interval restarted on each of those renders never fired (seen live on 2026-12-12).
  const reread = useRef(() => {})
  reread.current = () => { refresh(); void readHistory(true); if (runId) void readRun(true) }
  const runChanged = () => { onChanged(); void readHistory(true); if (runId) void readRun(true) }
  useEffect(() => {
    if (!live) return
    const timer = setInterval(() => reread.current(), CLOCK_POLL_MS)
    return () => clearInterval(timer)
  }, [live])
  return (
    <>
      <article aria-labelledby="wf-title" data-workflow-detail={w.id} className="wf-main">
        <header className="wf-head">
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
              <h1 id="wf-title" className="m-0 font-heading text-[20px] font-semibold leading-tight tracking-tight [overflow-wrap:anywhere]">{w.id}</h1>
              <Pill tone={STATE_TONE(w.state)}>{WORKFLOW_STATE[w.state] ?? w.state}</Pill>
              {w.active_version !== undefined && <Pill className="font-mono">v{w.active_version}</Pill>}
              {persona && <span className="inline-flex text-meta text-muted-foreground"><PersonaMark persona={persona} /></span>}
            </div>
            <p className="mt-1 mb-0 flex items-center gap-1.5 text-meta text-muted-foreground [overflow-wrap:anywhere]"><LightningIcon aria-hidden className="size-3.5 shrink-0" />{triggerFr(w)}</p>
            {retired ? <p data-retired-note className="m-0 text-meta text-warn [overflow-wrap:anywhere]">Retiré : aucun déclencheur ne le lance. Les événements reçus pendant le retrait ne sont pas rejoués, contrairement à une pause. L’historique, les versions et les réglages sont conservés.{w.subscriptions.some((x) => x.kind === "webhook.wake") && " L’émetteur de son webhook reçoit un refus (401) : il peut cesser d’envoyer définitivement ; s’il réessaie, son événement sera accepté après la remise en service."}</p> : <>
              {w.clock && <ClockStatus workflow={w} show={showRun} />}
              {w.cron && <CronStatus workflow={w} show={showRun} />}
              {w.owner_done && <OwnerDoneStatus workflow={w} show={showRun} />}
            </>}
            {w.problem && <p role="alert" data-workflow-problem className="m-0 text-meta font-medium text-destructive [overflow-wrap:anywhere]">Ne fonctionne pas tant qu’il n’est pas revu. {w.problem}</p>}
            {w.failure_streak > 0 && <p className="m-0 text-meta text-destructive">{w.failure_streak} échec(s) consécutif(s) ; au troisième, le workflow est invalidé.</p>}
          </div>
          <ChangeLink id={w.id} />
        </header>
        <Tabs value={tab} onValueChange={(v) => setView(v as Tab)} className="wf-tabs">
          <div className="wf-toolbar">
            <TabsList aria-label="Vue du workflow" className="wf-view-tabs">
              <TabsTrigger value="canvas" data-action="canvas-tab">Canevas</TabsTrigger>
              <TabsTrigger value="steps" data-action="steps-tab">Étapes</TabsTrigger>
              <TabsTrigger value="runs" data-action="runs-tab">Exécutions</TabsTrigger>
              <TabsTrigger value="versions" data-action="versions-tab">Versions</TabsTrigger>
              <TabsTrigger value="file" data-action="file-tab">Fichier</TabsTrigger>
            </TabsList>
            {tab === "canvas" && w.graph?.nodes.length ? <div role="group" aria-label="Zoom du canevas" className="wf-zoom">
              <Button size="icon-sm" variant="outline" data-action="zoom-out" aria-label="Dézoomer" onClick={() => changeZoom(-.1)} disabled={zoom <= .05}><MinusIcon aria-hidden /></Button>
              <output aria-label="Niveau de zoom" className="min-w-10 text-center font-mono text-meta text-muted-foreground">{Math.round(zoom * 100)} %</output>
              <Button size="icon-sm" variant="outline" data-action="zoom-in" aria-label="Zoomer" onClick={() => changeZoom(.1)} disabled={zoom >= 1.5}><PlusIcon aria-hidden /></Button>
              <Button size="sm" variant="ghost" data-action="canvas-fit" aria-label="Ajuster le canevas au panneau" onClick={fit}>Ajuster</Button>
            </div> : null}
            {tab === "canvas" && layout?.nodes.length ? <>
              <Button size="sm" variant="outline" data-action="reset-positions" disabled={!positions.size} onClick={resetPositions}>Réinitialiser les positions</Button>
              <p id="wf-move-help" className="sr-only">Faites glisser les cartes ou déplacez-les avec les flèches du clavier (Maj pour un petit pas). Cela ne change pas le workflow.</p>
            </> : null}
          </div>
          <TabsContent value="canvas" className="wf-pane wf-canvas" data-view="canvas">
            <div ref={canvas} className="wf-viewport" data-section="workflow-canvas" role="region" aria-label="Canevas du workflow" tabIndex={0} onClick={(event) => { if (event.target === event.currentTarget) setSelected(null) }}>
              {w.graph && layout?.nodes.length ? <WorkflowCanvas id={w.id} graph={w.graph} steps={steps} persona={persona} selected={selected} onSelect={selectNode} zoom={zoom} trace={trace} run={run}
                layout={layout} positions={positions} move={move} viewport={canvas} movable={!!layoutKey} />
                : <p className="wf-copy">{w.graph ? "Aucune étape à afficher." : unavailable(w)}</p>}
            </div>
          </TabsContent>
          <TabsContent value="steps" className="wf-pane wf-copy" data-view="steps">
            {w.sentence && <p className="mb-4 text-meta text-muted-foreground [overflow-wrap:anywhere]">{w.sentence}</p>}
            {w.graph ? <Steps id={w.id} graph={w.graph} steps={steps} places={places} onSelect={selectNode} selected={selected} /> : <p>{unavailable(w)}</p>}
          </TabsContent>
          <TabsContent value="runs" className="wf-pane wf-copy" data-view="runs">
            <History workflow={w} load={history} retry={() => void readHistory()} onSignedOut={onSignedOut} onRunChanged={runChanged} show={(id) => { setRunId(id); setView("canvas") }} />
          </TabsContent>
          <TabsContent value="versions" className="wf-pane wf-copy" data-view="versions">
            <WorkflowVersions id={w.id} activeVersion={w.active_version} onSignedOut={onSignedOut} />
          </TabsContent>
          <TabsContent value="file" className="wf-pane wf-copy" data-view="file">
            <h2 className="wf-cap mb-2 !p-0">Définition active · JSON</h2>
            {definition ? <pre data-workflow-file className="m-0 whitespace-pre-wrap rounded-md border bg-code p-3 font-mono text-meta leading-relaxed [overflow-wrap:anywhere]">{JSON.stringify(definition, null, 2)}</pre>
              : definitionLoad.status === "loading" ? <Loading rows={2} label="Lecture de la définition" />
                : definitionLoad.status === "error" ? <Failed error={definitionLoad.error} retry={() => void readDefinition()} />
                  : <p className="m-0 text-muted-foreground">{definitionLoad.data ? "La définition a changé. Actualisez la page pour lire la nouvelle version." : w.active_version === undefined || !w.graph ? unavailable(w) : "Ce moteur ne fournit pas le fichier JSON de la version active."}</p>}
          </TabsContent>
        </Tabs>
        <div className="wf-runbar">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            {history.status === "ready" && history.data.runs.length > 0 ? <label htmlFor="wf-run-select" className="wf-cap !p-0">Afficher une exécution</label>
              : <span className="wf-cap !p-0">Exécutions</span>}
            {history.status === "loading" ? <span className="text-muted-foreground">Lecture de l’historique…</span>
              : history.status === "error" ? <Button variant="ghost" size="sm" onClick={() => void readHistory()}>Relire l’historique</Button>
                : history.data.runs.length ? <select id="wf-run-select" data-action="show-run" value={runId} onChange={(e) => setRunId(e.target.value)} className="wf-run-select">
                  <option value="">Aucune sélection</option>
                  {history.data.runs.map((r) => <option key={r.id} value={r.id}>{runLabel(r)}</option>)}
                </select> : <span className="text-muted-foreground">Aucune exécution.</span>}
            {run && <Pill tone={runTone(run.state)}>{RUN_STATE[run.state] ?? run.state}</Pill>}
          </div>
          {runId && <div role="status" className="text-muted-foreground [overflow-wrap:anywhere]" data-run-path>
            {detail.status === "error" ? <>Exécution illisible : {detail.error}. <button type="button" className="underline" onClick={() => void readRun()}>Réessayer</button></>
              : detail.status === "loading" ? "Lecture de l’exécution…"
                : !run ? "Le moteur n’a plus cette exécution."
                  : <>{!trace && <>Ce chemin ne peut pas être affiché sur le canevas de la version active. </>}
                    {run.path.length ? <>Chemin : <code>{run.path.map((s) => `${s.node_id}${s.iteration > 0 ? ` (tour ${s.iteration})` : ""}${s.failure ? ` · Échec : ${stepFailureWords(s.failure)}${failureDetail(s.failure, run.failure_cause)}` : ""}${s.nothing_found ? " · rien trouvé, question non posée" : ""}`).join(" › ")}{run.truncated && " › …"}</code></> : "Aucune étape enregistrée."}</>}
          </div>}
        </div>
      </article>
      <aside ref={inspector} aria-label="Inspecteur du workflow" tabIndex={-1} className="wf-inspector" data-section="workflow-inspector">
        <Inspector workflow={w} definition={definition} persona={persona} steps={steps} places={places} selected={selected} onSelect={selectNode}
          clear={clearSelection} trace={trace} run={run} latestRun={latestRun} onShowRun={showRun} onRunChanged={runChanged} onSignedOut={onSignedOut} />
        {w.state === "enabled" && (w.cron || w.clock) && <RunNow id={w.id} onStarted={(run) => { showRun(run); refresh() }} onSignedOut={onSignedOut} />}
        {!retired && <WorkflowPause workflow={w} onSignedOut={onSignedOut} sourceKey={sourceKey} />}
        <WorkflowRetire id={w.id} retired={retired} onChanged={onChanged} onSignedOut={onSignedOut} />
        {invoices && <div className="wf-invoice"><InvoiceForm workflow={w.id} onSent={() => { refresh(); void readHistory(true); if (runId) void readRun(true) }} onSignedOut={onSignedOut} /></div>}
      </aside>
    </>
  )
}

function ChangeLink({ id }: { id: string }) {
  return <a className="wf-change" data-action="workflow-change" href={coordinatorHref(id)}><ChatCircleIcon aria-hidden className="size-4 shrink-0" />Modifier avec le Coordinateur</a>
}

/** Where a step sits, in words: the branch holding it, or the branching step it follows whatever was chosen. */
function placeWords(place: Place | undefined, kinds: Map<string, string>) {
  if (!place) return null
  if (place.within.length) return `Dans ${place.within.map(({ step, branch }) => `${step} › ${branchWords(kinds.get(step), branch)}`).join(" › ")}`
  return place.after ? `Après ${place.after}, quelle que soit la branche` : null
}

function Steps({ id, graph, steps, places, selected, onSelect }: { id: string; graph: WorkflowGraph; steps: Map<string, ObjectValue>; places: Map<string, Place>; selected: string | null; onSelect: (id: string) => void }) {
  const kinds = new Map(graph.nodes.map((node) => [node.id, node.kind]))
  return (
    <ol aria-label={`Graphe de ${id}`} className="m-0 flex list-none flex-col p-0">
      {graph.nodes.map((node, i) => {
        // Without the definition, an edge's label is all there is; with it, a common step after an
        // empty branch is not that branch's step.
        const branches = graph.edges.filter((e) => e.to === node.id && e.label && (!places.size || branchInto(places, e.from, e.to, e.label)))
          .map((e) => kinds.get(e.from) === "if" ? branchWords("if", e.label!)
            : kinds.get(e.from) === "find_tasks" ? branchWords("find_tasks", e.label!)
            : `si ${e.label}`)
        const last = i === graph.nodes.length - 1
        const kind = kindOf(node.kind, steps.get(node.id))
        const place = places.get(node.id)
        const where = placeWords(place, kinds)
        return (
          <li key={node.id} data-node-kind={node.kind} data-depth={place?.within.length || undefined} className="grid grid-cols-[1.75rem_minmax(0,1fr)] gap-3"
            style={place?.within.length ? { marginInlineStart: `${Math.min(place.within.length, 4) * 1.25}rem` } : undefined}>
            <span aria-hidden className="flex flex-col items-center">
              <span className={cn("mt-1 grid size-6 place-items-center rounded-full border text-[10px] font-semibold", node.kind === "trigger" ? "border-primary bg-tint text-accent-text" : "bg-card text-muted-foreground")}>{i + 1}</span>
              {!last && <span className="w-px flex-1 bg-border" />}
            </span>
            <button type="button" data-step-id={node.id} aria-label={`${kind.label} : ${nodeTitle(node)}${branches.length ? ` · ${branches.join(" ou ")}` : ""}`}
              aria-pressed={selected === node.id} onClick={() => onSelect(node.id)} className="wf-step">
              <span className={cn("wf-kind", kind.tone)}><kind.icon aria-hidden />{kind.label}{branches.length > 0 && <> · {branches.join(" ou ")}</>}</span>
              <span className="font-medium">{nodeTitle(node)}</span>
              {where && <span data-step-place className="text-meta text-muted-foreground">{where}</span>}
              <span className="text-meta text-muted-foreground">{nodeDescription(node, steps.get(node.id))}</span>
            </button>
          </li>
        )
      })}
    </ol>
  )
}

const EFFECT_STATE: Record<string, string> = {
  intent: "prévu", dispatching: "en cours d’envoi", sent: "parti", failed: "échoué", refused: "refusé", unknown: "issue inconnue",
}
/** An effect in words; an MCP call's says what its state does and does not prove. */
const effectWords = (kind: string | undefined, effect: RunDetail["effects"][number]) =>
  kind === "tool" && effect.needed_rule ? neededRule(effect.needed_rule) : kind === "tool" ? `${TOOL_EFFECT[effect.state] ?? effect.state}${effect.attempt > 1 ? ` (tentative ${effect.attempt})` : ""}${effect.text_truncated ? " ; texte coupé à la taille déclarée" : ""}` : `${effect.class} · ${EFFECT_STATE[effect.state] ?? effect.state}`

function Inspector({ workflow: w, definition, steps, places, persona, selected, onSelect, clear, trace, run, latestRun, onShowRun, onRunChanged, onSignedOut }: {
  workflow: WorkflowDetail; definition?: ObjectValue; steps: Map<string, ObjectValue>; places: Map<string, Place>; persona?: string; selected: string | null
  onSelect: (id: string, toggle?: boolean) => void; clear: () => void; trace: RunTrace; run?: RunDetail; latestRun?: RunItem
  onShowRun: (run: string) => void; onRunChanged: () => void; onSignedOut: () => void
}) {
  const node = w.graph?.nodes.find((item) => item.id === selected)
  const step = node && steps.get(node.id)
  const creation = objectValue(objectValue(step?.task)?.create)
  const taskFind = node?.kind === "task" ? objectValue(objectValue(step?.task)?.find) : undefined
  const findTasks = node?.kind === "find_tasks" ? objectValue(step?.find_tasks) : undefined
  const writes = objectValue(step?.output)
  const inputs = Array.isArray(definition?.inputs) ? definition.inputs.filter((input): input is string => typeof input === "string") : undefined
  const ports = node && w.graph ? portsOf(node, w.graph.edges, step) : []
  const settings = node && step ? step[node.kind] : undefined
  const kind = node ? kindOf(node.kind, step) : undefined
  const status = node && nodeRunStatus(node, trace, run)
  const checkpoints = node && trace && run ? run.path.filter((s) => s.node_id === node.id) : []
  const effects = node && trace && run ? run.effects.filter((effect) => effect.node_id === node.id) : []
  const names = writes ? Object.keys(writes) : []
  const values = node && trace && run ? run.outputs.filter((output) => names.includes(output.name)) : []
  const taken = node && takenBranch(trace, node.id)
  const call = node?.kind === "tool" ? toolCall(step) : null
  const text = node?.kind === "tool" ? textCall(step) : null
  const decision = node?.kind === "decide" ? objectValue(step?.decide) : undefined
  const decisionBranches = objectValue(decision?.answers)
  const ask = node?.kind === "agent" ? agentAsk(step) : null
  const transform = node?.kind === "transform" ? transformAsk(step) : null
  const seen = node?.kind === "seen" ? seenStep(step) : null
  const where = node && placeWords(places.get(node.id), new Map(w.graph?.nodes.map((item) => [item.id, item.kind])))
  return (
    <>
      <div className="wf-inspector-head">
        <span className="wf-cap !p-0">{node ? "Étape sélectionnée" : "Workflow"}</span>
        {node && <Button size="sm" variant="ghost" data-action="clear-step" onClick={clear}>Vue d’ensemble</Button>}
      </div>
      <div className="wf-inspector-body">
        {node && kind ? <>
          <span className={cn("wf-kind", kind.tone)}><kind.icon aria-hidden />{kind.label}</span>
          <h2 className="m-0 font-heading text-base font-semibold">{nodeTitle(node)}</h2>
          <p className="m-0 text-muted-foreground">{nodeDescription(node, step)}</p>
          <Part title="Réglages">
            {node.kind === "trigger" && w.clock ? <div data-section="clock-settings" className="flex flex-col gap-2">
                <Facts rows={[["Instant", <time data-clock-at dateTime={w.clock.at} className="font-mono">{w.clock.at}</time>], ["Événement", "clock.once@1"]]} />
                <ClockStatus workflow={w} show={(id) => onShowRun(id)} />
                <p className="m-0 text-muted-foreground">{CLOCK_LIMITS}</p>
              </div>
              : node.kind === "trigger" && w.cron ? <div data-section="cron-settings" className="flex flex-col gap-2">
                <Facts rows={[["Expression", <code className="font-mono">{w.cron.expression}</code>], ["Fuseau", w.cron.timezone], ["Rattrapage", w.cron.catch_up], ["Événement", "clock.cron@1"]]} />
                <CronStatus workflow={w} show={(id) => onShowRun(id)} />
                <p className="m-0 text-muted-foreground">{CRON_LIMITS}</p>
              </div>
              : node.kind === "trigger" && w.owner_done ? <div data-section="owner-done-settings" className="flex flex-col gap-2">
                <Facts rows={[["Tâche", <OwnerDoneTask task={w.owner_done.task_id} revision={w.owner_done.revision} />], ["Événement", "kanban.owner_done@1"]]} />
                <OwnerDoneStatus workflow={w} show={(id) => onShowRun(id)} />
                <p className="m-0 text-muted-foreground">{OWNER_DONE_LIMITS}</p>
              </div>
              : node.kind === "trigger" ? <Facts rows={[["Événements", triggerFr(w)]]} />
               : ask ? <div data-section="agent-settings" className="flex flex-col gap-2">
                {persona && <p className="m-0 flex flex-wrap items-center gap-1.5">Persona du workflow : <PersonaMark persona={persona} /></p>}
                <AgentAskFacts ask={ask} />
                 <p className="m-0 text-muted-foreground">{agentLimits([ask])}</p>
                 {ask.tools.includes("fetch") && <p className="m-0 text-muted-foreground">{FETCH_RULES}</p>}
               </div>
               : transform ? <div data-section="transform-settings" className="flex flex-col gap-2"><TransformAskFacts ask={transform} /><p className="m-0 text-muted-foreground">{TRANSFORM_LIMITS}</p></div>
               : seen ? <div data-section="seen-settings" className="flex flex-col gap-2">
                <Facts rows={[
                  ["Étape", <code className="font-mono">{seen.step}</code>],
                  ["Ensemble", <code className="font-mono">{seen.set}</code>],
                  ["Mode", seen.mode === "check" ? "vérifie si la clé est connue" : "ajoute la clé"],
                  ["Clé", <code className="font-mono">{seen.key}</code>],
                ]} />
              </div>
              : node.kind === "decide" ? <DecisionFacts step={step} decision={decision} branches={decisionBranches} run={run} />
              : text ? <div data-section="tool-text-settings" className="flex flex-col gap-2">
                {persona && <p className="m-0 flex flex-wrap items-center gap-1.5">Au nom de <PersonaMark persona={persona} /></p>}
                <TextCallFacts call={text} />
                <p className="m-0 text-muted-foreground">{text.server === undefined ? NATIVE_LIMITS : TOOL_LIMITS}</p>
                {text.server === undefined && text.name === "fetch" && <p className="m-0 text-muted-foreground">{FETCH_LIMITS} {FETCH_RULES}</p>}
              </div>
              : call ? <div data-section="tool-settings" className="flex flex-col gap-2">
                {persona && <p className="m-0 flex flex-wrap items-center gap-1.5">Au nom de <PersonaMark persona={persona} /></p>}
                <McpCallFacts call={call} />
                <p className="m-0 text-muted-foreground">{extensionOf(call.server) ? EXTENSION_LIMITS : TOOL_LIMITS}</p>
              </div>
              : node.kind === "if" && typeof step?.if === "string" ? <>
                <Facts rows={[["Condition", <code className="font-mono">{step.if}</code>]]} />
                <p className="m-0 text-muted-foreground">Vraie : la branche « si vrai » s’exécute. Fausse : la branche « sinon ». Si la condition ne peut pas être évaluée, l’exécution échoue ; elle ne compte pas comme fausse.</p>
              </>
              : node.kind === "loop" && step?.loop && typeof step.loop === "object" ? (() => {
                const loop = step.loop as Record<string, unknown>
                const body = Array.isArray(loop.do) ? loop.do : []
                return <div data-section="loop-settings" className="flex flex-col gap-2">
                  <Facts rows={[["Parcourt", <code className="font-mono">{String(loop.over ?? "—")}</code>], ["Maximum", `${String(loop.max ?? "—")} éléments`], ["Élément courant", <code className="font-mono">{String(loop.as ?? "—")}</code>], ["Corps", `${body.length} ${body.length === 1 ? "étape" : "étapes"}`]]} />
                  <p className="m-0 text-muted-foreground">{loopLimits(body, loop.max)}</p>
                </div>
              })()
              : findTasks ? <div data-section="find-tasks-settings" className="flex flex-col gap-2">
                <FindFacts find={findTasks} />
                <p className="m-0 text-muted-foreground">{FIND_TASKS_ROUTES}</p>
              </div>
              : creation ? <CreationFacts creation={creation} />
              : taskFind ? <div data-section="task-find-settings"><FindFacts find={taskFind} /></div>
              : writes ? <Facts rows={Object.entries(writes).map(([name, expression]) => [name, <code className="font-mono">{String(expression)}</code>])} />
                : settings !== undefined ? <SettingJson value={settings} />
                  : <p className="m-0 text-muted-foreground">Les réglages ne sont pas fournis par ce moteur.</p>}
          </Part>
          {where && <Part title="Place dans le workflow"><p data-step-place className="m-0">{where}</p></Part>}
          <Part title="Mène à">
            {ports.length ? <ul className="m-0 list-none space-y-1 p-0">{ports.map((port, i) => {
              const words = branchWords(node.kind, port.label, step)
              const route = !taken ? undefined : port.label === taken ? "taken" : "skipped"
              return <li key={i} data-port-label={port.label} data-route={route} className="flex flex-wrap items-baseline gap-x-2">
                {words !== port.label && <span>{words}</span>}
                <code className="font-mono text-muted-foreground">{port.label}</code><span aria-hidden>→</span>
                {port.to !== undefined ? <button type="button" className="text-left text-accent-text underline underline-offset-2" onClick={() => onSelect(port.to!, false)}>{port.to}</button> : "Fin du chemin"}
                {route && <Pill tone={route === "taken" ? "ok" : "muted"}>{route === "taken" ? "Prise" : "Non prise"}</Pill>}
              </li>
            })}</ul> : <p className="m-0 text-muted-foreground">Aucune étape suivante.</p>}
          </Part>
          {status && <Part title="Dans l’exécution affichée">
            <p className="m-0">{status}.</p>
            {checkpoints.map((checkpoint, i) => <p key={i} className="m-0 text-muted-foreground">
              {checkpoint.iteration > 0 ? `Tour ${checkpoint.iteration}` : "Passage enregistré"}{checkpoint.duration_ms !== undefined && ` · ${checkpoint.duration_ms} ms`}
            </p>)}
            {values.length > 0 && <p className="m-0 text-muted-foreground">Sorties de l’exécution : {values.map((value) => value.name).join(", ")}</p>}
            {effects.map((effect, i) => <p key={i} data-effect-state={effect.state} className={cn("m-0", ["failed", "refused", "unknown"].includes(effect.state) ? "text-destructive" : "text-muted-foreground")}>{effectWords(node.kind, effect)}</p>)}
          </Part>}
        </> : <>
          <h2 className="m-0 font-heading text-base font-semibold">{w.id}</h2>
          {w.sentence && <p className="m-0 text-muted-foreground">{w.sentence}</p>}
          <Facts rows={[
            ["Déclencheur", triggerFr(w)],
            ...(persona ? [["Persona", <PersonaMark persona={persona} />] as [string, ReactNode]] : []),
            ...(w.active_version !== undefined ? [["Version", w.active_version] as [string, ReactNode]] : []),
            ...(latestRun ? [["Dernière exécution", runLabel(latestRun)] as [string, ReactNode]] : []),
          ]} />
          {w.outputs.length > 0 && <Part title="Sorties déclarées">
            <Facts rows={w.outputs.map((output) => [output.name, output.type])} />
          </Part>}
          {(w.seen?.length ?? 0) > 0 && <Part title="Mémoire entre exécutions">
            <ul className="m-0 flex list-none flex-col gap-0.5 p-0">
              {w.seen!.map((entry) => (
                <li key={entry.set} data-seen-summary={entry.set} className="m-0 [overflow-wrap:anywhere]">
                  <code className="font-mono">{entry.set}</code> : {entry.count} {entry.count === 1 ? "clé" : "clés"}, dernière : <code className="font-mono">{clipSeenKey(entry.last_key)}</code>
                </li>
              ))}
            </ul>
          </Part>}
        </>}
        <Part title="Droits déclarés par le workflow">
          {inputs?.length ? <ul className="m-0 flex list-none flex-wrap gap-1 p-0">{inputs.map((input, i) => <li key={i}><Pill className="font-mono">{input}</Pill></li>)}</ul>
            : <p className="m-0 text-muted-foreground">{inputs ? "Aucun droit déclaré dans la définition." : "Les droits déclarés ne sont pas fournis par ce moteur."}</p>}
          <p className="m-0 mt-1"><a className="text-info" href="#administration/droits">Voir et retirer les droits accordés (outils, exécution)</a></p>
        </Part>
        {!node && run && <Part title="Exécution affichée"><Run run={run} workflow={w} onChanged={onRunChanged} onSignedOut={onSignedOut} /></Part>}
        <p className="m-0 border-t pt-3 text-muted-foreground">Le Coordinateur prépare les propositions. Rien ne s’active sans votre accord.</p>
      </div>
    </>
  )
}

function DecisionFacts({ step, decision, branches, run }: { step?: ObjectValue; decision?: ObjectValue; branches?: ObjectValue; run?: RunDetail }) {
  const rawInputs = decision?.arguments
  const validInputs = rawInputs === undefined || (objectValue(rawInputs) !== undefined && Object.values(objectValue(rawInputs)!).every((value) => typeof value === "string"))
  const paths = validInputs ? Object.entries(objectValue(rawInputs) ?? {}).map(([name, expression]) => `${name} ← ${expression as string}`) : []
  const model = decision?.model
  const decisionModel = step?.model
  const question = decision?.question
  const usable = !!decision && validInputs && typeof question === "string" && question.trim() !== ""
    && !!branches && Object.keys(branches).length >= 2 && Object.keys(branches).every((key) => /^[a-z][a-z0-9_-]*$/.test(key))
  const selected = step ? recordedDecision(run, step.id as string, branches) : undefined
  return <div data-section="decision-settings" className="flex flex-col gap-2">
    {!usable ? <p role="alert" className="m-0 text-destructive">Réglage de décision incomplet ou illisible : impossible de décrire cette décision sans risque de tromper.</p> : <>
      <Facts rows={[["Modèle", typeof decisionModel === "string" && decisionModel.trim() ? <code className="font-mono">{decisionModel}</code> : "Modèle par défaut du moteur"], ["Question", <span>{question as string}</span>]]} />
      <Part title="Informations explicitement transmises">
        {paths.length ? <ul className="m-0 list-disc pl-5">{paths.map((path, i) => <li key={`${path}-${i}`}><code className="font-mono">{path}</code></li>)}</ul> : <p className="m-0 text-muted-foreground">Aucune expression sélectionnée.</p>}
      </Part>
      <Part title="Branches possibles"><ul className="m-0 list-disc pl-5">{Object.keys(branches!).map((branch) => <li key={branch}>{branch}{selected === branch && <strong> · branche choisie</strong>}</li>)}</ul></Part>
      <p className="m-0 text-muted-foreground">« Je ne sais pas » est une réponse explicite du modèle si cette branche est prévue ; aucune confiance ni seuil générique n’est ajouté. Le modèle peut entraîner un coût. Le choix du modèle ne fixe pas de budget ; tarif et coût réel indisponibles.</p>
      {run && <p className="m-0" data-decision-result>{selected ? `Branche choisie : ${selected}.` : run.path.some((entry) => entry.node_id === step?.id) ? run.state === "failed" || run.state === "timed_out" ? "Exécution échouée sans branche de décision enregistrée ; branche inconnue." : "Décision atteinte, mais branche non consignée ; branche inconnue." : "Cette décision n’a pas été atteinte dans cette exécution."} Usage : {step ? decisionUsageWords(run, step.id as string) : "inconnu"}. Aucun coût réel affiché.</p>}
    </>}
  </div>
}

/** One workflow's runs, newest first; each opens its path, outputs and effects on demand. */
function History({ workflow, load, retry, onSignedOut, onRunChanged, show }: {
  workflow: WorkflowDetail; load: Load<Awaited<ReturnType<typeof recentRuns>>>; retry: () => void; onSignedOut: () => void; onRunChanged: () => void; show: (id: string) => void
}) {
  return (
    <section aria-label={`Historique de ${workflow.id}`} className="flex flex-col gap-2">
      <p className="m-0 text-meta text-muted-foreground">Une exécution explique un passage ; le travail qu’elle a créé se trouve dans Travail.</p>
      {load.status === "ready" && load.data.more && <p className="m-0 text-meta text-muted-foreground">Les {HISTORY_RUNS} dernières exécutions, d’autres existent.</p>}
      {load.status === "loading" ? <Loading rows={1} label="Lecture de l’historique" />
        : load.status === "error" ? <Failed error={load.error} retry={() => void retry()} />
          : load.data.runs.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune exécution.</p>
            : <ol className="m-0 list-none divide-y overflow-hidden rounded-xl border bg-card p-0">{load.data.runs.map((r) => <li key={r.id}><RunRow run={r} workflow={workflow} onSignedOut={onSignedOut} onRunChanged={onRunChanged} show={show} /></li>)}</ol>}
    </section>
  )
}

function RunRow({ run, workflow, onSignedOut, onRunChanged, show }: { run: RunItem; workflow: WorkflowDetail; onSignedOut: () => void; onRunChanged: () => void; show: (id: string) => void }) {
  const [open, setOpen] = useState(false)
  const [detail, setDetail] = useState<Load<RunDetail | null> | null>(null)
  const read = () => {
    getRun(run.id).then((d) => setDetail({ status: "ready", data: d }), (e) => {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setDetail({ status: "error", error: describe(e) })
    })
  }
  const toggle = () => {
    setOpen((v) => !v)
    if (detail) return
    setDetail({ status: "loading" })
    read()
  }
  return (
    <div className="flex flex-col">
      <button type="button" aria-expanded={open} data-action="run-open" data-run-id={run.id} onClick={toggle}
        className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3.5 py-2.5 text-left hover:bg-foreground/4">
        <CaretRightIcon aria-hidden className={cn("size-3.5 shrink-0 text-muted-foreground transition-transform motion-reduce:transition-none", open && "rotate-90")} />
        <Pill tone={runTone(run.state)}>{RUN_STATE[run.state] ?? run.state}</Pill>
        {run.cancel_requested && <Pill tone="warn">arrêt demandé</Pill>}
        {run.stalled && <Pill tone="warn">n'avance plus</Pill>}
        <ErasedPill run={run} />
        <span className="min-w-0 flex-[1_1_12rem] text-meta [overflow-wrap:anywhere]">{run.by_hand ? "lancée à la main" : run.event_kind ?? "événement inconnu"}{run.occurred_at && <> · {dateFr(run.occurred_at)}</>}</span>
        {run.definition_version !== undefined && <span className="font-mono text-[11px] text-muted-foreground">v{run.definition_version}</span>}
      </button>
      {open && (
        <div className="border-t bg-background/60 px-3.5 py-3">
          {!detail || detail.status === "loading" ? <p className="m-0 text-meta text-muted-foreground">Lecture de l’exécution…</p>
            : detail.status === "error" ? <p role="alert" className="m-0 text-meta text-destructive">Exécution illisible : {detail.error}.</p>
              : detail.data === null ? <p className="m-0 text-meta text-muted-foreground">Le moteur n’a plus cette exécution.</p>
                : <><Run run={detail.data} workflow={workflow} onChanged={() => { read(); onRunChanged() }} onSignedOut={onSignedOut} /><Button size="sm" variant="outline" className="mt-3" data-action="run-on-canvas" onClick={() => show(run.id)}>Afficher sur le canevas</Button></>}
        </div>
      )}
    </div>
  )
}

function Run({ run, workflow, onChanged, onSignedOut }: { run: RunDetail; workflow: WorkflowDetail; onChanged: () => void; onSignedOut: () => void }) {
  // Branches are named only for a run of the active version, whose graph is the one shown.
  const trace = runTrace(workflow.graph, workflow, run)
  const kinds = new Map(workflow.graph?.nodes.map((node) => [node.id, node.kind]))
  const outputs = (
    <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5">
      {run.outputs.map((o) => [<dt key={`${o.name}-n`} className="font-mono">{o.name}</dt>, <dd key={`${o.name}-v`} className="m-0 [overflow-wrap:anywhere]"><code className="font-mono">{JSON.stringify(o.value)}</code></dd>])}
    </dl>
  )
  const external = run.outputs.some((o) => o.provenance === "external")
  return (
    <article aria-label={`Exécution ${run.id}`} className="flex flex-col gap-2 text-meta">
      <ErasedNotice run={run} />
      <p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">
        <code className="font-mono">{run.id}</code>
        <RunEnd run={run} />
      </p>
      <RunCancel run={run} onChanged={onChanged} onSignedOut={onSignedOut} />
      <Part title="Chemin">
        <ol className="m-0 flex list-none flex-col gap-0.5 p-0">
           {run.path.map((s, index) => {
             const taken = kinds.get(s.node_id) === "if" ? takenBranch(trace, s.node_id) : undefined
             const repeated = run.path.filter((entry) => entry.node_id === s.node_id).length > 1
             return <li key={`${s.node_id}-${s.iteration}-${index}`} data-path-node={s.node_id} data-iteration={s.iteration}><code className="font-mono">{s.node_id}</code>{(repeated || s.iteration > 0) && <> (itération {s.iteration + 1})</>}
              {taken && <span data-branch-taken={taken}> · {branchWords("if", taken)}</span>}
               {trace && kinds.get(s.node_id) === "agent" && <span data-agent-answered> · réponse enregistrée</span>}
               {s.failure && <span className="text-destructive"> · Échec : {stepFailureWords(s.failure)}{failureDetail(s.failure, run.failure_cause)}</span>}
              {s.nothing_found && <span> · Rien trouvé : la question n’a pas été posée.</span>}
              {s.duration_ms !== undefined && <span className="text-muted-foreground"> · {s.duration_ms} ms</span>}</li>
          })}
          {run.truncated && <li className="text-muted-foreground">… chemin tronqué</li>}
          {trace?.stopped && <li data-run-stopped={trace.stopped} className="text-destructive">Arrêt à <code className="font-mono">{trace.stopped}</code>{kinds.get(trace.stopped) === "if" && " : aucune branche prise"}{kinds.get(trace.stopped) === "agent" && " : aucune réponse enregistrée"}</li>}
        </ol>
      </Part>
      {run.outputs.length > 0 && <Part title="Sorties">{external ? <Observed label="Valeurs calculées à partir d’un événement externe" compact>{outputs}</Observed> : outputs}</Part>}
      <Part title="Effets">
        {run.effects.length === 0 ? <p className="m-0">Aucun effet enregistré.</p>
          : <ul className="m-0 flex list-none flex-col gap-0.5 p-0">{run.effects.map((e) => <li key={`${e.node_id}-${e.iteration}-${e.attempt}`} data-effect-state={e.state}><code className="font-mono">{e.node_id}</code> · {effectWords(kinds.get(e.node_id), e)}</li>)}</ul>}
      </Part>
    </article>
  )
}

function Part({ title, children }: { title: string; children: ReactNode }) {
  return <div className="flex flex-col gap-1"><p className="m-0 font-semibold">{title}</p>{children}</div>
}

const INVOICE_REFUSED: Record<string, string> = {
  event_conflict: "cette référence a déjà été envoyée avec d’autres valeurs ; rien n’a tourné",
  not_found: "ce foyer n’est pas un foyer de démonstration",
  invalid: "un champ est hors limites",
}
const INVOICE_FIELD: Record<string, string> = { reference: "Référence", supplier: "Fournisseur", amount_cents: "Montant", issued_on: "Date" }

/** `82,50` or `82.5` euros in cents; null for anything else. */
const cents = (text: string) => {
  const match = text.trim().match(/^(\d{1,7})(?:[.,](\d{1,2}))?$/)
  return match ? Number(match[1]) * 100 + Number((match[2] ?? "").padEnd(2, "0")) : null
}

/**
 * What sending a sample invoice did, from its outcome and the runs the drain after it finished. A duplicate's drain
 * finishes every run left queued, possibly another invoice's, so it never says the tasks are this invoice's.
 */
function invoiceNotice({ outcome, runs_finished: runs }: InvoiceResult): string {
  const finished = runs === 1 ? "1 exécution" : `${runs} exécutions`
  const tasks = runs === 1 ? "Sa tâche est dans Travail." : "Leurs tâches sont dans Travail."
  if (outcome === "admitted") {
    return runs === 0
      ? "Facture admise, mais son exécution n’a pas pu tourner : renvoyez la même facture pour la relancer."
      : `Facture admise : ${finished} ${runs === 1 ? "terminée" : "terminées"}. ${tasks}`
  }
  return runs === 0
    ? "Cette facture a déjà été envoyée : rien de nouveau."
    : `Cette facture a déjà été envoyée ; ${finished} ${runs === 1 ? "restée en attente est maintenant terminée" : "restées en attente sont maintenant terminées"}. Les tâches créées sont dans Travail.`
}

/** A synthetic sample invoice: it runs every workflow subscribed to demo.invoice@1 once. */
function InvoiceForm({ workflow, onSent, onSignedOut }: { workflow: string; onSent: () => void; onSignedOut: () => void }) {
  const [reference, setReference] = useState("")
  const [supplier, setSupplier] = useState("")
  const [amount, setAmount] = useState("")
  const [issued, setIssued] = useState(new Date().toISOString().slice(0, 10))
  const [sending, setSending] = useState(false)
  const [notice, setNotice] = useState<{ text: string; bad: boolean; tasks: boolean } | null>(null)
  const send = async (event: FormEvent) => {
    event.preventDefault()
    const amount_cents = cents(amount)
    if (amount_cents === null) { setNotice({ text: "Montant illisible : écrivez par exemple 82,50.", bad: true, tasks: false }); return }
    setSending(true)
    try {
      const sent = await submitDemoInvoice({ reference, supplier, amount_cents, issued_on: issued })
      setNotice({ text: invoiceNotice(sent), bad: false, tasks: sent.runs_finished > 0 })
      onSent()
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      const fields = e instanceof EngineError ? e.fields.map((f) => `${INVOICE_FIELD[f.path] ?? f.path} : ${f.message}`).join(" ; ") : ""
      const why = e instanceof EngineError && e.unknown ? "résultat inconnu ; renvoyer la même facture ne la compte pas deux fois"
        : e instanceof EngineError && e.code ? (INVOICE_REFUSED[e.code] ?? e.code) : describe(e)
      setNotice({ text: `Facture non prise en compte : ${why}${fields ? ` (${fields})` : ""}.`, bad: true, tasks: false })
    } finally { setSending(false) }
  }
  return (
    <form aria-label={`Facture d’exemple pour ${workflow}`} data-section="invoice" onSubmit={(e) => void send(e)} className="flex flex-col gap-3 rounded-xl border bg-card p-3.5">
      <div>
        <p className="m-0 font-medium">Facture d’exemple (synthétique)</p>
        <p className="m-0 text-meta text-muted-foreground">Activé : il tourne à chaque facture d’exemple envoyée ci-dessous.</p>
      </div>
      <div className="grid gap-2.5 @md:grid-cols-2 @4xl:grid-cols-1">
        <Field><FieldLabel htmlFor={`${workflow}-ref`}>Référence</FieldLabel><Input id={`${workflow}-ref`} required maxLength={40} value={reference} onChange={(e) => setReference(e.target.value)} /></Field>
        <Field><FieldLabel htmlFor={`${workflow}-sup`}>Fournisseur</FieldLabel><Input id={`${workflow}-sup`} required maxLength={80} value={supplier} onChange={(e) => setSupplier(e.target.value)} /></Field>
        <Field><FieldLabel htmlFor={`${workflow}-amt`}>Montant (€)</FieldLabel><Input id={`${workflow}-amt`} required inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} /></Field>
        <Field><FieldLabel htmlFor={`${workflow}-date`}>Date d’émission</FieldLabel><Input id={`${workflow}-date`} required type="date" value={issued} onChange={(e) => setIssued(e.target.value)} /></Field>
      </div>
      <Button type="submit" size="sm" className="self-start" data-action="invoice-send" disabled={sending}>Envoyer une facture d’exemple (synthétique)</Button>
      {notice && (
        <p role="status" className={notice.bad ? "m-0 text-meta text-destructive [overflow-wrap:anywhere]" : "m-0 text-meta text-muted-foreground"}>
          {notice.text}
          {notice.tasks && <> <a href="#taches" className="inline-flex items-center gap-1 text-info no-underline hover:underline">Ouvrir Travail<ArrowRightIcon aria-hidden className="size-3" /></a></>}
        </p>
      )}
    </form>
  )
}
