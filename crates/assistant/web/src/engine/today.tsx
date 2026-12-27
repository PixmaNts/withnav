import { ownerZone, dateTimeFr, hourFr } from "./owner-zone"
import { useEffect, useState, type ReactNode } from "react"
import { ArrowRightIcon, CheckCircleIcon, CheckIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { H2, Observed, Pill, plural } from "../ui"
import { BACKUP_FAILED } from "./admin/backups"
import { partHref } from "./admin/settings-parts"
import { EngineError, finishTask, finishable, listOutages, reasonOf, type AgentQuestion, type CardChoice, type EngineCard, type EngineOutages, type EngineTask, type ProposalItem } from "./api"
import { CardView, OutcomeLine, answerAndDescribe, type Outcome } from "./cards"
import type { Data } from "./app"
import { KIND_FR, PartyMark, StateBadge, dateFr, dueSoon, nextMove, ownerTodo, partyFr, partyInline, taskHref } from "./task-words"
import { showWork } from "./work"
import { Lanes, Tile } from "./lanes"
import { useExtensions, type SendAsk } from "../extensions/client"
import { Waiting } from "../extensions/send"
import { TodayViews } from "../extensions/view"
import { useReminders } from "./reminders"
import { KeptToday } from "./kept-views"
import { PersonaOffers } from "./persona-offers"
import { Proposal } from "./proposal"
import { NoticeCard } from "./reminder-views"

const describe = (e: unknown) => reasonOf(e)

/**
 * What needs the owner: the proposals, cards and agents' questions waiting on an answer, and the owner's own ordinary tasks to do. The navigation's badge
 * and Aujourd'hui's title count exactly these; blocked, failed, waiting and the team's work are shown apart.
 */
export function needsYou(data: { tasks: EngineTask[]; cards: EngineCard[]; asks?: AgentQuestion[]; proposals?: ProposalItem[]; sends?: SendAsk[] }) {
  return [...(data.proposals ?? []), ...data.cards.filter((c) => c.state === "pending"), ...(data.asks ?? []), ...(data.sends ?? []), ...data.tasks.filter(ownerTodo)]
}

type Notice = Outcome | null

/** Why a source's last check failed, by the engine's code (the same words as the Telegram line). */
const SOURCE_FAILURE: Record<string, string> = {
  "fetch:timeout": "le serveur n’a pas répondu à temps",
  "fetch:transport": "le serveur est injoignable",
  "fetch:address_not_public": "son adresse n’est pas sur Internet",
  "fetch:not_json": "la réponse n’est pas du JSON",
  "fetch:body_too_large": "la réponse est trop grosse",
  request_too_large: "la réponse et le programme de la source sont trop gros ensemble",
  program_failed: "son programme n’a pas su lire la réponse",
  payload_invalid: "la réponse n’a pas la forme attendue",
}
const sourceFailure = (reason: string) => {
  const status = /^fetch:status_(\d+)$/.exec(reason)
  return status ? `le serveur a répondu par une erreur HTTP ${status[1]}` : SOURCE_FAILURE[reason] ?? "la vérification a échoué"
}

/** The outages of now, read again with each reading of the page (`at`); a failed read keeps the last good one. */
function useOutages(at: Date, onSignedOut: () => void) {
  const [state, setState] = useState<{ outages: EngineOutages; error: string | null }>({ outages: { workflows: [], sources: [], capped: [] }, error: null })
  useEffect(() => {
    let live = true
    listOutages().then(
      (outages) => { if (live) setState({ outages, error: null }) },
      (e: unknown) => {
        if (!live) return
        if (e instanceof EngineError && e.status === 401) onSignedOut()
        else setState((last) => ({ ...last, error: describe(e) }))
      },
    )
    return () => { live = false }
  }, [at, onSignedOut])
  return state
}

/**
 * Aujourd'hui: the owner's attention first (cards to answer, the owner's own tasks to do), then what is stuck, what
 * the team holds, what is merely expected and what was finished: one list on a phone, two or three columns on a wide
 * screen. Read from the engine only.
 */
export function EngineToday({ data, reread, onSignedOut }: { data: Data; reread: () => void; onSignedOut: () => void }) {
  const cards = data.cards.filter((c) => c.state === "pending").sort((a, b) => a.expires_at.localeCompare(b.expires_at))
  const mine = data.tasks.filter(ownerTodo).sort((a, b) => (a.due_at ?? "\uffff").localeCompare(b.due_at ?? "\uffff"))
  const stuck = data.tasks.filter((t) => t.state === "blocked" || t.state === "failure" || (t.kind === "incident" && t.state !== "done" && t.state !== "cancelled"))
  const suggestions = data.tasks.filter((t) => t.kind === "suggestion" && t.state === "todo")
  const waiting = data.tasks.filter((t) => t.state === "waiting")
  const team = data.tasks.filter((t) => t.kind === "task" && t.assignee.kind !== "owner" && (t.state === "todo" || t.state === "running"))
  const done = data.tasks.filter((t) => t.state === "done").slice(0, 5)
  // Unread reminders are each one thing to read; timers still to come are not counted, they are listed in Travail.
  const { notices, error: remindersError } = useReminders()
  const asks = data.asks ?? []
  const proposals = data.proposals ?? []
  const sends = data.sends ?? []
  const count = proposals.length + cards.length + asks.length + sends.length + mine.length + notices.length
  // An extension's card may well ask for something: « Rien ne vous attend » stood above a list of cars to see (2026-12-23).
  const kept = (useExtensions() ?? []).some((e) => e.state === "suspended" || e.views.some((v) => v.place === "today"))
  const { outages, error: outagesError } = useOutages(data.at, onSignedOut)
  const { backup } = outages
  const down = [
    ...outages.workflows.map((w) => ({ key: `down:${w.workflow_id}`, id: w.workflow_id, href: `#workflows/${encodeURIComponent(w.workflow_id)}`,
      text: `Service extérieur indisponible depuis le ${dateTimeFr(w.since)}${w.step ? ` (étape ${w.step})` : ""}` })),
    ...outages.sources.map((s) => ({ key: `source:${s.source_id}`, id: s.source_id, href: "#workflows", text: `Lecture impossible depuis le ${dateTimeFr(s.since)} : ${sourceFailure(s.reason)}` })),
    ...outages.capped.map((c) => ({ key: `capped:${c.workflow_id}`, id: c.workflow_id, href: `#workflows/${encodeURIComponent(c.workflow_id)}`,
      text: `Plafond du jour atteint (${c.runs_per_day} par jour) : les départs suivants sont ignorés jusqu’à minuit` })),
    ...(backup ? [{ key: "backup", id: "Sauvegarde automatique", href: partHref("sauvegardes"),
      text: `La dernière a échoué le ${dateTimeFr(backup.at)} : ${BACKUP_FAILED[backup.reason] ?? "erreur pendant la copie"}` }] : []),
  ]
  const [notice, setNotice] = useState<Notice>(null)
  const answer = async (card: EngineCard, choice: CardChoice) => {
    const outcome = await answerAndDescribe(card, choice, onSignedOut)
    if (outcome) setNotice(outcome)
    reread()
  }
  const finish = async (task: EngineTask) => {
    try {
      await finishTask(task)
      setNotice({ text: `« ${task.title} » est terminée.`, bad: false })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setNotice(e instanceof EngineError && e.code === "task_changed"
        ? { text: `« ${task.title} » a changé depuis la dernière lecture : elle a été relue, vérifiez-la avant de la terminer.`, bad: true }
        : e instanceof EngineError && e.code === "transition_refused"
          ? { text: `« ${task.title} » ne peut plus être terminée d’ici : elle a changé d’état.`, bad: true }
          : { text: `« ${task.title} » n’a pas pu être terminée : ${describe(e)}.`, bad: true })
    }
    reread()
  }
  const day = data.at.toLocaleDateString("fr-FR", { timeZone: ownerZone(), weekday: "long", day: "numeric", month: "long" })
  const others = waiting.length + team.length
  return (
    <div className="mx-auto flex w-full max-w-[112rem] flex-col gap-7 p-4 @3xl:p-6 @5xl:p-8">
      <header className="flex flex-col gap-1">
        <p className="m-0 text-meta text-muted-foreground first-letter:uppercase">{day} · lu dans le moteur à {hourFr(data.at)}</p>
        <h1 className="m-0 font-heading text-title font-semibold tracking-tight">{count === 0 ? (kept ? "Aucune décision ne vous attend." : "Rien ne vous attend.") : `${plural(count, "chose")} ${count === 1 ? "vous attend" : "vous attendent"}.`}</h1>
        <p className="m-0 text-muted-foreground">
          {[stuck.length > 0 && `${plural(stuck.length, "tâche")} à débloquer`, `${plural(others, "tâche")} avec l’équipe ou en attente`].filter(Boolean).join(" ; ")}.
        </p>
      </header>
      {notice && <OutcomeLine outcome={notice} />}
      <PersonaOffers onUnauthorized={onSignedOut} />

      <Lanes data-section="today-lanes">
        {/* The title above already says how many things wait: the name of this part is for a screen reader. */}
        <section aria-labelledby="e-cards" className="contents">
          <h2 id="e-cards" className="sr-only">Pour vous</h2>
          {notices.map((n) => <Tile key={n.id}><NoticeCard notice={n} /></Tile>)}
          {proposals.map((p) => <Tile key={p.id}><Proposal id={p.id} away onAnswered={setNotice} /></Tile>)}
          {cards.map((c) => <Tile key={c.id}><CardView card={c} onAnswer={answer} /></Tile>)}
          {asks.map((a) => <Tile key={a.id}><p data-section="today-ask" className="m-0 flex flex-col gap-1 rounded-xl border border-warn bg-card p-4 [overflow-wrap:anywhere]">
            <span className="font-medium">{a.agent} attend votre accord</span>
            <a href={taskHref(a.task_id)} className="text-info no-underline hover:underline">Voir la demande : {a.task_title}</a>
          </p></Tile>)}
          {sends.map((s) => <Tile key={s.id}><Waiting ask={s} answered={(outcome) => { setNotice(outcome); reread() }} /></Tile>)}
          {mine.map((t) => <Tile key={t.id}><OwnerTask task={t} onFinish={finish} /></Tile>)}
          {remindersError && <Tile><p role="status" className="m-0 text-meta text-muted-foreground">Rappels non relus ({remindersError}) : ceux déjà affichés restent, les nouveaux viendront à la prochaine lecture.</p></Tile>}
          {count === 0 && <Tile><p className="m-0 flex items-center gap-2 rounded-xl border border-dashed px-4 py-3 text-muted-foreground"><CheckCircleIcon aria-hidden className="size-4 text-ok" />Ni carte à décider, ni tâche, ni rappel pour vous. L’équipe demandera ici quand votre avis compte.</p></Tile>}
        </section>

        <TodayViews />
        <KeptToday />

        {stuck.length > 0 && (
          <Tile><section aria-labelledby="e-stuck" className="flex flex-col gap-2">
            <H2 id="e-stuck" count={stuck.length} aside="quelqu’un doit agir">À débloquer</H2>
            <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">{stuck.map((t) => <TaskLine key={t.id} task={t} line={nextMove(t).who} />)}</ul>
          </section></Tile>
        )}

        {(down.length > 0 || outagesError) && (
          <Tile><section aria-labelledby="e-down" data-section="outages" className="flex flex-col gap-2">
            {down.length > 0 && <>
              <H2 id="e-down" count={down.length}>En panne</H2>
              <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">
                {down.map((line) => (
                  <li key={line.key}>
                    <a href={line.href} className="flex flex-col gap-0.5 px-3.5 py-2.5 text-foreground no-underline hover:bg-foreground/4">
                      <span className="font-medium [overflow-wrap:anywhere]">{line.id}</span>
                      <span className="text-meta text-muted-foreground [overflow-wrap:anywhere]">{line.text}</span>
                    </a>
                  </li>
                ))}
              </ul>
            </>}
            {outagesError && <p role="status" className="m-0 text-meta text-muted-foreground">Pannes non relues ({outagesError}) : l’écran montre celles de la dernière lecture réussie.</p>}
          </section></Tile>
        )}

        {suggestions.length > 0 && (
          <Tile><section aria-labelledby="e-sugg" className="flex flex-col gap-2">
            <H2 id="e-sugg" aside="elles expirent d’elles-mêmes">À voir</H2>
            <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">{suggestions.map((t) => <TaskLine key={t.id} task={t} line={t.expires_at ? `jusqu’au ${dateFr(t.expires_at)}` : undefined} />)}</ul>
          </section></Tile>
        )}
        <aside aria-label="Le reste du travail" className="contents">
        <Side id="e-team" title="L’équipe s’en occupe" count={team.length} empty="Rien en cours pour un persona.">
          {team.map((t) => <TaskLine key={t.id} task={t} />)}
        </Side>
        <Side id="e-waiting" title="En attente" count={waiting.length} aside="rien d’anormal" empty="Rien n’est attendu.">
          {waiting.map((t) => <TaskLine key={t.id} task={t} />)}
        </Side>
        <Side id="e-done" title="Tâches terminées" empty="Rien de terminé pour l’instant." aside={<button type="button" className="underline-offset-4 hover:underline" data-action="work-done" onClick={() => showWork("done")}>Tout le travail terminé</button>}>
          {done.map((t) => <TaskLine key={t.id} task={t} />)}
        </Side>
        </aside>
      </Lanes>
    </div>
  )
}

function Side({ id, title, count, aside, empty, children }: { id: string; title: string; count?: number; aside?: ReactNode; empty: string; children: ReactNode[] }) {
  return (
    <Tile><section aria-labelledby={id} className="flex flex-col gap-2">
      <H2 id={id} count={count} aside={aside}>{title}</H2>
      {children.length === 0 ? <p className="m-0 text-meta text-muted-foreground">{empty}</p>
        : <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">{children}</ul>}
    </section></Tile>
  )
}

/** One task as a line that opens its exact detail. */
function TaskLine({ task, line }: { task: EngineTask; line?: string }) {
  return (
    <li>
      <a href={taskHref(task.id)} data-task-id={task.id} className="flex items-start gap-3 px-3.5 py-2.5 text-foreground no-underline hover:bg-foreground/4">
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="font-medium [overflow-wrap:anywhere]">{task.title}</span>
          <span className="flex flex-wrap items-center gap-x-1.5 gap-y-1 text-meta text-muted-foreground">
            <PartyMark party={task.assignee} />{partyFr(task.assignee)}
            {task.kind !== "task" && <span>· {KIND_FR[task.kind] ?? task.kind}</span>}
            {line && <span className="[overflow-wrap:anywhere]">· {line}</span>}
          </span>
        </span>
        <StateBadge state={task.state} />
      </a>
    </li>
  )
}

/** The owner's own task, with what is needed to act on it, and Terminer. */
function OwnerTask({ task, onFinish }: { task: EngineTask; onFinish: (t: EngineTask) => Promise<void> }) {
  const [busy, setBusy] = useState(false)
  const due = dateFr(task.due_at)
  return (
    <article aria-labelledby={`own-${task.id}`} data-task-id={task.id} className="flex flex-col gap-2.5 rounded-xl border bg-card p-4">
      <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
        <Pill tone="accent">Votre tâche</Pill>
        {task.category && <span>{task.category}</span>}
        <span>· de {partyInline(task.creator)}</span>
        {task.source_label && <Pill tone="warn">{task.source_label}</Pill>}
        {due && <span className={cn(dueSoon(task.due_at) && "font-medium text-warn")}>· pour le {due}</span>}
      </div>
      <h3 id={`own-${task.id}`} className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">
        {task.provenance === "external" ? <Observed label="Titre lu dans une source externe" compact>{task.title}</Observed>
          : <a href={taskHref(task.id)} className="text-foreground no-underline hover:underline">{task.title}</a>}
      </h3>
      {task.description && <p className="m-0 text-muted-foreground [overflow-wrap:anywhere]">{task.description}</p>}
      <div className="flex flex-wrap items-center gap-2">
        {finishable(task) && (
          <Button size="sm" disabled={busy} data-action="today-finish" aria-label={`Terminer « ${task.title} »`}
            onClick={() => { setBusy(true); void onFinish(task).finally(() => setBusy(false)) }}>
            <CheckIcon aria-hidden />{busy ? "Envoi…" : "Terminer"}
          </Button>
        )}
        <a href={taskHref(task.id)} className="inline-flex items-center gap-1 text-meta text-info no-underline hover:underline">Ouvrir la tâche<ArrowRightIcon aria-hidden className="size-3.5" /></a>
      </div>
    </article>
  )
}
