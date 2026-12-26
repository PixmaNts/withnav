import { useEffect, useId, useRef, useState, type CSSProperties, type DragEvent } from "react"
import { ArrowsLeftRightIcon, CaretDownIcon, LockSimpleIcon, PlayIcon, QuotesIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { EngineError, editTask, editable, getTask, reasonOf, type EngineTask, type EngineTaskDetail, type TaskPatch, type AgentQuestion } from "./api"
import { colorOf, nameOf } from "./persona"
import { TaskStartDialog, TaskTurnWatch } from "./task-start"
import { TaskWaitDialog } from "./task-wait"
import { KIND_FR, StateBadge, afterWords, canLaunch, canStartWait, dateFr, dayOf, dueSoon, isClosed, manualWait, nextMove, partyFr, partyInline, personaTask, relaunchRefusal, startedByWords, startCandidate, stateFr, taskHref, waitingPairs, waitingPairsLine } from "./task-words"

/**
 * Travail as a board: four columns read from the engine's seven
 * states, a tag for who moves next, filters by person, drag and drop, and a « Déplacer… » menu for keyboard and touch.
 * All moves use a revision-checked task edit. Putting a task on hold requires a reason; running work and automatic waits
 * without structured pairs stay locked, while a workflow's structured wait may be closed or sent back to to-do.
 */

type ColumnId = "todo" | "running" | "waiting" | "closed"

type Column = { id: ColumnId; name: string; hint: string; color: string; locked?: boolean }
const COLUMNS: Column[] = [
  { id: "todo", name: "À faire", hint: "À traiter ou à débloquer, par vous ou un persona.", color: "var(--wn-ac)" },
  { id: "running", name: "En cours", hint: "Un persona y travaille dans sa conversation.", color: "var(--nav)", locked: true },
  { id: "waiting", name: "En attente", hint: "Mise en attente par vous, ou en attente d’un événement.", color: "var(--wn-or)" },
  { id: "closed", name: "Fait", hint: "Terminé ou annulé.", color: "var(--wn-gr)" },
]
/** How many closed cards show before « Tout afficher ». */
const CLOSED_SHOWN = 4

/** The column of a state. Blocked and failed work stays « À faire »: it needs someone, and its badge says why. */
function columnOf(t: EngineTask): ColumnId {
  if (t.state === "running") return "running"
  if (t.state === "waiting") return "waiting"
  if (isClosed(t)) return "closed"
  return "todo"
}

/** Board filters use the next actor, not the assignee, until a card is closed. */
function actorOf(t: EngineTask): string {
  if (t.state === "failure" && editable(t)) return "owner"
  // The task list does not report who can unblock a persona's task. The detail may explain why it is blocked.
  if (t.state === "blocked" && t.assignee.kind !== "owner") return "blocked"
  if (t.state === "waiting") return manualWait(t) ? "owner" : "event"
  return partyKey(t.assignee)
}
const partyKey = (p: EngineTask["assignee"]) => p.kind === "owner" ? "owner" : p.kind === "persona" && p.id ? `persona:${p.id}` : p.kind === "unassigned" ? "nobody" : `${p.kind}:${p.id ?? ""}`

function actorName(key: string): string {
  if (key === "owner") return "Vous"
  if (key === "event") return "Un événement"
  if (key === "blocked") return "À déterminer"
  if (key === "nobody") return "Personne"
  if (key.startsWith("persona:")) return nameOf(key.slice("persona:".length))
  const [kind, id] = key.split(":")
  return partyFr({ kind, id: id || undefined })
}
function actorColor(key: string): string {
  if (key === "owner") return "var(--wn-tx)"
  if (key === "event" || key === "blocked") return "var(--wn-or)"
  if (key.startsWith("persona:")) return colorOf(key.slice("persona:".length))
  return "var(--wn-mu)"
}
function tagStyle(key: string): CSSProperties {
  if (key === "owner") return { background: "var(--wn-tx)", color: "var(--wn-bg)" }
  return { background: `color-mix(in srgb, ${actorColor(key)} 20%, var(--wn-sf))` }
}

/** One move the owner may make on a card: the column it lands in, and the state sent. */
type Move = { to: ColumnId; state: NonNullable<TaskPatch["state"]>; label: string }

function movesFor(t: EngineTask): Move[] {
  const workflowWait = !!waitingPairs(t)
  if (!editable(t) && !manualWait(t) && !workflowWait) return []
  const moves: Move[] = []
  if (canStartWait(t)) moves.push({ to: "waiting", state: "waiting", label: "En attente : saisir un motif" })
  if (t.state === "todo" || t.state === "blocked" || manualWait(t) || workflowWait) moves.push({ to: "closed", state: "done", label: "Fait : terminer" })
  // Work given to an outside agent is never asked of it again. A failed persona task is
  // relaunched through its confirmation, never reopened to todo first.
  const failedPersona = t.state === "failure" && personaTask(t)
  if (t.state !== "todo" && !t.agent && !failedPersona) moves.push({ to: "todo", state: "todo", label: isClosed(t) || t.state === "failure" ? "À faire : rouvrir" : "À faire : remettre à faire" })
  if (t.state !== "cancelled" && t.state !== "done") moves.push({ to: "closed", state: "cancelled", label: "Fait : annuler la tâche" })
  return moves
}

function lockedReason(t: EngineTask): string | null {
  if (t.kind !== "task") return "Seules les tâches ordinaires se déplacent ici."
  if (t.state === "running" && t.agent) return "Un agent extérieur y travaille : arrêtez-la depuis sa fiche."
  if (t.state === "running") return "Cette tâche est liée à une conversation en cours."
  if (t.state === "waiting" && !manualWait(t) && !waitingPairs(t)) return "Attente automatique : cette tâche ne bouge qu’à l’arrivée de l’événement qu’elle attend."
  return null
}

// An imprecise drop on the closed column must never cancel a task. Cancellation requires a named action.
function dropMove(task: EngineTask, to: ColumnId): Move | undefined {
  if (columnOf(task) === to) return undefined
  return movesFor(task).find((m) => m.to === to && m.state !== "cancelled")
}

function refusalOf(t: EngineTask, to: ColumnId): string | null {
  if (columnOf(t) === to || dropMove(t, to)) return null
  const locked = lockedReason(t)
  if (locked) return locked
  if (to === "running") return "« En cours » est la colonne des personas : une tâche y entre quand un persona la prend dans sa conversation."
  if (to === "waiting") return "Seule une tâche à faire peut être mise en attente."
  return "Une tâche échouée se remet à faire ou s’annule depuis « Déplacer… »."
}

type Notice = { tone: "ok" | "bad"; text: string; reread?: string }

type Props = { tasks: EngineTask[]; asks?: AgentQuestion[]; personas: string[]; reread: () => void; onSignedOut: () => void }

/** Who-filter: survives a visit to a task's detail and back. */
let boardWho = "all"
let closedAll = false

export function WorkBoard({ tasks, asks, personas, reread, onSignedOut }: Props) {
  const [who, setWhoState] = useState(boardWho)
  const setWho = (w: string) => { boardWho = w; setWhoState(w) }
  const [allClosed, setAllClosedState] = useState(closedAll)
  const setAllClosed = (v: boolean) => { closedAll = v; setAllClosedState(v) }
  const boardId = useId()
  const board = useRef<HTMLDivElement>(null)
  const [drag, setDrag] = useState<EngineTask | null>(null)
  const [over, setOver] = useState<ColumnId | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const inFlight = useRef(false)
  const [verify, setVerify] = useState(() => new Map<string, number>())
  const [notice, setNotice] = useState<Notice | null>(null)
  const [wait, setWait] = useState<EngineTask | null>(null)
  const [start, setStart] = useState<EngineTask | null>(null)
  const [focus, setFocus] = useState<{ id: string; target: ColumnId; reread?: boolean } | null>(null)
  // A move or reread the server confirmed, shown until the board's next read carries that revision or a later one.
  const [saved, setSaved] = useState(() => new Map<string, EngineTaskDetail | null>())
  const [following, setFollowing] = useState(() => new Set<string>())
  const shown = tasks.flatMap<EngineTask | EngineTaskDetail>((t) => {
    const newest = saved.get(t.id)
    if (newest === null) return []
    return [newest && newest.revision >= t.revision ? newest : t]
  })
  const needsRead = (t: EngineTask) => t.revision <= (verify.get(t.id) ?? -1)
  useEffect(() => {
    if (!focus) return
    const link = Array.from(board.current?.querySelectorAll<HTMLAnchorElement>("[data-board-task-link]") ?? []).find((a) => a.dataset.boardTaskLink === focus.id)
    const reread = focus.reread ? link?.closest("article")?.querySelector<HTMLElement>('[data-action="board-card-reread"]') : null
    const target = reread ?? link ?? board.current?.querySelector<HTMLElement>(`[data-column="${focus.target}"] h2`)
    target?.focus()
    setFocus(null)
  }, [focus])

  const open = shown.filter((t) => !isClosed(t))
  const keys = [...new Set(["owner", ...personas.map((p) => `persona:${p}`), ...shown.map(actorOf)])]
  const count = (k: string) => open.filter((t) => actorOf(t) === k).length
  const selected = keys.includes(who) ? who : "all"
  const visible = shown.filter((t) => selected === "all" || actorOf(t) === selected)

  const reload = async (id: string) => {
    if (inFlight.current) return
    inFlight.current = true
    setBusy(id)
    try {
      const task = await getTask(id)
      setSaved((previous) => new Map(previous).set(id, task))
      setVerify((previous) => { const next = new Map(previous); next.delete(id); return next })
      setNotice({ tone: "ok", text: task ? `« ${task.title} » a été relue.` : "Cette tâche n’existe plus." })
      if (task) setFocus({ id, target: columnOf(task) })
      else board.current?.querySelector<HTMLButtonElement>('[data-filter="all"]')?.focus()
      reread()
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setNotice({ tone: "bad", text: "Impossible de relire la tâche. Aucun déplacement n’a été retenté.", reread: id })
    } finally { inFlight.current = false; setBusy(null) }
  }

  const move = async (t: EngineTask, m: Move, restoreFocus = false) => {
    if (inFlight.current || needsRead(t)) return
    if (m.state === "waiting") { setNotice(null); setWait(t); return }
    inFlight.current = true
    setBusy(t.id)
    setNotice(null)
    try {
      const done = await editTask(t, { state: m.state })
      setSaved((s) => new Map(s).set(t.id, done))
      setNotice({ tone: "ok", text: `« ${done.title} » : ${stateFr(done.state).toLowerCase()}.` })
      if (restoreFocus && board.current?.contains(document.activeElement)) setFocus({ id: t.id, target: columnOf(done) })
      reread()
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      if (e instanceof EngineError && (e.status === 412 || e.code === "task_changed" || e.unknown || e.status === 404)) {
        const text = e.unknown ? `Résultat inconnu : « ${t.title} » a peut-être été déplacée.` : e.status === 404 ? `« ${t.title} » est introuvable. Rien n’a été déplacé.` : `« ${t.title} » a changé depuis sa lecture. Rien n’a été déplacé.`
        setVerify((previous) => new Map(previous).set(t.id, t.revision))
        setNotice({ tone: "bad", text: `${text} Relisez la tâche avant de réessayer.`, reread: t.id })
        if (restoreFocus && board.current?.contains(document.activeElement)) setFocus({ id: t.id, target: columnOf(t), reread: true })
        reread()
      }
      else if (e instanceof EngineError && (e.code === "transition_refused" || e.code === "invalid")) setNotice({ tone: "bad", text: `Refusé : ${e.fields[0]?.message || "cette tâche ne se déplace pas d’ici"}. Rien n’a été déplacé.` })
      else setNotice({ tone: "bad", text: `Non déplacé : ${reasonOf(e)}.` })
    } finally { inFlight.current = false; setBusy(null) }
  }
  const dropOn = (to: ColumnId) => {
    setDrag(null); setOver(null)
    if (!drag || columnOf(drag) === to || inFlight.current || needsRead(drag)) return
    const refused = refusalOf(drag, to)
    if (refused) { setNotice({ tone: "bad", text: refused }); return }
    const m = dropMove(drag, to)
    if (m) {
      if (m.state === "waiting") Array.from(board.current?.querySelectorAll<HTMLAnchorElement>("[data-board-task-link]") ?? []).find((a) => a.dataset.boardTaskLink === drag.id)?.focus()
      void move(drag, m)
    }
  }

  return (
    <div ref={board} className="flex min-w-0 flex-col gap-3" data-section="work-board">
      <div role="group" aria-label="Filtrer par prochaine étape, compte des tâches ouvertes" className="flex flex-wrap gap-1.5">
        <Chip on={selected === "all"} onClick={() => setWho("all")} label="Tout le monde" n={open.length} />
        {keys.map((k) => <Chip key={k} on={selected === k} onClick={() => setWho(selected === k ? "all" : k)} label={actorName(k)} n={count(k)} color={actorColor(k)} filter={k} />)}
      </div>
      {notice && <div className={cn("flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg px-3 py-2 text-sm", notice.tone === "ok" ? "bg-tint text-accent-text" : "border border-destructive/40 bg-destructive/6 text-destructive")}>
        <p role={notice.tone === "bad" ? "alert" : "status"} className="m-0 min-w-0 [overflow-wrap:anywhere]">{notice.text}</p>
        {notice.reread && <button type="button" data-action="board-reread" className="min-h-8 underline underline-offset-4" aria-disabled={!!busy} onClick={() => { if (notice.reread) void reload(notice.reread) }}>Relire la tâche</button>}
      </div>}
      <div role="region" aria-label="Tableau" className="grid grid-cols-1 items-start gap-3 @min-[34rem]:grid-cols-2 @min-[55rem]:grid-cols-4">
        {COLUMNS.map((col) => {
          const inCol = visible.filter((t) => columnOf(t) === col.id)
            .map((t, i) => ({ t, i }))
            .sort((a, b) => col.id === "closed" ? a.i - b.i : nextMove(a.t).rank - nextMove(b.t).rank || (a.t.due_at ?? "\uffff").localeCompare(b.t.due_at ?? "\uffff") || a.i - b.i)
            .map(({ t }) => t)
          const cards = col.id === "closed" && !allClosed ? inCol.slice(0, CLOSED_SHOWN) : inCol
          const refusal = drag && over === col.id ? refusalOf(drag, col.id) : null
          const acceptsDrop = !!drag && !!dropMove(drag, col.id)
          return (
            <section key={col.id} aria-labelledby={`${boardId}-${col.id}`} data-column={col.id} data-locked={!!col.locked || undefined} data-over={(over === col.id && acceptsDrop) || undefined} data-refused={!!refusal || undefined}
              className={cn("flex min-w-0 flex-col gap-1.5 rounded-xl border p-2.5 transition-colors duration-150 motion-reduce:transition-none @min-[55rem]:min-h-48",
                "bg-[color-mix(in_srgb,var(--wn-pn)_70%,var(--wn-bg))]",
                "data-over:border-primary data-over:bg-tint data-refused:border-destructive data-refused:bg-destructive/8")}
              onDragOver={(e) => { if (!drag) return; e.preventDefault(); if (e.dataTransfer) e.dataTransfer.dropEffect = acceptsDrop ? "move" : "none"; if (over !== col.id) setOver(col.id) }}
              onDragLeave={(e) => { if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return; if (over === col.id) setOver(null) }}
              onDrop={(e) => { if (!drag) return; e.preventDefault(); dropOn(col.id) }}>
              <h2 id={`${boardId}-${col.id}`} tabIndex={-1} className="m-0 flex flex-wrap items-center gap-x-2 gap-y-1 rounded px-0.5 pt-0.5 text-sm font-semibold">
                <span aria-hidden className="size-2 shrink-0 rounded-[3px]" style={{ background: col.color }} />
                {col.name}
                <span className="num font-normal text-muted-foreground"><span className="sr-only"> · </span>{inCol.length}</span>
                {col.locked && <span className="ml-auto inline-flex items-center gap-1 text-[11px] font-normal text-muted-foreground"><LockSimpleIcon aria-hidden className="size-3" />Personas uniquement</span>}
              </h2>
              <p className="m-0 mx-0.5 mb-1 text-[11.5px] leading-snug text-muted-foreground">{col.hint}{breakdown(inCol, col.id)}</p>
              {refusal && <p className="m-0 px-0.5 text-xs text-destructive">{refusal}</p>}
              {cards.length > 0 && (
                <ul role="list" aria-label={col.name} className="m-0 flex list-none flex-col gap-2 p-0">
                  {cards.map((t) => (
                    <li key={t.id}>
                      <Card task={t} asking={asks?.some((a) => a.task_id === t.id)} unavailable={!!busy} busy={busy === t.id} needsRead={needsRead(t)} dragging={drag?.id === t.id}
                        onDragStart={(e) => {
                          if (e.dataTransfer) {
                            e.dataTransfer.setData("application/x-withnav-task", t.id)
                            e.dataTransfer.effectAllowed = "move"
                            const card = e.currentTarget.closest("article")
                            if (card) e.dataTransfer.setDragImage?.(card, 16, 16)
                          }
                          setDrag(t)
                        }}
                        onDragEnd={() => { setDrag(null); setOver(null) }}
                         onReread={() => void reload(t.id)} onMove={(m) => void move(t, m, true)} onEditWait={() => { setNotice(null); setWait(t) }}
                         onStart={("required_rights" in t ? canLaunch(t, personas) : startCandidate(t, personas))
                           ? () => { if (!inFlight.current && !needsRead(t)) { setNotice(null); setStart(t) } } : undefined}
                         relaunchWhy={t.state === "failure" && !t.agent && personaTask(t) ? relaunchRefusal(t, personas) : null}
                         onRelaunch={t.state === "failure" && !t.agent && personaTask(t) && !relaunchRefusal(t, personas)
                           ? () => { if (!inFlight.current && !needsRead(t)) { setNotice(null); setStart(t) } } : undefined} />
                    </li>
                  ))}
                </ul>
              )}
              {inCol.length === 0 && <p className="m-0 rounded-lg border border-dashed p-3.5 text-center text-xs text-muted-foreground">{selected === "all" ? "Aucune tâche ici." : "Aucune tâche pour ce filtre."}</p>}
              {col.id === "closed" && inCol.length > CLOSED_SHOWN && (
                <button type="button" data-action="board-closed-all" aria-expanded={allClosed} onClick={() => setAllClosed(!allClosed)}
                  className="self-start rounded-md px-1 py-1 text-xs text-info underline-offset-4 hover:underline @max-[40rem]:min-h-11">
                  {allClosed ? "Afficher moins" : `Tout afficher · ${inCol.length}`}
                </button>
              )}
            </section>
          )
        })}
      </div>
      {tasks.length > 0 && <p className="m-0 text-meta text-muted-foreground"><span className="hidden [@media(pointer:fine)]:inline">Glissez une carte par sa poignée ou utilisez </span><span className="[@media(pointer:fine)]:hidden">Utilisez </span>« Déplacer… » pour changer son état.</p>}
      {wait && <TaskWaitDialog task={wait} onClose={(latest, stale) => {
        setWait(null)
        if (latest !== undefined) setSaved((s) => new Map(s).set(wait.id, latest))
        if (stale) {
          setVerify((s) => new Map(s).set(wait.id, latest?.revision ?? wait.revision))
          setNotice({ tone: "bad", text: "Relisez la tâche avant de la modifier de nouveau.", reread: wait.id })
        }
        if (latest !== undefined || stale) {
          setFocus({ id: wait.id, target: columnOf(latest ?? wait), reread: stale })
          reread()
        }
      }} onSignedOut={onSignedOut} onSaved={(savedTask) => {
        setWait(null)
        setSaved((s) => new Map(s).set(savedTask.id, savedTask))
        setNotice({ tone: "ok", text: manualWait(wait) ? "Motif enregistré." : `« ${savedTask.title} » : mise en attente.` })
        setFocus({ id: savedTask.id, target: "waiting" })
        reread()
      }} />}
      {start && <TaskStartDialog task={start} personas={personas} onSignedOut={onSignedOut} onClose={(latest, verifyStart) => {
        setStart(null)
        if (latest !== undefined) setSaved((s) => new Map(s).set(start.id, latest))
        if (verifyStart) {
          setVerify((s) => new Map(s).set(start.id, latest?.revision ?? start.revision))
          setNotice({ tone: "bad", text: "Relisez la tâche avant une nouvelle action.", reread: start.id })
        }
        if (verifyStart || latest === null || (latest && latest.revision !== start.revision)) {
          setFocus({ id: start.id, target: columnOf(latest ?? start), reread: verifyStart })
        }
      }} onStarted={(running) => {
        setStart(null)
        setSaved((s) => new Map(s).set(running.id, running))
        setFollowing((s) => new Set(s).add(running.id))
        setNotice({ tone: "ok", text: `« ${running.title} » : lancement accepté.` })
        setFocus({ id: running.id, target: "running" })
        reread()
      }} />}
      {shown.flatMap((t) => {
        if (t.state !== "running" || (!following.has(t.id) && (!personaTask(t) || !visible.includes(t)))) return []
        return [<TaskTurnWatch key={t.id} task={t} onSignedOut={onSignedOut} onRead={(fresh) => {
          setSaved((s) => new Map(s).set(t.id, fresh))
          if (fresh?.state !== "running") {
            if (following.has(t.id)) setNotice((previous) => previous?.tone === "bad" ? previous
              : { tone: "ok", text: fresh ? `« ${fresh.title} » : ${stateFr(fresh.state).toLowerCase()}.` : "Cette tâche n’existe plus." })
            setFollowing((s) => { const next = new Set(s); next.delete(t.id); return next })
            reread()
          }
        }} />]
      })}
    </div>
  )
}

/** The states a column mixes, counted, so a blocked or failed task is never hidden in « À faire ». */
function breakdown(cards: EngineTask[], col: ColumnId): string {
  const other = col === "todo" ? ["blocked", "failure"] : col === "closed" ? ["cancelled"] : []
  const parts = other.map((s) => [s, cards.filter((t) => t.state === s).length] as const).filter(([, n]) => n > 0)
    .map(([s, n]) => `${n} ${stateFr(s).toLowerCase()}${n > 1 ? "s" : ""}`)
  return parts.length ? ` Dont ${parts.join(", ")}.` : ""
}

function Chip({ on, onClick, label, n, color, filter }: { on: boolean; onClick: () => void; label: string; n: number; color?: string; filter?: string }) {
  return (
    <button type="button" aria-label={`${label} ${n}`} aria-pressed={on} onClick={onClick} data-filter={filter ?? "all"}
      className={cn("inline-flex min-h-8 min-w-0 max-w-full items-center gap-1.5 rounded-full border bg-card px-2.5 text-[12.5px] text-foreground transition-shadow hover:border-input @max-[40rem]:min-h-10",
        on && "border-foreground shadow-[inset_0_0_0_1px_var(--wn-tx)]")}>
      {color && <i aria-hidden className="size-2 shrink-0 rounded-full" style={{ background: color }} />}
      <span className="[overflow-wrap:anywhere]">{label}</span><span className="num text-muted-foreground">{n}</span>
    </button>
  )
}

function Card({ task, asking, busy, unavailable, needsRead, dragging, onDragStart, onDragEnd, onReread, onMove, onEditWait, onStart, onRelaunch, relaunchWhy }: {
  task: EngineTask; asking?: boolean; busy: boolean; unavailable: boolean; needsRead: boolean; dragging: boolean
  onDragStart: (e: DragEvent) => void; onDragEnd: () => void; onReread: () => void; onMove: (m: Move) => void; onEditWait: () => void
  onStart?: () => void; onRelaunch?: () => void; relaunchWhy?: string | null
}) {
  const [menu, setMenu] = useState(false)
  const toggle = useRef<HTMLButtonElement>(null)
  const menuId = useId()
  const moves = movesFor(task)
  const menuable = moves.length > 0 || !!onRelaunch
  const key = actorOf(task)
  const assignee = partyKey(task.assignee)
  const due = dateFr(task.due_at)
  const closed = isClosed(task)
  const pairs = waitingPairs(task)
  const flagged = task.state === "blocked" || task.state === "failure" || task.state === "cancelled"
  const locked = lockedReason(task)
  const startedBy = startedByWords(task)
  const after = afterWords(task)
  const canDrag = !unavailable && !needsRead && COLUMNS.some(({ id }) => dropMove(task, id))
  return (
    <article data-task-id={task.id} data-state={task.state} data-drag={dragging || undefined} aria-busy={busy || undefined}
      onKeyDown={(e) => { if (e.key === "Escape" && menu) { setMenu(false); toggle.current?.focus() } }}
      className={cn("flex flex-col gap-1.5 rounded-[9px] border bg-card p-2.5 shadow-xs transition-[opacity,transform] duration-150 motion-reduce:transition-none",
        dragging && "scale-[.98] opacity-45", busy && "opacity-60")}>
      <div className="flex flex-wrap items-center gap-1.5">
        <span data-section="next-actor" className="inline-flex items-center gap-1.5 rounded-full py-px pr-2 pl-1.5 text-[11.5px] leading-relaxed font-semibold" style={tagStyle(key)}>
          <i aria-hidden className="size-2 shrink-0 rounded-full" style={{ background: key === "owner" ? "var(--wn-bg)" : actorColor(key) }} />
          <span className="sr-only">{closed ? "Destinataire : " : "Prochaine étape : "}</span><span className="[overflow-wrap:anywhere]">{actorName(key)}</span>
        </span>
        {assignee !== key && task.assignee.kind !== "unassigned" && <span className="text-[11px] text-muted-foreground [overflow-wrap:anywhere]">pour {partyInline(task.assignee)}</span>}
        {flagged && <StateBadge state={task.state} className="h-5 px-1.5 text-[11px]" />}
        {due && <time dateTime={dayOf(task.due_at) || undefined} className={cn("ml-auto text-[11px] text-muted-foreground", !closed && dueSoon(task.due_at) && "font-medium text-warn")}>pour le {due}</time>}
      </div>
      <div className="flex items-start gap-1">
        <a href={taskHref(task.id)} draggable={false} data-board-task-link={task.id} className={cn("flex-1 rounded text-[13.5px] leading-snug font-medium text-foreground no-underline [overflow-wrap:anywhere] hover:underline hover:underline-offset-3", task.state === "cancelled" && "text-muted-foreground line-through")}>
          {task.provenance === "external" && <><QuotesIcon aria-hidden className="mr-1 inline size-3.5 -translate-y-px text-muted-foreground" /><span className="sr-only">Titre lu dans une source externe : </span></>}
          {task.title}
        </a>
        {canDrag && <span aria-hidden draggable data-action="board-drag" title="Glisser la carte" onDragStart={onDragStart} onDragEnd={onDragEnd}
          className="hidden size-6 shrink-0 cursor-grab place-items-center rounded border text-muted-foreground select-none hover:text-foreground active:cursor-grabbing [@media(pointer:fine)]:grid"><ArrowsLeftRightIcon className="size-3.5" /></span>}
      </div>
      {task.agent && <p data-section="task-agent-name" className="m-0 text-[11px] leading-snug text-muted-foreground [overflow-wrap:anywhere]">Confiée à l’agent {task.agent.name}</p>}
      {asking && <p data-section="task-asking" className="m-0 text-xs font-semibold text-warn">Attend votre accord</p>}
      {startedBy && <p data-section="started-by" className="m-0 text-[11px] leading-snug text-muted-foreground">{startedBy}</p>}
      {after && <p data-section="task-after" className="m-0 rounded-md bg-muted px-2 py-1.5 text-xs leading-snug text-muted-foreground [overflow-wrap:anywhere]">{after}</p>}
      {!closed && flagged && !locked && <p className="m-0 text-xs leading-snug text-muted-foreground">{nextMove(task).who}</p>}
      {manualWait(task) && <div className="rounded-md bg-muted px-2 py-1.5 text-xs leading-snug text-muted-foreground">
        <p data-section="wait-reason" className="m-0 [overflow-wrap:anywhere]"><span className="font-medium text-foreground">Attente manuelle :</span> {task.wait_reason}</p>
        {!needsRead && <button type="button" disabled={unavailable} data-action="board-wait-edit" onClick={(e) => { e.currentTarget.focus(); onEditWait() }} className="min-h-7 rounded-sm text-foreground underline underline-offset-4 @max-[40rem]:min-h-11 [@media(pointer:coarse)]:min-h-11">Modifier le motif</button>}
      </div>}
      {pairs && <p data-section="waiting-pairs" className="m-0 rounded-md bg-muted px-2 py-1.5 text-xs leading-snug text-muted-foreground [overflow-wrap:anywhere]">
        <span className="font-medium text-foreground">En attente de :</span> {waitingPairsLine(pairs)}
      </p>}
      {locked && <p className="m-0 text-xs leading-snug text-muted-foreground">{locked}</p>}
      {relaunchWhy && <p data-section="relaunch-refusal" className="m-0 text-xs leading-snug text-muted-foreground">{relaunchWhy}</p>}
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-muted-foreground">
        <span className="min-w-0 flex-[1_1_5rem] [overflow-wrap:anywhere]">{[task.kind !== "task" && KIND_FR[task.kind], task.category, task.creator.kind === "workflow" && partyFr(task.creator), task.source_label].filter(Boolean).join(" · ") || "Sans catégorie"}</span>
        {onStart && !needsRead && <button type="button" disabled={unavailable} data-action="board-start" aria-label={`Lancer « ${task.title} »`}
          className="inline-flex min-h-6 shrink-0 items-center gap-1 rounded-[5px] border bg-tint px-1.5 font-medium text-accent-text hover:border-input disabled:opacity-60 @max-[40rem]:min-h-11 @max-[40rem]:px-2.5 [@media(pointer:coarse)]:min-h-11"
          onClick={(e) => { e.currentTarget.focus(); setMenu(false); onStart() }}><PlayIcon aria-hidden className="size-3" />Lancer</button>}
        {needsRead ? <button type="button" data-action="board-card-reread" aria-disabled={unavailable} onClick={onReread} className="min-h-8 underline underline-offset-4">Relire</button> : menuable && (
          <button ref={toggle} type="button" aria-expanded={menu} aria-controls={menuId} aria-disabled={unavailable} data-action="board-move" onClick={() => { if (!unavailable) setMenu((v) => !v) }}
            aria-label={`Déplacer… « ${task.title} »`}
            className="inline-flex min-h-6 shrink-0 items-center gap-1 rounded-[5px] border bg-card px-1.5 text-[11px] text-muted-foreground hover:text-foreground aria-disabled:opacity-60 @max-[40rem]:min-h-11 @max-[40rem]:px-2.5 [@media(pointer:coarse)]:min-h-11">
            Déplacer…<CaretDownIcon aria-hidden className="size-2.5" />
          </button>
        )}
      </div>
      <div id={menuId} role="group" aria-label={`Déplacer « ${task.title} » vers`} hidden={!menu || needsRead || !menuable} className="flex flex-col gap-1 border-t pt-1.5 [&[hidden]]:hidden">
          {onRelaunch && (
            <button type="button" data-action="board-relaunch" aria-disabled={unavailable} onClick={() => { if (unavailable) return; toggle.current?.focus(); setMenu(false); onRelaunch() }}
              className="min-h-8 rounded-md px-2 text-left text-xs text-foreground hover:bg-muted focus-visible:bg-muted @max-[40rem]:min-h-11">Relancer</button>
          )}
          {moves.map((m) => (
            <button key={m.state} type="button" data-move={m.state} aria-disabled={unavailable} onClick={() => { if (unavailable) return; toggle.current?.focus(); setMenu(false); onMove(m) }}
              className="min-h-8 rounded-md px-2 text-left text-xs text-foreground hover:bg-muted focus-visible:bg-muted @max-[40rem]:min-h-11">{m.label}</button>
          ))}
      </div>
    </article>
  )
}
