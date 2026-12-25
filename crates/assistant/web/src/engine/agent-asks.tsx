import { useCallback, useEffect, useRef, useState } from "react"
import { ShieldCheckIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Observed } from "../ui"
import { EngineError, answerAgentAsk, listAgentAsks, reasonOf, type AgentQuestion, type AgentAsks, type AgentDecision, type EngineTaskDetail } from "./api"
import { dateTimeFr } from "./task-words"

/** A question appears on the page this soon after the agent asks it. */
const POLL_MS = 4_000

const heading = "m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase"

/** What a running work was allowed or refused: from the host while it runs, then from its result. */
function decisionsOf(task: EngineTaskDetail, live: AgentDecision[]): Omit<AgentDecision, "task_id">[] {
  if (task.state === "running") return live.filter((d) => d.task_id === task.id)
  const kept = (task.result as { permissions?: unknown } | null | undefined)?.permissions
  return Array.isArray(kept) ? kept as AgentDecision[] : []
}

/** The permission questions of an outside agent's work, on its task's page, and what was answered. */
export function AgentAsksPanel({ task, onAnswered, onSignedOut }: { task: EngineTaskDetail; onAnswered: () => void; onSignedOut: () => void }) {
  const [read, setRead] = useState<AgentAsks>({ asks: [], decided: [] })
  const [busy, setBusy] = useState<string | null>(null)
  const [told, setTold] = useState<string | null>(null)
  const [unread, setUnread] = useState<string | null>(null)
  const [loaded, setLoaded] = useState(false)
  const [answered, setAnswered] = useState(false)
  const refocus = useRef(false)
  const section = useRef<HTMLElement>(null)
  const running = task.state === "running"
  const load = useCallback(async () => {
    try {
      setRead(await listAgentAsks(task.id))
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
  // The answered question's buttons are gone: the next one takes the focus, or the section.
  useEffect(() => {
    if (busy !== null || !refocus.current) return
    refocus.current = false
    const next = section.current?.querySelector<HTMLElement>("[data-ask]") ?? section.current?.querySelector<HTMLElement>("h2")
    next?.focus()
  }, [busy])
  const answer = async (ask: AgentQuestion, allow: boolean) => {
    setBusy(ask.id)
    setTold(null)
    try {
      await answerAgentAsk(ask, allow)
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setTold(e instanceof EngineError && e.told ? e.told : e instanceof EngineError && e.unknown
        ? "Résultat inconnu : la réponse a peut-être été reçue." : `Réponse non envoyée : ${reasonOf(e)}.`)
    }
    await load()
    refocus.current = true
    setAnswered(true)
    setBusy(null)
    onAnswered()
  }
  const asks = running ? read.asks.filter((a) => a.task_id === task.id) : []
  const decided = decisionsOf(task, read.decided)
  // Always there, so that a new question is announced; out of sight while there is nothing to see.
  const quiet = asks.length === 0 && decided.length === 0 && told === null && unread === null && !answered
  return (
    <section ref={section} aria-label="Autorisations" data-section="agent-asks" className={quiet ? "sr-only" : "flex min-w-0 flex-col gap-2"}>
      <h2 tabIndex={-1} className={heading}>Autorisations</h2>
      <p role="status" className={asks.length ? "m-0 font-medium" : "sr-only"}>
        {!running || !loaded ? "" : asks.length === 0 ? "Aucune demande n’attend votre accord."
          : asks.length === 1 ? "1 demande attend votre accord." : `${asks.length} demandes attendent votre accord.`}
      </p>
      {running && unread !== null && <p className="m-0 text-meta text-destructive">Demandes non relues ({unread}) : l’écran montre la dernière lecture réussie.</p>}
      {told !== null && <p role="alert" className="m-0 rounded-lg border border-destructive/40 bg-destructive/6 px-3 py-2 text-destructive [overflow-wrap:anywhere]">{told}</p>}
      {asks.map((ask) => (
        <div key={ask.id} data-ask={ask.id} tabIndex={-1} role="group" aria-label={`Autorisation demandée par ${ask.agent}`} className="flex min-w-0 flex-col gap-2 rounded-xl border border-warn bg-card p-4">
          <p className="m-0 flex items-center gap-2 font-medium"><ShieldCheckIcon aria-hidden className="size-4 shrink-0" />{ask.agent} attend votre accord</p>
          <Observed block label={`Appel demandé par ${ask.agent}`}>
            <span className="flex min-w-0 flex-col gap-2">
              {(ask.parts ?? []).map((part, i) => (
                <span key={i} className="flex min-w-0 flex-col gap-0.5">
                  <span className={heading}>{part.label}</span>
                  {/* Laid out whole: a cut would hide the end of a call while it can be allowed. */}
                  <pre className="m-0 rounded-md bg-muted px-2.5 py-1.5 font-mono text-meta whitespace-pre-wrap [overflow-wrap:anywhere]">{part.text}</pre>
                </span>
              ))}
            </span>
          </Observed>
          {ask.why_not && <p className="m-0 text-meta text-warn">{ask.why_not} : vous pouvez seulement refuser.</p>}
          {ask.masked && <p className="m-0 text-meta text-warn">Un secret est masqué ici : l’appel réel le contient.</p>}
          {ask.can_allow && ask.allow_name && <p className="m-0 text-meta [overflow-wrap:anywhere]">« Autoriser une fois » choisit l’option que l’agent appelle « {ask.allow_name} ».</p>}
          <p className="m-0 text-meta text-muted-foreground">Sans réponse avant le {dateTimeFr(ask.expires_at)} : refusé.</p>
          <div className="flex flex-wrap gap-2">
            {ask.can_allow && <Button className="min-h-11 sm:min-h-8" data-action="ask-allow" disabled={busy !== null} onClick={() => void answer(ask, true)}>Autoriser une fois</Button>}
            <Button variant="outline" className="min-h-11 sm:min-h-8" data-action="ask-refuse" disabled={busy !== null} onClick={() => void answer(ask, false)}>Refuser</Button>
          </div>
        </div>
      ))}
      {decided.length > 0 && (
        <div data-section="agent-permissions" className="flex flex-col gap-1">
          <h3 className={heading}>Autorisations demandées</h3>
          <ul className="m-0 flex list-none flex-col gap-0.5 p-0 text-meta">
            {decided.map((d, i) => <li key={i} className="[overflow-wrap:anywhere]">{d.allowed ? "Vous avez autorisé" : `Refusé · ${d.by}`} · {d.what}</li>)}
          </ul>
        </div>
      )}
    </section>
  )
}
