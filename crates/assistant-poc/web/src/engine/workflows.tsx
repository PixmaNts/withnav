import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react"
import { ArrowClockwiseIcon, ArrowLeftIcon, ArrowRightIcon, CaretRightIcon, CloudSlashIcon, FlowArrowIcon, LightningIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { useHashArg } from "../app"
import { Loading, Observed, Pill } from "../ui"
import {
  EngineError, INVOICE_KIND, getRun, getWorkflow, listWorkflows, recentRuns, submitDemoInvoice,
  type EngineCard, type InvoiceResult, type RunDetail, type RunItem, type WorkflowDetail, type WorkflowItem,
} from "./api"

type Load<T> = { status: "loading" } | { status: "ready"; data: T } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** A workflow's history opens this many newest runs, read as one page. */
const HISTORY_RUNS = 20

/** Read `load` once, and again on `read`; a 401 means this browser is no longer paired. */
function useRead<T>(load: () => Promise<T>, onSignedOut: () => void) {
  const [state, setState] = useState<Load<T>>({ status: "loading" })
  // `quiet` keeps what is shown until the new read arrives.
  const read = useCallback(async (quiet = false) => {
    if (!quiet) setState({ status: "loading" })
    try {
      setState({ status: "ready", data: await load() })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setState({ status: "error", error: describe(e) })
    }
  }, [load, onSignedOut])
  useEffect(() => { void read() }, [read])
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

/**
 * Workflows: the engine's workflows as a short overview (`#workflows`), each opening its own page (`#workflows/<id>`)
 * with what it does, its graph, its runs and, for one taking sample invoices, the form to send one. Nothing here
 * edits a workflow; a new one is proposed by the Coordinator and activated by the owner's card.
 */
export function EngineWorkflows({ onSignedOut, cards }: { onSignedOut: () => void; cards: EngineCard[] }) {
  const id = useHashArg()
  if (id) return <WorkflowPage key={id} id={id} onSignedOut={onSignedOut} />
  return <WorkflowList onSignedOut={onSignedOut} cards={cards} />
}

const WORKFLOW_STATE: Record<string, string> = { enabled: "Actif", disabled: "Désactivé", invalid: "Invalide" }
const STATE_TONE = (s: string) => (s === "enabled" ? "ok" : s === "invalid" ? "bad" : "warn")
const GROUPS: [string, string, string][] = [
  ["enabled", "Actifs", "ils tournent quand leur événement arrive"],
  ["invalid", "Invalides", "trois échecs de suite : ils ne tournent plus"],
  ["disabled", "Désactivés", "ils ne tournent pas"],
]

/** What starts a workflow, from its subscriptions. */
const triggerFr = (w: WorkflowItem) =>
  w.subscriptions.length === 0 ? "Aucun déclencheur : il ne tourne jamais seul"
    : `Quand ${w.subscriptions.map((s) => `${s.kind}@${s.version}`).join(" ou ")} arrive`

const takesInvoices = (w: WorkflowItem) =>
  w.state === "enabled" && w.subscriptions.some((s) => s.kind === INVOICE_KIND.kind && s.version === INVOICE_KIND.version)

function WorkflowList({ onSignedOut, cards }: { onSignedOut: () => void; cards: EngineCard[] }) {
  const [load, retry] = useRead(listWorkflows, onSignedOut)
  const proposals = cards.filter((c) => c.state === "pending" && c.change?.target_kind === "workflow")
  return (
    <div className="@container mx-auto flex w-full max-w-5xl flex-col gap-5 p-4 @3xl:p-6 @5xl:p-8">
      <header className="flex flex-col gap-1">
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Workflows</h1>
        <p className="m-0 text-muted-foreground">Les accords qui reviennent : ce qui se passe, quand, et avec quels droits. Ils se lisent ici dans leur version active ; un nouveau se propose au Coordinateur dans Conversation et ne s’active qu’avec votre accord.</p>
      </header>
      {proposals.length > 0 && (
        <section aria-labelledby="wf-proposed" className="flex flex-col gap-2">
          <h2 id="wf-proposed" className="m-0 flex items-baseline gap-2 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Proposés, en attente de votre accord<span className="num">{proposals.length}</span></h2>
          <ul className="m-0 list-none divide-y overflow-hidden rounded-xl border bg-card p-0">
            {proposals.map((c) => (
              <li key={c.id}>
                <a href="#aujourdhui" data-card-id={c.id} className="flex items-center gap-3 px-3.5 py-2.5 text-foreground no-underline hover:bg-foreground/4">
                  <span className="min-w-0 flex-1"><span className="block font-mono font-medium">{c.change!.target_id}</span><span className="block text-meta text-muted-foreground [overflow-wrap:anywhere]">{c.change!.sentence}</span></span>
                  <span className="text-meta text-info">Décider dans Aujourd’hui</span>
                </a>
              </li>
            ))}
          </ul>
        </section>
      )}
      {load.status === "loading" ? <Loading rows={2} label="Lecture des workflows" />
        : load.status === "error" ? <Failed error={load.error} retry={() => void retry()} />
          : load.data.length === 0 ? (
            <Empty className="border">
              <EmptyHeader>
                <EmptyMedia variant="icon"><FlowArrowIcon /></EmptyMedia>
                <EmptyTitle>Aucun workflow</EmptyTitle>
                <EmptyDescription>Le moteur n’a encore aucun workflow. Demandez-en un au Coordinateur : il vous le proposera comme une carte à approuver.</EmptyDescription>
              </EmptyHeader>
            </Empty>
          ) : (
            [...GROUPS, ...[...new Set(load.data.map((w) => w.state))].filter((s) => !GROUPS.some(([g]) => g === s)).map((s) => [s, s, ""] as [string, string, string])]
              .map(([state, label, aside]) => {
                const rows = load.data.filter((w) => w.state === state)
                if (rows.length === 0) return null
                return (
                  <section key={state} aria-labelledby={`wf-${state}`} className="flex flex-col gap-2">
                    <h2 id={`wf-${state}`} className="m-0 flex flex-wrap items-baseline gap-2 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
                      {label}<span className="num">{rows.length}</span>{aside && <span className="ml-auto text-meta font-normal tracking-normal normal-case">{aside}</span>}
                    </h2>
                    <ul aria-label={`Workflows ${label.toLowerCase()}`} className="m-0 list-none divide-y overflow-hidden rounded-xl border bg-card p-0">
                      {rows.map((w) => <li key={w.id}><WorkflowRow workflow={w} onSignedOut={onSignedOut} /></li>)}
                    </ul>
                  </section>
                )
              })
          )}
    </div>
  )
}

const RUN_STATE: Record<string, string> = {
  held: "Retenue", queued: "En file", running: "En cours", waiting: "En attente", succeeded: "Réussie", failed: "Échouée",
  timed_out: "Délai dépassé", stopped: "Arrêtée", cancelled: "Annulée",
}
const runTone = (s: string) => (s === "succeeded" ? "ok" : s === "failed" || s === "timed_out" ? "bad" : "muted")

const dateFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { dateStyle: "medium", timeStyle: "short" })
}

/** One workflow in the overview: its name, version, trigger, sentence and last run; it opens the workflow's page. */
function WorkflowRow({ workflow: w, onSignedOut }: { workflow: WorkflowItem; onSignedOut: () => void }) {
  const [last, setLast] = useState<RunItem | null | undefined>(undefined)
  useEffect(() => {
    let live = true
    recentRuns(w.id, 1).then((r) => { if (live) setLast(r.runs[0] ?? null) }, (e) => {
      if (e instanceof EngineError && e.status === 401) onSignedOut()
    })
    return () => { live = false }
  }, [w.id, onSignedOut])
  return (
    <a href={`#workflows/${encodeURIComponent(w.id)}`} data-workflow-id={w.id} aria-label={`${w.id} — ${WORKFLOW_STATE[w.state] ?? w.state}`}
      className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3.5 py-3 text-foreground no-underline hover:bg-foreground/4 focus-visible:bg-foreground/4">
      <span className="flex min-w-0 flex-[2_1_16rem] flex-col gap-0.5">
        <span className="flex items-center gap-2">
          <span aria-hidden className={cn("size-2 shrink-0 rounded-full", w.state === "enabled" ? "bg-ok" : w.state === "invalid" ? "bg-destructive" : "bg-muted-foreground/50")} />
          <span className="min-w-0 font-mono font-medium [overflow-wrap:anywhere]">{w.id}</span>
          {w.active_version !== undefined && <span className="font-mono text-[11px] text-muted-foreground">v{w.active_version}</span>}
        </span>
        <span className="pl-4 text-meta text-muted-foreground [overflow-wrap:anywhere]">{triggerFr(w)}</span>
      </span>
      <span className="min-w-0 flex-[2_1_14rem] text-meta [overflow-wrap:anywhere] line-clamp-2">{w.sentence ?? <span className="text-muted-foreground">Phrase indisponible</span>}</span>
      <span className="flex flex-[1_1_9rem] items-center justify-end gap-2 text-meta text-muted-foreground @max-[40rem]:justify-start">
        {last === undefined ? "…" : last === null ? "Aucune exécution" : <><Pill tone={runTone(last.state)}>{RUN_STATE[last.state] ?? last.state}</Pill>{dateFr(last.finished_at ?? last.occurred_at)}</>}
      </span>
      <CaretRightIcon aria-hidden className="size-4 text-muted-foreground @max-[40rem]:hidden" />
    </a>
  )
}

type Tab = "workflow" | "runs"

/** One workflow's page: what it does and its graph, its runs, and the sample invoice form when it takes them. */
function WorkflowPage({ id, onSignedOut }: { id: string; onSignedOut: () => void }) {
  const loadOne = useCallback(() => getWorkflow(id), [id])
  const [load, retry] = useRead(loadOne, onSignedOut)
  const [tab, setTab] = useState<Tab>("workflow")
  // Bumped after a sample invoice is sent, so the runs are read again.
  const [runsRevision, setRunsRevision] = useState(0)
  useEffect(() => { document.getElementById("contenu")?.scrollTo?.({ top: 0 }) }, [id])
  const back = <a href="#workflows" data-action="workflow-back" className="inline-flex min-h-9 items-center gap-1.5 self-start rounded-md px-1.5 text-muted-foreground no-underline hover:bg-muted hover:text-foreground"><ArrowLeftIcon aria-hidden />Workflows</a>
  if (load.status === "loading") return <div className="mx-auto w-full max-w-5xl p-4 @3xl:p-6">{back}<Loading rows={3} label="Lecture du workflow" /></div>
  if (load.status === "error") return <div className="mx-auto flex w-full max-w-5xl flex-col gap-3 p-4 @3xl:p-6">{back}<Failed error={load.error} retry={() => void retry()} /></div>
  const w = load.data
  if (!w) return (
    <div className="mx-auto flex w-full max-w-5xl flex-col gap-3 p-4 @3xl:p-6">
      {back}
      <p role="alert" className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">Le moteur n’a pas de workflow « {id} ».</p>
    </div>
  )
  const invoices = takesInvoices(w)
  return (
    <article aria-labelledby="wf-title" data-workflow-id={w.id} className="@container mx-auto flex w-full max-w-6xl flex-col gap-4 p-4 @3xl:p-6">
      {back}
      <header className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <h1 id="wf-title" className="m-0 font-mono text-title font-semibold tracking-tight [overflow-wrap:anywhere]">{w.id}</h1>
          <Pill tone={STATE_TONE(w.state)}>{WORKFLOW_STATE[w.state] ?? w.state}</Pill>
          {w.active_version !== undefined && <Pill>version {w.active_version}</Pill>}
        </div>
        <p className="m-0 flex items-center gap-1.5 text-meta text-muted-foreground"><LightningIcon aria-hidden className="size-3.5" />{triggerFr(w)}</p>
        {w.state === "enabled" && <p className="m-0 text-meta text-muted-foreground">{invoices ? "Activé : il tourne à chaque facture d’exemple envoyée ci-dessous." : "Activé, aucune exécution automatique pour l’instant."}</p>}
        {w.failure_streak > 0 && <p className="m-0 text-meta text-destructive">{w.failure_streak} échec(s) consécutif(s) ; au troisième, le workflow est invalidé.</p>}
      </header>
      <div className="grid items-start gap-5 @4xl:grid-cols-[minmax(0,1fr)_20rem]">
        <Tabs value={tab} onValueChange={(v) => { if (v === "workflow" || v === "runs") setTab(v) }} className="min-w-0 gap-3">
          <TabsList aria-label="Vue du workflow">
            <TabsTrigger value="workflow" data-action="workflow-tab">Workflow</TabsTrigger>
            <TabsTrigger value="runs" data-action="runs-tab">Exécutions</TabsTrigger>
          </TabsList>
          <TabsContent value="workflow" className="flex flex-col gap-3">
            {w.sentence ? <p className="m-0 text-lead [overflow-wrap:anywhere]">{w.sentence}</p>
              : w.active_version === undefined ? <p className="m-0 text-muted-foreground">Aucune version active : rien à lire.</p>
                : <p className="m-0 text-destructive">La définition de la version active est illisible : rien à montrer.</p>}
            {w.graph && <Graph id={w.id} graph={w.graph} />}
            {w.outputs.length > 0 && <p className="m-0 text-meta text-muted-foreground">Sorties déclarées : {w.outputs.map((o) => `${o.name} (${o.type})`).join(", ")}</p>}
          </TabsContent>
          <TabsContent value="runs">
            <History key={runsRevision} workflow={w.id} onSignedOut={onSignedOut} />
          </TabsContent>
        </Tabs>
        <aside aria-label="Autour du workflow" className="flex min-w-0 flex-col gap-4">
          {invoices && <InvoiceForm workflow={w.id} onSent={() => { setRunsRevision((n) => n + 1); void retry(true) }} onSignedOut={onSignedOut} />}
          <p className="m-0 rounded-xl border bg-card p-3.5 text-meta text-muted-foreground">Rien ne se modifie ici. Pour un nouveau workflow, demandez-le au Coordinateur dans Conversation : il vous le propose comme une carte, et rien ne s’active sans votre accord.</p>
        </aside>
      </div>
    </article>
  )
}

const NODE_FR: Record<string, string> = { trigger: "Déclencheur", output: "Sortie", task: "Tâche", condition: "Condition", wait: "Attente", call: "Appel" }

/** The graph the server computed, drawn top to bottom: the trigger, then each step with the branch that leads to it. */
function Graph({ id, graph }: { id: string; graph: NonNullable<WorkflowDetail["graph"]> }) {
  return (
    <ol aria-label={`Graphe de ${id}`} className="m-0 flex list-none flex-col p-0">
      {graph.nodes.map((node, i) => {
        const branches = graph.edges.filter((e) => e.to === node.id && e.label).map((e) => e.label)
        const last = i === graph.nodes.length - 1
        return (
          <li key={node.id} data-node-kind={node.kind} className="grid grid-cols-[1.75rem_minmax(0,1fr)] gap-3">
            <span aria-hidden className="flex flex-col items-center">
              <span className={cn("mt-1 grid size-6 place-items-center rounded-full border text-[10px] font-semibold", node.kind === "trigger" ? "border-primary bg-tint text-accent-text" : "bg-card text-muted-foreground")}>{i + 1}</span>
              {!last && <span className="w-px flex-1 bg-border" />}
            </span>
            <div className="flex min-w-0 flex-col gap-0.5 pb-4">
              <span className="font-mono text-[10.5px] tracking-wider text-muted-foreground uppercase">{NODE_FR[node.kind] ?? node.kind}{branches.length > 0 && <> · si {branches.join(" ou ")}</>}</span>
              {node.kind === "trigger" ? <code className="font-mono font-medium [overflow-wrap:anywhere]">{node.label}</code>
                : <><span className="font-medium [overflow-wrap:anywhere]">{node.label}</span><code className="font-mono text-meta text-muted-foreground [overflow-wrap:anywhere]">{node.id}</code></>}
            </div>
          </li>
        )
      })}
    </ol>
  )
}

const EFFECT_STATE: Record<string, string> = {
  intent: "prévu", dispatching: "en cours d’envoi", sent: "parti", failed: "échoué", refused: "refusé", unknown: "issue inconnue",
}

/** One workflow's runs, newest first; each opens its path, outputs and effects on demand. */
function History({ workflow, onSignedOut }: { workflow: string; onSignedOut: () => void }) {
  const loadRuns = useCallback(() => recentRuns(workflow, HISTORY_RUNS), [workflow])
  const [load, retry] = useRead(loadRuns, onSignedOut)
  return (
    <section aria-label={`Historique de ${workflow}`} className="flex flex-col gap-2">
      <p className="m-0 text-meta text-muted-foreground">Une exécution explique un passage ; le travail qu’elle a créé se trouve dans Travail.</p>
      {load.status === "ready" && load.data.more && <p className="m-0 text-meta text-muted-foreground">Les {HISTORY_RUNS} dernières exécutions, d’autres existent.</p>}
      {load.status === "loading" ? <Loading rows={1} label="Lecture de l’historique" />
        : load.status === "error" ? <Failed error={load.error} retry={() => void retry()} />
          : load.data.runs.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune exécution.</p>
            : <ol className="m-0 list-none divide-y overflow-hidden rounded-xl border bg-card p-0">{load.data.runs.map((r) => <li key={r.id}><RunRow run={r} onSignedOut={onSignedOut} /></li>)}</ol>}
    </section>
  )
}

function RunRow({ run, onSignedOut }: { run: RunItem; onSignedOut: () => void }) {
  const [open, setOpen] = useState(false)
  const [detail, setDetail] = useState<Load<RunDetail | null> | null>(null)
  const toggle = () => {
    setOpen((v) => !v)
    if (detail) return
    setDetail({ status: "loading" })
    getRun(run.id).then((d) => setDetail({ status: "ready", data: d }), (e) => {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setDetail({ status: "error", error: describe(e) })
    })
  }
  return (
    <div className="flex flex-col">
      <button type="button" aria-expanded={open} data-action="run-open" data-run-id={run.id} onClick={toggle}
        className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3.5 py-2.5 text-left hover:bg-foreground/4">
        <CaretRightIcon aria-hidden className={cn("size-3.5 shrink-0 text-muted-foreground transition-transform motion-reduce:transition-none", open && "rotate-90")} />
        <Pill tone={runTone(run.state)}>{RUN_STATE[run.state] ?? run.state}</Pill>
        <span className="min-w-0 flex-[1_1_12rem] text-meta [overflow-wrap:anywhere]">{run.event_kind ?? "événement inconnu"}{run.occurred_at && <> · {dateFr(run.occurred_at)}</>}</span>
        {run.definition_version !== undefined && <span className="font-mono text-[11px] text-muted-foreground">v{run.definition_version}</span>}
      </button>
      {open && (
        <div className="border-t bg-background/60 px-3.5 py-3">
          {!detail || detail.status === "loading" ? <p className="m-0 text-meta text-muted-foreground">Lecture de l’exécution…</p>
            : detail.status === "error" ? <p role="alert" className="m-0 text-meta text-destructive">Exécution illisible : {detail.error}.</p>
              : detail.data === null ? <p className="m-0 text-meta text-muted-foreground">Le moteur n’a plus cette exécution.</p>
                : <Run run={detail.data} />}
        </div>
      )}
    </div>
  )
}

function Run({ run }: { run: RunDetail }) {
  const outputs = (
    <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5">
      {run.outputs.map((o) => [<dt key={`${o.name}-n`} className="font-mono">{o.name}</dt>, <dd key={`${o.name}-v`} className="m-0 [overflow-wrap:anywhere]"><code className="font-mono">{JSON.stringify(o.value)}</code></dd>])}
    </dl>
  )
  const external = run.outputs.some((o) => o.provenance === "external")
  return (
    <article aria-label={`Exécution ${run.id}`} className="flex flex-col gap-2 text-meta">
      <p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">
        <code className="font-mono">{run.id}</code>
        {run.finished_at && <> · terminée le {dateFr(run.finished_at)}</>}{run.failure_cause && <> · cause : {run.failure_cause}</>}
      </p>
      <Part title="Chemin">
        <ol className="m-0 flex list-none flex-col gap-0.5 p-0">
          {run.path.map((s) => <li key={`${s.node_id}-${s.iteration}`}><code className="font-mono">{s.node_id}</code>{s.iteration > 0 && <> (tour {s.iteration})</>}{s.duration_ms !== undefined && <span className="text-muted-foreground"> · {s.duration_ms} ms</span>}</li>)}
          {run.truncated && <li className="text-muted-foreground">… chemin tronqué</li>}
        </ol>
      </Part>
      {run.outputs.length > 0 && <Part title="Sorties">{external ? <Observed label="Valeurs calculées à partir d’un événement externe" compact>{outputs}</Observed> : outputs}</Part>}
      <Part title="Effets">
        {run.effects.length === 0 ? <p className="m-0">Aucun effet : rien n’est sorti de l’assistant.</p>
          : <ul className="m-0 flex list-none flex-col gap-0.5 p-0">{run.effects.map((e) => <li key={`${e.node_id}-${e.iteration}-${e.attempt}`}><code className="font-mono">{e.node_id}</code> · {e.class} · {EFFECT_STATE[e.state] ?? e.state}</li>)}</ul>}
      </Part>
    </article>
  )
}

function Part({ title, children }: { title: string; children: ReactNode }) {
  return <div className="flex flex-col gap-1"><h4 className="m-0 font-medium">{title}</h4>{children}</div>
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
        <p className="m-0 text-meta text-muted-foreground">Elle fait tourner une fois chaque workflow qui attend une facture.</p>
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
