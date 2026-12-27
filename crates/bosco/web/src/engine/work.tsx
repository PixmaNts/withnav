import { dateTimeFr, hourFr } from "./owner-zone"
import { useCallback, useEffect, useId, useRef, useState, useSyncExternalStore, type FormEvent, type ReactNode } from "react"
import { AlarmIcon, ArrowCounterClockwiseIcon, ArrowLeftIcon, CheckIcon, KanbanIcon, ListBulletsIcon, PencilSimpleIcon, PlayIcon, PlusIcon, QuotesIcon, StopIcon, WarningIcon, XIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "@/components/ui/empty"
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { Textarea } from "@/components/ui/textarea"
import { useHashArg } from "../app"
import { Loading, Observed } from "../ui"
import { EngineError, canStopTask, createTask, editTask, editable, finishTask, finishable, getTask, stopTask, reasonOf, type EngineTask, type EngineTaskDetail, type TaskPatch, type AgentQuestion } from "./api"
import { RemindersPanel } from "./reminder-views"
import { AgentAsksPanel } from "./agent-asks"
import { evidenceOf, isDelegated } from "./linked-work"
import { ScheduledTasksPanel, scheduledTaskIdOf, refreshScheduledTasks, useScheduledTasks } from "./scheduled-tasks"
import { nameOf, usePersonaIds } from "./persona-names"
import { TaskStartDialog, TaskTurnWatch } from "./task-start"
import { TaskStopDialog } from "./task-stop"
import { TaskWaitDialog } from "./task-wait"
import { turnFailureFr } from "./turn-failure"
import { WorkBoard } from "./work-board"
import {
  KIND_FR, PartyMark, STATES, afterWords, partyInline, STATE_HINT, StateBadge, assigneeValue, autoHoldWords, dateFr, dayOf, dueSoon, isClosed, nextMove, partyFr,
  canLaunch, canRelaunch, canStartWait, interruptionWords, manualWait, personaTask, relaunchRefusal, startedByWords, stateFr, taskHref, todayDay, waitingPairs,
} from "./task-words"

type Props = { tasks: EngineTask[]; asks?: AgentQuestion[]; at: Date; reread: () => void; onSignedOut: () => void }

// The tab survives a visit to a task's detail and back, and Aujourd'hui can open the done ones.
type Tab = "open" | "done" | "all"
let tab: Tab = "open"
const tabListeners = new Set<() => void>()
const subscribeTab = (l: () => void) => { tabListeners.add(l); return () => { tabListeners.delete(l) } }
const setTab = (t: Tab) => { tab = t; tabListeners.forEach((l) => l()) }
// The board by default; the list keeps its tabs and filters. The choice survives a detail and back.
type View = "board" | "list"
let view: View = "board"
const setView = (v: View) => { view = v; tabListeners.forEach((l) => l()) }
/** Opens Travail's list on one of its tabs. */
export function showWork(t: Tab) { view = "list"; setTab(t); location.hash = "#taches" }

// Where the owner came from, so a task's detail goes back there: Aujourd'hui, a conversation, Personas or Travail.
let currentHash = typeof location === "undefined" ? "" : location.hash
let previousHash: string | null = null
if (typeof window !== "undefined") window.addEventListener("hashchange", () => { previousHash = currentHash; currentHash = location.hash })

function backTarget(): { href: string; label: string } {
  const from = previousHash
  // Opened directly (a bookmark, a reload): back to the board.
  if (from === null || from.startsWith("#taches")) return { href: "#taches", label: "Travail" }
  if (from === "" || from === "#" || from.startsWith("#aujourdhui")) return { href: "#aujourdhui", label: "Aujourd’hui" }
  if (from.startsWith("#conversation")) return { href: from, label: "la conversation" }
  if (from.startsWith("#personas")) return { href: from, label: "Personas" }
  return { href: "#taches", label: "Travail" }
}

/** Travail: the task board, as columns or as a list with tabs and filters (`#taches`), or one task's detail (`#taches/<id>`). */
export function EngineWork(props: Props) {
  const id = useHashArg()
  if (id) return <TaskDetailPage key={id} id={id} {...props} />
  return <WorkList {...props} />
}

const WHO_ALL = "all"

function WorkList({ tasks, asks, at, reread, onSignedOut }: Props) {
  const current = useSyncExternalStore(subscribeTab, () => tab, () => "open" as Tab)
  const shownView = useSyncExternalStore(subscribeTab, () => view, () => "board" as View)
  const [state, setState] = useState("all")
  const [who, setWho] = useState(WHO_ALL)
  const [kind, setKind] = useState("all")
  const [adding, setAdding] = useState(false)
  const personas = usePersonaIds(onSignedOut)
  const open = tasks.filter((t) => !isClosed(t))
  const done = tasks.filter(isClosed)
  const inTab = current === "open" ? open : current === "done" ? done : tasks
  const rows = inTab
    .filter((t) => (state === "all" || t.state === state) && (kind === "all" || t.kind === kind) && (who === WHO_ALL || assigneeValue(t.assignee) === who || (who === "unassigned" && t.assignee.kind === "unassigned")))
    .map((t, i) => ({ t, i, move: nextMove(t) }))
    .sort((a, b) => a.move.rank - b.move.rank || (a.t.due_at ?? "\uffff").localeCompare(b.t.due_at ?? "\uffff") || a.i - b.i)
  const filtered = state !== "all" || who !== WHO_ALL || kind !== "all"
  const categories = [...new Set(tasks.map((t) => t.category).filter(Boolean))]
  const board = shownView === "board"
  const viewButton = (v: View, label: string, icon: ReactNode) => (
    <button type="button" aria-pressed={shownView === v} data-view={v} onClick={() => setView(v)}
      className="inline-flex min-h-8 items-center gap-1.5 rounded-md px-2.5 text-sm text-muted-foreground aria-pressed:bg-card aria-pressed:text-foreground aria-pressed:shadow-xs @max-[40rem]:min-h-10">
      {icon}{label}
    </button>
  )
  return (
    <div className={cn("@container mx-auto flex w-full min-w-0 flex-col gap-4 p-4 sm:p-6 2xl:p-8", !board && "max-w-6xl")}>
      <header className="flex flex-wrap items-end gap-3">
        <div className="flex min-w-0 flex-[1_1_20rem] flex-col gap-1">
          <h1 className="m-0 font-heading text-title font-semibold tracking-tight">Travail</h1>
          <p className="m-0 text-muted-foreground">Ce qui compte encore après la fin d’une conversation. Chaque tâche a une prochaine étape.</p>
        </div>
        <Button onClick={() => setAdding(true)} data-action="task-add"><PlusIcon aria-hidden />Ajouter une tâche</Button>
      </header>
      <div className="flex flex-wrap items-center gap-2">
        <div role="group" aria-label="Vue" className="inline-flex gap-0.5 rounded-lg bg-muted p-0.5">
          {viewButton("board", "Tableau", <KanbanIcon aria-hidden className="size-4" />)}
          {viewButton("list", "Liste", <ListBulletsIcon aria-hidden className="size-4" />)}
        </div>
        <span className="ml-auto text-meta text-muted-foreground">Lu à <time dateTime={at.toISOString()}>{hourFr(at)}</time></span>
        <button type="button" data-action="work-reminders" onClick={() => { const panels = document.getElementById("work-reminders-scheduled-tasks"); panels?.focus({ preventScroll: true }); panels?.scrollIntoView?.({ block: "start" }) }}
          className="ml-auto inline-flex min-h-8 items-center gap-1.5 rounded-md px-2 text-meta text-muted-foreground hover:bg-muted hover:text-foreground @max-[40rem]:min-h-10">
          <AlarmIcon aria-hidden className="size-4" />Rappels et scheduled_tasks
        </button>
      </div>
      {board ? <WorkBoard tasks={tasks} asks={asks} personas={personas} reread={reread} onSignedOut={onSignedOut} /> : <>
      <div className="flex flex-wrap items-center gap-2">
        <Tabs value={current} onValueChange={(v) => { if (v === "open" || v === "done" || v === "all") setTab(v) }}>
          <TabsList aria-label="Tâches affichées">
            <TabsTrigger value="open">Ouvertes · {open.length}</TabsTrigger>
            <TabsTrigger value="done">Terminées · {done.length}</TabsTrigger>
            <TabsTrigger value="all">Toutes · {tasks.length}</TabsTrigger>
          </TabsList>
        </Tabs>
        <div className="ml-auto flex flex-wrap gap-2 @max-[40rem]:grid @max-[40rem]:w-full @max-[40rem]:grid-cols-1">
          <NativeSelect aria-label="État" size="sm" value={state} className="@max-[40rem]:w-full" onChange={(e) => { const v = e.currentTarget.value; setState(v); if (v !== "all") setTab("all") }}>
            <NativeSelectOption value="all">Tous les états</NativeSelectOption>
            {STATES.map((s) => <NativeSelectOption key={s} value={s}>{stateFr(s)} · {tasks.filter((t) => t.state === s).length}</NativeSelectOption>)}
          </NativeSelect>
          <NativeSelect aria-label="Pour" size="sm" value={who} className="@max-[40rem]:w-full" onChange={(e) => setWho(e.currentTarget.value)}>
            <NativeSelectOption value={WHO_ALL}>Tout le monde</NativeSelectOption>
            <NativeSelectOption value="owner">Vous</NativeSelectOption>
            {personas.map((p) => <NativeSelectOption key={p} value={`persona:${p}`}>{nameOf(p)}</NativeSelectOption>)}
            <NativeSelectOption value="unassigned">Personne</NativeSelectOption>
          </NativeSelect>
          <NativeSelect aria-label="Type" size="sm" value={kind} className="@max-[40rem]:w-full" onChange={(e) => setKind(e.currentTarget.value)}>
            <NativeSelectOption value="all">Tous les types</NativeSelectOption>
            {Object.entries(KIND_FR).map(([k, l]) => <NativeSelectOption key={k} value={k}>{l}</NativeSelectOption>)}
          </NativeSelect>
        </div>
      </div>
      {state !== "all" && <p className="m-0 text-meta text-muted-foreground">{stateFr(state)}. {STATE_HINT[state]}</p>}
      {tasks.length === 0 ? <NoTasks /> : (
        <div className="overflow-hidden rounded-xl border bg-card">
          <div aria-hidden className="flex gap-3 border-b px-3 py-2 text-[11px] font-medium tracking-wider text-muted-foreground uppercase @max-[48rem]:hidden">
            <span className="flex-[2_1_15rem]">Tâche</span><span className="flex-[1_1_10rem]">Prochaine étape</span><span className="w-24">État</span><span className="w-36 text-right">Échéance</span>
          </div>
          {rows.length === 0 ? (
            <p className="m-0 px-4 py-7 text-center text-muted-foreground">{filtered ? "Aucune tâche ne correspond à ces filtres." : current === "done" ? "Rien de terminé pour l’instant." : "Aucune tâche ouverte. Quand un workflow ou une conversation crée quelque chose qui compte encore plus tard, elle apparaît ici."}</p>
          ) : (
            <ul aria-label="Tâches" className="m-0 list-none divide-y p-0">
              {rows.map(({ t, move }) => <li key={t.id}><TaskRow task={t} who={move.who} /></li>)}
            </ul>
          )}
        </div>
      )}
      </>}
      {/* Reminders and scheduled_tasks stay one jump away, under the work, beside each other when there is room. */}
      <div id="work-reminders-scheduled-tasks" tabIndex={-1} className="grid items-start gap-4 rounded-xl @5xl:grid-cols-2">
        <RemindersPanel onSignedOut={onSignedOut} />
        <ScheduledTasksPanel personas={personas} onSignedOut={onSignedOut} />
      </div>
      <p className="m-0 text-meta text-muted-foreground">Les activités, comme une sauvegarde vérifiée ou un résumé envoyé, ne sont pas du travail : elles ne figurent pas ici.</p>
      <AddTask open={adding} personas={personas} categories={categories} tasks={tasks} onClose={() => setAdding(false)} reread={reread} onSignedOut={onSignedOut} />
    </div>
  )
}

function NoTasks() {
  return (
    <Empty className="border">
      <EmptyHeader>
        <EmptyMedia variant="icon"><KanbanIcon /></EmptyMedia>
        <EmptyTitle>Aucune tâche</EmptyTitle>
        <EmptyDescription>Une tâche apparaît quand un workflow, un persona ou vous en créez une : une facture à payer, un formulaire, un incident.</EmptyDescription>
      </EmptyHeader>
    </Empty>
  )
}

const texts = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [])

/** The Agent Client Protocol's words for a tool call. An unknown one is the agent's own, shown as it is. */
const CALL_STATUS: Record<string, string> = { pending: "pas commencé", in_progress: "pas terminé", completed: "terminé", failed: "échoué" }
const CALL_KIND: Record<string, string> = { read: "lecture", edit: "modification", delete: "suppression", move: "déplacement", search: "recherche", execute: "commande", think: "réflexion", fetch: "lecture sur Internet", switch_mode: "changement de mode", other: "autre" }
const wordOf = (words: Record<string, string>, v: unknown) => { const raw = String(v ?? ""); return Object.hasOwn(words, raw) ? words[raw] : raw }

/** What an outside agent was given and said: its own words are text to read, never markup or an order. */
function AgentWork({ task }: { task: EngineTaskDetail }) {
  const agent = task.agent!
  const result = (task.result && typeof task.result === "object" ? task.result : {}) as Record<string, unknown>
  const answer = typeof result.answer === "string" ? result.answer : null
  const error = typeof result.error === "string" ? result.error : null
  const notes = texts(result.notes)
  const tools = (Array.isArray(result.tools) ? result.tools : []).flatMap((t) => (t && typeof t === "object" ? [t as Record<string, unknown>] : []))
  const heading = "m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase"
  return (
    <section aria-label="Agent extérieur" data-section="task-agent" className="flex min-w-0 flex-col gap-1.5">
      <h2 className={heading}>Agent extérieur</h2>
      <p className="m-0 [overflow-wrap:anywhere]">Confiée à {agent.name}{task.state === "running" ? ", qui travaille en arrière-plan" : ""}.</p>
      {(agent.mode || agent.version) && <p className="m-0 text-meta text-muted-foreground [overflow-wrap:anywhere]">
        {[agent.mode && `Mode : ${agent.mode}`, agent.version && `version ${agent.version}`].filter(Boolean).join(" · ")}
      </p>}
      {error !== null && <p data-section="task-error" className="m-0 rounded-md border border-destructive/30 bg-destructive/6 px-2.5 py-1.5 whitespace-pre-wrap text-destructive [overflow-wrap:anywhere]">{error}</p>}
      {answer !== null && <div data-section="task-answer"><Observed label={`Réponse de ${agent.name}, son texte`}><span className="whitespace-pre-wrap">{answer}</span></Observed></div>}
      {tools.length > 0 && <>
        <h3 className={heading}>Outils utilisés</h3>
        <ul aria-label="Outils utilisés" className="m-0 flex list-none flex-col gap-0.5 p-0 text-meta">
          {tools.map((t, i) => <li key={i} className="[overflow-wrap:anywhere]">{t.title ? String(t.title) : wordOf(CALL_KIND, t.kind)} <span className="text-muted-foreground">· {wordOf(CALL_STATUS, t.status)}</span></li>)}
        </ul>
      </>}
      {notes.map((n, i) => <p key={i} data-section="agent-note" className="m-0 text-meta text-warn [overflow-wrap:anywhere]">{n}</p>)}
      {task.state !== "running" && task.state !== "done" && <p className="m-0 text-meta text-muted-foreground">Bosco ne relance jamais un travail confié à un agent : redemandez-le dans la conversation.</p>}
    </section>
  )
}

function TaskRow({ task, who }: { task: EngineTask; who: string }) {
  const due = dateFr(task.due_at)
  const after = afterWords(task)
  return (
    <a href={taskHref(task.id)} data-task-id={task.id} aria-label={`${task.title} — ${stateFr(task.state)}`}
      className="flex flex-wrap items-center gap-x-3 gap-y-1.5 px-3 py-2.5 text-foreground no-underline hover:bg-foreground/4 focus-visible:bg-foreground/4">
      <span className="flex min-w-0 flex-[2_1_15rem] flex-col gap-0.5">
        <span className={cn("font-medium [overflow-wrap:anywhere]", task.state === "cancelled" && "text-muted-foreground line-through")}>
          {task.provenance === "external" && <QuotesIcon aria-label="titre lu dans une source externe" className="mr-1 inline size-3.5 -translate-y-px text-muted-foreground" />}
          {task.title}
        </span>
        <span className="text-meta text-muted-foreground [overflow-wrap:anywhere]">
          {[task.agent && `confiée à l’agent ${task.agent.name}`, task.kind !== "task" && KIND_FR[task.kind], task.category, `créée par ${partyInline(task.creator)}`, task.source_label].filter(Boolean).join(" · ")}
        </span>
        {after && <span data-section="task-after" className="text-meta text-muted-foreground [overflow-wrap:anywhere]">{after}</span>}
      </span>
      <span className="flex min-w-0 flex-[1_1_10rem] items-center gap-1.5 text-meta">
        <PartyMark party={task.state === "failure" || (task.state === "blocked" && task.assignee.kind !== "owner") ? { kind: "owner" } : task.assignee} />
        <span className="min-w-0 [overflow-wrap:anywhere]">{who}</span>
      </span>
      <span className="w-24"><StateBadge state={task.state} /></span>
      <span className={cn("w-36 text-right text-meta whitespace-nowrap text-muted-foreground @max-[48rem]:w-auto @max-[48rem]:text-left", !isClosed(task) && dueSoon(task.due_at) && "font-medium text-warn")}>{due ? `pour le ${due}` : ""}</span>
    </a>
  )
}

/** One refused field of a write, by the server's path. */
type FieldErrors = Partial<Record<"title" | "category" | "description" | "due_at" | "assignee" | "state" | "after" | "", string>>
const fieldErrors = (e: EngineError): FieldErrors => Object.fromEntries(e.fields.map((f) => [f.path.replace(/^\//, ""), f.message]))

/** Pick the earlier tasks a task waits for, up to eight. */
function AfterPicker({ tasks, selected, selfId, disabled, onChange }: {
  tasks: EngineTask[]; selected: string[]; selfId?: string; disabled: boolean; onChange: (ids: string[]) => void
}) {
  const titleOf = (taskId: string) => tasks.find((t) => t.id === taskId)?.title ?? taskId
  const available = tasks.filter((t) => t.id !== selfId && !selected.includes(t.id))
  return (
    <div className="flex flex-col gap-2">
      {selected.length > 0 && <ul aria-label="Tâches précédentes" className="m-0 flex list-none flex-col gap-1 p-0">
        {selected.map((taskId) => <li key={taskId} className="flex items-center gap-2 rounded-md border bg-card px-2.5 py-1.5">
          <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">{titleOf(taskId)}</span>
          <Button type="button" variant="ghost" size="sm" disabled={disabled} data-action="task-after-remove" aria-label={`Retirer ${titleOf(taskId)}`}
            onClick={() => onChange(selected.filter((x) => x !== taskId))}>Retirer</Button>
        </li>)}
      </ul>}
      {selected.length < 8 && available.length > 0 && <NativeSelect aria-label="Ajouter une tâche précédente" className="w-full" value="" disabled={disabled}
        onChange={(e) => { const taskId = e.currentTarget.value; if (taskId) onChange([...selected, taskId]) }}>
        <NativeSelectOption value="">Ajouter une tâche précédente…</NativeSelectOption>
        {available.map((t) => <NativeSelectOption key={t.id} value={t.id}>{t.title} · {stateFr(t.state)}</NativeSelectOption>)}
      </NativeSelect>}
    </div>
  )
}

function AddTask({ open, personas, categories, tasks, onClose, reread, onSignedOut }: { open: boolean; personas: string[]; categories: string[]; tasks: EngineTask[]; onClose: () => void; reread: () => void; onSignedOut: () => void }) {
  const [title, setTitle] = useState("")
  const [assignee, setAssignee] = useState("owner")
  const [category, setCategory] = useState("")
  const [due, setDue] = useState("")
  const [description, setDescription] = useState("")
  const [after, setAfter] = useState<string[]>([])
  const [errors, setErrors] = useState<FieldErrors>({})
  const [sending, setSending] = useState(false)
  const listId = useId()
  useEffect(() => { if (open) setErrors({}) }, [open])
  const submit = async (e: FormEvent) => {
    e.preventDefault()
    setSending(true)
    setErrors({})
    try {
      // Only what the owner filled in: an empty due date or description is not sent.
      const created = await createTask({ title: title.trim(), category: category.trim(), assignee, ...(due ? { due_at: due } : {}), ...(description.trim() ? { description } : {}), ...(after.length ? { after } : {}) })
      setTitle(""); setCategory(""); setDue(""); setDescription(""); setAssignee("owner"); setAfter([])
      onClose()
      reread()
      location.hash = taskHref(created.id)
    } catch (err) {
      if (err instanceof EngineError && err.status === 401) { onSignedOut(); return }
      if (err instanceof EngineError && err.code === "invalid") setErrors(fieldErrors(err))
      else if (err instanceof EngineError && err.unknown) setErrors({ "": "Résultat inconnu : la tâche a peut-être été créée. Fermez et regardez la liste avant de recommencer." })
      else setErrors({ "": `La tâche n’a pas pu être créée : ${reasonOf(err)}.` })
    } finally { setSending(false) }
  }
  return (
    <Dialog open={open} onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Ajouter une tâche</DialogTitle>
          <DialogDescription>Pour vous, elle reste sur le tableau jusqu’à ce que vous la terminiez. Pour un persona, elle s’ajoute à son tableau : la lui confier ne démarre aucun travail par elle-même.</DialogDescription>
        </DialogHeader>
        <form id="task-add-form" className="flex flex-col gap-3.5" onSubmit={(e) => void submit(e)}>
          <Field data-invalid={!!errors.title || undefined}>
            <FieldLabel htmlFor="t-title">Titre</FieldLabel>
            <Input id="t-title" required maxLength={200} value={title} aria-invalid={!!errors.title || undefined} onChange={(e) => setTitle(e.currentTarget.value)} placeholder="Comparer les deux devis d’assurance" />
            {errors.title && <FieldError>{errors.title}</FieldError>}
          </Field>
          <div className="grid gap-3.5 sm:grid-cols-2">
            <Field data-invalid={!!errors.assignee || undefined}>
              <FieldLabel htmlFor="t-who">Pour</FieldLabel>
              <NativeSelect id="t-who" className="w-full" value={assignee} onChange={(e) => setAssignee(e.currentTarget.value)}>
                <NativeSelectOption value="owner">Vous</NativeSelectOption>
                {personas.map((p) => <NativeSelectOption key={p} value={`persona:${p}`}>{nameOf(p)}</NativeSelectOption>)}
              </NativeSelect>
              {errors.assignee && <FieldError>{errors.assignee}</FieldError>}
            </Field>
            <Field data-invalid={!!errors.category || undefined}>
              <FieldLabel htmlFor="t-cat">Catégorie</FieldLabel>
              <Input id="t-cat" required maxLength={64} list={listId} value={category} aria-invalid={!!errors.category || undefined} onChange={(e) => setCategory(e.currentTarget.value)} placeholder="factures" />
              <datalist id={listId}>{categories.map((c) => <option key={c} value={c} />)}</datalist>
              {errors.category && <FieldError>{errors.category}</FieldError>}
            </Field>
          </div>
          <Field data-invalid={!!errors.due_at || undefined}>
            <FieldLabel htmlFor="t-due">Échéance (facultative)</FieldLabel>
            <Input id="t-due" type="date" min={todayDay()} value={due} aria-invalid={!!errors.due_at || undefined} onChange={(e) => setDue(e.currentTarget.value)} />
            <FieldDescription>Due à la fin de ce jour, votre heure.</FieldDescription>
            {errors.due_at && <FieldError>{errors.due_at}</FieldError>}
          </Field>
          <Field data-invalid={!!errors.description || undefined}>
            <FieldLabel htmlFor="t-desc">Description (facultative)</FieldLabel>
            <Textarea id="t-desc" maxLength={4000} value={description} onChange={(e) => setDescription(e.currentTarget.value)} />
            {errors.description && <FieldError>{errors.description}</FieldError>}
          </Field>
          <Field data-invalid={!!errors.after || undefined}>
            <FieldLabel>Attend (facultatif)</FieldLabel>
            <AfterPicker tasks={tasks} selected={after} disabled={sending} onChange={setAfter} />
            <FieldDescription>La tâche ne démarre pas tant que chaque tâche choisie n’est pas terminée.</FieldDescription>
            {errors.after && <FieldError>{errors.after}</FieldError>}
          </Field>
          {errors[""] && <p role="alert" className="m-0 text-destructive">{errors[""]}</p>}
        </form>
        <DialogFooter>
          <Button variant="ghost" onClick={onClose}>Annuler</Button>
          <Button type="submit" form="task-add-form" data-action="task-create" disabled={sending || !title.trim() || !category.trim()}>{sending ? "Ajout…" : "Ajouter"}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

type Draft = { title: string; category: string; description: string; due: string; assignee: string; after: string[] }
const draftOf = (t: EngineTask): Draft => ({ title: t.title, category: t.category, description: t.description, due: dayOf(t.due_at), assignee: assigneeValue(t.assignee), after: (t.after ?? []).map((dependency) => dependency.id) })
const sameAfter = (a: string[], b: string[]) => a.length === b.length && [...a].sort().every((id, i) => id === [...b].sort()[i])

/** The fields the owner changed and that differ from the task as read now: nothing else is sent. */
function patchOf(task: EngineTask, edits: Partial<Draft>): TaskPatch {
  const base = draftOf(task)
  const patch: TaskPatch = {}
  if (edits.title !== undefined && edits.title.trim() !== base.title) patch.title = edits.title.trim()
  if (edits.category !== undefined && edits.category.trim() !== base.category) patch.category = edits.category.trim()
  if (edits.description !== undefined && edits.description !== base.description) patch.description = edits.description
  if (edits.due !== undefined && edits.due !== base.due) patch.due_at = edits.due === "" ? null : edits.due
  if (edits.assignee !== undefined && edits.assignee !== base.assignee && edits.assignee !== "") patch.assignee = edits.assignee
  if (edits.after !== undefined && !sameAfter(edits.after, base.after)) patch.after = edits.after
  return patch
}

type Notice = { tone: "ok" | "bad"; text: string; stale?: boolean } | null
type StopRequest = { phase: "sending" | "accepted" | "verify"; revision: number; text: string }

type Detail = { status: "loading" } | { status: "missing" } | { status: "error"; error: string } | { status: "ready"; task: EngineTaskDetail }

function TaskDetailPage({ id, reread, onSignedOut, tasks }: Props & { id: string }) {
  const [back] = useState(backTarget)
  const [detail, setDetail] = useState<Detail>({ status: "loading" })
  // Only the fields the owner touched: a reload after a refusal keeps them, and takes everything else from the server.
  const [edits, setEdits] = useState<Partial<Draft>>({})
  const [editing, setEditing] = useState(false)
  const [errors, setErrors] = useState<FieldErrors>({})
  const [notice, setNotice] = useState<Notice>(null)
  const [busy, setBusy] = useState(false)
  const inFlight = useRef(false)
  const [wait, setWait] = useState<EngineTask | null>(null)
  const [start, setStart] = useState<EngineTaskDetail | null>(null)
  const [stop, setStop] = useState<EngineTaskDetail | null>(null)
  const [stopRequest, setStopRequest] = useState<StopRequest | null>(null)
  const next = useRef<HTMLElement>(null)
  const reloadButton = useRef<HTMLButtonElement>(null)
  const stopRefresh = useRef<HTMLButtonElement>(null)
  const focusNext = useRef(false)
  useEffect(() => {
    if (focusNext.current) { next.current?.focus(); focusNext.current = false }
  }, [detail])
  useEffect(() => { if (notice?.stale) reloadButton.current?.focus() }, [notice?.stale])
  useEffect(() => {
    if (stopRequest?.phase === "sending") next.current?.focus()
    if (stopRequest?.phase === "verify") stopRefresh.current?.focus()
  }, [stopRequest?.phase])
  const personas = usePersonaIds(onSignedOut)
  const load = useCallback(async () => {
    try {
      const task = await getTask(id)
      setDetail(task ? { status: "ready", task } : { status: "missing" })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setDetail({ status: "error", error: reasonOf(e) })
    }
  }, [id, onSignedOut])
  useEffect(() => { void load() }, [load])
  useEffect(() => { document.getElementById("contenu")?.scrollTo?.({ top: 0 }) }, [id])
  const backLink = (
    <a href={back.href} data-action="task-back" className="inline-flex min-h-9 items-center gap-1.5 self-start rounded-md px-1.5 text-muted-foreground no-underline hover:bg-muted hover:text-foreground">
      <ArrowLeftIcon aria-hidden />{back.label === "Travail" ? "Travail" : `Retour à ${back.label}`}
    </a>
  )
  if (detail.status === "loading") return <div className="mx-auto w-full max-w-4xl p-4 @3xl:p-6">{backLink}<Loading rows={3} label="Lecture de la tâche" /></div>
  if (detail.status !== "ready") return (
    <div className="mx-auto flex w-full max-w-4xl flex-col gap-3 p-4 @3xl:p-6">
      {backLink}
      <Alert variant={detail.status === "missing" ? "default" : "destructive"}>
        <WarningIcon aria-hidden />
        <AlertTitle>{detail.status === "missing" ? "Tâche introuvable" : "Tâche illisible"}</AlertTitle>
        <AlertDescription>{detail.status === "missing" ? "Le moteur n’a pas de tâche avec cet identifiant." : detail.error}</AlertDescription>
      </Alert>
      {detail.status === "error" && <Button variant="outline" className="self-start" onClick={() => void load()}>Relire</Button>}
    </div>
  )
  const task = detail.task
  const can = editable(task)
  // The host edits ordinary tasks only, but the owner may close an incident addressed to him.
  const closable = task.kind === "incident" && task.assignee.kind === "owner" && finishable(task)
  const held = manualWait(task)
  const pairs = waitingPairs(task)
  const unavailable = busy || !!notice?.stale
  const currentStop = task.state === "running" && stopRequest && (stopRequest.phase === "verify" || stopRequest.revision === task.revision) ? stopRequest : null
  const stopReady = canStopTask(task) && !currentStop && !unavailable
  const value = { ...draftOf(task), ...edits }
  const patch = patchOf(task, edits)
  const dirty = Object.keys(patch).length > 0

  const write = async (body: TaskPatch, done: (t: EngineTaskDetail) => string, send = () => editTask(task, body)): Promise<EngineTaskDetail | null> => {
    if (inFlight.current || notice?.stale) return null
    inFlight.current = true
    setBusy(true)
    setErrors({})
    try {
      const saved = await send()
      setDetail({ status: "ready", task: saved })
      setNotice({ tone: "ok", text: done(saved) })
      reread()
      return saved
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return null }
      if (e instanceof EngineError && (e.status === 412 || e.code === "task_changed")) setNotice({ tone: "bad", stale: true, text: "La tâche a changé depuis sa lecture : rien n’a été écrit. Vos modifications sont gardées ; relisez la tâche, puis enregistrez de nouveau." })
      else if (e instanceof EngineError && e.code === "invalid") { setErrors(fieldErrors(e)); setNotice({ tone: "bad", text: "Modification refusée : corrigez les champs signalés. Rien n’a été écrit." }) }
      else if (e instanceof EngineError && e.code === "transition_refused") setNotice({ tone: "bad", text: `Refusé : ${e.fields[0]?.message ?? "cette tâche ne se modifie pas ici"}.` })
      else if (e instanceof EngineError && e.unknown) setNotice({ tone: "bad", stale: true, text: "Résultat inconnu : la modification a peut-être été enregistrée. Relisez la tâche avant de recommencer." })
      else setNotice({ tone: "bad", text: `Non enregistré : ${reasonOf(e)}.` })
      return null
    } finally { inFlight.current = false; setBusy(false) }
  }
  const save = async () => {
    const ok = await write(patch, () => `Enregistré : ${Object.keys(patch).map((k) => FIELD_FR[k] ?? k).join(", ")}.`)
    if (ok) { setEdits({}); setEditing(false) }
  }
  const move = (state: "todo" | "done" | "cancelled") => write({ state }, (t) => `« ${t.title} » : ${stateFr(t.state).toLowerCase()}.`)
  const finishIncident = () => write({}, (t) => `« ${t.title} » : ${stateFr(t.state).toLowerCase()}.`, async () => {
    await finishTask(task).catch((e: unknown) => {
      // No answer at all: the host may have closed it.
      if (e instanceof EngineError && e.status === null) e.unknown = true
      throw e
    })
    // Closed: a reading that fails now must not say otherwise.
    return (await getTask(task.id).catch(() => null)) ?? { ...task, state: "done", revision: task.revision + 1 }
  })
  const reload = async () => {
    if (inFlight.current) return
    inFlight.current = true
    setBusy(true)
    try {
      if (!currentStop) { await load(); setNotice(null); return }
      const fresh = await getTask(task.id, AbortSignal.timeout(10_000))
      if (fresh && fresh.revision < task.revision) throw new EngineError(200, "réponse obsolète")
      focusNext.current = true
      setDetail(fresh ? { status: "ready", task: fresh } : { status: "missing" })
      if (currentStop.phase === "verify") setStopRequest(null)
      if (fresh?.state !== "running") {
        setStopRequest(null)
        if (fresh) setNotice({ tone: "ok", text: `« ${fresh.title} » : ${stateFr(fresh.state).toLowerCase()}.` })
        reread()
      }
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      setStopRequest((request) => request && { ...request, text: `${currentStop?.phase === "accepted" ? "Arrêt demandé. " : ""}Impossible de relire la tâche. Réessayez la lecture.` })
    } finally { inFlight.current = false; setBusy(false) }
  }
  const requestStop = async (confirmed: EngineTaskDetail) => {
    if (inFlight.current || !stopReady || confirmed.revision !== task.revision) return
    inFlight.current = true
    setNotice(null)
    setStopRequest({ phase: "sending", revision: confirmed.revision, text: "Envoi de la demande d’arrêt…" })
    try {
      await stopTask(confirmed)
      setStopRequest({ phase: "accepted", revision: confirmed.revision, text: "Arrêt demandé. Le résultat apparaîtra ici." })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { onSignedOut(); return }
      const text = !(e instanceof EngineError) || e.unknown ? "Résultat inconnu : la demande d’arrêt a peut-être été reçue."
        : e.status === 412 ? "La tâche a changé depuis sa lecture."
          : e.status === 409 ? "Cette exécution ne peut plus être arrêtée." : "La demande d’arrêt a été refusée."
      setStopRequest({ phase: "verify", revision: confirmed.revision, text: `${text} Relisez la tâche pour vérifier son état.` })
    } finally { inFlight.current = false }
  }
  const set = (k: keyof Draft) => (v: string) => setEdits((e) => ({ ...e, [k]: v }))
  const parent = task.parent_id ? tasks.find((t) => t.id === task.parent_id) : undefined
  const delegated = isDelegated(task)
  // A delegated turn's result is `{answer}`: the persona's text, shown as such rather than as data.
  const answer = !task.agent && task.result && typeof task.result === "object" && !Array.isArray(task.result) && Object.keys(task.result).length === 1
    && typeof (task.result as { answer?: unknown }).answer === "string" ? (task.result as { answer: string }).answer : null
  // A turn may record its reason as `{error}`, including when cancelled rather than failed.
  const failed = !task.agent && task.result && typeof task.result === "object" && !Array.isArray(task.result) && Object.keys(task.result).length === 1
    && typeof (task.result as { error?: unknown }).error === "string" ? (task.result as { error: string }).error : null
  const cancellation = task.state === "cancelled" ? task.block_reason ?? failed : null
  const showRawResult = !task.agent && task.result !== undefined && answer === null && (failed === null || (cancellation !== null && cancellation !== failed))
  const scheduled_task = task.category === "scheduled_task" && task.creator.kind === "owner" ? scheduledTaskIdOf(task) : null
  const ranIn = task.evidence.map(evidenceOf).find((e) => e.kind === "conversation")
  // Each relaunch appends its own conversation: the interruption belongs to the latest one.
  const lastRan = task.evidence.map(evidenceOf).filter((e) => e.kind === "conversation").at(-1)
  const interruption = interruptionWords(task)
  const following = task.state === "running" && ((personaTask(task) && !scheduled_task) || canStopTask(task) || currentStop !== null)
  const startedBy = startedByWords(task)
  const after = afterWords(task)
  const holdWords = autoHoldWords(task)
  // A failed persona task is relaunched only by the owner's confirmation in one request, which
  // claims it directly from failure. It is never reopened to todo first: the board dispatcher
  // could claim that todo before confirmation or after a cancel, and a failed attempt may
  // already have called an outside tool (owner decision, 2026-12-20).
  const failedPersona = task.state === "failure" && !task.agent && personaTask(task)
  const relaunchable = failedPersona && canRelaunch(task, personas)
  const relaunchBlocked = failedPersona && !relaunchable
    ? relaunchRefusal(task, personas) ?? "Cette tâche ne peut pas être relancée."
    : null

  return (
    <article aria-labelledby="task-title" data-task-id={task.id} className="@container mx-auto flex w-full max-w-5xl flex-col gap-4 p-4 @3xl:p-6">
      {backLink}
      <header className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <h1 id="task-title" className={cn("m-0 font-heading text-title font-semibold tracking-tight [overflow-wrap:anywhere]", task.state === "cancelled" && "text-muted-foreground line-through")}>{task.title}</h1>
          <StateBadge state={task.state} />
          {task.kind !== "task" && <Badge variant="outline">{KIND_FR[task.kind] ?? task.kind}</Badge>}
          {delegated && <Badge variant="outline" data-section="delegated-badge">Délégation</Badge>}
          {scheduled_task && <Badge variant="outline" data-section="scheduled-task-badge">Tâche programmée</Badge>}
          {task.agent && <Badge variant="outline" data-section="agent-badge">Agent extérieur</Badge>}
        </div>
        <p className="m-0 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-meta text-muted-foreground">
          <span className="inline-flex items-center gap-1.5"><PartyMark party={task.assignee} />Pour {partyInline(task.assignee)}</span>
          {task.category && <span>· {task.category}</span>}
          <span>· créée par {partyInline(task.creator)}</span>
          {task.source_label && <span>· {task.source_label}</span>}
          {task.due_at && <span className={cn(!isClosed(task) && dueSoon(task.due_at) && "font-medium text-warn")}>· pour le {dateFr(task.due_at)}</span>}
        </p>
        {startedBy && <p data-section="started-by" className="m-0 text-meta text-muted-foreground">{startedBy}</p>}
        {after && <p data-section="task-after" className="m-0 text-meta text-muted-foreground">{after}</p>}
        {task.result_request && <p data-section="result-request" className="m-0 text-meta text-muted-foreground">Résultat demandé sur Telegram</p>}
        {holdWords && (
          <p data-section="auto-hold" className="m-0 text-meta text-muted-foreground">
            Lancement automatique : {task.auto_hold === "switched_off" && task.assignee.id
              ? <a href={`#personas/${encodeURIComponent(task.assignee.id)}`} className="text-info no-underline hover:underline">{holdWords}</a>
              : holdWords}
          </p>
        )}
      </header>

      {notice && (
        <div role={notice.tone === "bad" ? "alert" : "status"} className={cn("flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg px-3 py-2", notice.tone === "ok" ? "bg-tint text-accent-text" : "border border-destructive/40 bg-destructive/6 text-destructive")}>
          <span className="min-w-0 flex-[1_1_16rem] [overflow-wrap:anywhere]">{notice.text}</span>
          {notice.stale && <Button ref={reloadButton} size="sm" variant="outline" disabled={busy} data-action="task-reload" onClick={() => void reload()}><ArrowCounterClockwiseIcon aria-hidden />Relire la tâche</Button>}
        </div>
      )}

      <div className="grid gap-4 @3xl:grid-cols-[minmax(0,1fr)_18rem]">
        <div className="flex min-w-0 flex-col gap-4">
          {task.agent && <AgentAsksPanel task={task} onAnswered={reread} onSignedOut={onSignedOut} />}
          <section ref={next} tabIndex={-1} aria-labelledby="t-next" className="flex flex-col gap-3 rounded-xl border bg-card p-4">
            <dl className="m-0 grid grid-cols-[8rem_minmax(0,1fr)] gap-x-3 gap-y-1.5 @max-[30rem]:grid-cols-1">
              <dt id="t-next" className="text-muted-foreground">Prochaine étape</dt><dd className="m-0 font-medium">{nextMove(task).who}</dd>
              <dt className="text-muted-foreground">État</dt><dd className="m-0">{held ? "Attente manuelle" : task.state === "waiting" ? "Attente automatique : un reçu, une date ou une réponse." : task.agent && task.state === "running" ? "Un agent extérieur y travaille." : STATE_HINT[task.state] ?? stateFr(task.state)}</dd>
              {delegated && <><dt className="text-muted-foreground">Délégation</dt><dd className="m-0" data-section="delegation-note">Le Coordinateur a confié ce but à {partyFr(task.assignee)}, dont un tour a tourné dans sa propre conversation, sans vous. Une tâche simplement attribuée, elle, ne démarre aucun travail.</dd></>}
              {scheduled_task && (
                <><dt className="text-muted-foreground">Tâche programmée</dt><dd className="m-0" data-section="scheduled-task-note">
                  Vous avez programmé cette tâche programmée : à son échéance, un tour de {partyFr(task.assignee)} a tourné en arrière-plan, dans sa propre conversation, sans vous.
                  {ranIn?.kind === "conversation" && <>{" "}<a href={`#conversation/${encodeURIComponent(ranIn.persona)}/${encodeURIComponent(ranIn.conversation)}`} data-action="scheduled-task-conversation" className="text-info no-underline hover:underline">Ouvrir sa conversation</a></>}
                </dd></>
              )}
               {task.block_reason && (task.state === "blocked" || task.state === "failure") && <><dt className="text-muted-foreground">{task.state === "failure" ? "Échouée parce que" : "Bloquée parce que"}</dt><dd data-section="task-block-reason" className="m-0 text-warn [overflow-wrap:anywhere]">{task.block_reason}</dd></>}
              {interruption && (
                <><dt className="text-muted-foreground">Interruption</dt><dd data-section="task-interruption" className="m-0 flex flex-col gap-1 [overflow-wrap:anywhere]">
                  <span className={cn("font-medium", interruption.unknown && "text-warn")}>{interruption.reason}</span>
                  {interruption.unknown && (
                    <span>Opération{interruption.uncertain_calls.length > 1 ? "s" : ""} dont le résultat est incertain : {interruption.uncertain_calls.map((c, i) => <span key={`${c.call_id}-${i}`}>{i > 0 && ", "}<code className="font-mono">{c.tool}</code></span>)}. Vérifiez à l’extérieur avant de relancer à la main.</span>
                  )}
                  <span className="flex flex-wrap gap-x-3 gap-y-1">
                    {lastRan?.kind === "conversation" && <a href={`#conversation/${encodeURIComponent(lastRan.persona)}/${encodeURIComponent(lastRan.conversation)}`} data-action="interruption-conversation" className="text-info no-underline hover:underline">Ouvrir la conversation</a>}
                    {interruption.incident_id && <a href={taskHref(interruption.incident_id)} data-action="interruption-incident" className="text-info no-underline hover:underline">Voir l’incident</a>}
                  </span>
                </dd></>
              )}
              {held ? <><dt className="text-muted-foreground">Motif de l’attente</dt><dd data-section="wait-reason" className="m-0 [overflow-wrap:anywhere]">{task.wait_reason}</dd></>
                : pairs ? <><dt className="text-muted-foreground">En attente de</dt><dd data-section="waiting-pairs" className="m-0 text-meta [overflow-wrap:anywhere]"><ul className="m-0 flex list-none flex-col gap-0.5 p-0">{Object.entries(pairs).map(([key, value]) => <li key={key}><code className="font-mono">{key}</code> = {value}</li>)}</ul><p data-section="waiting-note" className="m-0 mt-1 text-muted-foreground">Un workflow peut clore cette tâche quand ce qu’elle attend arrive. Vous pouvez aussi la terminer ou l’annuler vous-même.</p></dd></>
                  : task.state === "waiting" && task.waiting_for !== undefined && task.waiting_for !== null && <><dt className="text-muted-foreground">En attente de</dt><dd className="m-0 font-mono text-meta [overflow-wrap:anywhere]">{waitingFr(task.waiting_for)}</dd></>}
              {task.trigger_reason && <><dt className="text-muted-foreground">Réveillée par</dt><dd className="m-0 [overflow-wrap:anywhere]">{task.trigger_reason}</dd></>}
              {task.expires_at && <><dt className="text-muted-foreground">Expire</dt><dd className="m-0">{dateTimeFr(task.expires_at)}, sans rappel</dd></>}
               {following && <><dt className="text-muted-foreground">Exécution</dt><dd className="m-0" data-section="task-turn-running" role={currentStop ? (currentStop.phase === "verify" ? "alert" : "status") : undefined}>{currentStop?.text ?? `${task.agent ? `L’agent ${task.agent.name}` : partyFr(task.assignee)} travaille en arrière-plan. Le résultat apparaîtra ici.`}</dd></>}
            </dl>
            {can || held || !!pairs ? (
              <div className="flex flex-wrap gap-2 border-t pt-3">
                {canLaunch(task, personas) && <Button variant="outline" className="min-h-11 sm:min-h-8" data-action="task-start" disabled={unavailable || editing}
                  onClick={(e) => { if (!inFlight.current) { e.currentTarget.focus(); setStart(task) } }}><PlayIcon aria-hidden />Lancer</Button>}
                {(task.state === "todo" || task.state === "blocked" || held || !!pairs) && <Button disabled={unavailable} data-action="task-finish" onClick={() => void move("done")}><CheckIcon aria-hidden />Terminer</Button>}
                {relaunchable
                  ? <Button variant="outline" className="min-h-11 sm:min-h-8" disabled={unavailable || editing} data-action="task-relaunch" onClick={(e) => { if (!inFlight.current) { e.currentTarget.focus(); setStart(task) } }}><PlayIcon aria-hidden />Relancer</Button>
                  : relaunchBlocked
                    ? <p data-section="relaunch-refusal" className="m-0 self-center text-meta text-muted-foreground [overflow-wrap:anywhere]">{relaunchBlocked}</p>
                    : task.state !== "todo" && !task.agent && <Button variant="outline" disabled={unavailable} data-action="task-reopen" onClick={() => void move("todo")}><ArrowCounterClockwiseIcon aria-hidden />{isClosed(task) || task.state === "failure" ? "Rouvrir" : "Remettre à faire"}</Button>}
                {(canStartWait(task) || held) && <Button variant="outline" className="min-h-11 sm:min-h-8" disabled={unavailable} data-action={held ? "task-wait-edit" : "task-wait"} onClick={(e) => { if (!inFlight.current) { e.currentTarget.focus(); setWait(task) } }}>{held ? <PencilSimpleIcon aria-hidden /> : <AlarmIcon aria-hidden />}{held ? "Modifier le motif" : "Mettre en attente"}</Button>}
                {task.state !== "cancelled" && task.state !== "done" && <Button variant="ghost" disabled={unavailable} data-action="task-cancel" onClick={() => void move("cancelled")}><XIcon aria-hidden />Annuler la tâche</Button>}
                {can && !editing && <Button variant="ghost" className="ml-auto" disabled={unavailable} data-action="task-edit" onClick={() => setEditing(true)}><PencilSimpleIcon aria-hidden />Modifier</Button>}
              </div>
            ) : closable ? (
              <div className="flex flex-wrap gap-2 border-t pt-3">
                <Button disabled={unavailable} data-action="task-finish" onClick={() => void finishIncident()}><CheckIcon aria-hidden />Terminer</Button>
              </div>
            ) : stopReady ? (
              <div className="flex flex-wrap gap-2 border-t pt-3">
                <Button type="button" variant="outline" className="min-h-11 text-destructive sm:min-h-8" data-action="task-stop"
                  onClick={(e) => { if (!inFlight.current) { e.currentTarget.focus(); setStop(task) } }}><StopIcon aria-hidden />Arrêter</Button>
              </div>
            ) : !currentStop && (
              <p className="m-0 border-t pt-3 text-meta text-muted-foreground">
                {task.kind !== "task" ? `${KIND_FR[task.kind] ?? "Cet élément"} ne se modifie pas d’ici : seule une tâche ordinaire se modifie, se termine ou s’annule.`
                  : "Une tâche en cours ou en attente appartient à sa conversation ou à l’événement qu’elle attend : elle ne se modifie pas d’ici tant qu’elle l’est."}
              </p>
            )}
          </section>

          {can && editing && (
            <form aria-label="Modifier la tâche" className="flex flex-col gap-3.5 rounded-xl border bg-card p-4" onSubmit={(e) => { e.preventDefault(); void save() }}>
              <Field data-invalid={!!errors.title || undefined}>
                <FieldLabel htmlFor="te-title">Titre</FieldLabel>
                <Input id="te-title" required maxLength={200} value={value.title} aria-invalid={!!errors.title || undefined} onChange={(e) => set("title")(e.currentTarget.value)} />
                {errors.title && <FieldError>{errors.title}</FieldError>}
              </Field>
              <div className="grid gap-3.5 @min-[36rem]:grid-cols-2">
                <Field data-invalid={!!errors.assignee || undefined}>
                  <FieldLabel htmlFor="te-who">Pour</FieldLabel>
                  <NativeSelect id="te-who" className="w-full" value={value.assignee} onChange={(e) => set("assignee")(e.currentTarget.value)}>
                    {value.assignee === "" && <NativeSelectOption value="">{partyFr(task.assignee)}</NativeSelectOption>}
                    <NativeSelectOption value="owner">Vous</NativeSelectOption>
                    {personas.map((p) => <NativeSelectOption key={p} value={`persona:${p}`}>{nameOf(p)}</NativeSelectOption>)}
                  </NativeSelect>
                  <FieldDescription>La confier à un persona l’ajoute à son tableau ; cela ne démarre aucun travail par soi-même.</FieldDescription>
                  {errors.assignee && <FieldError>{errors.assignee}</FieldError>}
                </Field>
                <Field data-invalid={!!errors.category || undefined}>
                  <FieldLabel htmlFor="te-cat">Catégorie</FieldLabel>
                  <Input id="te-cat" required maxLength={64} value={value.category} aria-invalid={!!errors.category || undefined} onChange={(e) => set("category")(e.currentTarget.value)} />
                  {errors.category && <FieldError>{errors.category}</FieldError>}
                </Field>
              </div>
              <Field data-invalid={!!errors.due_at || undefined}>
                <FieldLabel htmlFor="te-due">Échéance</FieldLabel>
                <div className="flex flex-wrap gap-2">
                  <Input id="te-due" type="date" className="w-auto min-w-44" value={value.due} aria-invalid={!!errors.due_at || undefined} onChange={(e) => set("due")(e.currentTarget.value)} />
                  <Button type="button" variant="ghost" disabled={value.due === ""} data-action="task-due-clear" onClick={() => set("due")("")}>Sans échéance</Button>
                </div>
                <FieldDescription>Due à la fin de ce jour, votre heure ; pas avant aujourd’hui.</FieldDescription>
                {errors.due_at && <FieldError>{errors.due_at}</FieldError>}
              </Field>
              <Field data-invalid={!!errors.description || undefined}>
                <FieldLabel htmlFor="te-desc">Description</FieldLabel>
                <Textarea id="te-desc" maxLength={4000} value={value.description} onChange={(e) => set("description")(e.currentTarget.value)} />
                {errors.description && <FieldError>{errors.description}</FieldError>}
              </Field>
              <Field data-invalid={!!errors.after || undefined}>
                <FieldLabel>Attend</FieldLabel>
                <AfterPicker tasks={tasks} selected={value.after} selfId={task.id} disabled={unavailable} onChange={(ids) => setEdits((e) => ({ ...e, after: ids }))} />
                <FieldDescription>La tâche ne démarre pas tant que chaque tâche choisie n’est pas terminée.</FieldDescription>
                {errors.after && <FieldError>{errors.after}</FieldError>}
              </Field>
              {errors[""] && <p role="alert" className="m-0 text-destructive">{errors[""]}</p>}
              <div className="flex flex-wrap gap-2">
                <Button type="submit" data-action="task-save" disabled={unavailable || !dirty}>{busy ? "Enregistrement…" : "Enregistrer"}</Button>
                <Button type="button" variant="ghost" onClick={() => { setEdits({}); setErrors({}); setEditing(false) }}>Abandonner</Button>
                {dirty && <span className="self-center text-meta text-muted-foreground">Modifié : {Object.keys(patch).map((k) => FIELD_FR[k] ?? k).join(", ")}</span>}
              </div>
            </form>
          )}

          {task.description && !editing && (
            task.provenance === "external"
              ? <Observed label={task.source_label ? `Description lue dans ${task.source_label}` : "Description lue dans une source externe"}><span className="whitespace-pre-wrap">{task.description}</span></Observed>
              : <section aria-label="Description" className="rounded-xl border bg-card p-4 whitespace-pre-wrap [overflow-wrap:anywhere]">{task.description}</section>
          )}
          {following && <Button ref={stopRefresh} type="button" variant="outline" className="self-start" data-action="task-turn-refresh" disabled={busy || currentStop?.phase === "sending"} onClick={() => void reload()}><ArrowCounterClockwiseIcon aria-hidden />Relire la tâche</Button>}
        </div>

        <aside aria-label="Détails de la tâche" className="flex min-w-0 flex-col gap-4 text-meta">
          <Facts rows={[
            ["Pour", partyFr(task.assignee)],
            ["Créée par", partyFr(task.creator)],
            ["Type", KIND_FR[task.kind] ?? task.kind],
            ["Provenance", PROVENANCE_FR[task.provenance] ?? task.provenance],
            ...(task.source_label ? [["Source", task.source_label] as [string, ReactNode]] : []),
            ...(task.required_rights.length ? [["Droits requis", <span key="r" className="font-mono">{task.required_rights.join(", ")}</span>] as [string, ReactNode]] : []),
            ...(task.parent_id ? [["Tâche parente", <a key="p" href={taskHref(task.parent_id)} className="text-info">{parent?.title ?? task.parent_id}</a>] as [string, ReactNode]] : []),
            ["Identifiant", <span key="i" className="font-mono [overflow-wrap:anywhere]">{task.id} · rév. {task.revision}</span>],
          ]} />
          {task.agent && <AgentWork task={task} />}
          {answer !== null && (
            <section aria-label="Réponse" data-section="task-answer" className="flex flex-col gap-1.5">
              <h2 className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Réponse</h2>
              <Observed label={`Réponse de ${partyFr(task.assignee)}, son texte`}><span className="whitespace-pre-wrap">{answer}</span></Observed>
            </section>
          )}
          {task.evidence.length > 0 && (
            <section className="flex flex-col gap-1.5">
              <h2 className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Preuves</h2>
              <ul aria-label="Preuves" className="m-0 flex list-none flex-col gap-1 p-0">{task.evidence.map((e) => <li key={e} className="rounded-md border bg-card px-2.5 py-1.5 [overflow-wrap:anywhere]"><EvidenceLine entry={e} /></li>)}</ul>
            </section>
          )}
          {cancellation !== null && (
            <section aria-label="Motif de l’annulation" data-section="task-cancellation" className="flex flex-col gap-1.5">
              <h2 className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Motif de l’annulation</h2>
              <p className="m-0 rounded-md border bg-card px-2.5 py-1.5 whitespace-pre-wrap [overflow-wrap:anywhere]">{cancellation === "The owner requested a stop." ? "Arrêtée à votre demande." : cancellation}</p>
            </section>
          )}
          {failed !== null && task.state !== "cancelled" && (
            <section aria-label="Échec" data-section="task-error" className="flex flex-col gap-1.5">
              <h2 className="m-0 text-[11px] font-medium tracking-wider text-muted-foreground uppercase">Échec</h2>
              <p className="m-0 rounded-md border border-destructive/30 bg-destructive/6 px-2.5 py-1.5 whitespace-pre-wrap text-destructive [overflow-wrap:anywhere]">{task.state === "blocked" ? failed : turnFailureFr(failed)}</p>
            </section>
          )}
          {(task.data !== undefined || showRawResult) && (
            <details className="rounded-lg border bg-card px-3 py-2">
              <summary className="cursor-pointer text-muted-foreground">Données {showRawResult ? "et résultat" : ""}</summary>
              {task.data !== undefined && <pre className="mt-2 mb-0 overflow-auto font-mono text-[11px] whitespace-pre-wrap [overflow-wrap:anywhere]">{JSON.stringify(task.data, null, 2)}</pre>}
              {showRawResult && <pre className="mt-2 mb-0 overflow-auto font-mono text-[11px] whitespace-pre-wrap [overflow-wrap:anywhere]">{JSON.stringify(task.result, null, 2)}</pre>}
            </details>
          )}
        </aside>
      </div>
      {wait && <TaskWaitDialog task={wait} onClose={(latest, stale) => {
        setWait(null)
        if (latest !== undefined) {
          focusNext.current = true
          setDetail(latest ? { status: "ready", task: latest } : { status: "missing" })
          reread()
        }
        if (stale) setNotice({ tone: "bad", stale: true, text: "Relisez la tâche avant de la modifier de nouveau." })
      }} onSignedOut={onSignedOut} onSaved={(saved) => {
        setWait(null)
        focusNext.current = true
        setDetail({ status: "ready", task: saved })
        setNotice({ tone: "ok", text: manualWait(wait) ? "Motif enregistré." : `« ${saved.title} » : mise en attente.` })
        reread()
      }} />}
      {start && <TaskStartDialog task={start} detail={start} personas={personas} onSignedOut={onSignedOut} onClose={(_, verifyStart) => {
        setStart(null)
        if (verifyStart) setNotice({ tone: "bad", stale: true, text: "Relisez la tâche avant une nouvelle action." })
      }} onStarted={(running) => {
        setStart(null)
        setStopRequest(null)
        focusNext.current = true
        setDetail({ status: "ready", task: running })
        setNotice({ tone: "ok", text: `« ${running.title} » : lancement accepté.` })
        reread()
      }} />}
      {stop && <TaskStopDialog title={stop.title} ready={stopReady && stop.revision === task.revision} onClose={() => {
        setStop(null)
        if (!stopReady) next.current?.focus()
      }} onConfirm={() => void requestStop(stop)} />}
      {following && !(busy && currentStop) && <TaskTurnWatch task={task} watchStoppable onSignedOut={onSignedOut} onRead={(fresh) => {
        setDetail((current) => current.status !== "ready" || current.task.revision > (fresh?.revision ?? task.revision) ? current
          : fresh ? { status: "ready", task: fresh } : { status: "missing" })
        if (fresh && fresh.state !== "running") {
          setNotice({ tone: "ok", text: `« ${fresh.title} » : ${stateFr(fresh.state).toLowerCase()}.` })
          reread()
        }
      }} />}
    </article>
  )
}

/** One evidence entry as a reader sees it: the delegated conversation as a link, a tool by name, anything else as written. */
function EvidenceLine({ entry }: { entry: string }) {
  const e = evidenceOf(entry)
  if (e.kind === "conversation") return <a href={`#conversation/${encodeURIComponent(e.persona)}/${encodeURIComponent(e.conversation)}`} data-action="evidence-conversation" className="text-info no-underline hover:underline">Conversation de {nameOf(e.persona)}</a>
  if (e.kind === "tool") return <span>Outil utilisé : <code className="font-mono">{e.name}</code></span>
  if (e.text.startsWith("scheduled_task:")) return <ScheduledTaskEvidence id={e.text.slice("scheduled_task:".length)} />
  return <span className="font-mono">{e.text}</span>
}

/** The scheduled task a task ran for, by its title when the list holds it, linking to Travail's scheduled tasks. */
function ScheduledTaskEvidence({ id }: { id: string }) {
  const { scheduled_tasks, at } = useScheduledTasks()
  useEffect(() => { if (!at) void refreshScheduledTasks() }, [at])
  const m = scheduled_tasks.find((x) => x.id === id)
  return <a href="#taches" data-action="evidence-scheduled-task" data-scheduled-task-id={id} className="text-info no-underline hover:underline">Tâche programmée{m ? ` : ${m.title}` : ""}</a>
}

const FIELD_FR: Record<string, string> = { title: "titre", category: "catégorie", description: "description", due_at: "échéance", assignee: "destinataire" }
const PROVENANCE_FR: Record<string, string> = { owner: "vous", persona: "un persona", workflow: "un workflow", external: "une source externe : montrée comme une observation" }

function waitingFr(v: unknown): string {
  if (v && typeof v === "object" && !Array.isArray(v)) return Object.entries(v as Record<string, unknown>).map(([k, x]) => `${k} : ${typeof x === "string" ? x : JSON.stringify(x)}`).join(" · ")
  return typeof v === "string" ? v : JSON.stringify(v)
}

function Facts({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className="m-0 grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-1.5 rounded-xl border bg-card p-3.5">
      {rows.map(([k, v]) => <div key={k} className="contents"><dt className="text-muted-foreground">{k}</dt><dd className="m-0 [overflow-wrap:anywhere]">{v}</dd></div>)}
    </dl>
  )
}
