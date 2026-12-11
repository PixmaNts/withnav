import { useCallback, useEffect, useState } from "react"
import { ArrowClockwiseIcon, CloudSlashIcon, FlowArrowIcon, ClockCounterClockwiseIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { Page } from "../app"
import { H1, H2, Loading, Observed, Pill } from "../ui"
import { EngineError, getRun, getWorkflow, listWorkflows, recentRuns, type RunDetail, type WorkflowDetail } from "./api"

type Load<T> = { status: "loading" } | { status: "ready"; data: T } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** A history opens this many newest runs of one workflow, read as one page. */
const HISTORY_RUNS = 20

/** Read `load` once, and again on `retry`; a 401 means this browser is no longer paired. */
function useRead<T>(load: () => Promise<T>, onSignedOut: () => void) {
  const [state, setState] = useState<Load<T>>({ status: "loading" })
  const read = useCallback(async () => {
    setState({ status: "loading" })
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

const loadWorkflows = async () => {
  const items = await listWorkflows()
  const details = await Promise.all(items.map((w) => getWorkflow(w.id)))
  return details.filter((d): d is WorkflowDetail => d !== null)
}

/** The engine's workflows: each one's sentence and graph from its pinned definition, and its own run history. */
export function EngineWorkflows({ onSignedOut }: { onSignedOut: () => void }) {
  const [load, retry] = useRead(loadWorkflows, onSignedOut)
  const [open, setOpen] = useState<string | null>(null)
  return (
    <Page wide>
      <H1 sub="Les workflows du moteur, lus dans leur version active. Lecture seule : rien ne peut encore être modifié ni lancé depuis cette page.">Workflows</H1>
      {load.status === "loading" ? <Loading rows={2} label="Lecture des workflows" />
        : load.status === "error" ? <Failed error={load.error} retry={() => void retry()} />
          : load.data.length === 0 ? (
            <Empty className="border">
              <EmptyHeader>
                <EmptyMedia variant="icon"><FlowArrowIcon /></EmptyMedia>
                <EmptyTitle>Aucun workflow</EmptyTitle>
                <EmptyDescription>Le moteur n’a encore aucun workflow.</EmptyDescription>
              </EmptyHeader>
            </Empty>
          ) : (
            <ul className="m-0 grid list-none items-start gap-3 p-0 @3xl:grid-cols-2">
              {load.data.map((w) => <li key={w.id} className="min-w-0"><WorkflowCard workflow={w} open={open === w.id} toggle={() => setOpen(open === w.id ? null : w.id)} /></li>)}
            </ul>
          )}
      {open && <History key={open} workflow={open} onSignedOut={onSignedOut} />}
    </Page>
  )
}

const WORKFLOW_STATE: Record<string, string> = { enabled: "Actif", disabled: "Désactivé", invalid: "Invalide" }

function WorkflowCard({ workflow, open, toggle }: { workflow: WorkflowDetail; open: boolean; toggle: () => void }) {
  const historyId = `history-${workflow.id}`
  return (
    <article aria-label={workflow.id} className="flex flex-col gap-3 rounded-xl border bg-card p-4 shadow-xs">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="m-0 min-w-0 flex-1 font-mono text-body font-semibold [overflow-wrap:anywhere]">{workflow.id}</h3>
        <Pill tone={workflow.state === "enabled" ? "ok" : "warn"}>{WORKFLOW_STATE[workflow.state] ?? workflow.state}</Pill>
        {workflow.active_version !== undefined && <Pill>version {workflow.active_version}</Pill>}
      </div>
      {workflow.state === "enabled" && <p className="m-0 text-meta text-muted-foreground">Activé, aucune exécution automatique pour l’instant.</p>}
      {workflow.sentence ? <p className="m-0 [overflow-wrap:anywhere]">{workflow.sentence}</p>
        : workflow.active_version === undefined ? <p className="m-0 text-muted-foreground">Aucune version active : rien à lire.</p>
          : <p className="m-0 text-destructive">La définition de la version active est illisible : rien à montrer.</p>}
      {workflow.graph && <Graph id={workflow.id} graph={workflow.graph} />}
      {workflow.outputs.length > 0 && (
        <p className="m-0 text-meta text-muted-foreground">Sorties déclarées : {workflow.outputs.map((o) => `${o.name} (${o.type})`).join(", ")}</p>
      )}
      {workflow.failure_streak > 0 && <p className="m-0 text-meta text-destructive">{workflow.failure_streak} échec(s) consécutif(s) ; au troisième, le workflow est invalidé.</p>}
      <div className="border-t pt-3">
        <Button variant="ghost" size="sm" className="text-accent-text" aria-label={`Historique de ${workflow.id}`} aria-expanded={open} aria-controls={historyId} onClick={toggle}>
          <ClockCounterClockwiseIcon aria-hidden />Historique
        </Button>
      </div>
    </article>
  )
}

/** The graph the server computed, drawn top to bottom: the trigger, then each step with the branch that leads to it. */
function Graph({ id, graph }: { id: string; graph: NonNullable<WorkflowDetail["graph"]> }) {
  return (
    <ol aria-label={`Graphe de ${id}`} className="m-0 flex list-none flex-col gap-1 rounded-lg border bg-background p-3 text-meta">
      {graph.nodes.map((node) => {
        const branches = graph.edges.filter((e) => e.to === node.id && e.label).map((e) => e.label)
        return node.kind === "trigger" ? (
          <li key={node.id} className="flex flex-wrap items-center gap-2"><span className="font-medium">Déclencheur</span><code className="font-mono">{node.label}</code></li>
        ) : (
          <li key={node.id} className="flex flex-wrap items-center gap-2">
            <span aria-hidden className="text-muted-foreground">↓ </span>
            {branches.length > 0 && <span className="text-muted-foreground">si {branches.join(" ou ")}</span>}
            <Pill>{node.kind}</Pill><code className="font-mono">{node.id}</code><span className="[overflow-wrap:anywhere]">{node.label}</span>
          </li>
        )
      })}
    </ol>
  )
}

const RUN_STATE: Record<string, string> = {
  held: "Retenue", queued: "En file", running: "En cours", waiting: "En attente", succeeded: "Réussie", failed: "Échouée",
  timed_out: "Délai dépassé", stopped: "Arrêtée", cancelled: "Annulée",
}
const EFFECT_STATE: Record<string, string> = {
  intent: "prévu", dispatching: "en cours d’envoi", sent: "parti", failed: "échoué", refused: "refusé", unknown: "issue inconnue",
}

const dateFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { dateStyle: "medium", timeStyle: "short" })
}

/** One workflow's runs, newest first, each with its path, outputs and effects. */
function History({ workflow, onSignedOut }: { workflow: string; onSignedOut: () => void }) {
  const loadRuns = useCallback(async () => {
    const { runs, more } = await recentRuns(workflow, HISTORY_RUNS)
    const details = await Promise.all(runs.map((r) => getRun(r.id)))
    return { runs: details.filter((d): d is RunDetail => d !== null), more }
  }, [workflow])
  const [load, retry] = useRead(loadRuns, onSignedOut)
  return (
    <section id={`history-${workflow}`} aria-label={`Historique de ${workflow}`} className="flex flex-col gap-3">
      <H2 count={load.status === "ready" ? load.data.runs.length : undefined}>Historique de <code className="font-mono">{workflow}</code></H2>
      {load.status === "ready" && load.data.more && <p className="m-0 text-meta text-muted-foreground">Les {HISTORY_RUNS} dernières exécutions, d’autres existent.</p>}
      {load.status === "loading" ? <Loading rows={1} label="Lecture de l’historique" />
        : load.status === "error" ? <Failed error={load.error} retry={() => void retry()} />
          : load.data.runs.length === 0 ? <p className="m-0 rounded-xl border border-dashed px-4 py-3 text-muted-foreground">Aucune exécution.</p>
            : <ol className="m-0 flex list-none flex-col gap-2 p-0">{load.data.runs.map((r) => <li key={r.id}><Run run={r} /></li>)}</ol>}
    </section>
  )
}

function Run({ run }: { run: RunDetail }) {
  const outputs = (
    <dl className="m-0 grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
      {run.outputs.map((o) => [<dt key={`${o.name}-n`} className="font-mono">{o.name}</dt>, <dd key={`${o.name}-v`} className="m-0"><code className="font-mono">{JSON.stringify(o.value)}</code></dd>])}
    </dl>
  )
  const external = run.outputs.some((o) => o.provenance === "external")
  return (
    <article aria-label={`Exécution ${run.id}`} className="flex flex-col gap-2 rounded-xl border bg-card p-3 text-meta">
      <div className="flex flex-wrap items-center gap-2">
        <Pill tone={run.state === "succeeded" ? "ok" : run.state === "failed" || run.state === "timed_out" ? "bad" : "muted"}>{RUN_STATE[run.state] ?? run.state}</Pill>
        {run.definition_version !== undefined && <Pill>version {run.definition_version}</Pill>}
        <code className="font-mono text-muted-foreground [overflow-wrap:anywhere]">{run.id}</code>
      </div>
      <p className="m-0 text-muted-foreground">
        {run.event_kind && <>Événement {run.event_kind}</>}{run.occurred_at && <> du {dateFr(run.occurred_at)}</>}
        {run.finished_at && <> · terminée le {dateFr(run.finished_at)}</>}{run.failure_cause && <> · cause : {run.failure_cause}</>}
      </p>
      <div className="flex flex-col gap-1">
        <h4 className="m-0 font-medium">Chemin</h4>
        <ol className="m-0 flex list-none flex-col gap-0.5 p-0">
          {run.path.map((s) => <li key={`${s.node_id}-${s.iteration}`}><code className="font-mono">{s.node_id}</code>{s.iteration > 0 && <> (tour {s.iteration})</>}{s.duration_ms !== undefined && <span className="text-muted-foreground"> · {s.duration_ms} ms</span>}</li>)}
          {run.truncated && <li className="text-muted-foreground">… chemin tronqué</li>}
        </ol>
      </div>
      {run.outputs.length > 0 && (
        <div className="flex flex-col gap-1">
          <h4 className="m-0 font-medium">Sorties</h4>
          {external ? <Observed label="Valeurs calculées à partir d’un événement externe" compact>{outputs}</Observed> : outputs}
        </div>
      )}
      <div className="flex flex-col gap-1">
        <h4 className="m-0 font-medium">Effets</h4>
        {run.effects.length === 0 ? <p className="m-0">Aucun effet : rien n’est sorti de l’assistant.</p>
          : <ul className="m-0 flex list-none flex-col gap-0.5 p-0">{run.effects.map((e) => <li key={`${e.node_id}-${e.iteration}-${e.attempt}`}><code className="font-mono">{e.node_id}</code> · {e.class} · {EFFECT_STATE[e.state] ?? e.state}</li>)}</ul>}
      </div>
    </article>
  )
}
