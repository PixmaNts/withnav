import type { ReactNode } from "react"
import { KanbanIcon } from "@phosphor-icons/react"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import type { Task } from "../api"
import { Page } from "../app"
import { useStore } from "../store"
import { Facts, H1, H2, Observed, Pill, money, stamp } from "../ui"

export function Tasks() {
  const { app } = useStore()
  if (!app) return null
  const open = app.tasks.filter((t) => t.status !== "done")
  const done = app.tasks.filter((t) => t.status === "done")
  return (
    <Page wide>
      <H1 sub="Créées et clôturées par les règles approuvées, avec des outils simulés." more={<>
        <p>Elles sont enregistrées et conservées au redémarrage, dans l’ordre de création.</p>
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
          <Column id="k-done" title="Terminées" tasks={done} empty="Aucune tâche terminée. Une règle avec complete_task, sur un reçu qui correspond, en clôturerait une." />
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
        : <p className="m-0 text-meta text-muted-foreground">Pas de mail source : créée par un événement qui n’était pas un mail.</p>}
    </article>
  )
}
