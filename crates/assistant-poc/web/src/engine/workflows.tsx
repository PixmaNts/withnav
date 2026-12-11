import { useCallback, useEffect, useState, type FormEvent } from "react"
import { ArrowClockwiseIcon, CloudSlashIcon, FlowArrowIcon, ClockCounterClockwiseIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { Page } from "../app"
import { H1, H2, Loading, Observed, Pill } from "../ui"
import { EngineError, INVOICE_KIND, getRun, getWorkflow, listWorkflows, recentRuns, submitDemoInvoice, type InvoiceResult, type RunDetail, type WorkflowDetail } from "./api"

type Load<T> = { status: "loading" } | { status: "ready"; data: T } | { status: "error"; error: string }

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))

/** A history opens this many newest runs of one workflow, read as one page. */
const HISTORY_RUNS = 20

/** Read `load` once, and again on `retry`; a 401 means this browser is no longer paired. */
function useRead<T>(load: () => Promise<T>, onSignedOut: () => void) {
  const [state, setState] = useState<Load<T>>({ status: "loading" })
  // `quiet` keeps what is shown until the new read arrives, so a form on the page keeps its state.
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
      <H1 sub="Les workflows du moteur, lus dans leur version active. Rien ne s’y modifie ; dans un foyer de démonstration, une facture d’exemple fait tourner les workflows qui l’attendent.">Workflows</H1>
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
              {load.data.map((w) => <li key={w.id} className="min-w-0"><WorkflowCard workflow={w} open={open === w.id} toggle={() => setOpen(open === w.id ? null : w.id)} onSent={() => void retry(true)} onSignedOut={onSignedOut} /></li>)}
            </ul>
          )}
      {open && <History key={open} workflow={open} onSignedOut={onSignedOut} />}
    </Page>
  )
}

const WORKFLOW_STATE: Record<string, string> = { enabled: "Actif", disabled: "Désactivé", invalid: "Invalide" }

const takesInvoices = (w: WorkflowDetail) =>
  w.state === "enabled" && w.subscriptions.some((s) => s.kind === INVOICE_KIND.kind && s.version === INVOICE_KIND.version)

function WorkflowCard({ workflow, open, toggle, onSent, onSignedOut }: { workflow: WorkflowDetail; open: boolean; toggle: () => void; onSent: () => void; onSignedOut: () => void }) {
  const historyId = `history-${workflow.id}`
  const invoices = takesInvoices(workflow)
  return (
    <article aria-label={workflow.id} className="flex flex-col gap-3 rounded-xl border bg-card p-4 shadow-xs">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="m-0 min-w-0 flex-1 font-mono text-body font-semibold [overflow-wrap:anywhere]">{workflow.id}</h3>
        <Pill tone={workflow.state === "enabled" ? "ok" : "warn"}>{WORKFLOW_STATE[workflow.state] ?? workflow.state}</Pill>
        {workflow.active_version !== undefined && <Pill>version {workflow.active_version}</Pill>}
      </div>
      {workflow.state === "enabled" && <p className="m-0 text-meta text-muted-foreground">{invoices ? "Activé : il tourne à chaque facture d’exemple envoyée ci-dessous." : "Activé, aucune exécution automatique pour l’instant."}</p>}
      {workflow.sentence ? <p className="m-0 [overflow-wrap:anywhere]">{workflow.sentence}</p>
        : workflow.active_version === undefined ? <p className="m-0 text-muted-foreground">Aucune version active : rien à lire.</p>
          : <p className="m-0 text-destructive">La définition de la version active est illisible : rien à montrer.</p>}
      {workflow.graph && <Graph id={workflow.id} graph={workflow.graph} />}
      {workflow.outputs.length > 0 && (
        <p className="m-0 text-meta text-muted-foreground">Sorties déclarées : {workflow.outputs.map((o) => `${o.name} (${o.type})`).join(", ")}</p>
      )}
      {workflow.failure_streak > 0 && <p className="m-0 text-meta text-destructive">{workflow.failure_streak} échec(s) consécutif(s) ; au troisième, le workflow est invalidé.</p>}
      {invoices && <InvoiceForm workflow={workflow.id} onSent={onSent} onSignedOut={onSignedOut} />}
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
  const tasks = runs === 1 ? "Sa tâche est dans Tâches." : "Leurs tâches sont dans Tâches."
  if (outcome === "admitted") {
    return runs === 0
      ? "Facture admise, mais son exécution n’a pas pu tourner : renvoyez la même facture pour la relancer."
      : `Facture admise : ${finished} ${runs === 1 ? "terminée" : "terminées"}. ${tasks}`
  }
  return runs === 0
    ? "Cette facture a déjà été envoyée : rien de nouveau."
    : `Cette facture a déjà été envoyée ; ${finished} ${runs === 1 ? "restée en attente est maintenant terminée" : "restées en attente sont maintenant terminées"}. Les tâches créées sont dans Tâches.`
}

/** A synthetic sample invoice: it runs every workflow subscribed to demo.invoice@1 once. */
function InvoiceForm({ workflow, onSent, onSignedOut }: { workflow: string; onSent: () => void; onSignedOut: () => void }) {
  const [reference, setReference] = useState("")
  const [supplier, setSupplier] = useState("")
  const [amount, setAmount] = useState("")
  const [issued, setIssued] = useState(new Date().toISOString().slice(0, 10))
  const [sending, setSending] = useState(false)
  const [notice, setNotice] = useState<{ text: string; bad: boolean } | null>(null)
  const send = async (event: FormEvent) => {
    event.preventDefault()
    const amount_cents = cents(amount)
    if (amount_cents === null) { setNotice({ text: "Montant illisible : écrivez par exemple 82,50.", bad: true }); return }
    setSending(true)
    try {
      const sent = await submitDemoInvoice({ reference, supplier, amount_cents, issued_on: issued })
      setNotice({ text: invoiceNotice(sent), bad: false })
      onSent()
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      const fields = e instanceof EngineError ? e.fields.map((f) => `${INVOICE_FIELD[f.path] ?? f.path} : ${f.message}`).join(" ; ") : ""
      const why = e instanceof EngineError && e.unknown ? "résultat inconnu ; renvoyer la même facture ne la compte pas deux fois"
        : e instanceof EngineError && e.code ? (INVOICE_REFUSED[e.code] ?? e.code) : describe(e)
      setNotice({ text: `Facture non prise en compte : ${why}${fields ? ` (${fields})` : ""}.`, bad: true })
    } finally { setSending(false) }
  }
  const field = "rounded-md border bg-background px-2 py-1"
  return (
    <form aria-label={`Facture d’exemple pour ${workflow}`} onSubmit={(e) => void send(e)} className="flex flex-col gap-2 border-t pt-3">
      <p className="m-0 text-meta font-medium">Facture d’exemple (synthétique)</p>
      <div className="grid gap-2 @md:grid-cols-2">
        <label className="flex flex-col gap-1 text-meta">Référence<input className={field} required maxLength={40} value={reference} onChange={(e) => setReference(e.target.value)} /></label>
        <label className="flex flex-col gap-1 text-meta">Fournisseur<input className={field} required maxLength={80} value={supplier} onChange={(e) => setSupplier(e.target.value)} /></label>
        <label className="flex flex-col gap-1 text-meta">Montant (€)<input className={field} required inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} /></label>
        <label className="flex flex-col gap-1 text-meta">Date d’émission<input className={field} required type="date" value={issued} onChange={(e) => setIssued(e.target.value)} /></label>
      </div>
      <div><Button type="submit" size="sm" disabled={sending}>Envoyer une facture d’exemple (synthétique)</Button></div>
      {notice && <p role="status" className={notice.bad ? "m-0 text-meta text-destructive [overflow-wrap:anywhere]" : "m-0 text-meta text-muted-foreground"}>{notice.text}</p>}
    </form>
  )
}
