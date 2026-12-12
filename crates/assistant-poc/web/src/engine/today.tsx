import { useState, type ReactNode } from "react"
import { ArrowRightIcon, CheckCircleIcon, CheckIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { H2, Observed, Pill, plural } from "../ui"
import { EngineError, activatable, answerCard, finishTask, finishable, getCard, shown, subscribesToInvoices, type CardChoice, type EngineCard, type EngineTask } from "./api"
import type { Data } from "./app"
import { KIND_FR, PartyMark, StateBadge, dateFr, dueSoon, nextMove, ownerTodo, partyFr, partyInline, taskHref } from "./task-words"
import { showWork } from "./work"
import { useReminders } from "./reminders"
import { NoticeCard } from "./reminder-views"

const describe = (e: unknown) => (e instanceof EngineError ? (e.code ?? e.message) : String(e))
const dateTimeFr = (iso: string | undefined) => {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString("fr-FR", { dateStyle: "medium", timeStyle: "short" })
}

/**
 * What needs the owner: the cards waiting on an answer and the owner's own ordinary tasks to do. The navigation's badge
 * and Aujourd'hui's title count exactly these; blocked, failed, waiting and the team's work are shown apart.
 */
export function needsYou(data: { tasks: EngineTask[]; cards: EngineCard[] }) {
  return [...data.cards.filter((c) => c.state === "pending"), ...data.tasks.filter(ownerTodo)]
}

/** What a refused answer means to the owner, by the problem's code. */
const ANSWER_REFUSED: Record<string, string> = {
  card_changed: "la carte a changé depuis la dernière lecture : relisez-la avant de répondre",
  card_withdrawn: "une proposition plus récente l’a remplacée",
  card_not_pending: "elle a déjà reçu une réponse ou son échéance est passée",
  stale_base: "le workflow a changé depuis la proposition ; la carte est retirée et rien n’a été activé",
  change_invalid: "la version proposée n’est plus valide ; la carte est retirée et rien n’a été activé",
}

const CARD_STATE_FR: Record<string, string> = { pending: "en attente", approved: "approuvée", refused: "refusée", expired: "expirée", withdrawn: "retirée" }
const SURFACE_FR: Record<string, string> = { web: "depuis le web", telegram: "depuis Telegram" }
const WITHDRAWAL_FR: Record<string, string> = {
  replaced: "remplacée par une proposition plus récente", stale_base: "le workflow a changé depuis la proposition",
  invalidated: "la version proposée n’est plus valide", run_cancelled: "son exécution a été annulée",
}

/** A card's actual state in words: who answered and how, or why it was withdrawn. */
function cardStateFr(c: EngineCard) {
  const state = CARD_STATE_FR[c.state] ?? c.state
  const details = [c.answer, c.surface && (SURFACE_FR[c.surface] ?? c.surface), c.withdrawal && (WITHDRAWAL_FR[c.withdrawal] ?? c.withdrawal)].filter(Boolean)
  return details.length > 0 ? `${state} (${details.join(", ")})` : state
}

/** The proposed definition, every line an addition: a new workflow has no previous version to compare with. */
function Additions({ text }: { text: string }) {
  return (
    <pre aria-label="Définition proposée (ajouts)" className="m-0 max-h-80 overflow-auto rounded-lg border bg-background p-3 font-mono text-meta leading-snug">
      {text.split("\n").map((line, i) => <span key={i} className="block text-ok [overflow-wrap:anywhere] whitespace-pre-wrap">+ {line}</span>)}
    </pre>
  )
}

function rightsFr(c: NonNullable<EngineCard["change"]>) {
  if (!c.rights_delta) return "inconnus"
  const { added, removed } = c.rights_delta
  if (added.length === 0 && removed.length === 0) return "aucun"
  return [added.length > 0 && `ajoute ${added.join(", ")}`, removed.length > 0 && `retire ${removed.join(", ")}`].filter(Boolean).join(" ; ")
}

function CardView({ card, onAnswer }: { card: EngineCard; onAnswer: (card: EngineCard, choice: CardChoice) => Promise<void> }) {
  const late = new Date(card.expires_at).getTime() < Date.now()
  const [sending, setSending] = useState(false)
  const change = card.change
  const answer = async (choice: CardChoice) => {
    setSending(true)
    try { await onAnswer(card, choice) } finally { setSending(false) }
  }
  return (
    <article aria-label="Carte à décider" className="flex flex-col gap-2 rounded-xl border border-foreground/15 bg-card p-4 shadow-xs">
      <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
        <Pill tone="accent">{card.subject.kind === "change" ? "Changement à approuver" : "Étape à confirmer"}</Pill>
        {change && <Pill>nouveau workflow {change.target_id} · version {change.version}</Pill>}
        {card.urgent && <Pill tone="bad">Urgent</Pill>}
      </div>
      {change ? (
        <>
          <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{change.sentence}</p>
          <Additions text={change.definition} />
          <p className="m-0">Droits demandés : {rightsFr(change)}</p>
          <p className="m-0 text-meta text-muted-foreground">Autres workflows affectés : {change.affected_readers.length === 0 ? "aucun" : change.affected_readers.join(", ")}</p>
          <p className="m-0 text-meta text-muted-foreground">Empreinte de la version : <code className="font-mono">{card.binding.slice(0, 8)}</code></p>
        </>
      ) : <p className="m-0 text-lead font-semibold [overflow-wrap:anywhere]">{shown(card)}</p>}
      <p className="m-0 text-meta text-muted-foreground">{late ? `Échéance passée (${dateTimeFr(card.expires_at)}) : sans réponse, la carte compte comme refusée.` : `Réponse attendue avant ${dateTimeFr(card.expires_at)}.`}</p>
      {activatable(card) ? (
        <div className="flex flex-wrap gap-2">
          <Button size="sm" disabled={sending} aria-label={`Activer ${change!.target_id} version ${change!.version}`} onClick={() => void answer("approve")}><CheckIcon aria-hidden />Activer</Button>
          <Button size="sm" variant="outline" disabled={sending} aria-label={`Refuser ${change!.target_id} version ${change!.version}`} onClick={() => void answer("refuse")}>Refuser</Button>
        </div>
      ) : <p className="m-0 text-meta text-muted-foreground">Cette carte ne se règle pas encore depuis cette page.</p>}
    </article>
  )
}

type Notice = { text: string; bad: boolean } | null

/**
 * Aujourd'hui: the owner's attention first (cards to answer, the owner's own tasks to do), then what is stuck, and
 * beside them what the team holds, what is merely expected and what was finished. Read from the engine only.
 */
export function EngineToday({ data, reread, onSignedOut }: { data: Data; reread: () => void; onSignedOut: () => void }) {
  const cards = data.cards.filter((c) => c.state === "pending").sort((a, b) => Number(b.urgent) - Number(a.urgent) || a.expires_at.localeCompare(b.expires_at))
  const mine = data.tasks.filter(ownerTodo).sort((a, b) => (a.due_at ?? "\uffff").localeCompare(b.due_at ?? "\uffff"))
  const stuck = data.tasks.filter((t) => t.state === "blocked" || t.state === "failure" || (t.kind === "incident" && t.state !== "done" && t.state !== "cancelled"))
  const suggestions = data.tasks.filter((t) => t.kind === "suggestion" && t.state === "todo")
  const waiting = data.tasks.filter((t) => t.state === "waiting")
  const team = data.tasks.filter((t) => t.kind === "task" && t.assignee.kind !== "owner" && (t.state === "todo" || t.state === "running"))
  const done = data.tasks.filter((t) => t.state === "done").slice(0, 5)
  // Unread reminders are each one thing to read; timers still to come are not counted, they are listed in Travail.
  const { notices, error: remindersError } = useReminders()
  const count = cards.length + mine.length + notices.length
  const [notice, setNotice] = useState<Notice>(null)
  const answer = async (card: EngineCard, choice: CardChoice) => {
    const name = card.change ? `« ${card.change.target_id} » version ${card.change.version}` : "la carte"
    try {
      const answered = await answerCard(card, choice)
      setNotice(answered.state === "approved" && card.change
        ? { text: subscribesToInvoices(card.change.definition)
          ? `${name} est activé : il tournera à chaque facture d’exemple envoyée depuis Workflows.`
          : `${name} est activé, aucune exécution automatique pour l’instant.`, bad: false }
        : answered.state === "refused" ? { text: `${name} est refusé : rien n’a été activé.`, bad: false }
          : { text: `${name} : ${cardStateFr(answered)}.`, bad: false })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      if (e instanceof EngineError && e.unknown) {
        // The answer may have been recorded: never call it refused. Read the card again by its id.
        let now: string
        try {
          const read = await getCard(card.id)
          now = read ? `relue : ${cardStateFr(read)}` : "la carte n’existe plus"
        } catch { now = "la carte n’a pas pu être relue ; actualisez pour voir son état" }
        const sent = e.status === null ? "réponse envoyée sans retour du serveur" : `réponse envoyée, retour illisible (HTTP ${e.status})`
        setNotice({ text: `Résultat inconnu pour ${name} : ${sent} ; ${now}.`, bad: true })
      } else {
        const why = e instanceof EngineError && e.code ? ANSWER_REFUSED[e.code] : undefined
        const now = e instanceof EngineError && e.card ? ` La carte est maintenant ${cardStateFr(e.card)}.` : ""
        setNotice({ text: `Réponse non prise en compte pour ${name} : ${why ?? describe(e)}.${now}`, bad: true })
      }
    }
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
  const day = data.at.toLocaleDateString("fr-FR", { weekday: "long", day: "numeric", month: "long" })
  const others = waiting.length + team.length
  return (
    <div className="@container mx-auto grid w-full max-w-6xl gap-7 p-4 @3xl:grid-cols-[minmax(0,1fr)_19rem] @3xl:p-6 @5xl:grid-cols-[minmax(0,1fr)_22rem] @5xl:p-8">
      <div className="flex min-w-0 flex-col gap-7">
        <header className="flex flex-col gap-1">
          <p className="m-0 text-meta text-muted-foreground first-letter:uppercase">{day} · lu dans le moteur à {data.at.toLocaleTimeString("fr-FR", { hour: "2-digit", minute: "2-digit" })}</p>
          <h1 className="m-0 font-heading text-title font-semibold tracking-tight">{count === 0 ? "Rien ne vous attend." : `${plural(count, "chose")} ${count === 1 ? "vous attend" : "vous attendent"}.`}</h1>
          <p className="m-0 text-muted-foreground">
            {[stuck.length > 0 && `${plural(stuck.length, "tâche")} à débloquer`, `${plural(others, "tâche")} avec l’équipe ou en attente`].filter(Boolean).join(" ; ")}.
          </p>
        </header>
        {notice && <p role="status" className={cn("m-0 [overflow-wrap:anywhere]", notice.bad ? "text-destructive" : "text-muted-foreground")}>{notice.text}</p>}

        <section aria-labelledby="e-cards" className="flex flex-col gap-3">
          <H2 id="e-cards" count={count}>Pour vous</H2>
          {notices.map((n) => <NoticeCard key={n.id} notice={n} />)}
          {cards.map((c) => <CardView key={c.id} card={c} onAnswer={answer} />)}
          {mine.map((t) => <OwnerTask key={t.id} task={t} onFinish={finish} />)}
          {remindersError && <p role="status" className="m-0 text-meta text-muted-foreground">Rappels non relus ({remindersError}) : ceux déjà affichés restent, les nouveaux viendront à la prochaine lecture.</p>}
          {count === 0 && <p className="m-0 flex items-center gap-2 rounded-xl border border-dashed px-4 py-3 text-muted-foreground"><CheckCircleIcon aria-hidden className="size-4 text-ok" />Ni carte à décider, ni tâche, ni rappel pour vous. L’équipe demandera ici quand votre avis compte.</p>}
        </section>

        {stuck.length > 0 && (
          <section aria-labelledby="e-stuck" className="flex flex-col gap-2">
            <H2 id="e-stuck" count={stuck.length} aside="quelqu’un doit agir">À débloquer</H2>
            <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">{stuck.map((t) => <TaskLine key={t.id} task={t} line={nextMove(t).who} />)}</ul>
          </section>
        )}

        {suggestions.length > 0 && (
          <section aria-labelledby="e-sugg" className="flex flex-col gap-2">
            <H2 id="e-sugg" aside="elles expirent d’elles-mêmes">À voir</H2>
            <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">{suggestions.map((t) => <TaskLine key={t.id} task={t} line={t.expires_at ? `jusqu’au ${dateFr(t.expires_at)}` : undefined} />)}</ul>
          </section>
        )}
      </div>

      <aside aria-label="Le reste du travail" className="flex min-w-0 flex-col gap-7">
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
    </div>
  )
}

function Side({ id, title, count, aside, empty, children }: { id: string; title: string; count?: number; aside?: ReactNode; empty: string; children: ReactNode[] }) {
  return (
    <section aria-labelledby={id} className="flex flex-col gap-2">
      <H2 id={id} count={count} aside={aside}>{title}</H2>
      {children.length === 0 ? <p className="m-0 text-meta text-muted-foreground">{empty}</p>
        : <ul className="m-0 flex list-none flex-col divide-y rounded-xl border bg-card p-0">{children}</ul>}
    </section>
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
