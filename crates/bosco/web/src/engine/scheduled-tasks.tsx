import { useEffect, useId, useState, useSyncExternalStore, type FormEvent } from "react"
import { ArrowRightIcon, RobotIcon, StopCircleIcon } from "@phosphor-icons/react"
import { cn } from "cn"
import { Button } from "@/components/ui/button"
import { Field, FieldDescription, FieldError, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select"
import { Textarea } from "@/components/ui/textarea"
import { Pill } from "../ui"
import { EngineError, createScheduledTask, listScheduledTasks, stopScheduledTask, reasonOf, type EngineScheduledTask, type NewScheduledTask } from "./api"
import { PersonaAvatar, nameOf } from "./persona"
import { AFTER_DUE_MS, REMINDERS_POLL_MS } from "./reminders"
import { amountOf, atFr, durationFr, everyFr, inFr, localInput, timingOfValue, TimingFields, type TimingValue } from "./reminder-views"
import { stateFr, taskHref } from "./task-words"

/**
 * The owner's scheduled scheduled tasks (crates/bosco/src/scheduled tasks.rs), apart from passive reminders: at each deadline,
 * while the host serves, one real turn of the chosen persona runs in the background, on its model, with its rights,
 * in a new conversation of its own, and is recorded as a task. The page only reads them, schedules one when the owner
 * sends the form, and stops one when the owner asks; opening Travail or a task never schedules, stops or runs anything.
 */
export type ScheduledTasks = { scheduled_tasks: EngineScheduledTask[]; at: Date | null; error: string | null }

let state: ScheduledTasks = { scheduled_tasks: [], at: null, error: null }
const listeners = new Set<() => void>()
const emit = (next: ScheduledTasks) => { state = next; listeners.forEach((l) => l()) }
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
export const useScheduledTasks = () => useSyncExternalStore(subscribe, () => state, () => state)

let signedOut: () => void = () => {}
let inflight: Promise<void> | null = null
let timer: ReturnType<typeof setTimeout> | null = null
let running = 0

/** Reads the scheduled tasks again; concurrent calls share one read, and a failed one keeps the last good list. */
export function refreshScheduledTasks(): Promise<void> {
  inflight ??= (async () => {
    try {
      emit({ scheduled_tasks: await listScheduledTasks(), at: new Date(), error: null })
    } catch (e) {
      if (e instanceof EngineError && e.status === 401) { signedOut(); return }
      emit({ ...state, error: reasonOf(e) })
    } finally {
      inflight = null
      if (timer) clearTimeout(timer)
      timer = null
      if (running > 0) {
        const due = state.scheduled_tasks.map((m) => (m.next_due_at ? Date.parse(m.next_due_at) : NaN)).filter((d) => !Number.isNaN(d))
        const wait = Math.max(1_000, Math.min(REMINDERS_POLL_MS, (due.length ? Math.min(...due) : Infinity) - Date.now() + AFTER_DUE_MS))
        timer = setTimeout(() => void refreshScheduledTasks(), wait)
      }
    }
  })()
  return inflight
}

/** Keeps the scheduled tasks read while a view shows them: a minute apart at most, a moment after the next firing. */
export function useScheduledTasksPolling(onSignedOut: () => void) {
  useEffect(() => {
    signedOut = onSignedOut
    running++
    void refreshScheduledTasks()
    return () => { running--; if (running === 0 && timer) { clearTimeout(timer); timer = null } }
  }, [onSignedOut])
}

const SCHEDULE_FR: Record<string, string> = { active: "Programmée", done: "Programme terminé", stopped: "Arrêtée" }
const LAST_TONE: Record<string, "ok" | "warn" | "bad" | undefined> = { done: "ok", blocked: "warn", failure: "bad", cancelled: "warn" }

const say = (e: unknown) => reasonOf(e)

/** The French field name for a refused path. */
const FIELD_FR: Record<string, string> = { persona: "Persona", goal: "But", title: "Titre", in_minutes: "Quand", at: "Quand", every_minutes: "Quand" }

/** The form's « Quand » for a request's timing, exactly: delays in minutes or hours, an instant kept as given, and a repetition's own first firing. */
export function timingOf(m: NewScheduledTask): TimingValue {
  const blank = { at: "" }
  if (m.every_minutes !== undefined) {
    const every = { mode: "every" as const, ...amountOf(m.every_minutes), ...blank }
    if (m.in_minutes !== undefined) return { ...every, first: { mode: "in", ...amountOf(m.in_minutes), at: "" } }
    if (m.at !== undefined) return { ...every, first: { mode: "at", amount: "1", unit: "h", at: localInput(m.at), exactAt: m.at } }
    return every
  }
  if (m.at !== undefined) return { mode: "at", amount: "4", unit: "h", at: localInput(m.at), exactAt: m.at }
  return { mode: "in", ...amountOf(m.in_minutes ?? 240), ...blank }
}

async function schedule(request: NewScheduledTask) {
  const created = await createScheduledTask(request)
  return `Tâche programmée : « ${created.title} », ${nameOf(created.persona)}, ${created.kind === "every" && created.every_minutes ? `${everyFr(created.every_minutes).toLowerCase()}, ` : ""}premier tour ${atFr(created.next_due_at)}.`
}

/** Each repetition's cost in words: « soit jusqu’à 96 tours par jour » under a day, nothing for longer periods. */
const perDay = (every: number) => (every < 1440 ? `, soit jusqu’à ${Math.floor(1440 / every)} tours par jour` : "")

/**
 * Scheduling a scheduled task: the persona, the goal, an optional title, and when (once in some time or at a date, or every
 * some time). Nothing is chosen for the owner beyond « une fois, dans 4 h »: a repetition is only ever picked by hand.
 * The form says what each firing costs before it is sent; one click sends it once. `initial`: a proposed one, to correct.
 */
export function ScheduledTaskForm({ personas, initial, onSignedOut, send = schedule, submitLabel = "Programmer la tâche" }: {
  personas: string[]
  initial?: NewScheduledTask
  onSignedOut?: () => void
  /** Sends the request: what was done, or nothing when the sender says it itself. */
  send?: (request: NewScheduledTask) => Promise<string | void>
  submitLabel?: string
}) {
  const uid = useId()
  const [persona, setPersona] = useState(initial?.persona ?? "")
  const [goal, setGoal] = useState(initial?.goal ?? "")
  const [title, setTitle] = useState(initial?.title ?? "")
  const [timing, setTiming] = useState<TimingValue>(() => (initial ? timingOf(initial) : { mode: "in", amount: "4", unit: "h", at: "" }))
  const [error, setError] = useState<string | null>(null)
  const [done, setDone] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  // A persona the proposal names but the host does not serve stays visible, so the owner sees why it is refused.
  const options = persona && !personas.includes(persona) ? [...personas, persona] : personas
  const who = persona ? nameOf(persona) : "le persona choisi"
  const submit = async (e: FormEvent) => {
    e.preventDefault()
    if (busy) return
    setDone(null)
    if (!persona) { setError("Choisissez le persona qui fera le travail."); return }
    if (!goal.trim()) { setError("Écrivez le but de la tâche."); return }
    const when = timingOfValue(timing)
    if (typeof when === "string") { setError(when); return }
    const request: NewScheduledTask = { persona, goal: goal.trim(), ...(title.trim() ? { title: title.trim() } : {}), ...when }
    setError(null)
    setBusy(true)
    try {
      const said = await send(request)
      if (said) {
        setGoal("")
        setTitle("")
        setDone(said)
      }
    } catch (err) {
      if (err instanceof EngineError && err.status === 401) { onSignedOut?.(); return }
      setError(err instanceof EngineError && err.code === "invalid"
        ? `Refusée : ${err.fields.map((f) => `${FIELD_FR[f.path] ?? f.path ?? ""}${f.path ? " — " : ""}${f.message}`).join(" ; ") || "valeurs invalides"}.`
        : err instanceof EngineError && err.unknown
          ? "Résultat inconnu : la tâche a peut-être été programmée. Regardez la liste avant de recommencer ; rien n’est renvoyé tout seul."
          : `Non programmée : ${say(err)}.`)
    } finally {
      setBusy(false)
      void refreshScheduledTasks()
    }
  }
  return (
    <form aria-label="Nouvelle tâche programmée" data-section="scheduled-task-form" className="flex flex-col gap-3 border-t px-3 py-3" onSubmit={(e) => void submit(e)}>
      <div className="grid gap-3 @min-[44rem]:grid-cols-[minmax(0,14rem)_minmax(0,1fr)]">
        <Field>
          <FieldLabel htmlFor={`${uid}persona`}>Persona</FieldLabel>
          <NativeSelect id={`${uid}persona`} className="w-full" value={persona} onChange={(e) => setPersona(e.currentTarget.value)}>
            <NativeSelectOption value="">Choisir…</NativeSelectOption>
            {options.map((p) => <NativeSelectOption key={p} value={p}>{nameOf(p)}</NativeSelectOption>)}
          </NativeSelect>
        </Field>
        <Field>
          <FieldLabel htmlFor={`${uid}title`}>Titre <span className="font-normal text-muted-foreground">(facultatif)</span></FieldLabel>
          <Input id={`${uid}title`} maxLength={200} value={title} placeholder="La première ligne du but par défaut" onChange={(e) => setTitle(e.currentTarget.value)} />
        </Field>
      </div>
      <Field>
        <FieldLabel htmlFor={`${uid}goal`}>But</FieldLabel>
        <Textarea id={`${uid}goal`} maxLength={4000} rows={3} value={goal} placeholder="Vérifier ma liste de chaises et me dire laquelle a baissé" onChange={(e) => setGoal(e.currentTarget.value)} />
      </Field>
      <div className="grid gap-3 @min-[44rem]:grid-cols-[minmax(0,14rem)_auto] @min-[44rem]:items-end">
        <TimingFields idPrefix={uid} value={timing} onChange={setTiming} allowFirst />
      </div>
      <FieldDescription data-section="scheduled-task-cost">
        À chaque échéance, un vrai tour de {who} tourne en arrière-plan, sur son modèle, avec ses droits, dans une nouvelle conversation à lui : il peut consommer des jetons.
        {" "}<span data-section="scheduled-task-repeat">{repeatFr(timing)}</span>
        {" "}Pendant le tour, le persona ne peut ni lancer de commande ni lire un site web, et ne peut pas vous poser de question. Ce qui demanderait votre accord lui est refusé : il essaie autrement, ou la tâche reste bloquée. Il ne travaille que si Bosco est lancé.
      </FieldDescription>
      {error && <FieldError role="alert">{error}</FieldError>}
      {done && <p role="status" className="m-0 text-meta text-accent-text">{done}</p>}
      <Button type="submit" className="self-start @max-[40rem]:min-h-11 @max-[40rem]:w-full" disabled={busy} data-action="scheduled-task-create">{busy ? "Envoi…" : submitLabel}</Button>
    </form>
  )
}

/** How often the turn runs, in words, the repetition and its first firing spelled out. */
function repeatFr(t: TimingValue): string {
  if (t.mode !== "every") return "Un seul tour."
  const every = timingOfValue({ ...t, first: undefined })
  const period = typeof every === "string" || !every.every_minutes ? "chaque période" : `toutes les ${durationFr(every.every_minutes)}${perDay(every.every_minutes)}`
  const first = !t.first ? "le premier tour vient après une période"
    : t.first.mode === "in" ? `le premier tour vient ${t.first.amount} ${t.first.unit === "h" ? "h" : "min"} après l’enregistrement`
      : `le premier tour vient ${t.first.exactAt ? atFr(t.first.exactAt) : t.first.at && !Number.isNaN(Date.parse(t.first.at)) ? atFr(new Date(t.first.at).toISOString()) : "à la date choisie"}`
  return `Tour répété ${period}, jusqu’à ce que vous l’arrêtiez ; ${first}.`
}

/** One scheduled task: its title, persona, schedule, how its last firing went and a link to that task, and Arrêter. */
export function ScheduledTaskLine({ scheduled_task: m }: { scheduled_task: EngineScheduledTask }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const stop = async () => {
    setBusy(true)
    try { await stopScheduledTask(m.id); setError(null) } catch (e) {
      setError(e instanceof EngineError && e.code === "scheduled_task_not_active" ? "Cette tâche programmée était déjà terminée ou arrêtée."
        : e instanceof EngineError && e.status === 404 ? "Cette tâche programmée n’existe plus."
          : e instanceof EngineError && e.unknown ? "Résultat inconnu : relisez la liste." : `Non arrêtée : ${say(e)}.`)
    } finally { setBusy(false); void refreshScheduledTasks() }
  }
  const last = m.last_task
  return (
    <li data-scheduled-task-id={m.id} data-scheduled-task-state={m.state} className="flex flex-wrap items-center gap-x-3 gap-y-2 px-3 py-2.5">
      <PersonaAvatar persona={m.persona} size="sm" className="size-6 shrink-0" />
      <span className="flex min-w-0 flex-[1_1_16rem] flex-col gap-0.5">
        <span className="font-medium [overflow-wrap:anywhere]">{m.title}</span>
        <span className="text-meta text-muted-foreground" data-section="scheduled-task-schedule">
          {m.display_id ? "Réponse gardée, redemandée à " : ""}{nameOf(m.persona)} · {m.kind === "every" && m.every_minutes ? everyFr(m.every_minutes) : "Une fois"}
          {m.state === "active" && m.next_due_at ? ` · prochain tour ${inFr(m.next_due_at)} (${atFr(m.next_due_at)})` : ` · ${SCHEDULE_FR[m.state] ?? m.state}`}
        </span>
        {last ? (
          <span className="flex flex-wrap items-center gap-x-2 text-meta" data-section="scheduled-task-last" data-last-state={last.state}>
            <span className="text-muted-foreground">Dernier tour{m.last_fired_at ? ` ${atFr(m.last_fired_at)}` : ""} :</span>
            <Pill tone={LAST_TONE[last.state]}>{stateFr(last.state)}</Pill>
            <a href={taskHref(last.id)} data-action="scheduled-task-task" className="inline-flex items-center gap-1 text-info no-underline hover:underline">voir la tâche<ArrowRightIcon aria-hidden className="size-3" /></a>
          </span>
        ) : (
          <span className="text-meta text-muted-foreground">Pas encore de tour.</span>
        )}
        {error && <span role="alert" className="text-meta text-destructive">{error}</span>}
      </span>
      {m.state === "active" && (
        <Button size="sm" variant="ghost" disabled={busy} data-action="scheduled-task-stop" aria-label={`Arrêter la tâche programmée : ${m.title}`}
          className="@max-[40rem]:min-h-11" onClick={() => void stop()}>
          <StopCircleIcon aria-hidden />{m.kind === "every" ? "Arrêter les prochains" : "Annuler"}
        </Button>
      )}
    </li>
  )
}

/** Travail's scheduled tasks: the active ones with their next firing, the finished ones folded away, and the form. */
export function ScheduledTasksPanel({ personas, onSignedOut }: { personas: string[]; onSignedOut: () => void }) {
  useScheduledTasksPolling(onSignedOut)
  const { scheduled_tasks, error, at } = useScheduledTasks()
  const active = scheduled_tasks.filter((m) => m.state === "active")
  const past = scheduled_tasks.filter((m) => m.state !== "active")
  const [open, setOpen] = useState(false)
  return (
    <section aria-labelledby="m-title-h" data-section="scheduled_tasks" className="@container overflow-hidden rounded-xl border bg-card">
      <div className="flex flex-wrap items-center gap-2 px-3 py-2.5">
        <RobotIcon aria-hidden className="size-4 text-muted-foreground" />
        <h2 id="m-title-h" className="m-0 font-semibold">Tâches programmées</h2>
        <span className="num text-meta text-muted-foreground">{active.length} programmée{active.length > 1 ? "s" : ""}</span>
        <Button size="sm" variant={open ? "ghost" : "outline"} className="ml-auto @max-[40rem]:min-h-11" aria-expanded={open} data-action="scheduled-task-add" onClick={() => setOpen((v) => !v)}>
          {open ? "Fermer" : "Nouvelle tâche programmée"}
        </Button>
      </div>
      {error && <p role="status" className="m-0 border-t px-3 py-2 text-meta text-destructive">Tâches programmées non relues : {error}.{at ? " La liste montre la dernière lecture." : ""}</p>}
      {active.length === 0 ? (
        !open && (
          <p className="m-0 border-t px-3 py-2.5 text-meta text-muted-foreground" data-section="scheduled-tasks-empty">
            Aucune tâche programmée à venir. Une tâche programmée fait travailler un persona au moment voulu, une fois ou à intervalle régulier ; un rappel, lui, vous prévient seulement.
          </p>
        )
      ) : (
        <ul aria-label="Tâches programmées à venir" className="m-0 list-none divide-y border-t p-0">{active.map((m) => <ScheduledTaskLine key={m.id} scheduled_task={m} />)}</ul>
      )}
      {past.length > 0 && (
        <details className="border-t" data-section="scheduled-tasks-past">
          <summary className={cn("cursor-pointer px-3 py-2.5 text-meta text-muted-foreground", "@max-[40rem]:min-h-11")}>Terminées ou arrêtées · {past.length}</summary>
          <ul aria-label="Tâches programmées terminées ou arrêtées" className="m-0 list-none divide-y border-t p-0">{past.map((m) => <ScheduledTaskLine key={m.id} scheduled_task={m} />)}</ul>
        </details>
      )}
      {open && <ScheduledTaskForm personas={personas} onSignedOut={onSignedOut} />}
    </section>
  )
}

/** The scheduled task a task ran for, from its evidence (`scheduled task:<id>`), or null. */
export const scheduledTaskIdOf = (t: { evidence?: string[] }) => {
  const e = (t.evidence ?? []).find((x) => x.startsWith("scheduled_task:"))
  return e ? e.slice("scheduled_task:".length) : null
}
