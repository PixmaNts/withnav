import type { ReactNode } from "react"
import { ArrowSquareOutIcon, ArrowCounterClockwiseIcon, CheckIcon, KanbanIcon } from "@phosphor-icons/react"
import { Button } from "@/components/ui/button"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import type { Task } from "../api"
import { Page } from "../app"
import { useStore } from "../store"
import { Facts, H1, H2, Observed, Pill, StatusLine, Unverified, mailHref, mailIdOf, money, stamp } from "../ui"

export function Tasks() {
  const { app } = useStore()
  if (!app) return null
  const open = app.tasks.filter((t) => t.status !== "done")
  const done = app.tasks.filter((t) => t.status === "done")
  return (
    <Page wide>
      <H1 sub="Créées par les règles approuvées, avec des outils simulés. Vous pouvez les clôturer ou les rouvrir." more={<>
        <p>Elles sont enregistrées et conservées au redémarrage, dans l’ordre de création.</p>
        <p>« Marquer terminée » et « Rouvrir » changent seulement l’état de la tâche dans le prototype : rien n’est payé ni envoyé. L’écran suit la réponse du serveur, jamais l’inverse.</p>
        <p>Une date n’apparaît que si le serveur l’a transmise.</p>
      </>}>Tâches</H1>
      {app.tasks.length === 0 ? (
        <Empty className="border">
          <EmptyHeader>
            <EmptyMedia variant="icon"><KanbanIcon /></EmptyMedia>
            <EmptyTitle>Aucune tâche</EmptyTitle>
            <EmptyDescription>Une tâche apparaît quand une règle approuvée appelle create_task, par exemple pour chaque facture lue.</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <div className="grid gap-6 @3xl:grid-cols-2">
          <Column id="k-open" title="Ouvertes" tasks={open} empty="Aucune tâche ouverte." />
          <Column id="k-done" title="Terminées" tasks={done} empty="Aucune tâche terminée." />
        </div>
      )}
    </Page>
  )
}

function Column({ id, title, tasks, empty }: { id: string; title: string; tasks: Task[]; empty: string }) {
  return (
    <section aria-labelledby={id} className="flex min-w-0 flex-col gap-3">
      <H2 id={id} count={tasks.length}>{title}</H2>
      {tasks.length === 0 ? <p className="m-0 rounded-xl border border-dashed p-4 text-muted-foreground">{empty}</p>
        : <ul className="m-0 flex list-none flex-col gap-3 p-0">{tasks.map((t) => <li key={t.id}><TaskCard task={t} /></li>)}</ul>}
    </section>
  )
}

/** Where the task came from: a link only when its source_mail_id matches a saved mail's id exactly. */
function Source({ task }: { task: Task }) {
  const { app } = useStore()
  const id = task.source_mail_id
  if (id === undefined || id === null) return null
  if (typeof id !== "string" || !id) return <p className="m-0 text-meta text-destructive">Identifiant de mail source illisible : {JSON.stringify(id)}.</p>
  const found = app?.mails.some((m) => mailIdOf(m) === id)
  return found
    ? <a href={mailHref(id)} className="inline-flex min-h-7 items-center gap-1 self-start text-meta text-accent-text underline underline-offset-4 pointer-coarse:min-h-11">Voir le mail source<ArrowSquareOutIcon aria-hidden className="size-3.5" /></a>
    : <p className="m-0 text-meta text-muted-foreground">Mail source introuvable dans les mails enregistrés.</p>
}

/** Close or reopen, only on a click; the card shows the server's answer, never a guess. */
function TaskActions({ task }: { task: Task }) {
  const { has, missing, routes, recheck, taskOps, setTask } = useStore()
  const id = String(task.id)
  const op = taskOps[id]
  const done = task.status === "done"
  const route = done ? "reopen" : "done"
  const busy = op?.busy === true
  return (
    <div className="flex flex-col gap-1.5">
      {!has(route) ? (missing[route] ? <p className="m-0 text-meta text-muted-foreground">{done ? "Réouverture" : "Clôture"} manuelle indisponible sur ce serveur.</p>
        : routes[route] === "unknown" && <Unverified what={done ? "Réouverture manuelle" : "Clôture manuelle"} checking={false} onRetry={() => void recheck([route])} />) : (
        <Button variant={done ? "ghost" : "outline"} size="sm" className="self-start" disabled={busy} aria-describedby={`task-${id}-op`}
          onClick={() => void setTask(id, !done)}>
          {done ? <ArrowCounterClockwiseIcon aria-hidden /> : <CheckIcon aria-hidden />}
          {busy ? "Envoi…" : done ? "Rouvrir" : "Marquer terminée"}
          <span className="sr-only"> : {String(task.title ?? "tâche sans titre")}</span>
        </Button>
      )}
      <StatusLine note={op?.note ?? null} className="text-meta" id={`task-${id}-op`} />
    </div>
  )
}

/** One task with what a person needs to act on it: amount, vendor and the mail it came from. */
export function TaskCard({ task }: { task: Task }) {
  const done = task.status === "done"
  const rows: [string, ReactNode][] = []
  if (typeof task.amount === "number") rows.push(["Montant", money(task.amount, task.currency)])
  if (task.vendor) rows.push(["Fournisseur", String(task.vendor)])
  const created = stamp(task.created_at)
  const closed = stamp(task.closed_at)
  const dates: [string, ReactNode][] = []
  if (created) dates.push(["Créée le", <time dateTime={created.iso}>{created.label}</time>])
  if (closed) dates.push(["Clôturée le", <time dateTime={closed.iso}>{closed.label}</time>])
  const fromMail = task.subject !== undefined || task.sender !== undefined
  return (
    <article aria-labelledby={`task-${task.id}`} className="flex flex-col gap-3 rounded-xl border bg-card p-4">
      <div className="flex flex-wrap items-center gap-2 text-meta text-muted-foreground">
        <Pill tone={done ? "ok" : "accent"}>{done ? "Terminée" : task.status === "open" ? "Ouverte" : String(task.status)}</Pill>
        <span className="font-mono">{task.id}</span>
        <span>· simulée</span>
      </div>
      <h3 id={`task-${task.id}`} className={done ? "m-0 text-lead font-semibold text-muted-foreground [overflow-wrap:anywhere]" : "m-0 text-lead font-semibold [overflow-wrap:anywhere]"}>{String(task.title ?? "(sans titre)")}</h3>
      {rows.length + dates.length > 0 && <Facts rows={[...rows, ...dates]} />}
      {fromMail
        ? <Observed label="Mail source">
            <span className="block font-medium">{task.subject ? String(task.subject) : "(sans objet)"}</span>
            <span className="block text-meta text-muted-foreground">de {task.sender ? String(task.sender) : "(expéditeur inconnu)"}</span>
          </Observed>
        : task.source_mail_id == null && <p className="m-0 text-meta text-muted-foreground">Pas de mail source : créée par un événement qui n’était pas un mail.</p>}
      <Source task={task} />
      {fromMail && task.source_mail_id === undefined && <p className="m-0 text-meta text-muted-foreground">Lien vers le mail indisponible : ce serveur ne transmet pas son identifiant.</p>}
      <TaskActions task={task} />
    </article>
  )
}
