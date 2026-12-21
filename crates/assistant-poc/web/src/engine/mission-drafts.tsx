import { useState, useSyncExternalStore } from "react"
import { ArrowRightIcon, CalendarPlusIcon, ProhibitIcon, XIcon } from "@phosphor-icons/react"
import type { SessionView } from "@withnav/chat"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Sheet, SheetClose, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet"
import type { NewMission } from "./api"
import { MissionForm, type MissionPrefill, type SendOutcome } from "./missions"
import { nameOf } from "./persona"
import { MAX_MINUTES, RFC3339, amountOf, atFr, durationFr, everyFr, localInput, type TimingValue } from "./reminder-views"

/**
 * The missions the Coordinator drafted in a conversation with its `mission_draft` tool
 * (crates/assistant/src/mission_tools.rs). Only a successful call's result is read, never what the model says about
 * it, and of that result only `draft.mission`, the owner's request field for field: the route is always
 * `POST /api/v1/missions`, never the path or method the result names. A draft schedules nothing; the owner reviews it
 * in the existing mission form, may change anything, and only their press on « Programmer la mission » sends it, once.
 */
export type OfferedDraft = { call: string; mission: NewMission; declined?: undefined }
export type ChatMissionDraft = OfferedDraft | { call: string; mission?: undefined; declined: string; persona: string | null }

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === "object" && !Array.isArray(v)
const FIELDS = new Set(["persona", "goal", "title", "in_minutes", "at", "every_minutes"])
const minutes = (v: unknown) => typeof v === "number" && Number.isSafeInteger(v) && v >= 1 && v <= MAX_MINUTES

/** Why a draft's request cannot be offered as it stands, or null when the form can carry it exactly. */
function unsupported(m: Record<string, unknown>): string | null {
  const extra = Object.keys(m).filter((k) => !FIELDS.has(k))
  if (extra.length) return `champ inattendu (${extra.join(", ")})`
  if (typeof m.persona !== "string" || !m.persona.trim()) return "pas de persona"
  if (typeof m.goal !== "string" || !m.goal.trim() || m.goal.length > 4000) return "but absent ou trop long"
  if (m.title !== undefined && (typeof m.title !== "string" || !m.title.trim() || m.title.length > 200)) return "titre illisible"
  for (const k of ["in_minutes", "every_minutes"] as const) if (m[k] !== undefined && !minutes(m[k])) return `${k} hors limites`
  if (m.at !== undefined && (typeof m.at !== "string" || !RFC3339.test(m.at) || Number.isNaN(Date.parse(m.at)))) return "instant illisible (RFC 3339 avec son fuseau attendu)"
  if (m.in_minutes !== undefined && m.at !== undefined) return "à la fois un délai et une date"
  if (m.in_minutes === undefined && m.at === undefined && m.every_minutes === undefined) return "aucun moment"
  return null
}

/** The mission drafts of a conversation's successful `mission_draft` calls, oldest first; unusable ones declined. */
export function missionDraftsIn(view: SessionView): ChatMissionDraft[] {
  const out: ChatMissionDraft[] = []
  for (const call of Object.values(view.tools)) {
    if (call.name !== "mission_draft" || call.status !== "ok" || !call.output) continue
    let parsed: unknown
    try { parsed = JSON.parse(call.output) } catch { continue }
    if (!isObject(parsed) || parsed.saved !== false || !isObject(parsed.draft)) continue
    const d = parsed.draft
    if (d.kind !== "mission" || d.status !== "not_scheduled" || !isObject(d.mission)) continue
    const m = d.mission
    const why = unsupported(m)
    if (why) { out.push({ call: call.id, declined: why, persona: typeof m.persona === "string" ? m.persona : null }); continue }
    out.push({
      call: call.id,
      mission: {
        persona: (m.persona as string).trim(), goal: m.goal as string,
        ...(typeof m.title === "string" ? { title: m.title } : {}),
        ...(m.in_minutes !== undefined ? { in_minutes: m.in_minutes as number } : {}),
        ...(m.at !== undefined ? { at: m.at as string } : {}),
        ...(m.every_minutes !== undefined ? { every_minutes: m.every_minutes as number } : {}),
      },
    })
  }
  return out
}

/** The form's « Quand » for a draft's timing, exactly: delays in minutes or hours, an instant kept as given, and a repetition's own first firing. */
export function timingOfDraft(m: NewMission): TimingValue {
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

/** The draft's timing in one sentence, as proposed. */
export function whenFr(m: NewMission): string {
  const first = m.in_minutes !== undefined ? `${durationFr(m.in_minutes)} après l’enregistrement` : m.at !== undefined ? `${atFr(m.at)} (${m.at})` : null
  if (m.every_minutes === undefined) return `Une fois, ${first}`
  return `${everyFr(m.every_minutes)}, jusqu’à arrêt ; premier tour ${first ?? `${durationFr(m.every_minutes)} après l’enregistrement`}`
}

/**
 * What became of a draft in this browser, per conversation and tool call, so it is never offered twice, here or after
 * a reload: scheduled (with the mission's id), dismissed, or sent without a readable answer. A send still under way
 * when the page went away reads as unknown on the next load: it is never sent again from here. Only ids are kept.
 */
export type MissionDraftOutcome = { outcome: "sending" | "scheduled" | "dismissed" | "unknown"; mission?: string; next?: string }
const KEY = "assistant.mission-drafts"
const listeners = new Set<() => void>()
let cache: Record<string, MissionDraftOutcome> | null = null
function outcomes(): Record<string, MissionDraftOutcome> {
  if (cache) return cache
  let read: unknown = {}
  try { read = JSON.parse(localStorage.getItem(KEY) ?? "{}") } catch { read = {} }
  cache = {}
  if (isObject(read)) for (const [k, v] of Object.entries(read)) {
    if (!isObject(v) || !["sending", "scheduled", "dismissed", "unknown"].includes(v.outcome as string)) continue
    cache[k] = { outcome: v.outcome === "sending" ? "unknown" : v.outcome as MissionDraftOutcome["outcome"], mission: typeof v.mission === "string" ? v.mission : undefined, next: typeof v.next === "string" ? v.next : undefined }
  }
  return cache
}
const keyOf = (conversation: string, call: string) => `${conversation}:${call}`
function record(conversation: string, call: string, outcome: MissionDraftOutcome | null) {
  const next = { ...outcomes() }
  if (outcome) next[keyOf(conversation, call)] = outcome
  else delete next[keyOf(conversation, call)]
  cache = next
  try { localStorage.setItem(KEY, JSON.stringify(next)) } catch { /* private mode: kept for this page only */ }
  listeners.forEach((l) => l())
}
const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }
export const useMissionDraftOutcomes = () => useSyncExternalStore(subscribe, outcomes, outcomes)
export const missionOutcomeOf = (all: Record<string, MissionDraftOutcome>, conversation: string, call: string) => all[keyOf(conversation, call)]
/** Whether a draft still waits for the owner: neither decided nor declined. A send under way still counts. */
export const isOpenDraft = (d: ChatMissionDraft, o: MissionDraftOutcome | undefined) => !d.declined && (!o || o.outcome === "sending")

const STATE_FR: Record<MissionDraftOutcome["outcome"], string> = {
  sending: "envoi en cours", scheduled: "programmée", dismissed: "écartée", unknown: "résultat inconnu, non renvoyée",
}

/** A draft in the conversation's context: open ones open their sheet, declined ones say why. */
export function MissionDraftItem({ draft, outcome, onOpen }: { draft: ChatMissionDraft; outcome: MissionDraftOutcome | undefined; onOpen: () => void }) {
  if (draft.declined) {
    return (
      <div data-section="mission-draft-declined" data-mission-draft-call={draft.call} className="flex items-start gap-2 rounded-lg border border-dashed bg-card p-2.5">
        <ProhibitIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
        <div className="min-w-0">
          <div className="font-medium">Mission proposée{draft.persona ? ` pour ${nameOf(draft.persona)}` : ""}, non reprise</div>
          <div className="text-muted-foreground [overflow-wrap:anywhere]">Le formulaire ne peut pas la reprendre telle quelle : {draft.declined}. Rien n’est programmé ; demandez-en une autre.</div>
        </div>
      </div>
    )
  }
  const m = draft.mission!
  return (
    <button type="button" data-action="mission-draft-open" data-mission-draft-call={draft.call} data-mission-draft-state={outcome?.outcome ?? "open"} onClick={onOpen}
      className="flex w-full items-start gap-2 rounded-lg border bg-card p-2.5 text-left text-foreground hover:border-foreground/30">
      <CalendarPlusIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-warn" />
      <div className="min-w-0">
        <div className="font-medium [overflow-wrap:anywhere]">{m.title ?? m.goal.split("\n")[0]}</div>
        <div className="text-muted-foreground [overflow-wrap:anywhere]">Mission proposée · {nameOf(m.persona)} · {outcome ? STATE_FR[outcome.outcome] : "à relire, rien n’est programmé"}</div>
      </div>
    </button>
  )
}

/**
 * One draft, in the existing mission form pre-filled with exactly its persona, goal, title and timing, for the owner
 * to check, change and send, or to dismiss (nothing written). A send's outcome is recorded before and after the
 * request, so a reload or a second press never sends it again.
 */
export function MissionDraftSheet({ draft, conversation, personas, onClose, onSignedOut }: {
  draft: OfferedDraft
  conversation: string
  personas: string[]
  onClose: () => void
  onSignedOut: () => void
}) {
  const all = useMissionDraftOutcomes()
  const outcome = missionOutcomeOf(all, conversation, draft.call)
  // The form stays while its own send is under way, so a refusal keeps the owner's edits and says why.
  const [sentHere, setSentHere] = useState(false)
  const m = draft.mission
  const prefill: MissionPrefill = { persona: m.persona, goal: m.goal, title: m.title, timing: timingOfDraft(m) }
  const onOutcome = (o: SendOutcome) => {
    if (o.kind === "sending") { setSentHere(true); record(conversation, draft.call, { outcome: "sending" }) }
    else if (o.kind === "refused") record(conversation, draft.call, null)
    else if (o.kind === "unknown") record(conversation, draft.call, { outcome: "unknown" })
    else record(conversation, draft.call, { outcome: "scheduled", mission: o.mission.id, next: o.mission.next_due_at })
  }
  const showForm = !outcome || (outcome.outcome === "sending" && sentHere)
  return (
    <Sheet open onOpenChange={(open) => { if (!open) onClose() }}>
      <SheetContent side="right" showCloseButton={false} data-section="mission-draft-sheet" className="w-[min(36rem,100vw)] gap-0 overflow-auto bg-background p-0 sm:max-w-[36rem]">
        <SheetHeader className="flex-row items-center justify-between border-b py-1 pr-1.5 pl-4">
          <SheetTitle className="font-semibold">Mission proposée</SheetTitle>
          <SheetClose render={<Button variant="ghost" size="icon" aria-label="Fermer" data-action="mission-draft-close" />}><XIcon aria-hidden /></SheetClose>
        </SheetHeader>
        <article aria-label={`Mission proposée : ${m.title ?? m.goal.split("\n")[0]}`} data-mission-draft-call={draft.call} className="@container flex flex-col gap-3 py-4">
          <div className="flex flex-col gap-2 px-4">
            <div className="flex flex-wrap items-center gap-2"><Badge variant="outline">Brouillon</Badge><span className="text-meta text-muted-foreground">rédigé par le Coordinateur</span></div>
            <p className="m-0 text-meta text-muted-foreground" data-section="mission-draft-note">
              Rien n’est programmé : un brouillon ne lance rien par lui-même, et un message dans la conversation ne vaut pas accord. Seul votre clic sur « Programmer la mission » l’enregistre, une fois. Vous pouvez tout modifier avant.
            </p>
            <dl aria-label="Proposition telle que rédigée" data-section="mission-draft-proposal" className="m-0 grid grid-cols-[minmax(5rem,auto)_minmax(0,1fr)] gap-x-3 gap-y-1.5 rounded-xl border bg-card p-3 text-meta">
              <dt className="text-muted-foreground">Persona</dt><dd className="m-0">{nameOf(m.persona)}</dd>
              {m.title && <><dt className="text-muted-foreground">Titre</dt><dd className="m-0 [overflow-wrap:anywhere]">{m.title}</dd></>}
              <dt className="text-muted-foreground">But</dt><dd className="m-0 whitespace-pre-wrap [overflow-wrap:anywhere]">{m.goal}</dd>
              <dt className="text-muted-foreground">Quand</dt><dd className="m-0 [overflow-wrap:anywhere]" data-section="mission-draft-when">{whenFr(m)}</dd>
            </dl>
          </div>
          {showForm ? (
            <>
              <MissionForm personas={personas} draft={prefill} onSignedOut={onSignedOut} onOutcome={onOutcome} />
              {!outcome && (
                <div className="px-3">
                  <Button variant="outline" data-action="mission-draft-dismiss" className="@max-[40rem]:min-h-11 @max-[40rem]:w-full" onClick={() => { record(conversation, draft.call, { outcome: "dismissed" }); onClose() }}>Écarter</Button>
                </div>
              )}
            </>
          ) : (
            <div role="status" data-section="mission-draft-outcome" data-outcome={outcome.outcome} className="mx-4 flex flex-col gap-1.5 rounded-lg border bg-card p-3">
              <span>
                {outcome.outcome === "scheduled" ? `Mission programmée${outcome.next ? `, premier tour ${atFr(outcome.next)}` : ""}.`
                  : outcome.outcome === "dismissed" ? "Écartée : rien n’a été programmé."
                    : outcome.outcome === "sending" ? "Envoi en cours : la réponse s’affichera ici."
                      : "Envoyée sans réponse lisible : elle a peut-être été programmée. Elle n’est pas renvoyée d’ici ; regardez dans Travail."}
              </span>
              {outcome.outcome !== "dismissed" && (
                <a href="#taches" data-action="mission-draft-travail" className="inline-flex items-center gap-1 self-start text-info no-underline hover:underline">Voir les missions dans Travail<ArrowRightIcon aria-hidden className="size-3.5" /></a>
              )}
            </div>
          )}
        </article>
      </SheetContent>
    </Sheet>
  )
}
