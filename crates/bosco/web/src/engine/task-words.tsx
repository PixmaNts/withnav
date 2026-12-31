import { cn } from "cn"
import { Badge } from "@/components/ui/badge"
import type { EngineTask, EngineTaskDetail, Party } from "./api"
import { PersonaAvatar, nameOf } from "./persona"
import { ownerZone, weekdayFr } from "./owner-zone"

/**
 * The words and small pieces every task screen shares (Travail, its detail, Aujourd'hui, the conversation's context):
 * the seven states, who a party is, dates in the owner's zone, and the next move a task is waiting on.
 */

/** The engine's seven task states, in the board's order. */
export const STATES = ["todo", "running", "waiting", "blocked", "failure", "done", "cancelled"] as const

export const STATE_FR: Record<string, string> = {
  todo: "À faire", running: "En cours", waiting: "En attente", blocked: "Bloquée", failure: "Échouée", done: "Terminée", cancelled: "Annulée",
}
/** What each state means for the owner, in one line. */
export const STATE_HINT: Record<string, string> = {
  todo: "Attend la personne à qui elle est confiée.",
  running: "Une conversation d’un persona la tient.",
  waiting: "Mise en attente par vous, ou en attente d’un événement.",
  blocked: "La raison dit ce qui manque et qui doit agir.",
  failure: "N’a pas abouti : elle attend votre décision.",
  done: "Terminée.",
  cancelled: "Annulée.",
}
export const stateFr = (s: string) => STATE_FR[s] ?? s

export const KIND_FR: Record<string, string> = { task: "Tâche", incident: "Incident" }

/** Done and cancelled: nothing more to do. A failure stays open: it still needs a decision. */
export const isClosed = (t: EngineTask) => t.state === "done" || t.state === "cancelled"

const TONE: Record<string, string> = {
  todo: "border-transparent bg-tint text-accent-text",
  running: "border-transparent bg-info/12 text-info",
  waiting: "border-transparent bg-muted text-muted-foreground",
  blocked: "border-transparent bg-warn/14 text-warn",
  failure: "border-transparent bg-destructive/12 text-destructive",
  done: "border-transparent bg-ok/12 text-ok",
  cancelled: "border-transparent bg-muted text-muted-foreground line-through",
}

export function StateBadge({ state, className }: { state: string; className?: string }) {
  return <Badge variant="outline" data-state={state} className={cn(TONE[state] ?? "", className)}>{stateFr(state)}</Badge>
}

/** A party as the owner reads it: « Vous », a persona's name or a workflow. */
export function partyFr(p: Party): string {
  if (p.kind === "owner") return "Vous"
  if (p.kind === "persona") return p.id ? nameOf(p.id) : "un persona"
  if (p.kind === "workflow") return p.id ? `Workflow ${p.id}` : "un workflow"
  return p.id ?? p.kind
}

/** The same, inside a sentence: « pour vous », « créée par Budget ». */
export const partyInline = (p: Party) => (p.kind === "owner" ? "vous" : partyFr(p))

/** The face beside a party: a persona's avatar, else a neutral dot. */
export function PartyMark({ party }: { party: Party }) {
  if (party.kind === "persona" && party.id) return <PersonaAvatar persona={party.id} size="sm" className="size-5 text-[10px]" />
  return <span aria-hidden className={cn("inline-block size-2.5 shrink-0 rounded-full", party.kind === "owner" ? "bg-primary" : "bg-muted-foreground/50")} />
}

/** The assignee value the API takes: `owner` or `persona:<id>`. */
export const assigneeValue = (p: Party) => (p.kind === "persona" && p.id ? `persona:${p.id}` : p.kind === "owner" ? "owner" : "")

/** The task is the owner's to act on now: an ordinary task to do, assigned to the owner. */
export const ownerTodo = (t: EngineTask) => t.kind === "task" && t.state === "todo" && t.assignee.kind === "owner"

export const canStartWait = (t: EngineTask) => t.kind === "task" && t.state === "todo"
export const manualWait = (t: EngineTask) => t.kind === "task" && t.state === "waiting" && !!t.wait_reason

/** The structured pairs a workflow waits on, while an ordinary task waits and is not on manual hold. */
export const waitingPairs = (t: EngineTask) => t.kind === "task" && t.state === "waiting" && !manualWait(t) ? t.waiting_pairs : undefined
/** The pairs as one line, keys in the object's order: « reference = F-2026-118, supplier = EDF ». */
export const waitingPairsLine = (pairs: Record<string, string>) => Object.entries(pairs).map(([key, value]) => `${key} = ${value}`).join(", ")

/** The predecessors not yet done; the task waits for each of them. */
const pendingAfter = (t: EngineTask) => (t.after ?? []).filter((dependency) => dependency.state !== "done")
const AFTER_STATE_FR: Record<string, string> = { failure: "échouée", cancelled: "annulée" }
/** What the task still waits for, as the card and the detail show it: « Attend : Devis (échouée) ». */
export const afterWords = (t: EngineTask) => {
  const pending = pendingAfter(t)
  if (!pending.length) return null
  return `Attend : ${pending.map((dependency) => AFTER_STATE_FR[dependency.state]
    ? `${dependency.title} (${AFTER_STATE_FR[dependency.state]})` : dependency.title).join(", ")}`
}

/** Whether a task is an ordinary task assigned to a persona.
 * The owner may launch it by hand whatever created it (owner, Bosco, workflow, or a scheduled task whose task was
 * reopened: starting it again is a plain rerun on its title and description), unless it waits for a predecessor not
 * yet done. */
export const personaTask = (t: EngineTask) => t.kind === "task" && t.assignee.kind === "persona" && !!t.assignee.id
const startEligible = (t: EngineTask, personas: string[]) => personaTask(t)
  && personas.includes(t.assignee.id ?? "") && pendingAfter(t).length === 0
export const canLaunch = (t: EngineTask, personas: string[]) => startEligible(t, personas) && t.state === "todo"
/** Whether a persona's task is taken again only by the owner's confirmed relaunch, never put back to do: it failed, or
 * it was stopped after it may have sent something. */
export const relaunches = (t: EngineTask) => t.state === "failure" || (t.state === "cancelled" && !!t.may_have_sent)
/** Whether the owner may relaunch such a task: the same target and prerequisite checks as a start. */
export const canRelaunch = (t: EngineTask, personas: string[]) => startEligible(t, personas) && relaunches(t)

/** Why a persona task cannot be relaunched now, from what the caller knows of it, or
 * null when nothing blocks it (or it is not a persona task). */
export const relaunchRefusal = (t: EngineTask, personas: string[]): string | null => {
  if (t.kind !== "task" || t.assignee.kind !== "persona" || !t.assignee.id) return null
  if (!personas.includes(t.assignee.id)) return `Le persona ${nameOf(t.assignee.id)} n’est pas servi par cette instance.`
  if (pendingAfter(t).length) return "Une tâche précédente n’est pas encore terminée."
  return null
}

/** The interruption words of a failed or cancelled persona task, with what the owner must know before relaunching. */
export const interruptionWords = (t: EngineTaskDetail) => {
  const i = t.interruption
  if (!i || (t.state !== "failure" && t.state !== "cancelled")) return null
  return { ...i, reason: i.outcome === "outcome_unknown" ? "Interrompue : résultat inconnu" : "Interrompue : arrêt propre", unknown: i.outcome === "outcome_unknown" }
}

/** Who started a running turn, as the board card and task detail show it; absent for other tasks. */
const STARTED_BY_FR: Record<string, string> = {
  board: "Lancée automatiquement",
  owner: "Lancée par vous",
  scheduled_task: "Lancée par une tâche programmée",
  bosco: "Confiée par Bosco",
}
export const startedByWords = (t: EngineTask) => (t.state === "running" && t.started_by ? STARTED_BY_FR[t.started_by] ?? null : null)

/** Why an ordinary todo task assigned to a persona waits, as the server's code reads in French. */
const AUTO_HOLD_FR: Record<string, string> = {
  workflow_task: "créée par un workflow : à lancer à la main",
  may_have_sent: "a peut-être déjà envoyé quelque chose : à lancer à la main",
  waiting_dependency: "attend qu’une tâche précédente soit terminée",
  not_served: "persona non servi par cette instance",
  switched_off: "désactivé pour ce persona",
  paused: "persona en pause",
  total_bound: "nombre maximal de tâches automatiques en cours atteint",
  persona_busy: "ce persona a déjà une tâche automatique en cours",
  hourly_bound: "limite horaire atteinte pour ce persona",
  queued: "en file : démarre au prochain passage",
}
export const autoHoldWords = (t: EngineTaskDetail) =>
  t.state === "todo" && t.kind === "task" && t.assignee.kind === "persona" && t.auto_hold ? AUTO_HOLD_FR[t.auto_hold] ?? null : null

/**
 * Who the task waits on, in the order the owner reads the board: the owner first, then what is stuck, then the team,
 * then what is merely expected, then what is over.
 */
export function nextMove(t: EngineTask): { rank: number; who: string } {
  if (t.state === "done" || t.state === "cancelled") return { rank: 6, who: "—" }
  if (t.state === "failure" && t.agent) return { rank: 1, who: "Vous : la redemander ou la fermer" }
  if (t.state === "failure" && t.assignee.kind === "persona") return { rank: 1, who: "Vous : la relancer ou la fermer" }
  if (t.state === "failure") return { rank: 1, who: "Vous : la remettre à faire ou la fermer" }
  if (t.state === "blocked") return { rank: 1, who: t.assignee.kind === "owner" ? "Vous" : "Quelqu’un doit agir" }
  if (manualWait(t)) return { rank: 0, who: "Vous : décider quand reprendre" }
  if (t.state === "waiting") return { rank: 4, who: "Un événement attendu" }
  if (t.assignee.kind === "owner") return { rank: 0, who: "Vous" }
  if (t.state === "running") return { rank: 2, who: partyFr(t.assignee) }
  return { rank: 3, who: partyFr(t.assignee) }
}

/** An instant as a date in the owner's zone (the server's dates are due by the end of that day). */
export function dateFr(iso: string | undefined): string | null {
  if (!iso) return null
  const d = new Date(iso)
  return Number.isNaN(d.getTime()) ? iso : weekdayFr(d)
}

/** `YYYY-MM-DD` of an instant in the owner's zone, as a date field holds it; "" without one. */
export function dayOf(iso: string | undefined): string {
  if (!iso) return ""
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return ""
  return new Intl.DateTimeFormat("en-CA", { timeZone: ownerZone(), year: "numeric", month: "2-digit", day: "2-digit" }).format(d)
}
/** Today in the owner's zone, the earliest due date the server takes. */
export const todayDay = () => dayOf(new Date().toISOString())

/** Whether a due date is today or past, in the owner's zone. */
export const dueSoon = (iso: string | undefined) => !!iso && dayOf(iso) <= todayDay()

/** The exact detail of a task: `#taches/<id>`. */
export const taskHref = (id: string) => `#taches/${encodeURIComponent(id)}`
