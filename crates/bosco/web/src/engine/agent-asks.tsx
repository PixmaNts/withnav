import { useCallback, useEffect, useState } from "react"
import { listQuestions, type OwnerQuestion } from "../extensions/client"
import { OutcomeLine, type Outcome } from "./proposed-definition"
import { QuestionRow } from "./question"
import { EngineError, reasonOf, type AgentDecision, type EngineTaskDetail } from "./api"

/** A question appears on the page this soon after the agent asks it. */
const POLL_MS = 4_000

const heading = "m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase"

/** What a running work was allowed or refused: from the host while it runs, then from its result. */
function decisionsOf(task: EngineTaskDetail, live: AgentDecision[]): Omit<AgentDecision, "task_id">[] {
  if (task.state === "running") return live.filter((d) => d.task_id === task.id)
  const kept = (task.result as { permissions?: unknown } | null | undefined)?.permissions
  return Array.isArray(kept) ? kept as AgentDecision[] : []
}

/** What became of one call he was asked about; only his own « no » is a refusal. */
const decidedFr = (d: Omit<AgentDecision, "task_id">) => d.allowed ? "Vous avez autorisé" : d.by === "vous" ? "Refusé · vous" : `Sans accord · ${d.by}`

/** The permission questions of an outside agent's work, on its task's page, and what was answered. */
export function AgentAsksPanel({ task, onAnswered, onSignedOut }: { task: EngineTaskDetail; onAnswered: () => void; onSignedOut: () => void }) {
  const [read, setRead] = useState<{ asks: OwnerQuestion[]; decided: AgentDecision[] }>({ asks: [], decided: [] })
  const [outcome, setOutcome] = useState<Outcome | null>(null)
  const [unread, setUnread] = useState<string | null>(null)
  const [loaded, setLoaded] = useState(false)
  const running = task.state === "running"
  const load = useCallback(async () => {
    try {
      const { items, decided } = await listQuestions(task.id)
      setRead({ asks: items, decided })
      setLoaded(true)
      setUnread(null)
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) onSignedOut()
      else setUnread(reasonOf(e))
    }
  }, [task.id, onSignedOut])
  useEffect(() => {
    if (!running) return
    void load()
    const timer = setInterval(() => void load(), POLL_MS)
    return () => clearInterval(timer)
  }, [running, load])
  const answered = (said: Outcome) => {
    setOutcome(said)
    void load()
    onAnswered()
  }
  const asks = running ? read.asks : []
  const decided = decisionsOf(task, read.decided)
  // Always there, so that a new question is announced; out of sight while there is nothing to see.
  const quiet = asks.length === 0 && decided.length === 0 && outcome === null && unread === null
  return (
    <section aria-label="Autorisations" data-section="agent-asks" className={quiet ? "sr-only" : "flex min-w-0 flex-col gap-2"}>
      <h2 className={heading}>Autorisations</h2>
      <p role="status" className={asks.length ? "m-0 font-medium" : "sr-only"}>
        {!running || !loaded ? "" : asks.length === 0 ? "Aucune demande n’attend votre accord."
          : asks.length === 1 ? "1 demande attend votre accord." : `${asks.length} demandes attendent votre accord.`}
      </p>
      {running && unread !== null && <p className="m-0 text-meta text-destructive">Demandes non relues ({unread}) : l’écran montre la dernière lecture réussie.</p>}
      {outcome && <OutcomeLine outcome={outcome} />}
      {asks.map((q) => <QuestionRow key={q.id} q={q} answered={answered} />)}
      {decided.length > 0 && (
        <div data-section="agent-permissions" className="flex flex-col gap-1">
          <h3 className={heading}>Autorisations demandées</h3>
          <ul className="m-0 flex list-none flex-col gap-0.5 p-0 text-meta">
            {decided.map((d, i) => <li key={i} className="[overflow-wrap:anywhere]">{decidedFr(d)} · {d.what}</li>)}
          </ul>
        </div>
      )}
    </section>
  )
}
